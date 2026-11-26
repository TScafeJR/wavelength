//! Hit testing: which element is at a point, going through what is painted from the top down.

use super::canvas::inverse;
use super::layout::{BoxFragment, Content, Fragment, LRect};
use super::paint::Painter;
use crate::dom::NodeId;
use crate::units::Lu;

type Point = (f32, f32);

/// A box painted in a later phase, with the point it is asked about.
struct Deferred<'a> {
    frag: &'a BoxFragment,
    z: i32,
    /// The point as the box sees it, or `None` where a box around it clips it away.
    point: Option<Point>,
}

/// The node of the topmost box or text at a point that answers to clicks.
pub fn hit_test(root: &BoxFragment, point: Point) -> Option<NodeId> {
    context(root, point, true)
}

fn inside(rect: &LRect, (x, y): Point) -> bool {
    let (x, y) = (Lu::from_f32(x), Lu::from_f32(y));
    x >= rect.x && x < rect.right() && y >= rect.y && y < rect.bottom()
}

/// Whether the content of a box can be at a point, given what the box clips.
fn shows(frag: &BoxFragment, point: Point) -> bool {
    let style = &frag.style;
    let clips = style.overflow_x.clips() || style.overflow_y.clips();
    !clips || frag.content == Content::InlineBox || inside(&frag.rect, point)
}

fn answers(frag: &BoxFragment) -> bool {
    frag.style.visible && frag.style.pointer_events
}

fn context(frag: &BoxFragment, point: Point, whole: bool) -> Option<NodeId> {
    let point = match Painter::box_transform(frag) {
        Some(transform) => inverse(&transform)?.apply(point.0, point.1),
        None => point,
    };
    let shown = shows(frag, point);
    let mut deferred = Vec::new();
    if whole {
        collect(frag, shown.then_some(point), &mut deferred);
        deferred.sort_by_key(|entry| entry.z);
    }
    let among = |below: bool| {
        let entries = deferred.iter().rev();
        entries
            .filter(|entry| (entry.z < 0) == below)
            .find_map(|entry| {
                let whole = entry.frag.style.is_stacking_context();
                context(entry.frag, entry.point?, whole)
            })
    };
    among(false)
        .or_else(|| flow(frag, point).filter(|_| shown))
        .or_else(|| among(true))
        .or_else(|| (answers(frag) && inside(&frag.rect, point)).then_some(frag.node))
}

fn collect<'a>(frag: &'a BoxFragment, point: Option<Point>, out: &mut Vec<Deferred<'a>>) {
    for child in &frag.children {
        let Fragment::Box(child) = child else {
            continue;
        };
        let deferred = Painter::is_deferred(child);
        if deferred {
            out.push(Deferred {
                frag: child,
                z: child.style.z_index.unwrap_or(0),
                point,
            });
        }
        if !child.style.is_stacking_context() {
            collect(child, point.filter(|&point| shows(child, point)), out);
        }
    }
}

/// What is at a point among the boxes and text that are painted with the box itself.
fn flow(frag: &BoxFragment, point: Point) -> Option<NodeId> {
    let boxes = || {
        frag.children.iter().rev().filter_map(|child| match child {
            Fragment::Box(child) if !Painter::is_deferred(child) => Some(child),
            _ => None,
        })
    };
    // Text and what stands in it is above the boxes of blocks.
    let in_line = frag.children.iter().rev().find_map(|child| match child {
        Fragment::Text(text) => {
            let rect = LRect {
                x: text.x,
                y: text.baseline - text.ascent,
                w: text.width,
                h: text.ascent + text.descent,
            };
            let there = text.style.visible && text.style.pointer_events && inside(&rect, point);
            there.then_some(text.node)
        }
        Fragment::Box(child) if !Painter::is_deferred(child) => {
            let own = || (answers(child) && inside(&child.rect, point)).then_some(child.node);
            if Painter::is_atomic_inline(child) {
                context(child, point, false)
            } else if child.content == Content::InlineBox {
                flow(child, point).or_else(own)
            } else {
                None
            }
        }
        Fragment::Box(_) => None,
    });
    in_line.or_else(|| {
        boxes()
            .filter(|child| {
                !Painter::is_atomic_inline(child) && child.content != Content::InlineBox
            })
            .find_map(|child| {
                let inner = flow(child, point).filter(|_| shows(child, point));
                let own = || (answers(child) && inside(&child.rect, point)).then_some(child.node);
                inner.or_else(own)
            })
    })
}
