//! The native operations scripts are given. Everything else a page expects of
//! a browser is written on top of these, in `web.js`.
//!
//! Nothing here knows which JavaScript engine is calling, and no operation
//! calls back into one.

use std::cell::{Cell, RefCell};
use std::collections::{HashMap, VecDeque};
use std::io::Read;
use std::sync::Arc;
use std::sync::mpsc::{Receiver, Sender, channel};
use std::time::Instant;

use super::socket::{self, Socket};
use crate::css::Media;
use crate::dom::{NodeData, NodeId};
use crate::engine::canvas;
use crate::engine::raster::{FillRule, Path, Transform};
use crate::engine::style::{ComputedStyle, Display, LineHeight, Overflow, Position, TextAlign};
use crate::net::{self, Credentials, Reply, Request};
use crate::page::Page;
use crate::policy::{self, Mode};
use crate::profile::{Profile, TabStorage};
use crate::url;
use crate::values::Rgba;

/// How requests are sent, so that tests can stay off the network.
pub type Transport = Arc<dyn Fn(&Request) -> Result<Reply, String> + Send + Sync>;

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
}

/// A request that has finished.
pub struct Finished {
    /// What it was for.
    pub purpose: Purpose,
    /// The address that was asked for.
    pub url: String,
    /// The reply, or why there is none.
    pub result: Result<Reply, String>,
    /// Fonts a stylesheet needs, fetched along with it.
    pub extra: Vec<(String, Vec<u8>)>,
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
                let reply = net::send(&request).map_err(|error| error.to_string())?;
                if with_cookies {
                    cookies.keep(&reply);
                }
                Ok(reply)
            }),
            profile,
            tab,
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
    /// How far the page is scrolled.
    pub scroll: Cell<(f32, f32)>,
    /// Console output, oldest first.
    pub console: RefCell<VecDeque<String>>,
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
    sender: Sender<Finished>,
    /// Where finished requests arrive.
    pub receiver: Receiver<Finished>,
    started: Instant,
}

const MAX_CONSOLE: usize = 500;

impl Host {
    /// Wraps a page.
    pub fn new(page: Page, context: Context) -> Self {
        let (sender, receiver) = channel();
        let (socket_sender, socket_receiver) = channel();
        Self {
            page: RefCell::new(page),
            scroll: Cell::new((0.0, 0.0)),
            console: RefCell::default(),
            navigation: RefCell::default(),
            in_flight: Cell::new(0),
            number: context.profile.new_page(),
            heard: Cell::new(context.profile.change_count()),
            context,
            sockets: RefCell::default(),
            socket_sender,
            socket_receiver,
            sender,
            receiver,
            started: Instant::now(),
        }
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
    }

    /// Loads something now, on this thread.
    pub fn load(&self, target: &str, mode: Mode) -> Result<Reply, String> {
        load(&self.url(), get(target), mode, &self.context.transport)
    }

    /// Loads several things at once, in the order asked.
    pub fn load_all(&self, targets: &[String], mode: Mode) -> Vec<Result<Reply, String>> {
        let page = self.url();
        std::thread::scope(|scope| {
            let running: Vec<_> = targets
                .iter()
                .map(|target| {
                    let (page, transport) = (&page, &self.context.transport);
                    scope.spawn(move || load(page, get(target), mode, transport))
                })
                .collect();
            running
                .into_iter()
                .map(|thread| thread.join().unwrap_or_else(|_| Err("failed".to_owned())))
                .collect()
        })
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
            let mut extra = Vec::new();
            if let (Purpose::Stylesheet(_), Ok(reply)) = (&purpose, &result) {
                let css = String::from_utf8_lossy(&reply.body);
                for target in Page::font_urls(&css, &reply.url) {
                    if let Ok(font) = load(&page, get(&target), Mode::Resource, &transport) {
                        extra.push((target, font.body));
                    }
                }
            }
            // The page may be gone by now, and then nobody is listening.
            let _ = sender.send(Finished {
                purpose,
                url,
                result,
                extra,
            });
        });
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

fn load(page: &str, request: Request, mode: Mode, transport: &Transport) -> Result<Reply, String> {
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
    policy::perform(page, request, mode, &|request| transport(request))
}

/// The arguments of one call.
pub struct Arguments(pub Vec<Value>);

impl Arguments {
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
        h.page.borrow_mut().update();
        on_node(h, a, |page, node| {
            if !page.document().is_connected(node) {
                return None;
            }
            let bounds = page.bounds(node).map(|r| (r.width, r.height));
            computed(page.style(node), a.text(1), bounds).map(Value::Text)
        })
    }),
    ("viewport", |h, _| {
        let viewport = h.page.borrow().viewport();
        Some(Value::Numbers(vec![
            f64::from(viewport.width),
            f64::from(viewport.height),
        ]))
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
        Some(Value::Text(net::USER_AGENT.to_owned()))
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
        h.start(Purpose::Fetch(a.number(0) as u32), a.request(1), Mode::Cors);
        None
    }),
    // Waits for the answer: the length of its description, that description line by line, and the body.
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
        let purpose = match a.text(1) {
            "stylesheet" => Purpose::Stylesheet(node),
            "script" => Purpose::Script(node),
            _ => Purpose::Picture(node),
        };
        let mut request = get(a.text(2));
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
        format!(
            "rgba({r}, {g}, {b}, {})",
            (color.a * 1000.0).round() / 1000.0
        )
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
        "overflow-x" | "overflow" => overflow(style.overflow_x),
        "overflow-y" => overflow(style.overflow_y),
        "z-index" => style.z_index.map_or("auto".to_owned(), |z| z.to_string()),
        "direction" => "ltr".to_owned(),
        "text-align" => match style.text_align {
            TextAlign::Start => "start",
            TextAlign::Left => "left",
            TextAlign::Center => "center",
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
