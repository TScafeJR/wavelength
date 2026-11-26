//! Pages inside pages: what `iframe` elements show. Each is a page of its own, with its own
//! scripts, that only exchanges messages with the one around it.

use std::sync::Arc;

use super::host::{self, Errand, Message, Purpose, Target};
use super::{Context, LivePage, Value};
use crate::dom::NodeId;
use crate::net::{self, Credentials, Reply, Request};
use crate::page::{Page, Viewport};
use crate::policy::{self, Mode};
use crate::url;
use crate::view::View;

/// Pages nested deeper than this are not loaded, nor more than this many in one page.
const MAX_DEPTH: usize = 6;
const MAX_FRAMES: usize = 50;

/// What an `iframe` element shows.
pub struct Frame {
    /// The element.
    pub node: NodeId,
    /// What its attributes ask for.
    wanted: String,
    /// The page, once it has been loaded.
    pub view: Option<View>,
    /// What was last drawn of it: its revision and its scroll position.
    drawn: (u64, f32),
    /// Whether the element has been told that it has loaded.
    told: bool,
}

/// What a `sandbox` attribute still allows.
#[derive(Debug, Clone, Copy)]
struct Limits {
    scripts: bool,
    same_origin: bool,
    leave: bool,
}

fn limits(sandbox: Option<&str>) -> Limits {
    let allows = |word: &str| {
        sandbox.is_none_or(|list| {
            list.split_ascii_whitespace()
                .any(|allowed| allowed.eq_ignore_ascii_case(word))
        })
    };
    Limits {
        scripts: allows("allow-scripts"),
        same_origin: allows("allow-same-origin"),
        leave: allows("allow-top-navigation") || allows("allow-top-navigation-by-user-activation"),
    }
}

/// Whether a reply lets itself be shown inside a page.
fn may_be_framed(reply: &Reply, around: &[String]) -> bool {
    let header = |name: &str| {
        reply
            .headers
            .iter()
            .find(|(known, _)| known.eq_ignore_ascii_case(name))
            .map(|(_, value)| value.to_ascii_lowercase())
    };
    let own = policy::origin(&reply.url);
    let same = around.iter().all(|page| policy::origin(page) == own);
    let policies = header("content-security-policy").unwrap_or_default();
    let ancestors = policies
        .split(';')
        .find_map(|rule| rule.trim().strip_prefix("frame-ancestors"));
    if let Some(allowed) = ancestors {
        let fits = |page: &String| {
            let origin = policy::origin(page).unwrap_or_default();
            allowed.split_ascii_whitespace().any(|source| match source {
                "*" => origin.starts_with("http"),
                "'self'" => Some(&origin) == own.as_ref(),
                "'none'" => false,
                "https:" | "http:" => origin.starts_with(source),
                source => {
                    let (scheme, host) = match source.split_once("://") {
                        Some((scheme, host)) => (Some(scheme), host),
                        None => (None, source),
                    };
                    let (known, name) = origin.split_once("://").unwrap_or_default();
                    let host = host.split('/').next().unwrap_or_default();
                    let named = match host.strip_prefix("*.") {
                        Some(rest) => name.ends_with(&format!(".{rest}")),
                        None => name == host,
                    };
                    named && scheme.is_none_or(|scheme| scheme == known)
                }
            })
        };
        return around.iter().all(fits);
    }
    match header("x-frame-options").as_deref().map(str::trim) {
        Some("deny") => false,
        Some("sameorigin") => same,
        _ => true,
    }
}

impl LivePage {
    /// The page in an `iframe` element.
    pub(crate) fn frame(&mut self, node: NodeId) -> Option<&mut View> {
        let mut frames = self.frames.iter_mut();
        frames.find(|frame| frame.node == node)?.view.as_mut()
    }

    /// The page in an `iframe` element, to look at.
    pub(crate) fn frame_ref(&self, node: NodeId) -> Option<&View> {
        let mut frames = self.frames.iter();
        frames.find(|frame| frame.node == node)?.view.as_ref()
    }

    /// The `iframe` element at a point in the viewport that shows a page, and where that point
    /// is in it.
    pub(crate) fn frame_at(&self, x: f32, y: f32) -> Option<(NodeId, (f32, f32))> {
        let node = self.pointed(x, y)?;
        let known = self
            .frames
            .iter()
            .any(|frame| frame.node == node && frame.view.is_some());
        known.then(|| (node, self.in_frame(node, x, y)))
    }

    /// Where a point in the viewport is in the page of an `iframe` element.
    pub(crate) fn in_frame(&self, node: NodeId, x: f32, y: f32) -> (f32, f32) {
        let scroll = self.scroll();
        match self.page().content_box(node, scroll) {
            Some(rect) => (x - rect.x, y + scroll - rect.y),
            None => (x, y),
        }
    }

    /// Loads, resizes, runs and drops frames as the page asks. Returns whether anything ran.
    pub(super) fn turn_frames(&mut self) -> bool {
        let revision = self.page().revision();
        if revision != self.framed {
            self.framed = revision;
            self.sync_frames();
        }
        let mut worked = false;
        for index in 0..self.frames.len() {
            let frame = &mut self.frames[index];
            let Some(view) = &mut frame.view else {
                continue;
            };
            worked |= view.turn();
            let drawn = (view.page().revision(), view.scroll());
            let (changed, node) = (drawn != frame.drawn, frame.node);
            frame.drawn = drawn;
            let newly = !frame.told && view.is_loaded();
            frame.told |= newly;
            let navigation = view.take_navigation();
            let messages = view.take_messages();
            let outward = view.take_outward();
            let errands = view.take_errands();
            if changed {
                self.host.page.borrow_mut().touch();
            }
            for errand in errands {
                // Other things are between the windows of pages that are not in others.
                if matches!(
                    errand,
                    Errand::Open(..) | Errand::Copy(_) | Errand::Save(..)
                ) {
                    self.host.ask(errand);
                }
            }
            if let Some(request) = outward {
                self.leave(request);
            }
            if let Some(request) = navigation {
                self.open_in_frame(node, request);
            }
            for message in messages {
                worked = true;
                self.pass_on(node, message);
            }
            if newly {
                self.notify_frame(node);
            }
        }
        // What this page sends to the pages in it.
        for message in self.host.take_messages(|to| matches!(to, Target::Frame(_))) {
            worked = true;
            if let Target::Frame(node) = message.to
                && let Some(view) = self.frame(node)
            {
                view.hear(&message);
            }
        }
        worked
    }

    /// Delivers what a frame sent, here or further up.
    fn pass_on(&mut self, from: NodeId, message: Message) {
        match message.to {
            Target::Top if self.host.is_framed() => self.host.send(message),
            _ => self.hear(&message, Some(from)),
        }
    }

    /// Gives a message to the page's scripts. `from` is the frame it is from, if it is not from
    /// the page around this one.
    pub(crate) fn hear(&mut self, message: &Message, from: Option<NodeId>) {
        let own = self.host.site().unwrap_or_else(|| "null".to_owned());
        let meant = match message.origin.as_str() {
            "*" => true,
            "/" => message.sender == own,
            origin => policy::origin(origin).is_some_and(|origin| origin == own),
        };
        if meant {
            let arguments = [
                Value::Text(message.data.clone()),
                Value::Text(message.sender.clone()),
                Value::Number(from.map_or(-1.0, |node| node.index() as f64)),
            ];
            self.engine.hook("message", &arguments);
        }
    }

    /// Opens an address in the place of the outermost page.
    pub(crate) fn leave(&self, request: Request) {
        if self.host.is_framed() {
            self.host.leave(request);
        } else {
            self.host.navigation.replace(Some(request));
        }
    }

    /// What the page wants opened in the place of those around it.
    pub(crate) fn take_outward(&self) -> Option<Request> {
        self.host.take_outward()
    }

    /// Whether the page is shown inside another.
    pub(crate) fn is_framed(&self) -> bool {
        self.host.is_framed()
    }

    /// What this page sent to the pages around it.
    pub(crate) fn take_messages(&mut self) -> Vec<Message> {
        self.host
            .take_messages(|to| matches!(to, Target::Parent | Target::Top))
    }

    fn notify_frame(&self, node: NodeId) {
        let arguments = [
            Value::Number(node.index() as f64),
            Value::Text("load".to_owned()),
        ];
        self.engine.hook("notify", &arguments);
    }

    /// Brings the frames up to date with the `iframe` elements of the page.
    fn sync_frames(&mut self) {
        let (wanted, removed): (Vec<(NodeId, String)>, Vec<NodeId>) = {
            let page = self.page();
            let doc = page.document();
            let mut wanted = Vec::new();
            for id in doc.flat_subtree(doc.root()) {
                let Some(element) = doc.element(id).filter(|e| e.name == "iframe") else {
                    continue;
                };
                let source = match element.attribute("srcdoc") {
                    Some(html) => format!("srcdoc:{html}"),
                    None => element.attribute("src").unwrap_or_default().to_owned(),
                };
                if wanted.len() < MAX_FRAMES {
                    wanted.push((id, source));
                }
            }
            let gone = |frame: &&Frame| !wanted.iter().any(|(id, _)| *id == frame.node);
            let removed = self.frames.iter().filter(gone).map(|frame| frame.node);
            let removed = removed.collect();
            (wanted, removed)
        };
        for node in removed {
            self.frames.retain(|frame| frame.node != node);
            self.host.page.borrow_mut().set_frame(node, None);
        }
        for (node, source) in wanted {
            match self.frames.iter_mut().find(|frame| frame.node == node) {
                Some(frame) if frame.wanted == source => {
                    let viewport = self.frame_viewport(node);
                    if let Some(view) = self.frame(node) {
                        view.resize(viewport);
                    }
                    continue;
                }
                Some(frame) => frame.wanted.clone_from(&source),
                None => self.frames.push(Frame {
                    node,
                    wanted: source.clone(),
                    view: None,
                    drawn: (u64::MAX, 0.0),
                    told: false,
                }),
            }
            self.load_frame(node, &source);
        }
    }

    fn frame_viewport(&self, node: NodeId) -> Viewport {
        let room = self.page().content_box(node, 0.0);
        Viewport {
            width: room.map_or(300, |rect| rect.width.round() as u32).max(1),
            height: room.map_or(150, |rect| rect.height.round() as u32).max(1),
        }
    }

    fn load_frame(&mut self, node: NodeId, source: &str) {
        let here = self.host.url();
        let base = self.page().base().unwrap_or_else(|| here.clone());
        if let Some(html) = source.strip_prefix("srcdoc:") {
            self.show_in_frame(node, html, &here);
            return;
        }
        let address = match source.trim() {
            "" | "about:blank" => None,
            source => url::resolve(&base, source),
        };
        match address {
            Some(address) if address.starts_with("data:") => {
                let html = url::data(&address).unwrap_or_default();
                let html = String::from_utf8_lossy(&html).into_owned();
                self.show_in_frame(node, &html, "about:blank");
            }
            Some(address) => self.open_in_frame(node, Request::get(&address)),
            None => self.show_in_frame(node, "", &here),
        }
    }

    /// Loads an address into a frame.
    pub(crate) fn open_in_frame(&mut self, node: NodeId, mut request: Request) {
        let around = self.host.around();
        // A page that shows itself would never end.
        let plain = |address: &str| address.split('#').next().unwrap_or_default().to_owned();
        let again = around
            .iter()
            .filter(|page| plain(page) == plain(&request.url))
            .count();
        let local = request.url.starts_with("file://") && around[0].starts_with("file://");
        let allowed = local || request.url.starts_with("http");
        if around.len() > MAX_DEPTH || again > 1 || !allowed {
            self.host
                .log(format!("{}: not loaded in a frame", request.url));
            return;
        }
        request.credentials = Credentials::Include;
        self.host
            .start(Purpose::Frame(node), request, Mode::Resource);
    }

    /// Shows what has arrived for a frame.
    pub(super) fn frame_arrived(&mut self, node: NodeId, result: Result<Reply, String>) {
        let around = self.host.around();
        match result {
            Ok(reply) if may_be_framed(&reply, &around) => {
                let kind = reply
                    .headers
                    .iter()
                    .find(|(name, _)| name.eq_ignore_ascii_case("content-type"));
                let text = String::from_utf8_lossy(&reply.body).into_owned();
                let kind = kind.map_or("", |(_, kind)| kind.as_str());
                let html = net::document(kind, &reply.url, &reply.body, text);
                let html = html.unwrap_or_else(|| NOT_SHOWN.to_owned());
                self.show_in_frame(node, &html, &reply.url);
            }
            Ok(reply) => {
                self.host
                    .log(format!("{}: refused to be shown in a frame", reply.url));
                self.show_in_frame(node, REFUSED, "about:blank");
            }
            Err(error) => {
                self.host.log(format!("frame failed: {error}"));
                self.show_in_frame(node, FAILED, "about:blank");
            }
        }
    }

    fn show_in_frame(&mut self, node: NodeId, html: &str, address: &str) {
        let sandbox = {
            let page = self.page();
            let element = page.document().element(node);
            element.and_then(|element| element.attribute("sandbox").map(str::to_owned))
        };
        let limits = limits(sandbox.as_deref());
        let viewport = self.frame_viewport(node);
        let mut context = self
            .host
            .context_within(address, limits.scripts, limits.same_origin);
        context.may_leave &= limits.leave;
        let wanted = Page::resource_urls(html, address, viewport);
        let wanted: Vec<String> = wanted
            .into_iter()
            .filter(|address| !address.starts_with("data:"))
            .collect();
        let replies = host::load_for(address, &wanted, Mode::Resource, &context.transport);
        let mut arrived: std::collections::HashMap<String, Vec<u8>> = wanted
            .into_iter()
            .zip(replies)
            .filter_map(|(address, reply)| {
                let reply = reply
                    .ok()
                    .filter(|reply| (200..300).contains(&reply.status))?;
                Some((address, reply.body))
            })
            .collect();
        let mut loader = |address: &str| arrived.remove(address);
        let mut page = Page::open(html, address, viewport, &mut loader);
        if self.page().shows_caret() {
            page.show_caret();
        }
        let live = match LivePage::start(page, context) {
            Ok(live) => live,
            Err(error) => {
                self.host.log(format!("frame failed: {error}"));
                return;
            }
        };
        let (own, top) = (self.host.number(), self.host.relative(-3));
        self.host.know(node.index() as i64, Some(live.number()));
        live.host.know(-2, Some(own));
        live.host.know(-3, Some(top.unwrap_or(own)));
        self.host
            .page
            .borrow_mut()
            .set_frame(node, Some(live.picture()));
        if let Some(frame) = self.frames.iter_mut().find(|frame| frame.node == node) {
            frame.view = Some(View::of(live));
            frame.drawn = (u64::MAX, 0.0);
            frame.told = false;
        }
    }
}

const REFUSED: &str = "<body style='font:13px/20px sans-serif;color:#555;padding:12px'>This page does not let itself be shown inside another.";
const NOT_SHOWN: &str = "<body style='font:13px/20px sans-serif;color:#555;padding:12px'>This file cannot be shown here.";
const FAILED: &str = "<body style='font:13px/20px sans-serif;color:#555;padding:12px'>This page could not be loaded.";

/// The same requests, without what would say who is asking.
pub(super) fn anonymous(context: &Context) -> super::Transport {
    let transport = Arc::clone(&context.transport);
    Arc::new(move |request| {
        let mut request = request.clone();
        request.credentials = Credentials::Omit;
        transport(&request)
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn replies_say_who_may_show_them() {
        let reply = |name: &str, value: &str| Reply {
            url: "https://a.test/x".to_owned(),
            headers: vec![(name.to_owned(), value.to_owned())],
            ..Reply::default()
        };
        let own = ["https://a.test/".to_owned()];
        let other = ["https://b.test/".to_owned(), "https://a.test/".to_owned()];
        let check = |name, value, around: &[String]| may_be_framed(&reply(name, value), around);
        assert!(check("x-other", "", &other));
        assert!(!check("X-Frame-Options", "DENY", &own));
        assert!(check("X-Frame-Options", "SAMEORIGIN", &own));
        assert!(!check("X-Frame-Options", "sameorigin", &other));
        let csp = "Content-Security-Policy";
        assert!(!check(csp, "default-src *; frame-ancestors 'none'", &own));
        assert!(check(csp, "frame-ancestors 'self' https://b.test", &other));
        assert!(!check(csp, "frame-ancestors https://*.b.test", &other));
        assert!(check(csp, "frame-ancestors b.test a.test", &other));
    }

    #[test]
    fn sandboxes_take_away_what_they_do_not_name() {
        assert!(limits(None).scripts && limits(None).same_origin);
        assert!(!limits(Some("")).scripts && !limits(Some("")).same_origin);
        assert!(limits(Some("allow-forms Allow-Scripts")).scripts);
    }
}
