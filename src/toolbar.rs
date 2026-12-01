//! The browser's own interface: the tabs and the toolbar above the page. It is
//! a small HTML document, laid out, drawn and hit-tested by the engine.

use crate::dom::NodeId;
use crate::edit::Selection;
use crate::error::{Error, Result};
use crate::image::Image;
use crate::page::{Page, Viewport};
use crate::pages::{self, FONT, STYLE, Signal};
use crate::session::escape;

/// The height of the interface above the page, in CSS pixels.
pub const HEIGHT: u32 = 92;
/// How much higher it is with the bookmarks bar.
pub const BAR: u32 = 32;
/// How far the page is set in from the other sides of the window.
pub const INSET: u32 = 8;
/// The radius of the page's corners.
pub const RADIUS: f32 = 10.0;

const MAX_TAB: f32 = 216.0;
const MIN_TAB: f32 = 48.0;
/// Tabs narrower than this are drawn tighter.
const SMALL_TAB: f32 = 110.0;

/// The wave that moves in the address bar while a page loads, drawn by `tools/wave.py`.
const WAVE: &[u8] = include_bytes!("../assets/wave.webp");

/// The address the wave is given at, as the address bar's style names it.
pub(crate) fn wave_url() -> &'static str {
    static URL: std::sync::OnceLock<String> = std::sync::OnceLock::new();
    URL.get_or_init(|| format!("data:image/webp;base64,{}", crate::mcp::base64(WAVE)))
}

const TOOLBAR_STYLE: &str = "
html { background: var(--ground); }
.wave { flex: none; width: 22px; height: 14px; background: no-repeat center / 22px 14px; }
body { overflow: hidden; }
.tabs { display: flex; align-items: center; height: 44px; padding: 6px 8px 0; }
.tab { position: relative; flex: none; display: flex; align-items: center; height: 32px; border-radius: 6px; padding: 0 6px 0 12px;
  font-size: 13px; line-height: 20px; color: var(--muted); }
.tab.hover { background: var(--active); }
.tab.on { color: var(--text); font-weight: 500; background: none; }
.small .tab { padding: 0 4px 0 8px; }
.small .tab .label { text-overflow: clip; }
.small .tab .signal { left: 8px; }
.tab .label { flex: 1; min-width: 0; white-space: nowrap; overflow: hidden; text-overflow: ellipsis; }
.tab .icon { flex: none; width: 16px; height: 16px; margin-right: 8px; }
.small .tab .icon { margin-right: 6px; }
.tab .signal { position: absolute; left: 12px; bottom: -4px; }
.close { flex: none; width: 20px; height: 20px; margin-left: 6px; padding: 4px; border-radius: 4px; color: var(--muted); display: none; }
.on .close, .tab.hover .close { display: block; }
.close.hover { background: var(--press); color: var(--text); }
.tool { flex: none; width: 32px; height: 32px; padding: 8px; border-radius: 6px; color: var(--text); }
.tool.hover { background: var(--active); }
.tool.press { background: var(--press); }
.tool.disabled { background: none; color: var(--control); }
.tool.on { background: var(--active); }
.tool { position: relative; }
.count { position: absolute; top: 2px; right: 1px; min-width: 14px; height: 14px; padding: 0 3px; border-radius: 7px; background: var(--accent); color: var(--surface); font: 600 9.5px/14px 'IBM Plex Sans', system-ui, sans-serif; text-align: center; }
.new { margin-left: 4px; color: var(--muted); }
.bar { display: flex; align-items: center; height: 48px; padding: 0 8px; }
.side { flex: none; width: 108px; display: flex; gap: 4px; }
.end { justify-content: flex-end; }
.middle { flex: 1; min-width: 0; display: flex; justify-content: center; padding: 0 8px; }
.address { width: 100%; max-width: 720px; height: 34px; display: flex; align-items: center; gap: 8px; padding: 0 11px;
  border: 1px solid var(--border); border-radius: 8px; background: var(--surface); }
.address.hover { border-color: var(--control); }
.address.editing { border: 2px solid var(--accent); padding: 0 10px; }
.kind { color: var(--muted); }
.warn { font-size: 12px; color: var(--w3); white-space: nowrap; }
.text { flex: 1; min-width: 0; white-space: nowrap; overflow: hidden; text-overflow: ellipsis; color: var(--faint); }
.text b { font-weight: 400; color: var(--text); }
input.text { appearance: none; outline: none; height: 28px; padding: 0; border: 0; background: none; font: inherit; color: var(--text);
  caret-color: var(--accent); }
input.text::placeholder { color: var(--muted); }
.star { flex: none; width: 24px; height: 24px; padding: 4px; margin: 0 -5px 0 0; border-radius: 4px; color: var(--muted); }
.star.hover { background: var(--active); color: var(--text); }
.star.on { color: var(--w3); }
.marks { display: flex; align-items: center; height: 32px; padding: 0 8px 4px; gap: 2px; font-size: 12.5px; line-height: 18px; color: var(--muted); }
.kept { flex: 1; min-width: 0; height: 28px; display: flex; flex-wrap: wrap; gap: 0 2px; overflow: hidden; }
.mark { flex: none; max-width: 176px; height: 28px; display: flex; align-items: center; gap: 7px; padding: 0 9px; border-radius: 6px; }
.mark span { min-width: 0; white-space: nowrap; overflow: hidden; text-overflow: ellipsis; }
.mark.hover { background: var(--active); color: var(--text); }
@media (max-width: 640px) { .end { width: 68px; } .took { display: none; } .middle { padding: 0 4px; } }
.took { flex: none; font-size: 12px; color: var(--muted); font-variant-numeric: tabular-nums; }
";

/// A part of the interface that can be pressed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Action {
    /// Switches to a tab.
    Tab(usize),
    /// Closes a tab.
    Close(usize),
    /// Opens a tab.
    NewTab,
    /// Goes back.
    Back,
    /// Goes forward.
    Forward,
    /// Loads the page again.
    Reload,
    /// Edits the address.
    Address,
    /// Opens the history.
    History,
    /// Keeps the page, or no longer keeps it.
    Star,
    /// Opens a page that is kept.
    Mark(usize),
    /// Opens the list of pages that are kept.
    Marks,
    /// Shows or hides Atlas beside the page.
    Atlas,
}

impl Action {
    fn parse(text: &str) -> Option<Self> {
        let (name, index) = text.split_once(':').unwrap_or((text, ""));
        Some(match name {
            "tab" => Self::Tab(index.parse().ok()?),
            "close" => Self::Close(index.parse().ok()?),
            "new" => Self::NewTab,
            "back" => Self::Back,
            "forward" => Self::Forward,
            "reload" => Self::Reload,
            "address" => Self::Address,
            "history" => Self::History,
            "star" => Self::Star,
            "mark" => Self::Mark(index.parse().ok()?),
            "marks" => Self::Marks,
            "atlas" => Self::Atlas,
            _ => return None,
        })
    }
}

/// A tab as it is shown.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Tab {
    /// Its title.
    pub title: String,
    /// How its page arrived.
    pub signal: Signal,
    /// The icon its site names itself by, once it has arrived.
    pub icon: Option<std::rc::Rc<Image>>,
}

/// A page on the bookmarks bar.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Mark {
    /// What it is called.
    pub title: String,
    /// How it arrived the last time.
    pub signal: Signal,
}

/// Everything the interface shows.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct State {
    /// The width of the window.
    pub width: u32,
    /// The tabs, in order.
    pub tabs: Vec<Tab>,
    /// The tab being shown.
    pub active: usize,
    /// The text of the address bar.
    pub address: String,
    /// Whether the address is being typed.
    pub editing: bool,
    /// What is selected of it then.
    pub selection: Selection,
    /// Whether there is a page to go back to.
    pub can_go_back: bool,
    /// Whether there is a page to go forward to.
    pub can_go_forward: bool,
    /// Whether the page is kept, if it is one that can be.
    pub star: Option<bool>,
    /// The pages on the bookmarks bar, if it is shown.
    pub marks: Option<Vec<Mark>>,
    /// Whether Atlas is shown beside the page, and how much it knows of the page.
    pub atlas: (bool, usize),
    /// What the mouse is over.
    pub hover: Option<Action>,
    /// Whether the mouse button is held down there.
    pub pressed: bool,
}

/// The interface, drawn when what it shows changes.
pub struct Toolbar {
    page: Page,
    state: Option<State>,
    drawn: Option<(u32, Image)>,
    /// Whether the picture is out of date, and only where the address is.
    stale: Option<Stale>,
}

/// How much of the picture of the interface is out of date.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Stale {
    /// Only the row the address is in.
    Address,
    /// All of it.
    All,
}

/// The height of the interface, with or without the bookmarks bar.
pub fn height(bar: bool) -> u32 {
    if bar { HEIGHT + BAR } else { HEIGHT }
}

impl Toolbar {
    /// An interface with nothing in it yet.
    pub fn new(dark: bool) -> Self {
        let class = if dark { "dark" } else { "light" };
        let html = format!(
            "<!doctype html><html class={class}><style>{STYLE}{TOOLBAR_STYLE}.wave {{ background-image: url({}) }}</style><body></body>",
            wave_url()
        );
        let viewport = Viewport {
            width: 1,
            height: HEIGHT,
        };
        let mut loader = |url: &str| (url == pages::FONT_URL).then(|| FONT.to_vec());
        Self {
            page: Page::open(&html, "wavelength://window", viewport, &mut loader),
            state: None,
            drawn: None,
            stale: None,
        }
    }

    /// Shows a new state. Returns whether anything changed.
    pub fn show(&mut self, state: State) -> Result<bool> {
        if self.state.as_ref() == Some(&state) {
            return Ok(false);
        }
        // While an address is typed, only its field changes.
        let kept = self
            .state
            .take()
            .filter(|before| before.editing && state.editing);
        let same = kept.as_ref().is_some_and(|before| {
            State {
                address: state.address.clone(),
                selection: state.selection,
                ..before.clone()
            } == state
        });
        let scroll = kept
            .and_then(|_| self.field())
            .map(|field| self.page.field_scroll(field));
        if !same {
            self.page.resize(Viewport {
                width: state.width.max(1),
                height: height(state.marks.is_some()),
            });
            let body = body(&state);
            let node = self.page.select("body")?.first().copied();
            let node = node.ok_or_else(|| Error::Window("the interface has no body".to_owned()))?;
            self.page.mutate(|doc| doc.set_inner_html(node, &body));
            // The wave moves only while a page loads, and is read again for the next time.
            match body.contains("class=wave") {
                true => self.page.take_pictures(&mut |_| None),
                false => self.page.forget_picture(wave_url()),
            }
        }
        let field = self.field();
        self.page.focus(field);
        if let Some(field) = field {
            self.page.show_caret();
            self.page.set_value(field, state.address.clone());
            self.page
                .set_field_scroll(field, scroll.unwrap_or_default());
            self.page.select_text(field, state.selection);
        }
        self.state = Some(state);
        // While an address is typed, the rest of the picture stays as it is.
        self.stale = match (same, self.stale) {
            (true, None | Some(Stale::Address)) => Some(Stale::Address),
            _ => Some(Stale::All),
        };
        Ok(true)
    }

    /// Lets the cursor blink. Returns whether the interface looks different.
    pub fn animate(&mut self, now: f64) -> bool {
        let changed = self.page.animate(now);
        if changed {
            // Only the cursor in the address blinks.
            self.stale.get_or_insert(Stale::Address);
        }
        changed
    }

    /// The field an address is typed into, while one is.
    fn field(&self) -> Option<NodeId> {
        self.page.select("input").ok()?.first().copied()
    }

    /// Where the address bar is: its left side, and its width.
    pub fn address_place(&self) -> Option<(f32, f32)> {
        let bar = self.page.select(".address").ok()?.first().copied()?;
        let rect = self.page.bounds(bar)?;
        Some((rect.x, rect.width))
    }

    /// The place in the address being typed that is nearest to a point.
    pub fn address_offset(&self, x: f32, y: f32) -> Option<usize> {
        Some(self.page.text_offset_at(self.field()?, x, y, 0.0))
    }

    /// The interface as a picture, with `scale` pixels to a CSS pixel.
    pub fn image(&mut self, scale: u32) -> &Image {
        let current = matches!(&self.drawn, Some((drawn, _)) if *drawn == scale);
        if !current || self.stale == Some(Stale::All) {
            self.drawn = None;
        }
        let stale = self.stale.take();
        // The row of the address is painted alone when nothing else changed, which is what
        // happens with every letter that is typed.
        let row = self.page.select(".bar").ok();
        let row = row.and_then(|rows| self.page.bounds(*rows.first()?));
        match (&mut self.drawn, stale, row) {
            (Some((_, image)), Some(Stale::Address), Some(row)) => {
                let (top, bottom) = (row.y.floor().max(0.0), (row.y + row.height).ceil());
                let band = self.page.render_band(top, (bottom - top) as u32, scale);
                let rows = band.height() as usize;
                image.copy_rows(&band, 0, top as usize * scale as usize, rows);
            }
            (Some(_), None, _) => {}
            _ => {
                let mut image = self.page.render_scaled(0.0, scale);
                self.lay_icons(&mut image, scale);
                self.drawn = Some((scale, image));
            }
        }
        match &self.drawn {
            Some((_, image)) => image,
            None => unreachable!("drawn just above"),
        }
    }

    /// Lays each tab's icon in the place kept for it.
    fn lay_icons(&self, image: &mut Image, scale: u32) {
        let Some(state) = &self.state else {
            return;
        };
        for (index, tab) in state.tabs.iter().enumerate() {
            let Some(icon) = &tab.icon else {
                continue;
            };
            let place = self.page.select(&format!("[data-icon='{index}']")).ok();
            let Some(rect) = place.and_then(|nodes| self.page.bounds(*nodes.first()?)) else {
                continue;
            };
            let side = 16 * scale;
            let icon = match icon.width() == side {
                true => std::borrow::Cow::Borrowed(icon.as_ref()),
                false => std::borrow::Cow::Owned(crate::favicon::fit(icon, side)),
            };
            let (left, top) = (
                (rect.x * scale as f32).round() as i64,
                (rect.y * scale as f32).round() as i64,
            );
            for y in 0..side {
                for x in 0..side {
                    if let Some(rgba) = icon.pixel(x, y) {
                        image.blend(left + i64::from(x), top + i64::from(y), rgba, 255);
                    }
                }
            }
        }
    }

    /// The colour around the page and of the page's edge.
    pub fn frame_colors(&self) -> ([u8; 3], [u8; 3]) {
        if self.is_dark() {
            ([0x14, 0x16, 0x1a], [0x2b, 0x2f, 0x36])
        } else {
            ([0xe8, 0xec, 0xf1], [0xd8, 0xde, 0xe5])
        }
    }

    fn is_dark(&self) -> bool {
        self.page
            .document()
            .find_element("html")
            .and_then(|html| self.page.document().element(html))
            .is_some_and(|html| html.attribute("class") == Some("dark"))
    }

    /// What is at a point.
    pub fn action_at(&self, x: f32, y: f32) -> Option<Action> {
        let document = self.page.document();
        let mut node = self.page.hit_test(x, y);
        while let Some(id) = node {
            if let Some(action) = document
                .element(id)
                .and_then(|element| element.attribute("data-do"))
            {
                return Action::parse(action);
            }
            node = document.node(id).parent;
        }
        None
    }
}

fn icon(path: &str) -> String {
    format!(
        "<svg width=16 height=16 viewBox='0 0 16 16' fill=none stroke=currentColor stroke-width=1.5 \
         stroke-linecap=round stroke-linejoin=round>{path}</svg>"
    )
}

const BACK: &str = "<path d='M13 8 H3 M7.5 3.5 L3 8 L7.5 12.5'/>";
const FORWARD: &str = "<path d='M3 8 H13 M8.5 3.5 L13 8 L8.5 12.5'/>";
const RELOAD: &str = "<path d='M13 8 A5 5 0 1 1 11.4 4.4 M13.2 2.2 V5.2 H10.2'/>";
const PANEL: &str = "<rect x=2.25 y=3 width=11.5 height=10 rx=1.75 /><path d='M9.75 3 V13'/>";
const CLOCK: &str = "<circle cx=8 cy=8 r=5.75 /><path d='M8 4.75 V8 L10.25 9.5'/>";
const STAR: &str =
    "M8 1.9 L9.9 5.8 L14.2 6.4 L11.1 9.4 L11.8 13.7 L8 11.7 L4.2 13.7 L4.9 9.4 L1.8 6.4 L6.1 5.8 Z";
const PLUS: &str = "<path d='M8 3.5 V12.5 M3.5 8 H12.5'/>";
const LOCK: &str =
    "<path d='M5 7 V5 A3 3 0 0 1 11 5 V7'/><rect x=3.25 y=7 width=9.5 height=6.5 rx=1.5 />";
const FILE: &str = "<path d='M4 2.5 H9.5 L12.5 5.5 V13.5 H4 Z M9.5 2.5 V5.5 H12.5'/>";
const CROSS: &str = "<svg width=12 height=12 viewBox='0 0 12 12' fill=none stroke=currentColor stroke-width=1.5 \
    stroke-linecap=round><path d='M3 3 L9 9 M9 3 L3 9'/></svg>";

/// The width every tab gets.
fn tab_width(state: &State) -> f32 {
    let room = state.width as f32 - 2.0 * INSET as f32 - 40.0;
    (room / state.tabs.len().max(1) as f32)
        .clamp(MIN_TAB, MAX_TAB)
        .floor()
}

fn body(state: &State) -> String {
    let mark = |action: Action| match state.hover {
        Some(hover) if hover == action && state.pressed => " hover press",
        Some(hover) if hover == action => " hover",
        _ => "",
    };
    let width = tab_width(state);
    let small = width < SMALL_TAB;
    let mut html = format!("<div class='tabs{}'>", if small { " small" } else { "" });
    for (index, tab) in state.tabs.iter().enumerate() {
        let on = index == state.active;
        let over = matches!(state.hover, Some(Action::Tab(i) | Action::Close(i)) if i == index);
        let title = if tab.title.is_empty() {
            "New tab"
        } else {
            &tab.title
        };
        // The active tab is underlined by its page's signal.
        let signal = if on {
            let padding = if small { 16.0 } else { 24.0 };
            let drawn = tab.signal.draw((width - padding).max(8.0), 6.0);
            format!("<span class=signal>{drawn}</span>")
        } else {
            String::new()
        };
        let icon = match tab.icon {
            Some(_) => format!("<span class=icon data-icon={index}></span>"),
            None => String::new(),
        };
        html.push_str(&format!(
            "<div class='tab{}{}' style='width: {width}px' data-do=tab:{index}>{icon}\
             <span class=label>{}</span>\
             <span class='close{}' data-do=close:{index}>{CROSS}</span>{signal}</div>",
            if on { " on" } else { "" },
            if over { " hover" } else { "" },
            escape(title),
            mark(Action::Close(index)),
        ));
    }
    let tool = |action: Action, name: &str, path: &str, enabled: bool| {
        let disabled = if enabled { "" } else { " disabled" };
        format!(
            "<span class='tool{}{disabled}' data-do={name}>{}</span>",
            mark(action),
            icon(path)
        )
    };
    html.push_str(&format!(
        "<span class='tool new{}' data-do=new>{}</span></div>",
        mark(Action::NewTab),
        icon(PLUS)
    ));
    let end = format!(
        "<span class='tool{}{}' data-do=atlas>{}{}</span>{}",
        mark(Action::Atlas),
        if state.atlas.0 { " on" } else { "" },
        icon(PANEL),
        match state.atlas.1 {
            0 => String::new(),
            count => format!("<b class=count>{}</b>", count.min(99)),
        },
        tool(Action::History, "history", CLOCK, true)
    );
    html.push_str(&format!(
        "<div class=bar><div class=side>{}{}{}</div><div class=middle>{}</div><div class='side end'>{}</div></div>",
        tool(Action::Back, "back", BACK, state.can_go_back),
        tool(Action::Forward, "forward", FORWARD, state.can_go_forward),
        tool(Action::Reload, "reload", RELOAD, true),
        address(state, mark(Action::Address), mark(Action::Star)),
        end,
    ));
    if let Some(marks) = &state.marks {
        html.push_str("<div class=marks><div class=kept>");
        for (index, kept) in marks.iter().enumerate() {
            html.push_str(&format!(
                "<span class='mark{}' data-do=mark:{index}>{}<span>{}</span></span>",
                mark(Action::Mark(index)),
                kept.signal.draw(18.0, 8.0),
                escape(&kept.title)
            ));
        }
        html.push_str(&format!(
            "</div><span class='mark{}' data-do=marks>All bookmarks</span></div>",
            mark(Action::Marks)
        ));
    }
    html
}

fn address(state: &State, mark: &str, star_mark: &str) -> String {
    let typed = escape(&state.address);
    if state.editing {
        return "<div class='address editing' data-do=address>\
             <input class=text placeholder='Type an address'></div>"
            .to_owned();
    }
    let (scheme, rest) = typed.split_once("://").unwrap_or(("", &typed));
    let (host, path) = match rest.find(['/', '?', '#']) {
        Some(at) => rest.split_at(at),
        None => (rest, ""),
    };
    let path = if path == "/" { "" } else { path };
    let signal = state.tabs.get(state.active).map(|tab| tab.signal);
    let arrived = matches!(signal, Some(Signal::Took(_)));
    let kind = match scheme {
        "https" => format!("<span class=kind>{}</span>", icon(LOCK)),
        // What is on this computer does not travel.
        "http" if arrived && !crate::policy::is_private(&state.address) => {
            "<span class=warn>Not secure</span>".to_owned()
        }
        "file" => format!("<span class=kind>{}</span>", icon(FILE)),
        _ => String::new(),
    };
    let text = match (scheme, typed.is_empty()) {
        (_, true) => "Type an address".to_owned(),
        ("file", _) => format!("<b>{rest}</b>"),
        ("wavelength", _) => format!("wavelength://<b>{rest}</b>"),
        _ => format!("<b>{host}</b>{path}"),
    };
    let took = match signal {
        Some(Signal::Took(took)) => {
            format!("<span class=took>{}</span>", pages::duration(took))
        }
        Some(Signal::Loading) => "<span class=wave title=Loading></span>".to_owned(),
        _ => String::new(),
    };
    let star = match state.star {
        Some(on) => format!(
            "<span class='star{}{star_mark}' data-do=star>{}</span>",
            if on { " on" } else { "" },
            icon(&format!(
                "<path d='{STAR}' fill={} />",
                if on { "currentColor" } else { "none" }
            ))
        ),
        None => String::new(),
    };
    format!(
        "<div class='address{mark}' data-do=address>{kind}<span class=text><span class=run>{text}</span></span>{took}{star}</div>"
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    fn state() -> State {
        State {
            width: 900,
            tabs: vec![
                Tab {
                    title: "One".to_owned(),
                    signal: Signal::Took(Duration::from_millis(300)),
                    icon: None,
                },
                Tab {
                    title: "<b>Two".to_owned(),
                    signal: Signal::Own,
                    icon: None,
                },
            ],
            active: 0,
            address: "https://example.com/path?q=1".to_owned(),
            editing: false,
            selection: Selection::default(),
            can_go_back: false,
            can_go_forward: false,
            star: Some(false),
            marks: None,
            atlas: (false, 0),
            hover: None,
            pressed: false,
        }
    }

    #[test]
    fn typing_paints_only_the_address_and_looks_the_same() -> Result<()> {
        let typing = |address: &str| State {
            editing: true,
            address: address.to_owned(),
            selection: Selection::at(address.len()),
            ..state()
        };
        // One letter after another, each painted over the picture before.
        let mut typed = Toolbar::new(false);
        for address in ["", "e", "ex", "exa"] {
            assert!(typed.show(typing(address))?);
            typed.image(2);
        }
        assert_eq!(typed.stale, None);
        typed.show(typing("exam"))?;
        assert_eq!(typed.stale, Some(Stale::Address));
        // The same as painting all of it at once.
        let mut whole = Toolbar::new(false);
        whole.show(typing("exam"))?;
        assert_eq!(whole.stale, Some(Stale::All));
        assert!(typed.image(2).data() == whole.image(2).data());
        // What is not the address is painted whole.
        typed.show(State {
            hover: Some(Action::Reload),
            ..typing("exam")
        })?;
        assert_eq!(typed.stale, Some(Stale::All));
        Ok(())
    }

    #[test]
    fn a_wave_moves_in_the_address_bar_while_a_page_loads() -> Result<()> {
        let loading = |signal: Signal| {
            let mut state = state();
            state.tabs[0].signal = signal;
            state
        };
        let mut toolbar = Toolbar::new(false);
        toolbar.show(loading(Signal::Loading))?;
        let wave = toolbar.page.select(".wave")?.first().copied();
        let rect = wave.and_then(|wave| toolbar.page.bounds(wave));
        let rect = rect.ok_or_else(|| Error::Window("no wave".to_owned()))?;
        assert_eq!((rect.width, rect.height), (22.0, 14.0));
        // Something of the wave's colours is drawn there, and it changes as time goes on.
        let colourful = |image: &Image| {
            let (x0, y0) = (rect.x as u32 * 2, rect.y as u32 * 2);
            (0..44u32)
                .flat_map(|x| (0..28u32).map(move |y| (x0 + x, y0 + y)))
                .any(|(x, y)| {
                    image.pixel(x, y).is_some_and(|[r, g, b, _]| {
                        let (high, low) = (r.max(g).max(b), r.min(g).min(b));
                        high - low > 80
                    })
                })
        };
        toolbar.animate(0.0);
        let first = toolbar.image(2).clone();
        assert!(colourful(&first));
        assert!(toolbar.animate(100.0));
        assert!(toolbar.image(2).data() != first.data());
        // Once the page has arrived, nothing moves.
        toolbar.show(loading(Signal::Took(Duration::from_millis(80))))?;
        assert!(!toolbar.animate(200.0));
        assert!(!toolbar.animate(300.0));
        Ok(())
    }

    #[test]
    fn every_part_can_be_pressed() -> Result<()> {
        let mut toolbar = Toolbar::new(false);
        toolbar.show(state())?;
        let at = |x, y| toolbar.action_at(x, y);
        assert_eq!(at(40.0, 22.0), Some(Action::Tab(0)));
        assert_eq!(at(8.0 + 216.0 - 14.0, 22.0), Some(Action::Close(0)));
        assert_eq!(at(8.0 + 216.0 + 40.0, 22.0), Some(Action::Tab(1)));
        assert_eq!(at(8.0 + 2.0 * 216.0 + 20.0, 22.0), Some(Action::NewTab));
        assert_eq!(at(24.0, 68.0), Some(Action::Back));
        assert_eq!(at(60.0, 68.0), Some(Action::Forward));
        assert_eq!(at(96.0, 68.0), Some(Action::Reload));
        assert_eq!(at(450.0, 68.0), Some(Action::Address));
        assert_eq!(at(876.0, 68.0), Some(Action::History));
        assert_eq!(at(700.0, 22.0), None);
        // The star is at the right end of the address, and the bar below it.
        assert_eq!(at(753.0, 68.0), Some(Action::Star));
        assert_eq!(at(60.0, 106.0), None);
        let kept = |title: &str| Mark {
            title: title.to_owned(),
            signal: Signal::Own,
        };
        toolbar.show(State {
            marks: Some(vec![kept("First"), kept("Second")]),
            ..state()
        })?;
        assert_eq!(toolbar.image(1).height(), HEIGHT + BAR);
        let at = |x, y| toolbar.action_at(x, y);
        assert_eq!(at(40.0, 106.0), Some(Action::Mark(0)));
        assert_eq!(at(110.0, 106.0), Some(Action::Mark(1)));
        assert_eq!(at(850.0, 106.0), Some(Action::Marks));
        Ok(())
    }

    #[test]
    fn it_is_drawn_again_only_when_something_changed() -> Result<()> {
        let mut toolbar = Toolbar::new(true);
        assert!(toolbar.show(state())?);
        assert!(!toolbar.show(state())?);
        let image = toolbar.image(2);
        assert_eq!((image.width(), image.height()), (1800, 2 * HEIGHT));
        let hovered = State {
            hover: Some(Action::Reload),
            ..state()
        };
        let before = toolbar.image(1).clone();
        assert!(toolbar.show(hovered)?);
        assert_ne!(*toolbar.image(1), before);
        Ok(())
    }

    #[test]
    fn titles_and_addresses_cannot_write_markup() {
        let html = body(&State {
            address: "https://x.test/<b>\"".to_owned(),
            ..state()
        });
        assert!(html.contains("&lt;b&gt;Two") && html.contains("&lt;b&gt;&quot;"));
    }

    #[test]
    fn the_cursor_stays_in_view_and_can_be_placed() -> Result<()> {
        let mut toolbar = Toolbar::new(false);
        let long = "https://example.com/".repeat(20);
        let typing = |selection| State {
            address: long.clone(),
            editing: true,
            selection,
            ..state()
        };
        toolbar.show(typing(Selection::at(long.len())))?;
        let field = toolbar.field().ok_or(Error::Usage("no field".to_owned()))?;
        let rect = toolbar.page.bounds(field);
        let (left, right) = rect.map_or((0.0, 0.0), |r| (r.x, r.x + r.width));
        assert!(toolbar.page.field_scroll(field).0 > 1000.0);
        assert_eq!(toolbar.address_offset(right + 50.0, 68.0), Some(long.len()));
        // Moving a little inside what is seen does not scroll.
        let scroll = toolbar.page.field_scroll(field);
        toolbar.show(typing(Selection::at(long.len() - 5)))?;
        assert_eq!(toolbar.page.field_scroll(field), scroll);
        toolbar.show(typing(Selection::at(0)))?;
        assert_eq!(toolbar.page.field_scroll(field), (0.0, 0.0));
        assert_eq!(toolbar.address_offset(left, 68.0), Some(0));
        Ok(())
    }

    #[test]
    #[ignore = "writes pictures to WAVELENGTH_STATES for looking at"]
    fn every_state_can_be_looked_at() -> Result<()> {
        let folder = std::env::var("WAVELENGTH_STATES").map_err(|e| Error::Usage(e.to_string()))?;
        let mut many = state();
        many.tabs = (0..14).map(|index| many.tabs[index % 2].clone()).collect();
        let mut loading = state();
        loading.tabs[0].signal = Signal::Loading;
        let states = [
            ("loading", loading),
            (
                "editing",
                State {
                    editing: true,
                    address: "example.com/a".into(),
                    ..state()
                },
            ),
            (
                "selected",
                State {
                    editing: true,
                    selection: Selection::all(&state().address),
                    ..state()
                },
            ),
            (
                "empty",
                State {
                    editing: true,
                    address: String::new(),
                    ..state()
                },
            ),
            (
                "long",
                State {
                    editing: true,
                    address: "https://example.com/".repeat(20),
                    ..state()
                },
            ),
            (
                "hover-tab",
                State {
                    hover: Some(Action::Tab(1)),
                    ..state()
                },
            ),
            (
                "hover-close",
                State {
                    hover: Some(Action::Close(0)),
                    can_go_back: true,
                    ..state()
                },
            ),
            (
                "press",
                State {
                    hover: Some(Action::Reload),
                    pressed: true,
                    ..state()
                },
            ),
            (
                "field",
                State {
                    hover: Some(Action::Address),
                    address: "http://old.example/a/very/long/path".repeat(6),
                    ..state()
                },
            ),
            ("many", many),
            (
                "kept",
                State {
                    star: Some(true),
                    marks: Some(
                        [
                            "Hacker News",
                            "Rust",
                            "A page with a rather long title indeed",
                            "Wikipedia",
                        ]
                        .iter()
                        .enumerate()
                        .map(|(index, title)| Mark {
                            title: (*title).to_owned(),
                            signal: Signal::Took(Duration::from_millis(300 + 900 * index as u64)),
                        })
                        .collect(),
                    ),
                    hover: Some(Action::Mark(1)),
                    ..state()
                },
            ),
            (
                "narrow",
                State {
                    width: 420,
                    ..state()
                },
            ),
        ];
        for (theme, dark) in [("light", false), ("dark", true)] {
            for (name, state) in &states {
                let mut toolbar = Toolbar::new(dark);
                toolbar.show(state.clone())?;
                let path = format!("{folder}/{theme}-{name}.png");
                toolbar.image(2).save(path.as_ref())?;
            }
        }
        Ok(())
    }

    #[test]
    fn many_tabs_shrink_to_fit() {
        let mut many = state();
        many.tabs = vec![many.tabs[0].clone(); 12];
        assert!(tab_width(&many) * 12.0 <= 900.0);
        assert_eq!(tab_width(&state()), MAX_TAB);
    }
}
