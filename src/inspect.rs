//! A small developer console: what the page's scripts wrote and what went wrong in them, a
//! line to run scripts on the page from, and a look at one element at a time, picked by
//! pressing on it. Also the menu a right click on a page opens, which leads here.
//!
//! The console is drawn as a page of its own beside the page it is about, as Atlas is.

use crate::error::Result;
use crate::image::Image;
use crate::page::{Page, Viewport};
use crate::pages::{self, FONT, STYLE};
use crate::session::escape;

/// What addresses on the console start with: links and forms there are commands.
pub const COMMAND: &str = "wavelength://inspect/";
/// The most lines kept.
const MOST: usize = 500;
/// The longest a line is shown.
const LONGEST: usize = 4000;

/// A script that describes the element `$0` names, a line for each thing with tabs between
/// its parts.
pub const DESCRIBE: &str = "(() => { const e = globalThis.$0; if (!e || !e.getBoundingClientRect) return '';
  const r = e.getBoundingClientRect(), s = getComputedStyle(e);
  const clean = (t) => String(t).replace(/[\\t\\n\\r]+/g, ' ').slice(0, 300);
  const name = e.localName + (e.id ? '#' + e.id : '') + [...e.classList].slice(0, 4).map((c) => '.' + c).join('');
  const out = ['name\\t' + clean(name), 'box\\t' + [r.x + (window.scrollX || 0), r.y + (window.scrollY || 0), r.width, r.height].join(' ')];
  for (const a of e.attributes) out.push('attr\\t' + clean(a.name) + '\\t' + clean(a.value));
  for (const p of 'display position box-sizing width height margin-top margin-right margin-bottom margin-left padding-top padding-right padding-bottom padding-left color background-color font-family font-size font-weight line-height text-align overflow-x overflow-y opacity visibility z-index flex-direction justify-content align-items'.split(' ')) {
    const v = s.getPropertyValue(p); if (v) out.push('style\\t' + p + '\\t' + clean(v)); }
  out.push('text\\t' + clean((e.textContent || '').trim()).slice(0, 160));
  return out.join('\\n'); })()";

/// What a line of the console is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Kind {
    Log,
    Warning,
    Error,
    Asked,
    Answer,
}

/// The element being looked at.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Picked {
    /// Its name, as a selector would have it.
    pub name: String,
    /// Where it is on the page: left, top, width and height.
    pub rect: (f32, f32, f32, f32),
    attributes: Vec<(String, String)>,
    styles: Vec<(String, String)>,
    text: String,
}

impl Picked {
    /// Reads what [`DESCRIBE`] wrote.
    pub fn read(described: &str) -> Option<Self> {
        let mut picked = Self::default();
        for line in described.lines() {
            let mut parts = line.splitn(3, '\t');
            let (kind, first) = (parts.next()?, parts.next().unwrap_or_default());
            let second = parts.next().unwrap_or_default().to_owned();
            match kind {
                "name" => picked.name = first.to_owned(),
                "box" => {
                    let mut numbers = first.split(' ').map(|n| n.parse().unwrap_or(0.0));
                    let mut next = || numbers.next().unwrap_or(0.0);
                    picked.rect = (next(), next(), next(), next());
                }
                "attr" => picked.attributes.push((first.to_owned(), second)),
                "style" => picked.styles.push((first.to_owned(), second)),
                "text" => picked.text = first.to_owned(),
                _ => {}
            }
        }
        (!picked.name.is_empty()).then_some(picked)
    }
}

/// The console of the page being shown.
#[derive(Default)]
pub struct Inspector {
    /// Whether it is shown beside the page.
    pub open: bool,
    /// Whether the next press on the page picks an element instead of pressing it.
    pub picking: bool,
    /// The element being looked at.
    pub picked: Option<Picked>,
    /// What is typed on its line and not yet run.
    pub draft: String,
    lines: Vec<(Kind, String)>,
}

impl Inspector {
    /// Adds a line the page wrote to its console.
    pub fn log(&mut self, line: &str) {
        let kind = match line {
            _ if line.starts_with("error") || line.starts_with("unhandled rejection") => {
                Kind::Error
            }
            _ if line.starts_with("warning") => Kind::Warning,
            _ => Kind::Log,
        };
        self.add(kind, line);
    }

    /// Adds what is being run.
    pub fn asked(&mut self, source: &str) {
        self.add(Kind::Asked, source);
    }

    /// Adds what came of what was run.
    pub fn answered(&mut self, outcome: std::result::Result<String, String>) {
        match outcome {
            Ok(value) => self.add(Kind::Answer, &value),
            Err(error) => self.add(Kind::Error, &error),
        }
    }

    /// Says something of its own, as when a page has no scripts to run.
    pub fn say(&mut self, text: &str) {
        self.add(Kind::Warning, text);
    }

    fn add(&mut self, kind: Kind, text: &str) {
        let mut text: String = text.chars().take(LONGEST).collect();
        if text.is_empty() {
            text.push(' ');
        }
        if self.lines.len() == MOST {
            self.lines.remove(0);
        }
        self.lines.push((kind, text));
    }

    /// Forgets every line.
    pub fn clear(&mut self) {
        self.lines.clear();
    }

    /// The console as a page.
    pub fn panel(&self, dark: bool) -> String {
        let class = if dark { "dark" } else { "light" };
        let mut lines = String::new();
        for (kind, text) in &self.lines {
            let (class, mark) = match kind {
                Kind::Log => ("", ""),
                Kind::Warning => (" warning", ""),
                Kind::Error => (" error", ""),
                Kind::Asked => (" asked", "&rsaquo; "),
                Kind::Answer => (" answer", "&lsaquo; "),
            };
            lines.push_str(&format!(
                "<div class='line{class}'>{mark}{}</div>",
                escape(text)
            ));
        }
        if self.lines.is_empty() {
            lines.push_str(
                "<div class='line hint'>What the page logs shows here. Type below to run a \
                 script on the page; $0 is the element picked with Inspect.</div>",
            );
        }
        let picked = self.picked.as_ref().map_or(String::new(), |picked| {
            let (_, _, width, height) = picked.rect;
            let mut rows = String::new();
            for (name, value) in &picked.attributes {
                rows.push_str(&format!(
                    "<div class=row><span class=key>{}</span><span class=value>{}</span></div>",
                    escape(name),
                    escape(value)
                ));
            }
            let mut styles = String::new();
            for (name, value) in &picked.styles {
                styles.push_str(&format!(
                    "<div class=row><span class=key>{}</span><span class=value>{}</span></div>",
                    escape(name),
                    escape(value)
                ));
            }
            let text = match picked.text.is_empty() {
                true => String::new(),
                false => format!("<div class=said>{}</div>", escape(&picked.text)),
            };
            format!(
                "<section class=picked><div class=name>{}<span class=size>{} &times; {}</span></div>{text}\
                 <div class=part>Attributes</div>{}<div class=part>Computed style</div>{styles}</section>",
                escape(&picked.name),
                width.round(),
                height.round(),
                if rows.is_empty() { "<div class='row none'>none</div>" } else { &rows },
            )
        });
        let picking = if self.picking { " on" } else { "" };
        format!(
            "<!doctype html><html class={class}><style>{STYLE}{PANEL_STYLE}</style><body>\
             <header><b>Console</b><span class=grow></span>\
             <a class='tool{picking}' href='{COMMAND}pick'>Inspect</a>\
             <a class=tool href='{COMMAND}clear'>Clear</a>\
             <a class=tool href='{COMMAND}close'>Close</a></header>\
             {picked}<div class=log>{lines}</div>\
             <form action='{COMMAND}run'><span class=prompt>&rsaquo;</span>\
             <input class=text name=code value=\"{}\" placeholder='Run JavaScript on the page' autocomplete=off></form>\
             </body>",
            escape(&self.draft)
        )
    }
}

const PANEL_STYLE: &str = "
html { background: var(--surface); }
body { font-size: 12px; line-height: 17px; padding-bottom: 8px; }
header { display: flex; align-items: center; gap: 4px; height: 36px; padding: 0 8px 0 12px; border-bottom: 1px solid var(--rule); font-size: 13px; }
.grow { flex: 1; }
.tool { padding: 3px 8px; border-radius: 6px; color: var(--muted); }
.tool.on { background: var(--mark); color: var(--text); }
.picked { padding: 8px 12px; border-bottom: 1px solid var(--rule); }
.name { font: 12px/17px ui-monospace, Menlo, monospace; color: var(--accent); overflow-wrap: anywhere; }
.size { color: var(--muted); margin-left: 8px; }
.said { color: var(--muted); margin-top: 2px; overflow-wrap: anywhere; }
.part { margin-top: 8px; font-weight: 600; color: var(--muted); }
.row { display: flex; gap: 8px; font: 11px/16px ui-monospace, Menlo, monospace; }
.row.none { color: var(--faint); }
.key { flex: none; width: 118px; color: var(--w3); overflow: hidden; }
.value { flex: 1; min-width: 0; overflow-wrap: anywhere; }
.log { padding: 4px 0; }
.line { padding: 2px 12px; border-bottom: 1px solid var(--rule); font: 11px/16px ui-monospace, Menlo, monospace; white-space: pre-wrap; overflow-wrap: anywhere; }
.line.error { color: var(--w4); }
.line.warning { color: var(--w3); }
.line.asked { color: var(--accent); }
.line.answer { color: var(--muted); }
.line.hint { color: var(--faint); font: inherit; white-space: normal; border: 0; }
form { display: flex; align-items: center; gap: 6px; margin: 4px 8px; padding: 2px 6px; border: 1px solid transparent; border-radius: 7px; }
form:focus-within { border-color: var(--accent); background: var(--raised); }
.prompt { flex: none; color: var(--accent); font: 13px/17px ui-monospace, Menlo, monospace; }
input.text { flex: 1; min-width: 0; appearance: none; outline: none; height: 24px; padding: 0; border: 0; background: none; color: var(--text); font: 11px/16px ui-monospace, Menlo, monospace; }
input.text::placeholder { color: var(--faint); }
";

/// What the menu of a right click offers.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Choice {
    /// The page before.
    Back,
    /// The page after.
    Forward,
    /// The page again.
    Reload,
    /// A look at what was pressed on.
    Inspect,
    /// The console.
    Console,
}

const CHOICES: [(Choice, &str); 5] = [
    (Choice::Back, "Back"),
    (Choice::Forward, "Forward"),
    (Choice::Reload, "Reload"),
    (Choice::Inspect, "Inspect"),
    (Choice::Console, "Open console"),
];
const ROW: u32 = 28;
const EDGE: u32 = 5;
/// The size of the menu, in CSS pixels.
pub const MENU_SIZE: (u32, u32) = (176, CHOICES.len() as u32 * ROW + 2 * EDGE);
/// The radius of its corners.
pub const MENU_RADIUS: f32 = 8.0;

const MENU_STYLE: &str = "
html { background: var(--ground); }
body { width: 176px; height: 150px; padding: 4px; background: var(--surface); border: 1px solid var(--control); border-radius: 8px; overflow: hidden; font-size: 13px; }
.item { height: 28px; padding: 4px 10px; border-radius: 5px; }
.item.over { background: var(--accent); color: var(--surface); }
";

/// The menu, drawn when what it shows changes.
pub struct Menu {
    page: Page,
    shown: Option<Option<Choice>>,
    drawn: Option<(u32, Image)>,
}

impl Menu {
    /// A menu that is not shown yet.
    pub fn new(dark: bool) -> Self {
        let class = if dark { "dark" } else { "light" };
        let html = format!(
            "<!doctype html><html class={class}><style>{STYLE}{MENU_STYLE}</style><body></body>"
        );
        let viewport = Viewport {
            width: MENU_SIZE.0,
            height: MENU_SIZE.1,
        };
        let mut loader = |url: &str| (url == pages::FONT_URL).then(|| FONT.to_vec());
        Self {
            page: Page::open(&html, "wavelength://window", viewport, &mut loader),
            shown: None,
            drawn: None,
        }
    }

    /// Shows the menu with the mouse over one of its choices, or hides it. Returns whether
    /// that changed anything.
    pub fn show(&mut self, state: Option<Option<Choice>>) -> Result<bool> {
        if self.shown == state {
            return Ok(false);
        }
        if let Some(over) = state {
            let mut body = String::new();
            for (choice, name) in CHOICES {
                let class = if over == Some(choice) { " over" } else { "" };
                body.push_str(&format!("<div class='item{class}'>{name}</div>"));
            }
            if let Some(node) = self.page.select("body")?.first().copied() {
                self.page.mutate(|doc| doc.set_inner_html(node, &body));
            }
        }
        self.shown = state;
        self.drawn = None;
        Ok(true)
    }

    /// Whether it is shown.
    pub fn is_shown(&self) -> bool {
        self.shown.is_some()
    }

    /// What is at a point of the menu.
    pub fn choice_at(y: f32) -> Option<Choice> {
        let row = ((y - EDGE as f32) / ROW as f32).floor();
        (row >= 0.0)
            .then(|| CHOICES.get(row as usize))?
            .map(|(choice, _)| *choice)
    }

    /// The menu as a picture, with `scale` pixels to a CSS pixel.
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
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_console_shows_what_was_logged_run_and_picked() {
        let mut inspector = Inspector::default();
        assert!(inspector.panel(false).contains("What the page logs"));
        inspector.log("error: TypeError: <b> is not a function");
        inspector.log("hello");
        inspector.asked("1 + 1");
        inspector.answered(Ok("2".to_owned()));
        inspector.answered(Err("ReferenceError: x is not defined".to_owned()));
        inspector.draft = "a \"quoted\" draft".to_owned();
        inspector.picked = Picked::read(
            "name\tdiv#a.b\nbox\t10 20.5 300 40\nattr\tid\ta\nstyle\tdisplay\tblock\ntext\tHi <there>",
        );
        let picked = inspector.picked.clone().unwrap_or_default();
        assert_eq!(picked.rect, (10.0, 20.5, 300.0, 40.0));
        let html = inspector.panel(true);
        for part in [
            "<div class='line error'>error: TypeError: &lt;b&gt; is not a function</div>",
            "<div class='line'>hello</div>",
            "<div class='line asked'>&rsaquo; 1 + 1</div>",
            "<div class='line answer'>&lsaquo; 2</div>",
            "<div class='line error'>ReferenceError: x is not defined</div>",
            "div#a.b<span class=size>300 &times; 40</span>",
            "<span class=key>display</span><span class=value>block</span>",
            "Hi &lt;there&gt;",
            "value=\"a &quot;quoted&quot; draft\"",
        ] {
            assert!(html.contains(part), "{part}\n{html}");
        }
        assert_eq!(Picked::read(""), None);
        inspector.clear();
        assert!(inspector.panel(false).contains("What the page logs"));
    }

    #[test]
    fn the_menu_knows_what_is_at_each_of_its_rows() {
        assert_eq!(Menu::choice_at(2.0), None);
        assert_eq!(Menu::choice_at(6.0), Some(Choice::Back));
        assert_eq!(Menu::choice_at(5.0 + 28.0 * 3.5), Some(Choice::Inspect));
        assert_eq!(Menu::choice_at(5.0 + 28.0 * 5.0), None);
        let mut menu = Menu::new(false);
        assert!(menu.show(Some(Some(Choice::Inspect))).unwrap_or(false));
        assert!(!menu.show(Some(Some(Choice::Inspect))).unwrap_or(true));
        assert_eq!(menu.image(1).width(), MENU_SIZE.0);
        assert!(menu.show(None).unwrap_or(false) && !menu.is_shown());
    }
}
