//! The browser's own pages: the start page, the session's history and the page
//! shown when another one cannot be loaded. They are drawn by the engine like
//! any other page, and share one look with the window around them.

use std::time::{Duration, SystemTime};

use crate::session::{Visit, escape};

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
main { max-width: 960px; margin: 0 auto; padding: 56px 32px 64px; }
h1 { font-size: 22px; line-height: 28px; font-weight: 600; margin: 0 0 4px; letter-spacing: -0.01em; }
h2 { font-size: 16px; line-height: 24px; font-weight: 600; margin: 0 0 8px; }
p { margin: 0; color: var(--muted); }
.name { display: flex; align-items: center; gap: 14px; margin-bottom: 6px; }
.name h1 { margin: 0; }
.columns { display: grid; grid-template-columns: minmax(0, 1fr) 280px; gap: 56px; margin-top: 40px; }
.group + .group { margin-top: 32px; }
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
@media (max-width: 820px) {
  main { padding: 32px 20px 48px; }
  .columns { grid-template-columns: minmax(0, 1fr); gap: 32px; }
  .when { display: none; }
}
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

fn ago(then: SystemTime, now: SystemTime) -> String {
    let minutes = now.duration_since(then).unwrap_or_default().as_secs() / 60;
    match minutes {
        0 => "Just now".to_owned(),
        1..60 => format!("{minutes} min ago"),
        60..120 => "1 hour ago".to_owned(),
        _ => format!("{} hours ago", minutes / 60),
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
    let title = if title.is_empty() { &url } else { &title };
    let shown = url
        .strip_prefix("https://")
        .or_else(|| url.strip_prefix("http://"))
        .unwrap_or(&url)
        .trim_end_matches('/');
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
    ("Close tab", "Cmd W"),
    ("Next tab", "Ctrl Tab"),
    ("Back, forward", "Cmd [ ]"),
    ("Reload", "Cmd R"),
    ("History", "Cmd Y"),
    ("Link in a new tab", "Cmd click"),
];

const PLACES: &[(&str, &str)] = &[
    ("Hacker News", "https://news.ycombinator.com/"),
    ("Wikipedia", "https://en.wikipedia.org/wiki/Web_browser"),
    ("Google", "https://www.google.com/"),
];

/// The page a new tab opens on.
pub fn start(visits: &[Visit], now: SystemTime, dark: bool) -> String {
    const SHOWN: usize = 6;
    let mut recent: Vec<&Visit> = Vec::new();
    for visit in visits.iter().rev() {
        if recent.len() < SHOWN && recent.iter().all(|seen| seen.url != visit.url) {
            recent.push(visit);
        }
    }
    let recent = if recent.is_empty() {
        "<div class=empty>Pages you open are listed here until the window closes.</div>".to_owned()
    } else {
        recent.into_iter().map(|visit| row(visit, now)).collect()
    };
    let places: String = PLACES
        .iter()
        .map(|(name, url)| {
            format!(
                "<a class=row href='{url}'>{}<span class=what><span class=title>{name}</span>\
                 <span class=where>{}</span></span></a>",
                Signal::Own.draw(56.0, 14.0),
                url.trim_start_matches("https://").trim_end_matches('/')
            )
        })
        .collect();
    let keys: String = KEYS
        .iter()
        .map(|(what, key)| format!("<div class=key><span>{what}</span>{key}</div>"))
        .collect();
    page(
        "New tab",
        dark,
        &format!(
            "<div class=name>{MARK}<h1>Wavelength</h1></div>\
             <p>Type an address above to go somewhere. The longer a page takes to load, the longer its wave.</p>\
             <div class=columns><div><div class=group><h2>This session</h2>{recent}</div>\
             <div class=group><h2>Places to start</h2>{places}</div></div>\
             <div><h2>Keys</h2>{keys}</div></div>"
        ),
    )
}

/// The pages visited since the window opened, newest first.
pub fn history(visits: &[Visit], now: SystemTime, dark: bool) -> String {
    let body = match visits.iter().max_by_key(|visit| visit.took) {
        None => "<h1>History</h1><p>Kept until the window closes.</p>\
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
    page("History", dark, &body)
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

#[cfg(test)]
mod tests {
    use super::*;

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
        let html = history(&visits, SystemTime::UNIX_EPOCH, false);
        let first = html.find("title>First &lt;page&gt;");
        let second = html.find("title>https://second.example/");
        assert!(
            first.is_some() && second.is_some() && second < first,
            "{html}"
        );
        assert!(html.contains("href=\"https://example.com/?a=1&amp;b=2\""));
        assert!(html.contains("2 pages this session, 1.5 s spent loading"));
        assert!(html.contains("Slowest: second.example, 1.2 s"));
        assert!(history(&[], SystemTime::UNIX_EPOCH, false).contains("No pages have been opened"));
    }

    #[test]
    fn the_start_page_lists_each_page_once() {
        let visits = [
            visit("https://a.test/", "Old", 10),
            visit("https://b.test/", "Other", 10),
            visit("https://a.test/", "New", 10),
        ];
        let html = start(&visits, SystemTime::UNIX_EPOCH, true);
        assert!(html.contains("New") && !html.contains("Old"));
        assert!(start(&[], SystemTime::UNIX_EPOCH, true).contains("class=empty"));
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
        let font = concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/assets/fonts/ibm-plex-sans-latin.woff2"
        );
        std::fs::copy(font, format!("{folder}/plex.woff2"))?;
        for (theme, dark) in [("light", false), ("dark", true)] {
            for (name, html) in [
                ("start", start(&visits, now, dark)),
                ("empty", start(&[], now, dark)),
                ("history", history(&visits, now, dark)),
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
