//! Layout: turns styled elements into positioned fragments.
//!
//! Every box is laid out by [`Layout::layout_box`], which sizes the box and
//! hands its contents to the formatting context its `display` asks for:
//! block flow, inline lines, flex, grid or a replaced element. Lengths are
//! [`Lu`], the 1/64 pixel grid Chrome lays out on.

mod block;
mod flex;
mod float;
mod grid;
pub(crate) mod inline;
mod positioned;
pub(crate) mod replaced;
mod table;

use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;

use super::cascade::StyleTree;
use super::style::{ComputedStyle, Display, Float, Position, Size};
use super::text::{FontContext, ShapedText};
use crate::dom::{Document, NodeData, NodeId};
use crate::units::Lu;
use crate::values::LengthPct;

pub use inline::InlineItems;

/// A picture's own width, height and ratio between them, as far as it has any.
pub type NaturalSize = (Option<f32>, Option<f32>, Option<f32>);

/// A rectangle in layout units.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct LRect {
    /// The left edge.
    pub x: Lu,
    /// The top edge.
    pub y: Lu,
    /// The width.
    pub w: Lu,
    /// The height.
    pub h: Lu,
}

impl LRect {
    /// The right edge.
    pub fn right(&self) -> Lu {
        self.x + self.w
    }

    /// The bottom edge.
    pub fn bottom(&self) -> Lu {
        self.y + self.h
    }
}

/// Four lengths, one per side, as top, right, bottom, left.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Sides {
    /// The top side.
    pub top: Lu,
    /// The right side.
    pub right: Lu,
    /// The bottom side.
    pub bottom: Lu,
    /// The left side.
    pub left: Lu,
}

impl Sides {
    /// Left plus right.
    pub fn horizontal(&self) -> Lu {
        self.left + self.right
    }

    /// Top plus bottom.
    pub fn vertical(&self) -> Lu {
        self.top + self.bottom
    }
}

/// What a box fragment holds besides child fragments.
#[derive(Debug, Clone, PartialEq)]
pub enum Content {
    /// An ordinary box.
    None,
    /// An `svg` element, drawn from its DOM subtree.
    Svg,
    /// An `img` element.
    Image,
    /// A form control that is drawn rather than made of text.
    Control,
    /// An inline box: a `span` or similar on one line.
    InlineBox,
    /// An anonymous box wrapping inline content or a line.
    Anonymous,
}

/// A laid-out box.
#[derive(Debug, Clone)]
pub struct BoxFragment {
    /// The element that generated the box.
    pub node: NodeId,
    /// The element's computed style.
    pub style: Rc<ComputedStyle>,
    /// The border box. Relative to the parent's border box during layout, and
    /// to the page once [`Layout::run`] returns.
    pub rect: LRect,
    /// The used border widths.
    pub border: Sides,
    /// The used padding.
    pub padding: Sides,
    /// What the box holds.
    pub content: Content,
    /// Child fragments in paint order of the normal flow.
    pub children: Vec<Fragment>,
    /// The first baseline, measured from the top of the border box.
    pub first_baseline: Option<Lu>,
    /// The last baseline, measured from the top of the border box.
    pub last_baseline: Option<Lu>,
    /// Out-of-flow descendants waiting for their containing block.
    pub(crate) pending: Vec<Pending>,
    /// The extent of in-flow content, used to size scrollable overflow.
    pub content_size: (Lu, Lu),
}

/// A run of text on one line.
#[derive(Debug, Clone)]
pub struct TextFragment {
    /// The text node.
    pub node: NodeId,
    /// The style the text is drawn with.
    pub style: Rc<ComputedStyle>,
    /// The left edge of the run.
    pub x: Lu,
    /// The baseline.
    pub baseline: Lu,
    /// The advance width.
    pub width: Lu,
    /// The font's ascent above the baseline, for hit testing and decorations.
    pub ascent: Lu,
    /// The font's descent below the baseline.
    pub descent: Lu,
    /// The shaped text the run draws from.
    pub shaped: Rc<ShapedText>,
    /// The range of glyphs in `shaped` that are drawn.
    pub glyphs: (usize, usize),
    /// Where the text that was shaped starts in the text of a form field.
    pub offset: usize,
}

/// One node of the fragment tree.
#[derive(Debug, Clone)]
pub enum Fragment {
    /// A box.
    Box(BoxFragment),
    /// A run of text.
    Text(TextFragment),
}

/// An out-of-flow box waiting for its containing block.
#[derive(Debug, Clone)]
pub(crate) struct Pending {
    pub node: NodeId,
    /// The static position, relative to the border box of the fragment holding this entry.
    pub static_x: Lu,
    pub static_y: Lu,
    /// How the static position aligns the box when the parent is a flex container.
    pub center_x: Option<Lu>,
    pub center_y: Option<Lu>,
}

/// The space a box is laid out into.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Space {
    /// The containing block's inline size.
    pub avail_w: Lu,
    /// The containing block's height, when percentages can resolve against it.
    pub pct_h: Option<Lu>,
    /// A border-box width imposed by the parent.
    pub force_w: Option<Lu>,
    /// A border-box height imposed by the parent.
    pub force_h: Option<Lu>,
    /// Whether an auto width shrinks to fit the content.
    pub shrink: bool,
}

impl Space {
    pub fn block(avail_w: Lu, pct_h: Option<Lu>) -> Self {
        Self {
            avail_w,
            pct_h,
            force_w: None,
            force_h: None,
            shrink: false,
        }
    }
}

/// Adjoining margins: the largest positive and the most negative.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) struct Strut {
    pub positive: Lu,
    pub negative: Lu,
}

impl Strut {
    pub fn of(margin: Lu) -> Self {
        let mut strut = Self::default();
        strut.add(margin);
        strut
    }

    pub fn add(&mut self, margin: Lu) {
        if margin.0 >= 0 {
            self.positive = self.positive.max(margin);
        } else {
            self.negative = self.negative.min(margin);
        }
    }

    pub fn merge(&mut self, other: Strut) {
        self.positive = self.positive.max(other.positive);
        self.negative = self.negative.min(other.negative);
    }

    pub fn sum(&self) -> Lu {
        self.positive + self.negative
    }
}

/// The result of laying out one box.
#[derive(Debug, Clone)]
pub(crate) struct Laid {
    pub frag: BoxFragment,
    /// Used margins, with `auto` resolved.
    pub margin: Sides,
    /// The margins adjoining the top edge, including any that escaped from children.
    pub top_strut: Strut,
    /// The margins adjoining the bottom edge.
    pub bottom_strut: Strut,
    /// Whether the box is empty and its top and bottom margins adjoin.
    pub collapses_through: bool,
}

/// The resolved box model of one element.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Model {
    pub margin: [Option<Lu>; 4],
    pub border: Sides,
    pub padding: Sides,
}

impl Model {
    pub fn pb_w(&self) -> Lu {
        self.border.horizontal() + self.padding.horizontal()
    }

    pub fn pb_h(&self) -> Lu {
        self.border.vertical() + self.padding.vertical()
    }

    pub fn margin_or_zero(&self) -> Sides {
        Sides {
            top: self.margin[0].unwrap_or(Lu::ZERO),
            right: self.margin[1].unwrap_or(Lu::ZERO),
            bottom: self.margin[2].unwrap_or(Lu::ZERO),
            left: self.margin[3].unwrap_or(Lu::ZERO),
        }
    }
}

/// Resolves a length against a reference, the way Chrome's `MinimumValueForLength` does.
pub(crate) fn resolve(length: LengthPct, reference: Lu) -> Lu {
    if length.pct == 0.0 {
        return Lu::from_f32(length.px);
    }
    let percent = Lu::from_f32(reference.to_f32() * length.pct / 100.0);
    if length.px == 0.0 {
        percent
    } else {
        Lu::from_f32(length.px + reference.to_f32() * length.pct / 100.0)
    }
}

/// A rectangle in CSS pixels, relative to the top left of the page.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Rect {
    /// The left edge.
    pub x: f32,
    /// The top edge.
    pub y: f32,
    /// The width.
    pub width: f32,
    /// The height.
    pub height: f32,
}

impl Rect {
    /// Whether the point lies inside the rectangle.
    pub fn contains(&self, x: f32, y: f32) -> bool {
        x >= self.x && x < self.x + self.width && y >= self.y && y < self.y + self.height
    }
}

/// The tree as it rests when the page is scrolled down by `scroll_y` and boxes that scroll by
/// themselves as far as `scrolls` says: relative boxes shifted, sticky boxes stuck, fixed
/// boxes kept in the viewport and what is in a scrolled box moved up within it.
pub fn place(
    root: &BoxFragment,
    viewport_height: u32,
    scroll_y: f32,
    scrolls: &HashMap<NodeId, f32>,
) -> BoxFragment {
    let mut placed = root.clone();
    positioned::apply_offsets(
        &mut placed,
        None,
        Lu::px(viewport_height as i32),
        Lu::from_f32(scroll_y),
    );
    if !scrolls.is_empty() {
        scroll_boxes(&mut placed, scrolls);
    }
    placed
}

/// Moves what is in each scrolled box up by as far as it is scrolled.
fn scroll_boxes(frag: &mut BoxFragment, scrolls: &HashMap<NodeId, f32>) {
    let own = frag.content != Content::Anonymous && frag.style.overflow_y.clips();
    if let Some(&top) = scrolls.get(&frag.node).filter(|_| own)
        && top != 0.0
    {
        let by = Lu::from_f32(-top);
        for child in &mut frag.children {
            shift(child, by);
        }
    }
    for child in &mut frag.children {
        if let Fragment::Box(child) = child {
            scroll_boxes(child, scrolls);
        }
    }
}

/// Moves a fragment and all that is in it down by `by`.
fn shift(fragment: &mut Fragment, by: Lu) {
    match fragment {
        Fragment::Box(frag) => {
            frag.rect.y += by;
            for child in &mut frag.children {
                shift(child, by);
            }
        }
        Fragment::Text(text) => text.baseline += by,
    }
}

/// How tall a box that clips what is in it shows, and how tall that is: what it can be
/// scrolled through.
pub fn scroll_room(root: &BoxFragment, node: NodeId) -> Option<(f32, f32)> {
    let frag = super::field::find(root, node)?;
    if !frag.style.overflow_y.clips() || frag.content == Content::InlineBox {
        return None;
    }
    let top = frag.rect.y + frag.border.top;
    let client = frag.rect.h - frag.border.top - frag.border.bottom;
    let mut deepest = top;
    lowest(frag, &mut deepest);
    let total = (deepest + frag.padding.bottom - top).max(client);
    Some((client.to_f32(), total.to_f32()))
}

/// How far down a page goes, for scrolling: as far as anything on it reaches, past the root
/// element's own box, down to boxes that clip what is in them. Boxes fixed to the window go
/// with it, and a root that clips what overflows it ends the page at its own edge.
pub fn page_bottom(root: &BoxFragment) -> Lu {
    use super::style::Position;
    fn reach(frag: &BoxFragment, deepest: &mut Lu) {
        for child in &frag.children {
            match child {
                Fragment::Box(child) if child.style.position == Position::Fixed => {}
                Fragment::Box(child) => {
                    *deepest = (*deepest).max(child.rect.bottom());
                    if !child.style.overflow_y.clips() {
                        reach(child, deepest);
                    }
                }
                Fragment::Text(text) => *deepest = (*deepest).max(text.baseline + text.descent),
            }
        }
    }
    let mut deepest = root.rect.bottom();
    // A root that hides what overflows keeps the page from scrolling to it.
    let hidden = root.style.viewport_overflow.is_some_and(|(_, y)| {
        !matches!(
            y,
            super::style::Overflow::Auto | super::style::Overflow::Scroll
        )
    });
    if !root.style.overflow_y.clips() && !hidden {
        reach(root, &mut deepest);
    }
    deepest
}

/// The lowest edge of what is in a box, down to boxes that clip what is in them.
fn lowest(frag: &BoxFragment, deepest: &mut Lu) {
    for child in &frag.children {
        match child {
            Fragment::Box(child) => {
                *deepest = (*deepest).max(child.rect.bottom());
                if !child.style.overflow_y.clips() {
                    lowest(child, deepest);
                }
            }
            Fragment::Text(text) => *deepest = (*deepest).max(text.baseline + text.descent),
        }
    }
}

impl BoxFragment {
    /// Swaps styles throughout the tree, for changes that only affect paint.
    pub fn repaint(&mut self, replaced: &HashMap<*const ComputedStyle, Rc<ComputedStyle>>) {
        if let Some(style) = replaced.get(&Rc::as_ptr(&self.style)) {
            self.style = Rc::clone(style);
            // Boxes made up to wrap bare text inherit from the box they are in.
            for child in &mut self.children {
                if let Fragment::Box(child) = child
                    && child.content == Content::Anonymous
                {
                    let mut inherited = ComputedStyle::inherit(style);
                    inherited.display = Display::Block;
                    child.style = Rc::new(inherited);
                }
            }
        }
        for child in &mut self.children {
            match child {
                Fragment::Box(child) => child.repaint(replaced),
                Fragment::Text(text) => {
                    if let Some(style) = replaced.get(&Rc::as_ptr(&text.style)) {
                        text.style = Rc::clone(style);
                    }
                }
            }
        }
    }

    /// The content box of an element that is one box.
    pub fn content_box(&self, node: NodeId) -> Option<Rect> {
        let frag = super::field::find(self, node)?;
        let rect = super::field::content(frag);
        Some(Rect {
            x: rect.x.to_f32(),
            y: rect.y.to_f32(),
            width: rect.w.to_f32(),
            height: rect.h.to_f32(),
        })
    }

    /// The border box of the fragments a node generated, joined into one rectangle.
    pub fn bounds(&self, node: NodeId) -> Option<Rect> {
        fn visit(frag: &BoxFragment, node: NodeId, found: &mut Option<[Lu; 4]>) {
            if frag.node == node && frag.content != Content::Anonymous {
                let r = [
                    frag.rect.x,
                    frag.rect.y,
                    frag.rect.right(),
                    frag.rect.bottom(),
                ];
                *found = Some(match *found {
                    Some(u) => [
                        u[0].min(r[0]),
                        u[1].min(r[1]),
                        u[2].max(r[2]),
                        u[3].max(r[3]),
                    ],
                    None => r,
                });
            }
            for child in &frag.children {
                if let Fragment::Box(child) = child {
                    visit(child, node, found);
                }
            }
        }
        let mut found = None;
        visit(self, node, &mut found);
        found.map(|r| Rect {
            x: r[0].to_f32(),
            y: r[1].to_f32(),
            width: (r[2] - r[0]).to_f32(),
            height: (r[3] - r[1]).to_f32(),
        })
    }

    /// The node drawn at a point: the last-painted box or text run that contains it.
    pub fn hit_test(&self, x: f32, y: f32) -> Option<NodeId> {
        super::hit::hit_test(self, (x, y))
    }
}

/// Everything layout needs to know about a page.
pub struct Layout<'a> {
    /// The document.
    pub doc: &'a Document,
    /// One style per node.
    pub tree: &'a StyleTree,
    /// Fonts for measuring and shaping.
    pub fonts: &'a FontContext,
    /// The viewport size.
    pub viewport: (Lu, Lu),
    /// The natural pixel size of each loaded image.
    pub image_sizes: &'a HashMap<NodeId, NaturalSize>,
    /// Text typed into form fields.
    pub values: &'a HashMap<NodeId, String>,
    pub(crate) intrinsic: RefCell<HashMap<NodeId, (Lu, Lu)>>,
    pub(crate) inline_items: RefCell<HashMap<(NodeId, usize), Rc<InlineItems>>>,
    /// The content-box size of each query container, recorded for the next style pass.
    pub containers: RefCell<HashMap<NodeId, (f32, f32)>>,
    floats: RefCell<float::Floats>,
    /// Whether any box floats, without which there is nothing to look out for.
    any_floats: bool,
}

impl<'a> Layout<'a> {
    /// Prepares to lay out a document.
    pub fn new(
        doc: &'a Document,
        tree: &'a StyleTree,
        fonts: &'a FontContext,
        viewport: (u32, u32),
        image_sizes: &'a HashMap<NodeId, NaturalSize>,
        values: &'a HashMap<NodeId, String>,
    ) -> Self {
        Self {
            doc,
            tree,
            fonts,
            viewport: (Lu::px(viewport.0 as i32), Lu::px(viewport.1 as i32)),
            image_sizes,
            values,
            intrinsic: RefCell::default(),
            inline_items: RefCell::default(),
            containers: RefCell::default(),
            floats: RefCell::default(),
            any_floats: tree.styles.iter().any(|style| style.float != Float::None),
        }
    }

    /// Lays out the document. Returns `None` when the root generates no box.
    ///
    /// Relative, sticky and fixed offsets are not applied yet; see [`place`].
    pub fn run(&self) -> Option<BoxFragment> {
        let root = self.doc.find_element("html")?;
        if self.style(root).display == Display::None {
            return None;
        }
        let space = Space::block(self.viewport.0, Some(self.viewport.1));
        let laid = self.layout_box(root, &space);
        let mut frag = laid.frag;
        frag.rect.x = laid.margin.left;
        frag.rect.y = laid.top_strut.sum();
        // The viewport is the containing block of whatever is still pending.
        let viewport = LRect {
            x: Lu::ZERO,
            y: Lu::ZERO,
            w: self.viewport.0,
            h: self.viewport.1,
        };
        let pending = std::mem::take(&mut frag.pending);
        let origin = (frag.rect.x, frag.rect.y);
        for entry in pending {
            let mut child = self.layout_positioned(&entry, viewport, origin);
            child.rect.x -= origin.0;
            child.rect.y -= origin.1;
            // Whatever a fixed box leaves pending is also the viewport's.
            let child_origin = (origin.0 + child.rect.x, origin.1 + child.rect.y);
            self.flush_pending(&mut child, viewport, child_origin);
            frag.children.push(Fragment::Box(child));
        }
        self.absolutize(&mut frag, Lu::ZERO, Lu::ZERO);
        Some(frag)
    }

    fn flush_pending(&self, frag: &mut BoxFragment, viewport: LRect, origin: (Lu, Lu)) {
        let pending = std::mem::take(&mut frag.pending);
        for entry in pending {
            let mut child = self.layout_positioned(&entry, viewport, origin);
            child.rect.x -= origin.0;
            child.rect.y -= origin.1;
            let child_origin = (origin.0 + child.rect.x, origin.1 + child.rect.y);
            self.flush_pending(&mut child, viewport, child_origin);
            frag.children.push(Fragment::Box(child));
        }
    }

    fn absolutize(&self, frag: &mut BoxFragment, dx: Lu, dy: Lu) {
        frag.rect.x += dx;
        frag.rect.y += dy;
        let (x, y) = (frag.rect.x, frag.rect.y);
        for child in &mut frag.children {
            match child {
                Fragment::Box(child) => self.absolutize(child, x, y),
                Fragment::Text(text) => {
                    text.x += x;
                    text.baseline += y;
                }
            }
        }
    }

    pub(crate) fn style(&self, node: NodeId) -> &'a Rc<ComputedStyle> {
        &self.tree.styles[node.index()]
    }

    pub(crate) fn tag(&self, node: NodeId) -> &'a str {
        self.doc
            .element(node)
            .map_or("", |element| element.name.as_str())
    }

    /// The children that take part in layout, with `display: contents` flattened.
    pub(crate) fn children(&self, node: NodeId) -> Vec<NodeId> {
        let mut out = Vec::new();
        self.collect_children(node, &mut out);
        out
    }

    fn collect_children(&self, node: NodeId, out: &mut Vec<NodeId>) {
        let details_closed = self.tag(node) == "details"
            && self
                .doc
                .element(node)
                .is_some_and(|element| element.attribute("open").is_none());
        let made = |after: bool| {
            let made = self.doc.generated(node, after)?;
            (made.0 < self.tree.styles.len() && self.style(made).display != Display::None)
                .then_some(made)
        };
        out.extend(made(false));
        self.collect_flat_children(node, details_closed, out);
        out.extend(made(true));
    }

    fn collect_flat_children(&self, node: NodeId, details_closed: bool, out: &mut Vec<NodeId>) {
        for child in self.doc.flat_children(node) {
            match &self.doc.node(child).data {
                NodeData::Text(_) => {
                    if !details_closed {
                        out.push(child);
                    }
                }
                NodeData::Element(element) => {
                    if details_closed && element.name != "summary" {
                        continue;
                    }
                    match self.style(child).display {
                        Display::None => {}
                        Display::Contents => self.collect_children(child, out),
                        _ => out.push(child),
                    }
                }
                NodeData::Document | NodeData::Fragment | NodeData::Comment(_) => {}
            }
        }
    }

    pub(crate) fn is_text(&self, node: NodeId) -> bool {
        matches!(self.doc.node(node).data, NodeData::Text(_))
    }

    pub(crate) fn is_replaced(&self, node: NodeId) -> bool {
        matches!(
            self.tag(node),
            "svg"
                | "img"
                | "video"
                | "canvas"
                | "iframe"
                | "input"
                | "textarea"
                | "select"
                | "progress"
                | "meter"
                | "br"
        )
    }

    /// Whether a child sits on a line rather than stacking as a block.
    pub(crate) fn is_inline_level(&self, node: NodeId) -> bool {
        if self.is_text(node) {
            return true;
        }
        let style = self.style(node);
        !style.is_out_of_flow() && style.float == Float::None && style.display.is_inline_level()
    }

    pub(crate) fn model(&self, style: &ComputedStyle, avail_w: Lu) -> Model {
        let margin = |value: Option<LengthPct>| value.map(|length| resolve(length, avail_w));
        let padding = |value: LengthPct| resolve(value, avail_w).clamp_min_zero();
        let [top, right, bottom, left] = style.border_widths();
        Model {
            margin: [
                margin(style.margin_top),
                margin(style.margin_right),
                margin(style.margin_bottom),
                margin(style.margin_left),
            ],
            border: Sides {
                top: Lu::from_f32(top),
                right: Lu::from_f32(right),
                bottom: Lu::from_f32(bottom),
                left: Lu::from_f32(left),
            },
            padding: Sides {
                top: padding(style.padding_top),
                right: padding(style.padding_right),
                bottom: padding(style.padding_bottom),
                left: padding(style.padding_left),
            },
        }
    }

    /// Resolves a `width`-like property to a border-box size, or `None` when it is not a length.
    pub(crate) fn border_box_size(
        &self,
        size: Size,
        style: &ComputedStyle,
        reference: Option<Lu>,
        extra: Lu,
    ) -> Option<Lu> {
        let length = size.length()?;
        if length.has_percent() && reference.is_none() {
            return None;
        }
        let value = resolve(length, reference.unwrap_or(Lu::ZERO)).clamp_min_zero();
        Some(if style.border_box {
            value.max(extra)
        } else {
            value + extra
        })
    }

    /// Clamps a border-box width between the box's minimum and maximum.
    pub(crate) fn clamp_w(
        &self,
        node: NodeId,
        style: &ComputedStyle,
        model: &Model,
        width: Lu,
        avail_w: Lu,
    ) -> Lu {
        let extra = model.pb_w();
        let intrinsic = |size: Size| match size {
            Size::MinContent => Some(self.min_max(node).0),
            Size::MaxContent => Some(self.min_max(node).1),
            Size::FitContent => {
                let (min, max) = self.min_max(node);
                Some(max.min(avail_w.max(min)))
            }
            _ => None,
        };
        let max = self
            .border_box_size(style.max_width, style, Some(avail_w), extra)
            .or_else(|| intrinsic(style.max_width));
        let min = self
            .border_box_size(style.min_width, style, Some(avail_w), extra)
            .or_else(|| intrinsic(style.min_width))
            .unwrap_or(Lu::ZERO);
        let mut width = width;
        if let Some(max) = max {
            width = width.min(max);
        }
        width.max(min).max(extra)
    }

    /// Clamps a border-box height between the box's minimum and maximum.
    pub(crate) fn clamp_h(
        &self,
        style: &ComputedStyle,
        model: &Model,
        height: Lu,
        pct_h: Option<Lu>,
    ) -> Lu {
        let extra = model.pb_h();
        let max = self.border_box_size(style.max_height, style, pct_h, extra);
        let min = self
            .border_box_size(style.min_height, style, pct_h, extra)
            .unwrap_or(Lu::ZERO);
        let mut height = height;
        if let Some(max) = max {
            height = height.min(max);
        }
        height.max(min).max(extra)
    }

    /// The element whose box a node's box is in.
    fn box_parent(&self, node: NodeId) -> Option<NodeId> {
        let mut parent = self.doc.flat_parent(node)?;
        while self.doc.element(parent).is_some() && self.style(parent).display == Display::Contents
        {
            parent = self.doc.flat_parent(parent)?;
        }
        Some(parent)
    }

    /// Whether the box starts a new block formatting context.
    pub(crate) fn is_bfc_root(&self, node: NodeId, style: &ComputedStyle) -> bool {
        style.is_out_of_flow()
            || style.float != Float::None
            || style.overflow_x.scrolls()
            || style.overflow_y.scrolls()
            || style.container
            || !matches!(style.display, Display::Block | Display::ListItem)
            || self.doc.node(node).parent == Some(self.doc.root())
            || self.is_replaced(node)
            || matches!(self.tag(node), "button" | "summary" | "fieldset")
            || self.box_parent(node).is_some_and(|parent| {
                self.doc.element(parent).is_some()
                    && matches!(
                        self.style(parent).display,
                        Display::Flex | Display::InlineFlex | Display::Grid | Display::InlineGrid
                    )
            })
    }

    /// The min-content and max-content border-box widths of a box.
    pub(crate) fn min_max(&self, node: NodeId) -> (Lu, Lu) {
        self.min_max_with(node, true)
    }

    /// Like [`Layout::min_max`], but without applying `min-width` and `max-width`.
    pub(crate) fn min_max_unclamped(&self, node: NodeId) -> (Lu, Lu) {
        self.min_max_with(node, false)
    }

    fn min_max_with(&self, node: NodeId, clamped: bool) -> (Lu, Lu) {
        let style = self.style(node);
        if let Some(found) = self.intrinsic.borrow().get(&node) {
            return if clamped {
                self.clamp_intrinsic(style, *found)
            } else {
                *found
            };
        }
        let model = self.model(style, Lu::ZERO);
        let extra = model.pb_w();
        let fixed = self.border_box_size(style.width, style, None, extra);
        let mut result = match fixed {
            Some(width)
                if matches!(style.display, Display::Table | Display::InlineTable)
                    && !style.table_fixed =>
            {
                let width = width.max(self.content_min_max(node, style).0 + extra);
                (width, width)
            }
            Some(width) => (width, width),
            None => {
                let (min, max) = self.content_min_max(node, style);
                (min + extra, max + extra)
            }
        };
        // An aspect ratio turns a definite height into a width.
        if fixed.is_none()
            && let Some(ratio) = style.aspect_ratio
            && let Some(height) = self.border_box_size(style.height, style, None, model.pb_h())
        {
            let width = (height - model.pb_h()).scale(ratio) + extra;
            result = (width, width);
        }
        // Pictures sized by a share of what holds them can be made as narrow as need be, so they
        // ask for no width of their own at their narrowest.
        let share = |size: &Size| matches!(size, Size::Length(length) if length.pct != 0.0);
        if self.is_replaced(node) && (share(&style.width) || share(&style.max_width)) {
            result.0 = extra;
        }
        self.intrinsic.borrow_mut().insert(node, result);
        if clamped {
            self.clamp_intrinsic(style, result)
        } else {
            result
        }
    }

    fn clamp_intrinsic(&self, style: &ComputedStyle, sizes: (Lu, Lu)) -> (Lu, Lu) {
        let extra = self.model(style, Lu::ZERO).pb_w();
        let clamp = |value: Lu| {
            let max = self.border_box_size(style.max_width, style, None, extra);
            let min = self
                .border_box_size(style.min_width, style, None, extra)
                .unwrap_or(Lu::ZERO);
            max.map_or(value, |max| value.min(max)).max(min)
        };
        (clamp(sizes.0), clamp(sizes.1))
    }

    /// The min-content and max-content widths of a box's content.
    fn content_min_max(&self, node: NodeId, style: &ComputedStyle) -> (Lu, Lu) {
        // Size containment: what is in a query container must not decide how wide it is.
        if style.container {
            return (Lu::ZERO, Lu::ZERO);
        }
        if self.is_replaced(node) {
            return self.replaced_min_max(node, style);
        }
        match style.display {
            Display::Flex | Display::InlineFlex => self.flex_min_max(node, style),
            Display::Grid | Display::InlineGrid => self.grid_min_max(node, style),
            Display::Table | Display::InlineTable => self.table_min_max(node, style),
            _ => self.flow_min_max(node, style),
        }
    }

    /// Lays out one element as a box in the given space.
    pub(crate) fn layout_box(&self, node: NodeId, space: &Space) -> Laid {
        let style = self.style(node);
        let model = self.model(style, space.avail_w);
        let extra_w = model.pb_w();
        let mut margin = model.margin_or_zero();

        // Width.
        let specified = self.border_box_size(style.width, style, Some(space.avail_w), extra_w);
        let ratio_width = || {
            let ratio = style.aspect_ratio?;
            let height = space
                .force_h
                .or_else(|| self.border_box_size(style.height, style, space.pct_h, model.pb_h()))?;
            Some((height - model.pb_h()).scale(ratio) + extra_w)
        };
        let fit = || {
            let (min, max) = self.min_max(node);
            max.min((space.avail_w - margin.horizontal()).max(min))
        };
        let width = match (space.force_w, specified) {
            (Some(forced), _) => forced,
            (None, Some(width)) => {
                let width = self.clamp_w(node, style, &model, width, space.avail_w);
                // However narrow it is meant to be, a table has room for its content.
                match style.display {
                    Display::Table | Display::InlineTable if !style.table_fixed => {
                        width.max(self.min_max(node).0)
                    }
                    _ => width,
                }
            }
            (None, None) => {
                let auto = match style.width {
                    Size::MinContent => self.min_max(node).0,
                    Size::MaxContent => self.min_max(node).1,
                    Size::FitContent => fit(),
                    _ if style.width == Size::Auto
                        && specified.is_none()
                        && ratio_width().is_some()
                        && (space.shrink || self.is_replaced(node)) =>
                    {
                        ratio_width().unwrap_or_default()
                    }
                    _ if space.shrink
                        || self.is_replaced(node)
                        || self.tag(node) == "button"
                        || matches!(style.display, Display::Table | Display::InlineTable) =>
                    {
                        fit()
                    }
                    _ => space.avail_w - margin.horizontal(),
                };
                self.clamp_w(node, style, &model, auto, space.avail_w)
            }
        };
        // Auto side margins centre a block narrower than its container.
        if space.force_w.is_none() && !space.shrink {
            let free = (space.avail_w - width - margin.horizontal()).clamp_min_zero();
            match (model.margin[3], model.margin[1]) {
                (None, None) => {
                    margin.left = free / 2;
                    margin.right = free - margin.left;
                }
                (None, Some(_)) => margin.left = free,
                (Some(_), None) => margin.right = free,
                _ => {}
            }
        }

        // Height, when it does not depend on the content.
        let extra_h = model.pb_h();
        let specified_h = self.border_box_size(style.height, style, space.pct_h, extra_h);
        let ratio_height = style
            .aspect_ratio
            .filter(|_| style.height == Size::Auto || specified_h.is_none())
            .filter(|ratio| *ratio > 0.0)
            .map(|ratio| (width - extra_w).scale(1.0 / ratio) + extra_h);
        let definite_h = space
            .force_h
            .or(specified_h.map(|height| self.clamp_h(style, &model, height, space.pct_h)))
            .or(ratio_height
                .filter(|_| !self.is_replaced(node))
                .map(|height| self.clamp_h(style, &model, height, space.pct_h)));

        let mut frag = BoxFragment {
            node,
            style: Rc::clone(style),
            rect: LRect {
                x: Lu::ZERO,
                y: Lu::ZERO,
                w: width,
                h: Lu::ZERO,
            },
            border: model.border,
            padding: model.padding,
            content: Content::None,
            children: Vec::new(),
            first_baseline: None,
            last_baseline: None,
            pending: Vec::new(),
            content_size: (Lu::ZERO, Lu::ZERO),
        };

        let content_w = (width - extra_w).clamp_min_zero();
        let content_h = definite_h.map(|height| (height - extra_h).clamp_min_zero());
        if style.container {
            self.containers.borrow_mut().insert(
                node,
                (content_w.to_f32(), content_h.map_or(0.0, Lu::to_f32)),
            );
        }
        // Percentages on children resolve against a height that is definite or bounded below.
        let child_pct_h = content_h;
        let min_content_h = self
            .border_box_size(style.min_height, style, space.pct_h, extra_h)
            .map(|height| (height - extra_h).clamp_min_zero());

        let bfc_root = self.is_bfc_root(node, style);
        let mut top_strut = Strut::of(margin.top);
        let mut bottom_strut = Strut::of(margin.bottom);
        let mut collapses_through = false;

        let inner_h = if self.is_replaced(node) {
            self.layout_replaced(
                node,
                &mut frag,
                content_w,
                content_h,
                ratio_height.map(|h| h - extra_h),
            )
        } else {
            match style.display {
                Display::Flex | Display::InlineFlex => {
                    self.layout_flex(node, &mut frag, content_w, content_h, min_content_h, &model)
                }
                Display::Grid | Display::InlineGrid => {
                    self.layout_grid(node, &mut frag, content_w, content_h, min_content_h, &model)
                }
                Display::Table | Display::InlineTable => {
                    self.layout_table(node, &mut frag, content_w, &model)
                }
                _ => {
                    let has_top_edge = (model.border.top + model.padding.top).0 > 0;
                    let has_bottom_edge = (model.border.bottom + model.padding.bottom).0 > 0;
                    let mut lay = || {
                        self.layout_flow(
                            node,
                            &mut frag,
                            content_w,
                            child_pct_h,
                            !bfc_root && !has_top_edge,
                            &model,
                        )
                    };
                    let (flow, floats_end) = match bfc_root && self.any_floats {
                        true => self.with_floats(lay),
                        false => (lay(), None),
                    };
                    let auto_height = definite_h.is_none();
                    let min_is_zero = min_content_h.is_none_or(|min| min.0 == 0);
                    if !bfc_root && !has_top_edge {
                        top_strut.merge(flow.top_strut);
                    }
                    let mut height = flow.height;
                    if flow.empty
                        && !bfc_root
                        && !has_top_edge
                        && !has_bottom_edge
                        && auto_height
                        && min_is_zero
                    {
                        collapses_through = true;
                        top_strut.merge(flow.bottom_strut);
                        top_strut.merge(bottom_strut);
                        bottom_strut = top_strut;
                    } else if !bfc_root && !has_bottom_edge && auto_height && !flow.empty {
                        bottom_strut.merge(flow.bottom_strut);
                    } else if !flow.empty || bfc_root || has_bottom_edge || !auto_height {
                        // What is inside ends at the last child's bottom margin, which may be
                        // negative and pull it up.
                        height = (height + flow.bottom_strut.sum()).clamp_min_zero();
                        if flow.empty && (bfc_root || has_top_edge) {
                            // Margins of empty children stay inside a box that cannot pass them on.
                        }
                    }
                    // Floats count towards the height of the box they are kept in.
                    if let Some(end) = floats_end {
                        height = height.max(end - model.border.top - model.padding.top);
                    }
                    height
                }
            }
        };

        let height = match definite_h {
            Some(height) => height,
            None => self.clamp_h(style, &model, inner_h + extra_h, space.pct_h),
        };
        frag.rect.h = height;
        if style.display == Display::ListItem {
            self.add_marker(node, &mut frag);
        }
        // A button centres its content vertically when it is taller than the content.
        if self.tag(node) == "button"
            && matches!(
                style.display,
                Display::Block | Display::InlineBlock | Display::FlowRoot
            )
        {
            let spare = height - extra_h - inner_h;
            if spare.0 > 0 {
                block::shift_children(&mut frag, 0, Lu::ZERO, spare / 2);
                frag.first_baseline = frag.first_baseline.map(|baseline| baseline + spare / 2);
                frag.last_baseline = frag.last_baseline.map(|baseline| baseline + spare / 2);
            }
        }
        if frag.rect.h.0 > 0 || extra_h.0 > 0 {
            collapses_through = false;
        }
        if !collapses_through && bottom_strut == top_strut && margin.bottom != margin.top {
            bottom_strut = Strut::of(margin.bottom);
        }

        // A positioned box is the containing block of the out-of-flow boxes inside it.
        if style.position != Position::Static || style.has_transform() || style.container {
            self.resolve_pending(&mut frag);
        }
        Laid {
            frag,
            margin,
            top_strut,
            bottom_strut,
            collapses_through,
        }
    }

    /// Lays out the pending out-of-flow descendants of a box against its padding box.
    fn resolve_pending(&self, frag: &mut BoxFragment) {
        let mut index = 0;
        let mut pending = std::mem::take(&mut frag.pending);
        let mut kept = Vec::new();
        while index < pending.len() {
            let entry = pending[index].clone();
            index += 1;
            if self.style(entry.node).position == Position::Fixed && !frag.style.has_transform() {
                kept.push(entry);
                continue;
            }
            let padding_box = LRect {
                x: frag.border.left,
                y: frag.border.top,
                w: frag.rect.w - frag.border.horizontal(),
                h: frag.rect.h - frag.border.vertical(),
            };
            let mut child = self.layout_positioned(&entry, padding_box, (Lu::ZERO, Lu::ZERO));
            // Fixed descendants of the new box keep bubbling up.
            for mut nested in std::mem::take(&mut child.pending) {
                nested.static_x += child.rect.x;
                nested.static_y += child.rect.y;
                pending.push(nested);
            }
            frag.children.push(Fragment::Box(child));
        }
        frag.pending = kept;
    }

    /// Adds a laid-out child to a parent at an offset from the parent's border box.
    pub(crate) fn adopt(&self, parent: &mut BoxFragment, mut child: BoxFragment, x: Lu, y: Lu) {
        child.rect.x = x;
        child.rect.y = y;
        for mut entry in std::mem::take(&mut child.pending) {
            entry.static_x += x;
            entry.static_y += y;
            parent.pending.push(entry);
        }
        parent.children.push(Fragment::Box(child));
    }
}
