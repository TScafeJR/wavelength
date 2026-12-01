//! Finding text on a page: where each match of what was typed is, and the bar it is typed in.
//!
//! Text is compared as it reads, without regard to case, with any run of spaces and line
//! breaks counting as one space, so that what is typed matches across the elements text is
//! split into.

use std::cmp::Ordering;
use std::collections::HashMap;

use crate::dom::{NodeData, NodeId};
use crate::edit::Selection;
use crate::engine::layout::inline::raw_offset;
use crate::engine::layout::{BoxFragment, Fragment, TextFragment};
use crate::engine::marking::TextPoint;
use crate::error::Result;
use crate::image::Image;
use crate::page::{Page, Viewport};
use crate::pages::{self, FONT, STYLE};
use crate::session::escape;

/// The most matches that are found.
pub const MOST: usize = 1000;
/// The size of the bar, in CSS pixels.
pub const SIZE: (u32, u32) = (380, 44);
/// The radius of its corners.
pub const RADIUS: f32 = 10.0;

/// A match on the page.
#[derive(Debug, Clone, PartialEq)]
pub struct Found {
    /// Where it starts in the page's text.
    pub from: TextPoint,
    /// Where it ends.
    pub to: TextPoint,
    /// Where it is drawn on the page, a box for each piece of text it is in: left, top, width
    /// and height.
    pub rects: Vec<(f32, f32, f32, f32)>,
}

impl Found {
    /// How far down the page it starts.
    pub fn top(&self) -> f32 {
        self.rects
            .iter()
            .map(|rect| rect.1)
            .fold(f32::MAX, f32::min)
    }

    /// How far down the page it ends.
    pub fn bottom(&self) -> f32 {
        let bottoms = self.rects.iter().map(|rect| rect.1 + rect.3);
        bottoms.fold(f32::MIN, f32::max)
    }
}

/// A character as it is compared: in lower case, and any space as a plain one.
fn fold(c: char) -> char {
    match c.is_whitespace() {
        true => ' ',
        false => c.to_lowercase().next().unwrap_or(c),
    }
}

/// The pieces of text that are drawn, by their text node, with the block each is in.
fn pieces<'a>(
    frag: &'a BoxFragment,
    block: NodeId,
    out: &mut HashMap<NodeId, (NodeId, Vec<&'a TextFragment>)>,
) {
    for child in &frag.children {
        match child {
            Fragment::Text(text) if text.style.visible => {
                out.entry(text.node)
                    .or_insert((block, Vec::new()))
                    .1
                    .push(text);
            }
            Fragment::Text(_) => {}
            Fragment::Box(child) => {
                let inline = child.style.display.is_inline_level();
                pieces(child, if inline { block } else { child.node }, out);
            }
        }
    }
}

/// Where each glyph of a piece of text starts in its node's text, and how far in pixels from
/// the left of the piece; and the same of its end. Worked out once for each piece, as finding
/// asks of many matches in the same text.
fn places(raw: &str, piece: &TextFragment) -> Vec<(usize, f32)> {
    let glyphs = &piece.shaped.glyphs;
    let shown = &glyphs[piece.glyphs.0..piece.glyphs.1];
    let at = |cluster: usize| raw_offset(raw, piece.offset, &piece.style, cluster);
    let mut x = 0.0;
    let mut places = Vec::with_capacity(shown.len() + 1);
    for glyph in shown {
        places.push((at(glyph.cluster as usize), x));
        x += glyph.advance;
    }
    let end = piece
        .glyphs
        .1
        .checked_sub(1)
        .filter(|_| !shown.is_empty())
        .map_or(0, |last| {
            let start = glyphs[last].cluster;
            let after = glyphs[last..].iter().find(|glyph| glyph.cluster > start);
            after.map_or(piece.shaped.text.len(), |glyph| glyph.cluster as usize)
        });
    places.push((at(end), x));
    places
}

/// The part of a piece that shows a range of its node's text, from and to which pixel from
/// its left.
fn extent(places: &[(usize, f32)], (start, end): (usize, usize)) -> Option<(f32, f32)> {
    let inside = |window: &&[(usize, f32)]| window[0].0 >= start && window[0].0 < end;
    let mut chosen = places.windows(2).filter(inside);
    let first = chosen.next()?;
    let last = chosen.next_back().unwrap_or(first);
    Some((first[0].1, last[1].1))
}

/// Every match of what was typed on a page, from the top, as many as [`MOST`].
pub fn search(page: &Page, query: &str) -> Vec<Found> {
    let mut needle: Vec<char> = Vec::new();
    for c in query.trim().chars().map(fold) {
        if c != ' ' || needle.last() != Some(&' ') {
            needle.push(c);
        }
    }
    let (Some(root), false) = (page.fragments(), needle.is_empty()) else {
        return Vec::new();
    };
    let doc = page.document();
    let mut drawn = HashMap::new();
    pieces(root, root.node, &mut drawn);

    // The page's text as it reads, with where each character came from: which of the nodes
    // in `order`, and where in its text. A block ends in a break that nothing typed matches.
    let mut order: Vec<(&str, &[&TextFragment])> = Vec::new();
    let mut text: Vec<char> = Vec::new();
    let mut from: Vec<(usize, usize, usize)> = Vec::new();
    let mut last_block = None;
    for node in doc.flat_subtree(doc.root()) {
        let (Some((block, shown)), NodeData::Text(raw)) = (drawn.get(&node), &doc.node(node).data)
        else {
            continue;
        };
        let index = order.len();
        order.push((raw.as_str(), shown.as_slice()));
        if last_block.is_some_and(|last| last != *block) && !text.is_empty() {
            if text.last() == Some(&' ') {
                text.pop();
                from.pop();
            }
            text.push('\n');
            from.push((index, 0, 0));
        }
        last_block = Some(*block);
        for (offset, c) in raw.char_indices() {
            let c = fold(c);
            if c == ' ' && matches!(text.last(), Some(' ' | '\n') | None) {
                continue;
            }
            text.push(c);
            from.push((index, offset, offset + c.len_utf8().max(1)));
        }
    }

    let mut known: HashMap<(usize, usize), Vec<(usize, f32)>> = HashMap::new();
    let mut found = Vec::new();
    let mut at = 0;
    while at + needle.len() <= text.len() && found.len() < MOST {
        if text[at] != needle[0] || text[at..at + needle.len()] != needle[..] {
            at += 1;
            continue;
        }
        let (first, last) = (from[at], from[at + needle.len() - 1]);
        let mut rects = Vec::new();
        for (index, &(raw, shown)) in order.iter().enumerate().take(last.0 + 1).skip(first.0) {
            let start = if index == first.0 { first.1 } else { 0 };
            let end = if index == last.0 {
                end_of(raw, last.1)
            } else {
                raw.len()
            };
            for (number, piece) in shown.iter().enumerate() {
                let places = known
                    .entry((index, number))
                    .or_insert_with(|| places(raw, piece));
                let Some((left, right)) = extent(places, (start, end)) else {
                    continue;
                };
                let top = (piece.baseline - piece.ascent).to_f32();
                let height = (piece.ascent + piece.descent).to_f32();
                if right > left {
                    rects.push((piece.x.to_f32() + left, top, right - left, height));
                }
            }
        }
        if !rects.is_empty() {
            let point = |(index, offset, _): (usize, usize, usize)| TextPoint {
                node: order[index].1[0].node,
                offset,
            };
            rects.sort_by(|a, b| {
                (a.1, a.0)
                    .partial_cmp(&(b.1, b.0))
                    .unwrap_or(Ordering::Equal)
            });
            let to = TextPoint {
                offset: end_of(order[last.0].0, last.1),
                ..point(last)
            };
            found.push(Found {
                from: point(first),
                to,
                rects,
            });
        }
        at += needle.len();
    }
    found
}

/// Where the character at an offset of a text ends.
fn end_of(raw: &str, offset: usize) -> usize {
    offset + raw[offset..].chars().next().map_or(0, char::len_utf8)
}

/// What can be pressed on the bar.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Action {
    /// The match before.
    Previous,
    /// The match after.
    Next,
    /// Closes the bar.
    Close,
    /// The field, to type in.
    Field,
}

impl Action {
    fn parse(name: &str) -> Option<Self> {
        Some(match name {
            "previous" => Self::Previous,
            "next" => Self::Next,
            "close" => Self::Close,
            _ => return None,
        })
    }
}

/// What the bar shows.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct State {
    /// What was typed.
    pub query: String,
    /// What is selected of it.
    pub selection: Selection,
    /// Whether it is being typed in.
    pub focused: bool,
    /// Which match is shown, from one, and how many there are.
    pub count: (usize, usize),
    /// What the mouse is over.
    pub hover: Option<Action>,
}

impl State {
    /// What it says of the matches.
    fn told(&self) -> (&'static str, String) {
        match self.count {
            _ if self.query.trim().is_empty() => ("", String::new()),
            (_, 0) => (" none", "No matches".to_owned()),
            (at, MOST) => ("", format!("{at} of {MOST}+")),
            (at, all) => ("", format!("{at} of {all}")),
        }
    }
}

const BAR_STYLE: &str = "
html { background: var(--ground); }
body { width: 380px; height: 44px; padding: 0 6px 0 12px; display: flex; align-items: center; gap: 4px;
  background: var(--surface); border: 1px solid var(--control); border-radius: 10px; overflow: hidden; }
body.focused { border: 2px solid var(--accent); padding: 0 5px 0 11px; }
input.text { flex: 1; min-width: 0; appearance: none; outline: none; height: 28px; padding: 0; border: 0;
  background: none; font: inherit; color: var(--text); }
input.text::placeholder { color: var(--muted); }
.count { flex: none; margin: 0 6px; font-size: 12px; color: var(--muted); font-variant-numeric: tabular-nums; }
.count.none { color: var(--w4); }
.do { flex: none; width: 28px; height: 28px; padding: 6px; border-radius: 6px; color: var(--muted); }
.do.hover { background: var(--raised); color: var(--text); }
";

fn icon(path: &str) -> String {
    format!(
        "<svg width=16 height=16 viewBox='0 0 16 16' fill=none stroke=currentColor stroke-width=1.5 \
         stroke-linecap=round stroke-linejoin=round><path d='{path}'/></svg>"
    )
}

fn body(state: &State) -> String {
    let hover = |action: Action| match state.hover == Some(action) {
        true => " hover",
        false => "",
    };
    let (class, told) = state.told();
    format!(
        "<input class=text placeholder='Find in page'><span class='count{class}'>{}</span>\
         <span class='do{}' data-do=previous>{}</span><span class='do{}' data-do=next>{}</span>\
         <span class='do{}' data-do=close>{}</span>",
        escape(&told),
        hover(Action::Previous),
        icon("M4 10 L8 6 L12 10"),
        hover(Action::Next),
        icon("M4 6 L8 10 L12 6"),
        hover(Action::Close),
        icon("M4.5 4.5 L11.5 11.5 M11.5 4.5 L4.5 11.5"),
    )
}

/// The bar, drawn when what it shows changes.
pub struct FindBar {
    page: Page,
    shown: Option<State>,
    drawn: Option<(u32, Image)>,
}

impl FindBar {
    /// A bar with nothing in it yet.
    pub fn new(dark: bool) -> Self {
        let class = if dark { "dark" } else { "light" };
        let html = format!(
            "<!doctype html><html class={class}><style>{STYLE}{BAR_STYLE}</style><body></body>"
        );
        let viewport = Viewport {
            width: SIZE.0,
            height: SIZE.1,
        };
        let mut loader = |url: &str| (url == pages::FONT_URL).then(|| FONT.to_vec());
        Self {
            page: Page::open(&html, "wavelength://window", viewport, &mut loader),
            shown: None,
            drawn: None,
        }
    }

    fn field(&self) -> Option<NodeId> {
        self.page.select("input").ok()?.first().copied()
    }

    /// Shows the bar, or none. Returns whether that changed anything.
    pub fn show(&mut self, state: Option<State>) -> Result<bool> {
        if self.shown == state {
            return Ok(false);
        }
        let Some(state) = state else {
            self.shown = None;
            self.drawn = None;
            return Ok(true);
        };
        // While only what is typed changes, the field keeps where it is scrolled to.
        let same = self.shown.as_ref().is_some_and(|before| {
            State {
                query: state.query.clone(),
                selection: state.selection,
                ..before.clone()
            } == state
        });
        let scroll = self.field().map(|field| self.page.field_scroll(field));
        if !same {
            let body = body(&state);
            let node = self.page.select("body")?.first().copied();
            if let Some(node) = node {
                let class = if state.focused { "focused" } else { "" };
                self.page.mutate(|doc| {
                    doc.set_inner_html(node, &body);
                    doc.set_attribute(node, "class", class);
                });
            }
        }
        if let Some(field) = self.field() {
            self.page.set_value(field, state.query.clone());
            if state.focused {
                self.page.focus(Some(field));
                self.page.show_caret();
                self.page.select_text(field, state.selection);
            } else {
                self.page.focus(None);
            }
            let scroll = scroll.filter(|_| same).unwrap_or_default();
            self.page.set_field_scroll(field, scroll);
        }
        self.shown = Some(state);
        self.drawn = None;
        Ok(true)
    }

    /// Lets the cursor blink. Returns whether the bar looks different.
    pub fn animate(&mut self, now: f64) -> bool {
        let changed = self.shown.is_some() && self.page.animate(now);
        if changed {
            self.drawn = None;
        }
        changed
    }

    /// The bar as a picture, with `scale` pixels to a CSS pixel.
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

    /// What is at a point of the bar: a button, or else the field.
    pub fn action_at(&self, x: f32, y: f32) -> Action {
        let document = self.page.document();
        std::iter::successors(self.page.hit_test(x, y), |&id| document.node(id).parent)
            .find_map(|id| Action::parse(document.element(id)?.attribute("data-do")?))
            .unwrap_or(Action::Field)
    }

    /// The place in what was typed that is nearest to a point.
    pub fn offset_at(&self, x: f32, y: f32) -> usize {
        self.field()
            .map_or(0, |field| self.page.text_offset_at(field, x, y, 0.0))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn page(html: &str) -> Page {
        let viewport = Viewport {
            width: 600,
            height: 400,
        };
        Page::open(html, "https://a.test/", viewport, &mut |_: &str| None)
    }

    #[test]
    fn matches_are_found_across_elements_case_and_spaces() {
        let page = page(
            "<p>The quick <b>Brown</b>\n   fox, the QUICK brown fox.</p>\
             <p style='display:none'>quick brown hidden</p><p>quick</p><p>brown</p>",
        );
        let found = search(&page, "  quick   BROWN ");
        assert_eq!(found.len(), 2, "{found:?}");
        // The first runs from one element into the next, so it is drawn in two pieces.
        assert_eq!(found[0].rects.len(), 2);
        assert_eq!(found[1].rects.len(), 1);
        assert!(
            found
                .iter()
                .all(|found| found.rects.iter().all(|r| r.2 > 0.0 && r.3 > 0.0))
        );
        // From left to right on the same line.
        assert!(found[0].rects[0].0 < found[1].rects[0].0);
        assert_eq!(found[0].top(), found[1].top());
        // What is hidden is not found, and a match does not run from one block into the next.
        assert_eq!(search(&page, "quick brown hidden").len(), 0);
        assert_eq!(search(&page, "fox. quick").len(), 0);
        assert_eq!(search(&page, "fox. ").len(), 1);
        let below = search(&page, "brown");
        assert_eq!(below.len(), 3);
        assert!(below[2].top() > below[0].bottom());
        assert!(search(&page, "   ").is_empty());
        assert!(search(&page, "zebra").is_empty());
    }

    #[test]
    fn there_is_a_most_that_are_found() {
        let page = page(&format!("<p>{}</p>", "ab ".repeat(MOST + 50)));
        assert_eq!(search(&page, "ab").len(), MOST);
    }

    #[test]
    fn the_bar_tells_how_many_and_what_is_pressed() -> Result<()> {
        let state = |query: &str, count| State {
            query: query.to_owned(),
            selection: Selection::at(query.len()),
            focused: true,
            count,
            hover: None,
        };
        assert_eq!(state("a", (3, 12)).told().1, "3 of 12");
        assert_eq!(
            state("a", (0, 0)).told(),
            (" none", "No matches".to_owned())
        );
        assert_eq!(state("a", (2, MOST)).told().1, "2 of 1000+");
        assert_eq!(state(" ", (0, 0)).told().1, "");
        let mut bar = FindBar::new(false);
        assert!(bar.show(Some(state("<b>", (1, 2))))?);
        assert!(!bar.show(Some(state("<b>", (1, 2))))?);
        let image = bar.image(2);
        assert_eq!((image.width(), image.height()), (760, 88));
        assert_eq!(bar.action_at(300.0, 22.0), Action::Previous);
        assert_eq!(bar.action_at(330.0, 22.0), Action::Next);
        assert_eq!(bar.action_at(360.0, 22.0), Action::Close);
        assert_eq!(bar.action_at(40.0, 22.0), Action::Field);
        assert!(bar.offset_at(200.0, 22.0) <= 3);
        assert!(bar.show(None)?);
        Ok(())
    }
}
