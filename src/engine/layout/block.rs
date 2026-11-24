//! Block flow: children stack down the page and adjoining margins collapse.

use super::{BoxFragment, Fragment, Layout, Model, Pending, Space, Strut};
use crate::dom::NodeId;
use crate::engine::style::ComputedStyle;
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
