//! Atlas, the person's own service for their network and job search, as a side panel: what
//! it knows about the page, saving the page to it, asking about the page, and its results in
//! the address bar.
//!
//! The browser signs in as a device of its own, with a code the person approves in Atlas. It
//! never sees a password. The token it gets is kept in the system's keychain and nowhere else,
//! and only goes to the Atlas the person connected. Its address is set on each computer, so
//! nothing about it is part of the program.

use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::time::{Duration, Instant};

use crate::json::Json;
use crate::net::{self, Request};
use crate::session::escape;

/// Set this to the address of Atlas, in the place of the one kept on disk.
pub const ATLAS_ENV: &str = "WAVELENGTH_ATLAS";
const FILE: &str = "atlas.txt";
const EXCLUDED: &str = "atlas-excluded.txt";
/// What the address of a command on the panel starts with.
pub const COMMAND: &str = "wavelength://atlas/";
/// How long after a page shows its context is asked for, and after typing stops, results.
const CONTEXT_PAUSE: Duration = Duration::from_millis(200);
const SEARCH_PAUSE: Duration = Duration::from_millis(120);
/// How much of a page's text goes with a question.
const MOST_TEXT: usize = 30_000;
const MOST_NOTE: usize = 5_000;

/// Hosts whose pages are never sent: where people bank, see doctors and read mail.
const PRIVATE_WORDS: &[&str] = &[
    "bank",
    "banking",
    "chase",
    "wellsfargo",
    "bankofamerica",
    "capitalone",
    "schwab",
    "fidelity",
    "vanguard",
    "paypal",
    "venmo",
    "americanexpress",
    "mychart",
    "health",
    "patient",
    "pharmacy",
    "medical",
    "clinic",
    "hospital",
    "mail",
    "outlook",
    "proton",
    "icloud",
    "tax",
    "irs",
    "1password",
    "bitwarden",
    "lastpass",
];

/// Whether a host is one where people bank, see doctors or read mail, by the words in its name.
pub(crate) fn is_sensitive(host: &str) -> bool {
    host.split(['.', '-'])
        .any(|word| PRIVATE_WORDS.contains(&word))
}

/// Where the browser keeps the address of Atlas and the sites that are not sent.
fn folder() -> Option<PathBuf> {
    crate::disk::folder()
}

/// The address of Atlas, if one was set.
fn configured() -> Option<String> {
    if let Ok(address) = std::env::var(ATLAS_ENV) {
        return accepted(&address);
    }
    let text = std::fs::read_to_string(folder()?.join(FILE)).ok()?;
    accepted(text.trim())
}

/// An address of Atlas as it is kept: its origin, if it is one that a token may go to. Only
/// addresses on this computer or its network may go without encryption.
pub fn accepted(address: &str) -> Option<String> {
    let address = address.trim();
    let address = match address.contains("://") {
        true => address.to_owned(),
        false => crate::url::from_input(address),
    };
    let origin = crate::policy::origin(&address)?;
    let safe = origin.starts_with("https://") || crate::policy::is_private(&origin);
    safe.then_some(origin)
}

/// The token of a device, as the system keeps secrets.
mod keychain {
    #[cfg(not(test))]
    use std::io::Write;
    #[cfg(not(test))]
    use std::process::{Command, Stdio};

    #[cfg(not(test))]
    const SERVICE: &str = "Wavelength Atlas";
    #[cfg(not(test))]
    const TOOL: &str = "/usr/bin/security";

    /// Whether a text can go to the keychain tool as it is, without quoting that could break.
    pub fn plain(text: &str) -> bool {
        !text.is_empty()
            && text
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"-_.~:/[]".contains(&b))
    }

    /// In tests, secrets are kept in memory and the system's keychain is left alone.
    #[cfg(test)]
    static KEPT: std::sync::Mutex<Vec<(String, String)>> = std::sync::Mutex::new(Vec::new());

    #[cfg(test)]
    fn kept() -> std::sync::MutexGuard<'static, Vec<(String, String)>> {
        KEPT.lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    /// Keeps a token for an Atlas. Returns whether it is kept.
    pub fn store(account: &str, token: &str) -> bool {
        if !plain(account) || !plain(token) {
            return false;
        }
        #[cfg(test)]
        {
            let mut kept = kept();
            kept.retain(|(name, _)| name != account);
            kept.push((account.to_owned(), token.to_owned()));
            true
        }
        #[cfg(not(test))]
        {
            // The token goes in through the tool's input, so that no list of running
            // programs shows it.
            let started = Command::new(TOOL)
                .arg("-i")
                .stdin(Stdio::piped())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .spawn();
            let Ok(mut child) = started else {
                return false;
            };
            if let Some(mut input) = child.stdin.take() {
                let line = format!(
                    "add-generic-password -U -s \"{SERVICE}\" -a \"{account}\" -w \"{token}\"\n"
                );
                let _ = input.write_all(line.as_bytes());
            }
            let stored = child.wait().is_ok_and(|status| status.success());
            stored && read(account).as_deref() == Some(token)
        }
    }

    /// The token kept for an Atlas.
    pub fn read(account: &str) -> Option<String> {
        if !plain(account) {
            return None;
        }
        #[cfg(test)]
        {
            let kept = kept();
            kept.iter()
                .find(|(name, _)| name == account)
                .map(|(_, token)| token.clone())
        }
        #[cfg(not(test))]
        {
            let output = Command::new(TOOL)
                .args(["find-generic-password", "-s", SERVICE, "-a", account, "-w"])
                .stderr(Stdio::null())
                .output()
                .ok()?;
            let token = String::from_utf8(output.stdout).ok()?;
            let token = token.trim().to_owned();
            (output.status.success() && plain(&token)).then_some(token)
        }
    }

    /// Forgets the token kept for an Atlas.
    pub fn forget(account: &str) {
        if !plain(account) {
            return;
        }
        #[cfg(test)]
        kept().retain(|(name, _)| name != account);
        #[cfg(not(test))]
        {
            let _ = Command::new(TOOL)
                .args(["delete-generic-password", "-s", SERVICE, "-a", account])
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .status();
        }
    }
}

/// What a request to Atlas came to: its status and what it said.
type Answer = Result<(u16, Json), String>;

/// Asks Atlas something.
fn call(base: &str, token: Option<&str>, method: &str, path: &str, body: Option<&Json>) -> Answer {
    let body = body.map(|body| ("application/json".to_owned(), body.write().into_bytes()));
    call_with(base, token, method, path, body)
}

/// A form with files in it, as `multipart/form-data`: what kind it says it is, and its bytes.
fn form(fields: &[(&str, String)], files: &[(&str, &str, &[u8])]) -> (String, Vec<u8>) {
    // A line no field or file holds, so that none can end a part early.
    let holds = |mark: &str| {
        let within = |bytes: &[u8]| {
            bytes
                .windows(mark.len())
                .any(|part| part == mark.as_bytes())
        };
        fields.iter().any(|(_, value)| within(value.as_bytes()))
            || files.iter().any(|(_, _, bytes)| within(bytes))
    };
    let mut boundary = "wavelength-form-7d3f9a1c".to_owned();
    while holds(&boundary) {
        boundary.push('x');
    }
    let plain = |text: &str| text.replace(['"', '\r', '\n'], "");
    let mut body = Vec::new();
    for (name, value) in fields {
        let head = format!(
            "--{boundary}\r\nContent-Disposition: form-data; name=\"{}\"\r\n\r\n",
            plain(name)
        );
        body.extend(head.as_bytes());
        body.extend(value.as_bytes());
        body.extend(b"\r\n");
    }
    for (name, kind, bytes) in files {
        let head = format!(
            "--{boundary}\r\nContent-Disposition: form-data; name=\"files\"; filename=\"{}\"\r\nContent-Type: {}\r\n\r\n",
            plain(name),
            plain(kind)
        );
        body.extend(head.as_bytes());
        body.extend(*bytes);
        body.extend(b"\r\n");
    }
    body.extend(format!("--{boundary}--\r\n").as_bytes());
    (format!("multipart/form-data; boundary={boundary}"), body)
}

/// Asks Atlas something, with a body of any kind.
fn call_with(
    base: &str,
    token: Option<&str>,
    method: &str,
    path: &str,
    body: Option<(String, Vec<u8>)>,
) -> Answer {
    let (kind, body) = body.unzip();
    let mut request = Request {
        method: method.to_owned(),
        url: format!("{base}{path}"),
        body,
        // Only the following of an answer waits on purpose.
        streams: path.contains("wait="),
        ..Request::default()
    };
    request
        .headers
        .push(("Accept".to_owned(), "application/json".to_owned()));
    if let Some(kind) = kind {
        request.headers.push(("Content-Type".to_owned(), kind));
    }
    if let Some(token) = token {
        let value = format!("Bearer {token}");
        request.headers.push(("Authorization".to_owned(), value));
    }
    // Errors from the network name the address, never what was sent.
    let reply = net::send(&request).map_err(|_| "Atlas could not be reached.".to_owned())?;
    let text = String::from_utf8_lossy(&reply.body);
    let json = Json::parse(&text).unwrap_or(Json::Null);
    Ok((reply.status, json))
}

/// The message an answer that went wrong carries, as it is to be shown.
fn trouble(json: &Json, status: u16) -> String {
    match json.text("error") {
        "" => format!("Atlas answered {status}."),
        message => message.to_owned(),
    }
}

/// What happened with a request made on a thread of its own.
#[derive(Debug)]
enum Event {
    Code(Result<Json, String>),
    Token(Result<Json, String>),
    Me(Json),
    Context(String, Json),
    Done(Result<String, String>),
    Asked(Result<Json, String>),
    Turn(Json),
    Search(String, Json),
    /// What Atlas has staged for this browser to do.
    Actions(Json),
    Unauthorized,
}

/// Where signing in has got to.
#[derive(Debug, Clone, PartialEq)]
enum Signing {
    Out,
    /// Waiting for the person to approve a code.
    Waiting {
        user_code: String,
        link: String,
    },
    In,
}

/// What a question about a page has come to.
#[derive(Debug, Clone, Default, PartialEq)]
struct Asking {
    conversation: Option<String>,
    turn: Option<String>,
    question: String,
    text: String,
    status: String,
    /// What the model is doing or has done: what each step is called, and whether it is over.
    phases: Vec<(String, bool)>,
    /// The pages the answer drew on: what each is called, and where it is.
    sources: Vec<(String, String)>,
    /// Whether a picture of the page went with the question.
    pictured: bool,
}

/// A result of Atlas for the address bar: where it leads, what it is called and what it is.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Found {
    /// Where it leads.
    pub url: String,
    /// What it is called.
    pub title: String,
    /// What it is.
    pub kind: String,
}

/// What the browser needs of a page to work with it in Atlas.
#[derive(Debug, Clone, Default)]
pub struct Shown {
    /// Its address.
    pub url: String,
    /// Its title.
    pub title: String,
    /// What is selected of it.
    pub selection: String,
    /// Its text.
    pub text: String,
    /// A picture of it as it is shown, as a PNG file, where the person asked for one to be sent.
    pub picture: Option<Vec<u8>>,
}

/// The largest picture that is sent with a question, in bytes.
const MOST_PICTURE: usize = 10 * 1024 * 1024;

/// What Atlas has staged for the browser to do.
#[derive(Debug, Clone, PartialEq)]
enum Deed {
    /// Pages to open, behind the page shown if `background`.
    Open { urls: Vec<String>, background: bool },
    /// Something to tell the person, with a page it is about.
    Notify {
        title: String,
        body: String,
        url: Option<String>,
    },
}

/// Something staged, as it came.
#[derive(Debug, Clone, PartialEq)]
struct Staged {
    id: String,
    deed: Deed,
    /// Whether an agent staged it, and not the person in Atlas.
    by_agent: bool,
    /// Until when it is this browser's to do.
    held_until: Instant,
}

/// How long a staged thing is this browser's to do, with room to say what came of it.
const LEASE: Duration = Duration::from_secs(100);
/// The most staged things and notices kept waiting for the person.
const MOST_WAITING: usize = 20;

/// What is written inside a line of an answer: bold, emphasis, code and links, as marks in
/// text that is otherwise shown as it is. Everything is escaped first, so that nothing an
/// answer holds is ever more than these few elements.
fn inline_markdown(text: &str) -> String {
    let text = escape(text);
    let mut out = String::with_capacity(text.len() + 16);
    let mut rest = text.as_str();
    // Whether bold, emphasis and code are open.
    let (mut bold, mut emphasis, mut code) = (false, false, false);
    while let Some(c) = rest.chars().next() {
        let after = &rest[c.len_utf8()..];
        if c == '`' {
            out.push_str(if code { "</code>" } else { "<code>" });
            code = !code;
            rest = after;
        } else if code {
            out.push(c);
            rest = after;
        } else if let Some(more) = rest.strip_prefix("**").or_else(|| rest.strip_prefix("__")) {
            out.push_str(if bold { "</b>" } else { "<b>" });
            bold = !bold;
            rest = more;
        } else if c == '*' {
            // A star by itself, with spaces around it, is a star.
            let opens = !emphasis
                && after
                    .chars()
                    .next()
                    .is_some_and(|next| !next.is_whitespace());
            if opens || emphasis {
                out.push_str(if emphasis { "</i>" } else { "<i>" });
                emphasis = !emphasis;
            } else {
                out.push(c);
            }
            rest = after;
        } else if c == '['
            && let Some((label, more)) = after.split_once("](")
            && let Some((address, more)) = more.split_once(')')
            && !label.contains('[')
            && !label.contains('\n')
        {
            // The address was escaped with the rest; only those of the web become links.
            let plain = address.replace("&amp;", "&");
            match may_open(&plain) && !address.contains(['"', '\'', ' ', '<']) {
                true => out.push_str(&format!("<a class=link href=\"{address}\">{label}</a>")),
                false => out.push_str(label),
            }
            rest = more;
        } else {
            out.push(c);
            rest = after;
        }
    }
    for (open, end) in [(code, "</code>"), (emphasis, "</i>"), (bold, "</b>")] {
        if open {
            out.push_str(end);
        }
    }
    out
}

/// An answer as it is shown: its Markdown as headings, lists, paragraphs and code.
fn markdown(text: &str) -> String {
    let mut out = String::new();
    // The list that is open, if one is, and the paragraph being gathered.
    let mut list: Option<&str> = None;
    let mut paragraph: Vec<&str> = Vec::new();
    let mut fenced: Option<String> = None;
    let close = |out: &mut String, list: &mut Option<&str>, paragraph: &mut Vec<&str>| {
        if !paragraph.is_empty() {
            out.push_str(&format!(
                "<p>{}</p>",
                inline_markdown(&paragraph.join("\n"))
            ));
            paragraph.clear();
        }
        if let Some(kind) = list.take() {
            out.push_str(&format!("</{kind}>"));
        }
    };
    for line in text.lines() {
        if let Some(code) = &mut fenced {
            if line.trim_start().starts_with("```") {
                out.push_str(&format!(
                    "<pre>{}</pre>",
                    escape(code.trim_end_matches('\n'))
                ));
                fenced = None;
            } else {
                code.push_str(line);
                code.push('\n');
            }
            continue;
        }
        let trimmed = line.trim_start();
        if trimmed.starts_with("```") {
            close(&mut out, &mut list, &mut paragraph);
            fenced = Some(String::new());
            continue;
        }
        let hashes = trimmed.chars().take_while(|c| *c == '#').count();
        let numbered = trimmed.split_once(". ").filter(|(number, _)| {
            !number.is_empty() && number.len() <= 3 && number.chars().all(|c| c.is_ascii_digit())
        });
        let bullet = ["* ", "- ", "+ ", "• "]
            .iter()
            .find_map(|mark| trimmed.strip_prefix(mark));
        if trimmed.is_empty() {
            close(&mut out, &mut list, &mut paragraph);
        } else if (1..=6).contains(&hashes) && trimmed[hashes..].starts_with(' ') {
            close(&mut out, &mut list, &mut paragraph);
            let level = hashes.clamp(1, 3) + 2;
            out.push_str(&format!(
                "<h{level}>{}</h{level}>",
                inline_markdown(trimmed[hashes..].trim().trim_end_matches('#').trim_end())
            ));
        } else if let Some((kind, item)) = bullet
            .map(|item| ("ul", item))
            .or(numbered.map(|(_, item)| ("ol", item)))
        {
            if list != Some(kind) {
                close(&mut out, &mut list, &mut paragraph);
                out.push_str(&format!("<{kind}>"));
                list = Some(kind);
            } else if !paragraph.is_empty() {
                out.push_str(&format!(
                    "<p>{}</p>",
                    inline_markdown(&paragraph.join("\n"))
                ));
                paragraph.clear();
            }
            out.push_str(&format!("<li>{}</li>", inline_markdown(item.trim())));
        } else if matches!(trimmed, "---" | "***" | "___") {
            close(&mut out, &mut list, &mut paragraph);
            out.push_str("<hr>");
        } else {
            if list.is_some() {
                close(&mut out, &mut list, &mut paragraph);
            }
            paragraph.push(trimmed);
        }
    }
    // An answer still being written may stop inside a block of code.
    if let Some(code) = fenced {
        out.push_str(&format!(
            "<pre>{}</pre>",
            escape(code.trim_end_matches('\n'))
        ));
    }
    close(&mut out, &mut list, &mut paragraph);
    out
}

/// Whether an address is one a staged action may open: on the web, and naming nobody.
fn may_open(url: &str) -> bool {
    let web = url.starts_with("https://") || url.starts_with("http://");
    let authority = url.split("://").nth(1).unwrap_or_default();
    let authority = authority.split(['/', '?', '#']).next().unwrap_or_default();
    web && !authority.contains('@') && crate::policy::origin(url).is_some()
}

impl Staged {
    /// Reads one action. `Err` holds its name where it is not one this browser does.
    fn read(json: &Json) -> Result<Self, String> {
        let id: String = json.text("id").chars().take(80).collect();
        let fine = |c: char| c.is_ascii_alphanumeric() || c == '-' || c == '_';
        if id.is_empty() || !id.chars().all(fine) {
            return Err(String::new());
        }
        let payload = json.get("payload").cloned().unwrap_or(Json::Null);
        let cut = |text: &str, most: usize| text.chars().take(most).collect::<String>();
        let deed = match json.text("kind") {
            "open_url" if may_open(payload.text("url")) => Deed::Open {
                urls: vec![payload.text("url").to_owned()],
                background: payload.get("background").is_some_and(Json::is_true),
            },
            "open_tabs" => {
                let urls = payload.get("urls").map(Json::items).unwrap_or_default();
                let urls: Vec<String> = urls
                    .iter()
                    .filter_map(Json::as_str)
                    .filter(|url| may_open(url))
                    .take(20)
                    .map(str::to_owned)
                    .collect();
                if urls.is_empty() {
                    return Err(id);
                }
                Deed::Open {
                    urls,
                    background: true,
                }
            }
            "notify" if !payload.text("title").trim().is_empty() => Deed::Notify {
                title: cut(payload.text("title"), 200),
                body: cut(payload.text("body"), 1000),
                url: Some(payload.text("url").to_owned()).filter(|url| may_open(url)),
            },
            _ => return Err(id),
        };
        Ok(Self {
            id,
            deed,
            // Anything not plainly the person's own is asked about.
            by_agent: json.get("confirm").is_none_or(Json::is_true)
                || json.text("source") != "atlas",
            held_until: Instant::now() + LEASE,
        })
    }
}

/// Atlas as this window works with it.
pub struct Atlas {
    base: Option<String>,
    token: Option<String>,
    signing: Signing,
    /// Ends the polling for a token.
    stop_polling: Arc<AtomicBool>,
    /// Ends the following of an answer.
    stop_following: Arc<AtomicBool>,
    /// Ends the collecting of what Atlas stages.
    stop_collecting: Arc<AtomicBool>,
    /// What an agent staged, waiting for the person to say yes or no.
    waiting: Vec<Staged>,
    /// What Atlas has to tell the person: a title, more, and a page it is about.
    told: Vec<(String, String, Option<String>)>,
    /// Pages to open, and whether behind the page shown.
    opens: Vec<(String, bool)>,
    /// Whether the panel has something the person should see.
    attention: bool,
    /// Whether the menu of things done less often is open.
    menu: bool,
    sender: Sender<Event>,
    receiver: Receiver<Event>,
    me: Option<Json>,
    contexts: HashMap<String, Json>,
    /// The page whose context is wanted, and since when.
    wanted: Option<(String, Instant)>,
    asked_context: HashSet<String>,
    asking: Asking,
    searched: Option<(String, Instant)>,
    found: Option<(String, Vec<Found>)>,
    excluded: HashSet<String>,
    notice: Option<(String, bool)>,
    busy: Option<String>,
    /// What was typed in the panel's fields, by name, kept when it is drawn again.
    pub drafts: HashMap<String, String>,
    /// A page to open for the person: where to approve signing in.
    link_to_open: Option<String>,
    /// Whether the panel is shown.
    pub open: bool,
}

impl Atlas {
    /// Atlas as the person set it up on this computer, if they did.
    pub fn open() -> Self {
        let base = configured();
        let token = base.as_deref().and_then(keychain::read);
        Self::at(base, token)
    }

    fn at(base: Option<String>, token: Option<String>) -> Self {
        let (sender, receiver) = channel();
        let excluded = folder()
            .and_then(|folder| std::fs::read_to_string(folder.join(EXCLUDED)).ok())
            .map(|text| text.lines().map(str::to_owned).collect())
            .unwrap_or_default();
        let atlas = Self {
            signing: if token.is_some() {
                Signing::In
            } else {
                Signing::Out
            },
            base,
            token,
            stop_polling: Arc::default(),
            stop_following: Arc::default(),
            stop_collecting: Arc::default(),
            waiting: Vec::new(),
            told: Vec::new(),
            opens: Vec::new(),
            attention: false,
            menu: false,
            sender,
            receiver,
            me: None,
            contexts: HashMap::new(),
            wanted: None,
            asked_context: HashSet::new(),
            asking: Asking::default(),
            searched: None,
            found: None,
            excluded,
            notice: None,
            busy: None,
            drafts: HashMap::new(),
            link_to_open: None,
            open: false,
        };
        atlas.ask_me();
        let mut atlas = atlas;
        atlas.collect();
        atlas
    }

    /// Keeps asking Atlas what it has staged for this browser, for as long as it is signed in.
    fn collect(&mut self) {
        self.stop_collecting.store(true, Ordering::Relaxed);
        if !self.is_signed_in() {
            return;
        }
        let stop = Arc::new(AtomicBool::new(false));
        self.stop_collecting = Arc::clone(&stop);
        let sender = self.sender.clone();
        self.send(move |base, token| {
            let mut pause = 1;
            while !stop.load(Ordering::Relaxed) {
                let path = "/api/browser/actions/next?wait=25";
                match call(base, token, "GET", path, None) {
                    Ok((200, json)) => {
                        pause = 1;
                        let any = json
                            .get("actions")
                            .is_some_and(|all| !all.items().is_empty());
                        if any && sender.send(Event::Actions(json)).is_err() {
                            return None;
                        }
                    }
                    // An Atlas that does not stage anything is left alone; one that signed
                    // this browser out says so to everything else it is asked.
                    Ok((401 | 403 | 404, _)) => return None,
                    _ => {
                        for _ in 0..pause * 4 {
                            if stop.load(Ordering::Relaxed) {
                                return None;
                            }
                            std::thread::sleep(Duration::from_millis(250));
                        }
                        pause = (pause * 2).min(30);
                    }
                }
            }
            None
        });
    }

    /// Tells Atlas what came of something it staged.
    fn report(&self, id: &str, status: &str, more: Option<(&str, Json)>) {
        let mut body = vec![("status", Json::from(status))];
        body.extend(more);
        let body = Json::object(body);
        let path = format!("/api/browser/actions/{id}/result");
        if self.is_signed_in() {
            self.send(move |base, token| {
                let _ = call(base, token, "POST", &path, Some(&body));
                None
            });
        }
    }

    /// Does what was staged, and says so to Atlas.
    fn carry_out(&mut self, staged: Staged) {
        match staged.deed {
            Deed::Open { urls, background } => {
                let opened = urls.len() as f64;
                let many = urls.len() > 1;
                self.opens
                    .extend(urls.into_iter().map(|url| (url, background || many)));
                let result = Json::object([("opened", Json::Number(opened))]);
                self.report(&staged.id, "done", Some(("result", result)));
            }
            Deed::Notify { title, body, url } => {
                if self.told.len() == MOST_WAITING {
                    self.told.remove(0);
                }
                self.told.push((title, body, url));
                self.attention = true;
                self.report(&staged.id, "done", None);
            }
        }
    }

    /// Takes in what Atlas staged: what the person staged is done at once, and what an agent
    /// did waits for the person.
    fn take_staged(&mut self, json: &Json) {
        // While the screen is shared nothing is handed out, nor done.
        if json.get("held").is_some_and(Json::is_true) {
            return;
        }
        let actions = json.get("actions").map(Json::items).unwrap_or_default();
        for action in actions.iter().take(10) {
            match Staged::read(action) {
                Ok(staged) if self.waiting.iter().any(|known| known.id == staged.id) => {}
                // Telling is asking enough: a notice does nothing until it is pressed.
                Ok(staged) if !staged.by_agent || matches!(staged.deed, Deed::Notify { .. }) => {
                    self.carry_out(staged);
                }
                Ok(staged) => {
                    if self.waiting.len() < MOST_WAITING {
                        self.waiting.push(staged);
                        self.attention = true;
                    }
                }
                Err(id) if id.is_empty() => {}
                Err(id) => {
                    let why = Json::from("unsupported kind");
                    self.report(&id, "failed", Some(("error", why)));
                }
            }
        }
    }

    /// The person's answer to the first thing an agent staged.
    pub fn answer_staged(&mut self, yes: bool) {
        if self.waiting.is_empty() {
            return;
        }
        let staged = self.waiting.remove(0);
        // Past its time it is no longer this browser's, and Atlas hands it out again.
        if staged.held_until < Instant::now() {
            let late = "That request ran out of time. It will come again if it is still wanted.";
            self.notice = Some((late.to_owned(), true));
        } else if yes {
            self.carry_out(staged);
        } else {
            self.report(&staged.id, "dismissed", None);
        }
    }

    /// Takes a notice away.
    pub fn drop_told(&mut self, index: usize) {
        if index < self.told.len() {
            self.told.remove(index);
        }
    }

    /// Pages to open for the person, once, and whether behind the page shown.
    pub fn take_opens(&mut self) -> Vec<(String, bool)> {
        std::mem::take(&mut self.opens)
    }

    /// Whether the panel has something new the person should see, once.
    pub fn take_attention(&mut self) -> bool {
        std::mem::take(&mut self.attention)
    }

    /// Opens the menu of things done less often, or closes it.
    pub fn toggle_menu(&mut self) {
        self.menu = !self.menu;
    }

    /// Asks for the answer being worked on to be written now, with what is known so far.
    pub fn answer_now(&mut self) {
        if let Some(turn) = self.asking.turn.clone() {
            let path = format!("/api/chat/turns/{turn}/answer-now");
            self.send_signed("POST", path, None, |_| Event::Done(Ok(String::new())));
        }
    }

    /// Atlas left alone, as it is for a picture of the window.
    pub fn off() -> Self {
        Self::at(None, None)
    }

    /// A page to open for the person, once.
    pub fn take_link(&mut self) -> Option<String> {
        self.link_to_open.take()
    }

    /// What was typed in a field of the panel, as it goes in a page.
    fn draft(&self, name: &str) -> String {
        escape(
            self.drafts
                .get(name)
                .map(String::as_str)
                .unwrap_or_default(),
        )
    }

    /// Forgets the Atlas that was connected, to connect to another.
    pub fn forget_address(&mut self) {
        self.sign_out();
        if let Some(folder) = folder() {
            let _ = std::fs::remove_file(folder.join(FILE));
        }
        self.base = None;
        self.notice = None;
    }

    /// Whether there is an Atlas the browser is signed in to.
    pub fn is_signed_in(&self) -> bool {
        self.signing == Signing::In && self.base.is_some()
    }

    /// Runs a request on a thread of its own.
    fn send(&self, work: impl FnOnce(&str, Option<&str>) -> Option<Event> + Send + 'static) {
        let Some(base) = self.base.clone() else {
            return;
        };
        let (token, sender) = (self.token.clone(), self.sender.clone());
        std::thread::spawn(move || {
            if let Some(event) = work(&base, token.as_deref()) {
                let _ = sender.send(event);
            }
        });
    }

    /// Runs a request that needs the token, and notes when it no longer works.
    fn send_signed(
        &self,
        method: &'static str,
        path: String,
        body: Option<Json>,
        then: impl FnOnce(Answer) -> Event + Send + 'static,
    ) {
        if !self.is_signed_in() {
            return;
        }
        self.send(move |base, token| {
            let answer = call(base, token, method, &path, body.as_ref());
            Some(match answer {
                Ok((401, _)) => Event::Unauthorized,
                answer => then(answer),
            })
        });
    }

    fn ask_me(&self) {
        self.send_signed(
            "GET",
            "/api/browser/me".to_owned(),
            None,
            |answer| match answer {
                Ok((200, json)) => Event::Me(json),
                _ => Event::Done(Err("Atlas did not say who is signed in.".to_owned())),
            },
        );
    }

    /// Connects to an Atlas at an address. Returns whether it is one that can be.
    pub fn connect(&mut self, address: &str) -> bool {
        let Some(base) = accepted(address) else {
            self.notice = Some((
                "Use an https address, or one on this computer.".to_owned(),
                true,
            ));
            return false;
        };
        if let Some(folder) = folder() {
            let _ = std::fs::create_dir_all(&folder);
            let _ = crate::disk::store(&folder.join(FILE), &format!("{base}\n"));
        }
        self.sign_out_here();
        self.token = keychain::read(&base);
        self.signing = if self.token.is_some() {
            Signing::In
        } else {
            Signing::Out
        };
        self.base = Some(base);
        self.ask_me();
        true
    }

    /// Starts signing in. The code to approve, and where, arrive later.
    pub fn sign_in(&mut self, device: &str) {
        self.stop_polling.store(true, Ordering::Relaxed);
        self.notice = None;
        self.busy = Some("Asking Atlas for a code…".to_owned());
        let body = Json::object([("name", Json::from(device))]);
        self.send(move |base, _| {
            let answer = call(base, None, "POST", "/api/devices/authorize", Some(&body));
            Some(Event::Code(match answer {
                Ok((200, json)) if !json.text("device_code").is_empty() => Ok(json),
                Ok((429, _)) => {
                    Err("Atlas is busy with sign-ins. Try again in a moment.".to_owned())
                }
                Ok((status, json)) => Err(trouble(&json, status)),
                Err(error) => Err(error),
            }))
        });
    }

    /// Polls for the token until the code is approved, refused or gone.
    fn poll(&mut self, code: &Json) {
        let device_code = code.text("device_code").to_owned();
        let mut wait = code
            .get("interval")
            .and_then(Json::as_f64)
            .unwrap_or(5.0)
            .clamp(1.0, 60.0);
        let life = code
            .get("expires_in")
            .and_then(Json::as_f64)
            .unwrap_or(600.0)
            .clamp(10.0, 3600.0);
        let stop = Arc::new(AtomicBool::new(false));
        self.stop_polling = Arc::clone(&stop);
        self.send(move |base, _| {
            let started = Instant::now();
            let body = Json::object([("device_code", Json::from(device_code.as_str()))]);
            loop {
                std::thread::sleep(Duration::from_secs_f64(wait));
                if stop.load(Ordering::Relaxed) {
                    return None;
                }
                if started.elapsed().as_secs_f64() > life + wait {
                    return Some(Event::Token(Err(
                        "The code ran out. Sign in again.".to_owned()
                    )));
                }
                let answer = call(base, None, "POST", "/api/devices/token", Some(&body));
                match answer {
                    Ok((200, json)) => return Some(Event::Token(Ok(json))),
                    Ok((_, json)) => match json.text("error") {
                        "authorization_pending" => {}
                        "slow_down" => wait += 5.0,
                        "access_denied" => {
                            let refused = "Signing in was refused in Atlas.".to_owned();
                            return Some(Event::Token(Err(refused)));
                        }
                        "expired_token" => {
                            let gone = "The code ran out or was used. Sign in again.".to_owned();
                            return Some(Event::Token(Err(gone)));
                        }
                        _ => {}
                    },
                    // A network that comes and goes is waited out.
                    Err(_) => {}
                }
            }
        });
    }

    /// Stops signing in.
    pub fn cancel(&mut self) {
        self.stop_polling.store(true, Ordering::Relaxed);
        self.signing = Signing::Out;
        self.busy = None;
    }

    /// Forgets the token here.
    fn sign_out_here(&mut self) {
        self.stop_polling.store(true, Ordering::Relaxed);
        self.stop_following.store(true, Ordering::Relaxed);
        self.stop_collecting.store(true, Ordering::Relaxed);
        self.waiting.clear();
        self.told.clear();
        self.menu = false;
        if let Some(base) = &self.base {
            keychain::forget(base);
        }
        self.token = None;
        self.signing = Signing::Out;
        self.me = None;
        self.contexts.clear();
        self.asked_context.clear();
        self.asking = Asking::default();
        self.found = None;
        self.busy = None;
    }

    /// Signs out, in Atlas too.
    pub fn sign_out(&mut self) {
        if self.is_signed_in() {
            self.send(|base, token| {
                let _ = call(base, token, "DELETE", "/api/devices/current", None);
                None
            });
        }
        self.sign_out_here();
        self.notice = Some(("Signed out of Atlas.".to_owned(), false));
    }

    /// Whether a page may be sent to Atlas: only pages of the web, and never private ones.
    pub fn may_send(&self, url: &str) -> bool {
        let Some(host) = crate::policy::host(url) else {
            return false;
        };
        let web = url.starts_with("https://") || url.starts_with("http://");
        let own = self.base.as_deref().and_then(crate::policy::host) == Some(host.clone());
        let private = is_sensitive(&host);
        let site = crate::cookies::site(&host).to_owned();
        web && !own && !private && !crate::policy::is_private(url) && !self.excluded.contains(&site)
    }

    /// Stops sending a site, or starts again.
    pub fn exclude(&mut self, url: &str, excluded: bool) {
        let Some(host) = crate::policy::host(url) else {
            return;
        };
        let site = crate::cookies::site(&host).to_owned();
        match excluded {
            true => self.excluded.insert(site),
            false => self.excluded.remove(&site),
        };
        if let Some(folder) = folder() {
            let mut sites: Vec<&String> = self.excluded.iter().collect();
            sites.sort();
            let text: String = sites.iter().map(|site| format!("{site}\n")).collect();
            let _ = crate::disk::store(&folder.join(EXCLUDED), &text);
        }
        self.contexts.remove(url);
    }

    /// Notes the page that is shown, whose context is then asked for once it has stayed.
    pub fn show(&mut self, url: &str) {
        let known = self
            .wanted
            .as_ref()
            .is_some_and(|(wanted, _)| wanted == url);
        if !known {
            self.wanted = Some((url.to_owned(), Instant::now()));
        }
    }

    /// Asks for results for what is typed in the address bar, once typing has paused.
    pub fn search(&mut self, typed: &str) {
        let typed = typed.trim();
        if typed.chars().count() < 2 || !self.is_signed_in() {
            self.searched = None;
            return;
        }
        let same = self
            .searched
            .as_ref()
            .is_some_and(|(searched, _)| searched == typed);
        if !same {
            self.searched = Some((typed.to_owned(), Instant::now()));
        }
    }

    /// The results for what was typed, if they have arrived.
    pub fn found(&self, typed: &str) -> &[Found] {
        match &self.found {
            Some((query, found)) if query == typed.trim() => found,
            _ => &[],
        }
    }

    /// The link to something in Atlas.
    fn link(&self, path: &str) -> String {
        format!("{}{path}", self.base.as_deref().unwrap_or_default())
    }

    /// Saves a page: as an application, a note or a log of an interaction. Returns whether it
    /// was sent.
    pub fn capture(&mut self, kind: &str, page: &Shown, fields: &HashMap<String, String>) -> bool {
        if !self.may_send(&page.url) {
            self.notice = Some(("This page is not sent to Atlas.".to_owned(), true));
            return false;
        }
        let cut = |text: &str| text.chars().take(MOST_NOTE).collect::<String>();
        let field = |name: &str| fields.get(name).map(String::as_str).unwrap_or_default();
        let url = Json::from(page.url.as_str());
        let body = match kind {
            "application" => {
                let status = Some(field("status"))
                    .filter(|s| !s.is_empty())
                    .unwrap_or("Interested");
                Json::object([
                    ("kind", "application".into()),
                    ("url", url),
                    ("status", status.into()),
                ])
            }
            "note" => Json::object([
                ("kind", "note".into()),
                ("url", url),
                ("title", page.title.as_str().into()),
                ("selection", cut(&page.selection).as_str().into()),
                ("note", cut(field("note")).as_str().into()),
            ]),
            "log" if !field("note").trim().is_empty() => Json::object([
                ("kind", "log".into()),
                ("url", url),
                ("note", cut(field("note")).as_str().into()),
            ]),
            "log" => {
                self.notice = Some(("Say what happened first.".to_owned(), true));
                return false;
            }
            _ => return false,
        };
        let saved = match kind {
            "application" => "Added to the pipeline.",
            "note" => "Saved as a note.",
            _ => "Logged.",
        };
        self.menu = false;
        self.busy = Some(match kind {
            "application" => "Reading the posting… this can take half a minute.".to_owned(),
            _ => "Saving…".to_owned(),
        });
        self.send_signed(
            "POST",
            "/api/browser/capture".to_owned(),
            Some(body),
            move |answer| {
                Event::Done(match answer {
                    Ok((201 | 200, _)) => Ok(saved.to_owned()),
                    Ok((status, json)) => Err(trouble(&json, status)),
                    Err(error) => Err(error),
                })
            },
        );
        true
    }

    /// Asks a question about a page, in a chat that goes on with each question.
    pub fn ask(&mut self, question: &str, page: &Shown, web: bool) {
        let question = question.trim();
        if question.is_empty() {
            return;
        }
        let sent = self.may_send(&page.url);
        let mut body = vec![
            ("question", Json::from(question)),
            ("web_search", Json::Bool(web)),
        ];
        // A page that is not sent is not mentioned either.
        if sent {
            let text: String = page.text.chars().take(MOST_TEXT).collect();
            let selection: String = page.selection.chars().take(MOST_NOTE).collect();
            body.extend([
                ("url", Json::from(page.url.as_str())),
                ("title", Json::from(page.title.as_str())),
                ("text", Json::from(text.as_str())),
                ("selection", Json::from(selection.as_str())),
            ]);
        }
        if let Some(conversation) = &self.asking.conversation {
            body.push(("conversation_id", Json::from(conversation.as_str())));
        }
        self.asking.question = question.to_owned();
        self.asking.text.clear();
        self.asking.phases.clear();
        self.asking.sources.clear();
        self.asking.status = "queued".to_owned();
        self.stop_following.store(true, Ordering::Relaxed);
        // A picture goes only with a page that is sent, and only where it was asked for.
        let picture = page
            .picture
            .as_ref()
            .filter(|picture| sent && picture.len() <= MOST_PICTURE);
        self.asking.pictured = picture.is_some();
        let sending = match picture {
            Some(picture) => {
                // The same fields as a form, with what is true or not as words.
                let mut fields = Vec::new();
                for (name, value) in &body {
                    let text = match value {
                        Json::Bool(yes) => yes.to_string(),
                        other => other.as_str().unwrap_or_default().to_owned(),
                    };
                    fields.push((*name, text));
                }
                form(&fields, &[("screenshot.png", "image/png", picture)])
            }
            None => (
                "application/json".to_owned(),
                Json::object(body).write().into_bytes(),
            ),
        };
        if !self.is_signed_in() {
            return;
        }
        self.send(move |base, token| {
            let answer = call_with(base, token, "POST", "/api/browser/ask", Some(sending));
            let then = |answer: Answer| {
                Event::Asked(match answer {
                    Ok((200..=202, json)) => Ok(json),
                    // The chat is busy with another question, which is followed instead.
                    Ok((409, json)) if !json.text("active_turn_id").is_empty() => Ok(Json::object(
                        [("turn_id", json.text("active_turn_id").into())],
                    )),
                    Ok((status, json)) => Err(trouble(&json, status)),
                    Err(error) => Err(error),
                })
            };
            Some(match answer {
                Ok((401, _)) => Event::Unauthorized,
                answer => then(answer),
            })
        });
    }

    /// Follows an answer as it is written, until it is over.
    fn follow(&mut self, turn: &str) {
        let stop = Arc::new(AtomicBool::new(false));
        self.stop_following = Arc::clone(&stop);
        let sender = self.sender.clone();
        let turn: String = turn
            .chars()
            .filter(|c| c.is_ascii_alphanumeric() || *c == '-')
            .collect();
        self.send(move |base, token| {
            let mut since = 0.0;
            while !stop.load(Ordering::Relaxed) {
                let path = format!("/api/chat/turns/{turn}?since={since}&wait=25");
                match call(base, token, "GET", &path, None) {
                    Ok((401, _)) => return Some(Event::Unauthorized),
                    Ok((200, json)) => {
                        since = json.get("seq").and_then(Json::as_f64).unwrap_or(since);
                        let over = matches!(json.text("status"), "done" | "failed" | "cancelled");
                        let _ = sender.send(Event::Turn(json));
                        if over {
                            return None;
                        }
                    }
                    _ => std::thread::sleep(Duration::from_secs(2)),
                }
            }
            None
        });
    }

    /// Stops the answer being written.
    pub fn stop(&mut self) {
        if let Some(turn) = self.asking.turn.clone() {
            let path = format!("/api/chat/turns/{turn}/stop");
            self.send_signed("POST", path, None, |_| Event::Done(Ok(String::new())));
        }
    }

    /// Starts a new chat.
    pub fn new_chat(&mut self) {
        self.stop_following.store(true, Ordering::Relaxed);
        self.asking = Asking::default();
    }

    /// Takes in what has arrived and sends what is due. Returns whether anything changed.
    pub fn turn(&mut self) -> bool {
        let mut changed = false;
        while let Ok(event) = self.receiver.try_recv() {
            changed = true;
            self.take(event);
        }
        if let Some((url, since)) = self.wanted.clone()
            && since.elapsed() >= CONTEXT_PAUSE
            && self.is_signed_in()
            && !self.asked_context.contains(&url)
            && self.may_send(&url)
        {
            self.asked_context.insert(url.clone());
            let path = format!("/api/browser/context?url={}", query(&url));
            self.send_signed("GET", path, None, move |answer| match answer {
                Ok((200, json)) => Event::Context(url, json),
                _ => Event::Context(url, Json::Null),
            });
        }
        if let Some((typed, since)) = self.searched.clone()
            && since.elapsed() >= SEARCH_PAUSE
        {
            self.searched = None;
            let path = format!("/api/browser/search?q={}", query(&typed));
            self.send_signed("GET", path, None, move |answer| match answer {
                Ok((200, json)) => Event::Search(typed, json),
                _ => Event::Search(typed, Json::Null),
            });
        }
        changed
    }

    fn take(&mut self, event: Event) {
        match event {
            Event::Code(Ok(code)) => {
                self.busy = None;
                let link = code.text("verification_uri_complete").to_owned();
                // The approval page is opened only if it is on the Atlas that was connected.
                let own = crate::policy::origin(&link) == self.base;
                if own {
                    self.link_to_open = Some(link.clone());
                }
                self.signing = Signing::Waiting {
                    user_code: code.text("user_code").to_owned(),
                    link: if own { link } else { String::new() },
                };
                self.poll(&code);
            }
            Event::Code(Err(error)) | Event::Token(Err(error)) => {
                self.busy = None;
                self.signing = Signing::Out;
                self.notice = Some((error, true));
            }
            Event::Token(Ok(json)) => {
                let token = json.text("access_token").to_owned();
                let kept = self
                    .base
                    .as_deref()
                    .is_some_and(|base| keychain::store(base, &token));
                self.signing = if kept { Signing::In } else { Signing::Out };
                self.token = kept.then_some(token);
                if !kept {
                    let failed = "The token could not be kept in the keychain.".to_owned();
                    self.notice = Some((failed, true));
                }
                self.me = json.get("user").cloned();
                self.ask_me();
                self.collect();
            }
            Event::Actions(json) => self.take_staged(&json),
            Event::Me(json) => {
                // What was kept about the job search is not shown while the screen is shared.
                if json.get("demo_mode").is_some_and(Json::is_true) {
                    self.contexts.clear();
                    self.asked_context.clear();
                    self.found = None;
                }
                self.me = Some(json);
            }
            Event::Context(url, json) => {
                self.contexts.insert(url, json);
            }
            Event::Done(result) => {
                self.busy = None;
                self.notice = match result {
                    Ok(message) if message.is_empty() => None,
                    Ok(message) => Some((message, false)),
                    Err(error) => Some((error, true)),
                };
            }
            Event::Asked(Ok(json)) => {
                if let Some(conversation) = json.get("conversation_id").and_then(Json::as_str) {
                    self.asking.conversation = Some(conversation.to_owned());
                }
                let turn = json.text("turn_id").to_owned();
                self.asking.turn = Some(turn.clone());
                self.follow(&turn);
            }
            Event::Asked(Err(error)) => {
                self.asking.status = "failed".to_owned();
                self.notice = Some((error, true));
            }
            Event::Turn(json) => {
                if Some(json.text("turn_id")) == self.asking.turn.as_deref() {
                    json.text("text").clone_into(&mut self.asking.text);
                    json.text("status").clone_into(&mut self.asking.status);
                    let cut = |text: &str| text.chars().take(200).collect::<String>();
                    if let Some(phases) = json.get("phases") {
                        let phases = phases.items().iter().filter(|phase| {
                            !phase.text("label").is_empty() && phase.text("status") != "skipped"
                        });
                        let phases = phases.map(|phase| {
                            (cut(phase.text("label")), phase.text("status") != "running")
                        });
                        self.asking.phases = phases.take(12).collect();
                    }
                    if let Some(sources) = json.get("sources") {
                        let sources = sources.items().iter();
                        let sources = sources.filter(|source| may_open(source.text("url")));
                        let named = sources.map(|source| {
                            let (title, url) = (source.text("title"), source.text("url"));
                            (
                                cut(if title.is_empty() { url } else { title }),
                                url.to_owned(),
                            )
                        });
                        self.asking.sources = named.take(8).collect();
                    }
                    if let Some(conversation) = json.get("conversation_id").and_then(Json::as_str) {
                        self.asking.conversation = Some(conversation.to_owned());
                    }
                }
            }
            Event::Search(typed, json) => {
                let found = self.results(&json);
                self.found = Some((typed, found));
            }
            Event::Unauthorized => {
                self.sign_out_here();
                let message = "Atlas signed this browser out. Sign in again.".to_owned();
                self.notice = Some((message, true));
            }
        }
    }

    /// What a search found, as links into Atlas.
    fn results(&self, json: &Json) -> Vec<Found> {
        let mut found = Vec::new();
        let groups = [
            ("contacts", "Contact", "/network/contacts/"),
            ("companies", "Company", "/network/companies/"),
            ("applications", "Application", "/recruiting/"),
            ("chats", "Chat", "/chat?c="),
        ];
        for (name, kind, path) in groups {
            for item in json
                .get(name)
                .map(Json::items)
                .unwrap_or_default()
                .iter()
                .take(5)
            {
                let id = item.text("id");
                if id.is_empty() {
                    continue;
                }
                let title = match name {
                    "applications" => {
                        format!("{} · {}", item.text("role"), item.text("company_name"))
                    }
                    "chats" => item.text("title").to_owned(),
                    _ => item.text("name").to_owned(),
                };
                found.push(Found {
                    url: self.link(&format!("{path}{}", query(id))),
                    title,
                    kind: format!("{kind} in Atlas"),
                });
            }
        }
        found
    }

    /// The number shown on the button, of what Atlas knows about a page.
    pub fn count(&self, url: &str) -> usize {
        let Some(json) = self.contexts.get(url) else {
            return 0;
        };
        let many = |name: &str| json.get(name).map_or(0, |list| list.items().len());
        let contact = usize::from(json.get("contact").is_some_and(|c| *c != Json::Null));
        let company = usize::from(json.get("company").is_some_and(|c| *c != Json::Null));
        contact + company + many("people") + many("applications") + many("scout_posts")
    }

    /// The panel, as a page.
    pub fn panel(&self, page: &Shown, dark: bool) -> String {
        let class = if dark { "dark" } else { "light" };
        let mut notices = String::new();
        if let Some((notice, bad)) = &self.notice {
            let (kind, icon) = match bad {
                true => ("notice bad", ICON_ALERT),
                false => ("notice good", ICON_CHECK),
            };
            notices.push_str(&format!(
                "<div class='{kind}'>{icon}<span>{}</span></div>",
                escape(notice)
            ));
        }
        if let Some(busy) = &self.busy {
            notices.push_str(&format!(
                "<div class='notice busy'><span class=dots>•••</span><span>{}</span></div>",
                escape(busy)
            ));
        }
        let body = match (&self.base, &self.signing) {
            (None, _) => format!(
                "{notices}<div class=hero><span class='mark large'>A</span><h1>Connect to Atlas</h1>\
                 <p>Enter the address of your Atlas. It is kept on this computer only.</p></div>\
                 <form action='{COMMAND}connect'><input name=address value=\"{}\" placeholder='https://atlas.example.com'>\
                 <button class='main wide'>Connect</button></form>",
                self.draft("address")
            ),
            (Some(base), Signing::Out) => format!(
                "{notices}<div class=hero><span class='mark large'>A</span><h1>Sign in to Atlas</h1>\
                 <p>You approve this browser from Atlas, where you are already signed in. Wavelength never sees your password.</p>\
                 <span class=server>{}</span></div>\
                 <form action='{COMMAND}sign-in'><button class='main wide'>Sign in with Atlas</button></form>\
                 <form action='{COMMAND}forget'><button class='plain wide'>Use another Atlas</button></form>",
                escape(crate::policy::host(base).as_deref().unwrap_or(base))
            ),
            (Some(_), Signing::Waiting { user_code, link }) => format!(
                "{notices}<div class=hero><span class='mark large'>A</span><h1>Approve in Atlas</h1>\
                 <p>Check that Atlas shows this code, then approve it.</p></div>\
                 <div class=code>{}</div>{}\
                 <p class=waiting><span class=dots>•••</span> Waiting for approval</p>\
                 <form action='{COMMAND}cancel'><button class='plain wide'>Cancel</button></form>",
                escape(user_code),
                match link.is_empty() {
                    true => String::new(),
                    false => format!(
                        "<a class='button main wide' href=\"{}\">Open the approval page</a>",
                        escape(link)
                    ),
                }
            ),
            (Some(_), Signing::In) => self.signed_in(page, &notices),
        };
        let asks = if body.contains("class=composer") {
            " class=asks"
        } else {
            ""
        };
        format!(
            "<!doctype html><html class={class}><style>{}{PANEL_STYLE}{}</style><body{asks}>{body}</body>",
            crate::pages::STYLE,
            // The wave that moves while a page loads moves while an answer is written.
            match body.contains("class=live") {
                true => format!(
                    ".wave {{ background-image: url({}) }}",
                    crate::toolbar::wave_url()
                ),
                false => String::new(),
            }
        )
    }

    fn signed_in(&self, page: &Shown, notices: &str) -> String {
        let me = self.me.as_ref();
        let name = me.map_or("", |me| me.text("name"));
        let demo = me
            .and_then(|me| me.get("demo_mode"))
            .is_some_and(Json::is_true);
        let mut html = format!(
            "<header class=top><div class=brand><span class=mark>A</span><span>Atlas</span>{}</div>\
             <div class=who><span class=avatar>{}</span><a class='more{}' href='{COMMAND}menu' title='More'>{ICON_MORE}</a></div></header>{notices}{}",
            if demo {
                "<span class='pill warn'>Demo mode</span>"
            } else {
                ""
            },
            escape(&initials(if name.is_empty() { "You" } else { name })),
            if self.menu { " on" } else { "" },
            self.staged_html()
        );
        let host = crate::policy::host(&page.url);
        let web = page.url.starts_with("http://") || page.url.starts_with("https://");
        let own = host.is_some() && host == self.base.as_deref().and_then(crate::policy::host);
        let sendable = self.may_send(&page.url);
        let site = host
            .as_deref()
            .map(|host| crate::cookies::site(host).to_owned());
        let excluded = site
            .as_ref()
            .is_some_and(|site| self.excluded.contains(site));
        let (pill, why) = match () {
            _ if !web => (
                "",
                "Open a page of the web to see what Atlas knows about it.",
            ),
            _ if own => (
                "<span class='pill on'>Atlas</span>",
                "This is Atlas itself.",
            ),
            _ if sendable => ("<span class='pill on'>Linked</span>", ""),
            _ if excluded => (
                "<span class=pill>Left out</span>",
                "You chose not to send this site to Atlas.",
            ),
            _ => (
                "<span class=pill>Private</span>",
                "Private pages, such as mail, banks and this computer's own, are never sent to Atlas.",
            ),
        };
        // What is done less often is behind the menu at the top.
        if self.menu {
            html.push_str("<section class='card menu'>");
            if sendable {
                html.push_str(&format!(
                    "<h2>Save to Atlas</h2><form action='{COMMAND}capture'>\
                     <textarea name=note rows=3 placeholder='A note, or what happened: coffee with Jane about the seed round'>{}</textarea>\
                     <div class=split><button name=kind value=note>Save note</button><button name=kind value=log>Log interaction</button></div>\
                     <div class=split><select name=status>{}</select><button class=main name=kind value=application>Add to pipeline</button></div>\
                     </form><a class=quiet href='{COMMAND}exclude'>Never send this site</a>",
                    self.draft("note"),
                    ["Interested", "Applied", "Interviewing", "Offer"]
                        .map(|status| format!("<option>{status}</option>"))
                        .concat()
                ));
            }
            html.push_str(&format!(
                "<a class=quiet href=\"{}\">Open Atlas</a><a class=quiet href='{COMMAND}sign-out'>Sign out</a></section>",
                escape(&self.link("/"))
            ));
        }
        if web {
            let title = if page.title.is_empty() {
                host.as_deref().unwrap_or_default()
            } else {
                &page.title
            };
            html.push_str(&format!(
                "<div class=page><span class='avatar square'>{}</span><div class=text><b>{}</b><span class=sub>{}</span></div>{pill}</div>",
                escape(&host.as_deref().map(crate::cookies::site).and_then(|site| site.chars().next()).map_or("?".to_owned(), |c| c.to_uppercase().to_string())),
                escape(title),
                escape(host.as_deref().unwrap_or_default())
            ));
        }
        if !why.is_empty() {
            html.push_str(&format!("<p class=why>{why}"));
            if excluded {
                html.push_str(&format!(
                    " <a class=link href='{COMMAND}include'>Send it again</a>"
                ));
            }
            html.push_str("</p>");
        }
        if sendable {
            match self.contexts.get(&page.url) {
                Some(context) => html.push_str(&self.context_html(context, demo)),
                None => html.push_str(
                    "<p class=why><span class=dots>•••</span> Looking this page up in Atlas</p>",
                ),
            }
        }
        html.push_str(&self.thread());
        let busy = !self.asking.question.is_empty()
            && !matches!(self.asking.status.as_str(), "done" | "failed" | "cancelled");
        let asking = match (busy, sendable) {
            (true, _) => "Atlas is answering…",
            (false, true) => "Ask about this page",
            (false, false) => "Ask Atlas",
        };
        html.push_str(&format!(
            "<section class=ask><h2>{asking}</h2><form class=composer action='{COMMAND}ask'>\
             <textarea name=question rows=2 placeholder='What does this company do, and who do I know there?'>{}</textarea>\
             <div class=bar><label class=chip><input type=checkbox name=web>{ICON_GLOBE}<span>Search web</span></label>{}\
             <button class=send title=Ask>{ICON_SEND}</button></div></form></section>",
            self.draft("question"),
            // A picture is sent only when asked for, and never of a page that is not sent.
            if sendable {
                "<label class=chip title='Send a picture of the page as it is shown'><input type=checkbox name=shot><span>Screenshot</span></label>"
            } else {
                ""
            }
        ));
        html
    }

    /// The answer as far as it has been written, as it is put on the panel, and the element it
    /// is put in: what changes while an answer arrives, and nothing else of the panel does.
    pub fn answer(&self) -> Option<(&'static str, String)> {
        let text = &self.asking.text;
        (!self.asking.question.is_empty() && !text.is_empty()).then(|| ("div.a", markdown(text)))
    }

    /// What an agent staged and Atlas has to tell, as cards at the top of the panel.
    fn staged_html(&self) -> String {
        let mut html = String::new();
        if let Some(staged) = self.waiting.first() {
            let who = if staged.by_agent { "An agent" } else { "Atlas" };
            let Deed::Open { urls, .. } = &staged.deed else {
                return html;
            };
            let what = match urls.len() {
                1 => "a page".to_owned(),
                count => format!("{count} tabs"),
            };
            let mut list = String::new();
            for url in urls.iter().take(6) {
                let shown: String = url.chars().take(90).collect();
                list.push_str(&format!("<li>{}</li>", escape(&shown)));
            }
            if urls.len() > 6 {
                list.push_str(&format!("<li>and {} more</li>", urls.len() - 6));
            }
            let more = match self.waiting.len() {
                1 => String::new(),
                count => format!("<p class=why>{} more waiting</p>", count - 1),
            };
            html.push_str(&format!(
                "<section class='card staged'><h2>{who} wants to open {what}</h2><ul class=urls>{list}</ul>\
                 <div class=split><a class='button main' href='{COMMAND}act'>Open</a><a class=button href='{COMMAND}dismiss'>Dismiss</a></div>{more}</section>"
            ));
        }
        for (index, (title, body, url)) in self.told.iter().enumerate() {
            let open = url.as_ref().map_or(String::new(), |url| {
                format!("<a class=link href=\"{}\">Open</a>", escape(url))
            });
            html.push_str(&format!(
                "<section class='card told'><h2>{}</h2><p>{}</p><div class=meta>{open}<a class=quiet href='{COMMAND}drop-note?at={index}'>Dismiss</a></div></section>",
                escape(title),
                escape(body)
            ));
        }
        html
    }

    /// The question asked last and its answer, as a chat.
    fn thread(&self) -> String {
        let asking = &self.asking;
        if asking.question.is_empty() {
            return String::new();
        }
        let running = !matches!(asking.status.as_str(), "done" | "failed" | "cancelled");
        // Answers are shown as text, and nothing in them is ever done.
        // What the model is doing, while it does it.
        let mut steps = String::new();
        if running {
            for (label, over) in &asking.phases {
                let mark = match over {
                    true => ICON_CHECK,
                    false => "<span class=dots>•••</span>",
                };
                steps.push_str(&format!(
                    "<p class=step>{mark}<span>{}</span></p>",
                    escape(label)
                ));
            }
        }
        // While the chat is at work it says so, and what it is at, where it cannot be missed.
        let live = match running {
            true => {
                let doing = asking.phases.iter().rev().find(|(_, over)| !over);
                let what = match (asking.status.as_str(), asking.text.is_empty(), doing) {
                    ("queued", ..) => "Atlas has your question",
                    (_, false, _) => "Atlas is writing",
                    (_, true, Some((label, _))) => label.as_str(),
                    _ => "Atlas is thinking",
                };
                format!(
                    "<div class=live><span class=wave></span><span class=doing>{}</span><a href='{COMMAND}stop'>Stop</a></div>",
                    escape(what)
                )
            }
            false => String::new(),
        };
        let mut sources = String::new();
        if !asking.sources.is_empty() && !asking.text.is_empty() {
            sources.push_str("<div class=sources><h3>Sources</h3>");
            for (title, url) in &asking.sources {
                sources.push_str(&format!(
                    "<a class=link href=\"{}\">{}</a>",
                    escape(url),
                    escape(title)
                ));
            }
            sources.push_str("</div>");
        }
        let answer = match (asking.text.is_empty(), running) {
            (true, true) if !steps.is_empty() => String::new(),
            (true, true) => {
                "<p class='a waiting'><span class=dots>•••</span> Thinking</p>".to_owned()
            }
            (true, false) => format!("<p class='a waiting'>{}</p>", escape(&asking.status)),
            (false, _) => format!("<div class=a>{}</div>", markdown(&asking.text)),
        };
        let mut meta = Vec::new();
        if running {
            meta.push(format!("<a class=quiet href='{COMMAND}stop'>Stop</a>"));
            meta.push(format!(
                "<a class=quiet href='{COMMAND}answer-now'>Answer now</a>"
            ));
        }
        if let Some(conversation) = &asking.conversation {
            let link = self.link(&format!("/chat?c={}", query(conversation)));
            meta.push(format!(
                "<a class=quiet href=\"{}\">Open in Atlas</a>",
                escape(&link)
            ));
            meta.push(format!(
                "<a class=quiet href='{COMMAND}new-chat'>New chat</a>"
            ));
        }
        format!(
            "<section class=thread><p class=q>{}{}</p>{live}{steps}{answer}{sources}<div class=meta>{}</div></section>",
            escape(&asking.question),
            if asking.pictured {
                "<span class=with>with a screenshot</span>"
            } else {
                ""
            },
            meta.concat()
        )
    }

    fn context_html(&self, context: &Json, demo: bool) -> String {
        let mut html = String::new();
        let row = |url: String, avatar: String, title: &str, detail: &str, end: String| {
            format!(
                "<a class=row href=\"{}\">{avatar}<span class=text><span class=title>{}</span><span class=sub>{}</span></span>{end}</a>",
                escape(&url),
                escape(title),
                escape(detail)
            )
        };
        let person = |name: &str| format!("<span class=avatar>{}</span>", escape(&initials(name)));
        if let Some(contact) = context.get("contact").filter(|c| **c != Json::Null) {
            let detail = [contact.text("role"), contact.text("organization")]
                .into_iter()
                .filter(|part| !part.is_empty())
                .collect::<Vec<_>>()
                .join(" at ");
            let url = self.link(&format!("/network/contacts/{}", query(contact.text("id"))));
            html.push_str("<section class=card><h2>Contact</h2>");
            html.push_str(&row(
                url,
                person(contact.text("name")),
                contact.text("name"),
                &detail,
                ICON_NEXT.to_owned(),
            ));
            let interactions = contact
                .get("recent_interactions")
                .map(Json::items)
                .unwrap_or_default();
            for interaction in interactions.iter().take(3) {
                let date = interaction.text("date");
                let date = interaction
                    .text("occurred_at")
                    .get(..10)
                    .or(date.get(..10))
                    .unwrap_or(date);
                html.push_str(&format!(
                    "<div class=event><span class=pill>{}</span><span class=text>{}</span><span class=date>{}</span></div>",
                    escape(interaction.text("type")),
                    escape(interaction.text("notes")),
                    escape(date)
                ));
            }
            html.push_str("</section>");
        }
        if let Some(company) = context.get("company").filter(|c| **c != Json::Null) {
            let url = self.link(&format!("/network/companies/{}", query(company.text("id"))));
            let avatar = format!(
                "<span class='avatar square'>{}</span>",
                escape(&initials(company.text("name")))
            );
            let host = crate::policy::host(company.text("url")).unwrap_or_default();
            html.push_str("<section class=card><h2>Company</h2>");
            html.push_str(&row(
                url,
                avatar,
                company.text("name"),
                &host,
                ICON_NEXT.to_owned(),
            ));
            let description = company.text("description");
            if !description.is_empty() {
                html.push_str(&format!("<p class=desc>{}</p>", escape(description)));
            }
            html.push_str("</section>");
        }
        let people = context.get("people").map(Json::items).unwrap_or_default();
        if !people.is_empty() {
            html.push_str(&format!(
                "<section class=card><h2>People you know there <span class=count>{}</span></h2>",
                people.len()
            ));
            for one in people.iter().take(5) {
                let url = self.link(&format!("/network/contacts/{}", query(one.text("id"))));
                html.push_str(&row(
                    url,
                    person(one.text("name")),
                    one.text("name"),
                    one.text("role"),
                    ICON_NEXT.to_owned(),
                ));
            }
            html.push_str("</section>");
        }
        let applications = context
            .get("applications")
            .map(Json::items)
            .unwrap_or_default();
        if !applications.is_empty() && !demo {
            let total = context
                .get("applications_total")
                .and_then(Json::as_f64)
                .unwrap_or(0.0);
            html.push_str(&format!(
                "<section class=card><h2>Applications <span class=count>{total}</span></h2>"
            ));
            for application in applications.iter().take(10) {
                let url = self.link(&format!("/recruiting/{}", query(application.text("id"))));
                let status = application.text("status");
                let pill = format!(
                    "<span class='pill {}'>{}</span>",
                    status_tone(status),
                    escape(status)
                );
                let avatar = format!(
                    "<span class='avatar square'>{}</span>",
                    escape(&initials(application.text("company_name")))
                );
                html.push_str(&row(
                    url,
                    avatar,
                    application.text("role"),
                    application.text("company_name"),
                    pill,
                ));
            }
            html.push_str("</section>");
        }
        let posts = context
            .get("scout_posts")
            .map(Json::items)
            .unwrap_or_default();
        if !posts.is_empty() && !demo {
            let many = if posts.len() == 1 {
                "post links"
            } else {
                "posts link"
            };
            html.push_str(&format!(
                "<p class=why>{} Scout {many} here.</p>",
                posts.len()
            ));
        }
        if html.is_empty() {
            html.push_str(
                "<p class=why>Atlas has nothing on this page yet. Save it from the menu at the top to start.</p>",
            );
        }
        html
    }
}

/// The first letters of a name's first two words.
fn initials(name: &str) -> String {
    let letters = name
        .split(|c: char| c.is_whitespace() || c == '.')
        .filter_map(|word| word.chars().next());
    letters.take(2).flat_map(char::to_uppercase).collect()
}

/// How a status of an application is coloured.
fn status_tone(status: &str) -> &'static str {
    match status.to_ascii_lowercase().as_str() {
        "applied" => "blue",
        "interviewing" | "interview" | "screening" => "amber",
        "offer" | "accepted" => "green",
        "rejected" | "declined" | "withdrawn" => "red",
        _ => "",
    }
}

const ICON_CHECK: &str = "<svg width=16 height=16 viewBox='0 0 16 16' fill=none stroke=currentColor stroke-width=1.6 stroke-linecap=round stroke-linejoin=round><circle cx=8 cy=8 r=6.25 /><path d='M5.5 8.2 L7.2 9.9 L10.6 6.3'/></svg>";
const ICON_MORE: &str = "<svg width=16 height=16 viewBox='0 0 16 16' fill=currentColor><circle cx=8 cy=3 r=1.4 /><circle cx=8 cy=8 r=1.4 /><circle cx=8 cy=13 r=1.4 /></svg>";
const ICON_ALERT: &str = "<svg width=16 height=16 viewBox='0 0 16 16' fill=none stroke=currentColor stroke-width=1.6 stroke-linecap=round><circle cx=8 cy=8 r=6.25 /><path d='M8 4.8 V8.6 M8 11 V11.2'/></svg>";
const ICON_GLOBE: &str = "<svg width=14 height=14 viewBox='0 0 16 16' fill=none stroke=currentColor stroke-width=1.4><circle cx=8 cy=8 r=6.25 /><path d='M1.75 8 H14.25 M8 1.75 C5.8 4 5.8 12 8 14.25 C10.2 12 10.2 4 8 1.75'/></svg>";
const ICON_SEND: &str = "<svg width=16 height=16 viewBox='0 0 16 16' fill=none stroke=currentColor stroke-width=1.8 stroke-linecap=round stroke-linejoin=round><path d='M8 13 V3.5 M4 7.2 L8 3.2 L12 7.2'/></svg>";
const ICON_NEXT: &str = "<svg class=next width=14 height=14 viewBox='0 0 16 16' fill=none stroke=currentColor stroke-width=1.6 stroke-linecap=round stroke-linejoin=round><path d='M6 3.5 L10.5 8 L6 12.5'/></svg>";

/// Text as it goes in an address.
fn query(text: &str) -> String {
    crate::url::encode_form(&[(String::new(), text.to_owned())])
        .trim_start_matches('=')
        .to_owned()
}

const PANEL_STYLE: &str = "
html { background: var(--surface); --atlas: #6a3fd8; --atlas-soft: #f0eafd; --atlas-ink: #5631bd; }
html.dark { --atlas: #8467f2; --atlas-soft: #2c2748; --atlas-ink: #cbbffb; }
body { padding: 14px 16px 32px; font-size: 13px; line-height: 19px; }
/* Where questions are typed stays at the foot of the panel, under however long an answer. */
body.asks { padding-bottom: 168px; }
.asks .ask { position: fixed; left: 0; right: 0; bottom: 0; margin: 0; padding: 10px 16px 14px; background: var(--surface); border-top: 1px solid var(--rule); }
h1 { font-size: 18px; line-height: 24px; font-weight: 600; margin: 16px 0 6px; letter-spacing: -0.01em; }
h2 { display: flex; align-items: center; gap: 6px; font-size: 13px; line-height: 18px; font-weight: 600; margin: 0 0 8px; }
p { margin: 0; }
.top { display: flex; align-items: center; justify-content: space-between; margin-bottom: 14px; }
.brand { display: flex; align-items: center; gap: 8px; font-size: 14px; font-weight: 600; }
.mark { display: block; flex: none; width: 22px; height: 22px; border-radius: 6px; background: var(--atlas); color: #ffffff;
  font-size: 12px; line-height: 22px; font-weight: 600; text-align: center; }
.mark.large { width: 44px; height: 44px; border-radius: 12px; font-size: 21px; line-height: 44px; margin: 0 auto; }
.who { display: flex; align-items: center; gap: 10px; }
.avatar { display: block; flex: none; width: 28px; height: 28px; border-radius: 14px; background: var(--atlas-soft); color: var(--atlas-ink);
  font-size: 11px; line-height: 28px; font-weight: 600; text-align: center; }
.avatar.square { border-radius: 7px; background: var(--active); color: var(--muted); }
.quiet { color: var(--muted); font-size: 12.5px; }
.live { display: flex; align-items: center; gap: 8px; margin: 8px 0; padding: 8px 10px; border-radius: 10px; background: var(--atlas-soft); color: var(--atlas-ink); font-size: 12.5px; line-height: 18px; font-weight: 600; }
.live .doing { flex: 1; min-width: 0; overflow: hidden; white-space: nowrap; text-overflow: ellipsis; }
.live a { flex: none; font-weight: 500; text-decoration: underline; }
.wave { flex: none; width: 22px; height: 14px; background: no-repeat center / 22px 14px; }
.step { display: flex; align-items: center; gap: 8px; margin: 3px 2px; font-size: 12.5px; line-height: 18px; color: var(--muted); }
.step svg { color: var(--w2); }
.sources { margin: 8px 2px 0; }
.sources h3 { margin: 0 0 2px; font-size: 11px; line-height: 16px; font-weight: 600; color: var(--muted); }
.sources a { display: block; font-size: 12.5px; line-height: 18px; overflow: hidden; white-space: nowrap; text-overflow: ellipsis; }
.with { display: block; font-size: 11px; line-height: 15px; opacity: 0.75; }
.more { display: block; padding: 6px; border-radius: 7px; color: var(--muted); }
.more:hover, .more.on { background: var(--active); color: var(--text); }
.menu .quiet { display: block; margin-top: 10px; }
.staged .button { flex: 1; text-align: center; }
.urls { margin: 6px 0 2px; padding-left: 16px; font-size: 12px; line-height: 17px; color: var(--muted); overflow-wrap: anywhere; }
.told p { margin: 4px 0 0; font-size: 12.5px; line-height: 18px; color: var(--muted); overflow-wrap: anywhere; }
.told .meta { display: flex; gap: 12px; margin-top: 8px; }
.quiet:hover { color: var(--text); }
.link { color: var(--atlas-ink); font-weight: 500; }
.page { display: flex; align-items: center; gap: 10px; padding: 10px 12px; border-radius: 10px; background: var(--raised); margin-bottom: 10px; }
.text { flex: 1; min-width: 0; }
.page b, .title { display: block; font-weight: 500; white-space: nowrap; overflow: hidden; text-overflow: ellipsis; }
.sub { display: block; color: var(--muted); font-size: 12px; line-height: 17px; white-space: nowrap; overflow: hidden; text-overflow: ellipsis; }
.pill { flex: none; font-size: 11px; line-height: 20px; padding: 0 8px; border-radius: 10px; background: var(--active); color: var(--muted); font-weight: 500; }
.pill.on { background: var(--atlas-soft); color: var(--atlas-ink); }
.pill.warn, .pill.amber { color: var(--w3); }
.pill.blue { color: var(--w1); }
.pill.green { color: var(--w2); }
.pill.red { color: var(--w4); }
.why { color: var(--muted); font-size: 12.5px; line-height: 18px; margin: 0 2px 14px; }
.card { border: 1px solid var(--border); border-radius: 12px; padding: 12px 12px 10px; margin-bottom: 12px; }
.count { font-weight: 500; color: var(--faint); }
.row { display: flex; align-items: center; gap: 10px; padding: 6px 8px; margin: 0 -8px; border-radius: 8px; color: var(--text); }
.row:hover { background: var(--raised); }
.next { color: var(--faint); }
.desc { color: var(--muted); font-size: 12.5px; line-height: 18px; margin: 6px 0 2px; max-height: 54px; overflow: hidden; }
.event { display: flex; align-items: baseline; gap: 8px; font-size: 12px; line-height: 17px; color: var(--muted); margin-top: 6px; }
.event .text { white-space: nowrap; overflow: hidden; text-overflow: ellipsis; }
.date { flex: none; color: var(--faint); font-variant-numeric: tabular-nums; }
form { margin: 0; }
input, textarea, select { display: block; width: 100%; font: 13px/19px 'IBM Plex Sans', system-ui, sans-serif; padding: 8px 10px;
  border: 1px solid var(--border); border-radius: 8px; background: var(--surface); color: var(--text); }
input:focus, textarea:focus { border-color: var(--atlas); outline: none; }
button, .button { display: block; font: 500 13px/18px 'IBM Plex Sans', system-ui, sans-serif; padding: 8px 12px; border-radius: 8px;
  border: 1px solid var(--border); background: var(--surface); color: var(--text); text-align: center; }
button:hover, .button:hover { background: var(--raised); }
button.main, .button.main { background: var(--atlas); border-color: var(--atlas); color: #ffffff; }
.plain { border-color: transparent; color: var(--muted); }
.wide { width: 100%; margin-top: 10px; }
.split { display: flex; gap: 8px; margin-top: 8px; }
.split button, .split select { flex: 1; width: auto; min-width: 0; }
.card .quiet { display: block; margin-top: 10px; }
.hero { text-align: center; padding: 30px 6px 14px; }
.hero p { color: var(--muted); }
.server { display: inline-block; margin-top: 12px; padding: 2px 10px; border-radius: 10px; background: var(--raised); color: var(--muted); font-size: 12px; }
.code { margin: 8px 0 4px; padding: 16px 8px; background: var(--raised); border-radius: 12px; text-align: center;
  font: 600 28px/34px 'SF Mono', Menlo, monospace; letter-spacing: 0.1em; }
.waiting { color: var(--muted); text-align: center; margin-top: 12px; }
.dots { color: var(--atlas); letter-spacing: 0.1em; }
.notice { display: flex; align-items: flex-start; gap: 8px; padding: 9px 11px; border-radius: 10px; background: var(--raised); margin-bottom: 12px; font-size: 12.5px; line-height: 18px; }
.notice.bad { color: var(--w4); }
.notice.good svg { color: var(--w2); }
.thread { margin: 4px 0 6px; }
.q { margin-left: 36px; padding: 8px 12px; border-radius: 12px; background: var(--atlas-soft); color: var(--text); white-space: pre-wrap; }
.a { padding: 10px 2px 2px; overflow-wrap: anywhere; }
.a p { margin: 0 0 9px; white-space: pre-wrap; }
.a h3, .a h4, .a h5 { margin: 14px 0 5px; font-weight: 600; line-height: 20px; }
.a h3 { font-size: 15px; } .a h4 { font-size: 14px; } .a h5 { font-size: 13px; }
.a ul, .a ol { margin: 0 0 9px; padding-left: 20px; }
.a li { margin: 0 0 5px; }
.a code { font: 12px/17px ui-monospace, Menlo, monospace; background: var(--raised); border-radius: 4px; padding: 1px 4px; }
.a pre { margin: 0 0 9px; padding: 9px 10px; border-radius: 8px; background: var(--raised); font: 12px/17px ui-monospace, Menlo, monospace; white-space: pre-wrap; overflow-wrap: anywhere; }
.a hr { border: 0; border-top: 1px solid var(--rule); margin: 12px 0; }
.a > :first-child { margin-top: 0; }
.a.waiting { text-align: left; margin: 0; }
.meta { display: flex; gap: 14px; margin: 6px 2px 0; }
.ask { margin-top: 14px; }
.composer { border: 1px solid var(--border); border-radius: 14px; padding: 4px; background: var(--surface); }
.composer textarea { border: none; padding: 8px 8px 4px; background: transparent; }
/* Typed in, it is ringed in Atlas's colour, so that it is plain where the keys go. */
.composer:focus-within { border-color: var(--atlas); box-shadow: 0 0 0 3px var(--atlas-soft); }
.bar { display: flex; align-items: center; gap: 6px; padding: 2px 2px 2px 4px; }
.bar .send { margin-left: auto; }
.chip { display: flex; align-items: center; gap: 6px; padding: 4px 10px 4px 8px; border: 1px solid var(--border); border-radius: 8px; font-size: 12px; line-height: 16px; color: var(--muted); }
.chip input { display: none; }
.chip:has(input:checked) { border-color: var(--atlas); background: var(--atlas-soft); color: var(--atlas-ink); }
.send { width: 32px; height: 32px; padding: 7px; border-radius: 16px; background: var(--atlas); border-color: var(--atlas); color: #ffffff; }
.send:hover { background: var(--atlas); }
";

/// The fields of a command from the panel, by name.
pub fn fields(address: &str) -> HashMap<String, String> {
    let query = address.split_once('?').map_or("", |(_, query)| query);
    let query = query.split('#').next().unwrap_or_default();
    query
        .split('&')
        .filter(|pair| !pair.is_empty())
        .map(|pair| {
            let (name, value) = pair.split_once('=').unwrap_or((pair, ""));
            let decode = |text: &str| crate::url::percent_decode(&text.replace('+', " "));
            (decode(name), decode(value))
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_safe_addresses_and_pages_are_used() {
        assert_eq!(
            accepted("https://atlas.example.com/x"),
            Some("https://atlas.example.com".to_owned())
        );
        assert_eq!(
            accepted("localhost:5173"),
            Some("http://localhost:5173".to_owned())
        );
        assert_eq!(accepted("http://atlas.example.com"), None);
        assert_eq!(accepted("javascript:alert(1)"), None);
        let atlas = Atlas::at(Some("https://atlas.example.com".to_owned()), None);
        assert!(atlas.may_send("https://www.example.org/jobs/1"));
        for private in [
            "https://atlas.example.com/x",
            "https://mail.google.com/",
            "https://secure.chase.com/",
            "https://mychart.example.org/",
            "http://localhost:3000/",
            "http://192.168.1.2/",
            "file:///etc/hosts",
            "wavelength://start",
        ] {
            assert!(!atlas.may_send(private), "{private}");
        }
        assert!(keychain::plain("atl_AbC-123_x") && !keychain::plain("a\" -w b"));
        assert_eq!(query("a b&c/é"), "a+b%26c%2F%C3%A9");
    }

    /// Draws the panel in the ways it can look, for a person to look at:
    /// `PANEL_OUT=folder cargo test --features window panel_pictures -- --ignored`.
    #[test]
    #[ignore = "draws pictures to look at"]
    fn panel_pictures() {
        let Ok(out) = std::env::var("PANEL_OUT") else {
            return;
        };
        let base = "https://atlas.example.com".to_owned();
        let signed_in = || {
            let mut atlas = Atlas::at(Some(base.clone()), None);
            atlas.token = Some("atl_test".to_owned());
            atlas.signing = Signing::In;
            atlas.me = Json::parse(r#"{"name":"Ada Lovelace","demo_mode":false}"#);
            atlas
        };
        let job = Shown {
            url: "https://jobs.example.org/careers/senior-pm".to_owned(),
            title: "Senior Product Manager · Example Co".to_owned(),
            ..Shown::default()
        };
        let context = r#"{"company":{"id":"c1","name":"Example Co","url":"https://example.org","description":"Example Co makes scheduling software for clinics and small practices, with about 200 people across two offices."},
            "people":[{"id":"p1","name":"Grace Hopper","role":"VP Engineering"},{"id":"p2","name":"Alan Turing","role":"Staff Designer"}],
            "applications":[{"id":"a1","company_name":"Example Co","role":"Senior Product Manager","status":"Interviewing"},{"id":"a2","company_name":"Example Co","role":"Product Manager, Growth","status":"Applied"}],
            "applications_total":2,"scout_posts":[]}"#;
        let mut full = signed_in();
        full.contexts
            .insert(job.url.clone(), Json::parse(context).unwrap_or(Json::Null));
        full.asking = Asking {
            conversation: Some("c1".to_owned()),
            turn: Some("t1".to_owned()),
            question: "Who do I know there?".to_owned(),
            text: "You know two people at Example Co: Grace Hopper, who runs engineering, and Alan Turing on the design team. You last spoke with Grace in September.".to_owned(),
            status: "done".to_owned(),
            ..Asking::default()
        };
        let private = Shown {
            url: "https://mail.example.com/inbox".to_owned(),
            title: "Inbox".to_owned(),
            ..Shown::default()
        };
        let mut waiting = Atlas::at(Some(base.clone()), None);
        waiting.signing = Signing::Waiting {
            user_code: "BCDF-GHJK".to_owned(),
            link: format!("{base}/link?code=BCDF-GHJK"),
        };
        let mut saved = signed_in();
        saved.notice = Some(("Added to the pipeline.".to_owned(), false));
        let pictures = [
            ("signed-in-dark", full.panel(&job, true)),
            ("signed-in-light", full.panel(&job, false)),
            ("private", saved.panel(&private, true)),
            ("connect", Atlas::at(None, None).panel(&job, true)),
            (
                "sign-in",
                Atlas::at(Some(base.clone()), None).panel(&job, true),
            ),
            ("waiting", waiting.panel(&job, true)),
        ];
        for (name, html) in pictures {
            let viewport = crate::page::Viewport {
                width: 360,
                height: 1500,
            };
            let mut font =
                |url: &str| (url == crate::pages::FONT_URL).then(|| crate::pages::FONT.to_vec());
            let page = crate::page::Page::open(&html, "wavelength://atlas", viewport, &mut font);
            let path = std::path::Path::new(&out).join(format!("{name}.png"));
            assert!(page.render_scaled(0.0, 2).save(&path).is_ok(), "{name}");
        }
    }

    #[test]
    fn an_answer_is_put_into_the_panel_as_it_arrives() {
        use crate::page::{Page, Viewport};
        // What the window does with a panel while an answer is written: the text of one
        // element changes, and the page shows it without being made again.
        let html = "<!doctype html><body style='margin:0;width:200px'><p class=q>Why?</p><p class=a>Be</p>";
        let viewport = Viewport {
            width: 200,
            height: 100,
        };
        let mut page = Page::open(html, "wavelength://atlas", viewport, &mut |_| None);
        let (before, short) = (page.appearance(), page.content_height());
        let node = page.select("p.a").unwrap_or_default()[0];
        let longer = "Because &lt;it&gt; is so. ".repeat(30);
        page.mutate(|doc| doc.set_inner_html(node, &longer));
        assert_ne!(page.appearance(), before);
        assert!(page.content_height() > short + 100.0);
        assert!(page.text().contains("Because <it> is so."));
    }

    #[test]
    fn what_atlas_stages_is_done_or_asked_about() {
        let mut atlas = Atlas::off();
        let staged = r#"{"held":false,"actions":[
            {"id":"a1","kind":"open_url","payload":{"url":"https://example.org/a","background":true},"source":"atlas","confirm":false},
            {"id":"a2","kind":"open_tabs","payload":{"urls":["https://example.org/b","http://user@evil.test/","javascript:alert(1)","https://example.org/c"]},"source":"mcp","confirm":true},
            {"id":"a3","kind":"notify","payload":{"title":"<b>Heads up</b>","body":"Three new roles","url":"https://example.org/roles"},"source":"chat","confirm":true},
            {"id":"a4","kind":"run_script","payload":{"code":"1"},"source":"atlas","confirm":false},
            {"id":"a5","kind":"open_url","payload":{"url":"file:///etc/passwd"},"source":"atlas","confirm":false},
            {"id":"../x","kind":"open_url","payload":{"url":"https://example.org/"},"source":"atlas","confirm":false}]}"#;
        atlas.take_staged(&Json::parse(staged).unwrap_or(Json::Null));
        // What the person staged is done at once; what an agent did waits.
        assert_eq!(
            atlas.take_opens(),
            [("https://example.org/a".to_owned(), true)]
        );
        assert!(atlas.take_attention() && !atlas.take_attention());
        let html = atlas.staged_html();
        for part in [
            "An agent wants to open 2 tabs",
            "<li>https://example.org/b</li><li>https://example.org/c</li>",
            "&lt;b&gt;Heads up&lt;/b&gt;",
            "Three new roles",
            "href=\"https://example.org/roles\"",
        ] {
            assert!(html.contains(part), "{part}\n{html}");
        }
        assert!(!html.contains("evil") && !html.contains("javascript"));
        // The same thing handed out again is not asked about twice.
        atlas.take_staged(&Json::parse(staged).unwrap_or(Json::Null));
        assert_eq!(atlas.waiting.len(), 1);
        atlas.take_opens();
        atlas.answer_staged(true);
        let both = [
            ("https://example.org/b".to_owned(), true),
            ("https://example.org/c".to_owned(), true),
        ];
        assert_eq!(atlas.take_opens(), both);
        assert!(atlas.waiting.is_empty());
        atlas.drop_told(0);
        atlas.drop_told(0);
        assert!(atlas.told.is_empty() && atlas.staged_html().is_empty());
        // Said no to, nothing is opened; and nothing is while the screen is shared.
        atlas.take_staged(&Json::parse(staged).unwrap_or(Json::Null));
        atlas.take_opens();
        atlas.answer_staged(false);
        assert!(atlas.take_opens().is_empty());
        let held = staged.replace("\"held\":false", "\"held\":true");
        atlas.told.clear();
        atlas.take_staged(&Json::parse(&held).unwrap_or(Json::Null));
        assert!(atlas.take_opens().is_empty() && atlas.waiting.is_empty() && atlas.told.is_empty());
    }

    #[test]
    fn saving_to_atlas_is_behind_the_menu() {
        let mut atlas = Atlas::off();
        atlas.signing = Signing::In;
        atlas.base = Some("https://atlas.example.com".to_owned());
        let page = Shown {
            url: "https://jobs.example.org/careers/senior-pm".to_owned(),
            ..Shown::default()
        };
        let closed = atlas.panel(&page, false);
        assert!(!closed.contains("Save to Atlas") && !closed.contains("sign-out"));
        assert!(
            closed.contains("wavelength://atlas/menu") || closed.contains("menu' title='More'")
        );
        assert!(closed.contains("Ask about this page"));
        atlas.toggle_menu();
        let open = atlas.panel(&page, false);
        for part in [
            "Save to Atlas",
            "Add to pipeline",
            "Never send this site",
            "Sign out",
        ] {
            assert!(open.contains(part), "{part}");
        }
    }

    #[test]
    fn a_question_with_a_picture_is_a_form_with_a_file() {
        let picture = [0x89, b'P', b'N', b'G', 0, 255, b'\r', b'\n'];
        let fields = [
            ("question", "What is \"this\"?".to_owned()),
            ("web_search", "false".to_owned()),
        ];
        let (kind, body) = form(&fields, &[("screenshot.png", "image/png", &picture)]);
        let boundary = kind
            .strip_prefix("multipart/form-data; boundary=")
            .unwrap_or_default();
        assert!(!boundary.is_empty());
        let text = String::from_utf8_lossy(&body);
        let question = format!(
            "--{boundary}\r\nContent-Disposition: form-data; name=\"question\"\r\n\r\nWhat is \"this\"?\r\n"
        );
        assert!(text.starts_with(&question), "{text}");
        assert!(text.contains("name=\"web_search\"\r\n\r\nfalse\r\n"));
        assert!(text.contains(
            "name=\"files\"; filename=\"screenshot.png\"\r\nContent-Type: image/png\r\n\r\n"
        ));
        assert!(body.windows(picture.len()).any(|part| part == picture));
        assert!(text.ends_with(&format!("\r\n--{boundary}--\r\n")));
        // A field that holds the line between parts gets another line.
        let tricky = [("question", "--wavelength-form-7d3f9a1c".to_owned())];
        assert_ne!(form(&tricky, &[]).0, kind);
    }

    #[test]
    fn an_answer_shows_its_steps_and_then_its_sources() {
        let mut atlas = Atlas::off();
        atlas.asking.question = "Why?".to_owned();
        atlas.asking.turn = Some("t1".to_owned());
        atlas.asking.status = "running".to_owned();
        let turn = |text: &str, status: &str| {
            let json = format!(
                r#"{{"turn_id":"t1","status":"{status}","text":"{text}","phases":[{{"id":"a","label":"Reading <the> page","status":"done"}},{{"id":"b","label":"Searching the web","status":"running"}},{{"id":"c","label":"Skipped","status":"skipped"}}],
                "sources":[{{"title":"Example & Co","url":"https://example.org/a"}},{{"title":"Bad","url":"javascript:alert(1)"}}]}}"#
            );
            Event::Turn(Json::parse(&json).unwrap_or(Json::Null))
        };
        atlas.take(turn("", "running"));
        let thinking = atlas.thread();
        assert!(
            thinking.contains("<span>Reading &lt;the&gt; page</span>"),
            "{thinking}"
        );
        assert!(thinking.contains("<span class=dots>•••</span><span>Searching the web</span>"));
        assert!(
            !thinking.contains("Skipped")
                && !thinking.contains("Sources")
                && !thinking.contains("Thinking")
        );
        assert!(thinking.contains("answer-now"));
        // That the chat is at work is said plainly, with what it is at.
        assert!(
            thinking.contains("<span class=wave></span><span class=doing>Searching the web</span>")
        );
        assert_eq!(atlas.answer(), None);
        atlas.take(turn("Be", "running"));
        assert!(
            atlas
                .thread()
                .contains("<span class=doing>Atlas is writing</span>")
        );
        atlas.take(turn("Because.", "done"));
        let done = atlas.thread();
        assert!(
            done.contains("<div class=a><p>Because.</p></div>") && !done.contains("class=step")
        );
        assert!(done.contains("<a class=link href=\"https://example.org/a\">Example &amp; Co</a>"));
        assert!(!done.contains("javascript") && !done.contains("answer-now"));
        assert!(!done.contains("class=live"));
        assert_eq!(
            atlas.answer(),
            Some(("div.a", "<p>Because.</p>".to_owned()))
        );
    }

    #[test]
    fn the_sign_that_the_chat_is_at_work_moves() {
        use crate::page::{Page, Viewport};
        let mut atlas = Atlas::off();
        atlas.signing = Signing::In;
        atlas.base = Some("https://atlas.example.com".to_owned());
        atlas.asking.question = "Why?".to_owned();
        atlas.asking.status = "running".to_owned();
        let html = atlas.panel(&Shown::default(), false);
        assert!(html.contains("Atlas is answering…") && html.contains("Atlas is thinking"));
        let viewport = Viewport {
            width: 360,
            height: 600,
        };
        let mut page = Page::open(&html, "wavelength://atlas", viewport, &mut |_| None);
        page.animate(0.0);
        let first = page.render_scaled(0.0, 1);
        let moved = (1..=40).any(|step| page.animate(f64::from(step) * 50.0));
        assert!(moved, "nothing on the panel moves");
        let later = (1..=40).any(|step| {
            page.animate(2000.0 + f64::from(step) * 50.0);
            first.data() != page.render_scaled(0.0, 1).data()
        });
        assert!(later, "the panel looks the same all along");
    }

    #[test]
    fn answers_are_shown_as_the_markdown_they_are_written_in() {
        let answer = "I don't have notes on **Fossik**, only the page (`fossik.tech`).\n\n### What Fossik Is\n**Fossik AI** is *AI-native*.\nIt has 2 * 3 parts.\n\n* **Grading:** tracks **100M+** properties\n* Runs [the site](https://fossik.tech/a?b=1&c=2) and [a trick](javascript:void)\n\n1. First\n2. Second\n\n```\nlet x = <b>1</b>;\n```\n<script>alert(1)</script>";
        let html = markdown(answer);
        for part in [
            "<p>I don't have notes on <b>Fossik</b>, only the page (<code>fossik.tech</code>).</p>",
            "<h5>What Fossik Is</h5>",
            "<p><b>Fossik AI</b> is <i>AI-native</i>.\nIt has 2 * 3 parts.</p>",
            "<ul><li><b>Grading:</b> tracks <b>100M+</b> properties</li>",
            "<a class=link href=\"https://fossik.tech/a?b=1&amp;c=2\">the site</a> and a trick</li></ul>",
            "<ol><li>First</li><li>Second</li></ol>",
            "<pre>let x = &lt;b&gt;1&lt;/b&gt;;</pre>",
            "<p>&lt;script&gt;alert(1)&lt;/script&gt;</p>",
        ] {
            assert!(html.contains(part), "{part}\n{html}");
        }
        assert!(!html.contains("javascript") && !html.contains("<script"));
        // Cut off while it is being written, it is still whole.
        assert_eq!(
            markdown("**bold and `code"),
            "<p><b>bold and <code>code</code></b></p>"
        );
        assert_eq!(markdown("```\nhalf"), "<pre>half</pre>");
    }

    #[test]
    fn the_box_questions_are_typed_in_shows_that_it_has_the_keys() {
        use crate::page::{Page, Viewport};
        let mut atlas = Atlas::off();
        atlas.signing = Signing::In;
        atlas.base = Some("https://atlas.example.com".to_owned());
        let html = atlas.panel(&Shown::default(), false);
        let viewport = Viewport {
            width: 360,
            height: 400,
        };
        let mut page = Page::open(&html, "wavelength://atlas", viewport, &mut |_| None);
        page.show_caret();
        page.animate(0.0);
        let plain = page.render_scaled(0.0, 1);
        let field = page.select("textarea[name=question]").unwrap_or_default()[0];
        page.focus(Some(field));
        page.animate(10.0);
        let focused = page.render_scaled(0.0, 1);
        // Ringed, and with a cursor in it,
        assert!(plain.data() != focused.data());
        // which goes and comes back.
        assert!(page.animate(600.0), "the cursor does not blink");
        let blinked = page.render_scaled(0.0, 1);
        assert!(blinked.data() != focused.data() && blinked.data() != plain.data());
    }
}
