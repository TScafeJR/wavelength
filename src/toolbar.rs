//! The browser's own interface: the tabs and the toolbar above the page. It is
//! a small HTML document, laid out, drawn and hit-tested by the engine.

use crate::error::{Error, Result};
use crate::image::Image;
use crate::page::{Page, Viewport};
use crate::pages::{self, FONT, STYLE, Signal};
use crate::session::escape;

/// The height of the interface above the page, in CSS pixels.
pub const HEIGHT: u32 = 92;
/// How far the page is set in from the other sides of the window.
pub const INSET: u32 = 8;
/// The radius of the page's corners.
pub const RADIUS: f32 = 10.0;

const MAX_TAB: f32 = 216.0;
const MIN_TAB: f32 = 48.0;
/// Tabs narrower than this are drawn tighter.
const SMALL_TAB: f32 = 110.0;

const TOOLBAR_STYLE: &str = "
html { background: var(--ground); }
body { height: 92px; overflow: hidden; }
.tabs { display: flex; align-items: center; height: 44px; padding: 6px 8px 0; }
.tab { position: relative; flex: none; display: flex; align-items: center; height: 32px; border-radius: 6px; padding: 0 6px 0 12px;
  font-size: 13px; line-height: 20px; color: var(--muted); }
.tab.hover { background: var(--active); }
.tab.on { color: var(--text); font-weight: 500; background: none; }
.small .tab { padding: 0 4px 0 8px; }
.small .tab .label { text-overflow: clip; }
.small .tab .signal { left: 8px; }
.tab .label { flex: 1; min-width: 0; white-space: nowrap; overflow: hidden; text-overflow: ellipsis; }
.tab .signal { position: absolute; left: 12px; bottom: -4px; }
.close { flex: none; width: 20px; height: 20px; margin-left: 6px; padding: 4px; border-radius: 4px; color: var(--muted); display: none; }
.on .close, .tab.hover .close { display: block; }
.close.hover { background: var(--press); color: var(--text); }
.tool { flex: none; width: 32px; height: 32px; padding: 8px; border-radius: 6px; color: var(--text); }
.tool.hover { background: var(--active); }
.tool.press { background: var(--press); }
.tool.disabled { background: none; color: var(--control); }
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
.editing .text { text-overflow: clip; }
.editing .run { display: inline-block; }
.text b { font-weight: 400; color: var(--text); }
.chosen { background: var(--mark); color: var(--text); }
.caret { display: inline-block; width: 1px; height: 17px; margin-left: 1px; vertical-align: -3px; background: var(--accent); }
@media (max-width: 640px) { .end { width: 32px; } .took { display: none; } .middle { padding: 0 4px; } }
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
    /// Whether all of the address is selected.
    pub selected: bool,
    /// Whether there is a page to go back to.
    pub can_go_back: bool,
    /// Whether there is a page to go forward to.
    pub can_go_forward: bool,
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
}

impl Toolbar {
    /// An interface with nothing in it yet.
    pub fn new(dark: bool) -> Self {
        let class = if dark { "dark" } else { "light" };
        let html = format!(
            "<!doctype html><html class={class}><style>{STYLE}{TOOLBAR_STYLE}</style><body></body>"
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
        }
    }

    /// Shows a new state. Returns whether anything changed.
    pub fn show(&mut self, state: State) -> Result<bool> {
        if self.state.as_ref() == Some(&state) {
            return Ok(false);
        }
        self.page.resize(Viewport {
            width: state.width.max(1),
            height: HEIGHT,
        });
        let body = body(&state);
        let node = self.page.select("body")?.first().copied();
        let node = node.ok_or_else(|| Error::Window("the interface has no body".to_owned()))?;
        self.page.mutate(|doc| doc.set_inner_html(node, &body));
        self.keep_end_in_view()?;
        self.state = Some(state);
        self.drawn = None;
        Ok(true)
    }

    /// Slides an address that is too long to the left, so that the end being typed is seen.
    fn keep_end_in_view(&mut self) -> Result<()> {
        let (text, run) = (
            self.page.select(".text")?.first().copied(),
            self.page.select(".editing .run")?.first().copied(),
        );
        let (Some(text), Some(run)) = (text, run) else {
            return Ok(());
        };
        let width = |node| self.page.bounds(node).map_or(0.0, |rect| rect.width);
        let over = width(run) - width(text);
        if over > 0.0 {
            let style = format!("margin-left: -{}px", over.ceil());
            self.page
                .mutate(|doc| doc.set_attribute(run, "style", &style));
        }
        Ok(())
    }

    /// The interface as a picture, with `scale` pixels to a CSS pixel.
    pub fn image(&mut self, scale: u32) -> &Image {
        let current = matches!(&self.drawn, Some((drawn, _)) if *drawn == scale);
        if !current {
            self.drawn = None;
        }
        let page = &self.page;
        &self
            .drawn
            .get_or_insert_with(|| (scale, page.render_scaled(0.0, scale)))
            .1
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
const CLOCK: &str = "<circle cx=8 cy=8 r=5.75 /><path d='M8 4.75 V8 L10.25 9.5'/>";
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
        html.push_str(&format!(
            "<div class='tab{}{}' style='width: {width}px' data-do=tab:{index}>\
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
    html.push_str(&format!(
        "<div class=bar><div class=side>{}{}{}</div><div class=middle>{}</div><div class='side end'>{}</div></div>",
        tool(Action::Back, "back", BACK, state.can_go_back),
        tool(Action::Forward, "forward", FORWARD, state.can_go_forward),
        tool(Action::Reload, "reload", RELOAD, true),
        address(state, mark(Action::Address)),
        tool(Action::History, "history", CLOCK, true),
    ));
    html
}

fn address(state: &State, mark: &str) -> String {
    let typed = escape(&state.address);
    if state.editing {
        let text = match (state.selected && !typed.is_empty(), typed.is_empty()) {
            (true, _) => format!("<span class=run><b class=chosen>{typed}</b></span>"),
            (_, true) => {
                "<span class=run><span class=caret></span>&nbsp;Type an address</span>".to_owned()
            }
            _ => format!("<span class=run><b>{typed}</b><span class=caret></span></span>"),
        };
        return format!(
            "<div class='address editing' data-do=address><span class=text>{text}</span></div>"
        );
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
        "http" if arrived => "<span class=warn>Not secure</span>".to_owned(),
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
        Some(Signal::Loading) => "<span class=took>Loading</span>".to_owned(),
        _ => String::new(),
    };
    format!(
        "<div class='address{mark}' data-do=address>{kind}<span class=text><span class=run>{text}</span></span>{took}</div>"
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
                },
                Tab {
                    title: "<b>Two".to_owned(),
                    signal: Signal::Own,
                },
            ],
            active: 0,
            address: "https://example.com/path?q=1".to_owned(),
            editing: false,
            selected: false,
            can_go_back: false,
            can_go_forward: false,
            hover: None,
            pressed: false,
        }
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
    fn the_end_of_a_long_address_stays_in_view() -> Result<()> {
        let mut toolbar = Toolbar::new(false);
        toolbar.show(State {
            address: "https://example.com/".repeat(20),
            editing: true,
            ..state()
        })?;
        let edge = |toolbar: &Toolbar, selector: &str| -> Result<f32> {
            let node = toolbar.page.select(selector)?[0];
            let rect = toolbar.page.bounds(node);
            Ok(rect.map_or(0.0, |rect| rect.x + rect.width))
        };
        assert!((edge(&toolbar, ".run")? - edge(&toolbar, ".text")?).abs() < 2.0);
        Ok(())
    }

    #[test]
    #[ignore = "writes pictures to WAVELENGTH_STATES for looking at"]
    fn every_state_can_be_looked_at() -> Result<()> {
        let folder = std::env::var("WAVELENGTH_STATES").map_err(|e| Error::Usage(e.to_string()))?;
        let mut many = state();
        many.tabs = (0..14).map(|index| many.tabs[index % 2].clone()).collect();
        let states = [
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
                    selected: true,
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
