//! Pages with their scripts running.
//!
//! [`LivePage`] wraps a [`Page`] together with a JavaScript context and an
//! event loop. The layers are kept apart so that the engine can be replaced:
//! `v8` runs JavaScript and knows nothing of pages, `host` offers native
//! operations and knows nothing of engines, and `web.js` builds the web
//! platform out of those operations.

mod host;
mod socket;
#[cfg(test)]
mod tests;
mod tls;
mod v8;

use std::cell::Ref;
use std::rc::Rc;
use std::time::{Duration, Instant};

pub use host::{Context, Host, Transport, Value};

use crate::dom::NodeId;
use crate::error::{Error, Result};
use crate::net::{self, Request};
use crate::page::{Page, Viewport};
use crate::policy::Mode;
use host::{Finished, Purpose};

const PLATFORM: &str = include_str!("web.js");

/// How long nothing may happen before a page counts as settled.
const QUIET: Duration = Duration::from_millis(400);
/// How often animation frames are given out.
const FRAME: Duration = Duration::from_millis(16);

/// A page whose scripts run.
pub struct LivePage {
    host: Rc<Host>,
    engine: v8::Engine,
    last_frame: Instant,
    loaded: bool,
    /// The revision of the page whose pictures were asked for.
    pictured: u64,
}

impl LivePage {
    /// Fetches a page and starts its scripts. Call [`LivePage::settle`] to let them finish.
    pub fn fetch(target: &str, viewport: Viewport) -> Result<Self> {
        Self::fetch_in(target, viewport, Context::new())
    }

    /// Fetches a page in an existing session and starts its scripts.
    pub fn fetch_in(target: &str, viewport: Viewport, context: Context) -> Result<Self> {
        let request = Request::get(target);
        let response = net::load(request, Some(&context.profile), None)?;
        let page = Page::from_response(&response, viewport, Some(&context.profile));
        Self::start(page, context)
    }

    /// Starts the scripts of a page that has been loaded.
    pub fn start(page: Page, context: Context) -> Result<Self> {
        let host = Rc::new(Host::new(page, context));
        let engine = v8::Engine::new(Rc::clone(&host));
        engine.install(PLATFORM).map_err(Error::Script)?;
        let live = Self {
            host,
            engine,
            last_frame: Instant::now(),
            loaded: false,
            pictured: u64::MAX,
        };
        live.run_document_scripts();
        Ok(live)
    }

    /// The page as it is now.
    pub fn page(&self) -> Ref<'_, Page> {
        self.host.page.borrow_mut().update();
        self.host.page.borrow()
    }

    /// Changes the page from outside its scripts, such as moving focus.
    pub fn with_page<T>(&self, change: impl FnOnce(&mut Page) -> T) -> T {
        change(&mut self.host.page.borrow_mut())
    }

    /// How far the page is scrolled down.
    pub fn scroll(&self) -> f32 {
        self.host.scroll.get().1
    }

    /// Scrolls the page and tells its scripts.
    pub fn set_scroll(&mut self, y: f32) {
        if y != self.scroll() {
            self.host.scroll.set((0.0, y));
            self.engine.hook("scrolled", &[]);
        }
    }

    /// Lays the page out for a new viewport and tells its scripts.
    pub fn resize(&mut self, viewport: Viewport) {
        if self.host.page.borrow().viewport() == viewport {
            return;
        }
        self.host.page.borrow_mut().resize(viewport);
        self.engine.hook("resized", &[]);
    }

    /// What scripts wrote to the console, and their errors.
    pub fn console(&self) -> Vec<String> {
        self.host.console.borrow().iter().cloned().collect()
    }

    /// Where a script or a form asked to go, if anywhere, once.
    pub fn take_navigation(&self) -> Option<Request> {
        self.host.navigation.borrow_mut().take()
    }

    /// Runs a script in the page and returns its result as text.
    pub fn evaluate(&mut self, source: &str) -> std::result::Result<String, String> {
        match self
            .engine
            .hook("evaluate", &[Value::Text(source.to_owned())])
        {
            Some(Value::Texts(outcome)) if outcome.len() == 2 => {
                let [ok, text] = [&outcome[0], &outcome[1]];
                if ok == "ok" {
                    Ok(text.clone())
                } else {
                    Err(text.clone())
                }
            }
            _ => Err("the script did not finish".to_owned()),
        }
    }

    /// Sends a mouse click at a point in the viewport. Returns whether the
    /// browser should still act on it, for example by following a link.
    pub fn click(&mut self, x: f32, y: f32) -> bool {
        let target = self.page().hit_test_at(x, y, self.scroll());
        let Some(target) = target else {
            return true;
        };
        let arguments = [
            Value::Number(target.index() as f64),
            Value::Number(f64::from(x)),
            Value::Number(f64::from(y)),
        ];
        self.engine.hook("click", &arguments) != Some(Value::Bool(false))
    }

    /// Moves through the entries the page itself added to the history, backwards if `delta` is
    /// negative. Returns whether there was one to go to.
    pub fn travel(&mut self, delta: i32) -> bool {
        self.engine.hook("travel", &[Value::Number(delta.into())]) == Some(Value::Bool(true))
    }

    /// Whether the page itself added a history entry in that direction.
    pub fn can_travel(&mut self, delta: i32) -> bool {
        self.engine
            .hook("canTravel", &[Value::Number(delta.into())])
            == Some(Value::Bool(true))
    }

    /// Takes keyboard focus away from the page.
    pub fn blur(&mut self) {
        self.engine.hook("blur", &[]);
    }

    /// Sends a key press to whatever has focus. Returns whether the browser should still act on it.
    pub fn key(&mut self, key: &str) -> bool {
        self.engine.hook("key", &[Value::Text(key.to_owned())]) != Some(Value::Bool(false))
    }

    /// Replaces the text of a form field as if it had been typed.
    pub fn type_text(&mut self, field: NodeId, text: &str) {
        let arguments = [
            Value::Number(field.index() as f64),
            Value::Text(text.to_owned()),
        ];
        self.engine.hook("typed", &arguments);
    }

    /// Runs whatever is due now. Returns whether anything ran.
    pub fn turn(&mut self) -> bool {
        let mut worked = false;
        while let Ok(finished) = self.host.receiver.try_recv() {
            self.deliver(finished);
            worked = true;
        }
        while let Ok((id, event)) = self.host.socket_receiver.try_recv() {
            self.deliver_socket(id, event);
            worked = true;
        }
        for change in self.host.storage_news() {
            let text = |value: Option<String>| value.map_or(Value::Null, Value::Text);
            self.engine.hook(
                "stored",
                &[
                    text(change.key),
                    text(change.old),
                    text(change.new),
                    Value::Text(change.url),
                ],
            );
            worked = true;
        }
        worked |= self.engine.run_imports();
        // One timer per entry, so that promises settle in between.
        const MAX_TIMERS: usize = 200;
        for _ in 0..MAX_TIMERS {
            let now = Value::Number(self.host.now());
            if self.engine.hook("timers", &[now]) != Some(Value::Bool(true)) {
                break;
            }
            worked = true;
        }
        if self.last_frame.elapsed() >= FRAME {
            self.last_frame = Instant::now();
            let now = Value::Number(self.host.now());
            worked |= self.engine.hook("frame", &[now]) == Some(Value::Bool(true));
        }
        self.engine.report_rejections();
        self.finish_loading();
        let revision = self.page().revision();
        if revision != self.pictured {
            self.pictured = revision;
            self.host.load_style_pictures();
        }
        worked
    }

    /// Lets the page run until it has been quiet for a moment, or `limit` has passed.
    pub fn settle(&mut self, limit: Duration) {
        let started = Instant::now();
        let mut last_change = Instant::now();
        let mut revision = None;
        while started.elapsed() < limit {
            self.turn();
            let now = Some(self.page().revision());
            let changed = std::mem::replace(&mut revision, now) != now;
            let importing = self.engine.importing();
            if changed || self.host.in_flight.get() > 0 || importing || !self.loaded {
                last_change = Instant::now();
            } else if last_change.elapsed() >= QUIET {
                break;
            }
            std::thread::sleep(Duration::from_millis(2));
        }
    }

    fn run_document_scripts(&self) {
        struct Script {
            node: NodeId,
            kind: &'static str,
            deferred: bool,
            src: Option<String>,
            text: String,
        }
        let base = self.host.url();
        let scripts: Vec<Script> = {
            let page = self.host.page.borrow();
            let doc = page.document();
            doc.ids()
                .filter_map(|node| {
                    let element = doc.element(node).filter(|e| e.name == "script")?;
                    let kind = match element.attribute("type").unwrap_or_default().trim() {
                        "" | "text/javascript" | "application/javascript" => "classic",
                        "module" => "module",
                        _ => return None,
                    };
                    if kind == "classic" && element.attribute("nomodule").is_some() {
                        return None;
                    }
                    let src = element
                        .attribute("src")
                        .and_then(|src| crate::url::resolve(&base, src));
                    let later = element.attribute("defer").is_some()
                        || element.attribute("async").is_some();
                    Some(Script {
                        node,
                        kind,
                        deferred: kind == "module" || (src.is_some() && later),
                        text: doc.text_content(node),
                        src,
                    })
                })
                .collect()
        };
        // Classic sources are fetched together, then run in order.
        let wanted: Vec<String> = scripts
            .iter()
            .filter(|script| script.kind == "classic")
            .filter_map(|script| script.src.clone())
            .collect();
        let mut sources: std::collections::HashMap<String, _> = wanted
            .iter()
            .cloned()
            .zip(self.host.load_all(&wanted, Mode::Resource))
            .collect();
        let (deferred, immediate): (Vec<_>, Vec<_>) =
            scripts.into_iter().partition(|script| script.deferred);
        let mut run = |script: Script| {
            let name = script.src.clone().unwrap_or_else(|| base.clone());
            let node = Value::Number(script.node.index() as f64);
            let outcome = if script.kind == "module" {
                match &script.src {
                    Some(src) => self.engine.run_module(src, None),
                    None => self.engine.run_module(
                        &format!("{base}#inline-{}", script.node.index()),
                        Some(&script.text),
                    ),
                }
            } else {
                let source = match &script.src {
                    Some(src) => match sources.remove(src) {
                        Some(Ok(reply)) if (200..300).contains(&reply.status) => {
                            Ok(String::from_utf8_lossy(&reply.body).into_owned())
                        }
                        Some(Err(error)) => Err(error),
                        _ => Err(format!("{src}: could not be loaded")),
                    },
                    None => Ok(script.text),
                };
                source.and_then(|source| {
                    self.engine
                        .hook("currentScript", std::slice::from_ref(&node));
                    let outcome = self.engine.run(&name, &source);
                    self.engine.hook("currentScript", &[Value::Null]);
                    outcome
                })
            };
            let event = match outcome {
                Ok(()) => "load",
                Err(error) => {
                    self.engine
                        .hook("failed", &[Value::Text(error.clone()), Value::Text(name)]);
                    self.host.log(format!("error: {error}"));
                    "error"
                }
            };
            if script.src.is_some() {
                self.engine
                    .hook("notify", &[node, Value::Text(event.to_owned())]);
            }
        };
        immediate.into_iter().for_each(&mut run);
        self.engine
            .hook("ready", &[Value::Text("interactive".to_owned())]);
        deferred.into_iter().for_each(&mut run);
        self.engine
            .hook("ready", &[Value::Text("parsed".to_owned())]);
    }

    fn finish_loading(&mut self) {
        if !self.loaded {
            self.loaded = true;
            self.engine
                .hook("ready", &[Value::Text("complete".to_owned())]);
        }
    }

    fn deliver_socket(&self, id: u32, event: socket::Event) {
        let mut arguments = vec![Value::Number(f64::from(id))];
        let name = match event {
            socket::Event::Open(protocol, _) => {
                arguments.push(Value::Text(protocol));
                "socketOpened"
            }
            socket::Event::Text(text) => {
                arguments.push(Value::Text(text));
                "socketMessage"
            }
            socket::Event::Binary(bytes) => {
                arguments.push(Value::Bytes(bytes));
                "socketMessage"
            }
            socket::Event::Closed {
                code,
                reason,
                clean,
                error,
            } => {
                if let Some(error) = error {
                    self.host.log(format!("WebSocket: {error}"));
                }
                self.host.drop_socket(id);
                arguments.push(Value::Number(f64::from(code)));
                arguments.push(Value::Text(reason));
                arguments.push(Value::Bool(clean));
                "socketClosed"
            }
        };
        self.engine.hook(name, &arguments);
    }

    fn deliver(&mut self, finished: Finished) {
        self.host
            .in_flight
            .set(self.host.in_flight.get().saturating_sub(1));
        let Finished {
            purpose,
            url,
            result,
            extra,
        } = finished;
        let succeeded = result
            .as_ref()
            .is_ok_and(|reply| (200..300).contains(&reply.status));
        let notify = |node: NodeId, ok: bool| {
            let event = if ok { "load" } else { "error" };
            self.engine.hook(
                "notify",
                &[
                    Value::Number(node.index() as f64),
                    Value::Text(event.to_owned()),
                ],
            );
        };
        match purpose {
            Purpose::Fetch(id) => {
                let id = Value::Number(f64::from(id));
                match result {
                    Ok(reply) => {
                        let headers = reply
                            .headers
                            .iter()
                            .flat_map(|(name, value)| [name.clone(), value.clone()])
                            .collect();
                        self.engine.hook(
                            "fetched",
                            &[
                                id,
                                Value::Number(f64::from(reply.status)),
                                Value::Text(reply.url),
                                Value::Texts(headers),
                                Value::Bytes(reply.body),
                            ],
                        );
                    }
                    Err(error) => {
                        self.host.log(format!("request failed: {error}"));
                        self.engine.hook("fetched", &[id, Value::Number(0.0)]);
                    }
                }
            }
            Purpose::Stylesheet(node) => {
                if let Ok(reply) = &result
                    && succeeded
                {
                    let css = String::from_utf8_lossy(&reply.body);
                    let mut loader = |target: &str| {
                        extra
                            .iter()
                            .find(|(url, _)| url == target)
                            .map(|(_, data)| data.clone())
                    };
                    self.host
                        .page
                        .borrow_mut()
                        .add_stylesheet(node, &css, &reply.url, &mut loader);
                }
                notify(node, succeeded);
            }
            Purpose::Picture(node) => {
                let from = result
                    .as_ref()
                    .map(|reply| reply.url.clone())
                    .unwrap_or_default();
                let ok = succeeded
                    && result.is_ok_and(|reply| {
                        self.host.page.borrow_mut().add_image(node, &reply.body)
                    });
                // Where a picture really came from decides whether scripts may read its pixels.
                let own = crate::policy::origin(&from) == crate::policy::origin(&self.host.url());
                let node_number = Value::Number(node.index() as f64);
                self.engine
                    .hook("pictured", &[node_number, Value::Bool(own)]);
                notify(node, ok);
            }
            Purpose::Script(node) => {
                let ok = match result {
                    Ok(reply) if succeeded => {
                        let source = String::from_utf8_lossy(&reply.body);
                        let outcome = self.engine.run(&url, &source);
                        if let Err(error) = &outcome {
                            self.host.log(format!("error: {error}"));
                        }
                        outcome.is_ok()
                    }
                    _ => false,
                };
                notify(node, ok);
            }
            Purpose::Style(address) => {
                let body = result.ok().filter(|_| succeeded).map(|reply| reply.body);
                self.host
                    .page
                    .borrow_mut()
                    .add_picture(&address, body.as_deref());
            }
        }
    }
}
