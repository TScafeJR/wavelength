//! The native operations scripts are given. Everything else a page expects of
//! a browser is written on top of these, in `web.js`.
//!
//! Nothing here knows which JavaScript engine is calling, and no operation
//! calls back into one.

use std::cell::{Cell, RefCell};
use std::collections::{HashMap, HashSet, VecDeque};
use std::io::Read;
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::Arc;
use std::sync::mpsc::{Receiver, Sender, channel};
use std::time::{Duration, Instant};

use super::socket::{self, Socket};
use super::speech::{Speech, Wish};
use crate::css::Media;
use crate::dom::{NodeData, NodeId};
use crate::edit::Selection;
use crate::engine::canvas;
use crate::engine::marking::TextPoint;
use crate::engine::paint::Framed;
use crate::engine::raster::{FillRule, Path, Transform};
use crate::engine::style::{ComputedStyle, Display, LineHeight, Overflow, Position, TextAlign};
use crate::engine::text::read_font;
use crate::image::Image;
use crate::net::{self, Credentials, Opened, Reply, Request, Stop};
use crate::page::Page;
use crate::policy::{self, Mode};
use crate::profile::{Profile, TabStorage};
use crate::url;
use crate::values::Rgba;

/// How requests are sent, so that tests can stay off the network.
pub type Transport = Arc<dyn Fn(&Request) -> Result<Opened, String> + Send + Sync>;

/// An argument or result of a native operation.
#[derive(Debug, Clone, PartialEq)]
pub enum Value {
    /// `null` or `undefined`.
    Null,
    /// A boolean.
    Bool(bool),
    /// A number.
    Number(f64),
    /// A string.
    Text(String),
    /// Bytes, as a `Uint8Array`.
    Bytes(Vec<u8>),
    /// A list of numbers.
    Numbers(Vec<f64>),
    /// A list of strings.
    Texts(Vec<String>),
}

/// What a finished request was for.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Purpose {
    /// `fetch()`, by the id the script gave it.
    Fetch(u32),
    /// A stylesheet for a `link` element.
    Stylesheet(NodeId),
    /// A picture for an `img` element.
    Picture(NodeId),
    /// A script element's source.
    Script(NodeId),
    /// A picture the styles ask for, by its address as it is written there.
    Style(String),
    /// A font the page's text asks for.
    Font,
    /// A stylesheet that others import.
    Import,
    /// The page in an `iframe` element.
    Frame(NodeId),
}

/// What becomes of requests.
pub enum News {
    /// One has finished, or for `fetch()`, its reply has begun.
    Finished(Finished),
    /// A part of the body for `fetch()` has arrived.
    Part(u32, Vec<u8>),
    /// The body for `fetch()` is over, or has broken off.
    End(u32, Result<(), String>),
}

/// A request that has finished.
pub struct Finished {
    /// What it was for.
    pub purpose: Purpose,
    /// The address that was asked for.
    pub url: String,
    /// The reply, or why there is none.
    pub result: Result<Reply, String>,
}

/// What a page is given by the session and the tab it is opened in.
#[derive(Clone)]
pub struct Context {
    /// How requests are sent.
    pub transport: Transport,
    /// What the session remembers.
    pub profile: Arc<Profile>,
    /// What the tab remembers.
    pub tab: Arc<TabStorage>,
    /// The program that listens, where pages may.
    pub listener: Option<PathBuf>,
    /// The addresses of the pages around this one, the nearest first.
    pub around: Vec<String>,
    /// Whether the page's scripts do not run.
    pub inert: bool,
    /// Whether the page may open something in the place of those around it.
    pub may_leave: bool,
    /// Whether another page opened the window this one is in.
    pub opened: bool,
    /// What asks people things for the page.
    pub asker: Option<Rc<dyn Asker>>,
    /// The line to the page that started this one, where this is a worker.
    pub worker: Option<super::workers::Link>,
}

/// Whom a message goes to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Target {
    /// The page around.
    Parent,
    /// The outermost page.
    Top,
    /// The page in an `iframe` element.
    Frame(NodeId),
}

/// Asks people things on behalf of pages, as the browser around them does.
pub trait Asker {
    /// Whether the page with a number is the one people look at, which may ask.
    fn shows(&self, page: u64) -> bool;
    /// Says something.
    fn alert(&self, site: &str, text: &str);
    /// Asks a question that is answered with yes or no.
    fn confirm(&self, site: &str, text: &str) -> bool;
    /// Asks for a line of text, or nothing.
    fn prompt(&self, site: &str, text: &str, default: &str) -> Option<String>;
    /// Asks for files, of the types `accept` names, or a folder.
    fn files(&self, accept: &[String], many: bool, folder: bool) -> Vec<PathBuf>;
    /// Asks which entry of a menu is meant: each with whether it can be chosen.
    fn choose(&self, entries: &[(String, bool)], current: Option<usize>) -> Option<usize>;
    /// Asks for a date or a time, as the type of an `input` element says, written as its value.
    fn date(&self, kind: &str, value: &str) -> Option<String>;
    /// Asks for a colour, written as `#rrggbb`.
    fn color(&self, value: &str) -> Option<String>;
}

/// What a page wants to save in the downloads.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Saving {
    /// What it has.
    Bytes(Vec<u8>),
    /// What is at an address.
    Address(String),
}

/// Something a page wants of the browser around it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Errand {
    /// A window, by the number the page gave it. Without one the page keeps no hold of it.
    Open(Option<u32>, String),
    /// Another address in a window it opened.
    Go(u32, String),
    /// A window it opened is to be seen.
    Focus(u32),
    /// A window it opened is to close, or the page's own.
    Close(Option<u32>),
    /// A message to a window it opened, or to the one that opened it.
    Say(Option<u32>, Saying),
    /// Text for the clipboard.
    Copy(String),
    /// The text on the clipboard, for a request with a number.
    Paste(u32),
    /// Something to keep in the downloads, with the name it is to have.
    Save(String, Saving),
}

/// A message between windows.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Saying {
    /// What it says, as the platform writes it down.
    pub data: String,
    /// The origin it is meant for, or `*`.
    pub origin: String,
    /// The origin it is from.
    pub sender: String,
}

/// A message from a page to one around it or in it.
#[derive(Debug, Clone)]
pub struct Message {
    /// Whom it goes to.
    pub to: Target,
    /// What it says, as the platform writes it down.
    pub data: String,
    /// The origin it is meant for, or `*`.
    pub origin: String,
    /// The origin it is from.
    pub sender: String,
}

impl Context {
    /// A new session with one tab, using the network.
    pub fn new() -> Self {
        Self::in_tab(Arc::default(), Arc::default())
    }

    /// A tab of an existing session, using the network.
    pub fn in_tab(profile: Arc<Profile>, tab: Arc<TabStorage>) -> Self {
        let cookies = Arc::clone(&profile);
        Self {
            transport: Arc::new(move |request| {
                let mut request = request.clone();
                let with_cookies = request.credentials == Credentials::Include;
                if with_cookies {
                    cookies.attach(&mut request, crate::cookies::From::SameSite);
                }
                let opened = net::open(&request).map_err(|error| error.to_string())?;
                if with_cookies {
                    cookies.keep(&opened.reply);
                }
                Ok(opened)
            }),
            profile,
            tab,
            listener: None,
            around: Vec::new(),
            inert: false,
            may_leave: true,
            opened: false,
            asker: None,
            worker: None,
        }
    }
}

impl Default for Context {
    fn default() -> Self {
        Self::new()
    }
}

/// The state scripts on one page act on.
pub struct Host {
    /// The page.
    pub page: RefCell<Page>,
    /// What the page wants opened in the place of those around it.
    outward: RefCell<Option<Request>>,
    /// Messages to the pages around this one and in it.
    outbox: RefCell<Vec<Message>>,
    /// What the page wants of the browser.
    errands: RefCell<Vec<Errand>>,
    /// The pages this one knows of and how: frames by their element, and windows by number.
    relatives: RefCell<HashMap<i64, u64>>,
    /// The transactions on databases that are under way.
    transactions: RefCell<HashSet<u64>>,
    /// The files someone chose for the page.
    chosen: RefCell<Vec<PathBuf>>,
    /// How many dialogs came hard on each other, and when the last one closed.
    dialogs: Cell<(u32, Option<Instant>)>,
    /// The page as last drawn for the page around it.
    shown: RefCell<Option<Shown>>,
    /// What listens for the page.
    pub speech: Speech,
    /// The fonts and imported stylesheets that have been asked for.
    pub fonts: RefCell<HashSet<String>>,
    /// How far the page is scrolled.
    pub scroll: Cell<(f32, f32)>,
    /// Console output, oldest first.
    pub console: RefCell<VecDeque<String>>,
    /// How many lines the console was ever given.
    pub logged: Cell<u64>,
    /// Where a script asked to navigate.
    pub navigation: RefCell<Option<Request>>,
    /// How many requests are under way.
    pub in_flight: Cell<usize>,
    context: Context,
    /// This page's number in the session.
    number: u64,
    /// How many storage changes this page has heard of.
    heard: Cell<usize>,
    sockets: RefCell<HashMap<u32, Socket>>,
    socket_sender: Sender<(u32, socket::Event)>,
    /// Where news of sockets arrives.
    pub socket_receiver: Receiver<(u32, socket::Event)>,
    sender: Sender<News>,
    /// Where news of requests arrives.
    pub receiver: Receiver<News>,
    /// What ends each `fetch()` that is under way, and whether the page is busy with it.
    fetches: RefCell<HashMap<u32, (Stop, bool)>>,
    started: Instant,
    /// The workers the page has started.
    pub workers: super::workers::Workers,
    /// What media elements play, by element.
    players: RefCell<HashMap<NodeId, Playing>>,
}

/// A media element's player, and what is known of what it plays.
struct Playing {
    player: crate::player::Player,
    /// The size of the video, once it is known.
    size: Option<(u32, u32)>,
    /// The size its pictures were last asked for at.
    asked: (u32, u32),
    /// Whether it said it cannot play what it was given.
    failed: bool,
}

const MAX_CONSOLE: usize = 500;
/// How much one `fetch()` may bring, in bytes.
const MAX_FETCH: usize = 512 * 1024 * 1024;

impl Host {
    /// Wraps a page.
    pub fn new(page: Page, context: Context) -> Self {
        let (sender, receiver) = channel();
        let (socket_sender, socket_receiver) = channel();
        Self {
            page: RefCell::new(page),
            outward: RefCell::default(),
            outbox: RefCell::default(),
            errands: RefCell::default(),
            chosen: RefCell::default(),
            transactions: RefCell::default(),
            relatives: RefCell::default(),
            dialogs: Cell::new((0, None)),
            shown: RefCell::default(),
            speech: Speech::new(context.listener.clone()),
            fonts: RefCell::default(),
            scroll: Cell::new((0.0, 0.0)),
            console: RefCell::default(),
            logged: Cell::new(0),
            navigation: RefCell::default(),
            in_flight: Cell::new(0),
            fetches: RefCell::default(),
            number: context.profile.new_page(),
            heard: Cell::new(context.profile.change_count()),
            context,
            sockets: RefCell::default(),
            socket_sender,
            socket_receiver,
            sender,
            receiver,
            started: Instant::now(),
            workers: super::workers::Workers::default(),
            players: RefCell::default(),
        }
    }

    /// Whether media is still finding out what it plays: how long, and how large.
    pub fn media_loading(&self) -> bool {
        self.players
            .borrow()
            .values()
            .any(|playing| playing.size.is_none() && !playing.failed)
    }

    /// Brings what media elements play up to date: puts their latest pictures in the page,
    /// asks for pictures as large as each is shown, and says what each player said, by
    /// element.
    pub fn turn_media(&self) -> Vec<(NodeId, String)> {
        let mut said = Vec::new();
        let mut players = self.players.borrow_mut();
        if players.is_empty() {
            return said;
        }
        let scale = super::display().map_or(2, |display| display.scale.max(1)) as f32;
        let mut page = self.page.borrow_mut();
        for (&node, playing) in players.iter_mut() {
            for line in playing.player.news() {
                let parts: Vec<&str> = line.split('\t').collect();
                if let ["meta", _, width, height] = parts[..]
                    && let (Ok(width), Ok(height)) = (width.parse(), height.parse())
                    && width > 0
                    && height > 0
                {
                    playing.size = Some((width, height));
                }
                playing.failed |= line.starts_with("error");
                said.push((node, line));
            }
            if let Some(size) = playing.size
                && let Some(frame) = playing.player.take_frame()
            {
                page.show_frame(node, frame.image, size);
            }
            // As many pixels as the element covers, and no more.
            let shown = page.bounds(node).map_or((0, 0), |rect| {
                (
                    (rect.width * scale).ceil() as u32,
                    (rect.height * scale).ceil() as u32,
                )
            });
            if shown != playing.asked && shown.0 > 0 && shown.1 > 0 {
                playing.asked = shown;
                playing
                    .player
                    .tell(&format!("size\t{}\t{}", shown.0, shown.1));
            }
        }
        said
    }

    /// The address of the page.
    pub fn url(&self) -> String {
        self.page.borrow().url().unwrap_or("about:blank").to_owned()
    }

    /// Milliseconds since the page started.
    pub fn now(&self) -> f64 {
        self.started.elapsed().as_secs_f64() * 1000.0
    }

    /// Adds a line to the console.
    pub fn log(&self, line: String) {
        let mut console = self.console.borrow_mut();
        if console.len() == MAX_CONSOLE {
            console.pop_front();
        }
        console.push_back(line);
        self.logged.set(self.logged.get() + 1);
    }

    /// Loads something now, on this thread.
    pub fn load(&self, target: &str, mode: Mode) -> Result<Reply, String> {
        load(&self.url(), get(target), mode, &self.context.transport)
    }

    /// Loads several things at once, in the order asked.
    pub fn load_all(&self, targets: &[String], mode: Mode) -> Vec<Result<Reply, String>> {
        load_for(&self.url(), targets, mode, &self.context.transport)
    }

    /// Makes a request and waits for the answer.
    fn load_now(&self, request: Request) -> Result<Reply, String> {
        load(&self.url(), request, Mode::Cors, &self.context.transport)
    }

    /// Asks for the pictures the page's styles have come to need.
    pub fn load_style_pictures(&self) {
        let wanted = self.page.borrow().wanted_pictures();
        for (address, absolute) in wanted {
            let mut page = self.page.borrow_mut();
            // Until it arrives there is none, which also keeps it from being asked for twice.
            page.add_picture(&address, url::data(&absolute).as_deref());
            if !absolute.starts_with("data:") {
                drop(page);
                self.start(
                    Purpose::Style(address.to_string()),
                    get(&absolute),
                    Mode::Resource,
                );
            }
        }
    }

    /// The addresses of this page and those around it, the nearest first.
    pub fn around(&self) -> Vec<String> {
        let mut around = vec![self.url()];
        around.extend(self.context.around.iter().cloned());
        around
    }

    /// Whether the page is shown inside another.
    pub fn is_framed(&self) -> bool {
        !self.context.around.is_empty()
    }

    /// Whether the page's scripts do not run.
    pub fn is_inert(&self) -> bool {
        self.context.inert
    }

    /// What a page in a frame at an address is given.
    pub fn context_within(&self, address: &str, scripts: bool, same_origin: bool) -> Context {
        let mut context = self.context.clone();
        // Other sites do not get to see what is remembered of them here.
        if !same_origin || !crate::cookies::same_site(&self.url(), address) {
            context.transport = super::frames::anonymous(&self.context);
            context.profile = Arc::default();
            context.tab = Arc::default();
        }
        context.listener = None;
        context.opened = false;
        context.worker = None;
        context.around = self.around();
        context.inert |= !scripts;
        context
    }

    /// Asks for an address to be opened in the place of the pages around, if that may be.
    pub fn leave(&self, request: Request) {
        if self.context.may_leave && request.url.starts_with("http") {
            self.outward.replace(Some(request));
        }
    }

    /// What the page wants opened in the place of those around it.
    pub fn take_outward(&self) -> Option<Request> {
        self.outward.borrow_mut().take()
    }

    /// Sends a message.
    pub fn send(&self, message: Message) {
        const MOST: usize = 10_000;
        let mut outbox = self.outbox.borrow_mut();
        if outbox.len() < MOST {
            outbox.push(message);
        }
    }

    /// Takes the messages to some targets.
    pub fn take_messages(&self, wanted: impl Fn(&Target) -> bool) -> Vec<Message> {
        let mut outbox = self.outbox.borrow_mut();
        let (taken, kept) = outbox.drain(..).partition(|message| wanted(&message.to));
        *outbox = kept;
        taken
    }

    /// Asks something of the browser.
    pub fn ask(&self, errand: Errand) {
        const MOST: usize = 1000;
        let mut errands = self.errands.borrow_mut();
        if errands.len() < MOST {
            errands.push(errand);
        }
    }

    /// What the page wants of the browser.
    pub fn take_errands(&self) -> Vec<Errand> {
        self.errands.take()
    }

    /// What may ask people something for the page now: only for the page that is seen, and
    /// right after a click where `active`.
    fn asker(&self, active: bool) -> Option<Rc<dyn Asker>> {
        let asker = self.context.asker.as_ref()?;
        let fine = asker.shows(self.number) && (!active || self.speech.is_active());
        fine.then(|| Rc::clone(asker))
    }

    /// Shows a dialog: `alert`, `confirm` or `prompt`. A page that shows one after another
    /// at once has them answered for it, as if they were closed.
    fn dialog(&self, kind: &str, text: &str, default: &str) -> Value {
        const HASTY: Duration = Duration::from_millis(500);
        const MOST: u32 = 3;
        let refused = match kind {
            "confirm" => Value::Bool(false),
            _ => Value::Null,
        };
        let (hasty, last) = self.dialogs.get();
        // A page in another site's page may not interrupt.
        let around = self.around();
        let foreign = around
            .iter()
            .any(|page| policy::origin(page) != policy::origin(&around[0]));
        let Some(asker) = self.asker(false).filter(|_| hasty < MOST && !foreign) else {
            return refused;
        };
        let site = self.site().unwrap_or_else(|| self.url());
        let answer = match kind {
            "alert" => {
                asker.alert(&site, text);
                Value::Null
            }
            "confirm" => Value::Bool(asker.confirm(&site, text)),
            _ => asker
                .prompt(&site, text, default)
                .map_or(Value::Null, Value::Text),
        };
        let soon = last.is_some_and(|last| last.elapsed() < HASTY);
        self.dialogs
            .set((if soon { hasty + 1 } else { 0 }, Some(Instant::now())));
        answer
    }

    /// The number of the page, which no other page of the session has.
    pub fn number(&self) -> u64 {
        self.number
    }

    /// Notes another page this one is related to: a frame by its element's number, the page
    /// that opened this one as -1, the one around it as -2, the outermost as -3, and a window
    /// it opened as -1000 less its number.
    pub fn know(&self, relation: i64, page: Option<u64>) {
        let mut relatives = self.relatives.borrow_mut();
        match page {
            Some(page) => relatives.insert(relation, page),
            None => relatives.remove(&relation),
        };
    }

    /// The page this one is related to in a way.
    pub fn relative(&self, relation: i64) -> Option<u64> {
        self.relatives.borrow().get(&relation).copied()
    }

    /// Whether another page is of the same origin, in the same session, so that each may
    /// reach into the other.
    pub fn is_akin(&self, other: &Host) -> bool {
        let origin = policy::origin(&self.url());
        origin.is_some()
            && origin == policy::origin(&other.url())
            && Arc::ptr_eq(&self.context.profile, &other.context.profile)
    }

    /// What tells apart the pages that may reach into each other.
    pub fn realm(&self) -> Option<String> {
        let origin = policy::origin(&self.url())?;
        Some(format!("{origin} {:p}", Arc::as_ptr(&self.context.profile)))
    }

    /// What the page's `indexedDB` is under: its origin, and a database.
    fn database(&self, name: &str) -> (String, String) {
        (self.storage_key(), name.to_owned())
    }

    /// Notes a transaction the page began, or that it is over. Those under way end with the page.
    fn note_transaction(&self, transaction: u64, open: bool) {
        let mut open_ones = self.transactions.borrow_mut();
        match open {
            true => open_ones.insert(transaction),
            false => open_ones.remove(&transaction),
        };
    }

    /// The transaction an operation names, if it is one of the page's.
    fn transaction(&self, arguments: &Arguments) -> Option<u64> {
        let transaction = arguments.number(0) as u64;
        let own = self.transactions.borrow().contains(&transaction);
        own.then_some(transaction)
    }

    /// The databases other pages ask this one to close.
    pub fn asked_to_close(&self) -> Vec<String> {
        let profile = &self.context.profile;
        profile.asked_to_close(&self.storage_key(), self.number)
    }

    /// The text that is selected, unless it is secret.
    fn selected_text(&self) -> Option<String> {
        let page = self.page.borrow();
        if page.has_marked() {
            return Some(page.marked_text());
        }
        let field = page.focused().filter(|&field| page.is_text_field(field))?;
        let text = page.value(field);
        let (start, end) = page.selection(field).within(&text).range();
        (!page.is_secret(field) && start < end).then(|| text[start..end].to_owned())
    }

    /// The site the page is of, for what people decide about it.
    pub fn site(&self) -> Option<String> {
        policy::origin(&self.url())
    }

    /// Takes what someone decided about the page listening.
    pub fn let_listen(&self, allowed: bool) {
        if let Some(site) = self.site() {
            self.context.profile.let_listen(&site, allowed);
        }
        self.speech.answer(allowed);
    }

    /// Starts loading the fonts the page's text asks for, and stylesheets that others import.
    pub fn load_fonts(&self) {
        let (fonts, imports) = {
            let page = self.page.borrow();
            (page.wanted_fonts(), page.wanted_imports())
        };
        let mut started = self.fonts.borrow_mut();
        let mut here = Vec::new();
        for (purpose, addresses) in [(Purpose::Font, fonts), (Purpose::Import, imports)] {
            for address in addresses {
                if !started.insert(address.clone()) {
                    continue;
                }
                match url::data(&address) {
                    Some(data) if purpose == Purpose::Font => here.push((address, Some(data))),
                    Some(data) => {
                        let css = String::from_utf8_lossy(&data).into_owned();
                        self.page.borrow_mut().add_import(&address, &css, &address);
                    }
                    None => self.start(purpose.clone(), get(&address), Mode::Resource),
                }
            }
        }
        self.page.borrow_mut().add_fonts(here);
    }

    /// Starts a request on a thread of its own.
    pub fn start(&self, purpose: Purpose, request: Request, mode: Mode) {
        self.in_flight.set(self.in_flight.get() + 1);
        let (page, transport, sender) = (
            self.url(),
            Arc::clone(&self.context.transport),
            self.sender.clone(),
        );
        std::thread::spawn(move || {
            let url = request.url.clone();
            let result = load(&page, request, mode, &transport);
            // The page may be gone by now, and then nobody is listening.
            let _ = sender.send(News::Finished(Finished {
                purpose,
                url,
                result,
            }));
        });
    }

    /// Starts a request for `fetch()`, whose reply is handed over as it arrives. The page is not
    /// `busy` with one that may never end.
    fn fetch(&self, id: u32, mut request: Request, busy: bool) {
        request.streams = true;
        let stop = request.stop.clone();
        self.fetches.borrow_mut().insert(id, (stop, busy));
        self.in_flight.set(self.in_flight.get() + usize::from(busy));
        let (page, transport, sender) = (
            self.url(),
            Arc::clone(&self.context.transport),
            self.sender.clone(),
        );
        std::thread::spawn(move || {
            let url = request.url.clone();
            let stop = request.stop.clone();
            let opened = policy::perform(&page, request, Mode::Cors, &|request| match stop
                .is_stopped()
            {
                true => Err("stopped".to_owned()),
                false => transport(request),
            });
            let (head, body) = match opened {
                Ok(mut opened) => {
                    let body = std::mem::take(&mut opened.reply.body);
                    let head = opened.reply.clone();
                    opened.reply.body = body;
                    (Ok(head), Some(opened))
                }
                Err(error) => (Err(error), None),
            };
            let purpose = Purpose::Fetch(id);
            let _ = sender.send(News::Finished(Finished {
                purpose,
                url,
                result: head,
            }));
            if let Some(body) = body {
                let mut room = MAX_FETCH;
                let result = body.read(|part| {
                    let fits = part.len() <= room;
                    room = room.saturating_sub(part.len());
                    fits && sender.send(News::Part(id, part)).is_ok()
                });
                let _ = sender.send(News::End(id, result));
            }
        });
    }

    /// Whether a `fetch()` is still wanted.
    pub fn is_fetching(&self, id: u32) -> bool {
        self.fetches.borrow().contains_key(&id)
    }

    /// The page goes away, and what it was still waiting for goes with it.
    pub fn leave_off(&self) {
        for (_, (stop, _)) in self.fetches.borrow_mut().drain() {
            stop.stop();
        }
        self.workers.end_all();
        self.players.borrow_mut().clear();
        self.sockets.borrow_mut().clear();
        self.speech.hush();
        let profile = &self.context.profile;
        let mut store = profile.databases();
        for transaction in self.transactions.borrow_mut().drain() {
            store.abort(transaction);
        }
        drop(store);
        profile.disconnect(self.number);
    }

    /// A `fetch()` is over, or no longer wanted.
    pub fn end_fetch(&self, id: u32) {
        let ended = self.fetches.borrow_mut().remove(&id);
        if let Some((stop, busy)) = ended {
            stop.stop();
            let left = self.in_flight.get().saturating_sub(usize::from(busy));
            self.in_flight.set(left);
        }
    }

    /// What this page's storage is kept under. A page without an origin has its own.
    fn storage_key(&self) -> String {
        policy::origin(&self.url()).unwrap_or_else(|| format!("page {}", self.number))
    }

    /// Changes other pages made to what this one can read in `localStorage`.
    pub fn storage_news(&self) -> Vec<crate::profile::Change> {
        let profile = &self.context.profile;
        if profile.change_count() == self.heard.get() {
            return Vec::new();
        }
        let (news, seen) = profile.changes(self.heard.get(), &self.storage_key(), self.number);
        self.heard.set(seen);
        news
    }

    /// Opens a socket. Returns `false` if the page may not.
    fn open_socket(&self, id: u32, url: &str, protocols: Vec<String>) -> bool {
        const MAX_SOCKETS: usize = 200;
        let page = self.url();
        let as_http = match url.split_once(':') {
            Some(("ws", rest)) => format!("http:{rest}"),
            Some(("wss", rest)) => format!("https:{rest}"),
            _ => return false,
        };
        // A page that arrived encrypted does not talk in the clear, except to this machine.
        let exposed = page.starts_with("https:") && url.starts_with("ws:");
        let mut sockets = self.sockets.borrow_mut();
        if !policy::may_request(&page, &as_http)
            || (exposed && !policy::is_private(&as_http))
            || sockets.len() >= MAX_SOCKETS
        {
            return false;
        }
        let origin = policy::origin(&page).unwrap_or_else(|| "null".to_owned());
        let mut headers = vec![("Origin".to_owned(), origin)];
        if let Some(from) = Profile::subrequest(&page, &as_http) {
            let mut carrier = get(&as_http);
            self.context.profile.attach(&mut carrier, from);
            headers.extend(carrier.headers);
        }
        let sender = self.socket_sender.clone();
        let profile = Arc::clone(&self.context.profile);
        let same_site = Profile::subrequest(&page, &as_http).is_some();
        let socket = Socket::open(url, protocols, headers, move |event| {
            if let socket::Event::Open(_, cookies) = &event
                && same_site
            {
                profile.keep(&Reply {
                    url: as_http.clone(),
                    headers: cookies
                        .iter()
                        .map(|value| ("set-cookie".to_owned(), value.clone()))
                        .collect(),
                    ..Reply::default()
                });
            }
            let _ = sender.send((id, event));
        });
        sockets.insert(id, socket);
        true
    }

    /// Forgets a socket that has closed.
    pub fn drop_socket(&self, id: u32) {
        self.sockets.borrow_mut().remove(&id);
    }

    fn scrolled(&self) -> (f64, f64) {
        let (x, y) = self.scroll.get();
        (f64::from(x), f64::from(y))
    }
}

fn get(target: &str) -> Request {
    Request {
        method: "GET".to_owned(),
        url: target.to_owned(),
        ..Request::default()
    }
}

pub(super) fn load(
    page: &str,
    request: Request,
    mode: Mode,
    transport: &Transport,
) -> Result<Reply, String> {
    // A local page may load its own scripts and styles, but not read files as data.
    if mode == Mode::Resource && page.starts_with("file://") && request.url.starts_with("file://") {
        let file = net::fetch(&request.url).map_err(|error| error.to_string())?;
        return Ok(Reply {
            status: 200,
            url: file.url,
            headers: vec![("content-type".to_owned(), file.content_type)],
            body: file.body,
        });
    }
    policy::perform(page, request, mode, &|request| transport(request)).map(Opened::whole)
}

/// Loads several things for a page at once, in the order asked.
pub(super) fn load_for(
    page: &str,
    targets: &[String],
    mode: Mode,
    transport: &Transport,
) -> Vec<Result<Reply, String>> {
    std::thread::scope(|scope| {
        let running: Vec<_> = targets
            .iter()
            .map(|target| {
                scope.spawn(move || {
                    let mut request = get(target);
                    request.destination = net::destination_of(target);
                    load(page, request, mode, transport)
                })
            })
            .collect();
        running
            .into_iter()
            .map(|thread| thread.join().unwrap_or_else(|_| Err("failed".to_owned())))
            .collect()
    })
}

/// A picture of a page, with its revision and scroll position then.
type Shown = (u64, f32, Rc<Image>);

impl std::fmt::Debug for Host {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Host({})", self.url())
    }
}

impl Framed for Host {
    fn picture(&self, width: u32, height: u32) -> Rc<Image> {
        let Ok(mut page) = self.page.try_borrow_mut() else {
            return Rc::new(Image::new(width.max(1), height.max(1), [0; 4]));
        };
        page.update();
        let state = (page.revision(), self.scroll.get().1);
        let mut shown = self.shown.borrow_mut();
        let fits = |(revision, scroll, image): &Shown| {
            (*revision, *scroll) == state && (image.width(), image.height()) == (width, height)
        };
        if let Some(known) = shown.as_ref().filter(|known| fits(known)) {
            return Rc::clone(&known.2);
        }
        let own = page.viewport().width.max(1) as f32;
        let scale = (width as f32 / own).round().clamp(1.0, 4.0) as u32;
        let drawn = page.render_within(state.1, scale);
        // What does not fit is left out or left clear.
        let image = match (drawn.width(), drawn.height()) == (width, height) {
            true => drawn,
            false => drawn.cropped(width.max(1), height.max(1)),
        };
        let image = Rc::new(image);
        *shown = Some((state.0, state.1, Rc::clone(&image)));
        image
    }
}

/// The arguments of one call.
pub struct Arguments(pub Vec<Value>);

impl Arguments {
    fn bytes(&self, index: usize) -> &[u8] {
        match self.0.get(index) {
            Some(Value::Bytes(bytes)) => bytes,
            _ => &[],
        }
    }

    fn text(&self, index: usize) -> &str {
        match self.0.get(index) {
            Some(Value::Text(text)) => text,
            _ => "",
        }
    }

    fn number(&self, index: usize) -> f64 {
        match self.0.get(index) {
            Some(Value::Number(number)) => *number,
            Some(Value::Bool(flag)) => f64::from(u8::from(*flag)),
            _ => 0.0,
        }
    }

    /// A request: its method, address, headers, body and credentials.
    fn request(&self, first: usize) -> Request {
        let mut headers = Vec::new();
        if let Some(Value::Texts(list)) = self.0.get(first + 2) {
            for pair in list.chunks_exact(2) {
                headers.push((pair[0].clone(), pair[1].clone()));
            }
        }
        Request {
            method: self.text(first).to_owned(),
            url: self.text(first + 1).to_owned(),
            headers,
            body: match self.0.get(first + 3) {
                Some(Value::Bytes(bytes)) => Some(bytes.clone()),
                Some(Value::Text(text)) => Some(text.clone().into_bytes()),
                _ => None,
            },
            credentials: match self.text(first + 4) {
                "omit" => Credentials::Omit,
                "include" => Credentials::Include,
                _ => Credentials::SameOrigin,
            },
            ..Request::default()
        }
    }

    fn numbers(&self, index: usize) -> Vec<f64> {
        match self.0.get(index) {
            Some(Value::Bytes(bytes)) => bytes
                .chunks_exact(8)
                .map(|b| f64::from_le_bytes([b[0], b[1], b[2], b[3], b[4], b[5], b[6], b[7]]))
                .collect(),
            _ => Vec::new(),
        }
    }

    fn rule(&self, index: usize) -> FillRule {
        if self.flag(index) {
            FillRule::EvenOdd
        } else {
            FillRule::NonZero
        }
    }

    /// The outline of a stroked path. The stroke is its transform, width, cap, join, miter
    /// limit, dash offset and dashes.
    fn outline(&self, path: usize, stroke: usize) -> Path {
        let n: Vec<f32> = self
            .numbers(stroke)
            .into_iter()
            .map(|value| value as f32)
            .collect();
        let [
            a,
            b,
            c,
            d,
            e,
            f,
            width,
            cap,
            join,
            limit,
            offset,
            ref dash @ ..,
        ] = n[..]
        else {
            return Path::new();
        };
        let stroke = canvas::Stroke {
            width,
            cap: cap as u8,
            join: join as u8,
            miter_limit: limit,
            dash: dash.to_vec(),
            dash_offset: offset,
        };
        let transform = Transform {
            m: [a, b, c, d, e, f],
        };
        stroke.outline(&canvas::path_from(&self.numbers(path)), &transform)
    }

    /// How drawing combines: opacity, clip, shadow colour, blur and offset, and smoothing.
    fn drawing(&self, state: usize, operation: usize) -> canvas::State {
        let n: Vec<f32> = self
            .numbers(state)
            .into_iter()
            .map(|value| value as f32)
            .collect();
        let [alpha, clip, r, g, b, a, blur, dx, dy, smooth] = n[..] else {
            return canvas::State::default();
        };
        canvas::State {
            alpha: alpha.clamp(0.0, 1.0),
            operation: canvas::Operation::parse(self.text(operation))
                .unwrap_or(canvas::Operation::SourceOver),
            clip: clip as usize,
            shadow: ([r, g, b, a], blur.clamp(0.0, 500.0), dx, dy),
            smooth: smooth != 0.0,
        }
    }

    /// What to paint with: its kind, a transform, then its numbers.
    fn paint(&self, index: usize, source: usize, page: &Page) -> Option<canvas::Paint> {
        use canvas::Paint;
        let n: Vec<f32> = self
            .numbers(index)
            .into_iter()
            .map(|value| value as f32)
            .collect();
        let (&kind, rest) = n.split_first()?;
        if kind == 0.0 {
            return Some(Paint::Solid(rest.try_into().ok()?));
        }
        let (matrix, rest) = rest.split_first_chunk::<6>()?;
        let transform = Transform { m: *matrix };
        let stops = |numbers: &[f32]| -> Vec<(f32, canvas::Color)> {
            numbers
                .chunks_exact(5)
                .map(|s| (s[0], [s[1], s[2], s[3], s[4]]))
                .collect()
        };
        Some(match kind as u8 {
            1 => {
                let (line, rest) = rest.split_first_chunk::<4>()?;
                Paint::Linear(*line, stops(rest), transform)
            }
            2 => {
                let (circles, rest) = rest.split_first_chunk::<6>()?;
                Paint::Radial(*circles, stops(rest), transform)
            }
            3 => {
                let (center, rest) = rest.split_first_chunk::<3>()?;
                Paint::Conic(*center, stops(rest), transform)
            }
            _ => {
                let picture = page.picture(self.node(source, page)?)?;
                let repeat = (*rest.first()? != 0.0, *rest.get(1)? != 0.0);
                Paint::Pattern(std::rc::Rc::new(picture), repeat, transform)
            }
        })
    }

    fn flag(&self, index: usize) -> bool {
        self.number(index) != 0.0
    }

    /// A node, if the number is one this document ever gave out.
    fn node(&self, index: usize, page: &Page) -> Option<NodeId> {
        let number = match self.0.get(index) {
            Some(Value::Number(number)) if *number >= 0.0 => *number as usize,
            _ => return None,
        };
        (number < page.document().len()).then_some(NodeId(number))
    }
}

/// A native operation.
pub type Operation = fn(&Host, &Arguments) -> Option<Value>;

fn id(node: Option<NodeId>) -> Option<Value> {
    Some(Value::Number(node.map_or(-1.0, |node| node.0 as f64)))
}

fn ids(nodes: &[NodeId]) -> Option<Value> {
    Some(Value::Numbers(
        nodes.iter().map(|node| node.0 as f64).collect(),
    ))
}

/// Reads something about a node.
fn on_node<T>(
    host: &Host,
    arguments: &Arguments,
    read: impl FnOnce(&Page, NodeId) -> Option<T>,
) -> Option<T> {
    let page = host.page.borrow();
    let node = arguments.node(0, &page)?;
    read(&page, node)
}

/// Every operation with the name scripts call it by.
pub const OPERATIONS: &[(&str, Operation)] = &[
    ("createElement", |h, a| {
        id(Some(
            h.page.borrow_mut().document_mut().create_element(a.text(0)),
        ))
    }),
    ("createText", |h, a| {
        id(Some(
            h.page.borrow_mut().document_mut().create_text(a.text(0)),
        ))
    }),
    ("createComment", |h, a| {
        let data = NodeData::Comment(a.text(0).to_owned());
        id(Some(h.page.borrow_mut().document_mut().create(data)))
    }),
    ("createFragment", |h, _| {
        id(Some(
            h.page
                .borrow_mut()
                .document_mut()
                .create(NodeData::Fragment),
        ))
    }),
    ("insert", |h, a| {
        let mut page = h.page.borrow_mut();
        let (parent, child) = (a.node(0, &page)?, a.node(1, &page)?);
        let reference = a.node(2, &page);
        let outcome = page.document_mut().insert_before(parent, child, reference);
        outcome.err().map(|error| Value::Text(error.to_string()))
    }),
    ("remove", |h, a| {
        let mut page = h.page.borrow_mut();
        let node = a.node(0, &page)?;
        page.document_mut().remove(node);
        None
    }),
    ("type", |h, a| {
        on_node(h, a, |page, node| {
            Some(Value::Number(match page.document().node(node).data {
                NodeData::Element(_) => 1.0,
                NodeData::Text(_) => 3.0,
                NodeData::Comment(_) => 8.0,
                NodeData::Document => 9.0,
                NodeData::Fragment => 11.0,
            }))
        })
    }),
    ("name", |h, a| {
        on_node(h, a, |page, node| {
            Some(Value::Text(page.document().element(node)?.name.clone()))
        })
    }),
    ("parent", |h, a| {
        id(on_node(h, a, |page, node| {
            page.document().node(node).parent
        }))
    }),
    ("children", |h, a| {
        on_node(h, a, |page, node| ids(&page.document().node(node).children))
    }),
    ("first", |h, a| {
        id(on_node(h, a, |page, node| {
            page.document().node(node).children.first().copied()
        }))
    }),
    ("last", |h, a| {
        id(on_node(h, a, |page, node| {
            page.document().node(node).children.last().copied()
        }))
    }),
    ("next", |h, a| {
        id(on_node(h, a, |page, node| {
            page.document().next_sibling(node)
        }))
    }),
    ("previous", |h, a| {
        id(on_node(h, a, |page, node| {
            page.document().previous_sibling(node)
        }))
    }),
    ("attribute", |h, a| {
        on_node(h, a, |page, node| {
            let value = page.document().element(node)?.attribute(a.text(1))?;
            Some(Value::Text(value.to_owned()))
        })
    }),
    ("setAttribute", |h, a| {
        let mut page = h.page.borrow_mut();
        let node = a.node(0, &page)?;
        page.document_mut()
            .set_attribute(node, a.text(1), a.text(2));
        None
    }),
    ("removeAttribute", |h, a| {
        let mut page = h.page.borrow_mut();
        let node = a.node(0, &page)?;
        page.document_mut().remove_attribute(node, a.text(1));
        None
    }),
    ("attributes", |h, a| {
        on_node(h, a, |page, node| {
            let element = page.document().element(node)?;
            Some(Value::Texts(
                element
                    .attributes
                    .iter()
                    .flat_map(|(name, value)| [name.clone(), value.clone()])
                    .collect(),
            ))
        })
    }),
    ("text", |h, a| {
        on_node(h, a, |page, node| {
            let doc = page.document();
            Some(Value::Text(match &doc.node(node).data {
                NodeData::Comment(text) => text.clone(),
                _ => doc.text_content(node),
            }))
        })
    }),
    ("setText", |h, a| {
        let mut page = h.page.borrow_mut();
        let node = a.node(0, &page)?;
        page.document_mut().set_text_content(node, a.text(1));
        None
    }),
    ("html", |h, a| {
        on_node(h, a, |page, node| {
            let doc = page.document();
            Some(Value::Text(if a.flag(1) {
                doc.outer_html(node)
            } else {
                doc.inner_html(node)
            }))
        })
    }),
    ("setHtml", |h, a| {
        let mut page = h.page.borrow_mut();
        let node = a.node(0, &page)?;
        page.document_mut().set_inner_html(node, a.text(1));
        None
    }),
    ("query", |h, a| {
        on_node(h, a, |page, node| {
            let selectors = crate::css::parse_selector_list(a.text(1))?;
            let doc = page.document();
            let mut found = doc
                .subtree(node)
                .into_iter()
                .skip(1)
                .filter(|&id| selectors.iter().any(|s| s.matches(doc, id)));
            if a.flag(2) {
                ids(&found.collect::<Vec<_>>())
            } else {
                ids(&found.next().into_iter().collect::<Vec<_>>())
            }
        })
    }),
    ("matches", |h, a| {
        on_node(h, a, |page, node| {
            let selectors = crate::css::parse_selector_list(a.text(1))?;
            let doc = page.document();
            Some(Value::Bool(selectors.iter().any(|s| s.matches(doc, node))))
        })
    }),
    ("byId", |h, a| {
        id(on_node(h, a, |page, node| {
            let doc = page.document();
            doc.subtree(node).into_iter().find(|&id| {
                doc.element(id)
                    .is_some_and(|element| element.attribute("id") == Some(a.text(1)))
            })
        }))
    }),
    ("clone", |h, a| {
        let mut page = h.page.borrow_mut();
        let node = a.node(0, &page)?;
        id(Some(page.document_mut().clone_node(node, a.flag(1))))
    }),
    ("contains", |h, a| {
        let page = h.page.borrow();
        let (outer, inner) = (a.node(0, &page)?, a.node(1, &page)?);
        Some(Value::Bool(page.document().contains(outer, inner)))
    }),
    ("connected", |h, a| {
        on_node(h, a, |page, node| {
            Some(Value::Bool(page.document().is_connected(node)))
        })
    }),
    ("rect", |h, a| {
        h.page.borrow_mut().update();
        let (x, y) = h.scrolled();
        on_node(h, a, |page, node| {
            let rect = page.bounds_at(node, y as f32)?;
            Some(Value::Numbers(vec![
                f64::from(rect.x) - x,
                f64::from(rect.y) - y,
                f64::from(rect.width),
                f64::from(rect.height),
            ]))
        })
    }),
    ("style", |h, a| {
        // Only the width and the height need the page laid out; the rest are styles, which
        // scripts read often while changing the page.
        let sized = matches!(a.text(1), "width" | "height");
        match sized {
            true => h.page.borrow_mut().update(),
            false => h.page.borrow_mut().update_styles(),
        }
        on_node(h, a, |page, node| {
            if !page.document().is_connected(node) {
                return None;
            }
            let bounds = sized.then(|| page.bounds(node).map(|r| (r.width, r.height)));
            computed(page.style(node), a.text(1), bounds.flatten()).map(Value::Text)
        })
    }),
    ("viewport", |h, _| {
        let viewport = h.page.borrow().viewport();
        Some(Value::Numbers(vec![
            f64::from(viewport.width),
            f64::from(viewport.height),
        ]))
    }),
    ("elementScroll", |h, a| {
        let mut page = h.page.borrow_mut();
        let node = a.node(0, &page)?;
        let (top, client, total) = page.element_scroll(node)?;
        Some(Value::Numbers(vec![
            f64::from(top),
            f64::from(client),
            f64::from(total),
        ]))
    }),
    ("setElementScroll", |h, a| {
        let mut page = h.page.borrow_mut();
        let node = a.node(0, &page)?;
        let top = page.scroll_element(node, a.number(1) as f32);
        Some(Value::Number(f64::from(top)))
    }),
    ("display", |h, _| {
        // Without a window, as when a page is drawn to a file, the screen is the viewport.
        let viewport = h.page.borrow().viewport();
        let shown = super::display().unwrap_or(super::Display {
            screen: (viewport.width, viewport.height),
            available: (0, 0, viewport.width, viewport.height),
            window: (0, 0, viewport.width, viewport.height),
            scale: 1,
        });
        let (left, top, width, height) = shown.available;
        let (x, y, outer_width, outer_height) = shown.window;
        Some(Value::Numbers(vec![
            f64::from(shown.screen.0),
            f64::from(shown.screen.1),
            f64::from(left),
            f64::from(top),
            f64::from(width),
            f64::from(height),
            f64::from(x),
            f64::from(y),
            f64::from(outer_width),
            f64::from(outer_height),
            f64::from(shown.scale.max(1)),
        ]))
    }),
    ("cores", |_, _| {
        let cores = std::thread::available_parallelism().map_or(4, std::num::NonZero::get);
        Some(Value::Number(cores as f64))
    }),
    ("contentHeight", |h, _| {
        let mut page = h.page.borrow_mut();
        page.update();
        Some(Value::Number(f64::from(page.content_height())))
    }),
    ("scroll", |h, _| {
        let (x, y) = h.scrolled();
        Some(Value::Numbers(vec![x, y]))
    }),
    ("scrollTo", |h, a| {
        let mut page = h.page.borrow_mut();
        page.update();
        let limit = (page.content_height() - page.viewport().height as f32).max(0.0);
        let target = a.number(1) as f32;
        let target = if target.is_nan() { 0.0 } else { target };
        h.scroll.set((0.0, target.clamp(0.0, limit)));
        None
    }),
    ("media", |h, a| {
        let viewport = h.page.borrow().viewport();
        let media = Media {
            width: viewport.width as f32,
            height: viewport.height as f32,
        };
        Some(Value::Bool(media.matches(a.text(0))))
    }),
    ("value", |h, a| {
        on_node(h, a, |page, node| Some(Value::Text(page.value(node))))
    }),
    ("setValue", |h, a| {
        let mut page = h.page.borrow_mut();
        let node = a.node(0, &page)?;
        page.set_value(node, a.text(1).to_owned());
        None
    }),
    ("selection", |h, a| {
        on_node(h, a, |page, node| {
            let value = page.value(node);
            let selection = page.selection(node);
            let (start, end) = selection.range();
            let backwards = f64::from(u8::from(selection.head < selection.anchor));
            let units = |offset: usize| value[..offset].encode_utf16().count() as f64;
            Some(Value::Numbers(vec![units(start), units(end), backwards]))
        })
    }),
    ("select", |h, a| {
        let mut page = h.page.borrow_mut();
        let node = a.node(0, &page)?;
        let value = page.value(node);
        let bytes = |units: f64| {
            let mut left = units.max(0.0) as usize;
            let place = value.char_indices().find(|(_, c)| {
                let over = left == 0;
                left = left.saturating_sub(c.len_utf16());
                over
            });
            place.map_or(value.len(), |(at, _)| at)
        };
        let selection = Selection {
            anchor: bytes(a.number(1)),
            head: bytes(a.number(2)),
        };
        page.select_text(node, selection);
        None
    }),
    ("focus", |h, a| {
        let mut page = h.page.borrow_mut();
        let node = a.node(0, &page);
        page.focus(node);
        None
    }),
    ("focused", |h, _| id(h.page.borrow().focused())),
    ("imageSize", |h, a| {
        on_node(h, a, |page, node| {
            let (width, height) = page.image_size(node)?;
            Some(Value::Numbers(vec![f64::from(width), f64::from(height)]))
        })
    }),
    ("now", |h, _| Some(Value::Number(h.now()))),
    ("userAgent", |_, _| {
        Some(Value::Text(net::user_agent().to_owned()))
    }),
    ("brands", |_, _| Some(Value::Text(net::brands()))),
    ("platform", |_, _| {
        Some(Value::Text(net::platform().to_owned()))
    }),
    ("arch", |_, _| {
        Some(Value::Text(std::env::consts::ARCH.to_owned()))
    }),
    ("osVersion", |_, _| {
        // The release of the system, as Chrome gives it: on a Mac, from what it says it is.
        let release = std::process::Command::new("/usr/bin/sw_vers")
            .arg("-productVersion")
            .output();
        let release = release
            .ok()
            .and_then(|out| String::from_utf8(out.stdout).ok());
        let release = release
            .map(|text| text.trim().to_owned())
            .filter(|text| !text.is_empty());
        Some(Value::Text(release.unwrap_or_else(|| "0.0.0".to_owned())))
    }),
    ("random", |_, a| {
        let mut bytes = vec![0; (a.number(0) as usize).min(65_536)];
        std::fs::File::open("/dev/urandom")
            .and_then(|mut source| source.read_exact(&mut bytes))
            .ok()?;
        Some(Value::Bytes(bytes))
    }),
    ("log", |h, a| {
        h.log(a.text(0).to_owned());
        None
    }),
    // What an element shows as text, or nothing where it is not shown.
    ("innerText", |h, a| {
        h.page.borrow_mut().update_styles();
        let page = h.page.borrow();
        let node = a.node(0, &page)?;
        Some(page.rendered_text(node).map_or(Value::Null, Value::Text))
    }),
    ("isWorker", |h, _| {
        Some(Value::Bool(h.context.worker.is_some()))
    }),
    // Media elements play over the network, from what the page names.
    ("mediaAvailable", |_, _| {
        Some(Value::Bool(crate::player::available()))
    }),
    ("mediaOpen", |h, a| {
        let node = a.node(0, &h.page.borrow())?;
        let address = a.text(1);
        let web = address.starts_with("https://") || address.starts_with("http://");
        let opened = web.then(|| crate::player::Player::open(address)).flatten();
        let Some(player) = opened else {
            h.players.borrow_mut().remove(&node);
            return Some(Value::Bool(false));
        };
        let playing = Playing {
            player,
            size: None,
            asked: (0, 0),
            failed: false,
        };
        h.players.borrow_mut().insert(node, playing);
        Some(Value::Bool(true))
    }),
    ("mediaTell", |h, a| {
        let node = a.node(0, &h.page.borrow())?;
        if let Some(playing) = h.players.borrow_mut().get_mut(&node) {
            playing.player.tell(a.text(1));
        }
        None
    }),
    ("mediaClose", |h, a| {
        let node = a.node(0, &h.page.borrow())?;
        h.players.borrow_mut().remove(&node);
        None
    }),
    // A worker's script comes from the page's own site, or the page gives it, as it does
    // what is behind a `blob:` or `data:` address.
    ("workerStart", |h, a| {
        let (url, page) = (a.text(0).to_owned(), h.url());
        let source = match a.0.get(1) {
            Some(Value::Text(source)) => Some(source.clone()),
            _ => None,
        };
        let same_site = crate::policy::origin(&url).is_some()
            && crate::policy::origin(&url) == crate::policy::origin(&page);
        if source.is_none() && !same_site {
            return Some(Value::Null);
        }
        let spec = super::workers::Spec {
            url,
            source,
            module: matches!(a.0.get(2), Some(Value::Bool(true))),
            name: a.text(3).to_owned(),
            page,
            transport: Arc::clone(&h.context.transport),
            profile: Arc::clone(&h.context.profile),
            tab: Arc::clone(&h.context.tab),
        };
        let id = h.workers.start(spec)?;
        Some(Value::Number(f64::from(id)))
    }),
    ("workerPost", |h, a| {
        h.workers.post(a.number(0) as u32, a.text(1).to_owned());
        None
    }),
    ("workerTerminate", |h, a| {
        h.workers.terminate(a.number(0) as u32);
        None
    }),
    // A worker's own side.
    ("workerReply", |h, a| {
        let news = super::workers::FromWorker::Message(a.text(0).to_owned());
        h.context.worker.as_ref()?.send(news);
        None
    }),
    ("workerError", |h, a| {
        let news = super::workers::FromWorker::Error(a.text(0).to_owned());
        h.context.worker.as_ref()?.send(news);
        None
    }),
    ("workerClose", |h, _| {
        h.context.worker.as_ref()?.close();
        None
    }),
    ("workerName", |h, _| {
        let link = h.context.worker.as_ref()?;
        Some(Value::Text(link.name.clone()))
    }),
    // `importScripts()` waits for what it asks for, which only a worker may do.
    ("importScript", |h, a| {
        h.context.worker.as_ref()?;
        let request = get(a.text(0));
        match load(&h.url(), request, Mode::Resource, &h.context.transport) {
            Ok(reply) if (200..300).contains(&reply.status) => Some(Value::Text(
                String::from_utf8_lossy(&reply.body).into_owned(),
            )),
            _ => Some(Value::Null),
        }
    }),
    ("url", |h, _| Some(Value::Text(h.url()))),
    ("setUrl", |h, a| {
        // Only within the origin, as with `history.pushState`.
        if policy::origin(a.text(0)) != policy::origin(&h.url()) {
            return Some(Value::Bool(false));
        }
        h.page.borrow_mut().set_url(a.text(0));
        Some(Value::Bool(true))
    }),
    ("navigate", |h, a| {
        if policy::origin(a.text(0)).is_some() {
            let request = match a.0.get(2) {
                Some(Value::Bytes(body)) => {
                    Request::post(a.text(0), a.text(1), body.clone(), &h.url())
                }
                _ => Request::get(a.text(0)),
            };
            *h.navigation.borrow_mut() = Some(request);
        }
        None
    }),
    ("resolve", |_, a| {
        url::resolve(a.text(0), a.text(1)).map(Value::Text)
    }),
    ("fetch", |h, a| {
        h.fetch(a.number(0) as u32, a.request(1), !a.flag(6));
        None
    }),
    // Waits for the answer: the length of its description, that description line by line, and the body.
    ("fetchStop", |h, a| {
        h.end_fetch(a.number(0) as u32);
        None
    }),
    ("requestNow", |h, a| {
        let reply = match h.load_now(a.request(1)) {
            Ok(reply) => reply,
            Err(error) => {
                h.log(error);
                return None;
            }
        };
        let mut lines = vec![reply.status.to_string(), reply.url];
        for (name, value) in reply.headers {
            lines.extend([name, value]);
        }
        let head = lines.join("\n").into_bytes();
        let mut out = (head.len() as u32).to_le_bytes().to_vec();
        out.extend(head);
        out.extend(reply.body);
        Some(Value::Bytes(out))
    }),
    // Canvas operations take numbers as a `Float64Array`.
    ("color", |h, a| {
        let viewport = h.page.borrow().viewport();
        let units = crate::values::Units {
            em: 16.0,
            rem: 16.0,
            vw: viewport.width as f32,
            vh: viewport.height as f32,
            ch: 8.0,
            lh: 19.2,
        };
        let tokens = crate::values::tokenize(a.text(0));
        let [token] = &tokens[..] else {
            return None;
        };
        let color = crate::values::parse_color(token, &units)?.resolve(Rgba::BLACK);
        Some(Value::Numbers(
            [color.r, color.g, color.b, color.a].map(f64::from).to_vec(),
        ))
    }),
    ("svgPath", |_, a| {
        let path = crate::engine::svg::parse_path(a.text(0));
        Some(Value::Numbers(canvas::path_to(&path)))
    }),
    ("canvasReset", |h, a| {
        let mut page = h.page.borrow_mut();
        let node = a.node(0, &page)?;
        page.clear_canvas(node);
        None
    }),
    ("canvasClip", |h, a| {
        let mut page = h.page.borrow_mut();
        let node = a.node(0, &page)?;
        let path = canvas::path_from(&a.numbers(1));
        let (rule, outer) = (a.rule(2), a.number(3) as usize);
        let clip = page.draw_on(node, |bitmap| bitmap.add_clip(&path, rule, outer))?;
        Some(Value::Number(clip as f64))
    }),
    ("canvasClear", |h, a| {
        let mut page = h.page.borrow_mut();
        let node = a.node(0, &page)?;
        let path = canvas::path_from(&a.numbers(1));
        page.draw_on(node, |bitmap| bitmap.clear(&path, a.number(2) as usize));
        None
    }),
    // canvas, path, rule, paint, state, operation, pattern source
    ("canvasFill", |h, a| {
        let mut page = h.page.borrow_mut();
        let node = a.node(0, &page)?;
        let path = canvas::path_from(&a.numbers(1));
        let (paint, state) = (a.paint(3, 6, &page)?, a.drawing(4, 5));
        page.draw_on(node, |bitmap| bitmap.fill(&path, a.rule(2), &paint, &state));
        None
    }),
    // canvas, path, stroke, paint, state, operation, pattern source
    ("canvasStroke", |h, a| {
        let mut page = h.page.borrow_mut();
        let node = a.node(0, &page)?;
        let outline = a.outline(1, 2);
        let (paint, state) = (a.paint(3, 6, &page)?, a.drawing(4, 5));
        page.draw_on(node, |bitmap| {
            bitmap.fill(&outline, FillRule::NonZero, &paint, &state);
        });
        None
    }),
    // path, rule, point, stroke
    ("canvasHit", |_, a| {
        let point = a.numbers(2);
        let (x, y) = (*point.first()? as f32, *point.get(1)? as f32);
        let hit = match a.numbers(3).is_empty() {
            true => canvas::contains(&canvas::path_from(&a.numbers(0)), a.rule(1), x, y),
            false => canvas::contains(&a.outline(0, 3), FillRule::NonZero, x, y),
        };
        Some(Value::Bool(hit))
    }),
    // style, text: the outline, or its measurements
    ("textPath", |h, a| {
        let (path, ..) = h.page.borrow().text_outline(a.text(0), a.text(1));
        Some(Value::Numbers(canvas::path_to(&path)))
    }),
    ("textMeasure", |h, a| {
        let (path, width, metrics) = h.page.borrow().text_outline(a.text(0), a.text(1));
        let mut bounds = (0.0f32, 0.0f32, 0.0f32, 0.0f32);
        for (index, &(x, y)) in path
            .flatten()
            .iter()
            .flat_map(|(points, _)| points)
            .enumerate()
        {
            bounds = if index == 0 {
                (x, y, x, y)
            } else {
                (
                    bounds.0.min(x),
                    bounds.1.min(y),
                    bounds.2.max(x),
                    bounds.3.max(y),
                )
            };
        }
        let numbers = [
            width,
            metrics.ascent,
            metrics.descent,
            bounds.0,
            bounds.1,
            bounds.2,
            bounds.3,
            metrics.x_height,
        ];
        Some(Value::Numbers(numbers.map(f64::from).to_vec()))
    }),
    // canvas, source, boxes and transform, state, operation
    ("canvasPicture", |h, a| {
        let mut page = h.page.borrow_mut();
        let (node, source) = (a.node(0, &page)?, a.node(1, &page)?);
        let picture = page.picture(source)?;
        let n: Vec<f32> = a.numbers(2).into_iter().map(|value| value as f32).collect();
        let [sx, sy, sw, sh, dx, dy, dw, dh, ma, mb, mc, md, me, mf] = n[..] else {
            return None;
        };
        let transform = Transform {
            m: [ma, mb, mc, md, me, mf],
        };
        let state = a.drawing(3, 4);
        page.draw_on(node, |bitmap| {
            bitmap.draw_picture(
                &picture,
                [sx, sy, sw, sh],
                [dx, dy, dw, dh],
                &transform,
                &state,
            );
        });
        None
    }),
    ("canvasRead", |h, a| {
        const MAX_READ: usize = 64 * 1024 * 1024;
        let mut page = h.page.borrow_mut();
        let node = a.node(0, &page)?;
        let (width, height) = (a.number(3) as usize, a.number(4) as usize);
        if width.checked_mul(height)? > MAX_READ {
            return None;
        }
        page.draw_on(node, |bitmap| {
            bitmap.read(a.number(1) as i32, a.number(2) as i32, width, height)
        })
        .map(Value::Bytes)
    }),
    // canvas, bytes, width, then left, top and the part as left, top, right, bottom
    ("canvasWrite", |h, a| {
        let mut page = h.page.borrow_mut();
        let node = a.node(0, &page)?;
        let Some(Value::Bytes(bytes)) = a.0.get(1) else {
            return None;
        };
        let place = a.numbers(3);
        let [x, y, left, top, right, bottom] = place[..] else {
            return None;
        };
        let width = a.number(2) as usize;
        let height = bytes.len() / 4 / width.max(1);
        let (right, bottom) = ((right as usize).min(width), (bottom as usize).min(height));
        page.draw_on(node, |bitmap| {
            bitmap.write(
                bytes,
                width,
                (x as i32, y as i32),
                (left as usize, top as usize, right, bottom),
            );
        });
        None
    }),
    ("canvasPng", |h, a| {
        let mut page = h.page.borrow_mut();
        let node = a.node(0, &page)?;
        let image = page.draw_on(node, |bitmap| bitmap.image())?;
        image.encode().ok().map(Value::Bytes)
    }),
    // The picture of an image or canvas: its size and its straight RGBA bytes.
    ("pictureRead", |h, a| {
        let page = h.page.borrow();
        let image = page.image(a.node(0, &page)?)?;
        let mut bytes = image.width().to_le_bytes().to_vec();
        bytes.extend(image.height().to_le_bytes());
        bytes.extend(image.data());
        Some(Value::Bytes(bytes))
    }),
    // Parts of the platform that most pages never need.
    ("library", |_, a| {
        let source = match a.text(0) {
            "glsl" => include_str!("glsl.js"),
            "webgl" => include_str!("webgl.js"),
            _ => return None,
        };
        Some(Value::Text(source.to_owned()))
    }),
    ("marked", |h, _| {
        let page = h.page.borrow();
        let units = |point: TextPoint| match &page.document().node(point.node).data {
            NodeData::Text(text) => text[..point.offset].encode_utf16().count(),
            _ => 0,
        };
        let (from, to) = page.marked()?;
        let list = [from, to].map(|point| [point.node.index(), units(point)]);
        Some(Value::Numbers(
            list.concat().into_iter().map(|n| n as f64).collect(),
        ))
    }),
    ("mark", |h, a| {
        let mut page = h.page.borrow_mut();
        let point = |index: usize| {
            let node = a.node(index, &page)?;
            let NodeData::Text(text) = &page.document().node(node).data else {
                return None;
            };
            let mut left = a.number(index + 1).max(0.0) as usize;
            let place = text.char_indices().find(|(_, c)| {
                let over = left == 0;
                left = left.saturating_sub(c.len_utf16());
                over
            });
            let offset = place.map_or(text.len(), |(at, _)| at);
            Some(TextPoint { node, offset })
        };
        let range = point(0).zip(point(2));
        page.mark(range);
        None
    }),
    ("markedText", |h, _| {
        let mut page = h.page.borrow_mut();
        page.update();
        Some(Value::Text(page.marked_text()))
    }),
    ("leave", |h, a| {
        h.leave(get(a.text(0)));
        None
    }),
    ("isFramed", |h, _| Some(Value::Bool(h.is_framed()))),
    ("frameOrigin", |h, _| {
        let around = h.around();
        let list = around.iter().skip(1);
        let list = list.map(|page| policy::origin(page).unwrap_or_else(|| "null".to_owned()));
        Some(Value::Texts(list.collect()))
    }),
    ("postMessage", |h, a| {
        let to = match a.text(0) {
            "parent" => Target::Parent,
            "top" => Target::Top,
            _ => Target::Frame(a.node(1, &h.page.borrow())?),
        };
        h.send(Message {
            to,
            data: a.text(2).to_owned(),
            origin: a.text(3).to_owned(),
            sender: h.site().unwrap_or_else(|| "null".to_owned()),
        });
        None
    }),
    ("openWindow", |h, a| {
        let address = a.text(1);
        let fine = policy::origin(address).is_some() || address == "about:blank";
        // One window for every click, or key.
        if !fine || !h.speech.use_click() {
            return Some(Value::Bool(false));
        }
        // Windows that pages in others open are on their own.
        let number = (a.flag(2) && !h.is_framed()).then(|| a.number(0) as u32);
        h.ask(Errand::Open(number, address.to_owned()));
        Some(Value::Bool(true))
    }),
    ("windowGo", |h, a| {
        if policy::origin(a.text(1)).is_some() {
            h.ask(Errand::Go(a.number(0) as u32, a.text(1).to_owned()));
        }
        None
    }),
    ("windowFocus", |h, a| {
        if h.speech.is_active() {
            h.ask(Errand::Focus(a.number(0) as u32));
        }
        None
    }),
    ("windowClose", |h, a| {
        let number = a.number(0);
        h.ask(Errand::Close((number >= 0.0).then_some(number as u32)));
        None
    }),
    ("windowSay", |h, a| {
        let number = a.number(0);
        let saying = Saying {
            data: a.text(1).to_owned(),
            origin: a.text(2).to_owned(),
            sender: h.site().unwrap_or_else(|| "null".to_owned()),
        };
        let to = (number >= 0.0).then_some(number as u32);
        h.ask(Errand::Say(to, saying));
        None
    }),
    ("wasOpened", |h, _| Some(Value::Bool(h.context.opened))),
    ("isActive", |h, _| Some(Value::Bool(h.speech.is_active()))),
    ("copy", |h, a| {
        let active = h.speech.is_active();
        if active {
            h.ask(Errand::Copy(a.text(0).to_owned()));
        }
        Some(Value::Bool(active))
    }),
    ("paste", |h, a| {
        let active = h.speech.is_active() && !h.is_framed();
        if active {
            h.ask(Errand::Paste(a.number(0) as u32));
        }
        Some(Value::Bool(active))
    }),
    ("selectedText", |h, _| h.selected_text().map(Value::Text)),
    ("idbDatabases", |h, _| {
        let found = h.context.profile.databases().databases(&h.storage_key());
        Some(Value::Texts(
            found
                .into_iter()
                .flat_map(|(name, meta)| [name, meta])
                .collect(),
        ))
    }),
    ("idbMeta", |h, a| {
        let (origin, name) = h.database(a.text(0));
        h.context
            .profile
            .databases()
            .meta(&origin, &name)
            .map(Value::Text)
    }),
    ("idbDelete", |h, a| {
        let (origin, name) = h.database(a.text(0));
        h.context.profile.databases().delete(&origin, &name);
        None
    }),
    ("idbBegin", |h, a| {
        let (origin, name) = h.database(a.text(0));
        let transaction = h.context.profile.databases().begin(&origin, &name);
        h.note_transaction(transaction, true);
        Some(Value::Number(transaction as f64))
    }),
    ("idbMetaIn", |h, a| {
        let transaction = h.transaction(a)?;
        h.context
            .profile
            .databases()
            .meta_in(transaction)
            .map(Value::Text)
    }),
    ("idbSetMeta", |h, a| {
        let transaction = h.transaction(a)?;
        h.context
            .profile
            .databases()
            .set_meta(transaction, a.text(1));
        None
    }),
    ("idbCommit", |h, a| {
        let transaction = h.transaction(a)?;
        h.context.profile.databases().commit(transaction);
        h.note_transaction(transaction, false);
        None
    }),
    ("idbAbort", |h, a| {
        let transaction = h.transaction(a)?;
        h.context.profile.databases().abort(transaction);
        h.note_transaction(transaction, false);
        None
    }),
    ("idbGet", |h, a| {
        let transaction = h.transaction(a)?;
        let store = h.context.profile.databases();
        store
            .get(transaction, a.text(1), a.text(2))
            .map(Value::Text)
    }),
    ("idbPut", |h, a| {
        let transaction = h.transaction(a)?;
        let value = match a.0.get(3) {
            Some(Value::Text(value)) => Some(value.as_str()),
            _ => None,
        };
        let mut store = h.context.profile.databases();
        store.put(transaction, a.text(1), a.text(2), value);
        None
    }),
    ("idbEmpty", |h, a| {
        let transaction = h.transaction(a)?;
        h.context.profile.databases().empty(transaction, a.text(1));
        None
    }),
    ("idbScan", |h, a| {
        let transaction = h.transaction(a)?;
        let end = |index: usize, open: usize| match a.0.get(index) {
            Some(Value::Text(key)) => Some((key.clone(), a.flag(open))),
            _ => None,
        };
        let range = crate::idb::Range {
            low: end(2, 4),
            high: end(3, 5),
        };
        let most = a.number(7).clamp(1.0, 1e9) as usize;
        let store = h.context.profile.databases();
        let found = store.scan(transaction, a.text(1), &range, a.flag(6), most);
        let found = found.into_iter().flat_map(|(key, value)| [key, value]);
        Some(Value::Texts(found.collect()))
    }),
    ("idbConnect", |h, a| {
        let opened = a.number(1) > 0.0;
        h.context
            .profile
            .connect(h.database(a.text(0)), h.number, opened);
        None
    }),
    ("idbOthers", |h, a| {
        let others = h.context.profile.others(&h.database(a.text(0)), h.number);
        Some(Value::Number(others as f64))
    }),
    ("idbAskClose", |h, a| {
        h.context
            .profile
            .ask_to_close(h.database(a.text(0)), h.number);
        None
    }),
    ("dialog", |h, a| {
        Some(h.dialog(a.text(0), a.text(1), a.text(2)))
    }),
    ("chooseFiles", |h, a| {
        let asker = h.asker(true)?;
        let accept: Vec<String> = a
            .text(0)
            .split(',')
            .map(|kind| kind.trim().to_owned())
            .collect();
        let files = asker.files(&accept, a.flag(1), a.flag(2));
        let mut list = Vec::new();
        for path in &files {
            let about = std::fs::metadata(path).ok();
            let changed = about.as_ref().and_then(|about| about.modified().ok());
            let since = changed.and_then(|when| when.duration_since(std::time::UNIX_EPOCH).ok());
            let name = path
                .file_name()
                .map(|name| name.to_string_lossy().into_owned());
            list.push(name.unwrap_or_default());
            list.push(since.map_or(0, |since| since.as_millis()).to_string());
            list.push(about.map_or(0, |about| about.len()).to_string());
        }
        *h.chosen.borrow_mut() = files;
        Some(Value::Texts(list))
    }),
    ("readChosen", |h, a| {
        const MOST: u64 = 512 * 1024 * 1024;
        let chosen = h.chosen.borrow();
        let path = chosen.get(a.number(0) as usize)?;
        let small = std::fs::metadata(path).is_ok_and(|about| about.len() <= MOST);
        let bytes = std::fs::read(path).ok().filter(|_| small)?;
        Some(Value::Bytes(bytes))
    }),
    ("chooseOption", |h, a| {
        let node = a.node(0, &h.page.borrow())?;
        let asker = h.asker(true)?;
        let (entries, current) = h.page.borrow().menu(node);
        let chosen = asker.choose(&entries, current);
        Some(Value::Number(chosen.map_or(-1.0, |chosen| chosen as f64)))
    }),
    ("pickDate", |h, a| {
        let asker = h.asker(true)?;
        asker.date(a.text(0), a.text(1)).map(Value::Text)
    }),
    ("pickColor", |h, a| {
        let asker = h.asker(true)?;
        asker.color(a.text(0)).map(Value::Text)
    }),
    ("download", |h, a| {
        // Saving takes a click, a while ago at most.
        if !h.speech.was_active() {
            return Some(Value::Bool(false));
        }
        let name = a.text(0).to_owned();
        let saving = match a.0.get(1) {
            Some(Value::Bytes(bytes)) => Saving::Bytes(bytes.clone()),
            _ if policy::origin(a.text(1)).is_some() => Saving::Address(a.text(1).to_owned()),
            _ => return Some(Value::Bool(false)),
        };
        h.ask(Errand::Save(name, saving));
        Some(Value::Bool(true))
    }),
    ("speechAvailable", |h, _| {
        Some(Value::Bool(h.speech.is_available()))
    }),
    ("speechStart", |h, a| {
        let wish = Wish {
            id: a.number(0) as u32,
            language: a.text(1).to_owned(),
            continuous: a.number(2) != 0.0,
            interim: a.number(3) != 0.0,
        };
        let site = h.site();
        let allowed = site
            .as_ref()
            .and_then(|site| h.context.profile.may_listen(site));
        let own = ["http://localhost", "http://127.0.0.1", "http://[::1]"];
        let secure = site.is_some_and(|site| {
            let ours = |own: &&str| site == **own || site.starts_with(&format!("{own}:"));
            site.starts_with("https://") || own.iter().any(ours)
        });
        h.speech.start(wish, allowed, secure);
        None
    }),
    ("speechStop", |h, a| {
        h.speech.stop(Some(a.number(0) as u32));
        None
    }),
    ("speechAbort", |h, a| {
        h.speech.abort(a.number(0) as u32);
        None
    }),
    ("addFont", |h, a| {
        let data = a.bytes(2);
        let mut page = h.page.borrow_mut();
        let known = page.add_script_font(a.number(0) as u32, a.text(1), data);
        Some(Value::Bool(known))
    }),
    ("readFont", |_, a| {
        Some(Value::Bool(read_font(a.bytes(0)).is_some()))
    }),
    ("removeFont", |h, a| {
        h.page.borrow_mut().remove_script_font(a.number(0) as u32);
        None
    }),
    ("hasLocalFont", |_, a| {
        Some(Value::Bool(crate::installed::face(a.text(0)).is_some()))
    }),
    ("fontFaces", |h, _| {
        let page = h.page.borrow();
        let faces = page.faces().flat_map(|(face, arrived)| {
            let (low, high) = face.weight;
            [
                face.family.clone(),
                match low == high {
                    true => low.to_string(),
                    false => format!("{low} {high}"),
                },
                if face.italic { "italic" } else { "normal" }.to_owned(),
                if arrived { "loaded" } else { "unloaded" }.to_owned(),
            ]
        });
        Some(Value::Texts(faces.collect()))
    }),
    ("wantFonts", |h, a| {
        let ready = h.page.borrow().want_fonts(a.text(0), a.text(1));
        h.load_fonts();
        Some(Value::Bool(ready))
    }),
    ("fontsBusy", |h, _| {
        let mut page = h.page.borrow_mut();
        page.update();
        let busy = !page.wanted_fonts().is_empty() || !page.wanted_imports().is_empty();
        Some(Value::Bool(busy))
    }),
    ("elementAt", |h, a| {
        let mut page = h.page.borrow_mut();
        page.update();
        let (x, y) = (a.number(0) as f32, a.number(1) as f32);
        let found = page.hit_test_at(x, y, h.scroll.get().1)?;
        Some(Value::Number(found.index() as f64))
    }),
    ("pictureSource", |h, a| {
        let page = h.page.borrow();
        let node = a.node(0, &page)?;
        page.image_source(node).map(Value::Text)
    }),
    ("setPicture", |h, a| {
        let mut page = h.page.borrow_mut();
        let node = a.node(0, &page)?;
        let Some(Value::Bytes(bytes)) = a.0.get(1) else {
            return None;
        };
        Some(Value::Bool(page.add_image(node, bytes)))
    }),
    ("roots", |h, _| {
        ids(&h.page.borrow().document().shadow_roots())
    }),
    ("attachShadow", |h, a| {
        let mut page = h.page.borrow_mut();
        let node = a.node(0, &page)?;
        id(page.document_mut().attach_shadow(node, a.flag(1)))
    }),
    ("shadow", |h, a| {
        id(on_node(h, a, |page, node| page.document().shadow(node)))
    }),
    ("host", |h, a| {
        id(on_node(h, a, |page, node| page.document().host(node)))
    }),
    ("isClosed", |h, a| {
        on_node(h, a, |page, node| {
            Some(Value::Bool(page.document().is_closed(node)))
        })
    }),
    ("assignedSlot", |h, a| {
        id(on_node(h, a, |page, node| {
            page.document().assigned_slot(node)
        }))
    }),
    ("assignedNodes", |h, a| {
        on_node(h, a, |page, node| {
            ids(&page.document().assigned_nodes(node))
        })
    }),
    ("content", |h, a| {
        let mut page = h.page.borrow_mut();
        let node = a.node(0, &page)?;
        id(page.document_mut().template_content(node))
    }),
    ("sheetText", |h, a| {
        on_node(h, a, |page, node| page.sheet_text(node).map(Value::Text))
    }),
    ("setSheet", |h, a| {
        let mut page = h.page.borrow_mut();
        let node = a.node(0, &page)?;
        page.document_mut().change_sheet(node, a.text(1).to_owned());
        None
    }),
    ("appendSheet", |h, a| {
        let mut page = h.page.borrow_mut();
        let node = a.node(0, &page)?;
        let own = page.sheet_text(node)?;
        page.document_mut().append_to_sheet(node, &own, a.text(1));
        None
    }),
    ("adopt", |h, a| {
        let mut page = h.page.borrow_mut();
        let node = a.node(0, &page)?;
        let sheets = match a.0.get(1) {
            Some(Value::Texts(list)) => list.clone(),
            _ => Vec::new(),
        };
        page.document_mut().adopt_stylesheets(node, sheets);
        None
    }),
    ("setDefined", |h, a| {
        let mut page = h.page.borrow_mut();
        let node = a.node(0, &page)?;
        page.document_mut().set_defined(node);
        None
    }),
    // Elements that load something or are custom, in a subtree and the shadow trees in it.
    ("active", |h, a| {
        on_node(h, a, |page, node| {
            let doc = page.document();
            let active = |id: &NodeId| {
                doc.element(*id).is_some_and(|element| {
                    matches!(element.name.as_str(), "script" | "link" | "img")
                        || element.name.contains('-')
                })
            };
            ids(&doc
                .deep_subtree(node)
                .into_iter()
                .filter(active)
                .collect::<Vec<_>>())
        })
    }),
    ("fetchNow", |h, a| {
        let reply = h.load(a.text(0), Mode::Resource).ok()?;
        (200..300)
            .contains(&reply.status)
            .then(|| Value::Text(String::from_utf8_lossy(&reply.body).into_owned()))
    }),
    ("cookie", |h, _| {
        Some(Value::Text(h.context.profile.script_cookies(&h.url())))
    }),
    ("setCookie", |h, a| {
        h.context.profile.set_script_cookie(&h.url(), a.text(0));
        None
    }),
    ("storageGet", |h, a| {
        let (key, name) = (h.storage_key(), a.text(1));
        let found = if a.flag(0) {
            h.context
                .profile
                .read(&key, |items| items.get(name).map(str::to_owned))
        } else {
            h.context
                .tab
                .with(&key, |items| items.get(name).map(str::to_owned))
        };
        found.map(Value::Text)
    }),
    ("storageKeys", |h, a| {
        let key = h.storage_key();
        let keys = |items: &crate::profile::Items| items.keys().map(str::to_owned).collect();
        Some(Value::Texts(if a.flag(0) {
            h.context.profile.read(&key, keys)
        } else {
            h.context.tab.with(&key, |items| keys(items))
        }))
    }),
    ("storageSet", |h, a| {
        let (key, name, value) = (h.storage_key(), a.text(1), a.text(2));
        Some(Value::Bool(if a.flag(0) {
            let page = (h.number, h.url());
            h.context
                .profile
                .write(&key, Some(name), Some(value), (page.0, &page.1))
        } else {
            h.context.tab.with(&key, |items| items.set(name, value))
        }))
    }),
    ("storageRemove", |h, a| {
        // Without a key, everything goes.
        let name = match a.0.get(1) {
            Some(Value::Text(name)) => Some(name.as_str()),
            _ => None,
        };
        let key = h.storage_key();
        if a.flag(0) {
            let page = (h.number, h.url());
            h.context.profile.write(&key, name, None, (page.0, &page.1));
        } else {
            h.context.tab.with(&key, |items| match name {
                Some(name) => items.remove(name),
                None => items.clear(),
            });
        }
        None
    }),
    ("socketOpen", |h, a| {
        let protocols = match a.0.get(2) {
            Some(Value::Texts(list)) => list.clone(),
            _ => Vec::new(),
        };
        Some(Value::Bool(h.open_socket(
            a.number(0) as u32,
            a.text(1),
            protocols,
        )))
    }),
    ("socketSend", |h, a| {
        let sockets = h.sockets.borrow();
        let socket = sockets.get(&(a.number(0) as u32))?;
        match a.0.get(1) {
            Some(Value::Text(text)) => socket.send_text(text),
            Some(Value::Bytes(bytes)) => socket.send_binary(bytes.clone()),
            _ => {}
        }
        None
    }),
    ("socketClose", |h, a| {
        let sockets = h.sockets.borrow();
        let code = a.number(1) as u16;
        sockets
            .get(&(a.number(0) as u32))?
            .close((code != 0).then_some(code), a.text(2));
        None
    }),
    ("socketDrop", |h, a| {
        h.drop_socket(a.number(0) as u32);
        None
    }),
    ("load", |h, a| {
        let node = a.node(0, &h.page.borrow())?;
        let (purpose, destination) = match a.text(1) {
            "stylesheet" => (Purpose::Stylesheet(node), "style"),
            "script" => (Purpose::Script(node), "script"),
            _ => (Purpose::Picture(node), "image"),
        };
        let mut request = get(a.text(2));
        request.destination = destination;
        let mut mode = Mode::Resource;
        // Asked for with permission to be read, as `crossorigin` does.
        if let credentials @ ("anonymous" | "use-credentials") = a.text(3) {
            mode = Mode::Cors;
            request.credentials = match credentials {
                "use-credentials" => Credentials::Include,
                _ => Credentials::SameOrigin,
            };
        }
        h.start(purpose, request, mode);
        None
    }),
];

fn color(color: Rgba) -> String {
    let [r, g, b, a] = color.to_u8();
    if a == 255 {
        format!("rgb({r}, {g}, {b})")
    } else {
        // As few digits as tell it apart.
        let short = (color.a * 100.0).round() / 100.0;
        let alpha = match (short * 255.0).round() as u8 == a {
            true => short,
            false => (color.a * 1000.0).round() / 1000.0,
        };
        format!("rgba({r}, {g}, {b}, {alpha})")
    }
}

/// The computed value of the properties scripts commonly read.
fn computed(style: &ComputedStyle, name: &str, size: Option<(f32, f32)>) -> Option<String> {
    let px = |value: f32| format!("{}px", (value * 1000.0).round() / 1000.0);
    let margin = |value: Option<crate::values::LengthPct>| px(value.map_or(0.0, |v| v.px));
    let overflow = |value: Overflow| {
        match value {
            Overflow::Visible => "visible",
            Overflow::Hidden => "hidden",
            Overflow::Clip => "clip",
            Overflow::Scroll => "scroll",
            Overflow::Auto => "auto",
        }
        .to_owned()
    };
    let border = style.border_widths();
    Some(match name {
        "display" => match style.display {
            Display::None => "none",
            Display::Contents => "contents",
            Display::Block => "block",
            Display::FlowRoot => "flow-root",
            Display::Inline => "inline",
            Display::InlineBlock => "inline-block",
            Display::Flex => "flex",
            Display::InlineFlex => "inline-flex",
            Display::Grid => "grid",
            Display::InlineGrid => "inline-grid",
            Display::ListItem => "list-item",
            Display::Table => "table",
            Display::InlineTable => "inline-table",
            Display::TableRowGroup => "table-row-group",
            Display::TableRow => "table-row",
            Display::TableCell => "table-cell",
            Display::TableCaption => "table-caption",
        }
        .to_owned(),
        "position" => match style.position {
            Position::Static => "static",
            Position::Relative => "relative",
            Position::Absolute => "absolute",
            Position::Fixed => "fixed",
            Position::Sticky => "sticky",
        }
        .to_owned(),
        "visibility" => if style.visible { "visible" } else { "hidden" }.to_owned(),
        "width" => size.map_or("auto".to_owned(), |(width, _)| px(width)),
        "height" => size.map_or("auto".to_owned(), |(_, height)| px(height)),
        "color" => color(style.color),
        "background-color" => color(style.background_color.resolve(style.color)),
        "font-size" => px(style.font_size),
        "font-weight" => style.font_weight.to_string(),
        "font-family" => style.font_family.join(", "),
        "line-height" => match style.line_height {
            LineHeight::Normal => "normal".to_owned(),
            LineHeight::Number(factor) => px(factor * style.font_size),
            LineHeight::Px(value) => px(value),
        },
        "opacity" => style.opacity.to_string(),
        "overflow-x" | "overflow" => {
            overflow(style.viewport_overflow.map_or(style.overflow_x, |(x, _)| x))
        }
        "overflow-y" => overflow(style.viewport_overflow.map_or(style.overflow_y, |(_, y)| y)),
        "z-index" => style.z_index.map_or("auto".to_owned(), |z| z.to_string()),
        "direction" => "ltr".to_owned(),
        "text-align" => match style.text_align {
            TextAlign::Start => "start",
            TextAlign::Left => "left",
            TextAlign::Heading | TextAlign::Center => "center",
            TextAlign::Right => "right",
            TextAlign::Justify => "justify",
            TextAlign::WebkitCenter => "-webkit-center",
        }
        .to_owned(),
        "margin-top" => margin(style.margin_top),
        "margin-right" => margin(style.margin_right),
        "margin-bottom" => margin(style.margin_bottom),
        "margin-left" => margin(style.margin_left),
        "padding-top" => px(style.padding_top.px),
        "padding-right" => px(style.padding_right.px),
        "padding-bottom" => px(style.padding_bottom.px),
        "padding-left" => px(style.padding_left.px),
        "border-top-width" => px(border[0]),
        "border-right-width" => px(border[1]),
        "border-bottom-width" => px(border[2]),
        "border-left-width" => px(border[3]),
        "animation-name" => style.animation_name.as_deref().unwrap_or("none").to_owned(),
        "transform" => if style.transform.is_empty() {
            "none"
        } else {
            "matrix(1, 0, 0, 1, 0, 0)"
        }
        .to_owned(),
        _ => return None,
    })
}
