//! Floats: boxes that move to a side and let what follows flow around them.

use super::{BoxFragment, Layout, Space, Strut};
use crate::dom::NodeId;
use crate::engine::style::{Clear, Display, Float, Size};
use crate::units::Lu;

/// A float's margin box, in the coordinates of its block formatting context.
#[derive(Debug, Clone, Copy)]
struct Placed {
    side: Float,
    x0: Lu,
    x1: Lu,
    y0: Lu,
    y1: Lu,
}

/// The floats of one block formatting context.
#[derive(Debug, Clone, Default)]
pub(crate) struct Floats {
    placed: Vec<Placed>,
    /// Floats do not go above those before them.
    top: Lu,
    /// Where the border box of the container being laid out is.
    pub origin: (Lu, Lu),
}

impl Floats {
    pub fn is_empty(&self) -> bool {
        self.placed.is_empty()
    }

    /// What is left between the floats of a stretch from `x0` to `x1`.
    pub fn interval(&self, y: Lu, height: Lu, x0: Lu, x1: Lu) -> (Lu, Lu) {
        let bottom = y + height.max(Lu(1));
        let (mut left, mut right) = (x0, x1);
        for float in &self.placed {
            if float.y0 < bottom && float.y1 > y {
                match float.side {
                    Float::Left => left = left.max(float.x1),
                    _ => right = right.min(float.x0),
                }
            }
        }
        (left, right)
    }

    /// Where the next float below `y` ends.
    pub fn next_edge(&self, y: Lu) -> Option<Lu> {
        let edges = self.placed.iter().map(|float| float.y1);
        edges.filter(|edge| *edge > y).min()
    }

    /// Where the floats on the given sides end.
    pub fn bottom(&self, clear: Clear) -> Option<Lu> {
        let counts = |side: Float| match clear {
            Clear::None => false,
            Clear::Left => side == Float::Left,
            Clear::Right => side == Float::Right,
            Clear::Both => true,
        };
        let floats = self.placed.iter().filter(|float| counts(float.side));
        floats.map(|float| float.y1).max()
    }
}

impl Layout<'_> {
    /// Runs the layout of a box that keeps its floats, and those outside, to itself. Returns
    /// where its floats end.
    pub(crate) fn with_floats<T>(&self, inner: impl FnOnce() -> T) -> (T, Option<Lu>) {
        let outer = self.floats.take();
        let result = inner();
        let own = self.floats.replace(outer);
        (result, own.bottom(Clear::Both))
    }

    /// Runs the layout of a box inside this one, whose border box starts at the given offset.
    pub(crate) fn offset_floats<T>(&self, by: (Lu, Lu), inner: impl FnOnce() -> T) -> T {
        let before = self.floats.borrow().origin;
        self.floats.borrow_mut().origin = (before.0 + by.0, before.1 + by.1);
        let result = inner();
        self.floats.borrow_mut().origin = before;
        result
    }

    /// The margins that meet at the top of a box, as far as that is known ahead.
    pub(crate) fn meeting_margins(&self, node: NodeId, avail_w: Lu) -> Strut {
        let style = self.style(node);
        let model = self.model(style, avail_w);
        let mut strut = Strut::of(model.margin_or_zero().top);
        let edge = (model.border.top + model.padding.top).0 > 0;
        if !edge && !self.is_bfc_root(node, style) {
            let first = self.children(node).into_iter().find(|&child| {
                if self.is_text(child) {
                    return !self.is_blank(child);
                }
                let style = self.style(child);
                !style.is_out_of_flow() && style.float == Float::None
            });
            if let Some(first) = first
                && !self.is_text(first)
                && !self.is_inline_level(first)
                && self.style(first).clear == Clear::None
            {
                strut.merge(self.meeting_margins(first, avail_w));
            }
        }
        strut
    }

    fn is_blank(&self, node: NodeId) -> bool {
        self.doc.text_content(node).trim().is_empty()
    }

    /// Where a block goes next to floats: how far it moves in, and where it starts if it has to
    /// start lower than `top`. One that keeps floats out (`own`) is made to fit beside them.
    pub(crate) fn beside_floats(
        &self,
        node: NodeId,
        space: &mut Space,
        content: (Lu, Lu),
        top: Lu,
        own: bool,
    ) -> (Lu, Option<Lu>) {
        let style = self.style(node);
        // A copy, as measuring the box may lay out floats of its own.
        let floats = self.floats.borrow().clone();
        if floats.is_empty() {
            return (Lu::ZERO, None);
        }
        let origin = floats.origin;
        let start = origin.1 + top;
        let mut y = start;
        let mut lower = false;
        if let Some(bottom) = floats.bottom(style.clear)
            && bottom > y
        {
            (y, lower) = (bottom, true);
        }
        let mut shift = Lu::ZERO;
        if own {
            let (x0, x1) = (origin.0 + content.0, origin.0 + content.0 + content.1);
            let margin = self.model(style, content.1).margin_or_zero();
            let stretches = style.width == Size::Auto
                && !self.is_replaced(node)
                && !matches!(style.display, Display::Table | Display::InlineTable);
            loop {
                let (left, right) = floats.interval(y, Lu(1), x0, x1);
                let room = (right - left).max(Lu::ZERO);
                let full = (left, right) == (x0, x1);
                let needed = match stretches {
                    _ if full => Lu::ZERO,
                    true => self.min_max(node).0 + margin.horizontal(),
                    false => {
                        let extra = self.model(style, content.1).pb_w();
                        let set = self.border_box_size(style.width, style, Some(content.1), extra);
                        let width = set.unwrap_or_else(|| {
                            let (min, max) = self.min_max(node);
                            max.min(room).max(min)
                        });
                        width + margin.horizontal()
                    }
                };
                if needed <= room || full {
                    if !full {
                        shift = left - x0;
                        if stretches {
                            let width = room - margin.horizontal();
                            let model = self.model(style, content.1);
                            let width = self.clamp_w(node, style, &model, width, content.1);
                            space.force_w = Some(width);
                        } else if style.width == Size::Auto {
                            space.avail_w = room;
                        }
                    }
                    break;
                }
                let Some(edge) = floats.next_edge(y) else {
                    break;
                };
                (y, lower) = (edge, true);
            }
        }
        (shift, lower.then(|| y - origin.1))
    }

    /// Places a float at or below `top`, which is an offset from the border box of `frag`.
    /// `content` is where the content box starts and how wide it is. Returns whether it fits
    /// beside `beside` of other content on the line that starts there; if not, nothing is done.
    pub(crate) fn place_float(
        &self,
        node: NodeId,
        frag: &mut BoxFragment,
        content: (Lu, Lu),
        top: Lu,
        pct_h: Option<Lu>,
        beside: Option<Lu>,
    ) -> bool {
        let style = self.style(node);
        let space = Space {
            shrink: true,
            ..Space::block(content.1, pct_h)
        };
        let (laid, _) = self.with_floats(|| self.layout_box(node, &space));
        let width = laid.frag.rect.w + laid.margin.horizontal();
        let height = laid.frag.rect.h + laid.margin.vertical();
        let mut floats = self.floats.borrow_mut();
        let origin = floats.origin;
        let (x0, x1) = (
            origin.0 + content.0,
            origin.0 + content.0 + content.1.max(Lu::ZERO),
        );
        let start = origin.1 + top;
        let mut y = start.max(floats.top);
        if let Some(bottom) = floats.bottom(style.clear) {
            y = y.max(bottom);
        }
        let (mut left, mut right) = floats.interval(y, height, x0, x1);
        if let Some(beside) = beside
            && (y > start || right - left < width + beside)
        {
            return false;
        }
        while right - left < width && (left, right) != (x0, x1) {
            let Some(edge) = floats.next_edge(y) else {
                break;
            };
            y = edge;
            (left, right) = floats.interval(y, height, x0, x1);
        }
        let x = match style.float {
            Float::Right => (right - width).max(left.min(right - width)),
            _ => left,
        };
        floats.top = y;
        floats.placed.push(Placed {
            side: style.float,
            x0: x,
            x1: x + width,
            y0: y,
            y1: y + height,
        });
        drop(floats);
        let at = (
            x - origin.0 + laid.margin.left,
            y - origin.1 + laid.margin.top,
        );
        self.adopt(frag, laid.frag, at.0, at.1);
        true
    }
}
