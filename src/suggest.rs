//! The list under the address bar, of pages that may be meant by what is typed so far.

use std::time::{Duration, SystemTime, UNIX_EPOCH};

use crate::dom::NodeId;
use crate::error::Result;
use crate::image::Image;
use crate::page::{Page, Viewport};
use crate::pages::{self, FONT, STYLE, Signal};
use crate::session::escape;
use crate::sites::{Site, Turn};

/// The radius of the list's corners.
pub const RADIUS: f32 = 10.0;
const ROW: u32 = 38;
const FOOT: u32 = 40;
const PADDING: u32 = 6;

const LIST_STYLE: &str = "
html { background: var(--surface); }
body { padding: 5px; border: 1px solid var(--control); border-radius: 10px; overflow: hidden; }
.row { display: flex; align-items: center; gap: 12px; height: 38px; padding: 0 6px 0 10px; border-radius: 6px; }
.row.hover { background: var(--raised); }
.row.on { background: var(--active); }
.what { flex: 1; min-width: 0; white-space: nowrap; overflow: hidden; text-overflow: ellipsis; }
.where { color: var(--muted); margin-left: 8px; }
.what b { font-weight: 600; }
.where b { font-weight: 500; color: var(--text); }
.when { flex: none; font-size: 12px; color: var(--muted); font-variant-numeric: tabular-nums; }
.drop { flex: none; width: 24px; height: 24px; padding: 6px; border-radius: 4px; color: var(--muted); visibility: hidden; }
.row.hover .drop, .row.on .drop { visibility: visible; }
.drop.hover { background: var(--press); color: var(--text); }
.foot { display: flex; align-items: center; gap: 6px; height: 40px; padding: 4px 10px 0; font-size: 12.5px; color: var(--muted); }
.ways { flex: 1; min-width: 0; height: 28px; display: flex; flex-wrap: wrap; gap: 0 6px; overflow: hidden; }
.way { flex: none; max-width: 220px; height: 28px; line-height: 28px; padding: 0 10px; border-radius: 6px; background: var(--raised);
  color: var(--text); white-space: nowrap; overflow: hidden; text-overflow: ellipsis; }
.way.hover { background: var(--active); }
.way span { color: var(--muted); margin-left: 6px; font-variant-numeric: tabular-nums; }
.hint { flex: none; }
@media (max-width: 520px) { .when, .hint { display: none; } }
";

/// What can be pressed on the list.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Choice {
    /// Opens a page.
    Open(usize),
    /// Forgets a page.
    Forget(usize),
    /// Goes on with a part of the address.
    Turn(usize),
}

impl Choice {
    fn parse(text: &str) -> Option<Self> {
        let (name, index) = text.split_once(':')?;
        let index = index.parse().ok()?;
        Some(match name {
            "open" => Self::Open(index),
            "forget" => Self::Forget(index),
            "turn" => Self::Turn(index),
            _ => return None,
        })
    }
}

/// A page on the list.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Row {
    /// Its address.
    pub url: String,
    title: String,
    took: Option<Duration>,
    about: String,
    /// Whether it is a result of Atlas rather than a page that was visited.
    pub found: bool,
}

impl Row {
    /// How a page that is remembered is listed.
    pub fn new(site: &Site, now: SystemTime) -> Self {
        let last = UNIX_EPOCH.checked_add(Duration::from_secs(site.last));
        let about = match (site.visits, last) {
            (0, _) | (_, None) => "Bookmark".to_owned(),
            (1, Some(last)) => pages::ago(last, now),
            (many, Some(last)) => {
                format!("{many} visits, {}", pages::ago(last, now).to_lowercase())
            }
        };
        Self {
            url: site.url.clone(),
            title: site.title.clone(),
            took: site.took,
            about,
            found: false,
        }
    }

    /// How a result of Atlas is listed.
    pub fn found(found: &crate::atlas::Found) -> Self {
        Self {
            url: found.url.clone(),
            title: found.title.clone(),
            took: None,
            about: found.kind.clone(),
            found: true,
        }
    }
}

/// Everything the list shows.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct State {
    /// Its width.
    pub width: u32,
    /// What was typed, which is marked.
    pub typed: String,
    /// The pages.
    pub rows: Vec<Row>,
    /// Whether they only nearly match.
    pub slipped: bool,
    /// The ways the address goes on.
    pub turns: Vec<Turn>,
    /// Whether the rest of the address can be taken a part at a time.
    pub can_walk: bool,
    /// The page that was moved to.
    pub picked: Option<usize>,
    /// What the mouse is over.
    pub over: Option<Choice>,
}

impl State {
    fn has_foot(&self) -> bool {
        // Kept while there is room, so that the list does not jump while typing.
        !self.turns.is_empty() || self.width > 520
    }

    /// The height of the list.
    pub fn height(&self) -> u32 {
        let foot = if self.has_foot() { FOOT } else { 0 };
        self.rows.len() as u32 * ROW + foot + 2 * PADDING
    }
}

/// The list, drawn when what it shows changes.
pub struct List {
    page: Page,
    shown: Option<State>,
    drawn: Option<(u32, Image)>,
}

impl List {
    /// A list with nothing on it.
    pub fn new(dark: bool) -> Self {
        let class = if dark { "dark" } else { "light" };
        let html = format!(
            "<!doctype html><html class={class}><style>{STYLE}{LIST_STYLE}</style><body></body>"
        );
        let viewport = Viewport {
            width: 1,
            height: 1,
        };
        let mut loader = |url: &str| (url == pages::FONT_URL).then(|| FONT.to_vec());
        Self {
            page: Page::open(&html, "wavelength://window", viewport, &mut loader),
            shown: None,
            drawn: None,
        }
    }

    /// Shows a list, or none. Returns whether that changed anything.
    pub fn show(&mut self, state: Option<State>) -> Result<bool> {
        if self.shown == state {
            return Ok(false);
        }
        if let Some(state) = &state {
            let height = state.height();
            self.page.resize(Viewport {
                width: state.width.max(1),
                height,
            });
            let body = body(state);
            let node: Option<NodeId> = self.page.select("body")?.first().copied();
            if let Some(node) = node {
                self.page.mutate(|doc| {
                    doc.set_inner_html(node, &body);
                    doc.set_attribute(node, "style", &format!("height: {height}px"));
                });
            }
        }
        self.shown = state;
        self.drawn = None;
        Ok(true)
    }

    /// Its size, while it is shown.
    pub fn size(&self) -> Option<(u32, u32)> {
        self.shown.as_ref().map(|s| (s.width, s.height()))
    }

    /// The list as a picture, with `scale` pixels to a CSS pixel.
    pub fn image(&mut self, scale: u32) -> &Image {
        if !matches!(&self.drawn, Some((drawn, _)) if *drawn == scale) {
            self.drawn = None;
        }
        let page = &self.page;
        &self
            .drawn
            .get_or_insert_with(|| (scale, page.render_scaled(0.0, scale)))
            .1
    }

    /// What is at a point of the list.
    pub fn choice_at(&self, x: f32, y: f32) -> Option<Choice> {
        let document = self.page.document();
        std::iter::successors(self.page.hit_test(x, y), |&id| document.node(id).parent)
            .find_map(|id| Choice::parse(document.element(id)?.attribute("data-do")?))
    }
}

/// Marks where the words that were typed are in a text.
fn marked(text: &str, words: &[String]) -> String {
    // Only letters that do not change their length are compared without regard to case.
    let lower = text.to_ascii_lowercase();
    let mut on = vec![false; text.len()];
    for word in words {
        let starts = lower.match_indices(word.as_str()).find(|&(at, _)| {
            let before = lower[..at].chars().next_back();
            before.is_none_or(|c| !c.is_alphanumeric())
        });
        if let Some((at, _)) = starts {
            on[at..at + word.len()].fill(true);
        }
    }
    let mut out = String::new();
    let mut start = 0;
    while start < text.len() {
        let state = on[start];
        let length = on[start..].iter().take_while(|&&s| s == state).count();
        let part = escape(&text[start..start + length]);
        match state {
            true => out.push_str(&format!("<b>{part}</b>")),
            false => out.push_str(&part),
        }
        start += length;
    }
    out
}

fn body(state: &State) -> String {
    let typed = pages::shown(state.typed.trim()).to_ascii_lowercase();
    let words: Vec<String> = match state.slipped {
        true => Vec::new(),
        false => typed.split_whitespace().map(str::to_owned).collect(),
    };
    let hover = |choice: Choice| {
        if state.over == Some(choice) {
            " hover"
        } else {
            ""
        }
    };
    let mut html = String::new();
    for (index, row) in state.rows.iter().enumerate() {
        let place = pages::shown(&row.url);
        let what = match row.title.as_str() {
            "" => marked(place, &words),
            title => format!(
                "{}<span class=where>{}</span>",
                marked(title, &words),
                marked(place, &words)
            ),
        };
        let on = if state.picked == Some(index) {
            " on"
        } else {
            ""
        };
        let over = match state.over {
            Some(Choice::Open(i) | Choice::Forget(i)) if i == index => " hover",
            _ => "",
        };
        html.push_str(&format!(
            "<div class='row{on}{over}' data-do=open:{index}>{}<span class=what>{what}</span><span class=when>{}</span>\
             <span class='drop{}' data-do=forget:{index}><svg width=12 height=12 viewBox='0 0 12 12' fill=none \
             stroke=currentColor stroke-width=1.5 stroke-linecap=round><path d='M3 3 L9 9 M9 3 L3 9'/></svg></span></div>",
            row.took.map_or(Signal::Own, Signal::Took).draw(40.0, 12.0),
            escape(&row.about),
            hover(Choice::Forget(index)),
        ));
    }
    if !state.has_foot() {
        return html;
    }
    html.push_str("<div class=foot><div class=ways>");
    for (index, turn) in state.turns.iter().enumerate() {
        html.push_str(&format!(
            "<span class='way{}' data-do=turn:{index}>{}<span>{}</span></span>",
            hover(Choice::Turn(index)),
            escape(&turn.name),
            turn.pages
        ));
    }
    let hint = match (state.slipped, state.can_walk) {
        (true, _) => "Closest to what you typed",
        (_, true) => "Tab takes the next part",
        _ => "Arrows choose a page",
    };
    html.push_str(&format!("</div><span class=hint>{hint}</span></div>"));
    html
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sites::Sites;

    fn state() -> State {
        let now = UNIX_EPOCH + Duration::from_secs(1_790_000_000);
        let mut sites = Sites::default();
        let pages = [
            ("https://news.ycombinator.com/", "Hacker News", 300, 5),
            (
                "https://news.ycombinator.com/newest",
                "New <b>Links</b>",
                900,
                1,
            ),
            ("https://www.newyorker.com/culture", "", 2200, 1),
            (
                "https://newsroom.example/very/long/path/to/a/page/that/does/not/fit/in/the/list",
                "A page about the news with a title that is rather long",
                4100,
                2,
            ),
        ];
        for (url, title, took, times) in pages {
            for _ in 0..times {
                sites.visit(url, title, Duration::from_millis(took), now);
            }
        }
        let later = now + Duration::from_secs(3 * 3600);
        let (found, slipped) = sites.suggest("new", 6);
        State {
            width: 640,
            typed: "new".to_owned(),
            rows: found
                .into_iter()
                .map(|site| Row::new(site, later))
                .collect(),
            slipped,
            turns: Vec::new(),
            can_walk: true,
            picked: None,
            over: None,
        }
    }

    fn turns() -> Vec<Turn> {
        ["rust-lang/", "servo/"]
            .map(|name| Turn {
                name: name.to_owned(),
                typed: format!("github.com/{name}"),
                pages: 7,
            })
            .to_vec()
    }

    #[test]
    fn everything_on_it_can_be_pressed() -> Result<()> {
        let mut list = List::new(false);
        let state = State {
            turns: turns(),
            over: Some(Choice::Open(1)),
            ..state()
        };
        assert_eq!(state.rows.len(), 4);
        assert!(list.show(Some(state.clone()))? && !list.show(Some(state.clone()))?);
        assert_eq!(list.size(), Some((640, 4 * 38 + 40 + 12)));
        assert_eq!(list.choice_at(100.0, 20.0), Some(Choice::Open(0)));
        assert_eq!(list.choice_at(100.0, 60.0), Some(Choice::Open(1)));
        assert_eq!(list.choice_at(616.0, 63.0), Some(Choice::Forget(1)));
        assert_eq!(list.choice_at(40.0, 180.0), Some(Choice::Turn(0)));
        assert_eq!(list.choice_at(160.0, 180.0), Some(Choice::Turn(1)));
        assert_eq!(list.choice_at(500.0, 180.0), None);
        assert_eq!((list.image(2).width(), list.image(2).height()), (1280, 408));
        assert!(list.show(None)? && list.size().is_none());
        Ok(())
    }

    #[test]
    fn what_was_typed_is_marked_and_nothing_can_write_markup() {
        let words = ["new".to_owned(), "é".to_owned()];
        assert_eq!(
            marked("News renewed é", &words),
            "<b>New</b>s renewed <b>é</b>"
        );
        assert_eq!(marked("<b> new", &words), "&lt;b&gt; <b>new</b>");
        assert_eq!(marked("", &words), "");
        assert!(body(&state()).contains("<b>New</b> &lt;b&gt;Links"));
    }

    #[test]
    #[ignore = "writes pictures to WAVELENGTH_STATES for looking at"]
    fn every_state_can_be_looked_at() -> Result<()> {
        let folder = std::env::var("WAVELENGTH_STATES")
            .map_err(|e| crate::error::Error::Usage(e.to_string()))?;
        let states = [
            ("typed", state()),
            (
                "turns",
                State {
                    turns: turns(),
                    picked: Some(1),
                    over: Some(Choice::Forget(1)),
                    ..state()
                },
            ),
            (
                "slipped",
                State {
                    slipped: true,
                    can_walk: false,
                    over: Some(Choice::Open(0)),
                    ..state()
                },
            ),
            (
                "narrow",
                State {
                    width: 380,
                    ..state()
                },
            ),
        ];
        for (theme, dark) in [("light", false), ("dark", true)] {
            for (name, state) in &states {
                let mut list = List::new(dark);
                list.show(Some(state.clone()))?;
                list.image(2)
                    .save(format!("{folder}/{theme}-{name}.png").as_ref())?;
            }
        }
        Ok(())
    }
}
