//! Fetching pages and their resources.
//!
//! HTTP and HTTPS go through the system's `curl` program, which keeps TLS and
//! the rest of the network stack out of this crate. Requests carry a generic
//! user agent and no cookies, and nothing is stored between them.

use std::collections::HashMap;
use std::io::{BufRead, BufReader, Read};
use std::process::{Child, ChildStderr, ChildStdout, Command, Stdio};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, PoisonError};

use crate::cookies::{From, same_site};
use crate::error::{Error, Result};
use crate::policy;
use crate::profile::Profile;
use crate::session::escape;
use crate::url;

/// The version of Chrome that is current, which the browser says it is like so that pages
/// written for Chrome work. Chrome ships a new one every four weeks, so it is worked out from
/// the date rather than written down to go stale.
pub fn chrome_version() -> u64 {
    // Chrome 157 shipped on the 3rd of November 2026.
    const KNOWN: (u64, u64) = (157, 1_793_664_000);
    const EVERY: u64 = 28 * 24 * 60 * 60;
    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH);
    let now = now.map_or(0, |since| since.as_secs());
    KNOWN.0 + now.saturating_sub(KNOWN.1) / EVERY
}

/// The user agent sent with every request: what the browser is compatible with, in the form
/// Chrome uses on every machine of a kind, then what it is. Sites built for Chrome look for the
/// first part, and font services for its tokens before they send WOFF2.
pub fn user_agent() -> &'static str {
    static AGENT: std::sync::OnceLock<String> = std::sync::OnceLock::new();
    AGENT.get_or_init(|| {
        let system = if cfg!(target_os = "macos") {
            "Macintosh; Intel Mac OS X 10_15_7"
        } else if cfg!(windows) {
            "Windows NT 10.0; Win64; x64"
        } else {
            "X11; Linux x86_64"
        };
        format!(
            "Mozilla/5.0 ({system}) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/{}.0.0.0 Safari/537.36 Wavelength/{}",
            chrome_version(),
            env!("CARGO_PKG_VERSION")
        )
    })
}

/// The brands the browser names in client hints, as `sec-ch-ua` lists them.
pub fn brands() -> String {
    let (chrome, own) = (chrome_version(), env!("CARGO_PKG_VERSION"));
    let own = own.split('.').next().unwrap_or("0");
    format!("\"Chromium\";v=\"{chrome}\", \"Wavelength\";v=\"{own}\", \"Not_A Brand\";v=\"99\"")
}

/// The system the browser names in client hints.
pub fn platform() -> &'static str {
    if cfg!(target_os = "macos") {
        "macOS"
    } else if cfg!(windows) {
        "Windows"
    } else {
        "Linux"
    }
}

/// The languages pages are asked for in.
pub const LANGUAGES: &str = "en-US,en;q=0.9";

const TIMEOUT_SECONDS: &str = "30";
const MAX_BYTES: &str = "33554432";

/// A fetched resource.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Response {
    /// The URL the content came from, after any redirects.
    pub url: String,
    /// The HTTP status, or 200 for what did not come over HTTP.
    pub status: u16,
    /// What the `Content-Disposition` header says, which may ask for it to be saved.
    pub disposition: Option<String>,
    /// The `Content-Type` the server sent, or a guess for local files.
    pub content_type: String,
    /// The raw bytes.
    pub body: Vec<u8>,
}

impl Response {
    /// The body as text, decoded according to the declared character set.
    ///
    /// UTF-8 and Latin-1 are understood. Anything else is read as UTF-8 if it
    /// is valid and as Latin-1 otherwise.
    pub fn text(&self) -> String {
        let content_type = self.content_type.to_ascii_lowercase();
        let charset = content_type.split_once("charset=").map(|(_, charset)| {
            charset.trim_matches(|c: char| c == '"' || c.is_ascii_whitespace())
        });
        let latin1 = || self.body.iter().map(|&byte| byte as char).collect();
        match charset {
            Some("utf-8" | "utf8") => String::from_utf8_lossy(&self.body).into_owned(),
            Some("iso-8859-1" | "latin1" | "windows-1252" | "us-ascii") => latin1(),
            _ => String::from_utf8(self.body.clone()).unwrap_or_else(|_| latin1()),
        }
    }

    /// The page that shows it, unless it is something that cannot be shown.
    pub fn document(&self) -> Option<String> {
        match kind_of(&self.content_type, &self.body) {
            Kind::File => None,
            Kind::Picture => document(&self.content_type, &self.url, &self.body, String::new()),
            _ => document(&self.content_type, &self.url, &self.body, self.text()),
        }
    }
}

/// The type of a file on this computer by the end of its name, or nothing where its content has
/// to tell.
fn type_of_ending(end: &str) -> &'static str {
    match end.to_ascii_lowercase().as_str() {
        "html" | "htm" | "xhtml" => "text/html; charset=utf-8",
        "svg" => "image/svg+xml",
        "png" => "image/png",
        "jpg" | "jpeg" => "image/jpeg",
        "gif" => "image/gif",
        "webp" => "image/webp",
        "css" => "text/css; charset=utf-8",
        "js" | "mjs" => "text/javascript; charset=utf-8",
        "json" => "application/json; charset=utf-8",
        "txt" | "md" | "csv" | "log" => "text/plain; charset=utf-8",
        "pdf" => "application/pdf",
        _ => "",
    }
}

/// How something that was loaded is shown on its own.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    /// As a page.
    Page,
    /// As a picture.
    Picture,
    /// As plain text.
    Text,
    /// Not at all.
    File,
}

/// Whether a reply asks to be saved rather than shown.
pub fn is_attachment(disposition: Option<&str>) -> bool {
    disposition.is_some_and(|value| {
        let kind = value.split(';').next().unwrap_or_default().trim();
        kind.eq_ignore_ascii_case("attachment")
    })
}

/// The name a reply asks to be saved under, if it names one.
pub fn file_name(disposition: &str) -> Option<String> {
    let mut plain = None;
    for part in disposition.split(';').skip(1) {
        let (key, value) = part.split_once('=')?;
        let value = value.trim().trim_matches('"');
        match key.trim().to_ascii_lowercase().as_str() {
            // `UTF-8''` and the name, escaped as in addresses.
            "filename*" => {
                let (_, name) = value.rsplit_once('\'')?;
                return Some(url::percent_decode(name));
            }
            "filename" => plain = Some(value.to_owned()),
            _ => {}
        }
    }
    plain
}

/// Whether something is a PDF. Nothing else begins like this, whatever it is said to be.
pub fn is_pdf(body: &[u8]) -> bool {
    body.starts_with(b"%PDF-")
}

/// How something is shown on its own, by the type that was declared and what it begins with.
pub fn kind_of(content_type: &str, body: &[u8]) -> Kind {
    let start = &body[..body.len().min(1024)];
    let declared = content_type.split(';').next().unwrap_or_default().trim();
    let declared = declared.to_ascii_lowercase();
    if is_pdf(body) {
        return Kind::File;
    }
    let binary = start.contains(&0);
    let trimmed = start.trim_ascii_start();
    let markup = trimmed.is_empty() || trimmed.starts_with(b"<");
    match declared.as_str() {
        "text/html"
        | "application/xhtml+xml"
        | "image/svg+xml"
        | "text/xml"
        | "application/xml" => Kind::Page,
        "image/png" | "image/jpeg" | "image/jpg" | "image/gif" | "image/webp" => Kind::Picture,
        "application/json" | "application/javascript" | "application/ecmascript"
            if !start.contains(&0) =>
        {
            Kind::Text
        }
        kind if (kind.starts_with("text/") || kind.ends_with("+json")) && !binary => Kind::Text,
        "" => {
            let webp = start.starts_with(b"RIFF") && start.get(8..12) == Some(b"WEBP");
            let picture = [&b"\x89PNG"[..], b"\xFF\xD8\xFF", b"GIF8"]
                .iter()
                .any(|mark| start.starts_with(mark));
            match (picture || webp, binary, markup) {
                (true, ..) => Kind::Picture,
                (_, true, _) => Kind::File,
                (_, _, true) => Kind::Page,
                _ => Kind::Text,
            }
        }
        _ => Kind::File,
    }
}

/// The page that shows something that was loaded, unless it is something that cannot be shown.
pub fn document(content_type: &str, url: &str, body: &[u8], text: String) -> Option<String> {
    let name = url.split(['?', '#']).next().unwrap_or_default();
    let name = url::percent_decode(name.rsplit('/').next().unwrap_or_default());
    let name = escape(&name);
    Some(match kind_of(content_type, body) {
        Kind::Page => text,
        Kind::Picture => format!(
            "<!doctype html><title>{name}</title><body style='margin: 0; min-height: 100vh; display: flex; \
             align-items: center; justify-content: center; background: #0e0e0e'>\
             <img src=\"{}\" style='max-width: 100%; max-height: 100vh'>",
            escape(url)
        ),
        Kind::Text => format!(
            "<!doctype html><title>{name}</title><pre style='white-space: pre-wrap; overflow-wrap: break-word'>{}</pre>",
            escape(&text)
        ),
        Kind::File => return None,
    })
}

/// Fetches an `http`, `https` or `file` URL without any cookies.
pub fn fetch(target: &str) -> Result<Response> {
    load(Request::get(target), None, None)
}

/// Loads a document, following redirects. Cookies are kept in `profile` if there is one.
/// `initiator` is the page that asked for it, or `None` for an address someone typed.
pub fn load(
    request: Request,
    profile: Option<&Profile>,
    initiator: Option<&str>,
) -> Result<Response> {
    load_if(request, profile, initiator, &|_| true)
}

/// Like [`load`], only going where `allowed` says, redirects included.
fn load_if(
    mut request: Request,
    profile: Option<&Profile>,
    initiator: Option<&str>,
    allowed: &dyn Fn(&str) -> bool,
) -> Result<Response> {
    const MAX_REDIRECTS: usize = 10;
    if !allowed(&request.url) {
        return Err(Error::Network(format!("{}: blocked", request.url)));
    }
    if let Some(path) = request.url.strip_prefix("file://") {
        let path = url::percent_decode(path.split(['?', '#']).next().unwrap_or_default());
        let content_type = match path.rsplit('.').next() {
            Some(end) => type_of_ending(end),
            None => "",
        };
        return Ok(Response {
            content_type: content_type.to_owned(),
            body: std::fs::read(&path).map_err(|e| Error::Network(format!("{path}: {e}")))?,
            status: 200,
            disposition: None,
            url: request.url,
        });
    }
    // A document is asked for the way browsers ask for one.
    let has = |request: &Request, name: &str| {
        request
            .headers
            .iter()
            .any(|(own, _)| own.eq_ignore_ascii_case(name))
    };
    let site = match initiator {
        None => "none",
        Some(from) if policy::origin(from) == policy::origin(&request.url) => "same-origin",
        Some(from) if same_site(from, &request.url) => "same-site",
        Some(_) => "cross-site",
    };
    let navigation = [
        (
            "Accept",
            "text/html,application/xhtml+xml,application/xml;q=0.9,image/avif,image/webp,image/apng,*/*;q=0.8",
        ),
        ("Upgrade-Insecure-Requests", "1"),
        ("Sec-Fetch-Dest", "document"),
        ("Sec-Fetch-Mode", "navigate"),
        ("Sec-Fetch-Site", site),
    ];
    for (name, value) in navigation {
        if !has(&request, name) {
            request.headers.push((name.to_owned(), value.to_owned()));
        }
    }
    let mut own = true;
    for _ in 0..=MAX_REDIRECTS {
        if !allowed(&request.url) {
            break;
        }
        // Once another site has had a hand in it, the whole journey counts as coming from there.
        own &= initiator.is_none_or(|from| same_site(from, &request.url));
        if let Some(profile) = profile {
            let from = if own {
                From::SameSite
            } else {
                From::OtherSite {
                    safe: matches!(request.method.as_str(), "GET" | "HEAD"),
                }
            };
            profile.attach(&mut request, from);
        }
        let reply = send(&request)?;
        if let Some(profile) = profile {
            profile.keep(&reply);
        }
        let target = match reply.status {
            301 | 302 | 303 | 307 | 308 => reply.header("location"),
            _ => None,
        };
        let Some(target) = target.and_then(|target| url::resolve(&request.url, target)) else {
            return Ok(Response {
                content_type: reply.header("content-type").unwrap_or_default().to_owned(),
                status: reply.status,
                disposition: reply.header("content-disposition").map(str::to_owned),
                url: reply.url,
                body: reply.body,
            });
        };
        if reply.status == 303 || (reply.status < 303 && request.method == "POST") {
            request.method = "GET".to_owned();
            request.body = None;
            request.headers.retain(|(name, _)| {
                !["content-type", "origin"].contains(&name.to_ascii_lowercase().as_str())
            });
        }
        if policy::origin(&request.url) != policy::origin(&target) {
            // Whoever sent it here is not the one to answer for what comes next.
            for (name, value) in &mut request.headers {
                if name.eq_ignore_ascii_case("origin") {
                    "null".clone_into(value);
                }
            }
        }
        request.url = target;
    }
    Err(Error::Network(format!(
        "{}: redirected too often, or somewhere it may not go",
        request.url
    )))
}

/// Whether cookies go with a request.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Credentials {
    /// Never.
    Omit,
    /// Only to the page's own origin.
    #[default]
    SameOrigin,
    /// Wherever that is allowed.
    Include,
}

/// A request for a document, or one made on behalf of a script.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Request {
    /// The method, such as `GET`.
    pub method: String,
    /// The absolute URL.
    pub url: String,
    /// Header names and values.
    pub headers: Vec<(String, String)>,
    /// The request body, if it has one.
    pub body: Option<Vec<u8>>,
    /// Whether cookies go with it.
    pub credentials: Credentials,
    /// Whether the reply may go on for as long as it likes.
    pub streams: bool,
    /// Ends it.
    pub stop: Stop,
}

/// Ends a request that is under way.
#[derive(Debug, Clone, Default)]
pub struct Stop(Arc<Mutex<Stopped>>);

#[derive(Debug, Default)]
struct Stopped {
    yes: bool,
    running: Option<Child>,
}

// Whether a request can be ended is no part of what it asks for.
impl PartialEq for Stop {
    fn eq(&self, _: &Self) -> bool {
        true
    }
}

impl Eq for Stop {}

impl Stop {
    fn lock(&self) -> std::sync::MutexGuard<'_, Stopped> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Ends the request, and whatever it would go on with.
    pub fn stop(&self) {
        let mut state = self.lock();
        state.yes = true;
        if let Some(child) = &mut state.running {
            let _ = child.kill();
        }
    }

    /// Whether it has been ended.
    pub fn is_stopped(&self) -> bool {
        self.lock().yes
    }

    fn run(&self, mut child: Child) {
        let mut state = self.lock();
        if state.yes {
            let _ = child.kill();
        }
        if let Some(mut before) = state.running.replace(child) {
            let _ = before.kill();
            let _ = before.wait();
        }
    }

    /// Ends what is running now.
    fn end(&self) {
        if let Some(mut child) = self.lock().running.take() {
            let _ = child.kill();
            let _ = child.wait();
        }
    }

    /// Waits for what is running to end. Returns whether it went well.
    fn finish(&self) -> bool {
        let child = self.lock().running.take();
        child.is_some_and(|mut child| child.wait().is_ok_and(|status| status.success()))
    }
}

impl Request {
    /// A plain request for what is at an address.
    pub fn get(url: &str) -> Self {
        Self {
            method: "GET".to_owned(),
            url: url.to_owned(),
            ..Self::default()
        }
    }

    /// A form sent to an address by the page at `from`.
    pub fn post(url: &str, content_type: &str, body: Vec<u8>, from: &str) -> Self {
        let origin = policy::origin(from).unwrap_or_else(|| "null".to_owned());
        Self {
            method: "POST".to_owned(),
            url: url.to_owned(),
            headers: vec![
                ("Content-Type".to_owned(), content_type.to_owned()),
                ("Origin".to_owned(), origin),
            ],
            body: Some(body),
            credentials: Credentials::Include,
            ..Self::default()
        }
    }
}

/// A response with everything a script may ask about.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Reply {
    /// The HTTP status.
    pub status: u16,
    /// The URL that was asked.
    pub url: String,
    /// Header names, lowercased, and values.
    pub headers: Vec<(String, String)>,
    /// The raw bytes.
    pub body: Vec<u8>,
}

impl Reply {
    /// The value of a header, by lowercase name.
    pub fn header(&self, name: &str) -> Option<&str> {
        self.headers
            .iter()
            .find(|(key, _)| key == name)
            .map(|(_, value)| value.as_str())
    }
}

/// A reply whose body may still be arriving.
pub struct Opened {
    /// What is known of it: everything, or everything but the body.
    pub reply: Reply,
    rest: Option<Box<dyn Read + Send>>,
}

impl std::convert::From<Reply> for Opened {
    fn from(reply: Reply) -> Self {
        Self { reply, rest: None }
    }
}

impl AsRef<Reply> for Opened {
    fn as_ref(&self) -> &Reply {
        &self.reply
    }
}

impl AsRef<Reply> for Reply {
    fn as_ref(&self) -> &Reply {
        self
    }
}

impl Opened {
    /// Waits for the whole body. One that breaks off is taken as far as it came.
    pub fn whole(mut self) -> Reply {
        if let Some(mut rest) = self.rest.take() {
            let _ = rest.read_to_end(&mut self.reply.body);
        }
        self.reply
    }

    /// Reads the body as it arrives, handing over every part until `take` refuses one.
    pub fn read(
        mut self,
        mut take: impl FnMut(Vec<u8>) -> bool,
    ) -> std::result::Result<(), String> {
        let body = std::mem::take(&mut self.reply.body);
        if !body.is_empty() && !take(body) {
            return Ok(());
        }
        let Some(mut rest) = self.rest.take() else {
            return Ok(());
        };
        let mut part = vec![0; 64 * 1024];
        loop {
            match rest.read(&mut part) {
                Ok(0) => return Ok(()),
                Ok(count) if !take(part[..count].to_vec()) => return Ok(()),
                Ok(_) => {}
                Err(error) => return Err(error.to_string()),
            }
        }
    }
}

/// The body of a reply on its way from `curl`.
struct Arriving {
    output: ChildStdout,
    report: BufReader<ChildStderr>,
    stop: Stop,
    /// What `curl` reads the headers from.
    _headers: Option<PrivateFile>,
    over: bool,
}

impl Read for Arriving {
    fn read(&mut self, into: &mut [u8]) -> std::io::Result<usize> {
        if self.over {
            return Ok(0);
        }
        let count = self.output.read(into)?;
        if count > 0 {
            return Ok(count);
        }
        self.over = true;
        if self.stop.finish() {
            return Ok(0);
        }
        let mut report = Vec::new();
        let _ = self.report.read_to_end(&mut report);
        let report = String::from_utf8_lossy(&report).into_owned();
        Err(std::io::Error::other(reason(&report).to_owned()))
    }
}

impl Drop for Arriving {
    fn drop(&mut self) {
        if !self.over {
            self.stop.end();
        }
    }
}

/// What `curl` says went wrong.
fn reason(report: &str) -> &str {
    report
        .lines()
        .find(|line| line.starts_with("curl:"))
        .unwrap_or("no response")
}

/// Sends one HTTP request without following redirects, and waits for all of the reply.
pub fn send(request: &Request) -> Result<Reply> {
    Ok(open(request)?.whole())
}

/// Sends one HTTP request without following redirects, and waits for the reply to begin.
///
/// Anything in the request that is not well formed is refused, because it
/// comes from a script and ends up on a command line.
pub fn open(request: &Request) -> Result<Opened> {
    let refuse = |what: &str| Err(Error::Network(format!("{}: {what}", request.url)));
    if !(request.url.starts_with("http://") || request.url.starts_with("https://")) {
        return refuse("only http and https can be requested");
    }
    if request.method.is_empty() || !request.method.bytes().all(|b| b.is_ascii_uppercase()) {
        return refuse("invalid method");
    }
    let mut command = Command::new("curl");
    command
        .args(["--silent", "--show-error", "--compressed", "--globoff"])
        .args(["--proto", "=http,https", "--user-agent", user_agent()])
        .args(["--no-buffer", "--suppress-connect-headers"])
        .args(["--dump-header", "/dev/stderr"]);
    match request.streams {
        true => command.args(["--connect-timeout", TIMEOUT_SECONDS]),
        false => command.args(["--max-time", TIMEOUT_SECONDS, "--max-filesize", MAX_BYTES]),
    };
    match request.method.as_str() {
        "HEAD" => command.arg("--head"),
        method => command.args(["--request", method]),
    };
    let mut headers = String::new();
    // What every request of a browser says of it, unless the request says otherwise.
    let has = |name: &str| {
        request
            .headers
            .iter()
            .any(|(own, _)| own.eq_ignore_ascii_case(name))
    };
    let mut usual = vec![("Accept-Language", LANGUAGES.to_owned())];
    if request.url.starts_with("https://") {
        usual.push(("sec-ch-ua", brands()));
        usual.push(("sec-ch-ua-mobile", "?0".to_owned()));
        usual.push(("sec-ch-ua-platform", format!("\"{}\"", platform())));
    }
    for (name, value) in usual.into_iter().filter(|(name, _)| !has(name)) {
        headers.push_str(&format!("{name}: {value}\n"));
    }
    for (name, value) in &request.headers {
        let token = !name.is_empty()
            && name
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"!#$%&'*+-.^_`|~".contains(&b));
        if !token || value.bytes().any(|b| b < b' ' && b != b'\t') {
            return refuse("invalid header");
        }
        // With nothing after the colon `curl` would leave the header out.
        if value.is_empty() {
            headers.push_str(&format!("{name};\n"));
        } else {
            headers.push_str(&format!("{name}: {value}\n"));
        }
    }
    // Headers may hold secrets, and other people on the machine can read command lines. They
    // go through a pipe, or through a file nobody else can read when the body needs the pipe.
    let mut kept = None;
    let input = match &request.body {
        Some(body) => {
            let file = PrivateFile::create(headers.as_bytes())?;
            command.arg("--header").arg(file.argument());
            kept = Some(file);
            body.clone()
        }
        None => {
            command.args(["--header", "@-"]);
            headers.into_bytes()
        }
    };
    if request.body.is_some() {
        command.args(["--data-binary", "@-"]);
        if !request
            .headers
            .iter()
            .any(|(name, _)| name.eq_ignore_ascii_case("content-type"))
        {
            // Otherwise curl claims the body is a form.
            command.args(["--header", "Content-Type:"]);
        }
    }
    let mut child = command
        .arg("--")
        .arg(&request.url)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| Error::Network(format!("could not run curl: {e}")))?;
    let failed = || Error::Network(format!("{}: could not talk to curl", request.url));
    let (stdin, output, report) = (child.stdin.take(), child.stdout.take(), child.stderr.take());
    request.stop.run(child);
    let mut arriving = Arriving {
        output: output.ok_or_else(failed)?,
        report: BufReader::new(report.ok_or_else(failed)?),
        stop: request.stop.clone(),
        _headers: kept,
        over: false,
    };
    if let Some(mut stdin) = stdin {
        // On a thread of its own, so that neither side can block on a full pipe.
        std::thread::spawn(move || {
            let _ = std::io::Write::write_all(&mut stdin, &input);
        });
    }
    // The headers are over at the empty line after those of the last response.
    let mut head = String::new();
    loop {
        let mut line = Vec::new();
        let count = arriving.report.read_until(b'\n', &mut line);
        let ended = !count.is_ok_and(|count| count > 0);
        let line = String::from_utf8_lossy(&line);
        head.push_str(&line);
        let blank = line.trim_end().is_empty();
        if ended || (blank && parse_reply(&request.url, &head, Vec::new()).is_some_and(is_final)) {
            break;
        }
    }
    let reply = parse_reply(&request.url, &head, Vec::new())
        .ok_or_else(|| Error::Network(format!("{}: {}", request.url, reason(&head))))?;
    Ok(Opened {
        reply,
        rest: Some(Box::new(arriving)),
    })
}

/// Whether no other response to the same request follows.
fn is_final(reply: Reply) -> bool {
    !(100..200).contains(&reply.status)
}

/// A temporary file that only this user can read, removed when it is dropped.
struct PrivateFile(std::path::PathBuf);

impl PrivateFile {
    fn create(content: &[u8]) -> Result<Self> {
        use std::io::Write;
        let failed = |e: std::io::Error| Error::Network(format!("temporary file: {e}"));
        let mut random = [0u8; 16];
        std::fs::File::open("/dev/urandom")
            .and_then(|mut source| source.read_exact(&mut random))
            .map_err(failed)?;
        let name: String = random.iter().map(|byte| format!("{byte:02x}")).collect();
        let path = std::env::temp_dir().join(format!("wavelength-{name}"));
        let mut options = std::fs::OpenOptions::new();
        options.write(true).create_new(true);
        #[cfg(unix)]
        std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
        let mut file = options.open(&path).map_err(failed)?;
        let kept = Self(path);
        file.write_all(content).map_err(failed)?;
        Ok(kept)
    }

    /// What `curl` is told, to read it.
    fn argument(&self) -> std::ffi::OsString {
        let mut argument = std::ffi::OsString::from("@");
        argument.push(&self.0);
        argument
    }
}

impl Drop for PrivateFile {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0);
    }
}

/// Reads the last block of headers in what curl reported.
fn parse_reply(url: &str, report: &str, body: Vec<u8>) -> Option<Reply> {
    let lines: Vec<&str> = report.lines().map(str::trim_end).collect();
    // Interim responses such as `100 Continue` come first.
    let start = lines.iter().rposition(|line| line.starts_with("HTTP/"))?;
    let status = lines[start].split_whitespace().nth(1)?.parse().ok()?;
    let headers = lines[start + 1..]
        .iter()
        .take_while(|line| !line.is_empty())
        .filter_map(|line| line.split_once(':'))
        .map(|(name, value)| (name.trim().to_ascii_lowercase(), value.trim().to_owned()))
        .collect();
    Some(Reply {
        status,
        url: url.to_owned(),
        headers,
        body,
    })
}

/// How many requests [`fetch_all`] runs at once.
const PARALLEL_FETCHES: usize = 8;

/// Fetches several URLs at once without cookies. Each maps to its bytes, or to `None` if it
/// could not be loaded.
pub fn fetch_all(targets: &[String]) -> HashMap<String, Option<Vec<u8>>> {
    fetch_all_for(targets, None, None)
}

/// Fetches several URLs at once for a page, with its cookies where they belong to its site.
/// A page from the web gets no local files, and nothing from a private network it is not on.
pub fn fetch_all_for(
    targets: &[String],
    profile: Option<&Profile>,
    page: Option<&str>,
) -> HashMap<String, Option<Vec<u8>>> {
    let next = AtomicUsize::new(0);
    let results = Mutex::new(HashMap::new());
    std::thread::scope(|scope| {
        for _ in 0..PARALLEL_FETCHES.min(targets.len()) {
            scope.spawn(|| {
                // Each worker takes the next URL nobody has started on.
                while let Some(target) = targets.get(next.fetch_add(1, Ordering::Relaxed)) {
                    let own = page.filter(|from| same_site(from, target));
                    let allowed = |url: &str| {
                        page.is_none_or(|page| {
                            policy::origin(page).is_none() || policy::may_request(page, url)
                        })
                    };
                    let request = Request::get(target);
                    let loaded = load_if(request, own.and(profile), own, &allowed);
                    let body = loaded.ok().map(|response| response.body);
                    if let Ok(mut results) = results.lock() {
                        results.insert(target.clone(), body);
                    }
                }
            });
        }
    });
    results
        .into_inner()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_is_loaded_is_shown_as_what_it_is() {
        let cases: &[(&str, &[u8], Kind)] = &[
            ("text/html; charset=utf-8", b"hello", Kind::Page),
            ("", b" <!doctype html>", Kind::Page),
            ("", b"", Kind::Page),
            ("", b"[package]", Kind::Text),
            ("", b"\x89PNG\r\n", Kind::Picture),
            ("", b"a\0b", Kind::File),
            ("image/svg+xml", b"<svg/>", Kind::Page),
            ("IMAGE/PNG", b"", Kind::Picture),
            ("application/json", b"{}", Kind::Text),
            ("text/plain", b"a < b", Kind::Text),
            ("text/plain", b"a\0b", Kind::File),
            ("application/pdf", b"", Kind::File),
            ("text/html", b"%PDF-1.7 <b>", Kind::File),
            ("application/zip", b"PK", Kind::File),
        ];
        for (content_type, body, kind) in cases {
            assert_eq!(
                kind_of(content_type, body),
                *kind,
                "{content_type} {body:?}"
            );
        }
        let text = response("text/plain", b"<b>&").document();
        assert!(text.is_some_and(|html| html.contains("&lt;b&gt;&amp;")));
        assert_eq!(response("application/pdf", b"%PDF-1.7").document(), None);
    }

    fn response(content_type: &str, body: &[u8]) -> Response {
        Response {
            status: 200,
            disposition: None,
            url: String::new(),
            content_type: content_type.to_owned(),
            body: body.to_vec(),
        }
    }

    #[test]
    fn text_follows_the_declared_charset() {
        assert_eq!(
            response("text/html; charset=UTF-8", "é".as_bytes()).text(),
            "é"
        );
        assert_eq!(
            response("text/html; charset=ISO-8859-1", &[0xE9]).text(),
            "é"
        );
        assert_eq!(response("text/html", &[0xE9]).text(), "é");
        assert_eq!(response("text/html", "é".as_bytes()).text(), "é");
    }

    #[test]
    fn requests_that_could_confuse_curl_are_refused() {
        let request = |method: &str, url: &str, header: (&str, &str)| Request {
            method: method.to_owned(),
            url: url.to_owned(),
            headers: vec![(header.0.to_owned(), header.1.to_owned())],
            body: None,
            credentials: Credentials::Omit,
            ..Request::default()
        };
        let fine = ("x-a", "b");
        for bad in [
            request("GET", "file:///etc/passwd", fine),
            request("GET -o x", "https://example.com/", fine),
            request("GET", "https://example.com/", ("@/etc/passwd", "")),
            request("GET", "https://example.com/", ("x", "a\r\nHost: evil")),
        ] {
            assert!(send(&bad).is_err(), "{bad:?}");
        }
    }

    #[test]
    fn the_last_header_block_is_the_reply() {
        let report =
            "HTTP/1.1 100 Continue\r\n\r\nHTTP/2 201 \r\nContent-Type: a/b\r\nX: 1:2\r\n\r\n";
        let reply = parse_reply("u", report, b"x".to_vec()).unwrap_or_default();
        assert_eq!(reply.status, 201);
        assert_eq!(reply.header("content-type"), Some("a/b"));
        assert_eq!(reply.header("x"), Some("1:2"));
        assert_eq!(parse_reply("u", "curl: (6) no host", Vec::new()), None);
    }

    #[test]
    fn pages_from_the_web_get_no_local_files() {
        let file = concat!("file://", env!("CARGO_MANIFEST_DIR"), "/Cargo.toml").to_owned();
        let targets = [file.clone(), "http://127.0.0.1:9/".to_owned()];
        let from_web = fetch_all_for(&targets, None, Some("https://example.com/"));
        assert!(from_web.values().all(Option::is_none));
        let from_disk = fetch_all_for(&targets, None, Some("file:///x.html"));
        assert!(from_disk[&file].is_some());
    }

    #[test]
    fn local_files_load_and_other_schemes_are_refused() -> Result<()> {
        let manifest = concat!("file://", env!("CARGO_MANIFEST_DIR"), "/Cargo.toml");
        assert!(fetch(manifest)?.text().contains("[package]"));
        assert!(matches!(
            fetch("ftp://example.com/x"),
            Err(Error::Network(_))
        ));
        assert!(matches!(
            fetch("file:///no/such/file"),
            Err(Error::Network(_))
        ));

        let targets = [manifest.to_owned(), "file:///no/such/file".to_owned()];
        let fetched = fetch_all(&targets);
        assert!(
            fetched[manifest]
                .as_ref()
                .is_some_and(|body| !body.is_empty())
        );
        assert_eq!(fetched["file:///no/such/file"], None);
        Ok(())
    }

    #[test]
    fn the_browser_says_what_it_is_like_and_what_it_is() {
        assert!(chrome_version() >= 157);
        let agent = user_agent();
        assert!(agent.starts_with("Mozilla/5.0 ("), "{agent}");
        assert!(agent.contains(&format!(
            "Chrome/{}.0.0.0 Safari/537.36 Wavelength/",
            chrome_version()
        )));
        assert!(brands().starts_with(&format!("\"Chromium\";v=\"{}\"", chrome_version())));
    }
}
