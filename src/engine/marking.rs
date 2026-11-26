//! Selected text of a page: which of it a point is at, where it is drawn and what it says.

use std::collections::HashMap;
use std::rc::Rc;

use super::layout::inline::raw_offset;
use super::layout::{BoxFragment, Fragment, TextFragment};
use super::style::ComputedStyle;
use crate::dom::{Document, NodeData, NodeId};

/// A place in the text of a page.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TextPoint {
    /// The text node.
    pub node: NodeId,
    /// The byte offset in its text.
    pub offset: usize,
}

/// The selected part of each text node between two places, whichever comes first.
pub fn ranges(doc: &Document, from: TextPoint, to: TextPoint) -> HashMap<NodeId, (usize, usize)> {
    let mut found = HashMap::new();
    if from.node == to.node {
        let (start, end) = (from.offset.min(to.offset), from.offset.max(to.offset));
        if start < end {
            found.insert(from.node, (start, end));
        }
        return found;
    }
    let order = doc.flat_subtree(doc.root());
    let place = |node: NodeId| order.iter().position(|&id| id == node);
    let (Some(a), Some(b)) = (place(from.node), place(to.node)) else {
        return found;
    };
    let (first, last, start, end) = match a < b {
        true => (a, b, from.offset, to.offset),
        false => (b, a, to.offset, from.offset),
    };
    for (index, &node) in order.iter().enumerate().take(last + 1).skip(first) {
        if let NodeData::Text(text) = &doc.node(node).data {
            let low = if index == first { start } else { 0 };
            let high = if index == last { end } else { text.len() };
            if low < high {
                found.insert(node, (low, high));
            }
        }
    }
    found
}

/// Where the characters a glyph stands for end in the text that was shaped.
fn glyph_end(text: &TextFragment, index: usize) -> usize {
    let glyphs = &text.shaped.glyphs;
    let start = glyphs[index].cluster;
    let after = glyphs[index..].iter().find(|glyph| glyph.cluster > start);
    after.map_or(text.shaped.text.len(), |glyph| glyph.cluster as usize)
}

/// Where each glyph of a piece of text is in its node's text, and how far in pixels it starts
/// from the left of the piece; and the same of the end.
fn places(raw: &str, text: &TextFragment) -> Vec<(usize, f32)> {
    let glyphs = &text.shaped.glyphs[text.glyphs.0..text.glyphs.1];
    let mut x = 0.0;
    let mut places = Vec::with_capacity(glyphs.len() + 1);
    for glyph in glyphs {
        let cluster = glyph.cluster as usize;
        places.push((raw_offset(raw, text.offset, &text.style, cluster), x));
        x += glyph.advance;
    }
    let end = match text.glyphs.1 > text.glyphs.0 {
        true => glyph_end(text, text.glyphs.1 - 1),
        false => 0,
    };
    places.push((raw_offset(raw, text.offset, &text.style, end), x));
    places
}

/// The part of a piece of text that is selected, from and to which pixel from its left.
pub fn extent(raw: &str, text: &TextFragment, (start, end): (usize, usize)) -> Option<(f32, f32)> {
    let places = places(raw, text);
    let inside = |window: &[(usize, f32)]| window[0].0 >= start && window[0].0 < end;
    let mut chosen = places.windows(2).filter(|window| inside(window));
    let first = chosen.next()?;
    let last = chosen.next_back().unwrap_or(first);
    Some((first[0].1, last[1].1))
}

fn visit<'a>(
    frag: &'a BoxFragment,
    within: &mut Vec<NodeId>,
    each: &mut impl FnMut(&'a TextFragment, &[NodeId]),
) {
    within.push(frag.node);
    for child in &frag.children {
        match child {
            Fragment::Text(text) => each(text, within),
            Fragment::Box(child) => visit(child, within, each),
        }
    }
    within.pop();
}

fn raw(doc: &Document, node: NodeId) -> Option<&str> {
    match &doc.node(node).data {
        NodeData::Text(text) => Some(text),
        _ => None,
    }
}

/// The place in a page's text nearest to a point. `within` are the blocks around the point,
/// the innermost first: text in those is nearer than any other.
pub fn nearest(
    doc: &Document,
    root: &BoxFragment,
    within: &[NodeId],
    (x, y): (f32, f32),
) -> Option<TextPoint> {
    let mut best: Option<((usize, f32, f32), &TextFragment)> = None;
    visit(root, &mut Vec::new(), &mut |text, around| {
        let usable = text.style.visible && text.style.selectable && raw(doc, text.node).is_some();
        if !usable {
            return;
        }
        let depth = within.iter().position(|block| around.contains(block));
        let (left, top) = (text.x.to_f32(), (text.baseline - text.ascent).to_f32());
        let (right, bottom) = (
            left + text.width.to_f32(),
            (text.baseline + text.descent).to_f32(),
        );
        let off = |value: f32, low: f32, high: f32| (low - value).max(value - high).max(0.0);
        let key = (
            depth.unwrap_or(within.len()),
            off(y, top, bottom),
            off(x, left, right),
        );
        let nearer = best.as_ref().is_none_or(|(seen, _)| {
            key.0 < seen.0 || key.0 == seen.0 && (key.1, key.2) < (seen.1, seen.2)
        });
        if nearer {
            best = Some((key, text));
        }
    });
    let (_, text) = best?;
    let raw = raw(doc, text.node)?;
    let from = x - text.x.to_f32();
    let places = places(raw, text);
    let closest = places
        .iter()
        .min_by(|a, b| (a.1 - from).abs().total_cmp(&(b.1 - from).abs()))?;
    Some(TextPoint {
        node: text.node,
        offset: closest.0,
    })
}

/// What the selected text says, with line breaks where blocks end and lines are broken.
pub fn text(
    doc: &Document,
    styles: &[Rc<ComputedStyle>],
    root: &BoxFragment,
    ranges: &HashMap<NodeId, (usize, usize)>,
) -> String {
    let block_of = |node: NodeId| {
        std::iter::successors(doc.parent_or_host(node), |&id| doc.parent_or_host(id))
            .find(|&id| doc.element(id).is_some() && !styles[id.index()].display.is_inline_level())
    };
    let is = |node: Option<NodeId>, names: &[&str]| {
        node.and_then(|node| doc.element(node))
            .is_some_and(|element| names.contains(&element.name.as_str()))
    };
    let mut out = String::new();
    let mut last: Option<(NodeId, usize, i32)> = None;
    visit(root, &mut Vec::new(), &mut |text, _| {
        let Some((raw, &range)) = raw(doc, text.node).zip(ranges.get(&text.node)) else {
            return;
        };
        if !text.style.selectable || !text.style.visible {
            return;
        }
        let places = places(raw, text);
        let glyphs = &text.shaped.glyphs[text.glyphs.0..text.glyphs.1];
        let chosen: Vec<usize> = (0..glyphs.len())
            .filter(|&index| places[index].0 >= range.0 && places[index].0 < range.1)
            .collect();
        let (Some(&first), Some(&end)) = (chosen.first(), chosen.last()) else {
            return;
        };
        let from = glyphs[first].cluster as usize;
        let to = glyph_end(text, text.glyphs.0 + end);
        if let Some((node, offset, baseline)) = last {
            let (before, after) = (block_of(node), block_of(text.node));
            let start = places[first].0;
            if before != after {
                let cells = is(before, &["td", "th"]) && is(after, &["td", "th"]);
                let row = |cell: Option<NodeId>| cell.and_then(|cell| doc.parent_or_host(cell));
                if cells && row(before) == row(after) {
                    out.push('\t');
                } else if is(before, &["p"]) || is(after, &["p"]) {
                    out.push_str("\n\n");
                } else {
                    out.push('\n');
                }
            } else if baseline != text.baseline.0 {
                let broken = match node == text.node {
                    true => {
                        let between = raw.get(offset..start).unwrap_or_default();
                        text.style.white_space().preserve_newlines && between.contains('\n')
                    }
                    false => doc
                        .flat_subtree(after.unwrap_or(doc.root()))
                        .into_iter()
                        .skip_while(|&id| id != node)
                        .take_while(|&id| id != text.node)
                        .any(|id| is(Some(id), &["br"])),
                };
                if broken {
                    out.push('\n');
                } else if !out.ends_with(' ') {
                    out.push(' ');
                }
            }
        }
        out.push_str(text.shaped.text.get(from..to).unwrap_or_default());
        last = Some((text.node, places[end + 1].0, text.baseline.0));
    });
    out
}
