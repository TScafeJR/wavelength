//! What a tab of the browser window shows: a page, with its scripts running when
//! the build includes a JavaScript engine.

#![cfg_attr(not(feature = "window"), allow(dead_code))]

use std::cell::{Ref, RefCell};
use std::sync::Arc;

use crate::dom::NodeId;
use crate::edit::{self, Edit, Selection};
use crate::engine::marking::TextPoint;
use crate::engine::style::Pointer;
use crate::net::Request;
use crate::page::{Page, Viewport};
use crate::profile::{Profile, TabStorage};
#[cfg(feature = "js")]
use crate::script::{Context, Errand, LivePage, Message, speech};

/// What a click on a page asks the browser to do.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Outcome {
    /// Nothing more.
    Handled,
    /// Follow a link.
    Link(String),
    /// Follow a link in a new tab.
    Window(String),
    /// Send a form.
    Form(Request),
}

/// What following a link comes to, by the frame it is to be opened in.
fn follow(link: String, target: Option<&str>) -> Outcome {
    match target {
        None | Some("" | "_self" | "_top" | "_parent") => Outcome::Link(link),
        Some(_) => Outcome::Window(link),
    }
}

/// A page in a tab.
pub struct View {
    kind: Kind,
    scroll: f32,
    /// What the mouse button was pressed on.
    pressed: Option<NodeId>,
    /// Where selecting text with the mouse started.
    dragging: Option<Drag>,
    /// The frame that has focus, the one the mouse was pressed in and the one it is over.
    #[cfg(feature = "js")]
    inner: Inner,
}

/// What is selected by moving the mouse with its button held.
#[derive(Debug, Clone, Copy)]
enum Drag {
    /// Text in a field, from a place in it.
    Field(NodeId, usize),
    /// Text of the page, from a place in it.
    Page(TextPoint),
}

/// Frames of a page that take part in what people do.
#[cfg(feature = "js")]
#[derive(Debug, Clone, Copy, Default)]
struct Inner {
    focused: Option<NodeId>,
    pressed: Option<NodeId>,
    hovered: Option<NodeId>,
}

enum Kind {
    Still(Box<RefCell<Page>>),
    #[cfg(feature = "js")]
    Live(Box<LivePage>),
}

impl View {
    /// Shows a page without running its scripts.
    pub fn still(page: Page) -> Self {
        Self {
            kind: Kind::Still(Box::new(RefCell::new(page))),
            scroll: 0.0,
            pressed: None,
            dragging: None,
            #[cfg(feature = "js")]
            inner: Inner::default(),
        }
    }

    /// Shows a page and starts its scripts, if the build can run them. `opened` says whether
    /// another page opened the window it is in.
    #[cfg(feature = "js")]
    pub fn live(
        page: Page,
        profile: &Arc<Profile>,
        tab: &Arc<TabStorage>,
        opened: bool,
    ) -> crate::error::Result<Self> {
        let mut context = Context::in_tab(Arc::clone(profile), Arc::clone(tab));
        context.opened = opened;
        #[cfg(feature = "window")]
        {
            context.asker = crate::dialogs::asker();
        }
        context.listener = speech::listener();
        Ok(Self {
            kind: Kind::Live(Box::new(LivePage::start(page, context)?)),
            scroll: 0.0,
            pressed: None,
            dragging: None,
            #[cfg(feature = "js")]
            inner: Inner::default(),
        })
    }

    /// Shows a page and starts its scripts, if the build can run them.
    #[cfg(not(feature = "js"))]
    pub fn live(
        page: Page,
        profile: &Arc<Profile>,
        tab: &Arc<TabStorage>,
        opened: bool,
    ) -> crate::error::Result<Self> {
        let _ = (profile, tab, opened);
        Ok(Self::still(page))
    }

    /// Shows a page whose scripts have been started.
    #[cfg(feature = "js")]
    pub fn of(live: LivePage) -> Self {
        Self {
            kind: Kind::Live(Box::new(live)),
            scroll: 0.0,
            pressed: None,
            dragging: None,
            inner: Inner::default(),
        }
    }

    /// The view of the frame that has focus.
    #[cfg(feature = "js")]
    fn focused_frame(&mut self) -> Option<&mut Self> {
        let node = self.inner.focused?;
        match &mut self.kind {
            Kind::Live(live) => live.frame(node),
            Kind::Still(_) => None,
        }
    }

    /// The view of the frame that has focus.
    #[cfg(not(feature = "js"))]
    fn focused_frame(&mut self) -> Option<&mut Self> {
        None
    }

    /// The view of the frame that has focus, to look at.
    fn focused_frame_ref(&self) -> Option<&Self> {
        match &self.kind {
            Kind::Still(_) => None,
            #[cfg(feature = "js")]
            Kind::Live(live) => live.frame_ref(self.inner.focused?),
        }
    }

    /// Whether something is being loaded.
    #[cfg(feature = "js")]
    pub fn is_busy(&self) -> bool {
        match &self.kind {
            Kind::Still(_) => false,
            Kind::Live(live) => live.is_busy(),
        }
    }

    /// What the page wants of the browser.
    #[cfg(feature = "js")]
    pub fn take_errands(&mut self) -> Vec<Errand> {
        match &self.kind {
            Kind::Still(_) => Vec::new(),
            Kind::Live(live) => live.take_errands(),
        }
    }

    /// The number of the page, if it runs scripts.
    #[cfg(feature = "js")]
    pub fn number(&self) -> Option<u64> {
        match &self.kind {
            Kind::Still(_) => None,
            Kind::Live(live) => Some(live.number()),
        }
    }

    /// The page with its scripts.
    #[cfg(feature = "js")]
    pub fn live_page(&mut self) -> Option<&mut LivePage> {
        match &mut self.kind {
            Kind::Still(_) => None,
            Kind::Live(live) => Some(live),
        }
    }

    /// The text to copy or cut, and whether the page has seen to it itself.
    pub fn copy(&mut self, cut: bool) -> (Option<String>, bool) {
        if let Some(view) = self.focused_frame() {
            return view.copy(cut);
        }
        let selected = self.selected_text();
        match &mut self.kind {
            Kind::Still(_) => {
                let _ = cut;
                (selected, false)
            }
            #[cfg(feature = "js")]
            Kind::Live(live) => match live.copying(cut) {
                Some(text) => (Some(text).filter(|text| !text.is_empty()), true),
                None => (selected, false),
            },
        }
    }

    /// Whether text that is pasted still goes into the focused field.
    pub fn pasting(&mut self, text: &str) -> bool {
        if let Some(view) = self.focused_frame() {
            return view.pasting(text);
        }
        match &mut self.kind {
            Kind::Still(_) => {
                let _ = text;
                true
            }
            #[cfg(feature = "js")]
            Kind::Live(live) => live.pasting(text),
        }
    }

    /// Whether the page and what it needs have arrived.
    #[cfg(feature = "js")]
    pub fn is_loaded(&self) -> bool {
        match &self.kind {
            Kind::Still(_) => true,
            Kind::Live(live) => live.is_loaded() && !live.is_busy(),
        }
    }

    /// What the page sent to those around it.
    #[cfg(feature = "js")]
    pub fn take_messages(&mut self) -> Vec<Message> {
        match &mut self.kind {
            Kind::Still(_) => Vec::new(),
            Kind::Live(live) => live.take_messages(),
        }
    }

    /// What the page wants opened in the place of those around it.
    #[cfg(feature = "js")]
    pub fn take_outward(&mut self) -> Option<Request> {
        match &self.kind {
            Kind::Still(_) => None,
            Kind::Live(live) => live.take_outward(),
        }
    }

    /// Gives the page a message from the one around it.
    #[cfg(feature = "js")]
    pub fn hear(&mut self, message: &Message) {
        if let Kind::Live(live) = &mut self.kind {
            live.hear(message, None);
        }
    }

    /// The frame of the page at a point in the viewport, and where that is in it.
    #[cfg(feature = "js")]
    fn frame_at(&self, x: f32, y: f32) -> Option<(NodeId, (f32, f32))> {
        match &self.kind {
            Kind::Still(_) => None,
            Kind::Live(live) => live.frame_at(x, y),
        }
    }

    /// Does what a frame asked for after a click.
    #[cfg(feature = "js")]
    fn carry_out(&mut self, node: NodeId, outcome: Outcome) {
        let request = match outcome {
            Outcome::Handled => return,
            Outcome::Link(address) | Outcome::Window(address) => Request::get(&address),
            Outcome::Form(request) => request,
        };
        if let Kind::Live(live) = &mut self.kind {
            live.open_in_frame(node, request);
        }
    }

    /// Scrolls what is at a point, if that is a frame that can be. Returns whether it was.
    pub fn scroll_at(&mut self, x: f32, y: f32, delta: f32) -> bool {
        #[cfg(feature = "js")]
        if let Some((node, (fx, fy))) = self.frame_at(x, y)
            && let Kind::Live(live) = &mut self.kind
            && let Some(view) = live.frame(node)
        {
            if view.scroll_at(fx, fy, delta) {
                return true;
            }
            let (height, own) = (view.page().content_height(), view.page().viewport().height);
            let end = (height - own as f32).max(0.0);
            let target = (view.scroll() + delta).clamp(0.0, end).round();
            let moved = target != view.scroll();
            view.set_scroll(target);
            return moved;
        }
        // A box of the page that scrolls by itself goes first, as the page does in it.
        let scroll = self.scroll();
        match &mut self.kind {
            Kind::Still(page) => page.get_mut().scroll_inside(x, y, scroll, delta).is_some(),
            #[cfg(feature = "js")]
            Kind::Live(live) => live.scroll_inside(x, y, delta),
        }
    }

    /// The page as it is now.
    pub fn page(&self) -> Ref<'_, Page> {
        match &self.kind {
            Kind::Still(page) => page.borrow(),
            #[cfg(feature = "js")]
            Kind::Live(live) => live.page(),
        }
    }

    /// How far the page is scrolled down.
    pub fn scroll(&self) -> f32 {
        match &self.kind {
            Kind::Still(_) => self.scroll,
            #[cfg(feature = "js")]
            Kind::Live(live) => live.scroll(),
        }
    }

    /// Scrolls the page.
    pub fn set_scroll(&mut self, y: f32) {
        match &mut self.kind {
            Kind::Still(_) => self.scroll = y,
            #[cfg(feature = "js")]
            Kind::Live(live) => live.set_scroll(y),
        }
    }

    /// Lays the page out for a new viewport.
    pub fn resize(&mut self, viewport: Viewport) {
        match &mut self.kind {
            Kind::Still(page) => page.get_mut().resize(viewport),
            #[cfg(feature = "js")]
            Kind::Live(live) => live.resize(viewport),
        }
    }

    /// The page, where no scripts run on it.
    #[cfg(feature = "window")]
    pub fn still_page(&mut self) -> Option<&mut Page> {
        match &mut self.kind {
            Kind::Still(page) => Some(page.get_mut()),
            #[cfg(feature = "js")]
            Kind::Live(_) => None,
        }
    }

    /// Moves pictures on. `now` is in milliseconds. Returns whether the page looks different.
    pub fn animate(&mut self, now: f64) -> bool {
        match &mut self.kind {
            Kind::Still(page) => page.get_mut().animate(now),
            #[cfg(feature = "js")]
            Kind::Live(live) => live.animate(),
        }
    }

    /// Runs whatever the page's scripts have waiting. Returns whether anything ran.
    pub fn turn(&mut self) -> bool {
        match &mut self.kind {
            Kind::Still(_) => false,
            #[cfg(feature = "js")]
            Kind::Live(live) => live.turn(),
        }
    }

    /// Lets the page's scripts run until it stops changing, or `limit` has passed.
    pub fn settle(&mut self, limit: std::time::Duration) {
        match &mut self.kind {
            Kind::Still(_) => {
                let _ = limit;
            }
            #[cfg(feature = "js")]
            Kind::Live(live) => live.settle(limit),
        }
    }

    /// Where a script or a form asked to go, if anywhere, once.
    pub fn take_navigation(&mut self) -> Option<Request> {
        match &mut self.kind {
            Kind::Still(_) => None,
            #[cfg(feature = "js")]
            Kind::Live(live) => live.take_navigation(),
        }
    }

    /// Moves through the history entries the page added itself. Returns whether there was one.
    pub fn travel(&mut self, delta: i32) -> bool {
        match &mut self.kind {
            Kind::Still(_) => {
                let _ = delta;
                false
            }
            #[cfg(feature = "js")]
            Kind::Live(live) => live.travel(delta),
        }
    }

    /// Whether the page added a history entry in that direction itself.
    pub fn can_travel(&mut self, delta: i32) -> bool {
        match &mut self.kind {
            Kind::Still(_) => {
                let _ = delta;
                false
            }
            #[cfg(feature = "js")]
            Kind::Live(live) => live.can_travel(delta),
        }
    }

    /// Takes keyboard focus away from the page.
    pub fn blur(&mut self) {
        if let Some(view) = self.focused_frame() {
            view.blur();
        }
        #[cfg(feature = "js")]
        {
            self.inner.focused = None;
        }
        match &mut self.kind {
            Kind::Still(page) => page.get_mut().focus(None),
            #[cfg(feature = "js")]
            Kind::Live(live) => live.blur(),
        }
    }

    fn pointed(&self, place: Option<(f32, f32)>) -> Option<NodeId> {
        let (x, y) = place?;
        self.page().hit_test_at(x, y, self.scroll())
    }

    /// Moves the mouse to a point in the viewport, or off the page. Returns the shape the
    /// pointer gets, and whether anything looks different.
    pub fn move_mouse(&mut self, place: Option<(f32, f32)>) -> (Pointer, bool) {
        #[cfg(feature = "js")]
        {
            let frame = place.and_then(|(x, y)| self.frame_at(x, y));
            let left = self
                .inner
                .hovered
                .filter(|node| Some(*node) != frame.map(|f| f.0));
            self.inner.hovered = frame.map(|frame| frame.0);
            if let Kind::Live(live) = &mut self.kind {
                live.move_mouse(place, self.pressed.is_some());
                if let Some(view) = left.and_then(|node| live.frame(node)) {
                    view.move_mouse(None);
                }
                if let Some((node, inside)) = frame
                    && let Some(view) = live.frame(node)
                {
                    let (pointer, changed) = view.move_mouse(Some(inside));
                    return (pointer, self.look(place).1 | changed);
                }
            }
        }
        self.look(place)
    }

    /// Brings what is hovered up to date, as when the page has moved under the mouse.
    pub fn look(&mut self, place: Option<(f32, f32)>) -> (Pointer, bool) {
        let inside = self.look_inside(place);
        let over = self.pointed(place);
        let pressed = self.pressed;
        let changed = match &mut self.kind {
            Kind::Still(page) => {
                let page = page.get_mut();
                page.hover(over) | page.activate(pressed)
            }
            #[cfg(feature = "js")]
            Kind::Live(live) => live.show_pointer(over, pressed),
        };
        let own = || over.map_or(Pointer::Arrow, |over| self.page().pointer(over));
        match inside {
            Some((pointer, within)) => (pointer, changed | within),
            None => (own(), changed),
        }
    }

    fn look_inside(&mut self, place: Option<(f32, f32)>) -> Option<(Pointer, bool)> {
        #[cfg(feature = "js")]
        if let Some((node, inside)) = place.and_then(|(x, y)| self.frame_at(x, y))
            && let Kind::Live(live) = &mut self.kind
        {
            return Some(live.frame(node)?.look(Some(inside)));
        }
        let _ = place;
        None
    }

    /// Presses the mouse button at a point in the viewport.
    pub fn press(&mut self, x: f32, y: f32, clicks: u32, shift: bool) {
        #[cfg(feature = "js")]
        {
            let frame = self.frame_at(x, y);
            self.inner.pressed = frame.map(|frame| frame.0);
            let now = self.inner.pressed;
            let before = std::mem::replace(&mut self.inner.focused, now);
            if let Kind::Live(live) = &mut self.kind {
                if before != now
                    && let Some(view) = before.and_then(|node| live.frame(node))
                {
                    view.blur();
                }
                if let Some((node, (fx, fy))) = frame {
                    live.focus(Some(node));
                    live.mark(None);
                    if let Some(view) = live.frame(node) {
                        view.press(fx, fy, clicks, shift);
                    }
                    return;
                }
            }
        }
        let over = self.pointed(Some((x, y)));
        self.pressed = over;
        let before = self.page().focused();
        // What a click focuses shows no ring, so this is known before the page hears of it.
        self.set_by_keyboard(false);
        let proceed = match &mut self.kind {
            Kind::Still(page) => {
                let page = page.get_mut();
                let control = page.control_at_point(x, y, self.scroll);
                page.focus(control.filter(|&control| page.is_text_field(control)));
                true
            }
            #[cfg(feature = "js")]
            Kind::Live(live) => live.press(x, y, clicks, shift),
        };
        self.dragging = None;
        if !proceed {
            return;
        }
        let field = self.focused_text().filter(|(field, _)| {
            let page = self.page();
            over.is_some_and(|over| page.contains(*field, over))
        });
        let Some((field, text)) = field else {
            self.press_text(over, (x, y), clicks, shift);
            return;
        };
        self.mark(None);
        let offset = self.page().text_offset_at(field, x, y, self.scroll());
        let kept = self.page().selection(field);
        let selection = match clicks {
            _ if shift && before == Some(field) => Selection {
                anchor: kept.anchor,
                head: offset,
            },
            2 => {
                let (anchor, head) = edit::word_at(&text, offset);
                Selection { anchor, head }
            }
            3.. => Selection::all(&text),
            _ => Selection::at(offset),
        };
        self.dragging = (clicks < 2).then_some(Drag::Field(field, selection.anchor));
        self.select_text(field, selection);
    }

    /// Starts selecting text of the page.
    fn press_text(&mut self, over: Option<NodeId>, (x, y): (f32, f32), clicks: u32, shift: bool) {
        let selectable = over.is_some_and(|over| {
            let page = self.page();
            page.style(over).selectable && page.control_of(over).is_none()
        });
        let point = match selectable && over.is_some_and(|over| self.may_select(over)) {
            true => self.page().text_point_at(x, y, self.scroll()),
            false => None,
        };
        let Some(point) = point else {
            self.mark(None);
            return;
        };
        let kept = self.page().marked();
        let range = match (clicks, kept) {
            (1, Some((from, _))) if shift => (from, point),
            (..=1, _) => (point, point),
            _ => self.page().widen(point, clicks > 2),
        };
        self.dragging = (clicks < 2).then_some(Drag::Page(range.0));
        self.mark(Some(range));
    }

    fn may_select(&mut self, node: NodeId) -> bool {
        match &mut self.kind {
            Kind::Still(_) => {
                let _ = node;
                true
            }
            #[cfg(feature = "js")]
            Kind::Live(live) => live.may_select(node),
        }
    }

    fn mark(&mut self, range: Option<(TextPoint, TextPoint)>) {
        if self.page().marked() == range {
            return;
        }
        match &mut self.kind {
            Kind::Still(page) => page.get_mut().mark(range),
            #[cfg(feature = "js")]
            Kind::Live(live) => live.mark(range),
        }
    }

    fn set_by_keyboard(&mut self, keyboard: bool) {
        match &mut self.kind {
            Kind::Still(page) => page.get_mut().set_by_keyboard(keyboard),
            #[cfg(feature = "js")]
            Kind::Live(live) => live.with_page(|page| page.set_by_keyboard(keyboard)),
        }
    }

    /// The site that waits for someone to say whether it may listen, and the site being
    /// listened for.
    pub fn listening(&self) -> (Option<String>, Option<String>) {
        match &self.kind {
            Kind::Still(_) => (None, None),
            #[cfg(feature = "js")]
            Kind::Live(live) => live.listening(),
        }
    }

    /// Says whether the page may listen.
    pub fn let_listen(&mut self, allowed: bool) {
        match &mut self.kind {
            Kind::Still(_) => {
                let _ = allowed;
            }
            #[cfg(feature = "js")]
            Kind::Live(live) => live.let_listen(allowed),
        }
    }

    /// Stops listening at once, as when the page is no longer seen.
    pub fn hush(&mut self) {
        match &mut self.kind {
            Kind::Still(_) => {}
            #[cfg(feature = "js")]
            Kind::Live(live) => live.hush(),
        }
    }

    /// Stops listening.
    pub fn stop_listening(&mut self) {
        match &mut self.kind {
            Kind::Still(_) => {}
            #[cfg(feature = "js")]
            Kind::Live(live) => live.stop_listening(),
        }
    }

    /// Selects all of the page's text.
    pub fn mark_all(&mut self) {
        if let Some(view) = self.focused_frame() {
            view.mark_all();
            return;
        }
        match &mut self.kind {
            Kind::Still(page) => page.get_mut().mark_all(),
            #[cfg(feature = "js")]
            Kind::Live(live) => live.with_page(Page::mark_all),
        }
    }

    /// Moves focus to the next element that takes it, or to the one before. Returns whether
    /// there was one.
    pub fn tab(&mut self, backwards: bool) -> bool {
        if let Some(view) = self.focused_frame() {
            if view.tab(backwards) {
                return true;
            }
            view.blur();
        }
        #[cfg(feature = "js")]
        {
            self.inner.focused = None;
        }
        self.set_by_keyboard(true);
        let next = self.page().next_stop(backwards);
        match &mut self.kind {
            Kind::Still(page) => page.get_mut().focus(next),
            #[cfg(feature = "js")]
            Kind::Live(live) => live.focus(next),
        }
        // Into a frame, to the first thing in it.
        #[cfg(feature = "js")]
        if let Some(node) = next
            && let Kind::Live(live) = &mut self.kind
            && let Some(view) = live.frame(node)
        {
            if view.tab(backwards) {
                self.inner.focused = Some(node);
                return true;
            }
            return self.tab(backwards);
        }
        // What is in a field is selected, ready to be replaced.
        let field = self
            .focused_text()
            .filter(|(field, _)| Some(*field) == next);
        if let Some((field, text)) = field.filter(|_| !self.is_multiline()) {
            self.select_text(field, Selection::all(&text));
        }
        let Some(rect) = next.and_then(|next| self.page().bounds_at(next, self.scroll())) else {
            return next.is_some();
        };
        // It is brought into view, with a little room around it.
        const ROOM: f32 = 24.0;
        let (scroll, height) = (self.scroll(), self.page().viewport().height as f32);
        let (top, bottom) = (rect.y - ROOM, rect.y + rect.height + ROOM);
        let end = (self.page().content_height() - height).max(0.0);
        if top < scroll || bottom > scroll + height {
            let target = if top < scroll { top } else { bottom - height };
            self.set_scroll(target.clamp(0.0, end).round());
        }
        true
    }

    /// Does what Enter or the space bar does to the focused element, where scripts do not.
    pub fn activate(&mut self, key: &str) -> Option<Outcome> {
        let page = match &mut self.kind {
            Kind::Still(page) => page.get_mut(),
            #[cfg(feature = "js")]
            Kind::Live(_) => return None,
        };
        let focused = page.focused()?;
        if page.is_text_field(focused) {
            return None;
        }
        let name = page.document().element(focused)?.name.clone();
        let link = page.link_of(focused).filter(|_| name == "a");
        match (key, link) {
            ("Enter", Some(link)) => Some(Outcome::Link(link)),
            _ if name == "a" => None,
            _ if page.press(focused) => Some(Outcome::Handled),
            _ => Some(
                page.submission(focused)
                    .map_or(Outcome::Handled, Outcome::Form),
            ),
        }
    }

    /// Moves the mouse with its button held, which selects text. Returns whether it did.
    pub fn drag(&mut self, x: f32, y: f32) -> bool {
        #[cfg(feature = "js")]
        if let Some(node) = self.inner.pressed
            && let Kind::Live(live) = &mut self.kind
        {
            let (fx, fy) = live.in_frame(node, x, y);
            return live.frame(node).is_some_and(|view| view.drag(fx, fy));
        }
        match self.dragging {
            Some(Drag::Field(field, anchor)) => {
                let head = self.page().text_offset_at(field, x, y, self.scroll());
                let selection = Selection { anchor, head };
                if self.page().selection(field) == selection {
                    return false;
                }
                self.select_text(field, selection);
                true
            }
            Some(Drag::Page(from)) => {
                let Some(to) = self.page().text_point_at(x, y, self.scroll()) else {
                    return false;
                };
                let changed = self.page().marked() != Some((from, to));
                self.mark(Some((from, to)));
                changed
            }
            None => false,
        }
    }

    /// Whether text is being selected with the mouse.
    pub fn is_selecting(&self) -> bool {
        #[cfg(feature = "js")]
        if self.inner.pressed.is_some() {
            return false;
        }
        self.dragging.is_some()
    }

    /// Lets go of the mouse button, which clicks on what is there if it was pressed there too.
    pub fn release(&mut self, x: f32, y: f32, clicks: u32) -> Outcome {
        #[cfg(feature = "js")]
        if let Some(node) = self.inner.pressed.take()
            && let Kind::Live(live) = &mut self.kind
        {
            let (fx, fy) = live.in_frame(node, x, y);
            if let Some(view) = live.frame(node) {
                let outcome = view.release(fx, fy, clicks);
                if matches!(outcome, Outcome::Window(_)) {
                    return outcome;
                }
                self.carry_out(node, outcome);
            }
            return Outcome::Handled;
        }
        let over = self.pointed(Some((x, y)));
        let pressed = self.pressed.take();
        // Selecting text is no click on what it is in.
        let selecting = matches!(self.dragging.take(), Some(Drag::Page(_)));
        let dragged = selecting && self.page().has_marked();
        let same = match (over, pressed) {
            (Some(over), Some(pressed)) => {
                let page = self.page();
                page.contains(over, pressed) || page.contains(pressed, over) || {
                    page.link_of(over).is_some() && page.link_of(over) == page.link_of(pressed)
                        || page.control_of(over).is_some()
                            && page.control_of(over) == page.control_of(pressed)
                }
            }
            _ => false,
        };
        match &mut self.kind {
            Kind::Still(page) => {
                let _ = clicks;
                let page = page.get_mut();
                let Some(over) = over.filter(|_| same && !dragged) else {
                    return Outcome::Handled;
                };
                let control = page.control_of(over);
                if control.is_some_and(|control| page.press(control)) {
                    return Outcome::Handled;
                }
                match control {
                    Some(control) if page.is_text_field(control) => Outcome::Handled,
                    Some(control) => page
                        .submission(control)
                        .map_or(Outcome::Handled, Outcome::Form),
                    None => {
                        let target = page.link_target(over);
                        page.link_of(over)
                            .map_or(Outcome::Handled, |link| follow(link, target.as_deref()))
                    }
                }
            }
            #[cfg(feature = "js")]
            Kind::Live(live) => {
                // The link is looked up first: handlers may take it away.
                let link = over
                    .filter(|_| same)
                    .and_then(|over| live.page().link_of(over));
                let target = over.and_then(|over| live.page().link_target(over));
                let proceed = live.release(x, y, clicks);
                if let Some(link) = link.as_ref().filter(|_| proceed)
                    && live.is_framed()
                    && matches!(target.as_deref(), Some("_top" | "_parent"))
                {
                    live.leave(Request::get(link));
                    return Outcome::Handled;
                }
                link.filter(|_| proceed)
                    .map_or(Outcome::Handled, |link| follow(link, target.as_deref()))
            }
        }
    }

    /// Presses a key while others are held down. Returns whether the browser should still act
    /// on it.
    pub fn key(&mut self, key: &str, held: u8) -> bool {
        if let Some(view) = self.focused_frame() {
            return view.key(key, held);
        }
        match &mut self.kind {
            Kind::Still(_) => {
                let _ = (key, held);
                true
            }
            #[cfg(feature = "js")]
            Kind::Live(live) => live.key_with(key, held),
        }
    }

    /// Does an edit in the focused field, if there is one, as typing does.
    pub fn edit(&mut self, edit: &Edit) {
        if let Some(view) = self.focused_frame() {
            view.edit(edit);
            return;
        }
        let Some((field, _)) = self.focused_text() else {
            return;
        };
        match &mut self.kind {
            Kind::Still(page) => {
                let page = page.get_mut();
                let (text, selection, goal) = page.edited(field, edit);
                page.remember(field, edit, &text, selection);
                page.set_value(field, text);
                page.move_cursor(field, selection, goal);
            }
            #[cfg(feature = "js")]
            Kind::Live(live) => live.edit(field, edit),
        }
    }

    /// The selected text, of the page or of the focused field.
    pub fn selected_text(&self) -> Option<String> {
        if let Some(view) = self.focused_frame_ref() {
            return view.selected_text();
        }
        let page = self.page();
        if page.has_marked() {
            return Some(page.marked_text());
        }
        drop(page);
        let (field, text) = self.focused_text()?;
        let page = self.page();
        let (start, end) = page.selection(field).range();
        let open = !page.is_secret(field);
        (open && start < end).then(|| text[start..end].to_owned())
    }

    fn select_text(&mut self, field: NodeId, selection: Selection) {
        match &mut self.kind {
            Kind::Still(page) => page.get_mut().select_text(field, selection),
            #[cfg(feature = "js")]
            Kind::Live(live) => live.select_text(field, selection),
        }
    }

    fn focused_text(&self) -> Option<(NodeId, String)> {
        let page = self.page();
        let field = page.focused().filter(|&field| page.is_text_field(field))?;
        Some((field, page.value(field)))
    }

    /// The text field that has focus, if one does.
    pub fn is_typing(&self) -> bool {
        if let Some(view) = self.focused_frame_ref() {
            return view.is_typing();
        }
        self.focused_text().is_some()
    }

    /// What pressing Enter in the focused field sends, where scripts do not decide that.
    pub fn submit(&self) -> Option<Request> {
        match &self.kind {
            Kind::Still(page) => {
                let page = page.borrow();
                page.focused().and_then(|field| page.submission(field))
            }
            #[cfg(feature = "js")]
            Kind::Live(_) => None,
        }
    }

    /// Whether the focused field holds more than one line.
    pub fn is_multiline(&self) -> bool {
        if let Some(view) = self.focused_frame_ref() {
            return view.is_multiline();
        }
        let page = self.page();
        page.focused()
            .and_then(|field| page.document().element(field))
            .is_some_and(|element| element.name == "textarea")
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::edit::Step;

    const FORM: &str = "<style>body{margin:0;font:16px/20px Arial} a:hover{color:red} p{margin:0}
        #f{display:block;box-sizing:border-box;width:200px;height:30px;padding:4px;border:1px solid}
        #f:focus{background:#ff0} textarea{display:block;width:100px;height:60px;padding:0;border:0;
        font:16px/20px Arial}</style>
        <input id=f value='hello world'><textarea id=t>one two three four</textarea>
        <p><a href='/there'>a link here</a><p style='cursor:grab'>text";

    fn viewport() -> Viewport {
        Viewport {
            width: 400,
            height: 300,
        }
    }

    fn still() -> View {
        View::still(Page::load(FORM, viewport()))
    }

    fn views() -> Vec<View> {
        let mut views = vec![still()];
        if cfg!(feature = "js") {
            let page = Page::load(FORM, viewport());
            views.extend(View::live(page, &Arc::default(), &Arc::default(), false).ok());
        }
        views
    }

    fn node(view: &View, selector: &str) -> NodeId {
        view.page().select(selector).unwrap_or_default()[0]
    }

    fn click(view: &mut View, x: f32, y: f32, clicks: u32) -> Outcome {
        view.move_mouse(Some((x, y)));
        view.press(x, y, clicks, false);
        view.release(x, y, clicks)
    }

    fn range(view: &View, selector: &str) -> (usize, usize) {
        view.page().selection(node(view, selector)).range()
    }

    #[test]
    fn clicking_places_the_cursor_and_typing_goes_there() {
        for mut view in views() {
            assert_eq!(click(&mut view, 190.0, 15.0, 1), Outcome::Handled);
            assert_eq!(range(&view, "#f"), (11, 11));
            click(&mut view, 6.0, 15.0, 1);
            assert_eq!(range(&view, "#f"), (0, 0));
            view.edit(&Edit::Move(Step::Word, true, false));
            view.edit(&Edit::Insert("!".to_owned()));
            let field = node(&view, "#f");
            assert_eq!(view.page().value(field), "hello! world");
            assert_eq!(range(&view, "#f"), (6, 6));
            view.edit(&Edit::Delete(Step::Character, false));
            view.edit(&Edit::Delete(Step::Character, true));
            assert_eq!(view.page().value(field), "helloworld");
            assert_eq!(range(&view, "#f"), (5, 5));
        }
    }

    #[test]
    fn dragging_and_clicking_twice_select() {
        for mut view in views() {
            view.press(6.0, 15.0, 1, false);
            assert!(view.drag(300.0, 15.0));
            view.release(300.0, 15.0, 1);
            assert_eq!(view.selected_text().as_deref(), Some("hello world"));
            click(&mut view, 15.0, 15.0, 2);
            assert_eq!(view.selected_text().as_deref(), Some("hello"));
            view.edit(&Edit::Insert("bye".to_owned()));
            assert_eq!(view.page().value(node(&view, "#f")), "bye world");
            click(&mut view, 15.0, 15.0, 3);
            assert_eq!(view.selected_text().as_deref(), Some("bye world"));
        }
    }

    #[test]
    fn up_and_down_keep_to_a_column() {
        for mut view in views() {
            // The lines are "one two three " and "four".
            click(&mut view, 99.0, 35.0, 1);
            let end = range(&view, "#t").0;
            assert_eq!(end, 13);
            view.edit(&Edit::MoveLine(true, false));
            assert_eq!(range(&view, "#t").0, 18);
            view.edit(&Edit::MoveLine(false, false));
            assert_eq!(range(&view, "#t").0, end);
            view.edit(&Edit::Move(Step::Line, false, false));
            assert_eq!(range(&view, "#t").0, 0);
            view.edit(&Edit::Insert("\n".to_owned()));
            view.edit(&Edit::MoveLine(false, false));
            assert_eq!(range(&view, "#t").0, 0);
        }
    }

    #[test]
    fn long_text_scrolls_with_the_cursor() {
        for mut view in views() {
            click(&mut view, 100.0, 15.0, 1);
            view.edit(&Edit::Insert("word ".repeat(40)));
            let field = node(&view, "#f");
            let scroll = view.page().field_scroll(field).0;
            assert!(scroll > 500.0);
            view.edit(&Edit::Move(Step::Character, false, false));
            assert_eq!(view.page().field_scroll(field).0, scroll);
            view.edit(&Edit::Move(Step::Text, false, false));
            assert_eq!(view.page().field_scroll(field).0, 0.0);
        }
    }

    #[test]
    fn the_pointer_hovers() {
        for mut view in views() {
            let color = |view: &View| view.page().style(node(view, "a")).color.r;
            assert_eq!(view.move_mouse(Some((10.0, 10.0))).0, Pointer::Text);
            assert_eq!(color(&view), 0.0);
            assert_eq!(view.move_mouse(Some((10.0, 100.0))), (Pointer::Hand, true));
            assert_eq!(color(&view), 1.0);
            assert_eq!(view.move_mouse(Some((12.0, 100.0))), (Pointer::Hand, false));
            assert_eq!(view.move_mouse(Some((10.0, 120.0))).0, Pointer::Grab);
            assert_eq!(color(&view), 0.0);
            assert_eq!(view.move_mouse(Some((10.0, 250.0))).0, Pointer::Arrow);
            assert_eq!(view.move_mouse(None).0, Pointer::Arrow);
        }
    }

    #[test]
    fn links_are_followed_where_the_press_and_the_release_agree() {
        for mut view in views() {
            let there = Outcome::Link("/there".to_owned());
            assert_eq!(click(&mut view, 10.0, 100.0, 1), there);
            view.press(10.0, 100.0, 1, false);
            assert_eq!(view.release(10.0, 250.0, 1), Outcome::Handled);
        }
    }

    #[test]
    fn focus_shows() {
        for mut view in views() {
            let back = |view: &View| view.page().style(node(view, "#f")).background_color;
            let before = back(&view);
            click(&mut view, 10.0, 15.0, 1);
            assert_ne!(back(&view), before);
            click(&mut view, 10.0, 250.0, 1);
            assert_eq!(back(&view), before);
            assert!(!view.is_typing());
        }
    }

    #[test]
    fn changes_to_a_field_can_be_taken_back() {
        for mut view in views() {
            click(&mut view, 190.0, 15.0, 1);
            view.edit(&Edit::Insert("!".to_owned()));
            view.edit(&Edit::Insert("?".to_owned()));
            view.edit(&Edit::Undo);
            assert_eq!(view.page().value(node(&view, "#f")), "hello world");
            assert_eq!(range(&view, "#f"), (11, 11));
            view.edit(&Edit::Redo);
            assert_eq!(view.page().value(node(&view, "#f")), "hello world!?");
        }
    }

    #[test]
    fn tab_goes_through_what_takes_focus() {
        let page = || {
            let mut loader = |_: &str| None;
            Page::open(FORM, "https://a.test/", viewport(), &mut loader)
        };
        let mut views = vec![View::still(page())];
        if cfg!(feature = "js") {
            views.extend(View::live(page(), &Arc::default(), &Arc::default(), false).ok());
        }
        for mut view in views {
            let mut seen = Vec::new();
            for _ in 0..4 {
                let more = view.tab(false);
                let focused = view.page().focused();
                let name =
                    focused.and_then(|id| Some(view.page().document().element(id)?.name.clone()));
                seen.push((more, name.unwrap_or_default()));
            }
            let want = [
                (true, "input"),
                (true, "textarea"),
                (true, "a"),
                (false, ""),
            ];
            assert_eq!(seen, want.map(|(more, name)| (more, name.to_owned())));
            assert!(view.tab(true));
            let link = node(&view, "a");
            assert_eq!(view.page().focused(), Some(link));
            assert_eq!(view.page().style(link).outline_width, 1.0);
            let at_enter = match view.activate("Enter") {
                Some(outcome) => outcome == Outcome::Link("https://a.test/there".to_owned()),
                None => {
                    !view.key("Enter", 0)
                        && view
                            .take_navigation()
                            .is_some_and(|to| to.url.ends_with("/there"))
                }
            };
            assert!(at_enter);
            view.tab(true);
            view.tab(true);
            assert_eq!(view.selected_text().as_deref(), Some("hello world"));
        }
    }

    #[test]
    fn text_of_the_page_can_be_selected() {
        let html = "<style>body{margin:0;font:16px/20px Arial}p{margin:0}</style>
            <p id=a>One  two\n <b>three</b> four<p id=b>Second line<br>Third line
            <p style='user-select:none'>Never";
        let page = Page::load(html, viewport());
        let mut views = vec![View::still(page.clone())];
        if cfg!(feature = "js") {
            views.extend(View::live(page, &Arc::default(), &Arc::default(), false).ok());
        }
        for mut view in views {
            view.press(1.0, 10.0, 1, false);
            assert!(view.drag(390.0, 10.0));
            view.release(390.0, 10.0, 1);
            assert_eq!(view.selected_text().as_deref(), Some("One two three four"));
            view.press(1.0, 10.0, 1, true);
            assert_eq!(view.selected_text(), None);
            view.press(390.0, 50.0, 1, true);
            view.release(390.0, 50.0, 1);
            let all = "One two three four\n\nSecond line\nThird line";
            assert_eq!(view.selected_text().as_deref(), Some(all));
            click(&mut view, 70.0, 10.0, 2);
            assert_eq!(view.selected_text().as_deref(), Some("three"));
            click(&mut view, 10.0, 30.0, 3);
            let block = "Second line\nThird line";
            assert_eq!(view.selected_text().as_deref(), Some(block));
            click(&mut view, 5.0, 70.0, 2);
            assert_eq!(view.selected_text(), None);
            view.mark_all();
            assert_eq!(view.selected_text().as_deref(), Some(all));
            assert_eq!(view.move_mouse(Some((5.0, 10.0))).0, Pointer::Text);
            assert_eq!(view.move_mouse(Some((5.0, 70.0))).0, Pointer::Arrow);
        }
    }

    #[cfg(feature = "js")]
    #[test]
    fn scripts_see_the_mouse_and_the_selection() {
        let html = "<body style='margin:0'><div id=a style='height:50px'></div>
            <input id=f value=abc><script>log = [];
            for (const n of ['mouseenter', 'mouseleave', 'mousedown', 'mouseup', 'click', 'dblclick'])
              a.addEventListener(n, () => log.push(n));
            f.addEventListener('beforeinput', (e) => e.data === 'x' && e.preventDefault());
            f.addEventListener('input', (e) => log.push(e.inputType + f.selectionStart));
            f.addEventListener('keydown', (e) => log.push(e.key + e.shiftKey));
            </script>";
        let page = Page::load(html, viewport());
        let context = Context::new();
        let Ok(mut live) = LivePage::start(page, context) else {
            panic!("the page did not start");
        };
        live.move_mouse(Some((10.0, 10.0)), false);
        live.move_mouse(Some((20.0, 10.0)), false);
        live.press(20.0, 10.0, 2, false);
        live.release(20.0, 10.0, 2);
        live.move_mouse(Some((20.0, 200.0)), false);
        let log = live.evaluate("log.splice(0).join(' ')");
        let expected = "mouseenter mousedown mouseup click dblclick mouseleave";
        assert_eq!(log.as_deref(), Ok(expected));
        let field = live.page().select("#f").unwrap_or_default()[0];
        assert!(
            live.evaluate("f.focus(); f.setSelectionRange(1, 2)")
                .is_ok()
        );
        for text in ["x", "y"] {
            live.edit(field, &Edit::Insert(text.to_owned()));
        }
        assert!(live.key_with("ArrowLeft", 1));
        let range = "const r = document.createTextNode('some text'); a.append(r);
            getSelection().setBaseAndExtent(r, 5, r, 9); getSelection() + getSelection().anchorOffset";
        assert_eq!(live.evaluate(range).as_deref(), Ok("text5"));
        let log = live.evaluate("log.join(' ') + ' ' + f.value + f.selectionEnd");
        assert_eq!(log.as_deref(), Ok("insertText2 ArrowLefttrue ayc2"));
    }
}
