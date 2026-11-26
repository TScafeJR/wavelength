//! Where the text of a form field is: the cursor, what is selected, and what a point is at.

use std::collections::HashMap;

use super::layout::{BoxFragment, Fragment, LRect, TextFragment};
use super::style::LineHeight;
use super::text::FontContext;
use crate::dom::{Document, Element, NodeId};
use crate::edit::{Selection, previous};
use crate::units::Lu;

/// What is kept about a field people type into.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct Field {
    /// What is selected, as byte offsets in its value.
    pub selection: Selection,
    /// How far its text is scrolled.
    pub scroll: (f32, f32),
    /// Where up and down keep the cursor.
    pub goal: Option<f32>,
}

fn px(value: Lu) -> f32 {
    value.to_f32()
}

/// Whether an element takes typed text, as opposed to being a button or a checkbox.
pub fn is_text_field(element: &Element) -> bool {
    let kind = element.attribute("type").unwrap_or("text");
    let other = [
        "submit",
        "button",
        "reset",
        "checkbox",
        "radio",
        "hidden",
        "image",
        "file",
        "range",
        "color",
        "date",
        "time",
        "datetime-local",
        "month",
        "week",
    ];
    element.name == "textarea"
        || element.name == "input" && !other.iter().any(|other| kind.eq_ignore_ascii_case(other))
}

/// The text of a field: what was typed, or else what the page put there.
pub fn shown_value(doc: &Document, values: &HashMap<NodeId, String>, node: NodeId) -> String {
    match (values.get(&node), doc.element(node)) {
        (Some(typed), _) => typed.clone(),
        (None, Some(element)) if element.name == "textarea" => {
            let text = doc.text_content(node);
            text.strip_prefix('\n').unwrap_or(&text).to_owned()
        }
        (None, element) => element
            .and_then(|element| element.attribute("value"))
            .unwrap_or_default()
            .to_owned(),
    }
}

/// A date or time as Chrome shows it in a field: `mm/dd/yyyy`, `--:-- --` where it is not set.
pub fn shown_date(kind: &str, value: &str) -> String {
    let numbers: Vec<u32> = value
        .split(['-', 'T', ':', 'W'])
        .filter_map(|part| part.parse().ok())
        .collect();
    let time = |hour: u32, minute: u32| {
        let half = if hour < 12 { "AM" } else { "PM" };
        format!("{:02}:{minute:02} {half}", (hour + 11) % 12 + 1)
    };
    match (kind, &numbers[..]) {
        ("date", [year, month, day]) => format!("{month:02}/{day:02}/{year:04}"),
        ("datetime-local", [year, month, day, hour, minute, ..]) => {
            format!("{month:02}/{day:02}/{year:04}, {}", time(*hour, *minute))
        }
        ("time", [hour, minute, ..]) => time(*hour, *minute),
        ("month", [year, month]) => {
            const MONTHS: [&str; 12] = [
                "January",
                "February",
                "March",
                "April",
                "May",
                "June",
                "July",
                "August",
                "September",
                "October",
                "November",
                "December",
            ];
            let name = MONTHS.get(*month as usize - 1).unwrap_or(&"");
            format!("{name} {year}")
        }
        ("week", [year, week]) => format!("Week {week:02}, {year}"),
        ("date", _) => "mm/dd/yyyy".to_owned(),
        ("datetime-local", _) => "mm/dd/yyyy, --:-- --".to_owned(),
        ("time", _) => "--:-- --".to_owned(),
        ("month", _) => "--------- ----".to_owned(),
        _ => "Week --, ----".to_owned(),
    }
}

const BULLET: usize = '\u{2022}'.len_utf8();

/// Whether a field's text is not to be shown.
pub fn is_secret(doc: &Document, node: NodeId) -> bool {
    let kind = doc
        .element(node)
        .and_then(|element| element.attribute("type"));
    kind.is_some_and(|kind| kind.eq_ignore_ascii_case("password"))
}

/// Where an offset in a field's value is in what is shown of it.
pub fn shown_offset(doc: &Document, node: NodeId, value: &str, offset: usize) -> usize {
    match is_secret(doc, node) {
        true => value[..offset.min(value.len())].chars().count() * BULLET,
        false => offset,
    }
}

/// Where an offset in what is shown of a field's value is in the value.
pub fn value_offset(doc: &Document, node: NodeId, value: &str, offset: usize) -> usize {
    match is_secret(doc, node) {
        true => value
            .char_indices()
            .nth(offset / BULLET)
            .map_or(value.len(), |(at, _)| at),
        false => offset,
    }
}

/// The height of a field's text when there is none, and of its first line if that is at the top.
pub fn empty_line(doc: &Document, fonts: &FontContext, frag: &BoxFragment) -> (f32, f32) {
    let metrics = fonts.metrics(&frag.style);
    let line = match frag.style.line_height {
        LineHeight::Normal => metrics.line_spacing,
        LineHeight::Number(factor) => factor * frag.style.font_size,
        LineHeight::Px(value) => value,
    };
    let many = doc.element(frag.node).is_some_and(|e| e.name == "textarea");
    (
        metrics.ascent + metrics.descent,
        if many { line } else { 0.0 },
    )
}

/// The box of an element.
pub fn find(root: &BoxFragment, node: NodeId) -> Option<&BoxFragment> {
    if root.node == node {
        return Some(root);
    }
    root.children.iter().find_map(|child| match child {
        Fragment::Box(child) => find(child, node),
        Fragment::Text(_) => None,
    })
}

/// The content box of a field.
pub fn content(frag: &BoxFragment) -> LRect {
    let left = frag.border.left + frag.padding.left;
    let top = frag.border.top + frag.padding.top;
    LRect {
        x: frag.rect.x + left,
        y: frag.rect.y + top,
        w: (frag.rect.w - left - frag.border.right - frag.padding.right).clamp_min_zero(),
        h: (frag.rect.h - top - frag.border.bottom - frag.padding.bottom).clamp_min_zero(),
    }
}

/// The lines of text in a field.
pub fn lines(frag: &BoxFragment) -> Vec<&TextFragment> {
    let texts = frag.children.iter().filter_map(|child| match child {
        Fragment::Text(text) if text.node == frag.node => Some(text),
        _ => None,
    });
    texts.collect()
}

fn line_start(line: &TextFragment) -> usize {
    let first = line.shaped.glyphs.get(line.glyphs.0);
    line.offset + first.map_or(0, |glyph| glyph.cluster as usize)
}

/// Where a line ends, and whether the text goes on in the next one without a break.
fn line_end(lines: &[&TextFragment], index: usize) -> (usize, bool) {
    let line = lines[index];
    match lines.get(index + 1) {
        Some(next) if next.offset == line.offset => (line_start(next), true),
        _ => (line.offset + line.shaped.text.len(), false),
    }
}

fn line_of(lines: &[&TextFragment], offset: usize) -> Option<usize> {
    lines.iter().rposition(|line| line_start(line) <= offset)
}

/// How far into a line an offset is.
fn advance(line: &TextFragment, offset: usize) -> f32 {
    let glyphs = &line.shaped.glyphs[line.glyphs.0..line.glyphs.1];
    let local = offset.saturating_sub(line.offset);
    let mut x = 0.0;
    for (index, glyph) in glyphs.iter().enumerate() {
        let start = glyph.cluster as usize;
        if start >= local {
            return x;
        }
        let next = glyphs[index + 1..]
            .iter()
            .map(|next| next.cluster as usize)
            .find(|&next| next > start);
        // One glyph can stand for several characters.
        let end = next.unwrap_or(line.shaped.text.len()).max(start + 1);
        if local < end && line.glyphs.0 + index + 1 < line.shaped.glyphs.len() {
            return x + glyph.advance * (local - start) as f32 / (end - start) as f32;
        }
        x += glyph.advance;
    }
    x
}

/// The cursor at an offset: its left edge, and its top and height. `empty` is the height of
/// the field's text when there is none.
pub fn caret(
    frag: &BoxFragment,
    has_text: bool,
    offset: usize,
    empty: (f32, f32),
) -> (f32, f32, f32) {
    let lines = lines(frag);
    let content = content(frag);
    match line_of(&lines, offset).filter(|_| has_text) {
        Some(index) => {
            let line = lines[index];
            (
                px(line.x) + advance(line, offset),
                px(line.baseline - line.ascent),
                px(line.ascent + line.descent),
            )
        }
        None => match lines.first() {
            // The placeholder is where text would be.
            Some(line) => (
                px(line.x),
                px(line.baseline - line.ascent),
                px(line.ascent + line.descent),
            ),
            None => {
                let (height, line) = empty;
                let room = if line > 0.0 { line } else { px(content.h) };
                (px(content.x), px(content.y) + (room - height) / 2.0, height)
            }
        },
    }
}

/// The boxes of what is selected: left, top, width and height.
pub fn selected(frag: &BoxFragment, start: usize, end: usize) -> Vec<(f32, f32, f32, f32)> {
    let lines = lines(frag);
    let mut boxes = Vec::new();
    for (index, line) in lines.iter().enumerate() {
        let (from, (to, wraps)) = (line_start(line), line_end(&lines, index));
        if end <= from || start > to || (start == to && wraps) {
            continue;
        }
        let left = advance(line, start.max(from));
        let mut right = advance(line, end.min(to));
        // A selected line break shows as a little space.
        if end > to && !wraps {
            right += 4.0;
        }
        let top = px(line.baseline - line.ascent);
        boxes.push((
            px(line.x) + left,
            top,
            right - left,
            px(line.ascent + line.descent),
        ));
    }
    boxes
}

/// The offset a point is nearest to.
pub fn offset_at(frag: &BoxFragment, (x, y): (f32, f32)) -> usize {
    let lines = lines(frag);
    let below = |line: &&TextFragment| y < px(line.baseline + line.descent);
    let Some(index) = lines
        .iter()
        .position(below)
        .or_else(|| lines.len().checked_sub(1))
    else {
        return 0;
    };
    let line = lines[index];
    let (start, (end, wraps)) = (line_start(line), line_end(&lines, index));
    let text = &line.shaped.text;
    let mut best = (f32::INFINITY, start);
    let mut offset = start;
    while offset <= end {
        // The end of a line that wraps is the start of the next one.
        if offset == end && wraps {
            break;
        }
        let distance = (px(line.x) + advance(line, offset) - x).abs();
        if distance < best.0 {
            best = (distance, offset);
        }
        let next = line.offset + crate::edit::next(text, offset - line.offset);
        if next == offset {
            break;
        }
        offset = next;
    }
    best.1
}

/// The offset a line above or below another, near a position, if there is such a line.
pub fn beside(frag: &BoxFragment, offset: usize, down: bool, x: f32) -> Option<usize> {
    let lines = lines(frag);
    let index = line_of(&lines, offset)?;
    let target = match down {
        true => lines.get(index + 1)?,
        false => lines.get(index.checked_sub(1)?)?,
    };
    Some(offset_at(
        frag,
        (x, px(target.baseline - target.ascent / 2)),
    ))
}

/// The edge of the line an offset is in.
pub fn line_edge(frag: &BoxFragment, offset: usize, end: bool) -> Option<usize> {
    let lines = lines(frag);
    let index = line_of(&lines, offset)?;
    Some(match (end, line_end(&lines, index)) {
        (false, _) => line_start(lines[index]),
        (true, (end, false)) => end,
        (true, (end, true)) => {
            let line = lines[index];
            line.offset + previous(&line.shaped.text, end - line.offset)
        }
    })
}
