//! Fetching pages and their resources.
//!
//! HTTP and HTTPS go through the system's `curl` program, which keeps TLS and
//! the rest of the network stack out of this crate. Requests carry a generic
//! user agent and no cookies, and nothing is stored between them.

use std::collections::HashMap;
use std::process::{Command, Stdio};
use std::sync::Mutex;
use std::sync::atomic::{AtomicUsize, Ordering};

use crate::cookies::{From, same_site};
use crate::error::{Error, Result};
use crate::policy;
use crate::profile::Profile;
use crate::url;

/// The user agent sent with every request. It names the engine and nothing about the machine.
/// The compatibility tokens are what font services look for before they send WOFF2.
pub const USER_AGENT: &str = concat!(
    "Mozilla/5.0 AppleWebKit/537.36 (KHTML, like Gecko) Chrome/140.0.0.0 Safari/537.36 wavelength/",
    env!("CARGO_PKG_VERSION")
);

const TIMEOUT_SECONDS: &str = "30";
const MAX_BYTES: &str = "33554432";

/// A fetched resource.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Response {
    /// The URL the content came from, after any redirects.
    pub url: String,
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
            Some("png") => "image/png",
            Some("css") => "text/css",
            _ => "text/html; charset=utf-8",
        };
        return Ok(Response {
            content_type: content_type.to_owned(),
            body: std::fs::read(&path).map_err(|e| Error::Network(format!("{path}: {e}")))?,
            url: request.url,
        });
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

/// Sends one HTTP request without following redirects.
///
/// Anything in the request that is not well formed is refused, because it
/// comes from a script and ends up on a command line.
pub fn send(request: &Request) -> Result<Reply> {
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
        .args(["--max-time", TIMEOUT_SECONDS, "--max-filesize", MAX_BYTES])
        .args(["--proto", "=http,https", "--user-agent", USER_AGENT])
        .args(["--dump-header", "/dev/stderr"]);
    match request.method.as_str() {
        "HEAD" => command.arg("--head"),
        method => command.args(["--request", method]),
    };
    let mut headers = String::new();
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
    let stdin = child.stdin.take();
    let output = std::thread::scope(|scope| {
        if let Some(mut stdin) = stdin {
            let input = &input;
            // On a thread of its own, so that neither side can block on a full pipe.
            scope.spawn(move || {
                let _ = std::io::Write::write_all(&mut stdin, input);
            });
        }
        child.wait_with_output()
    })
    .map_err(|e| Error::Network(format!("could not run curl: {e}")))?;
    drop(kept);
    let report = String::from_utf8_lossy(&output.stderr);
    parse_reply(&request.url, &report, output.stdout).ok_or_else(|| {
        let reason = report
            .lines()
            .find(|line| line.starts_with("curl:"))
            .unwrap_or("no response");
        Error::Network(format!("{}: {reason}", request.url))
    })
}

/// A temporary file that only this user can read, removed when it is dropped.
struct PrivateFile(std::path::PathBuf);

impl PrivateFile {
    fn create(content: &[u8]) -> Result<Self> {
        use std::io::{Read, Write};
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

    fn response(content_type: &str, body: &[u8]) -> Response {
        Response {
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
}
