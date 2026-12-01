//! Block flow: children stack down the page and adjoining margins collapse.

use std::rc::Rc;

use super::{BoxFragment, Content, Fragment, LRect, Layout, Model, Pending, Sides, Space, Strut, TextFragment};
use crate::dom::NodeId;
use crate::engine::style::{ComputedStyle, ListStyle};
use crate::values::{CssColor, LengthPct};
use crate::units::Lu;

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
}

impl Layout<'_> {
    fn parts(&self, node: NodeId) -> Vec<Part> {
        let children = self.children(node);
        let any_block = children.iter().any(|&child| {
            !self.is_text(child)
                && !self.is_inline_level(child)
                && !self.style(child).is_out_of_flow()
        });
        let mut parts = Vec::new();
        let mut run: Vec<NodeId> = Vec::new();
        for child in children {
            let out_of_flow = !self.is_text(child) && self.style(child).is_out_of_flow();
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
                    let laid = self.layout_box(child, &Space::block(content_w, pct_h));
                    let x = origin_x + laid.margin.left;
                    if laid.collapses_through {
                        strut.merge(laid.top_strut);
                        let child_y = if at_top && top_can_escape {
                            y
                        } else {
                            y + strut.sum()
                        };
                        self.adopt(frag, laid.frag, x, origin_y + child_y);
                        continue;
                    }
                    strut.merge(laid.top_strut);
                    let child_y = if at_top && top_can_escape {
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
            let shaped = Rc::new(self.fonts.shape(&style, &format!("{}. ", start + before as i64)));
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
                (&mut marker.border_right_width, &mut marker.border_right_style),
                (&mut marker.border_bottom_width, &mut marker.border_bottom_style),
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
        for (index, part) in self.parts(node).into_iter().enumerate() {
            let (part_min, part_max) = match part {
                Part::OutOfFlow(_) => continue,
                Part::Inline(children) => self.inline_min_max((node, index), &children),
                Part::Block(child) => {
                    let (child_min, child_max) = self.min_max(child);
                    let margin = self
                        .model(self.style(child), Lu::ZERO)
                        .margin_or_zero()
                        .horizontal();
                    (child_min + margin, child_max + margin)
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
