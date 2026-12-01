//! Pages with their scripts running.
//!
//! [`LivePage`] wraps a [`Page`] together with a JavaScript context and an
//! event loop. The layers are kept apart so that the engine can be replaced:
//! `v8` runs JavaScript and knows nothing of pages, `host` offers native
//! operations and knows nothing of engines, and `web.js` builds the web
//! platform out of those operations.

mod frames;
mod host;
mod socket;
pub mod speech;
#[cfg(test)]
mod tests;
mod v8;
mod workers;

use std::cell::Ref;
use std::rc::Rc;
use std::time::{Duration, Instant};

pub(crate) use host::Message;

/// The screen and window pages are shown in, as the browser's window finds them: the screen's
/// size, the part of it windows may use, the window's place and outer size, and the device
/// pixels to a CSS pixel. All in points, from the top left of the screen.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Display {
    /// The whole screen.
    pub screen: (u32, u32),
    /// What windows may use of it: left, top, width and height.
    pub available: (i32, i32, u32, u32),
    /// The window, frame and all: left, top, width and height.
    pub window: (i32, i32, u32, u32),
    /// Device pixels to a CSS pixel.
    pub scale: u32,
}

static DISPLAY: std::sync::Mutex<Option<Display>> = std::sync::Mutex::new(None);

/// Says what screen and window pages are shown in.
pub fn set_display(display: Display) {
    let mut known = DISPLAY
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    *known = Some(display);
}

/// The screen and window pages are shown in, if a window has said.
pub fn display() -> Option<Display> {
    *DISPLAY
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}
pub use host::{Asker, Context, Errand, Host, Saving, Saying, Transport, Value};

use crate::dom::NodeId;
use crate::edit::{Edit, Selection};
use crate::engine::marking::TextPoint;
use crate::error::{Error, Result};
use crate::net::{self, Request};
use crate::page::{Page, Viewport};
use crate::policy::Mode;
use host::{Finished, News, Purpose};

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
    /// What the `iframe` elements show, and the revision of the page they were looked for in.
    frames: Vec<frames::Frame>,
    framed: u64,
}

impl Drop for LivePage {
    fn drop(&mut self) {
        // The engine may hold on to the rest of the page for longer.
        self.host.leave_off();
    }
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
        let page = Page::from_response(&response, viewport, Some(&context.profile))?;
        Self::start(page, context)
    }

    /// Starts the scripts of a page that has been loaded.
    pub fn start(mut page: Page, context: Context) -> Result<Self> {
        if !context.inert {
            page.drop_noscript();
        }
        let host = Rc::new(Host::new(page, context));
        let engine = v8::Engine::new(Rc::clone(&host));
        engine.install(PLATFORM).map_err(Error::Script)?;
        let live = Self {
            host,
            engine,
            last_frame: Instant::now(),
            loaded: false,
            pictured: u64::MAX,
            frames: Vec::new(),
            framed: u64::MAX,
        };
        if !live.host.is_inert() {
            live.run_document_scripts();
        }
        Ok(live)
    }

    /// Runs a worker's script, in the global scope the platform script made for it.
    pub(crate) fn run_worker(
        &self,
        url: &str,
        source: &str,
        module: bool,
    ) -> std::result::Result<(), String> {
        let ran = match module {
            true => self.engine.run_module(url, Some(source)),
            false => self.engine.run(url, source),
        };
        self.engine.report_rejections();
        ran
    }

    /// Gives a worker a message from its page.
    pub(crate) fn worker_message(&self, text: String) {
        self.engine.hook("workerMessage", &[Value::Text(text)]);
    }

    /// The page as it is now.
    pub fn page(&self) -> Ref<'_, Page> {
        // While someone is looking at it, it is up to date.
        if let Ok(mut page) = self.host.page.try_borrow_mut() {
            page.update();
        }
        self.host.page.borrow()
    }

    /// Changes the page from outside its scripts, such as moving focus.
    pub fn with_page<T>(&self, change: impl FnOnce(&mut Page) -> T) -> T {
        change(&mut self.host.page.borrow_mut())
    }

    /// Moves pictures on. Returns whether the page looks different.
    pub fn animate(&mut self) -> bool {
        let now = self.host.now();
        let changed = self.host.page.borrow_mut().animate(now);
        let mut within = false;
        for frame in &mut self.frames {
            if let Some(view) = &mut frame.view {
                within |= view.animate(now);
            }
        }
        if within {
            self.host.page.borrow_mut().touch();
        }
        changed | within
    }

    /// What draws the page inside another.
    fn picture(&self) -> Rc<dyn crate::engine::paint::Framed> {
        Rc::<Host>::clone(&self.host)
    }

    /// Whether the page and what it needs have arrived.
    pub fn is_loaded(&self) -> bool {
        self.loaded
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

    /// Scrolls the innermost box at a point of the viewport that scrolls by itself, as a mouse
    /// wheel does, and tells its scripts. Returns whether one did.
    pub fn scroll_inside(&mut self, x: f32, y: f32, delta: f32) -> bool {
        let scroll = self.scroll();
        let scrolled = self.with_page(|page| page.scroll_inside(x, y, scroll, delta));
        if let Some(node) = scrolled {
            self.engine
                .hook("elementScrolled", &[Value::Number(node.index() as f64)]);
        }
        scrolled.is_some()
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

    /// The console's lines after the first `seen` it was ever given, as far as they are still
    /// kept, and how many it was given in all.
    pub fn console_since(&self, seen: u64) -> (Vec<String>, u64) {
        let (console, all) = (self.host.console.borrow(), self.host.logged.get());
        let fresh = (all.saturating_sub(seen) as usize).min(console.len());
        let lines = console.iter().skip(console.len() - fresh).cloned();
        (lines.collect(), all)
    }

    /// Names an element `$0` for scripts run from the console, or nothing.
    pub fn inspect(&mut self, node: Option<NodeId>) {
        let number = node.map_or(-1.0, |node| node.index() as f64);
        self.engine.hook("inspect", &[Value::Number(number)]);
    }

    /// What the page wants of the browser.
    pub fn take_errands(&self) -> Vec<host::Errand> {
        self.host.take_errands()
    }

    /// The number of the page, which no other page of the session has.
    pub fn number(&self) -> u64 {
        self.host.number()
    }

    /// Gives the page a message from a window it opened, or from the one that opened it.
    pub fn told(&mut self, from: Option<u32>, saying: &host::Saying) {
        let own = self.host.site().unwrap_or_else(|| "null".to_owned());
        let meant = match saying.origin.as_str() {
            "*" => true,
            "/" => saying.sender == own,
            origin => crate::policy::origin(origin).is_some_and(|origin| origin == own),
        };
        if meant {
            let arguments = [
                Value::Text(saying.data.clone()),
                Value::Text(saying.sender.clone()),
                Value::Number(from.map_or(-1.0, f64::from)),
            ];
            self.engine.hook("told", &arguments);
        }
    }

    /// Tells the page of a window it opened, or of the one that opened it: what they are and
    /// whether they are still there.
    pub fn know_window(&self, number: Option<u32>, page: Option<u64>) {
        let relation = number.map_or(-1, |number| -1000 - i64::from(number));
        self.host.know(relation, page);
    }

    /// Tells the page that a window it opened has closed.
    pub fn window_closed(&mut self, number: u32) {
        let number = Value::Number(f64::from(number));
        self.engine.hook("windowClosed", &[number]);
    }

    /// Gives the page the text it asked for from the clipboard, or refuses it.
    pub fn pasted(&mut self, number: u32, text: Option<String>) {
        let text = text.map_or(Value::Null, Value::Text);
        let number = Value::Number(f64::from(number));
        self.engine.hook("pasted", &[number, text]);
    }

    /// Asks the page what is copied in the place of the selected text: `None` leaves it at that,
    /// and an empty text copies nothing.
    pub fn copying(&mut self, cut: bool) -> Option<String> {
        self.host.speech.note_click();
        match self.engine.hook("copying", &[Value::Bool(cut)]) {
            Some(Value::Text(text)) => Some(text),
            _ => None,
        }
    }

    /// Tells the page that text is about to be pasted. Returns whether it still is to be.
    pub fn pasting(&mut self, text: &str) -> bool {
        self.host.speech.note_click();
        let text = Value::Text(text.to_owned());
        self.engine.hook("pasting", &[text]) != Some(Value::Bool(false))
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

    fn pointed(&self, x: f32, y: f32) -> Option<NodeId> {
        self.page().hit_test_at(x, y, self.scroll())
    }

    fn mouse(&mut self, hook: &str, target: Option<NodeId>, x: f32, y: f32, rest: &[f64]) -> bool {
        let mut arguments = vec![
            Value::Number(target.map_or(-1.0, |target| target.index() as f64)),
            Value::Number(f64::from(x)),
            Value::Number(f64::from(y)),
        ];
        arguments.extend(rest.iter().copied().map(Value::Number));
        self.engine.hook(hook, &arguments) != Some(Value::Bool(false))
    }

    /// Sends a mouse click at a point in the viewport. Returns whether the
    /// browser should still act on it, for example by following a link.
    pub fn click(&mut self, x: f32, y: f32) -> bool {
        self.host.speech.note_click();
        let target = self.pointed(x, y);
        target.is_none() || self.mouse("click", target, x, y, &[])
    }

    /// Moves the mouse to a point in the viewport, or off the page. `down` says whether its
    /// button is held.
    pub fn move_mouse(&mut self, place: Option<(f32, f32)>, down: bool) {
        let target = place.and_then(|(x, y)| self.pointed(x, y));
        let (x, y) = place.unwrap_or((-1.0, -1.0));
        self.mouse("moved", target, x, y, &[f64::from(u8::from(down))]);
    }

    /// Presses the mouse button. Returns whether the browser should still act on it.
    pub fn press(&mut self, x: f32, y: f32, clicks: u32, shift: bool) -> bool {
        self.host.speech.note_click();
        let target = self.pointed(x, y);
        let rest = [f64::from(clicks), f64::from(u8::from(shift))];
        self.mouse("press", target, x, y, &rest)
    }

    /// Lets go of the mouse button. Returns whether the browser should still act on a click.
    pub fn release(&mut self, x: f32, y: f32, clicks: u32) -> bool {
        self.host.speech.note_click();
        let target = self.pointed(x, y);
        self.mouse("release", target, x, y, &[f64::from(clicks)])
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
        self.key_with(key, 0)
    }

    /// Like [`LivePage::key`], with others held down: 1 for Shift, 2 for Control, 4 for Alt and 8
    /// for Command, added up.
    pub fn key_with(&mut self, key: &str, held: u8) -> bool {
        self.host.speech.note_click();
        let arguments = [Value::Text(key.to_owned()), Value::Number(held.into())];
        self.engine.hook("key", &arguments) != Some(Value::Bool(false))
    }

    /// Does an edit in a form field as if it had been made by typing.
    pub fn edit(&mut self, field: NodeId, edit: &Edit) {
        let (text, selection, goal) = self.page().edited(field, edit);
        let Some(kind) = edit.input_type() else {
            self.host
                .page
                .borrow_mut()
                .move_cursor(field, selection, goal);
            self.engine.hook("selected", &[]);
            return;
        };
        if text == self.page().value(field) {
            return;
        }
        self.host
            .page
            .borrow_mut()
            .remember(field, edit, &text, selection);
        let units = |offset: usize| text[..offset].encode_utf16().count() as f64;
        let data = match edit {
            Edit::Insert(data) => Value::Text(data.clone()),
            _ => Value::Null,
        };
        let arguments = [
            Value::Number(field.index() as f64),
            Value::Text(text.clone()),
            Value::Text(kind.to_owned()),
            data,
            Value::Number(units(selection.anchor)),
            Value::Number(units(selection.head)),
        ];
        self.engine.hook("typed", &arguments);
    }

    /// The site that waits for someone to say whether it may listen, and the site being
    /// listened for.
    pub fn listening(&self) -> (Option<String>, Option<String>) {
        let site = |wanted: bool| self.host.site().filter(|_| wanted);
        let speech = &self.host.speech;
        (site(speech.is_asking()), site(speech.is_listening()))
    }

    /// Says whether the page may listen.
    pub fn let_listen(&mut self, allowed: bool) {
        self.host.let_listen(allowed);
    }

    /// Stops listening at once, as when the page is no longer seen.
    pub fn hush(&mut self) {
        self.host.speech.hush();
    }

    /// Stops listening.
    pub fn stop_listening(&mut self) {
        self.host.speech.stop(None);
    }

    /// Moves keyboard focus to an element, or away from all of them.
    pub fn focus(&mut self, node: Option<NodeId>) {
        let id = node.map_or(-1.0, |node| node.index() as f64);
        self.engine.hook("moveFocus", &[Value::Number(id)]);
    }

    /// Selects text of the page, or nothing.
    pub fn mark(&mut self, range: Option<(TextPoint, TextPoint)>) {
        self.host.page.borrow_mut().mark(range);
        self.engine.hook("selected", &[]);
    }

    /// Whether the page lets text be selected from a node on.
    pub fn may_select(&mut self, node: NodeId) -> bool {
        let id = Value::Number(node.index() as f64);
        self.engine.hook("selectStart", &[id]) != Some(Value::Bool(false))
    }

    /// Selects text in a form field.
    pub fn select_text(&mut self, field: NodeId, selection: Selection) {
        self.host.page.borrow_mut().select_text(field, selection);
        self.engine.hook("selected", &[]);
    }

    /// Says what the pointer is over and what is being pressed. Returns whether anything looks
    /// different.
    pub fn show_pointer(&mut self, over: Option<NodeId>, pressed: Option<NodeId>) -> bool {
        let mut page = self.host.page.borrow_mut();
        page.hover(over) | page.activate(pressed)
    }

    /// Replaces the text of a form field as if it had been typed.
    pub fn type_text(&mut self, field: NodeId, text: &str) {
        let arguments = [
            Value::Number(field.index() as f64),
            Value::Text(text.to_owned()),
            Value::Text("insertText".to_owned()),
            Value::Null,
            Value::Number(-1.0),
        ];
        self.engine.hook("typed", &arguments);
    }

    /// Runs whatever is due now. Returns whether anything ran.
    pub fn turn(&mut self) -> bool {
        let mut worked = false;
        while let Ok(news) = self.host.receiver.try_recv() {
            match news {
                News::Finished(finished) => self.deliver(finished),
                News::Part(id, part) if self.host.is_fetching(id) => {
                    let id = Value::Number(f64::from(id));
                    self.engine.hook("fetchPart", &[id, Value::Bytes(part)]);
                }
                News::End(id, result) if self.host.is_fetching(id) => {
                    self.host.end_fetch(id);
                    if let Err(error) = &result {
                        self.host.log(format!("request broke off: {error}"));
                    }
                    let id = Value::Number(f64::from(id));
                    let fine = Value::Bool(result.is_ok());
                    self.engine.hook("fetchEnd", &[id, fine]);
                }
                News::Part(..) | News::End(..) => {}
            }
            worked = true;
        }
        while let Ok((id, event)) = self.host.socket_receiver.try_recv() {
            self.deliver_socket(id, event);
            worked = true;
        }
        while let Ok((id, line)) = self.host.speech.receiver.try_recv() {
            if line == "end" {
                self.host.speech.ended(id);
            }
            let mut arguments = vec![Value::Number(f64::from(id))];
            arguments.extend(line.split('\t').map(|part| Value::Text(part.to_owned())));
            self.engine.hook("heard", &arguments);
            worked = true;
        }
        for name in self.host.asked_to_close() {
            self.engine.hook("idbAsked", &[Value::Text(name)]);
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
        for (node, line) in self.host.turn_media() {
            let node = Value::Number(node.index() as f64);
            self.engine.hook("mediaNews", &[node, Value::Text(line)]);
            worked = true;
        }
        for (id, news) in self.host.workers.news() {
            let (kind, text) = match news {
                workers::FromWorker::Message(text) => ("message", text),
                workers::FromWorker::Error(text) => ("error", text),
            };
            let (id, kind) = (Value::Number(f64::from(id)), Value::Text(kind.to_owned()));
            self.engine
                .hook("workerNews", &[id, kind, Value::Text(text)]);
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
        worked |= self.turn_frames();
        self.engine.report_rejections();
        self.finish_loading();
        let revision = self.page().revision();
        if revision != self.pictured {
            self.pictured = revision;
            self.host.load_style_pictures();
            self.host.load_fonts();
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
            if changed || self.is_busy() || importing || !self.loaded {
                last_change = Instant::now();
            } else if last_change.elapsed() >= QUIET {
                break;
            }
            std::thread::sleep(Duration::from_millis(2));
        }
    }

    /// Whether something is being loaded, here or in a frame.
    pub(crate) fn is_busy(&self) -> bool {
        let mut views = self.frames.iter().filter_map(|frame| frame.view.as_ref());
        self.host.in_flight.get() > 0
            || self.host.media_loading()
            || views.any(|view| view.is_busy())
    }

    fn run_document_scripts(&self) {
        struct Script {
            node: NodeId,
            kind: &'static str,
            deferred: bool,
            src: Option<String>,
            text: String,
        }
        let address = self.host.url();
        let base = self.host.page.borrow().base().unwrap_or(address);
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
        let Finished {
            purpose,
            url,
            result,
        } = finished;
        if !matches!(purpose, Purpose::Fetch(_)) {
            let left = self.host.in_flight.get().saturating_sub(1);
            self.host.in_flight.set(left);
        }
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
            Purpose::Fetch(id) if !self.host.is_fetching(id) => {}
            Purpose::Fetch(number) => {
                let id = Value::Number(f64::from(number));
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
                            ],
                        );
                    }
                    Err(error) => {
                        self.host.end_fetch(number);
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
                    self.host
                        .page
                        .borrow_mut()
                        .add_stylesheet(node, &css, &reply.url);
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
            Purpose::Frame(node) => self.frame_arrived(node, result),
            Purpose::Font => {
                let body = result.ok().filter(|_| succeeded).map(|reply| reply.body);
                let mut page = self.host.page.borrow_mut();
                page.add_fonts(vec![(url, body)]);
            }
            Purpose::Import => {
                let reply = result.ok().filter(|_| succeeded);
                let (css, base) = reply.map_or_else(
                    || (String::new(), url.clone()),
                    |reply| (String::from_utf8_lossy(&reply.body).into_owned(), reply.url),
                );
                self.host.page.borrow_mut().add_import(&url, &css, &base);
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
