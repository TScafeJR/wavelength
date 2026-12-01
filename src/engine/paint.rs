//! Painting: turns a fragment tree into pixels, in CSS paint order.

use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;

use super::cascade::StyleTree;
use super::layout::{BoxFragment, Content, Fragment, LRect, TextFragment};
use super::raster::{
    Canvas, FillRule, Mask, Path, Premul, Transform, fill, fill_sampled, rounded_rect_mask,
};
use super::style::{BorderStyle, ComputedStyle, Image as CssImage, Position, TransformOp};
use super::text::FontContext;
use crate::dom::{Document, NodeId};
use crate::image::Image;
use crate::sfnt::PathCommand;
use crate::units::Lu;
use crate::values::{LengthPct, Rgba};

/// Everything the painter needs to draw a page.
pub struct Scene<'a> {
    /// The document.
    pub doc: &'a Document,
    /// The styles, which SVG content is drawn from.
    pub tree: &'a StyleTree,
    /// The fonts glyph outlines come from.
    pub fonts: &'a FontContext,
    /// Decoded pictures, by `img` element.
    pub images: &'a HashMap<NodeId, Image>,
    /// The root fragment, if the page generates any boxes.
    pub root: Option<&'a BoxFragment>,
}

/// The clip in force: a pixel rectangle and any rounded masks inside it.
#[derive(Clone)]
struct Clip {
    rect: (i32, i32, i32, i32),
    masks: Vec<Rc<Mask>>,
}

/// A box waiting to be painted in a later phase, with the state it must be painted under.
struct Deferred<'a> {
    frag: &'a BoxFragment,
    z: i32,
    clip: Clip,
    transform: Transform,
}

type GlyphKey = (usize, u16, u32, u8);

/// Paints fragments onto a canvas.
pub struct Painter<'a> {
    scene: &'a Scene<'a>,
    canvas: Canvas,
    clip: Clip,
    transform: Transform,
    /// The element whose background was moved to the canvas.
    skip_background: Option<NodeId>,
    glyphs: RefCell<HashMap<GlyphKey, Rc<Mask>>>,
}

/// Paints the page onto a canvas of the given size, scrolled down by `scroll_y` pixels.
///
/// The canvas takes the root element's background, or the body's when the
/// root has none, or white.
pub fn paint(scene: &Scene<'_>, width: u32, height: u32, scroll_y: f32) -> Image {
    let (width, height) = (width as usize, height as usize);
    let mut painter = Painter {
        scene,
        canvas: Canvas::new(width, height),
        clip: Clip {
            rect: (0, 0, width as i32, height as i32),
            masks: Vec::new(),
        },
        transform: Transform::translate(0.0, -scroll_y),
        skip_background: None,
        glyphs: RefCell::default(),
    };
    let mut canvas_color = Rgba::WHITE;
    if let Some(root) = scene.root {
        let body = root.children.iter().find_map(|child| match child {
            Fragment::Box(child)
                if scene
                    .doc
                    .element(child.node)
                    .is_some_and(|e| e.name == "body") =>
            {
                Some(child)
            }
            _ => None,
        });
        let source = [Some(root), body].into_iter().flatten().find(|candidate| {
            !candidate
                .style
                .background_color
                .resolve(candidate.style.color)
                .is_transparent()
                || !candidate.style.background_image.is_empty()
        });
        if let Some(source) = source {
            canvas_color = source.style.background_color.resolve(source.style.color);
            painter.skip_background = Some(source.node);
        }
    }
    painter.fill_pixels(
        (0, 0, width as i32, height as i32),
        Premul::from_rgba(Rgba::WHITE),
    );
    painter.fill_pixels(
        (0, 0, width as i32, height as i32),
        Premul::from_rgba(canvas_color),
    );
    if let Some(root) = scene.root {
        painter.paint_context(root);
    }
    let mut image = Image::new(width as u32, height as u32, [255, 255, 255, 255]);
    image.copy_rgba(&painter.canvas.data);
    image
}

fn px(value: Lu) -> f32 {
    value.to_f32()
}

/// Chrome's pixel snapping: each edge rounds to the nearest pixel on its own.
fn snap(rect: LRect) -> (i32, i32, i32, i32) {
    (
        rect.x.round(),
        rect.y.round(),
        rect.right().round(),
        rect.bottom().round(),
    )
}

impl<'a> Painter<'a> {
    fn fill_pixels(&mut self, rect: (i32, i32, i32, i32), color: Premul) {
        if color.a <= 0.0 {
            return;
        }
        let x0 = rect.0.max(self.clip.rect.0).max(0);
        let y0 = rect.1.max(self.clip.rect.1).max(0);
        let x1 = rect.2.min(self.clip.rect.2).min(self.canvas.width as i32);
        let y1 = rect.3.min(self.clip.rect.3).min(self.canvas.height as i32);
        for y in y0..y1 {
            for x in x0..x1 {
                let coverage = self.clip_coverage(x, y);
                if coverage > 0.0 {
                    self.canvas.blend(
                        x as usize,
                        y as usize,
                        if coverage >= 1.0 {
                            color
                        } else {
                            color.scaled(coverage)
                        },
                    );
                }
            }
        }
    }

    #[inline]
    fn clip_coverage(&self, x: i32, y: i32) -> f32 {
        let mut coverage = 1.0;
        for mask in &self.clip.masks {
            coverage *= mask.get(x, y);
        }
        coverage
    }

    fn fill_mask(&mut self, mask: &Mask, color: Premul) {
        self.fill_mask_at(mask, 0, 0, color);
    }

    fn fill_mask_at(&mut self, mask: &Mask, dx: i32, dy: i32, color: Premul) {
        if color.a <= 0.0 || mask.width == 0 {
            return;
        }
        let x0 = (mask.x + dx).max(self.clip.rect.0).max(0);
        let y0 = (mask.y + dy).max(self.clip.rect.1).max(0);
        let x1 = (mask.x + dx + mask.width as i32)
            .min(self.clip.rect.2)
            .min(self.canvas.width as i32);
        let y1 = (mask.y + dy + mask.height as i32)
            .min(self.clip.rect.3)
            .min(self.canvas.height as i32);
        for y in y0..y1 {
            let row = (y - dy - mask.y) as usize * mask.width;
            for x in x0..x1 {
                let coverage = mask.data[row + (x - dx - mask.x) as usize];
                if coverage <= 0.0 {
                    continue;
                }
                let coverage = coverage * self.clip_coverage(x, y);
                if coverage > 0.0 {
                    self.canvas
                        .blend(x as usize, y as usize, color.scaled(coverage));
                }
            }
        }
    }

    fn bounds(&self) -> (i32, i32, i32, i32) {
        (
            self.clip.rect.0.max(0),
            self.clip.rect.1.max(0),
            self.clip.rect.2.min(self.canvas.width as i32),
            self.clip.rect.3.min(self.canvas.height as i32),
        )
    }

    /// Fills a path given in the current coordinate space.
    pub(crate) fn fill_path(&mut self, path: &Path, rule: FillRule, color: Rgba, sampled: bool) {
        let device = path.transformed(&self.transform);
        // Chrome recognises a rectangle and draws it with its analytic rectangle shader.
        if sampled && let Some(rect) = device.as_rect() {
            self.fill_device_rounded(rect, [(0.0, 0.0); 4], color);
            return;
        }
        let mask = if sampled {
            fill_sampled(&device, rule, self.bounds())
        } else {
            fill(&device, rule, self.bounds())
        };
        self.fill_mask(&mask, Premul::from_rgba(color));
    }

    /// Fills an axis-aligned ellipse or rounded rectangle given in device pixels.
    pub(crate) fn fill_device_rounded(
        &mut self,
        rect: (f32, f32, f32, f32),
        radii: [(f32, f32); 4],
        color: Rgba,
    ) {
        let mask = rounded_rect_mask(rect, &radii, None, self.bounds());
        self.fill_mask(&mask, Premul::from_rgba(color));
    }

    /// The transform in force.
    pub(crate) fn transform(&self) -> Transform {
        self.transform
    }

    /// Replaces the transform, returning the old one.
    pub(crate) fn set_transform(&mut self, transform: Transform) -> Transform {
        std::mem::replace(&mut self.transform, transform)
    }

    /// The scene being painted.
    pub(crate) fn scene(&self) -> &'a Scene<'a> {
        self.scene
    }

    /// Fills a pixel-snapped rectangle with optional corner radii.
    fn fill_box(&mut self, rect: (i32, i32, i32, i32), radii: [(f32, f32); 4], color: Rgba) {
        self.fill_ring(rect, radii, None, color);
    }

    /// Fills a rounded rectangle, leaving out a rounded hole when one is given.
    fn fill_ring(
        &mut self,
        rect: (i32, i32, i32, i32),
        radii: [(f32, f32); 4],
        hole: Option<((i32, i32, i32, i32), [(f32, f32); 4])>,
        color: Rgba,
    ) {
        if color.a <= 0.0 || rect.2 <= rect.0 || rect.3 <= rect.1 {
            return;
        }
        let rounded = radii.iter().any(|radius| radius.0 > 0.0 && radius.1 > 0.0);
        let as_f32 = |r: (i32, i32, i32, i32), dx: f32, dy: f32| {
            (
                r.0 as f32 + dx,
                r.1 as f32 + dy,
                r.2 as f32 + dx,
                r.3 as f32 + dy,
            )
        };
        if self.transform.is_integer_translation() {
            let (dx, dy) = (self.transform.m[4], self.transform.m[5]);
            if !rounded && hole.is_none() {
                let (dx, dy) = (dx as i32, dy as i32);
                self.fill_pixels(
                    (rect.0 + dx, rect.1 + dy, rect.2 + dx, rect.3 + dy),
                    Premul::from_rgba(color),
                );
                return;
            }
            let hole = hole.map(|(inner, inner_radii)| (as_f32(inner, dx, dy), inner_radii));
            let mask = rounded_rect_mask(as_f32(rect, dx, dy), &radii, hole, self.bounds());
            self.fill_mask(&mask, Premul::from_rgba(color));
            return;
        }
        let to_path = |r: (i32, i32, i32, i32), radii: [(f32, f32); 4]| {
            Path::rounded_rect(
                r.0 as f32,
                r.1 as f32,
                (r.2 - r.0) as f32,
                (r.3 - r.1) as f32,
                radii,
            )
        };
        let mut path = to_path(rect, radii);
        if let Some((inner, inner_radii)) = hole
            && inner.2 > inner.0
            && inner.3 > inner.1
        {
            path.segments.extend(to_path(inner, inner_radii).segments);
        }
        self.fill_path(&path, FillRule::EvenOdd, color, false);
    }

    /// Intersects the clip with a box, returning the clip to restore afterwards.
    fn push_clip(&mut self, rect: (i32, i32, i32, i32), radii: [(f32, f32); 4]) -> Clip {
        let saved = self.clip.clone();
        let rounded = radii.iter().any(|radius| radius.0 > 0.0 && radius.1 > 0.0);
        let (x, y, w, h) = (
            rect.0 as f32,
            rect.1 as f32,
            (rect.2 - rect.0) as f32,
            (rect.3 - rect.1) as f32,
        );
        if self.transform.is_integer_translation() {
            let (dx, dy) = (self.transform.m[4] as i32, self.transform.m[5] as i32);
            let clip = &mut self.clip.rect;
            *clip = (
                clip.0.max(rect.0 + dx),
                clip.1.max(rect.1 + dy),
                clip.2.min(rect.2 + dx),
                clip.3.min(rect.3 + dy),
            );
            if rounded {
                let device = (
                    x + dx as f32,
                    y + dy as f32,
                    x + w + dx as f32,
                    y + h + dy as f32,
                );
                let mask = rounded_rect_mask(device, &radii, None, self.bounds());
                self.clip.masks.push(Rc::new(mask));
            }
        } else {
            let path = if rounded {
                Path::rounded_rect(x, y, w, h, radii)
            } else {
                Path::rect(x, y, w, h)
            };
            let mask = fill(
                &path.transformed(&self.transform),
                FillRule::NonZero,
                self.bounds(),
            );
            self.clip.rect = (
                self.clip.rect.0.max(mask.x),
                self.clip.rect.1.max(mask.y),
                self.clip.rect.2.min(mask.x + mask.width as i32),
                self.clip.rect.3.min(mask.y + mask.height as i32),
            );
            self.clip.masks.push(Rc::new(mask));
        }
        saved
    }

    /// The corner radii of a box of the given size, scaled down together when they overlap.
    fn radii(style: &ComputedStyle, width: f32, height: f32) -> [(f32, f32); 4] {
        let resolve = |(h, v): (LengthPct, LengthPct)| {
            (h.resolve(width).max(0.0), v.resolve(height).max(0.0))
        };
        let mut radii = [
            resolve(style.radius_top_left),
            resolve(style.radius_top_right),
            resolve(style.radius_bottom_right),
            resolve(style.radius_bottom_left),
        ];
        let mut factor = 1.0f32;
        let mut limit = |sum: f32, room: f32| {
            if sum > room && sum > 0.0 {
                factor = factor.min(room / sum);
            }
        };
        limit(radii[0].0 + radii[1].0, width);
        limit(radii[3].0 + radii[2].0, width);
        limit(radii[0].1 + radii[3].1, height);
        limit(radii[1].1 + radii[2].1, height);
        if factor < 1.0 {
            for radius in &mut radii {
                *radius = (radius.0 * factor, radius.1 * factor);
            }
        }
        radii
    }

    fn inner_radii(
        radii: [(f32, f32); 4],
        top: f32,
        right: f32,
        bottom: f32,
        left: f32,
    ) -> [(f32, f32); 4] {
        [
            ((radii[0].0 - left).max(0.0), (radii[0].1 - top).max(0.0)),
            ((radii[1].0 - right).max(0.0), (radii[1].1 - top).max(0.0)),
            (
                (radii[2].0 - right).max(0.0),
                (radii[2].1 - bottom).max(0.0),
            ),
            ((radii[3].0 - left).max(0.0), (radii[3].1 - bottom).max(0.0)),
        ]
    }

    fn is_deferred(frag: &BoxFragment) -> bool {
        frag.style.position != Position::Static || frag.style.is_stacking_context()
    }

    fn overflow_clip(&mut self, frag: &BoxFragment) -> Option<Clip> {
        let style = &frag.style;
        if !(style.overflow_x.clips() || style.overflow_y.clips())
            || frag.content == Content::InlineBox
        {
            return None;
        }
        let outer = snap(frag.rect);
        let radii = Self::radii(
            style,
            (outer.2 - outer.0) as f32,
            (outer.3 - outer.1) as f32,
        );
        let border = [
            frag.border.top.round(),
            frag.border.right.round(),
            frag.border.bottom.round(),
            frag.border.left.round(),
        ];
        let mut inner = (
            outer.0 + border[3],
            outer.1 + border[0],
            outer.2 - border[1],
            outer.3 - border[2],
        );
        // An axis that stays visible is not clipped at all.
        if !style.overflow_x.clips() {
            (inner.0, inner.2) = (i32::MIN / 2, i32::MAX / 2);
        }
        if !style.overflow_y.clips() {
            (inner.1, inner.3) = (i32::MIN / 2, i32::MAX / 2);
        }
        let inner_radii = Self::inner_radii(
            radii,
            border[0] as f32,
            border[1] as f32,
            border[2] as f32,
            border[3] as f32,
        );
        Some(self.push_clip(inner, inner_radii))
    }

    /// The transform a box's own `transform`, `translate`, `rotate` and `scale` produce.
    fn box_transform(frag: &BoxFragment) -> Option<Transform> {
        let style = &frag.style;
        if !style.has_transform() {
            return None;
        }
        let (width, height) = (px(frag.rect.w), px(frag.rect.h));
        let origin = (
            px(frag.rect.x) + style.transform_origin.0.resolve(width),
            px(frag.rect.y) + style.transform_origin.1.resolve(height),
        );
        let mut matrix = Transform::translate(origin.0, origin.1);
        if let Some((x, y)) = style.translate {
            matrix = matrix.then_inner(&Transform::translate(x.resolve(width), y.resolve(height)));
        }
        if let Some(degrees) = style.rotate {
            matrix = matrix.then_inner(&Transform::rotate(degrees));
        }
        if let Some((x, y)) = style.scale {
            matrix = matrix.then_inner(&Transform::scale(x, y));
        }
        for operation in style.transform.iter() {
            let step = match *operation {
                TransformOp::Translate(x, y) => {
                    Transform::translate(x.resolve(width), y.resolve(height))
                }
                TransformOp::Scale(x, y) => Transform::scale(x, y),
                TransformOp::Rotate(degrees) => Transform::rotate(degrees),
                TransformOp::Skew(x, y) => Transform {
                    m: [
                        1.0,
                        y.to_radians().tan(),
                        x.to_radians().tan(),
                        1.0,
                        0.0,
                        0.0,
                    ],
                },
                TransformOp::Matrix(m) => Transform { m },
            };
            matrix = matrix.then_inner(&step);
        }
        Some(matrix.then_inner(&Transform::translate(-origin.0, -origin.1)))
    }

    /// Paints a box that forms a stacking context, or is treated as one, with everything in it.
    fn paint_context(&mut self, frag: &'a BoxFragment) {
        let style = &frag.style;
        if style.opacity <= 0.0 {
            return;
        }
        let saved_transform = self.transform;
        if let Some(own) = Self::box_transform(frag) {
            self.transform = self.transform.then_inner(&own);
        }
        let saved_clip = style.clip_inset.map(|inset| {
            let (width, height) = (px(frag.rect.w), px(frag.rect.h));
            let rect = LRect {
                x: frag.rect.x + Lu::from_f32(inset[3].resolve(width)),
                y: frag.rect.y + Lu::from_f32(inset[0].resolve(height)),
                w: Lu::from_f32(
                    (width - inset[1].resolve(width) - inset[3].resolve(width)).max(0.0),
                ),
                h: Lu::from_f32(
                    (height - inset[0].resolve(height) - inset[2].resolve(height)).max(0.0),
                ),
            };
            self.push_clip(snap(rect), [(0.0, 0.0); 4])
        });
        // A translucent group is painted on its own surface and then blended as a whole.
        let group = (style.opacity < 1.0).then(|| {
            let layer = Canvas::new(self.canvas.width, self.canvas.height);
            std::mem::replace(&mut self.canvas, layer)
        });

        self.paint_decorations(frag);
        let mut deferred: Vec<Deferred<'a>> = Vec::new();
        self.collect(frag, &mut deferred);
        deferred.sort_by_key(|entry| entry.z);
        let paint_deferred = |painter: &mut Self, entries: &[&Deferred<'a>]| {
            for entry in entries {
                let saved = (painter.clip.clone(), painter.transform);
                painter.clip = entry.clip.clone();
                painter.transform = entry.transform;
                painter.paint_context(entry.frag);
                (painter.clip, painter.transform) = saved;
            }
        };
        let negative: Vec<&Deferred<'a>> = deferred.iter().filter(|entry| entry.z < 0).collect();
        paint_deferred(self, &negative);
        let clip = self.overflow_clip(frag);
        self.paint_blocks(frag);
        self.paint_foreground(frag);
        if let Some(clip) = clip {
            self.clip = clip;
        }
        let rest: Vec<&Deferred<'a>> = deferred.iter().filter(|entry| entry.z >= 0).collect();
        paint_deferred(self, &rest);

        if let Some(below) = group {
            let layer = std::mem::replace(&mut self.canvas, below);
            let bounds = self.bounds();
            for y in bounds.1..bounds.3 {
                for x in bounds.0..bounds.2 {
                    let source = layer.pixel(x as usize, y as usize);
                    if source.a > 0.0 {
                        let coverage = style.opacity * self.clip_coverage(x, y);
                        self.canvas
                            .blend(x as usize, y as usize, source.scaled(coverage));
                    }
                }
            }
        }
        if let Some(clip) = saved_clip {
            self.clip = clip;
        }
        self.transform = saved_transform;
    }

    /// Gathers the positioned boxes and stacking contexts under `frag`, with the clip each is under.
    fn collect(&mut self, frag: &'a BoxFragment, out: &mut Vec<Deferred<'a>>) {
        let clip = self.overflow_clip(frag);
        for child in &frag.children {
            let Fragment::Box(child) = child else {
                continue;
            };
            if Self::is_deferred(child) {
                out.push(Deferred {
                    frag: child,
                    z: child.style.z_index.unwrap_or(0),
                    clip: self.clip.clone(),
                    transform: self.transform,
                });
            } else if !Self::is_atomic_inline(child) {
                self.collect(child, out);
            }
        }
        if let Some(clip) = clip {
            self.clip = clip;
        }
    }

    fn is_atomic_inline(frag: &BoxFragment) -> bool {
        frag.content != Content::InlineBox && frag.style.display.is_inline_level()
    }

    /// Paints the backgrounds and borders of in-flow block descendants.
    fn paint_blocks(&mut self, frag: &'a BoxFragment) {
        for child in &frag.children {
            let Fragment::Box(child) = child else {
                continue;
            };
            if Self::is_deferred(child)
                || Self::is_atomic_inline(child)
                || child.content == Content::InlineBox
            {
                continue;
            }
            self.paint_decorations(child);
            let clip = self.overflow_clip(child);
            self.paint_blocks(child);
            if let Some(clip) = clip {
                self.clip = clip;
            }
        }
    }

    /// Paints text, inline boxes, atomic inlines and replaced content.
    fn paint_foreground(&mut self, frag: &'a BoxFragment) {
        match frag.content {
            Content::Svg => super::svg::paint_svg(self, frag),
            Content::Image => self.paint_image(frag),
            _ => {}
        }
        for child in &frag.children {
            match child {
                Fragment::Text(text) => self.paint_text(text),
                Fragment::Box(child) => {
                    if Self::is_deferred(child) {
                        continue;
                    }
                    if child.content == Content::InlineBox {
                        self.paint_decorations(child);
                        self.paint_foreground(child);
                    } else if Self::is_atomic_inline(child) {
                        self.paint_context(child);
                    } else {
                        let clip = self.overflow_clip(child);
                        self.paint_foreground(child);
                        if let Some(clip) = clip {
                            self.clip = clip;
                        }
                    }
                }
            }
        }
    }

    /// Paints a box's shadows, background and borders.
    fn paint_decorations(&mut self, frag: &BoxFragment) {
        let style = &frag.style;
        if !style.visible {
            return;
        }
        let outer = snap(frag.rect);
        let (width, height) = ((outer.2 - outer.0) as f32, (outer.3 - outer.1) as f32);
        if width <= 0.0 && height <= 0.0 {
            return;
        }
        let radii = Self::radii(style, width, height);

        // Outer shadows, last one first.
        for shadow in style.box_shadow.iter().rev().filter(|shadow| !shadow.inset) {
            let color = shadow.color.resolve(style.color);
            if color.a <= 0.0 {
                continue;
            }
            let spread = shadow.spread;
            let rect = (
                outer.0 as f32 + shadow.x - spread,
                outer.1 as f32 + shadow.y - spread,
                width + 2.0 * spread,
                height + 2.0 * spread,
            );
            if rect.2 <= 0.0 || rect.3 <= 0.0 {
                continue;
            }
            let grown = radii.map(|(h, v)| {
                if h > 0.0 && v > 0.0 {
                    ((h + spread).max(0.0), (v + spread).max(0.0))
                } else {
                    (0.0, 0.0)
                }
            });
            let path = Path::rounded_rect(rect.0, rect.1, rect.2, rect.3, grown);
            if shadow.blur <= 0.0 {
                // The shadow is only seen outside the box, so the box is cut out of it.
                let shadow_rect = (
                    rect.0.round() as i32,
                    rect.1.round() as i32,
                    (rect.0 + rect.2).round() as i32,
                    (rect.1 + rect.3).round() as i32,
                );
                self.fill_ring(shadow_rect, grown, Some((outer, radii)), color);
            } else {
                self.blurred_shadow(&path, shadow.blur, color, Some((outer, radii)));
            }
        }

        if self.skip_background != Some(frag.node) {
            let background = style.background_color.resolve(style.color);
            // Under an opaque rounded border Chrome shrinks the background by half the
            // border width, so that it cannot bleed through the antialiased outer edge.
            let widths = [
                frag.border.top.round(),
                frag.border.right.round(),
                frag.border.bottom.round(),
                frag.border.left.round(),
            ];
            let rounded = radii.iter().any(|radius| radius.0 > 0.0 && radius.1 > 0.0);
            let colors = [
                style.border_top_color,
                style.border_right_color,
                style.border_bottom_color,
                style.border_left_color,
            ];
            let obscured = rounded
                && widths.iter().all(|width| *width > 0)
                && colors
                    .iter()
                    .all(|color| color.resolve(style.color).a >= 1.0)
                && self.transform.is_integer_translation();
            if obscured && background.a > 0.0 {
                let half = widths.map(|width| width as f32 / 2.0);
                let (dx, dy) = (self.transform.m[4], self.transform.m[5]);
                let rect = (
                    outer.0 as f32 + half[3] + dx,
                    outer.1 as f32 + half[0] + dy,
                    outer.2 as f32 - half[1] + dx,
                    outer.3 as f32 - half[2] + dy,
                );
                let inner_radii = Self::inner_radii(radii, half[0], half[1], half[2], half[3]);
                let mask = rounded_rect_mask(rect, &inner_radii, None, self.bounds());
                self.fill_mask(&mask, Premul::from_rgba(background));
            } else {
                self.fill_box(outer, radii, background);
            }
        }
        for image in style.background_image.iter().rev() {
            self.paint_gradient(image, outer, radii, style);
        }

        // Inset shadows sit above the background and below the border.
        for shadow in style.box_shadow.iter().rev().filter(|shadow| shadow.inset) {
            let color = shadow.color.resolve(style.color);
            if color.a <= 0.0 {
                continue;
            }
            // Inset shadows are cast by the padding edge, inside the border.
            let widths = [
                frag.border.top.round(),
                frag.border.right.round(),
                frag.border.bottom.round(),
                frag.border.left.round(),
            ];
            let inner = (
                outer.0 + widths[3],
                outer.1 + widths[0],
                outer.2 - widths[1],
                outer.3 - widths[2],
            );
            let inner_radii = Self::inner_radii(
                radii,
                widths[0] as f32,
                widths[1] as f32,
                widths[2] as f32,
                widths[3] as f32,
            );
            let (inner_w, inner_h) = ((inner.2 - inner.0) as f32, (inner.3 - inner.1) as f32);
            let saved = self.push_clip(inner, inner_radii);
            let big = 4.0 * shadow.blur + shadow.spread.abs() + 64.0;
            let mut path = Path::rect(
                inner.0 as f32 - big,
                inner.1 as f32 - big,
                inner_w + 2.0 * big,
                inner_h + 2.0 * big,
            );
            let hole = Path::rounded_rect(
                inner.0 as f32 + shadow.x + shadow.spread,
                inner.1 as f32 + shadow.y + shadow.spread,
                (inner_w - 2.0 * shadow.spread).max(0.0),
                (inner_h - 2.0 * shadow.spread).max(0.0),
                inner_radii
                    .map(|(h, v)| ((h - shadow.spread).max(0.0), (v - shadow.spread).max(0.0))),
            );
            path.segments.extend(hole.segments);
            if shadow.blur <= 0.0 {
                self.fill_path(&path, FillRule::EvenOdd, color, false);
            } else {
                self.blurred_shadow(&path, shadow.blur, color, None);
            }
            self.clip = saved;
        }

        self.paint_borders(frag, outer, radii);
    }

    /// Fills a shape blurred by a Gaussian of the CSS blur radius, optionally leaving a box untouched.
    fn blurred_shadow(
        &mut self,
        path: &Path,
        blur: f32,
        color: Rgba,
        hole: Option<((i32, i32, i32, i32), [(f32, f32); 4])>,
    ) {
        let sigma = blur / 2.0;
        let margin = (sigma * 3.0).ceil() as i32 + 1;
        let device = path.transformed(&self.transform);
        let bounds = self.bounds();
        let grown = (
            bounds.0 - margin,
            bounds.1 - margin,
            bounds.2 + margin,
            bounds.3 + margin,
        );
        let sharp = fill(&device, FillRule::EvenOdd, grown);
        if sharp.width == 0 {
            return;
        }
        // Pad the mask so the blur has room to spread.
        let (width, height) = (
            sharp.width + 2 * margin as usize,
            sharp.height + 2 * margin as usize,
        );
        let mut data = vec![0.0f32; width * height];
        for row in 0..sharp.height {
            let target = (row + margin as usize) * width + margin as usize;
            data[target..target + sharp.width]
                .copy_from_slice(&sharp.data[row * sharp.width..(row + 1) * sharp.width]);
        }
        let radius = margin as usize - 1;
        let kernel: Vec<f32> = {
            let weights: Vec<f32> = (0..=2 * radius)
                .map(|index| {
                    let distance = index as f32 - radius as f32;
                    (-distance * distance / (2.0 * sigma * sigma)).exp()
                })
                .collect();
            let total: f32 = weights.iter().sum();
            weights.into_iter().map(|weight| weight / total).collect()
        };
        let mut pass = vec![0.0f32; width * height];
        for y in 0..height {
            for x in 0..width {
                let mut sum = 0.0;
                for (index, weight) in kernel.iter().enumerate() {
                    let sample = x as i64 + index as i64 - radius as i64;
                    if sample >= 0 && (sample as usize) < width {
                        sum += data[y * width + sample as usize] * weight;
                    }
                }
                pass[y * width + x] = sum;
            }
        }
        for y in 0..height {
            for x in 0..width {
                let mut sum = 0.0;
                for (index, weight) in kernel.iter().enumerate() {
                    let sample = y as i64 + index as i64 - radius as i64;
                    if sample >= 0 && (sample as usize) < height {
                        sum += pass[sample as usize * width + x] * weight;
                    }
                }
                data[y * width + x] = sum;
            }
        }
        let mut mask = Mask {
            x: sharp.x - margin,
            y: sharp.y - margin,
            width,
            height,
            data,
        };
        if let Some((rect, radii)) = hole {
            let cut = Path::rounded_rect(
                rect.0 as f32,
                rect.1 as f32,
                (rect.2 - rect.0) as f32,
                (rect.3 - rect.1) as f32,
                radii,
            )
            .transformed(&self.transform);
            let inside = fill(
                &cut,
                FillRule::NonZero,
                (
                    mask.x,
                    mask.y,
                    mask.x + width as i32,
                    mask.y + height as i32,
                ),
            );
            for row in 0..inside.height {
                for column in 0..inside.width {
                    let (x, y) = (
                        inside.x + column as i32 - mask.x,
                        inside.y + row as i32 - mask.y,
                    );
                    mask.data[y as usize * width + x as usize] *=
                        1.0 - inside.data[row * inside.width + column];
                }
            }
        }
        self.fill_mask(&mask, Premul::from_rgba(color));
    }

    fn paint_borders(
        &mut self,
        frag: &BoxFragment,
        outer: (i32, i32, i32, i32),
        radii: [(f32, f32); 4],
    ) {
        let style = &frag.style;
        let widths = [
            frag.border.top.round(),
            frag.border.right.round(),
            frag.border.bottom.round(),
            frag.border.left.round(),
        ];
        if widths.iter().all(|width| *width <= 0) {
            return;
        }
        let colors = [
            style.border_top_color.resolve(style.color),
            style.border_right_color.resolve(style.color),
            style.border_bottom_color.resolve(style.color),
            style.border_left_color.resolve(style.color),
        ];
        let styles = [
            style.border_top_style,
            style.border_right_style,
            style.border_bottom_style,
            style.border_left_style,
        ];
        let uniform = colors.iter().all(|color| *color == colors[0])
            && styles.iter().all(|line| *line == BorderStyle::Solid)
            && widths.iter().all(|width| *width > 0);
        let rounded = radii.iter().any(|radius| radius.0 > 0.0 && radius.1 > 0.0);
        let inner = (
            outer.0 + widths[3],
            outer.1 + widths[0],
            outer.2 - widths[1],
            outer.3 - widths[2],
        );
        if uniform && (rounded || !self.transform.is_integer_translation()) {
            let inner_radii = Self::inner_radii(
                radii,
                widths[0] as f32,
                widths[1] as f32,
                widths[2] as f32,
                widths[3] as f32,
            );
            self.fill_ring(outer, radii, Some((inner, inner_radii)), colors[0]);
            return;
        }
        // Straight sides, each a rectangle; the top and bottom take the corners.
        let saved = rounded.then(|| self.push_clip(outer, radii));
        let sides = [
            (outer.0, outer.1, outer.2, inner.1),
            (inner.2, inner.1, outer.2, inner.3),
            (outer.0, inner.3, outer.2, outer.3),
            (outer.0, inner.1, inner.0, inner.3),
        ];
        for (index, rect) in sides.into_iter().enumerate() {
            if widths[index] > 0 && styles[index] != BorderStyle::None {
                self.fill_box(rect, [(0.0, 0.0); 4], colors[index]);
            }
        }
        if let Some(saved) = saved {
            self.clip = saved;
        }
    }

    fn paint_gradient(
        &mut self,
        image: &CssImage,
        rect: (i32, i32, i32, i32),
        radii: [(f32, f32); 4],
        style: &ComputedStyle,
    ) {
        let (width, height) = ((rect.2 - rect.0) as f32, (rect.3 - rect.1) as f32);
        if width <= 0.0 || height <= 0.0 || !self.transform.is_integer_translation() {
            return;
        }
        let (dx, dy) = (self.transform.m[4] as i32, self.transform.m[5] as i32);
        let saved = self.push_clip(rect, radii);
        // Resolves stops to positions from 0 to 1 along a line of the given length.
        let resolve_stops =
            |stops: &[super::style::GradientStop], length: f32| -> Vec<(f32, Premul)> {
                let mut positions: Vec<Option<f32>> = stops
                    .iter()
                    .map(|stop| {
                        stop.position
                            .map(|position| position.resolve(length) / length.max(1e-6))
                    })
                    .collect();
                if let Some(first) = positions.first_mut()
                    && first.is_none()
                {
                    *first = Some(0.0);
                }
                if let Some(last) = positions.last_mut()
                    && last.is_none()
                {
                    *last = Some(1.0);
                }
                let mut highest = 0.0f32;
                for position in positions.iter_mut().flatten() {
                    *position = position.max(highest);
                    highest = *position;
                }
                let mut index = 0;
                while index < positions.len() {
                    if positions[index].is_none() {
                        let end = (index..positions.len())
                            .find(|&next| positions[next].is_some())
                            .unwrap_or(positions.len() - 1);
                        let (from, to) = (
                            positions[index - 1].unwrap_or(0.0),
                            positions[end].unwrap_or(1.0),
                        );
                        let gaps = (end - index + 1) as f32;
                        for fill in index..end {
                            positions[fill] =
                                Some(from + (to - from) * (fill - index + 1) as f32 / gaps);
                        }
                        index = end;
                    }
                    index += 1;
                }
                stops
                    .iter()
                    .zip(positions)
                    .map(|(stop, position)| {
                        (
                            position.unwrap_or(0.0),
                            Premul::from_rgba(stop.color.resolve(style.color)),
                        )
                    })
                    .collect()
            };
        let color_at = |stops: &[(f32, Premul)], t: f32| -> Premul {
            let Some(first) = stops.first() else {
                return Premul {
                    r: 0.0,
                    g: 0.0,
                    b: 0.0,
                    a: 0.0,
                };
            };
            if t <= first.0 {
                return first.1;
            }
            for pair in stops.windows(2) {
                let ((p0, c0), (p1, c1)) = (pair[0], pair[1]);
                if t <= p1 {
                    let span = p1 - p0;
                    let k = if span <= 0.0 { 1.0 } else { (t - p0) / span };
                    return Premul {
                        r: c0.r + (c1.r - c0.r) * k,
                        g: c0.g + (c1.g - c0.g) * k,
                        b: c0.b + (c1.b - c0.b) * k,
                        a: c0.a + (c1.a - c0.a) * k,
                    };
                }
            }
            stops[stops.len() - 1].1
        };
        // Chrome dithers gradients with an 8x8 ordered matrix, half a level either way.
        let dither = |color: Premul, x: i32, y: i32| -> Premul {
            let (x, y) = (x as u32, y as u32);
            let m = (y & 1) << 5
                | (x & 1) << 4
                | (y & 2) << 2
                | (x & 2) << 1
                | (y & 4) >> 1
                | (x & 4) >> 2;
            let offset = (m as f32 / 64.0 - 63.0 / 128.0) / 255.0;
            Premul {
                r: (color.r + offset).clamp(0.0, color.a),
                g: (color.g + offset).clamp(0.0, color.a),
                b: (color.b + offset).clamp(0.0, color.a),
                a: color.a,
            }
        };
        let bounds = self.bounds();
        let x_range = (rect.0 + dx).max(bounds.0)..(rect.2 + dx).min(bounds.2);
        let y_range = (rect.1 + dy).max(bounds.1)..(rect.3 + dy).min(bounds.3);
        match image {
            CssImage::Linear { angle, stops } => {
                let radians = match angle {
                    super::style::LinearDirection::Angle(degrees) => degrees.to_radians(),
                    super::style::LinearDirection::To(h, v) => {
                        if *h == 0 {
                            if *v < 0 { 0.0 } else { std::f32::consts::PI }
                        } else if *v == 0 {
                            if *h > 0 {
                                std::f32::consts::FRAC_PI_2
                            } else {
                                -std::f32::consts::FRAC_PI_2
                            }
                        } else {
                            // Towards a corner: perpendicular to the other diagonal.
                            (f32::from(*h) * height).atan2(-f32::from(*v) * width)
                        }
                    }
                };
                let (sin, cos) = radians.sin_cos();
                let length = (width * sin).abs() + (height * cos).abs();
                let stops = resolve_stops(stops, length);
                let (cx, cy) = (rect.0 as f32 + width / 2.0, rect.1 as f32 + height / 2.0);
                for y in y_range {
                    for x in x_range.clone() {
                        let (px, py) = ((x - dx) as f32 + 0.5 - cx, (y - dy) as f32 + 0.5 - cy);
                        let t = (px * sin - py * cos) / length.max(1e-6) + 0.5;
                        let color = dither(color_at(&stops, t), x, y);
                        let coverage = self.clip_coverage(x, y);
                        if color.a > 0.0 && coverage > 0.0 {
                            self.canvas
                                .blend(x as usize, y as usize, color.scaled(coverage));
                        }
                    }
                }
            }
            CssImage::Radial {
                size,
                circle,
                position,
                stops,
            } => {
                let (cx, cy) = (position.0.resolve(width), position.1.resolve(height));
                let (rx, ry) = match size {
                    Some((rx, ry)) => (rx.resolve(width), ry.resolve(height)),
                    None => {
                        // Farthest corner.
                        let (far_x, far_y) = (cx.max(width - cx), cy.max(height - cy));
                        if *circle {
                            let radius = (far_x * far_x + far_y * far_y).sqrt();
                            (radius, radius)
                        } else {
                            (
                                far_x * std::f32::consts::SQRT_2,
                                far_y * std::f32::consts::SQRT_2,
                            )
                        }
                    }
                };
                let stops = resolve_stops(stops, rx);
                for y in y_range {
                    for x in x_range.clone() {
                        let (px, py) = (
                            (x - dx - rect.0) as f32 + 0.5 - cx,
                            (y - dy - rect.1) as f32 + 0.5 - cy,
                        );
                        let t = ((px / rx.max(1e-6)).powi(2) + (py / ry.max(1e-6)).powi(2)).sqrt();
                        let color = dither(color_at(&stops, t), x, y);
                        let coverage = self.clip_coverage(x, y);
                        if color.a > 0.0 && coverage > 0.0 {
                            self.canvas
                                .blend(x as usize, y as usize, color.scaled(coverage));
                        }
                    }
                }
            }
        }
        self.clip = saved;
    }

    fn paint_image(&mut self, frag: &BoxFragment) {
        let Some(picture) = self.scene.images.get(&frag.node) else {
            return;
        };
        if !self.transform.is_integer_translation() || picture.width() == 0 || picture.height() == 0
        {
            return;
        }
        let (dx, dy) = (self.transform.m[4] as i32, self.transform.m[5] as i32);
        let content = LRect {
            x: frag.rect.x + frag.border.left + frag.padding.left,
            y: frag.rect.y + frag.border.top + frag.padding.top,
            w: frag.rect.w - frag.border.horizontal() - frag.padding.horizontal(),
            h: frag.rect.h - frag.border.vertical() - frag.padding.vertical(),
        };
        let target = snap(content);
        let (width, height) = (target.2 - target.0, target.3 - target.1);
        let bounds = self.bounds();
        for y in (target.1 + dy).max(bounds.1)..(target.3 + dy).min(bounds.3) {
            for x in (target.0 + dx).max(bounds.0)..(target.2 + dx).min(bounds.2) {
                let u = ((x - dx - target.0) as u64 * u64::from(picture.width())
                    / width.max(1) as u64) as u32;
                let v = ((y - dy - target.1) as u64 * u64::from(picture.height())
                    / height.max(1) as u64) as u32;
                if let Some([r, g, b, a]) = picture.pixel(u, v) {
                    let color = Premul::from_rgba(Rgba::from_u8(r, g, b, a));
                    let coverage = self.clip_coverage(x, y);
                    self.canvas
                        .blend(x as usize, y as usize, color.scaled(coverage));
                }
            }
        }
    }

    fn glyph_mask(&self, font: usize, glyph: u16, size: f32, phase: u8) -> Rc<Mask> {
        let key = (font, glyph, size.to_bits(), phase);
        if let Some(found) = self.glyphs.borrow().get(&key) {
            return Rc::clone(found);
        }
        let path = self.glyph_path(font, glyph, size, f32::from(phase) / 4.0, 0.0);
        let mask = Rc::new(fill(
            &path,
            FillRule::NonZero,
            (i32::MIN / 2, i32::MIN / 2, i32::MAX / 2, i32::MAX / 2),
        ));
        self.glyphs.borrow_mut().insert(key, Rc::clone(&mask));
        mask
    }

    fn glyph_path(&self, font: usize, glyph: u16, size: f32, x: f32, y: f32) -> Path {
        let (commands, units_per_em) = self.scene.fonts.outline(font, glyph);
        let scale = size / units_per_em;
        let mut path = Path::new();
        for command in commands {
            match command {
                PathCommand::MoveTo(px, py) => path.move_to(x + px * scale, y - py * scale),
                PathCommand::LineTo(px, py) => path.line_to(x + px * scale, y - py * scale),
                PathCommand::QuadTo(cx, cy, px, py) => {
                    path.quad_to(
                        x + cx * scale,
                        y - cy * scale,
                        x + px * scale,
                        y - py * scale,
                    );
                }
                PathCommand::Close => path.close(),
            }
        }
        path
    }

    fn paint_text(&mut self, text: &TextFragment) {
        let style = &text.style;
        if !style.visible
            || style.color.a <= 0.0
            || std::env::var_os("WAVELENGTH_NO_TEXT").is_some()
        {
            return;
        }
        let glyphs = &text.shaped.glyphs[text.glyphs.0..text.glyphs.1];
        let Some(first) = glyphs.first() else {
            return;
        };
        let color = Premul::from_rgba(style.color);
        let origin_x = px(text.x) - first.x;
        let baseline = px(text.baseline);
        if self.transform.is_translation() {
            let (tx, ty) = (self.transform.m[4], self.transform.m[5]);
            let line_y = (baseline + ty).round() as i32;
            for glyph in glyphs {
                // Glyphs sit on a quarter-pixel grid horizontally and whole pixels vertically.
                let x = origin_x + glyph.x + tx;
                let quarter = (x * 4.0 + 0.5).floor();
                let (whole, phase) = (
                    (quarter / 4.0).floor() as i32,
                    (quarter as i64).rem_euclid(4) as u8,
                );
                let mask = self.glyph_mask(glyph.font, glyph.id, text.shaped.size, phase);
                self.fill_mask_at(&mask, whole, line_y - (glyph.y.round() as i32), color);
            }
        } else {
            for glyph in glyphs {
                let path = self.glyph_path(
                    glyph.font,
                    glyph.id,
                    text.shaped.size,
                    origin_x + glyph.x,
                    baseline - glyph.y,
                );
                self.fill_path(&path, FillRule::NonZero, style.color, false);
            }
        }
        let lines = style.decoration_line;
        if lines.underline || lines.line_through || lines.overline {
            let metrics = self.scene.fonts.metrics(style);
            let thickness = style
                .decoration_thickness
                .unwrap_or(metrics.underline_thickness)
                .max(1.0)
                .round();
            let color = style.decoration_color.resolve(style.color);
            let mut draw = |y: f32, painter: &mut Self| {
                let top = y.round() as i32;
                let rect = (
                    px(text.x).floor() as i32,
                    top,
                    (px(text.x) + px(text.width)).ceil() as i32,
                    top + thickness as i32,
                );
                painter.fill_box(rect, [(0.0, 0.0); 4], color);
            };
            if lines.underline {
                let offset = style.underline_offset.unwrap_or(metrics.underline_offset);
                draw(baseline + offset - thickness / 2.0, self);
            }
            if lines.line_through {
                draw(baseline - metrics.x_height / 2.0, self);
            }
            if lines.overline {
                draw(baseline - metrics.ascent, self);
            }
        }
    }
}
