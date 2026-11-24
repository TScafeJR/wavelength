//! Out-of-flow boxes, and the offsets of relative and sticky ones.

use super::{BoxFragment, Fragment, LRect, Layout, Pending, Space, resolve};
use crate::engine::style::{Position, Size};
use crate::units::Lu;

impl Layout<'_> {
    /// Lays out an absolutely positioned box against its containing block.
    ///
    /// `containing` and the result share one coordinate space; the entry's
    /// static position is relative to `origin` in that space.
    pub(crate) fn layout_positioned(
        &self,
        entry: &Pending,
        containing: LRect,
        origin: (Lu, Lu),
    ) -> BoxFragment {
        let node = entry.node;
        let style = self.style(node);
        let model = self.model(style, containing.w);
        let margin = model.margin_or_zero();
        let inset = |value: Option<crate::values::LengthPct>, reference: Lu| {
            value.map(|length| resolve(length, reference))
        };
        let (left, right) = (
            inset(style.left, containing.w),
            inset(style.right, containing.w),
        );
        let (top, bottom) = (
            inset(style.top, containing.h),
            inset(style.bottom, containing.h),
        );

        let extra_w = model.pb_w();
        let specified_w = self.border_box_size(style.width, style, Some(containing.w), extra_w);
        let room_w = containing.w
            - left.unwrap_or(Lu::ZERO)
            - right.unwrap_or(Lu::ZERO)
            - margin.horizontal();
        let force_w = match (specified_w, left, right) {
            (Some(_), _, _) => None,
            (None, Some(_), Some(_)) if style.width == Size::Auto && !self.is_replaced(node) => {
                Some(self.clamp_w(node, style, &model, room_w.clamp_min_zero(), containing.w))
            }
            _ => {
                let (min, max) = self.min_max(node);
                Some(self.clamp_w(node, style, &model, max.min(room_w.max(min)), containing.w))
            }
        };
        let extra_h = model.pb_h();
        let specified_h = self.border_box_size(style.height, style, Some(containing.h), extra_h);
        let force_h = match (specified_h, top, bottom) {
            (None, Some(top), Some(bottom))
                if style.height == Size::Auto && !self.is_replaced(node) =>
            {
                let room = containing.h - top - bottom - margin.vertical();
                Some(self.clamp_h(style, &model, room.clamp_min_zero(), Some(containing.h)))
            }
            _ => None,
        };
        let laid = self.layout_box(
            node,
            &Space {
                avail_w: containing.w,
                pct_h: Some(containing.h),
                force_w,
                force_h,
                shrink: true,
            },
        );
        let mut frag = laid.frag;
        let (width, height) = (frag.rect.w, frag.rect.h);

        frag.rect.x = match (left, right) {
            (Some(left), Some(right)) if model.margin[3].is_none() && model.margin[1].is_none() => {
                containing.x + left + ((containing.w - left - right - width) / 2).clamp_min_zero()
            }
            (Some(left), Some(right)) if model.margin[3].is_none() => {
                containing.right() - right - margin.right - width
            }
            (Some(left), _) => containing.x + left + margin.left,
            (None, Some(right)) => containing.right() - right - margin.right - width,
            (None, None) => {
                let start = origin.0 + entry.static_x;
                match entry.center_x {
                    Some(room) => start + (room - width - margin.horizontal()) / 2 + margin.left,
                    None => start + margin.left,
                }
            }
        };
        frag.rect.y = match (top, bottom) {
            (Some(top), Some(bottom)) if model.margin[0].is_none() && model.margin[2].is_none() => {
                containing.y + top + ((containing.h - top - bottom - height) / 2).clamp_min_zero()
            }
            (Some(top), _) => containing.y + top + margin.top,
            (None, Some(bottom)) => containing.bottom() - bottom - margin.bottom - height,
            (None, None) => {
                let start = origin.1 + entry.static_y;
                match entry.center_y {
                    Some(room) => start + (room - height - margin.vertical()) / 2 + margin.top,
                    None => start + margin.top,
                }
            }
        };
        frag
    }

    /// Applies relative offsets, sticky offsets and the scroll position of fixed boxes.
    /// Runs once every fragment has page coordinates.
    pub(crate) fn apply_offsets(&self, frag: &mut BoxFragment, parent_content: Option<LRect>) {
        let style = frag.style.clone();
        let (mut dx, mut dy) = (Lu::ZERO, Lu::ZERO);
        match style.position {
            Position::Relative => {
                let reference = parent_content.unwrap_or_default();
                if let Some(left) = style.left {
                    dx = resolve(left, reference.w);
                } else if let Some(right) = style.right {
                    dx = -resolve(right, reference.w);
                }
                if let Some(top) = style.top {
                    dy = resolve(top, reference.h);
                } else if let Some(bottom) = style.bottom {
                    dy = -resolve(bottom, reference.h);
                }
            }
            Position::Sticky => {
                let limits = parent_content.unwrap_or(frag.rect);
                if let Some(top) = style.top {
                    let wanted = self.scroll_y + resolve(top, self.viewport.1);
                    let most = (limits.bottom() - frag.rect.bottom()).clamp_min_zero();
                    dy = (wanted - frag.rect.y).clamp_min_zero().min(most);
                }
                if let Some(bottom) = style.bottom {
                    let wanted = self.scroll_y + self.viewport.1 - resolve(bottom, self.viewport.1);
                    let most = (frag.rect.y - limits.y).clamp_min_zero();
                    let up = (frag.rect.bottom() + dy - wanted)
                        .clamp_min_zero()
                        .min(most);
                    dy -= up;
                }
            }
            Position::Fixed => dy = self.scroll_y,
            _ => {}
        }
        if dx.0 != 0 || dy.0 != 0 {
            shift(frag, dx, dy);
        }
        let content = LRect {
            x: frag.rect.x + frag.border.left + frag.padding.left,
            y: frag.rect.y + frag.border.top + frag.padding.top,
            w: frag.rect.w - frag.border.horizontal() - frag.padding.horizontal(),
            h: frag.rect.h - frag.border.vertical() - frag.padding.vertical(),
        };
        for child in &mut frag.children {
            if let Fragment::Box(child) = child {
                self.apply_offsets(child, Some(content));
            }
        }
    }
}

/// Moves a fragment and everything in it.
pub(crate) fn shift(frag: &mut BoxFragment, dx: Lu, dy: Lu) {
    frag.rect.x += dx;
    frag.rect.y += dy;
    for child in &mut frag.children {
        match child {
            Fragment::Box(child) => shift(child, dx, dy),
            Fragment::Text(text) => {
                text.x += dx;
                text.baseline += dy;
            }
        }
    }
}
