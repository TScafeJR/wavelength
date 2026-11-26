//! Block flow: children stack down the page and adjoining margins collapse.

use std::rc::Rc;

use super::{
    BoxFragment, Content, Fragment, LRect, Layout, Model, Pending, Sides, Space, Strut,
    TextFragment,
};
use crate::dom::NodeId;
use crate::engine::style::{Clear, ComputedStyle, Float, ListStyle, TextAlign};
use crate::units::Lu;
use crate::values::{CssColor, LengthPct};

/// What laying out a block container's children produced.
pub(crate) struct Flow {
    /// The content height, not counting margins that escape.
    pub height: Lu,
    /// Margins adjoining the top of the content.
    pub top_strut: Strut,
    /// Margins adjoining the bottom of the content.
    pub bottom_strut: Strut,
    /// Whether nothing with any height was placed.
    pub empty: bool,
}

/// A stretch of a block container's children: one block, or a run of inline content.
enum Part {
    Block(NodeId),
    Inline(Vec<NodeId>),
    OutOfFlow(NodeId),
    Float(NodeId),
}

impl Layout<'_> {
    fn parts(&self, node: NodeId) -> Vec<Part> {
        let children = self.children(node);
        let any_block = children.iter().any(|&child| {
            !self.is_text(child)
                && !self.is_inline_level(child)
                && !self.style(child).is_out_of_flow()
                && self.style(child).float == Float::None
        });
        let mut parts = Vec::new();
        let mut run: Vec<NodeId> = Vec::new();
        for child in children {
            let out_of_flow = !self.is_text(child) && self.style(child).is_out_of_flow();
            let float =
                !self.is_text(child) && !out_of_flow && self.style(child).float != Float::None;
            if float {
                // Among text a float belongs to the line it is met on.
                if any_block && run.iter().all(|&node| self.is_space(node)) {
                    run.clear();
                    parts.push(Part::Float(child));
                } else {
                    run.push(child);
                }
                continue;
            }
            if any_block && out_of_flow {
                // Between blocks the static position is the current block offset.
                if !run.is_empty() {
                    parts.push(Part::Inline(std::mem::take(&mut run)));
                }
                parts.push(Part::OutOfFlow(child));
            } else if out_of_flow || self.is_inline_level(child) {
                run.push(child);
            } else {
                if !run.is_empty() {
                    parts.push(Part::Inline(std::mem::take(&mut run)));
                }
                parts.push(Part::Block(child));
            }
        }
        if !run.is_empty() {
            parts.push(Part::Inline(run));
        }
        parts
    }

    fn is_space(&self, node: NodeId) -> bool {
        self.is_text(node)
            && self.style(node).white_space().collapse
            && self.doc.text_content(node).trim().is_empty()
    }

    /// Lays out the children of a block container into `frag`.
    pub(crate) fn layout_flow(
        &self,
        node: NodeId,
        frag: &mut BoxFragment,
        content_w: Lu,
        pct_h: Option<Lu>,
        top_can_escape: bool,
        model: &Model,
    ) -> Flow {
        let origin_x = model.border.left + model.padding.left;
        let origin_y = model.border.top + model.padding.top;
        let mut y = Lu::ZERO;
        let mut strut = Strut::default();
        let mut top_strut = Strut::default();
        let mut at_top = true;
        let mut empty = true;
        let mut widest = Lu::ZERO;

        for (index, part) in self.parts(node).into_iter().enumerate() {
            match part {
                Part::OutOfFlow(child) => {
                    frag.pending.push(Pending {
                        node: child,
                        static_x: origin_x,
                        static_y: origin_y + y + if at_top { Lu::ZERO } else { strut.sum() },
                        center_x: None,
                        center_y: None,
                    });
                }
                Part::Float(child) => {
                    let top = match at_top && top_can_escape {
                        true => y,
                        false => y + strut.sum(),
                    };
                    let content = (origin_x, content_w);
                    self.place_float(child, frag, content, origin_y + top, pct_h, None);
                }
                Part::Inline(children) => {
                    let line_y = if at_top && top_can_escape {
                        y
                    } else {
                        y + strut.sum()
                    };
                    let result = self.layout_inline(
                        (node, index),
                        &children,
                        frag,
                        content_w,
                        (origin_x, origin_y + line_y),
                        pct_h,
                    );
                    if result.lines == 0 {
                        continue;
                    }
                    if at_top {
                        top_strut = strut;
                        at_top = false;
                        if !top_can_escape {
                            // Already included in `line_y`.
                        }
                    }
                    if let Some(baseline) = result.first_baseline {
                        frag.first_baseline
                            .get_or_insert(origin_y + line_y + baseline);
                    }
                    if let Some(baseline) = result.last_baseline {
                        frag.last_baseline = Some(origin_y + line_y + baseline);
                    }
                    y = line_y + result.height;
                    widest = widest.max(result.width);
                    strut = Strut::default();
                    empty = false;
                }
                Part::Block(child) => {
                    let mut space = Space::block(content_w, pct_h);
                    let mut beside = Lu::ZERO;
                    let mut cleared = false;
                    let laid = if self.any_floats {
                        let style = self.style(child);
                        let mut met = strut;
                        met.merge(self.meeting_margins(child, content_w));
                        let expected = match at_top && top_can_escape {
                            true => y,
                            false => y + met.sum(),
                        };
                        let own = self.is_bfc_root(child, style);
                        let content = (origin_x, content_w);
                        let top = origin_y + expected;
                        let (shift, below) =
                            self.beside_floats(child, &mut space, content, top, own);
                        beside = shift;
                        if let Some(below) = below {
                            // Below what it is kept clear of, the box starts anew.
                            if at_top {
                                top_strut = strut;
                            }
                            (at_top, empty, cleared) = (false, false, true);
                            y = below - origin_y;
                            strut = Strut::default();
                        }
                        let left = self.model(style, content_w).margin_or_zero().left;
                        let offset = (origin_x + beside + left, below.unwrap_or(top));
                        self.offset_floats(offset, || self.layout_box(child, &space))
                    } else {
                        self.layout_box(child, &space)
                    };
                    let mut x = origin_x + beside + laid.margin.left;
                    if frag.style.text_align == TextAlign::WebkitCenter {
                        let model = self.model(self.style(child), content_w);
                        let free = content_w - laid.frag.rect.w - laid.margin.horizontal();
                        if model.margin[1].is_some() && model.margin[3].is_some() {
                            x += (free / 2).clamp_min_zero();
                        }
                    }
                    if cleared {
                        strut = Strut::default();
                    }
                    if laid.collapses_through {
                        strut.merge(laid.top_strut);
                        let child_y = if cleared || at_top && top_can_escape {
                            y
                        } else {
                            y + strut.sum()
                        };
                        self.adopt(frag, laid.frag, x, origin_y + child_y);
                        continue;
                    }
                    strut.merge(laid.top_strut);
                    let child_y = if cleared {
                        y
                    } else if at_top && top_can_escape {
                        top_strut = strut;
                        y
                    } else {
                        y + strut.sum()
                    };
                    at_top = false;
                    empty = false;
                    let height = laid.frag.rect.h;
                    widest = widest.max(laid.frag.rect.w + laid.margin.horizontal());
                    if let Some(baseline) = laid.frag.first_baseline {
                        frag.first_baseline
                            .get_or_insert(origin_y + child_y + baseline);
                    }
                    if let Some(baseline) = laid.frag.last_baseline {
                        frag.last_baseline = Some(origin_y + child_y + baseline);
                    }
                    self.adopt(frag, laid.frag, x, origin_y + child_y);
                    y = child_y + height;
                    strut = laid.bottom_strut;
                }
            }
        }
        if self.tag(node) == "fieldset" {
            y -= self.lift_legend(frag);
        }
        frag.content_size = (widest, y);
        if empty {
            // Everything collapsed: the margins all adjoin each other.
            return Flow {
                height: Lu::ZERO,
                top_strut: strut,
                bottom_strut: strut,
                empty: true,
            };
        }
        Flow {
            height: y,
            top_strut,
            bottom_strut: strut,
            empty,
        }
    }

    /// Puts the legend of a fieldset into its top border, and moves what follows up to it.
    /// Returns by how much.
    fn lift_legend(&self, frag: &mut BoxFragment) -> Lu {
        let legend = frag.children.iter().position(
            |child| matches!(child, Fragment::Box(child) if self.tag(child.node) == "legend"),
        );
        let Some(Fragment::Box(legend)) = legend.and_then(|at| frag.children.get(at)) else {
            return Lu::ZERO;
        };
        let (node, height) = (legend.node, legend.rect.h);
        let border = frag.border.top;
        let shift = height.min(border);
        for child in &mut frag.children {
            match child {
                Fragment::Box(child) if child.node == node => {
                    child.rect.y = ((border - height) / 2).clamp_min_zero();
                }
                Fragment::Box(child) => child.rect.y -= shift,
                Fragment::Text(text) => text.baseline -= shift,
            }
        }
        frag.first_baseline = frag.first_baseline.map(|baseline| baseline - shift);
        frag.last_baseline = frag.last_baseline.map(|baseline| baseline - shift);
        shift
    }

    /// Adds the marker of a list item, outside its content box, beside the first line.
    pub(crate) fn add_marker(&self, node: NodeId, frag: &mut BoxFragment) {
        let style = Rc::clone(&frag.style);
        if style.list_style == ListStyle::None {
            return;
        }
        let metrics = self.fonts.metrics(&style);
        let ascent = metrics.ascent as i32;
        let content_left = frag.border.left + frag.padding.left;
        let baseline = frag.first_baseline.unwrap_or_else(|| {
            let line_height = match style.line_height {
                crate::engine::style::LineHeight::Normal => metrics.line_spacing,
                crate::engine::style::LineHeight::Number(factor) => factor * style.font_size,
                crate::engine::style::LineHeight::Px(px) => px,
            };
            let half_leading = ((line_height - metrics.ascent - metrics.descent) / 2.0).floor();
            frag.border.top + frag.padding.top + Lu::from_f32(metrics.ascent + half_leading)
        });
        if style.list_style == ListStyle::Decimal {
            // The item's number among its siblings, honouring `start`.
            let parent = self.doc.node(node).parent;
            let start = parent
                .and_then(|parent| self.doc.element(parent))
                .and_then(|element| element.attribute("start"))
                .and_then(|value| value.trim().parse::<i64>().ok())
                .unwrap_or(1);
            let before = parent.map_or(0, |parent| {
                self.doc
                    .node(parent)
                    .children
                    .iter()
                    .take_while(|&&sibling| sibling != node)
                    .filter(|&&sibling| self.tag(sibling) == "li")
                    .count()
            });
            let shaped = self
                .fonts
                .shape(&style, &format!("{}. ", start + before as i64));
            let width = Lu::from_f32_ceil(shaped.width);
            frag.children.push(Fragment::Text(TextFragment {
                node,
                style: Rc::clone(&style),
                x: content_left - width,
                baseline,
                width,
                ascent: Lu::from_f32(metrics.ascent),
                descent: Lu::from_f32(metrics.descent),
                glyphs: (0, shaped.glyphs.len()),
                offset: 0,
                shaped,
            }));
            return;
        }
        // Chrome sizes bullets from the font's ascent and keeps them seven pixels from the text.
        let offset = ascent * 2 / 3;
        let size = (offset + 1) / 2;
        let mut marker = ComputedStyle::inherit(&style);
        let half = LengthPct { px: 0.0, pct: 50.0 };
        if style.list_style != ListStyle::Square {
            marker.radius_top_left = (half, half);
            marker.radius_top_right = (half, half);
            marker.radius_bottom_right = (half, half);
            marker.radius_bottom_left = (half, half);
        }
        let mut border = Sides::default();
        if style.list_style == ListStyle::Circle {
            for (width, line) in [
                (&mut marker.border_top_width, &mut marker.border_top_style),
                (
                    &mut marker.border_right_width,
                    &mut marker.border_right_style,
                ),
                (
                    &mut marker.border_bottom_width,
                    &mut marker.border_bottom_style,
                ),
                (&mut marker.border_left_width, &mut marker.border_left_style),
            ] {
                *width = 1.0;
                *line = crate::engine::style::BorderStyle::Solid;
            }
            border = Sides {
                top: Lu::px(1),
                right: Lu::px(1),
                bottom: Lu::px(1),
                left: Lu::px(1),
            };
        } else {
            marker.background_color = CssColor::Rgba(style.color);
        }
        frag.children.push(Fragment::Box(BoxFragment {
            node,
            style: Rc::new(marker),
            rect: LRect {
                x: content_left - Lu::px(offset + 7),
                y: baseline - Lu::px(ascent) + Lu::px(3 * (ascent - offset) / 2),
                w: Lu::px(size),
                h: Lu::px(size),
            },
            border,
            padding: Sides::default(),
            content: Content::Anonymous,
            children: Vec::new(),
            first_baseline: None,
            last_baseline: None,
            pending: Vec::new(),
            content_size: (Lu::ZERO, Lu::ZERO),
        }));
    }

    /// The min-content and max-content widths of a block container's content.
    pub(crate) fn flow_min_max(&self, node: NodeId, _style: &ComputedStyle) -> (Lu, Lu) {
        let (mut min, mut max) = (Lu::ZERO, Lu::ZERO);
        // Floats line up next to each other, and next to the text that follows.
        let mut floating = Lu::ZERO;
        for (index, part) in self.parts(node).into_iter().enumerate() {
            let (part_min, part_max) = match part {
                Part::OutOfFlow(_) => continue,
                Part::Float(child) => {
                    let (child_min, child_max) = self.min_max(child);
                    let margin = self
                        .model(self.style(child), Lu::ZERO)
                        .margin_or_zero()
                        .horizontal();
                    if self.style(child).clear != Clear::None {
                        floating = Lu::ZERO;
                    }
                    floating += child_max + margin;
                    (child_min + margin, floating)
                }
                Part::Inline(children) => {
                    let (text_min, text_max) = self.inline_min_max((node, index), &children);
                    (text_min, text_max + floating)
                }
                Part::Block(child) => {
                    let (child_min, child_max) = self.min_max(child);
                    let margin = self
                        .model(self.style(child), Lu::ZERO)
                        .margin_or_zero()
                        .horizontal();
                    let own = self.is_bfc_root(child, self.style(child));
                    let beside = if own { floating } else { Lu::ZERO };
                    (child_min + margin, child_max + margin + beside)
                }
            };
            min = min.max(part_min);
            max = max.max(part_max);
        }
        (min, max)
    }
}

/// Moves a fragment's children down by `dy`.
pub(crate) fn shift_children(frag: &mut BoxFragment, from: usize, dx: Lu, dy: Lu) {
    for child in &mut frag.children[from..] {
        match child {
            Fragment::Box(child) => {
                child.rect.x += dx;
                child.rect.y += dy;
            }
            Fragment::Text(text) => {
                text.x += dx;
                text.baseline += dy;
            }
        }
    }
}
