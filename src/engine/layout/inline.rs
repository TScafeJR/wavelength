//! Inline layout: text, inline boxes and atomic inlines broken into lines.

use std::collections::HashMap;
use std::rc::Rc;

use super::{
    BoxFragment, Content, Fragment, LRect, Laid, Layout, Pending, Sides, Space, TextFragment,
};
use crate::dom::{NodeData, NodeId};
use crate::engine::style::{
    ComputedStyle, Display, Float, LineHeight, TextAlign, TextTransform, TextWrapStyle,
    VerticalAlign,
};
use crate::engine::text::{FontMetrics, ShapedText};
use crate::units::Lu;

/// A stretch of a text item between two places a line may break.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Segment {
    pub glyphs: (usize, usize),
    pub width: f32,
    /// A collapsible or preserved space, which hangs at the end of a line.
    pub space: bool,
    /// Whether a line may end after this segment.
    pub break_after: bool,
    /// Whether it may only do so where the word has no room otherwise.
    pub emergency: bool,
}

#[derive(Debug)]
enum Item {
    Text {
        node: NodeId,
        style: Rc<ComputedStyle>,
        shaped: Rc<ShapedText>,
        segments: Vec<Segment>,
        metrics: FontMetrics,
        /// Where it starts in the text of the node.
        start: usize,
    },
    Open {
        node: NodeId,
        style: Rc<ComputedStyle>,
        metrics: FontMetrics,
    },
    Close,
    Atomic {
        node: NodeId,
        wrap: bool,
    },
    Break,
    OutOfFlow(NodeId),
    Block(NodeId),
}

/// The inline content of one block container, shaped and ready to break into lines.
#[derive(Debug)]
pub struct InlineItems {
    items: Vec<Item>,
}

/// What laying out a run of inline content produced.
pub(crate) struct InlineResult {
    pub height: Lu,
    pub width: Lu,
    pub first_baseline: Option<Lu>,
    pub last_baseline: Option<Lu>,
    pub lines: usize,
}

#[derive(Debug, Clone)]
enum Piece {
    Text {
        item: usize,
        glyphs: (usize, usize),
        width: f32,
        /// The glyph end and width without trailing spaces.
        trim: (usize, f32),
    },
    Open(usize),
    Close(usize),
    Atomic(usize),
    OutOfFlow(usize),
}

struct Line {
    pieces: Vec<Piece>,
    /// Inline boxes already open when the line starts.
    open: Vec<usize>,
    /// Whether the line ends the paragraph or was ended by a forced break.
    last: bool,
    block: Option<NodeId>,
    /// Where the next line starts.
    next: Option<(usize, usize)>,
}

/// A run of inline content being laid out.
struct Run<'a> {
    items: &'a InlineItems,
    atomics: HashMap<usize, Laid>,
    style: Rc<ComputedStyle>,
    metrics: FontMetrics,
    content_w: Lu,
    /// Where the content box starts, from the border box of the container.
    origin: (Lu, Lu),
    pct_h: Option<Lu>,
}

struct Snapshot {
    cursor: (usize, usize),
    pieces: usize,
    last: Option<Piece>,
}

/// Where the byte at `shown` of a run of text as it is drawn is in the text of its node, of
/// which the run starts at `start`.
pub(crate) fn raw_offset(raw: &str, start: usize, style: &ComputedStyle, shown: usize) -> usize {
    let white_space = style.white_space();
    let mut left = shown;
    let mut after_space = false;
    let tail = raw.get(start..).unwrap_or_default();
    for (at, c) in tail.char_indices() {
        let width = if white_space.collapse && is_collapsible_space(c) {
            match std::mem::replace(&mut after_space, true) {
                true => 0,
                false => 1,
            }
        } else if c == '\r' {
            0
        } else {
            after_space = false;
            match style.text_transform {
                _ if c == '\t' || c == '\n' => 1,
                TextTransform::Uppercase => c.to_uppercase().map(char::len_utf8).sum(),
                TextTransform::Lowercase => c.to_lowercase().map(char::len_utf8).sum(),
                _ => c.len_utf8(),
            }
        };
        if left < width || left == 0 && width > 0 {
            return start + at;
        }
        left -= width;
    }
    start + tail.len()
}

/// A text in the letters its style asks for.
pub(crate) fn transformed(text: &str, style: &ComputedStyle) -> String {
    match style.text_transform {
        TextTransform::Uppercase => text.to_uppercase(),
        TextTransform::Lowercase => text.to_lowercase(),
        TextTransform::Capitalize => capitalize(text),
        TextTransform::None => text.to_owned(),
    }
}

fn is_collapsible_space(c: char) -> bool {
    matches!(c, ' ' | '\t' | '\n' | '\r' | '\u{c}')
}

impl Layout<'_> {
    fn line_height(&self, style: &ComputedStyle, metrics: &FontMetrics) -> Lu {
        match style.line_height {
            LineHeight::Normal => Lu::from_f32(metrics.line_spacing),
            LineHeight::Number(factor) => Lu::from_f32(factor * style.font_size),
            LineHeight::Px(px) => Lu::from_f32(px),
        }
    }

    /// The ascent and descent of a box on a line, with its half-leading included.
    fn leaded(&self, style: &ComputedStyle, metrics: &FontMetrics) -> (Lu, Lu) {
        let (ascent, descent) = (Lu::from_f32(metrics.ascent), Lu::from_f32(metrics.descent));
        let line_height = self.line_height(style, metrics);
        let half_leading = (line_height - ascent - descent) / 2;
        let above = ascent + Lu::px(half_leading.floor());
        (above, line_height - above)
    }

    fn edges(&self, style: &ComputedStyle, avail: Lu) -> (Lu, Lu, Sides, Sides) {
        let model = self.model(style, avail);
        let margin = model.margin_or_zero();
        (
            margin.left + model.border.left + model.padding.left,
            margin.right + model.border.right + model.padding.right,
            model.border,
            model.padding,
        )
    }

    fn items(&self, key: (NodeId, usize), children: &[NodeId]) -> Rc<InlineItems> {
        if let Some(found) = self.inline_items.borrow().get(&key) {
            return Rc::clone(found);
        }
        let mut items = Vec::new();
        let mut after_space = true;
        for &child in children {
            self.collect_items(child, &mut items, &mut after_space);
        }
        let built = Rc::new(InlineItems { items });
        self.inline_items
            .borrow_mut()
            .insert(key, Rc::clone(&built));
        built
    }

    fn collect_items(&self, node: NodeId, items: &mut Vec<Item>, after_space: &mut bool) {
        let style = self.style(node);
        if let NodeData::Text(raw) = &self.doc.node(node).data {
            self.text_items(node, raw, style, items, after_space);
            return;
        }
        if style.is_out_of_flow() || style.float != Float::None {
            items.push(Item::OutOfFlow(node));
            return;
        }
        if self.tag(node) == "br" {
            items.push(Item::Break);
            *after_space = true;
            return;
        }
        if self.tag(node) == "wbr" {
            return;
        }
        if style.display != Display::Inline || self.is_replaced(node) {
            if style.display.is_inline_level()
                || self.is_replaced(node) && style.display == Display::Inline
            {
                items.push(Item::Atomic {
                    node,
                    wrap: self
                        .doc
                        .flat_parent(node)
                        .is_none_or(|parent| self.style(parent).text_wrap),
                });
                *after_space = false;
            } else {
                items.push(Item::Block(node));
                *after_space = true;
            }
            return;
        }
        items.push(Item::Open {
            node,
            style: Rc::clone(style),
            metrics: self.fonts.metrics(style),
        });
        for child in self.children(node) {
            self.collect_items(child, items, after_space);
        }
        items.push(Item::Close);
    }

    fn text_items(
        &self,
        node: NodeId,
        raw: &str,
        style: &Rc<ComputedStyle>,
        items: &mut Vec<Item>,
        after_space: &mut bool,
    ) {
        let white_space = style.white_space();
        let mut pending = String::new();
        let mut start = 0;
        let flush = |text: &mut String, start: usize, items: &mut Vec<Item>| {
            if text.is_empty() {
                return;
            }
            let transformed = transformed(text, style);
            text.clear();
            let shaped = self.fonts.shape(style, &transformed);
            let segments = segments(
                &shaped,
                white_space.wrap,
                style.overflow_wrap_anywhere,
                style.word_break_all,
            );
            items.push(Item::Text {
                node,
                style: Rc::clone(style),
                shaped,
                segments,
                metrics: self.fonts.metrics(style),
                start,
            });
        };
        for (at, c) in raw.char_indices() {
            if pending.is_empty() {
                start = at;
            }
            if c == '\n' && white_space.preserve_newlines {
                flush(&mut pending, start, items);
                items.push(Item::Break);
                *after_space = true;
            } else if white_space.collapse && is_collapsible_space(c) {
                if !*after_space {
                    pending.push(' ');
                    *after_space = true;
                }
            } else if c != '\r' {
                pending.push(if c == '\t' || c == '\n' { ' ' } else { c });
                *after_space = false;
            }
        }
        flush(&mut pending, start, items);
    }

    /// Breaks the items into lines no wider than `avail` where possible.
    fn break_lines(
        &self,
        items: &InlineItems,
        avail: Lu,
        atomics: &mut HashMap<usize, Laid>,
        (layout_w, pct_h): (Lu, Option<Lu>),
        hang: bool,
        start: ((usize, usize), &[usize]),
    ) -> Vec<Line> {
        let items = &items.items;
        let mut lines: Vec<Line> = Vec::new();
        let mut pieces: Vec<Piece> = Vec::new();
        let mut open: Vec<usize> = start.1.to_vec();
        let mut line_open: Vec<usize> = start.1.to_vec();
        let mut snapshot: Option<Snapshot> = None;
        // The last place in a word that the line has room up to.
        let mut emergency: Option<Snapshot> = None;
        let mut cursor = start.0;

        let width_of = |pieces: &[Piece], atomics: &HashMap<usize, Laid>, trailing: bool| -> Lu {
            let last_text = pieces
                .iter()
                .rposition(|piece| matches!(piece, Piece::Text { .. }));
            let content_after = last_text.is_some_and(|index| {
                pieces[index + 1..]
                    .iter()
                    .any(|piece| matches!(piece, Piece::Atomic(_)))
            });
            let mut total = Lu::ZERO;
            for (index, piece) in pieces.iter().enumerate() {
                total += match piece {
                    Piece::Text { width, trim, .. } => {
                        let hangs = Some(index) == last_text && !content_after && !trailing;
                        Lu::from_f32_ceil(if hangs { trim.1 } else { *width })
                    }
                    Piece::Open(item) => match &items[*item] {
                        Item::Open { style, .. } => self.edges(style, layout_w).0,
                        _ => Lu::ZERO,
                    },
                    Piece::Close(item) => match &items[*item] {
                        Item::Open { style, .. } => self.edges(style, layout_w).1,
                        _ => Lu::ZERO,
                    },
                    Piece::Atomic(item) => atomics
                        .get(item)
                        .map_or(Lu::ZERO, |laid| laid.frag.rect.w + laid.margin.horizontal()),
                    Piece::OutOfFlow(_) => Lu::ZERO,
                };
            }
            total
        };
        let has_content = |pieces: &[Piece]| {
            pieces.iter().any(|piece| match piece {
                Piece::Text { glyphs, .. } => glyphs.1 > glyphs.0,
                Piece::Atomic(_) => true,
                _ => false,
            })
        };
        let finish = |pieces: &mut Vec<Piece>,
                      line_open: &mut Vec<usize>,
                      lines: &mut Vec<Line>,
                      last: bool,
                      block: Option<NodeId>| {
            let mut next_open = line_open.clone();
            for piece in pieces.iter() {
                match piece {
                    Piece::Open(item) => next_open.push(*item),
                    Piece::Close(_) => {
                        next_open.pop();
                    }
                    _ => {}
                }
            }
            lines.push(Line {
                pieces: std::mem::take(pieces),
                open: std::mem::replace(line_open, next_open),
                last,
                block,
                next: None,
            });
        };

        while cursor.0 < items.len() {
            if let Some(line) = lines.last_mut()
                && line.next.is_none()
            {
                line.next = Some(cursor);
            }
            let (index, segment_index) = cursor;
            match &items[index] {
                Item::Text { segments, .. } => {
                    let Some(segment) = segments.get(segment_index) else {
                        cursor = (index + 1, 0);
                        continue;
                    };
                    cursor = (index, segment_index + 1);
                    if segment.space && !has_content(&pieces) {
                        // Collapsible space at the start of a line vanishes.
                        if segment.break_after {
                            continue;
                        }
                    }
                    let previous = pieces.len();
                    let saved_last = pieces.last().cloned();
                    match pieces.last_mut() {
                        Some(Piece::Text {
                            item,
                            glyphs,
                            width,
                            trim,
                        }) if *item == index && glyphs.1 == segment.glyphs.0 => {
                            glyphs.1 = segment.glyphs.1;
                            *width += segment.width;
                            if !segment.space {
                                *trim = (glyphs.1, *width);
                            }
                        }
                        _ => pieces.push(Piece::Text {
                            item: index,
                            glyphs: segment.glyphs,
                            width: segment.width,
                            trim: if segment.space {
                                (segment.glyphs.0, 0.0)
                            } else {
                                (segment.glyphs.1, segment.width)
                            },
                        }),
                    }
                    if (!segment.space || !hang) && width_of(&pieces, atomics, !hang) > avail {
                        if let Some(snap) = snapshot.take().or_else(|| emergency.take()) {
                            pieces.truncate(snap.pieces);
                            if let (Some(last), Some(slot)) = (snap.last, pieces.last_mut()) {
                                *slot = last;
                            }
                            cursor = snap.cursor;
                            finish(&mut pieces, &mut line_open, &mut lines, false, None);
                            open.clone_from(&line_open);
                            emergency = None;
                            continue;
                        }
                        let _ = (previous, saved_last);
                    }
                    if segment.emergency {
                        let fits = width_of(&pieces, atomics, false) <= avail;
                        if fits || emergency.is_none() && avail.0 > 0 {
                            emergency = Some(Snapshot {
                                cursor,
                                pieces: pieces.len(),
                                last: pieces.last().cloned(),
                            });
                        }
                    } else if segment.break_after {
                        if width_of(&pieces, atomics, false) > avail && has_content(&pieces) {
                            finish(&mut pieces, &mut line_open, &mut lines, false, None);
                            open.clone_from(&line_open);
                            (snapshot, emergency) = (None, None);
                        } else {
                            emergency = None;
                            snapshot = Some(Snapshot {
                                cursor,
                                pieces: pieces.len(),
                                last: pieces.last().cloned(),
                            });
                        }
                    }
                }
                Item::Open { .. } => {
                    pieces.push(Piece::Open(index));
                    open.push(index);
                    cursor = (index + 1, 0);
                }
                Item::Close => {
                    if let Some(opened) = open.pop() {
                        pieces.push(Piece::Close(opened));
                    }
                    cursor = (index + 1, 0);
                }
                Item::Atomic { node, wrap } => {
                    atomics.entry(index).or_insert_with(|| {
                        self.layout_box(
                            *node,
                            &Space {
                                avail_w: layout_w,
                                pct_h,
                                force_w: None,
                                force_h: None,
                                shrink: true,
                            },
                        )
                    });
                    // A line may break before and after an atomic inline.
                    let before = Snapshot {
                        cursor,
                        pieces: pieces.len(),
                        last: pieces.last().cloned(),
                    };
                    pieces.push(Piece::Atomic(index));
                    cursor = (index + 1, 0);
                    if *wrap
                        && width_of(&pieces, atomics, false) > avail
                        && has_content(&pieces[..before.pieces])
                    {
                        pieces.truncate(before.pieces);
                        cursor = before.cursor;
                        finish(&mut pieces, &mut line_open, &mut lines, false, None);
                        open.clone_from(&line_open);
                        (snapshot, emergency) = (None, None);
                        continue;
                    }
                    if *wrap {
                        snapshot = Some(Snapshot {
                            cursor,
                            pieces: pieces.len(),
                            last: pieces.last().cloned(),
                        });
                    }
                }
                Item::Break => {
                    cursor = (index + 1, 0);
                    finish(&mut pieces, &mut line_open, &mut lines, true, None);
                    open.clone_from(&line_open);
                    (snapshot, emergency) = (None, None);
                }
                Item::OutOfFlow(_) => {
                    pieces.push(Piece::OutOfFlow(index));
                    cursor = (index + 1, 0);
                }
                Item::Block(node) => {
                    cursor = (index + 1, 0);
                    if has_content(&pieces) {
                        finish(&mut pieces, &mut line_open, &mut lines, true, None);
                    }
                    finish(&mut pieces, &mut line_open, &mut lines, true, Some(*node));
                    open.clone_from(&line_open);
                    (snapshot, emergency) = (None, None);
                }
            }
        }
        if !pieces.is_empty() {
            finish(&mut pieces, &mut line_open, &mut lines, true, None);
        }
        // A forced break at the very end does not open one more line.
        if let Some(line) = lines.last_mut() {
            line.last = true;
        }
        lines
    }

    /// The width of a line's content, without the space hanging at its end.
    fn line_width(
        &self,
        items: &InlineItems,
        line: &Line,
        atomics: &HashMap<usize, Laid>,
        layout_w: Lu,
        reshaped: Option<&Rc<ShapedText>>,
    ) -> Lu {
        let mut total = Lu::ZERO;
        let last_text = line
            .pieces
            .iter()
            .rposition(|piece| matches!(piece, Piece::Text { .. }));
        let content_after = last_text.is_some_and(|index| {
            line.pieces[index + 1..]
                .iter()
                .any(|piece| matches!(piece, Piece::Atomic(_)))
        });
        for (index, piece) in line.pieces.iter().enumerate() {
            total += match piece {
                Piece::Text { width, trim, .. } => {
                    let hangs = Some(index) == last_text && !content_after;
                    match reshaped.filter(|_| hangs) {
                        Some(reshaped) => Lu::from_f32_ceil(reshaped.width),
                        None => Lu::from_f32_ceil(if hangs { trim.1 } else { *width }),
                    }
                }
                Piece::Open(item) | Piece::Close(item) => {
                    let Item::Open { style, .. } = &items.items[*item] else {
                        continue;
                    };
                    let edges = self.edges(style, layout_w);
                    if matches!(piece, Piece::Open(_)) {
                        edges.0
                    } else {
                        edges.1
                    }
                }
                Piece::Atomic(item) => atomics
                    .get(item)
                    .map_or(Lu::ZERO, |laid| laid.frag.rect.w + laid.margin.horizontal()),
                Piece::OutOfFlow(_) => Lu::ZERO,
            };
        }
        total
    }

    /// Shapes the last text of a line again without the space that was trimmed from its end.
    ///
    /// Chrome does this wherever the space is removed rather than left hanging:
    /// everywhere except a wrapped line of start-aligned text.
    fn reshape_line_end(
        &self,
        items: &InlineItems,
        line: &Line,
        start_aligned: bool,
    ) -> Option<Rc<ShapedText>> {
        if start_aligned && !line.last {
            return None;
        }
        let index = line
            .pieces
            .iter()
            .rposition(|piece| matches!(piece, Piece::Text { .. }))?;
        if line.pieces[index + 1..]
            .iter()
            .any(|piece| matches!(piece, Piece::Atomic(_)))
        {
            return None;
        }
        let Piece::Text {
            item, glyphs, trim, ..
        } = &line.pieces[index]
        else {
            return None;
        };
        let Item::Text { style, shaped, .. } = &items.items[*item] else {
            return None;
        };
        if trim.0 >= glyphs.1 || trim.0 <= glyphs.0 {
            return None;
        }
        let start = shaped.glyphs.get(glyphs.0)?.cluster as usize;
        let end = shaped
            .glyphs
            .get(trim.0)
            .map_or(shaped.text.len(), |glyph| glyph.cluster as usize);
        Some(self.fonts.shape(style, shaped.text.get(start..end)?))
    }

    /// The min-content and max-content widths of a run of inline content.
    pub(crate) fn inline_min_max(&self, key: (NodeId, usize), children: &[NodeId]) -> (Lu, Lu) {
        let items = self.items(key, children);
        let measure = |avail: Lu| {
            let mut atomics = HashMap::new();
            for (index, item) in items.items.iter().enumerate() {
                // A share of a width that is not known yet counts as the content's own width.
                if let Item::Atomic { node, .. } = item
                    && let Some(length) = self.style(*node).width.length()
                    && length.has_percent()
                {
                    let (min, max) = self.min_max(*node);
                    let space = Space {
                        force_w: Some(if avail.0 == 0 { min } else { max }),
                        ..Space::block(max, None)
                    };
                    let (laid, _) = self.with_floats(|| self.layout_box(*node, &space));
                    atomics.insert(index, laid);
                }
            }
            let lines = self.break_lines(
                &items,
                avail,
                &mut atomics,
                (avail, None),
                true,
                ((0, 0), &[]),
            );
            lines
                .iter()
                .map(|line| match line.block {
                    Some(node) => {
                        let (min, max) = self.min_max(node);
                        if avail.0 == 0 { min } else { max }
                    }
                    None => {
                        let reshaped = self.reshape_line_end(&items, line, true);
                        self.line_width(&items, line, &atomics, Lu::ZERO, reshaped.as_ref())
                    }
                })
                .fold(Lu::ZERO, Lu::max)
        };
        let (mut min, mut max) = (measure(Lu::ZERO), measure(Lu::MAX));
        // Floats sit next to the text as long as there is room.
        for item in &items.items {
            if let Item::OutOfFlow(node) = item
                && self.floats_away(*node)
            {
                let margin = self.model(self.style(*node), Lu::ZERO).margin_or_zero();
                let (float_min, float_max) = self.min_max(*node);
                min = min.max(float_min + margin.horizontal());
                max += float_max + margin.horizontal();
            }
        }
        (min, max)
    }

    /// Lays out a run of inline content into `frag`, starting at `origin`.
    pub(crate) fn layout_inline(
        &self,
        key: (NodeId, usize),
        children: &[NodeId],
        frag: &mut BoxFragment,
        content_w: Lu,
        origin: (Lu, Lu),
        pct_h: Option<Lu>,
    ) -> InlineResult {
        let items = self.items(key, children);
        let block_style = Rc::clone(&frag.style);
        let strut_metrics = self.fonts.metrics(&block_style);
        let mut atomics: HashMap<usize, Laid> = HashMap::new();
        let mut lines = self.break_lines(
            &items,
            content_w,
            &mut atomics,
            (content_w, pct_h),
            true,
            ((0, 0), &[]),
        );

        // Chrome balances a paragraph line by line: for each line it bisects the width at
        // which the rest of the text still needs no more lines, then breaks one line there.
        if block_style.text_wrap_style == TextWrapStyle::Balance && lines.len() > 1 {
            const MAX_LINES: usize = 6;
            let mut balanced: Vec<Line> = Vec::new();
            let mut start: ((usize, usize), Vec<usize>) = ((0, 0), Vec::new());
            let mut rest = lines;
            loop {
                let count = rest.len();
                let plain = !(2..=MAX_LINES).contains(&count)
                    || rest.iter().any(|line| line.block.is_some());
                let width = if plain {
                    content_w
                } else {
                    let sum: Lu = rest
                        .iter()
                        .map(|line| self.line_width(&items, line, &atomics, content_w, None))
                        .sum();
                    let average = sum / count as i32;
                    let (mut low, mut high) =
                        (Lu::from_f32_round(average.to_f32() * 0.8), content_w);
                    while low + Lu::px(1) < high {
                        let middle = Lu((low.0 + high.0) / 2);
                        // While bisecting, the space after each line has to fit as well.
                        let attempt = self.break_lines(
                            &items,
                            middle,
                            &mut atomics,
                            (content_w, pct_h),
                            false,
                            (start.0, &start.1),
                        );
                        if attempt.len() <= count {
                            high = middle;
                        } else {
                            low = middle;
                        }
                    }
                    high
                };
                let mut broken = self.break_lines(
                    &items,
                    width,
                    &mut atomics,
                    (content_w, pct_h),
                    true,
                    (start.0, &start.1),
                );
                if broken.is_empty() {
                    break;
                }
                let line = broken.remove(0);
                let Some(next) = line.next else {
                    balanced.push(line);
                    break;
                };
                let mut open = line.open.clone();
                for piece in &line.pieces {
                    match piece {
                        Piece::Open(item) => open.push(*item),
                        Piece::Close(_) => {
                            open.pop();
                        }
                        _ => {}
                    }
                }
                balanced.push(line);
                start = (next, open);
                rest = self.break_lines(
                    &items,
                    content_w,
                    &mut atomics,
                    (content_w, pct_h),
                    true,
                    (start.0, &start.1),
                );
                if rest.is_empty() {
                    break;
                }
            }
            lines = balanced;
        }

        let first_child = frag.children.len();
        let mut result = InlineResult {
            height: Lu::ZERO,
            width: Lu::ZERO,
            first_baseline: None,
            last_baseline: None,
            lines: 0,
        };
        let mut y = Lu::ZERO;
        let mut run = Run {
            items: &items,
            atomics,
            style: Rc::clone(&block_style),
            metrics: strut_metrics,
            content_w,
            origin,
            pct_h,
        };
        let floating = self.any_floats
            && (!self.floats.borrow().is_empty()
                || items
                    .items
                    .iter()
                    .any(|item| matches!(item, Item::OutOfFlow(node) if self.floats_away(*node))));
        if floating {
            self.lines_among_floats(&mut run, frag, &mut y, &mut result);
        } else {
            let limit = block_style.line_clamp.map_or(usize::MAX, |n| n as usize);
            let cut = lines.len() > limit;
            lines.truncate(limit);
            let mut last_line = first_child;
            for (index, line) in lines.iter().enumerate() {
                last_line = frag.children.len();
                let end = index + 1 == lines.len();
                let room = (Lu::ZERO, content_w);
                self.add_line(&mut run, line, end, room, frag, &mut y, &mut result);
            }
            if cut {
                let room = origin.0 + content_w;
                self.ellipsize(frag, &block_style, room, Some(last_line));
            }
        }
        lift_pending(frag, first_child);
        if block_style.text_overflow_ellipsis && block_style.overflow_x.clips() {
            self.ellipsize(frag, &block_style, origin.0 + content_w, None);
        }
        result.height = y;
        result
    }

    /// Whether a box floats, rather than being taken out of the flow altogether.
    fn floats_away(&self, node: NodeId) -> bool {
        let style = self.style(node);
        style.float != Float::None && !style.is_out_of_flow()
    }

    /// Breaks and adds lines one at a time, as each has its own room between the floats.
    fn lines_among_floats(
        &self,
        run: &mut Run<'_>,
        frag: &mut BoxFragment,
        y: &mut Lu,
        result: &mut InlineResult,
    ) {
        let origin = run.origin;
        let least = self.line_height(&run.style, &run.metrics);
        let mut start: ((usize, usize), Vec<usize>) = ((0, 0), Vec::new());
        let mut done: Vec<usize> = Vec::new();
        loop {
            let mut waiting = Vec::new();
            let (line, room) = loop {
                let room = {
                    let floats = self.floats.borrow();
                    let x0 = floats.origin.0 + origin.0;
                    let top = floats.origin.1 + origin.1 + *y;
                    let (left, right) = floats.interval(top, least, x0, x0 + run.content_w);
                    (left - x0, right - left)
                };
                let mut broken = self.break_lines(
                    run.items,
                    room.1.max(Lu::ZERO),
                    &mut run.atomics,
                    (run.content_w, run.pct_h),
                    true,
                    (start.0, &start.1),
                );
                if broken.is_empty() {
                    return;
                }
                let line = broken.remove(0);
                let reshaped = self.reshape_line_end(run.items, &line, false);
                let width = self.line_width(
                    run.items,
                    &line,
                    &run.atomics,
                    run.content_w,
                    reshaped.as_ref(),
                );
                // A line that has no room moves down past the floats in its way.
                if width > room.1 && room.1 < run.content_w {
                    let floats = self.floats.borrow();
                    let top = floats.origin.1 + origin.1 + *y;
                    if let Some(edge) = floats.next_edge(top) {
                        *y += edge - top;
                        continue;
                    }
                }
                let next = line.pieces.iter().find_map(|piece| match piece {
                    Piece::OutOfFlow(item) if !done.contains(item) && !waiting.contains(item) => {
                        match &run.items.items[*item] {
                            Item::OutOfFlow(node) if self.floats_away(*node) => {
                                Some((*item, *node))
                            }
                            _ => None,
                        }
                    }
                    _ => None,
                });
                let Some((item, node)) = next else {
                    break (line, room);
                };
                // It shares the line it is met on if what comes before it leaves room.
                let before = self.width_before(run, &line, item);
                let content = (origin.0, run.content_w);
                let top = origin.1 + *y;
                let placed = self.place_float(node, frag, content, top, run.pct_h, Some(before));
                if placed || before == Lu::ZERO {
                    if !placed {
                        self.place_float(node, frag, content, top, run.pct_h, None);
                    }
                    done.push(item);
                } else {
                    waiting.push(item);
                }
            };
            let end = line.next.is_none();
            let next = line.next;
            let mut open = line.open.clone();
            for piece in &line.pieces {
                match piece {
                    Piece::Open(item) => open.push(*item),
                    Piece::Close(_) => {
                        open.pop();
                    }
                    _ => {}
                }
            }
            self.add_line(run, &line, end, room, frag, y, result);
            for item in waiting {
                if let Item::OutOfFlow(node) = run.items.items[item] {
                    let content = (origin.0, run.content_w);
                    self.place_float(node, frag, content, origin.1 + *y, run.pct_h, None);
                    done.push(item);
                }
            }
            match next {
                Some(next) => start = (next, open),
                None => return,
            }
        }
    }

    /// How wide the text of a line is that comes before one of its items.
    fn width_before(&self, run: &Run<'_>, line: &Line, item: usize) -> Lu {
        let mut width = Lu::ZERO;
        for piece in &line.pieces {
            match piece {
                Piece::OutOfFlow(found) if *found == item => break,
                Piece::Text {
                    width: text,
                    trim,
                    glyphs,
                    ..
                } if trim.0 > glyphs.0 => {
                    width += Lu::from_f32_ceil(*text);
                }
                Piece::Atomic(found) => {
                    if let Some(laid) = run.atomics.get(found) {
                        width += laid.frag.rect.w + laid.margin.horizontal();
                    }
                }
                _ => {}
            }
        }
        width
    }

    /// Adds one line. `room` is how far from the start of the content box it may begin, and how
    /// wide it may be; `end` says whether it is the last.
    #[allow(clippy::too_many_arguments)]
    fn add_line(
        &self,
        run: &mut Run<'_>,
        line: &Line,
        end: bool,
        room: (Lu, Lu),
        frag: &mut BoxFragment,
        y: &mut Lu,
        result: &mut InlineResult,
    ) {
        let origin = run.origin;
        if let Some(node) = line.block {
            let laid = self.layout_box(node, &Space::block(run.content_w, run.pct_h));
            *y += laid.top_strut.sum().clamp_min_zero();
            let height = laid.frag.rect.h;
            self.adopt(frag, laid.frag, origin.0 + laid.margin.left, origin.1 + *y);
            *y += height + laid.bottom_strut.sum().clamp_min_zero();
            result.lines += 1;
            return;
        }
        let visible = line.pieces.iter().any(|piece| match piece {
            Piece::Text { trim, glyphs, .. } => trim.0 > glyphs.0,
            Piece::Atomic(_) => true,
            Piece::Open(item) | Piece::Close(item) => match &run.items.items[*item] {
                Item::Open { style, .. } => {
                    let edges = self.edges(style, run.content_w);
                    (edges.0 + edges.1).0 != 0
                }
                _ => false,
            },
            Piece::OutOfFlow(_) => false,
        });
        // A line ended by `<br>` keeps its height even when it holds nothing.
        let forced_empty = line.last && !end;
        if !visible && !forced_empty {
            // Out-of-flow boxes still need a static position.
            for piece in &line.pieces {
                if let Piece::OutOfFlow(item) = piece
                    && let Item::OutOfFlow(node) = &run.items.items[*item]
                    && !self.floats_away(*node)
                {
                    frag.pending.push(Pending {
                        node: *node,
                        static_x: origin.0,
                        static_y: origin.1 + *y,
                        center_x: None,
                        center_y: None,
                    });
                }
            }
            return;
        }
        let start_aligned = matches!(
            run.style.text_align,
            TextAlign::Start | TextAlign::Left | TextAlign::Justify
        );
        let reshaped = self.reshape_line_end(run.items, line, start_aligned);
        let width = self.line_width(
            run.items,
            line,
            &run.atomics,
            run.content_w,
            reshaped.as_ref(),
        );
        let free = room.1 - width;
        let offset = match run.style.text_align {
            TextAlign::Center | TextAlign::WebkitCenter => (free / 2).clamp_min_zero(),
            TextAlign::Right => free.clamp_min_zero(),
            _ => Lu::ZERO,
        };
        let placed = self.place_line(
            run.items,
            line,
            &mut run.atomics,
            (&run.style, &run.metrics),
            run.content_w,
            reshaped,
        );
        let line_origin = (origin.0 + room.0 + offset, origin.1 + *y);
        for fragment in placed.fragments {
            frag.children
                .push(translate(fragment, line_origin.0, line_origin.1));
        }
        for (node, x) in placed.out_of_flow {
            if self.floats_away(node) {
                continue;
            }
            frag.pending.push(Pending {
                node,
                static_x: line_origin.0 + x,
                static_y: line_origin.1,
                center_x: None,
                center_y: None,
            });
        }
        result.first_baseline.get_or_insert(*y + placed.baseline);
        result.last_baseline = Some(*y + placed.baseline);
        result.width = result.width.max(width);
        *y += placed.height;
        result.lines += 1;
    }

    /// Positions the pieces of one line. Coordinates are relative to the line's top left.
    fn place_line(
        &self,
        items: &InlineItems,
        line: &Line,
        atomics: &mut HashMap<usize, Laid>,
        (block_style, strut_metrics): (&Rc<ComputedStyle>, &FontMetrics),
        content_w: Lu,
        reshaped: Option<Rc<ShapedText>>,
    ) -> Placed {
        struct OpenBox {
            item: Option<usize>,
            start: Lu,
            children: Vec<Fragment>,
            /// How far this box's baseline sits above the line's.
            shift: Lu,
        }
        let items = &items.items;
        let last_text = line
            .pieces
            .iter()
            .rposition(|piece| matches!(piece, Piece::Text { .. }));
        let content_after = last_text.is_some_and(|index| {
            line.pieces[index + 1..]
                .iter()
                .any(|piece| matches!(piece, Piece::Atomic(_)))
        });

        // First pass: the line's ascent and descent.
        let (mut ascent, mut descent) = self.leaded(block_style, strut_metrics);
        let mut tall: Vec<Lu> = Vec::new();
        let shift_of =
            |style: &ComputedStyle, metrics: &FontMetrics, parent: &FontMetrics| match style
                .vertical_align
            {
                VerticalAlign::Length(px) => Lu::from_f32(px),
                VerticalAlign::Sub => Lu::from_f32(-parent.ascent * 0.2),
                VerticalAlign::Super => Lu::from_f32(parent.ascent * 0.33),
                VerticalAlign::Middle => {
                    Lu::from_f32(parent.x_height / 2.0 - (metrics.ascent - metrics.descent) / 2.0)
                }
                _ => Lu::ZERO,
            };
        let mut shifts: Vec<(Lu, FontMetrics)> = vec![(Lu::ZERO, *strut_metrics)];
        let enter = |item: usize,
                     shifts: &mut Vec<(Lu, FontMetrics)>,
                     ascent: &mut Lu,
                     descent: &mut Lu| {
            if let Item::Open { style, metrics, .. } = &items[item] {
                let (parent_shift, parent_metrics) = shifts[shifts.len() - 1];
                let shift = parent_shift + shift_of(style, metrics, &parent_metrics);
                let (above, below) = self.leaded(style, metrics);
                *ascent = (*ascent).max(above + shift);
                *descent = (*descent).max(below - shift);
                shifts.push((shift, *metrics));
            }
        };
        for &item in &line.open {
            enter(item, &mut shifts, &mut ascent, &mut descent);
        }
        for piece in &line.pieces {
            match piece {
                Piece::Open(item) => enter(*item, &mut shifts, &mut ascent, &mut descent),
                Piece::Close(_) => {
                    if shifts.len() > 1 {
                        shifts.pop();
                    }
                }
                Piece::Atomic(item) => {
                    let Some(laid) = atomics.get(item) else {
                        continue;
                    };
                    let style = &laid.frag.style;
                    let height = laid.frag.rect.h + laid.margin.vertical();
                    let (parent_shift, parent_metrics) = shifts[shifts.len() - 1];
                    match style.vertical_align {
                        VerticalAlign::Top | VerticalAlign::Bottom => tall.push(height),
                        VerticalAlign::Middle => {
                            let middle = parent_shift + Lu::from_f32(parent_metrics.x_height / 2.0);
                            let above = Lu(height.0 / 2) + middle;
                            ascent = ascent.max(above);
                            descent = descent.max(height - above);
                        }
                        VerticalAlign::TextTop => {
                            let above = Lu::from_f32(parent_metrics.ascent) + parent_shift;
                            ascent = ascent.max(above);
                            descent = descent.max(height - above);
                        }
                        VerticalAlign::TextBottom => {
                            let below = Lu::from_f32(parent_metrics.descent) - parent_shift;
                            descent = descent.max(below);
                            ascent = ascent.max(height - below);
                        }
                        _ => {
                            let above = atomic_baseline(laid)
                                + parent_shift
                                + shift_of(style, &parent_metrics, &parent_metrics);
                            ascent = ascent.max(above);
                            descent = descent.max(height - above);
                        }
                    }
                }
                _ => {}
            }
        }
        let mut height = ascent + descent;
        for item_height in tall {
            height = height.max(item_height);
        }
        let baseline = ascent;

        // Second pass: fragments.
        let mut stack: Vec<OpenBox> = vec![OpenBox {
            item: None,
            start: Lu::ZERO,
            children: Vec::new(),
            shift: Lu::ZERO,
        }];
        let mut metrics_stack: Vec<FontMetrics> = vec![*strut_metrics];
        let mut out_of_flow = Vec::new();
        let mut x = Lu::ZERO;
        let open_box = |item: usize,
                        x: &mut Lu,
                        with_edge: bool,
                        stack: &mut Vec<OpenBox>,
                        metrics_stack: &mut Vec<FontMetrics>| {
            if let Item::Open { style, metrics, .. } = &items[item] {
                let parent_metrics = metrics_stack[metrics_stack.len() - 1];
                let shift =
                    stack[stack.len() - 1].shift + shift_of(style, metrics, &parent_metrics);
                let model = self.model(style, content_w);
                let start = *x
                    + if with_edge {
                        model.margin_or_zero().left
                    } else {
                        Lu::ZERO
                    };
                if with_edge {
                    *x += self.edges(style, content_w).0;
                }
                stack.push(OpenBox {
                    item: Some(item),
                    start,
                    children: Vec::new(),
                    shift,
                });
                metrics_stack.push(*metrics);
            }
        };
        let close_box = |x: &mut Lu,
                         with_edge: bool,
                         started_here: bool,
                         stack: &mut Vec<OpenBox>,
                         metrics_stack: &mut Vec<FontMetrics>| {
            if stack.len() < 2 {
                return;
            }
            let Some(open) = stack.pop() else {
                return;
            };
            metrics_stack.pop();
            let Some(Item::Open {
                node,
                style,
                metrics,
            }) = open.item.map(|item| &items[item])
            else {
                return;
            };
            let model = self.model(style, content_w);
            let mut end = *x;
            if with_edge {
                end += model.border.right + model.padding.right;
                *x += self.edges(style, content_w).1;
            }
            let (font_ascent, font_descent) =
                (Lu::from_f32(metrics.ascent), Lu::from_f32(metrics.descent));
            let top = baseline - open.shift - font_ascent - model.padding.top - model.border.top;
            let rect = LRect {
                x: open.start,
                y: top,
                w: end - open.start,
                h: font_ascent + font_descent + model.padding.vertical() + model.border.vertical(),
            };
            let mut border = model.border;
            let mut padding = model.padding;
            if !started_here {
                border.left = Lu::ZERO;
                padding.left = Lu::ZERO;
            }
            if !with_edge {
                border.right = Lu::ZERO;
                padding.right = Lu::ZERO;
            }
            let children = open
                .children
                .into_iter()
                .map(|child| translate(child, -rect.x, -rect.y))
                .collect();
            let fragment = Fragment::Box(BoxFragment {
                node: *node,
                style: Rc::clone(style),
                rect,
                border,
                padding,
                content: Content::InlineBox,
                children,
                first_baseline: None,
                last_baseline: None,
                pending: Vec::new(),
                content_size: (Lu::ZERO, Lu::ZERO),
            });
            if let Some(parent) = stack.last_mut() {
                parent.children.push(fragment);
            }
        };

        for &item in &line.open {
            open_box(item, &mut x, false, &mut stack, &mut metrics_stack);
        }
        let continued = line.open.len();
        let mut opened_here: Vec<bool> = vec![false; continued];
        for (index, piece) in line.pieces.iter().enumerate() {
            match piece {
                Piece::Open(item) => {
                    open_box(*item, &mut x, true, &mut stack, &mut metrics_stack);
                    opened_here.push(true);
                }
                Piece::Close(_) => {
                    let started = opened_here.pop().unwrap_or(false);
                    close_box(&mut x, true, started, &mut stack, &mut metrics_stack);
                }
                Piece::Text {
                    item,
                    glyphs,
                    width,
                    trim,
                } => {
                    let Item::Text {
                        node,
                        style,
                        shaped,
                        metrics,
                        start,
                        ..
                    } = &items[*item]
                    else {
                        continue;
                    };
                    let hangs = Some(index) == last_text && !content_after;
                    let (end, used) = if hangs { *trim } else { (glyphs.1, *width) };
                    let (items_shaped, first_glyph) = (shaped, glyphs.0);
                    let (shaped, glyphs, end, used) = match reshaped.as_ref().filter(|_| hangs) {
                        Some(reshaped) => (reshaped, (0, 0), reshaped.glyphs.len(), reshaped.width),
                        None => (shaped, *glyphs, end, used),
                    };
                    let advance = Lu::from_f32_ceil(used);
                    // Text that was shaped again starts somewhere inside the rest.
                    let offset = match (&reshaped, hangs, &self.doc.node(*node).data) {
                        (Some(_), true, NodeData::Text(raw)) => {
                            let first = items_shaped.glyphs.get(first_glyph);
                            let inside = first.map_or(0, |glyph| glyph.cluster as usize);
                            raw_offset(raw, *start, style, inside)
                        }
                        _ => *start,
                    };
                    if end > glyphs.0 {
                        let shift = stack[stack.len() - 1].shift;
                        let fragment = Fragment::Text(TextFragment {
                            node: *node,
                            style: Rc::clone(style),
                            x,
                            baseline: baseline - shift,
                            width: advance,
                            ascent: Lu::from_f32(metrics.ascent),
                            descent: Lu::from_f32(metrics.descent),
                            shaped: Rc::clone(shaped),
                            glyphs: (glyphs.0, end),
                            offset,
                        });
                        if let Some(top) = stack.last_mut() {
                            top.children.push(fragment);
                        }
                    }
                    x += advance;
                }
                Piece::Atomic(item) => {
                    let Some(laid) = atomics.remove(item) else {
                        continue;
                    };
                    let style = Rc::clone(&laid.frag.style);
                    let box_height = laid.frag.rect.h + laid.margin.vertical();
                    let parent_metrics = metrics_stack[metrics_stack.len() - 1];
                    let parent_shift = stack[stack.len() - 1].shift;
                    let top = match style.vertical_align {
                        VerticalAlign::Top => Lu::ZERO,
                        VerticalAlign::Bottom => height - box_height,
                        VerticalAlign::Middle => {
                            baseline
                                - parent_shift
                                - Lu::from_f32(parent_metrics.x_height / 2.0)
                                - Lu(box_height.0 / 2)
                        }
                        VerticalAlign::TextTop => {
                            baseline - parent_shift - Lu::from_f32(parent_metrics.ascent)
                        }
                        VerticalAlign::TextBottom => {
                            baseline - parent_shift + Lu::from_f32(parent_metrics.descent)
                                - box_height
                        }
                        _ => {
                            baseline
                                - parent_shift
                                - shift_of(&style, &parent_metrics, &parent_metrics)
                                - atomic_baseline(&laid)
                        }
                    };
                    let mut child = laid.frag;
                    child.rect.x = x + laid.margin.left;
                    child.rect.y = top + laid.margin.top;
                    x += child.rect.w + laid.margin.horizontal();
                    // Pending boxes ride along inside the fragment until it is adopted.
                    if let Some(top) = stack.last_mut() {
                        top.children.push(Fragment::Box(child));
                    }
                }
                Piece::OutOfFlow(item) => {
                    if let Item::OutOfFlow(node) = &items[*item] {
                        out_of_flow.push((*node, x));
                    }
                }
            }
        }
        while stack.len() > 1 {
            let started = opened_here.pop().unwrap_or(false);
            close_box(&mut x, false, started, &mut stack, &mut metrics_stack);
        }
        let fragments = stack.pop().map(|root| root.children).unwrap_or_default();
        Placed {
            fragments,
            out_of_flow,
            baseline,
            height,
        }
    }

    /// Cuts text that overflows a clipped, unwrapped line and ends it with an ellipsis.
    fn ellipsize(
        &self,
        frag: &mut BoxFragment,
        style: &Rc<ComputedStyle>,
        right: Lu,
        ends: Option<usize>,
    ) {
        let overflowing = frag.children.iter().any(|child| match child {
            Fragment::Text(text) => text.x + text.width > right,
            Fragment::Box(inner) => {
                inner.content == Content::InlineBox && inner.rect.right() > right
            }
        });
        if !overflowing && ends.is_none() {
            return;
        }
        let ellipsis = self.fonts.shape(style, "\u{2026}");
        let ellipsis_w = Lu::from_f32_ceil(ellipsis.width);
        let limit = right - ellipsis_w;
        let metrics = self.fonts.metrics(style);
        let mut cut: Option<(usize, Lu, Lu)> = None;
        for (index, child) in frag.children.iter_mut().enumerate() {
            let on_last = ends.is_some_and(|start| index >= start);
            if ends.is_some() && !on_last {
                continue;
            }
            // Where more lines follow, the last one ends with dots even if they fit.
            let end = last_text(child).filter(|_| on_last);
            cut = end.map(|(x, baseline)| (index, x, baseline)).or(cut);
            if let Some((x, baseline)) = cut_text(child, limit) {
                cut = Some((index, x, baseline));
                break;
            }
        }
        if let Some((index, x, baseline)) = cut {
            frag.children.truncate(index + 1);
            frag.children.push(Fragment::Text(TextFragment {
                node: frag.node,
                style: Rc::clone(style),
                x,
                baseline,
                width: ellipsis_w,
                ascent: Lu::from_f32(metrics.ascent),
                descent: Lu::from_f32(metrics.descent),
                glyphs: (0, ellipsis.glyphs.len()),
                offset: 0,
                shaped: ellipsis,
            }));
        }
    }
}

/// Where the last text of an inline fragment ends, and its baseline.
fn last_text(fragment: &Fragment) -> Option<(Lu, Lu)> {
    match fragment {
        Fragment::Text(text) => Some((text.x + text.width, text.baseline)),
        Fragment::Box(inner) if inner.content == Content::InlineBox => {
            inner.children.iter().rev().find_map(last_text)
        }
        Fragment::Box(_) => None,
    }
}

/// Keeps the glyphs of an inline fragment that end before `limit`, if some do not. Returns where
/// they end, and their baseline.
fn cut_text(fragment: &mut Fragment, limit: Lu) -> Option<(Lu, Lu)> {
    match fragment {
        Fragment::Text(text) => {
            if text.x + text.width <= limit {
                return None;
            }
            let start = text.shaped.glyphs[text.glyphs.0].x;
            let mut end = text.glyphs.0;
            let mut used = 0.0;
            for glyph in &text.shaped.glyphs[text.glyphs.0..text.glyphs.1] {
                let glyph_end = glyph.x + glyph.advance - start;
                if text.x + Lu::from_f32_ceil(glyph_end) > limit {
                    break;
                }
                used = glyph_end;
                end += 1;
            }
            text.glyphs.1 = end;
            text.width = Lu::from_f32_ceil(used);
            Some((text.x + text.width, text.baseline))
        }
        Fragment::Box(inner) if inner.content == Content::InlineBox => {
            let children = inner.children.iter_mut().enumerate();
            let (index, cut) = children
                .filter_map(|(index, child)| Some((index, cut_text(child, limit)?)))
                .next()?;
            inner.children.truncate(index + 1);
            inner.rect.w = (cut.0 - inner.rect.x).max(Lu::ZERO);
            Some(cut)
        }
        Fragment::Box(_) => None,
    }
}

struct Placed {
    fragments: Vec<Fragment>,
    out_of_flow: Vec<(NodeId, Lu)>,
    baseline: Lu,
    height: Lu,
}

/// The distance from the top of an atomic inline's margin box to its baseline.
fn atomic_baseline(laid: &Laid) -> Lu {
    let style = &laid.frag.style;
    let bottom = laid.margin.top + laid.frag.rect.h + laid.margin.bottom;
    let from_content = match style.display {
        Display::InlineBlock if style.overflow_x.clips() || style.overflow_y.clips() => None,
        Display::InlineBlock => laid.frag.last_baseline,
        Display::InlineFlex | Display::InlineGrid => laid.frag.first_baseline,
        _ => None,
    };
    match from_content {
        Some(baseline) => laid.margin.top + baseline,
        None => bottom,
    }
}

/// Moves the out-of-flow boxes waiting inside freshly placed line content up to `frag`.
fn lift_pending(frag: &mut BoxFragment, from: usize) {
    fn collect(fragment: &mut Fragment, x: Lu, y: Lu, out: &mut Vec<Pending>) {
        let Fragment::Box(inner) = fragment else {
            return;
        };
        let (x, y) = (x + inner.rect.x, y + inner.rect.y);
        for mut entry in std::mem::take(&mut inner.pending) {
            entry.static_x += x;
            entry.static_y += y;
            out.push(entry);
        }
        if inner.content == Content::InlineBox {
            for child in &mut inner.children {
                collect(child, x, y, out);
            }
        }
    }
    let mut lifted = Vec::new();
    for child in &mut frag.children[from..] {
        collect(child, Lu::ZERO, Lu::ZERO, &mut lifted);
    }
    frag.pending.extend(lifted);
}

fn translate(mut fragment: Fragment, dx: Lu, dy: Lu) -> Fragment {
    match &mut fragment {
        Fragment::Box(inner) => {
            inner.rect.x += dx;
            inner.rect.y += dy;
        }
        Fragment::Text(text) => {
            text.x += dx;
            text.baseline += dy;
        }
    }
    fragment
}

fn capitalize(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut start = true;
    for c in text.chars() {
        if start && c.is_alphabetic() {
            out.extend(c.to_uppercase());
        } else {
            out.push(c);
        }
        start = !c.is_alphanumeric() && c != '\'';
    }
    out
}

/// Splits shaped text into segments at the places a line may break.
pub(crate) fn segments(
    shaped: &ShapedText,
    wrap: bool,
    emergencies: bool,
    anywhere: bool,
) -> Vec<Segment> {
    let text = shaped.text.as_str();
    let glyphs = &shaped.glyphs;
    // Byte offsets where a new segment starts, and whether a break is allowed before it.
    let mut boundaries: Vec<(usize, bool, bool)> = Vec::new();
    let chars: Vec<(usize, char)> = text.char_indices().collect();
    for (index, &(offset, c)) in chars.iter().enumerate() {
        if index == 0 {
            continue;
        }
        let previous = chars[index - 1].1;
        let before = index.checked_sub(2).map(|i| chars[i].1);
        let boundary = if c == ' ' || previous == ' ' {
            Some(previous == ' ')
        } else if matches!(previous, '-' | '\u{2010}' | '/') {
            (c.is_alphabetic() && before.is_some_and(char::is_alphanumeric)).then_some(true)
        } else if matches!(previous, '\u{2013}' | '\u{2014}' | '\u{200b}')
            || c == '\u{2014}'
            || anywhere
        {
            Some(true)
        } else {
            None
        };
        match boundary {
            Some(breakable) => boundaries.push((offset, breakable, false)),
            None if emergencies && wrap => boundaries.push((offset, true, true)),
            None => {}
        }
    }
    boundaries.push((text.len(), true, false));

    let glyph_at =
        |offset: usize| glyphs.partition_point(|glyph| (glyph.cluster as usize) < offset);
    let mut out = Vec::new();
    let mut start = 0usize;
    for (end, ..) in &boundaries {
        let (g0, g1) = (glyph_at(start), glyph_at(*end));
        let width: f32 = glyphs[g0..g1].iter().map(|glyph| glyph.advance).sum();
        let space = text[start..*end].chars().all(|c| c == ' ');
        out.push(Segment {
            glyphs: (g0, g1),
            width,
            space,
            break_after: false,
            emergency: false,
        });
        start = *end;
    }
    // A break is allowed after a segment when the boundary that ends it says so.
    for (index, (_, breakable, emergency)) in boundaries.iter().enumerate() {
        let segment = &mut out[index];
        segment.emergency = *emergency;
        let at_end = index + 1 == boundaries.len();
        segment.break_after = wrap && if at_end { segment.space } else { *breakable };
    }
    // A break never falls before a space, only after it.
    for index in 0..out.len().saturating_sub(1) {
        if out[index + 1].space && !out[index].space {
            out[index].break_after = false;
        }
    }
    out
}
