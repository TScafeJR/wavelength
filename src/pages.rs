//! The browser's own pages: the start page, the session's history and the page
//! shown when another one cannot be loaded. They are drawn by the engine like
//! any other page, and share one look with the window around them.

use std::time::{Duration, SystemTime};

use crate::bookmarks::Bookmark;
use crate::pdf::Why;
use crate::session::{Visit, escape};
use crate::settings::{Search, Settings, Step, Theme};
use crate::url::{encode_form, percent_decode};

/// Where the interface's typeface is found. It is part of the program, not fetched.
pub const FONT_URL: &str = "wavelength://font/ibm-plex-sans";
/// The interface's typeface, IBM Plex Sans, under the SIL Open Font License.
pub const FONT: &[u8] = include_bytes!("../assets/fonts/ibm-plex-sans-latin.woff2");

/// Colours and type shared by the window and its pages.
pub const STYLE: &str = "
@font-face { font-family: 'IBM Plex Sans'; font-weight: 400 600; src: url(wavelength://font/ibm-plex-sans) format('woff2'); }
:root { --ground: #e8ecf1; --surface: #ffffff; --raised: #f4f6f8; --active: #d9dfe6; --press: #cdd5de; --border: #d8dee5;
  --rule: #eceff2; --control: #c5ccd4; --text: #131416; --muted: #545b63; --faint: #636a72; --accent: #1466b8; --mark: #cfe2f7;
  --w1: #1466b8; --w2: #1b7148; --w3: #935f06; --w4: #c4242a; }
.dark { --ground: #14161a; --surface: #1e2126; --raised: #24282e; --active: #2c3037; --press: #363b43; --border: #2b2f36;
  --rule: #272b31; --control: #444a53; --text: #f3f4f5; --muted: #b3b7bd; --faint: #959ba3; --accent: #5bb4f6; --mark: #26507a;
  --w1: #5bb4f6; --w2: #3ddc97; --w3: #f5b83f; --w4: #f2727c; }
* { box-sizing: border-box; }
body { margin: 0; color: var(--text); font: 14px/20px 'IBM Plex Sans', system-ui, sans-serif; }
a { color: inherit; text-decoration: none; }
svg { display: block; flex: none; }
.w1 { color: var(--w1); } .w2 { color: var(--w2); } .w3 { color: var(--w3); } .w4 { color: var(--w4); }
.off { color: var(--control); }
";

const PAGE_STYLE: &str = "
html { background: var(--surface); }
main { max-width: 960px; margin: 0 auto; padding: 44px 32px 48px; }
h1 { font-size: 22px; line-height: 28px; font-weight: 600; margin: 0 0 4px; letter-spacing: -0.01em; }
h2 { font-size: 16px; line-height: 24px; font-weight: 600; margin: 0 0 8px; }
p { margin: 0; color: var(--muted); }
.name { display: flex; align-items: center; gap: 14px; margin-bottom: 6px; }
.name h1 { margin: 0; }
.top { display: flex; align-items: center; justify-content: space-between; gap: 24px; }
.top .name { margin: 0; }
.links { display: flex; gap: 4px; margin-right: -10px; }
.links a { padding: 6px 10px; border-radius: 6px; color: var(--muted); }
.links a:hover { background: var(--raised); color: var(--text); }
.trace { margin: 20px 0 8px; }
.trace svg { width: 100%; }
.told { display: flex; justify-content: space-between; gap: 24px; font-size: 13px; color: var(--muted); }
.tiles { display: grid; grid-template-columns: repeat(4, minmax(0, 1fr)); gap: 10px; margin-top: 12px; }
.tiles.c3 { grid-template-columns: repeat(3, minmax(0, 1fr)); }
.tile { display: flex; align-items: center; gap: 12px; padding: 10px 12px; border: 1px solid var(--border); border-radius: 8px; }
.tile:hover { background: var(--raised); border-color: var(--control); }
.head { display: flex; align-items: baseline; justify-content: space-between; gap: 16px; }
.head h2 { margin: 0; }
.head a, .head span { font-size: 13px; color: var(--muted); }
.head a:hover { color: var(--text); }
.kept { margin-top: 28px; }
.columns { display: grid; grid-template-columns: minmax(0, 1fr) 224px; gap: 56px; margin-top: 28px; }
.session { margin: 4px -10px 0; }
.session .empty { margin: 8px 10px 0; }
.session .row { padding: 7px 10px; border-radius: 6px; border: 0; }
.session .row:hover { background: var(--raised); }
.keys { font-size: 13px; }
.keys .key { padding: 3px 0; border: 0; }
.keys h2 { margin-bottom: 6px; }
.list { margin-top: 20px; }
.held { display: flex; align-items: center; gap: 12px; padding: 6px 8px; margin: 0 -8px; border-radius: 6px; }
.held:hover { background: var(--raised); }
.held form { flex: 1; min-width: 0; }
.edit { appearance: none; width: 100%; height: 32px; padding: 0 8px; border: 1px solid transparent; border-radius: 6px; background: none;
  color: var(--text); font: 500 14px/20px 'IBM Plex Sans', system-ui, sans-serif; outline: none; }
.edit:hover { border-color: var(--control); }
.edit:focus { border-color: var(--accent); background: var(--surface); }
.go { flex: none; width: 260px; font-size: 13px; color: var(--muted); white-space: nowrap; overflow: hidden; text-overflow: ellipsis; }
.go:hover { color: var(--accent); }
.do { flex: none; padding: 6px; border-radius: 6px; color: var(--muted); }
.do:hover { background: var(--active); color: var(--text); }
.do.none { visibility: hidden; }
.note { margin-top: 24px; font-size: 13px; color: var(--muted); }
.forget { color: var(--text); text-decoration: underline; }
.forget:hover { color: var(--w4); }
.row { display: flex; align-items: center; gap: 16px; padding: 10px 0; border-top: 1px solid var(--rule); }
.row:first-of-type { border-top: 0; }
.what { flex: 1; min-width: 0; }
.title { display: block; font-weight: 500; white-space: nowrap; overflow: hidden; text-overflow: ellipsis; }
.where { display: block; font-size: 12px; line-height: 16px; color: var(--muted); white-space: nowrap; overflow: hidden; text-overflow: ellipsis; }
.figure { flex: none; width: 64px; text-align: right; font-variant-numeric: tabular-nums; }
.when { flex: none; width: 92px; text-align: right; color: var(--muted); font-variant-numeric: tabular-nums; }
.key { display: flex; justify-content: space-between; gap: 16px; padding: 6px 0; border-top: 1px solid var(--rule); }
.key:first-of-type { border-top: 0; }
.key span { color: var(--muted); }
.empty { background: var(--raised); border-radius: 8px; padding: 10px 14px; color: var(--muted); }
.scale { display: flex; flex-wrap: wrap; gap: 8px 32px; margin: 24px 0 20px; font-size: 12px; line-height: 16px; color: var(--muted); }
.scale div { display: flex; align-items: center; gap: 10px; }
.actions { display: flex; gap: 8px; margin-top: 24px; }
.button { display: block; padding: 6px 14px; border-radius: 6px; border: 1px solid var(--control); font-weight: 500; }
.first { background: var(--text); border-color: var(--text); color: var(--surface); }
.lost { max-width: 620px; margin: 0 auto; }
.lost h1 { margin: 24px 0 8px; }
.address { color: var(--text); overflow-wrap: anywhere; }
.reason { margin-top: 16px; padding: 10px 14px; background: var(--raised); border-radius: 8px; overflow-wrap: anywhere; }
.part { margin-top: 32px; }
.part h2 { margin-bottom: 4px; }
.part > .where { white-space: normal; margin-bottom: 12px; font-size: 13px; line-height: 18px; }
.set { display: flex; align-items: center; gap: 24px; min-height: 56px; padding: 10px 0; border-top: 1px solid var(--rule); }
.set:first-of-type { border-top: 0; }
.set .title, .set .where { white-space: normal; }
.set .where { font-size: 13px; line-height: 18px; }
.seg { flex: none; display: flex; gap: 2px; padding: 2px; border: 1px solid var(--border); border-radius: 8px; background: var(--raised); }
.seg a { padding: 3px 12px; border: 1px solid transparent; border-radius: 6px; font-size: 13px; font-weight: 500; color: var(--muted); }
.seg a:hover { color: var(--text); }
.seg a.on { background: var(--surface); border-color: var(--control); color: var(--text); }
.field { flex: none; width: 320px; }
.field .edit { border-color: var(--control); font-weight: 400; }
.field .edit:hover { border-color: var(--faint); }
.field .edit:focus { border-color: var(--accent); }
.more { flex: none; padding: 5px 12px; border: 1px solid var(--control); border-radius: 6px; font-size: 13px; font-weight: 500; }
.more:hover { background: var(--raised); }
.keys.vim { max-width: 420px; margin-top: 8px; }
.refused { margin-top: 20px; padding: 10px 14px; border-radius: 8px; background: var(--raised); color: var(--w4); }
@media (max-width: 820px) {
  main { padding: 32px 20px 48px; }
  .set { flex-wrap: wrap; gap: 8px 24px; }
  .set .what { flex: 1 1 100%; }
  .field { width: 100%; }
  .columns { grid-template-columns: minmax(0, 1fr); gap: 32px; }
  .when, .go { display: none; }
  .tiles, .tiles.c3 { grid-template-columns: repeat(2, minmax(0, 1fr)); }
}
@media (max-width: 460px) { .tiles, .tiles.c3 { grid-template-columns: minmax(0, 1fr); } .told { display: block; } }
";

/// What is known about how a page arrived.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Signal {
    /// One of the browser's own pages.
    Own,
    /// On its way.
    Loading,
    /// It could not be loaded.
    Lost,
    /// It took this long.
    Took(Duration),
}

impl Signal {
    /// The class its colour comes from, and the length of its wave in pixels.
    fn wave(self) -> Option<(&'static str, f32)> {
        let Self::Took(took) = self else {
            return None;
        };
        Some(match took.as_millis() {
            0..500 => ("w1", 8.0),
            500..1500 => ("w2", 14.0),
            1500..3000 => ("w3", 22.0),
            _ => ("w4", 34.0),
        })
    }

    /// Draws the signal: a page's wavelength is how long it took to load.
    pub fn draw(self, width: f32, height: f32) -> String {
        let middle = height / 2.0;
        let class = match self {
            Self::Lost => "w4",
            Self::Took(_) => self.wave().map_or("off", |(class, _)| class),
            Self::Own | Self::Loading => "off",
        };
        let mut path = format!("M1 {middle}");
        match self.wave() {
            Some((_, length)) => {
                // A row of half waves, each bulging as far as the height allows.
                // Where there is little room there is one of them.
                let length = length.min(width - 2.0);
                let quarter = length / 4.0;
                let swing = (height - 2.0).min(length * 0.7);
                let (mut x, mut up) = (1.0, true);
                while x + 2.0 * quarter <= width - 1.0 {
                    let peak = if up { middle - swing } else { middle + swing };
                    path.push_str(&format!(
                        " Q{} {peak} {} {middle}",
                        x + quarter,
                        x + 2.0 * quarter
                    ));
                    x += 2.0 * quarter;
                    up = !up;
                }
            }
            None => path.push_str(&format!(" L{} {middle}", width - 1.0)),
        }
        format!(
            "<svg class={class} width={width} height={height} viewBox='0 0 {width} {height}' fill=none \
             stroke=currentColor stroke-width=2 stroke-linecap=round stroke-linejoin=round><path d='{path}'/></svg>"
        )
    }
}

/// A length of time as people read it: `420 ms`, `1.2 s`.
pub fn duration(value: Duration) -> String {
    if value < Duration::from_secs(1) {
        format!("{} ms", value.as_millis())
    } else {
        format!("{:.1} s", value.as_secs_f64())
    }
}

/// How long ago something was, as people say it.
pub fn ago(then: SystemTime, now: SystemTime) -> String {
    let minutes = now.duration_since(then).unwrap_or_default().as_secs() / 60;
    match minutes {
        0 => "Just now".to_owned(),
        1..60 => format!("{minutes} min ago"),
        60..120 => "1 hour ago".to_owned(),
        120..2880 => format!("{} hours ago", minutes / 60),
        _ => format!("{} days ago", minutes / 1440),
    }
}

fn page(title: &str, dark: bool, body: &str) -> String {
    let class = if dark { "dark" } else { "light" };
    format!(
        "<!doctype html><html class={class}><title>{title}</title><style>{STYLE}{PAGE_STYLE}</style><main>{body}</main>"
    )
}

/// The mark from the app's icon: one wave across the spectrum.
const MARK: &str = "<svg width=37 height=28 viewBox='0 -8 110 84' fill=none stroke-width=12 stroke-linecap=round>\
    <path class=w1 stroke=currentColor d='M8 34 C20 -10 36 -10 48 34'/>\
    <path class=w2 stroke=currentColor d='M48 34 C60 78 76 78 88 34'/>\
    <path class=w3 stroke=currentColor d='M88 34 C92 19 96 11 100 10'/></svg>";

fn row(visit: &Visit, now: SystemTime) -> String {
    let (url, title) = (escape(&visit.url), escape(&visit.title));
    let shown = escape(shown(&visit.url));
    let title = if title.is_empty() { &shown } else { &title };
    format!(
        "<a class=row href=\"{url}\">{}<span class=what><span class=title>{title}</span>\
         <span class=where>{shown}</span></span><span class=figure>{}</span><span class=when>{}</span></a>\n",
        Signal::Took(visit.took).draw(56.0, 14.0),
        duration(visit.took),
        ago(visit.at, now),
    )
}

const KEYS: &[(&str, &str)] = &[
    ("Address bar", "Cmd L"),
    ("New tab", "Cmd T"),
    ("Next tab", "Ctrl Tab"),
    ("Back, forward", "Cmd [ ]"),
    ("Keep this page", "Cmd D"),
    ("Bookmarks bar", "Cmd Shift B"),
    ("History", "Cmd Y"),
    ("Find in page", "Cmd F"),
    ("Reopen a closed tab", "Cmd Shift T"),
    ("Settings", "Cmd ,"),
    ("Link in a new tab", "Cmd click"),
];

const PLACES: &[(&str, &str)] = &[
    ("Hacker News", "https://news.ycombinator.com/"),
    ("Wikipedia", "https://en.wikipedia.org/wiki/Web_browser"),
    ("Google", "https://www.google.com/"),
];

/// What is left of an address without what every address has.
pub fn shown(url: &str) -> &str {
    let rest = url.split_once("://").map_or(url, |(_, rest)| rest);
    rest.strip_prefix("www.")
        .unwrap_or(rest)
        .trim_end_matches('/')
}

/// One line across the page, with a wave for each of the last pages as long as it took to load.
fn trace(visits: &[Visit]) -> String {
    const WIDTH: f32 = 960.0;
    const HEIGHT: f32 = 64.0;
    const MOST: usize = 16;
    // Before there are any, the scale from fast to slow.
    const SCALE: [u64; 4] = [200, 900, 2000, 4000];
    let took: Vec<Duration> = match visits {
        [] => SCALE.map(Duration::from_millis).to_vec(),
        visits => visits.iter().map(|visit| visit.took).collect(),
    };
    let took = &took[took.len().saturating_sub(MOST)..];
    let (room, middle) = (WIDTH / took.len() as f32, HEIGHT / 2.0);
    let mut paths = String::new();
    for (index, took) in took.iter().enumerate() {
        let Some((class, length)) = Signal::Took(*took).wave() else {
            continue;
        };
        // Whole waves only, so that each begins where the last one ended.
        let halves = ((room / (length * 1.5)).round() as u32).max(1) * 2;
        let step = room / halves as f32;
        let swing = (8.0 + length * 1.6).min(HEIGHT - 4.0);
        let mut x = index as f32 * room;
        let mut path = format!("M{x} {middle}");
        for half in 0..halves {
            let peak = if half % 2 == 0 {
                middle - swing
            } else {
                middle + swing
            };
            path.push_str(&format!(
                " Q{} {peak} {} {middle}",
                x + step / 2.0,
                x + step
            ));
            x += step;
        }
        paths.push_str(&format!(
            "<path class={class} stroke=currentColor d='{path}'/>"
        ));
    }
    format!(
        "<div class=trace><svg height={HEIGHT} viewBox='0 0 {WIDTH} {HEIGHT}' preserveAspectRatio=none fill=none \
         stroke-width=2 stroke-linecap=round stroke-linejoin=round>{paths}</svg></div>"
    )
}

fn tile(url: &str, title: &str, signal: Signal) -> String {
    let place = escape(shown(url));
    let title = if title.is_empty() {
        place.clone()
    } else {
        escape(title)
    };
    format!(
        "<a class=tile href=\"{}\">{}<span class=what><span class=title>{title}</span><span class=where>{place}</span></span></a>",
        escape(url),
        signal.draw(40.0, 12.0)
    )
}

/// How a page that is kept arrived the last time.
pub fn signal_of(kept: &Bookmark) -> Signal {
    kept.took.map_or(Signal::Own, Signal::Took)
}

/// The page a new tab opens on.
pub fn start(visits: &[Visit], kept: &[Bookmark], now: SystemTime, dark: bool) -> String {
    const SHOWN: usize = 5;
    const TILES: usize = 8;
    let mut recent: Vec<&Visit> = Vec::new();
    for visit in visits.iter().rev() {
        if recent.len() < SHOWN && recent.iter().all(|seen| seen.url != visit.url) {
            recent.push(visit);
        }
    }
    let told = match visits.len() {
        0 => {
            "Every page draws a wave. The longer it takes to load, the longer the wave.".to_owned()
        }
        many => {
            let total: Duration = visits.iter().map(|visit| visit.took).sum();
            let pages = if many == 1 { "page" } else { "pages" };
            format!(
                "{many} {pages} this session, {} spent loading",
                duration(total)
            )
        }
    };
    let tiles: String = match kept {
        [] => PLACES
            .iter()
            .map(|(name, url)| tile(url, name, Signal::Own))
            .collect(),
        kept => kept
            .iter()
            .take(TILES)
            .map(|page| tile(&page.url, &page.title, signal_of(page)))
            .collect(),
    };
    // Rows are filled where that can be.
    let many = if kept.is_empty() {
        PLACES.len()
    } else {
        kept.len().min(TILES)
    };
    let columns = if many % 4 != 0 && many % 3 == 0 || many == 5 {
        " c3"
    } else {
        ""
    };
    let head = match kept.len() {
        0 => "<h2>Places to start</h2><span>The star beside the address keeps a page here.</span>"
            .to_owned(),
        many if many > TILES => {
            format!("<h2>Bookmarks</h2><a href='wavelength://bookmarks'>All {many}</a>")
        }
        _ => "<h2>Bookmarks</h2><a href='wavelength://bookmarks'>Edit</a>".to_owned(),
    };
    let recent = match recent[..] {
        [] => "<div class=empty>Pages you open are listed here until the window closes.</div>"
            .to_owned(),
        _ => recent.into_iter().map(|visit| row(visit, now)).collect(),
    };
    let keys: String = KEYS
        .iter()
        .map(|(what, key)| format!("<div class=key><span>{what}</span>{key}</div>"))
        .collect();
    page(
        "New tab",
        dark,
        &format!(
            "<div class=top><div class=name>{MARK}<h1>Wavelength</h1></div><div class=links>\
             <a href='wavelength://bookmarks'>Bookmarks</a><a href='wavelength://history'>History</a>\
             <a href='wavelength://settings'>Settings</a></div></div>\
             {}<div class=told>{told}</div>\
             <div class=kept><div class=head>{head}</div><div class='tiles{columns}'>{tiles}</div></div>\
             <div class=columns><div><h2>This session</h2><div class=session>{recent}</div></div>\
             <div class=keys><h2>Keys</h2>{keys}</div></div>",
            trace(visits)
        ),
    )
}

/// The pages that are kept, to change.
pub fn bookmarks(kept: &[Bookmark], place: Option<&str>, dark: bool) -> String {
    let icon = |path: &str| {
        format!(
            "<svg width=16 height=16 viewBox='0 0 16 16' fill=none stroke=currentColor stroke-width=1.5 \
             stroke-linecap=round stroke-linejoin=round><path d='{path}'/></svg>"
        )
    };
    let (up, down) = (
        icon("M8 13 V3 M4 7 L8 3 L12 7"),
        icon("M8 3 V13 M4 9 L8 13 L12 9"),
    );
    let cross = icon("M4 4 L12 12 M12 4 L4 12");
    let rows: String = kept
        .iter()
        .enumerate()
        .map(|(index, page)| {
            let key = encode_form(&[("u".to_owned(), page.url.clone())]);
            let action = |name: &str, what: &str, icon: &str, usable: bool| {
                let none = if usable { "" } else { " none" };
                format!("<a class='do{none}' title='{what}' href=\"{ACTION}{name}?{key}\">{icon}</a>")
            };
            format!(
                "<div class=held>{}<form action='{ACTION}rename'><input type=hidden name=u value=\"{}\">\
                 <input class=edit name=t value=\"{}\" placeholder=\"{}\"></form>\
                 <a class=go href=\"{}\">{}</a>{}{}{}</div>",
                signal_of(page).draw(56.0, 14.0),
                escape(&page.url),
                escape(&page.title),
                escape(shown(&page.url)),
                escape(&page.url),
                escape(shown(&page.url)),
                action("up", "Move up", &up, index > 0),
                action("down", "Move down", &down, index + 1 < kept.len()),
                action("remove", "Remove", &cross, true),
            )
        })
        .collect();
    let list = match kept {
        [] => "<div class=empty>No pages are kept yet. The star beside the address keeps the one you are on.</div>".to_owned(),
        _ => rows,
    };
    let note = match place {
        Some(place) => format!(
            "<p class=note>Click a name to change it, then press Enter. Kept in {}, in the format other browsers import and export.</p>",
            escape(place)
        ),
        None => String::new(),
    };
    page(
        "Bookmarks",
        dark,
        &format!("<h1>Bookmarks</h1><div class=list>{list}</div>{note}"),
    )
}

/// What the addresses of changes to bookmarks start with.
pub const ACTION: &str = "wavelength://bookmarks/";

/// The address that forgets all pages that were visited.
pub const FORGET: &str = "wavelength://history/forget";

/// The address that removes the cookies and storage of all sites.
pub const SIGN_OUT: &str = "wavelength://history/clear";

/// The pages visited since the window opened, newest first, how many are remembered, and how
/// many sites there is something kept of.
pub fn history(
    visits: &[Visit],
    (known, sites): (usize, usize),
    now: SystemTime,
    dark: bool,
) -> String {
    let body = match visits.iter().max_by_key(|visit| visit.took) {
        None => "<h1>History</h1><p>This list is kept until the window closes.</p>\
                 <div class=scale></div><div class=empty>No pages have been opened yet.</div>"
            .to_owned(),
        Some(slowest) => {
            let total: Duration = visits.iter().map(|visit| visit.took).sum();
            let count = match visits.len() {
                1 => "1 page".to_owned(),
                many => format!("{many} pages"),
            };
            let host = slowest.url.split("://").last().unwrap_or_default();
            let host = host.split(['/', '?', '#']).next().unwrap_or_default();
            let rows: String = visits.iter().rev().map(|visit| row(visit, now)).collect();
            let scale: String = [
                (200, "under 0.5 s"),
                (900, "0.5 to 1.5 s"),
                (2000, "1.5 to 3 s"),
                (4000, "over 3 s"),
            ]
            .into_iter()
            .map(|(took, label)| {
                let signal = Signal::Took(Duration::from_millis(took));
                format!("<div>{}{label}</div>", signal.draw(56.0, 14.0))
            })
            .collect();
            format!(
                "<h1>History</h1><p>{count} this session, {} spent loading. Slowest: {}, {}.</p><div class=scale>{scale}</div>{rows}",
                duration(total),
                escape(host),
                duration(slowest.took),
            )
        }
    };
    let known = match known {
        0 => String::new(),
        _ => format!(
            "<p class=note>{} remembered on this computer, for finding while you type an address. \
             <a class=forget href='{FORGET}'>Forget all history</a></p>",
            match known {
                1 => "1 page is".to_owned(),
                many => format!("{many} pages are"),
            }
        ),
    };
    let sites = match sites {
        0 => String::new(),
        _ => format!(
            "<p class=note>{} kept on this computer, so that you stay signed in. \
             <a class=forget href='{SIGN_OUT}'>Clear and sign out everywhere</a></p>",
            match sites {
                1 => "Data of 1 site is".to_owned(),
                many => format!("Data of {many} sites is"),
            }
        ),
    };
    page("History", dark, &format!("{body}{known}{sites}"))
}

/// Where the settings are.
pub const SETTINGS: &str = "wavelength://settings";
/// The address that changes a setting, which the name and the value follow.
pub const SET: &str = "wavelength://settings/set";

/// What the settings page shows besides the settings themselves.
#[derive(Debug, Clone, Copy, Default)]
pub struct Told<'a> {
    /// Whether the bookmarks bar is shown when there is something on it.
    pub bar: bool,
    /// Whether this build can run scripts at all.
    pub scripts: bool,
    /// The folder downloads go to when none was chosen, as people write it.
    pub downloads: &'a str,
    /// Why the last change was not made, if it was not.
    pub refused: Option<&'a str>,
}

/// One setting: what it is called, what it does, and what changes it.
fn setting(title: &str, about: &str, control: &str) -> String {
    format!(
        "<div class=set><span class=what><span class=title>{title}</span>\
         <span class=where>{about}</span></span>{control}</div>"
    )
}

/// A row of choices of which one is made.
fn choices(name: &str, all: &[(&str, &str, bool)]) -> String {
    let links: String = all
        .iter()
        .map(|(value, label, chosen)| {
            let on = if *chosen { " class=on" } else { "" };
            format!("<a{on} href='{SET}?{name}={value}'>{label}</a>")
        })
        .collect();
    format!("<div class=seg>{links}</div>")
}

/// A choice between on and off.
fn switch(name: &str, on: bool) -> String {
    choices(name, &[("on", "On", on), ("off", "Off", !on)])
}

/// A value that is typed, and kept with Enter.
fn field(name: &str, value: &str, empty: &str) -> String {
    format!(
        "<form class=field action='{SET}'><input class=edit name={name} value=\"{}\" placeholder=\"{}\"></form>",
        escape(value),
        escape(empty)
    )
}

/// What people choose about the browser, to change.
pub fn settings(chosen: &Settings, told: Told, dark: bool) -> String {
    let themes = Theme::ALL.map(|(theme, kept, label)| (kept, label, theme == chosen.theme));
    let engines = Search::ALL.map(|(search, kept, label)| (kept, label, search == chosen.search));
    let part = |title: &str, rows: &[String]| {
        format!("<div class=part><h2>{title}</h2>{}</div>", rows.concat())
    };
    let look = [
        setting(
            "Theme",
            "System follows the appearance of this computer as it was when the window opened.",
            &choices("theme", &themes),
        ),
        setting(
            "Bookmarks bar",
            "A row of the pages you keep, under the address. Cmd Shift B shows and hides it too.",
            &switch("bar", told.bar),
        ),
    ];
    let mut browsing = vec![
        setting(
            "New tabs open",
            "An address, kept with Enter. Left empty, new tabs open the start page.",
            &field("home", &chosen.home, "Start page"),
        ),
        setting(
            "Search with",
            "Several words typed in the place of an address are looked up, and so is anything after a question mark.",
            &choices("search", &engines),
        ),
    ];
    if told.scripts {
        browsing.push(setting(
            "JavaScript",
            "Off, pages are shown as they arrive and run nothing. Many will not work.",
            &switch("scripts", !chosen.no_scripts),
        ));
    }
    let steps = Step::ALL.map(|(step, kept, label)| (kept, label, step == chosen.scroll));
    browsing.push(setting(
        "Scroll step",
        "How far the arrow keys move a page, and j and k with Vim keys.",
        &choices("scroll", &steps),
    ));
    let help: String = crate::vim::HELP
        .iter()
        .map(|(keys, what)| format!("<div class=key><span>{what}</span>{keys}</div>"))
        .collect();
    let experimental = [
        "<p class=where>Still being tried out. These may change or go away.</p>".to_owned(),
        setting(
            "Vim keys",
            "Letters move through pages and tabs while nothing is being typed.",
            &switch("vim", chosen.vim),
        ),
        setting(
            "Link letters",
            "The letters f puts over links, kept with Enter. Left empty, the usual ones.",
            &field("hints", &chosen.hints, crate::vim::LETTERS),
        ),
        format!("<div class='keys vim'>{help}</div>"),
    ];
    let private = [
        setting(
            "Remember history",
            "Pages you visit are remembered on this computer, for finding while you type an address.",
            &switch("history", !chosen.no_history),
        ),
        setting(
            "History and site data",
            "Forgetting what was visited, and signing out everywhere, are on the history page.",
            "<a class=more href='wavelength://history'>History</a>",
        ),
    ];
    let saved = [setting(
        "Save files in",
        "A folder, kept with Enter. Nothing there is ever written over.",
        &field("downloads", &chosen.downloads, told.downloads),
    )];
    let refused = match told.refused {
        Some(why) => format!("<div class=refused>{}</div>", escape(why)),
        None => String::new(),
    };
    let note = match chosen.place() {
        Some(place) => format!(
            "<p class=note>Wavelength {}. Settings are kept in {}.</p>",
            env!("CARGO_PKG_VERSION"),
            escape(&place)
        ),
        None => format!(
            "<p class=note>Wavelength {}.</p>",
            env!("CARGO_PKG_VERSION")
        ),
    };
    page(
        "Settings",
        dark,
        &format!(
            "<h1>Settings</h1><p>Changes are kept as they are made, for this window and the next.</p>{refused}{}{}{}{}{}{note}",
            part("Appearance", &look),
            part("Browsing", &browsing),
            part("Privacy", &private),
            part("Downloads", &saved),
            part("Experimental", &experimental),
        ),
    )
}

/// A wave that dies away into a flat line.
fn fading() -> String {
    let mut path = "M2 20".to_owned();
    let (mut x, mut up) = (2, true);
    for swing in [34, 25, 17, 10, 5] {
        let peak = if up { 20 - swing } else { 20 + swing };
        path.push_str(&format!(" Q{} {peak} {} 20", x + 9, x + 18));
        x += 18;
        up = !up;
    }
    path.push_str(" H198");
    format!(
        "<svg class=w4 width=200 height=40 viewBox='0 0 200 40' fill=none stroke=currentColor stroke-width=2.5 \
         stroke-linecap=round stroke-linejoin=round><path d='{path}'/></svg>"
    )
}

/// The page shown in place of one that could not be loaded.
pub fn lost(target: &str, reason: &str, dark: bool) -> String {
    // What `curl` says, without the parts about `curl`.
    let reason = reason.rsplit("curl: (").next().unwrap_or(reason);
    let reason = match reason.split_once(") ") {
        Some((code, rest)) if code.bytes().all(|b| b.is_ascii_digit()) => rest,
        _ => reason,
    };
    let (target, reason) = (escape(target), escape(reason));
    page(
        "No signal",
        dark,
        &format!(
            "<div class=lost>{}<h1>No signal from this address</h1><p class=address>{target}</p>\
             <p class=reason>{reason}</p><div class=actions><a class='button first' href=\"{target}\">Try again</a>\
             <a class=button href='wavelength://start'>Start page</a></div></div>",
            fading(),
        ),
    )
}

/// Where the page is that is shown in place of a file.
pub const FILE: &str = "wavelength://file";
/// The addresses on it that open the file, and that show where it is.
pub const OPEN: &str = "wavelength://file/open";
/// See [`OPEN`].
pub const REVEAL: &str = "wavelength://file/reveal";

/// The page shown in place of a file that cannot be shown.
pub fn file(target: &str, content_type: &str, size: usize, why: Option<Why>, dark: bool) -> String {
    let name = file_name(target);
    let is_pdf = is_pdf(target, content_type);
    let what = match why {
        Some(Why::Locked) => "This PDF needs a password, which Wavelength cannot ask for yet.",
        Some(Why::Damaged) => "This PDF is damaged, or takes too long to open.",
        _ if is_pdf => "There is nothing to show PDFs with in this build.",
        _ => "Wavelength cannot show files of this type.",
    };
    let size = match size {
        0..1_000 => format!("{size} bytes"),
        1_000..1_000_000 => format!("{} KB", size / 1_000),
        _ => format!("{:.1} MB", size as f64 / 1e6),
    };
    let mut actions = String::new();
    if target.starts_with("file://") && cfg!(target_os = "macos") {
        if is_pdf {
            actions.push_str(&format!(
                "<a class='button first' href='{OPEN}'>Open in Preview</a>"
            ));
        }
        actions.push_str(&format!(
            "<a class=button href='{REVEAL}'>Show in Finder</a>"
        ));
    }
    let title = escape(if name.is_empty() { target } else { &name });
    page(
        &title,
        dark,
        &format!(
            "<div class=lost>{}<h1>{title}</h1><p>{what} This one is {size}.</p>\
             <p class='reason address'>{}</p><div class=actions>{actions}\
             <a class=button href='wavelength://start'>Start page</a></div></div>",
            fading(),
            escape(target),
        ),
    )
}

/// The name of the file at an address.
pub fn file_name(target: &str) -> String {
    let path = target.split(['?', '#']).next().unwrap_or_default();
    percent_decode(path.rsplit('/').next().unwrap_or_default())
}

/// Whether a file is a PDF.
pub fn is_pdf(target: &str, content_type: &str) -> bool {
    let path = target.split(['?', '#']).next().unwrap_or_default();
    content_type.starts_with("application/pdf") || path.to_ascii_lowercase().ends_with(".pdf")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn files_are_told_about() {
        let html = file(
            "file:///a/My%20%3Cb%3E.pdf",
            "application/pdf",
            6_313_048,
            None,
            false,
        );
        assert!(html.contains("My &lt;b&gt;.pdf") && html.contains("6.3 MB"));
        assert_eq!(html.contains(OPEN), cfg!(target_os = "macos"));
        let html = file("file:///a/b.zip", "", 10, None, false);
        assert!(!html.contains(OPEN) && html.contains("10 bytes"));
        // What is not on this computer cannot be opened from here.
        let html = file(
            "https://a.test/b.pdf",
            "application/pdf",
            10,
            Some(Why::Locked),
            false,
        );
        assert!(!html.contains(OPEN) && !html.contains(REVEAL));
    }

    fn visit(url: &str, title: &str, millis: u64) -> Visit {
        Visit {
            url: url.to_owned(),
            title: title.to_owned(),
            took: Duration::from_millis(millis),
            at: SystemTime::UNIX_EPOCH,
        }
    }

    #[test]
    fn the_history_lists_visits_newest_first_and_escapes_them() {
        let visits = [
            visit("https://example.com/?a=1&b=2", "First <page>", 250),
            visit("https://second.example/", "", 1250),
        ];
        let html = history(&visits, (2, 1), SystemTime::UNIX_EPOCH, false);
        let first = html.find("title>First &lt;page&gt;");
        let second = html.find("title>second.example");
        assert!(
            first.is_some() && second.is_some() && second < first,
            "{html}"
        );
        assert!(html.contains("href=\"https://example.com/?a=1&amp;b=2\""));
        assert!(html.contains("2 pages this session, 1.5 s spent loading"));
        assert!(html.contains("Slowest: second.example, 1.2 s"));
        assert!(html.contains("2 pages are remembered") && html.contains(FORGET));
        assert!(html.contains("Data of 1 site is") && html.contains(SIGN_OUT));
        let empty = history(&[], (0, 0), SystemTime::UNIX_EPOCH, false);
        assert!(
            empty.contains("No pages have been opened")
                && !empty.contains(FORGET)
                && !empty.contains(SIGN_OUT)
        );
    }

    #[test]
    fn the_start_page_lists_each_page_once() {
        let visits = [
            visit("https://a.test/", "Old", 10),
            visit("https://b.test/", "Other", 10),
            visit("https://a.test/", "New", 10),
        ];
        let html = start(&visits, &[], SystemTime::UNIX_EPOCH, true);
        assert!(html.contains("New") && !html.contains("Old"));
        assert!(html.contains("3 pages this session"));
        assert!(start(&[], &[], SystemTime::UNIX_EPOCH, true).contains("class=empty"));
    }

    fn kept(url: &str, title: &str) -> Bookmark {
        Bookmark {
            url: url.to_owned(),
            title: title.to_owned(),
            added: 0,
            took: Some(Duration::from_millis(700)),
        }
    }

    #[test]
    fn bookmarks_are_shown_and_can_be_changed() {
        let list = [
            kept("https://a.test/?x=1&y=2", "<i>A"),
            kept("https://www.b.test/", ""),
        ];
        let html = start(&[], &list, SystemTime::UNIX_EPOCH, true);
        assert!(html.contains("&lt;i&gt;A") && html.contains(">b.test<"));
        assert!(!html.contains("Places to start"));
        let html = bookmarks(&list, Some("/a/b"), true);
        let remove = "wavelength://bookmarks/remove?u=https%3A%2F%2Fa.test%2F%3Fx%3D1%26y%3D2";
        assert!(html.contains(remove), "{html}");
        assert!(bookmarks(&[], None, true).contains("class=empty"));
    }

    #[test]
    fn settings_show_what_is_chosen_and_how_to_change_it() {
        let mut chosen = Settings::at(None);
        let told = Told {
            bar: true,
            scripts: true,
            downloads: "~/Downloads",
            refused: None,
        };
        let html = settings(&chosen, told, false);
        assert!(html.contains("<a class=on href='wavelength://settings/set?theme=system'>"));
        assert!(html.contains("<a href='wavelength://settings/set?theme=dark'>"));
        assert!(html.contains("<a class=on href='wavelength://settings/set?bar=on'>"));
        assert!(html.contains("placeholder=\"~/Downloads\"") && !html.contains("class=refused"));
        chosen.set("theme", "dark");
        chosen.set("home", "a.test/\"><b>");
        chosen.set("scripts", "off");
        let told = Told {
            scripts: true,
            refused: Some("<i>No"),
            ..Told::default()
        };
        let html = settings(&chosen, told, true);
        assert!(html.contains("<a class=on href='wavelength://settings/set?theme=dark'>"));
        assert!(html.contains("<a class=on href='wavelength://settings/set?scripts=off'>"));
        assert!(html.contains("<a class=on href='wavelength://settings/set?bar=off'>"));
        assert!(
            html.contains("&lt;i&gt;No") && !html.contains("<b>"),
            "{html}"
        );
        // A build without scripts does not offer to turn them off.
        let html = settings(&chosen, Told::default(), true);
        assert!(!html.contains("JavaScript"));
        assert!(html.contains("<a class=on href='wavelength://settings/set?vim=off'>"));
        assert!(html.contains("<a class=on href='wavelength://settings/set?scroll=medium'>"));
        assert!(html.contains("Follow a link, in a new tab"));
        // Vim keys are still being tried out; how far a page scrolls is not.
        let (before, tried) = html.split_once("<h2>Experimental</h2>").unwrap_or_default();
        assert!(tried.contains("set?vim=off") && !before.contains("set?vim="));
        assert!(before.contains("set?scroll=medium") && !tried.contains("set?scroll="));
    }

    #[test]
    fn a_failure_cannot_write_markup() {
        let html = lost("https://x.test/\"><script>", "<b>no</b>", false);
        assert!(!html.contains("<script>") && !html.contains("<b>no"));
        let html = lost(
            "x",
            "could not load x: curl: (6) Could not resolve host: x",
            false,
        );
        assert!(html.contains("<p class=reason>Could not resolve host: x</p>"));
    }

    #[test]
    #[ignore = "writes pages to WAVELENGTH_STATES for looking at"]
    fn every_page_can_be_looked_at() -> std::io::Result<()> {
        let folder = std::env::var("WAVELENGTH_STATES").map_err(std::io::Error::other)?;
        let now = SystemTime::now();
        let at = |minutes: u64, mut visit: Visit| {
            visit.at = now - Duration::from_secs(60 * minutes);
            visit
        };
        let visits = [
            at(
                95,
                visit(
                    "https://en.wikipedia.org/wiki/Wavelength",
                    "Wavelength - Wikipedia",
                    923,
                ),
            ),
            at(
                41,
                visit(
                    "https://www.rust-lang.org/",
                    "Rust Programming Language",
                    410,
                ),
            ),
            at(12, visit("https://archive.org/", "Internet Archive", 4210)),
            at(
                0,
                visit("https://news.ycombinator.com/", "Hacker News", 1840),
            ),
        ];
        let mut list = vec![
            kept("https://news.ycombinator.com/", "Hacker News"),
            kept("https://www.rust-lang.org/", "Rust Programming Language"),
            kept("http://localhost:61000/?path=/story/a", "Storybook"),
            kept(
                "https://en.wikipedia.org/wiki/Wavelength",
                "Wavelength - Wikipedia",
            ),
            kept("https://archive.org/", "Internet Archive"),
            kept("https://www.google.com/", ""),
        ];
        for (index, page) in list.iter_mut().enumerate() {
            let took = [1840, 410, 456, 923, 4210, 0][index];
            page.took = (took > 0).then(|| Duration::from_millis(took));
        }
        let font = concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/assets/fonts/ibm-plex-sans-latin.woff2"
        );
        std::fs::copy(font, format!("{folder}/plex.woff2"))?;
        for (theme, dark) in [("light", false), ("dark", true)] {
            for (name, html) in [
                ("start", start(&visits, &list, now, dark)),
                ("empty", start(&[], &[], now, dark)),
                (
                    "bookmarks",
                    bookmarks(
                        &list,
                        Some("~/Library/Application Support/Wavelength/bookmarks.html"),
                        dark,
                    ),
                ),
                ("history", history(&visits, (48, 9), now, dark)),
                (
                    "settings",
                    settings(
                        &Settings::at(None),
                        Told {
                            bar: true,
                            scripts: true,
                            downloads: "~/Downloads",
                            refused: Some("There is no folder at ~/Nowhere."),
                        },
                        dark,
                    ),
                ),
                (
                    "lost",
                    lost("http://nothing.invalid/", "Could not resolve host", dark),
                ),
            ] {
                let html = html.replace(FONT_URL, "plex.woff2");
                std::fs::write(format!("{folder}/{theme}-{name}.html"), html)?;
            }
        }
        Ok(())
    }

    #[test]
    fn slower_pages_have_longer_waves() {
        let lengths: Vec<f32> = [100, 600, 2000, 9000]
            .into_iter()
            .filter_map(|millis| Signal::Took(Duration::from_millis(millis)).wave())
            .map(|(_, length)| length)
            .collect();
        assert_eq!(lengths.len(), 4);
        assert!(lengths.is_sorted_by(|a, b| a < b));
        assert_eq!(duration(Duration::from_millis(420)), "420 ms");
        assert_eq!(duration(Duration::from_millis(1240)), "1.2 s");
    }
}
