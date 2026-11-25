//! Painting: turns a fragment tree into pixels, in CSS paint order.

use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;

use super::canvas::Bitmap;
use super::cascade::StyleTree;
use super::layout::{BoxFragment, Content, Fragment, LRect, NaturalSize, TextFragment};
use super::media::Media;
use super::raster::{
    Brush, Canvas, FillRule, Mask, Path, Premul, Transform, fill, fill_glyph, fill_sampled,
    rounded_rect_mask,
};
use super::style::{
    BorderStyle, BoxArea, ComputedStyle, Decoration, DecorationStyle, Image as CssImage, ImageSize,
    ObjectFit, Position, Repeat, TransformOp,
};
use super::text::FontContext;
use crate::dom::{Document, NodeId};
use crate::image::Image;
use crate::sfnt::PathCommand;
use crate::units::Lu;
use crate::values::{LengthPct, Rgba};

/// A pixel-snapped box as left, top, right and bottom, with its corner radii.
type RoundedBox = ((i32, i32, i32, i32), [(f32, f32); 4]);

/// Everything the painter needs to draw a page.
pub struct Scene<'a> {
    /// The document.
    pub doc: &'a Document,
    /// The styles, which SVG content is drawn from.
    pub tree: &'a StyleTree,
    /// The fonts glyph outlines come from.
    pub fonts: &'a FontContext,
    /// What scripts drew, by `canvas` element.
    pub canvases: &'a HashMap<NodeId, Bitmap>,
    /// Decoded pictures, by `img` element.
    pub images: &'a HashMap<NodeId, Rc<Media>>,
    /// The state of form controls that differ from their markup.
    pub values: &'a HashMap<NodeId, String>,
    /// Pictures styles ask for, by the address as it is written there.
    pub pictures: &'a HashMap<Rc<str>, Option<Rc<Media>>>,
    /// The root fragment, if the page generates any boxes.
    pub root: Option<&'a BoxFragment>,
    /// Coverage kept from earlier paintings with the same fonts.
    pub cache: &'a Cache,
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
}

/// Coverage that is worth keeping from one painting to the next.
#[derive(Default)]
pub struct Cache {
    glyphs: RefCell<HashMap<GlyphKey, Rc<Mask>>>,
    shadows: RefCell<HashMap<Vec<u32>, Rc<Mask>>>,
}

impl std::fmt::Debug for Cache {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Cache({} glyphs)", self.glyphs.borrow().len())
    }
}

/// How round the corners of form controls are.
const CONTROL_RADIUS: f32 = 2.0;
/// How many glyphs and shadows are kept before starting over.
const MAX_GLYPHS: usize = 20_000;
const MAX_SHADOWS: usize = 64;
/// Shadows covering more pixels than this are not kept.
const MAX_SHADOW_AREA: i64 = 3_000_000;

/// Paints the page onto a canvas of the given size, scrolled down by `scroll_y` pixels.
///
/// Everything is drawn `scale` times as large, for displays with several pixels to
/// a CSS pixel. The canvas takes the root element's background, or the body's when the
/// root has none, or white, unless it is to be `clear`.
pub fn paint(
    scene: &Scene<'_>,
    width: u32,
    height: u32,
    scroll_y: f32,
    scale: u32,
    clear: bool,
) -> Image {
    let scale = scale.max(1);
    let (width, height) = ((width * scale) as usize, (height * scale) as usize);
    let offset = if scale == 1 {
        -scroll_y
    } else {
        -(scroll_y * scale as f32).round()
    };
    let mut painter = Painter {
        scene,
        canvas: Canvas::new(width, height),
        clip: Clip {
            rect: (0, 0, width as i32, height as i32),
            masks: Vec::new(),
        },
        transform: Transform::translate(0.0, offset)
            .then_inner(&Transform::scale(scale as f32, scale as f32)),
        skip_background: None,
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
    if !clear {
        for color in [Rgba::WHITE, canvas_color] {
            let everything = (0, 0, width as i32, height as i32);
            painter.fill_pixels(everything, Premul::from_rgba(color));
        }
    }
    if let Some(root) = scene.root {
        painter.paint_context(root, true);
    }
    if clear {
        let pixels = straight(&painter.canvas.data);
        return Image::from_rgba(width as u32, height as u32, pixels);
    }
    let mut image = Image::new(width as u32, height as u32, [255, 255, 255, 255]);
    image.copy_rgba(&painter.canvas.data);
    image
}

fn as_f32(rect: (i32, i32, i32, i32)) -> (f32, f32, f32, f32) {
    (rect.0 as f32, rect.1 as f32, rect.2 as f32, rect.3 as f32)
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
        self.canvas.touch((x0, y0, x1, y1));
        if x0 >= x1 || y0 >= y1 {
            return;
        }
        if self.clip.masks.is_empty() {
            let brush = Brush::new(color);
            for y in y0..y1 {
                self.canvas
                    .blend_run(x0 as usize, x1 as usize, y as usize, &brush);
            }
            return;
        }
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
        self.canvas.touch((x0, y0, x1, y1));
        if x0 >= x1 || y0 >= y1 {
            return;
        }
        // Large shapes are mostly covered completely, where the result can be looked up.
        let brush = (self.clip.masks.is_empty() && (color.a >= 1.0 || mask.data.len() > 4096))
            .then(|| Brush::new(color));
        for y in y0..y1 {
            let row = (y - dy - mask.y) as usize * mask.width;
            for x in x0..x1 {
                let coverage = mask.data[row + (x - dx - mask.x) as usize];
                if coverage <= 0.0 {
                    continue;
                }
                if coverage >= 1.0
                    && let Some(brush) = &brush
                {
                    self.canvas.blend_brush(x as usize, y as usize, brush);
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

    /// Fills a shape given in device pixels with colours that change from place to place.
    pub(crate) fn fill_shaded(
        &mut self,
        device: &Path,
        rule: FillRule,
        opacity: f32,
        brush: &super::canvas::Brush<'_>,
    ) {
        let mask = fill_sampled(device, rule, self.bounds());
        self.canvas.touch((
            mask.x,
            mask.y,
            mask.x + mask.width as i32,
            mask.y + mask.height as i32,
        ));
        for y in mask.y..mask.y + mask.height as i32 {
            for x in mask.x..mask.x + mask.width as i32 {
                let coverage = mask.get(x, y) * self.clip_coverage(x, y) * opacity;
                if coverage > 0.0 {
                    let [r, g, b, a] = brush.at(x as f32 + 0.5, y as f32 + 0.5);
                    let color = Premul { r, g, b, a };
                    self.canvas
                        .blend(x as usize, y as usize, color.scaled(coverage));
                }
            }
        }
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
        hole: Option<RoundedBox>,
        color: Rgba,
    ) {
        if color.a <= 0.0 || rect.2 <= rect.0 || rect.3 <= rect.1 {
            return;
        }
        let rounded = radii.iter().any(|radius| radius.0 > 0.0 && radius.1 > 0.0);
        if let Some(steps) = self.transform.pixel_steps() {
            if !rounded && hole.is_none() {
                self.fill_pixels(steps.rect(rect), Premul::from_rgba(color));
                return;
            }
            let hole = hole
                .map(|(inner, inner_radii)| (as_f32(steps.rect(inner)), steps.radii(inner_radii)));
            let mask = rounded_rect_mask(
                as_f32(steps.rect(rect)),
                &steps.radii(radii),
                hole,
                self.bounds(),
            );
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
        if let Some(steps) = self.transform.pixel_steps() {
            let device = steps.rect(rect);
            let clip = &mut self.clip.rect;
            *clip = (
                clip.0.max(device.0),
                clip.1.max(device.1),
                clip.2.min(device.2),
                clip.3.min(device.3),
            );
            if rounded {
                let mask =
                    rounded_rect_mask(as_f32(device), &steps.radii(radii), None, self.bounds());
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
    ///
    /// `whole` says whether positioned boxes inside it are painted with it, rather than with
    /// the stacking context it is in.
    fn paint_context(&mut self, frag: &'a BoxFragment, whole: bool) {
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

        let masked = (!style.mask_image.is_empty()).then(|| {
            let saved = self.clip.clone();
            self.push_mask(frag);
            saved
        });
        self.paint_decorations(frag);
        let mut deferred: Vec<Deferred<'a>> = Vec::new();
        if whole {
            self.collect(frag, &mut deferred);
        }
        deferred.sort_by_key(|entry| entry.z);
        let paint_deferred = |painter: &mut Self, entries: &[&Deferred<'a>]| {
            for entry in entries {
                let saved = (painter.clip.clone(), painter.transform);
                painter.clip = entry.clip.clone();
                painter.transform = entry.transform;
                painter.paint_context(entry.frag, entry.frag.style.is_stacking_context());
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
        if let Some(saved) = masked {
            self.clip = saved;
        }

        if let Some(below) = group {
            let layer = std::mem::replace(&mut self.canvas, below);
            let (bounds, drawn) = (self.bounds(), layer.touched);
            let rect = (
                bounds.0.max(drawn.0),
                bounds.1.max(drawn.1),
                bounds.2.min(drawn.2),
                bounds.3.min(drawn.3),
            );
            self.canvas.touch(rect);
            for y in rect.1..rect.3 {
                for x in rect.0..rect.2 {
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
            }
            // Boxes inside one that is no stacking context itself belong to this one.
            if !child.style.is_stacking_context() {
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
            Content::Control => self.paint_control(frag),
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
                        self.paint_context(child, child.style.is_stacking_context());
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
        let mut radii = Self::radii(style, width, height);
        if style.border_top_style == BorderStyle::Control
            && radii.iter().all(|radius| radius.0 == 0.0)
        {
            radii = [(CONTROL_RADIUS, CONTROL_RADIUS); 4];
        }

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
                    .all(|color| color.resolve(style.color).a >= 1.0);
            if let Some(steps) = self.transform.pixel_steps()
                && obscured
                && background.a > 0.0
            {
                let half = widths.map(|width| (width * steps.scale) as f32 / 2.0);
                let device = as_f32(steps.rect(outer));
                let rect = (
                    device.0 + half[3],
                    device.1 + half[0],
                    device.2 - half[1],
                    device.3 - half[2],
                );
                let radii = steps.radii(radii);
                let inner_radii = Self::inner_radii(radii, half[0], half[1], half[2], half[3]);
                let mask = rounded_rect_mask(rect, &inner_radii, None, self.bounds());
                self.fill_mask(&mask, Premul::from_rgba(background));
            } else {
                self.fill_box(outer, radii, background);
            }
        }
        self.paint_background_images(frag, outer, radii);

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
    fn blurred_shadow(&mut self, path: &Path, blur: f32, color: Rgba, hole: Option<RoundedBox>) {
        let sigma = blur / 2.0 * self.transform.mean_scale();
        let hole = hole.map(|(rect, radii)| {
            Path::rounded_rect(
                rect.0 as f32,
                rect.1 as f32,
                (rect.2 - rect.0) as f32,
                (rect.3 - rect.1) as f32,
                radii,
            )
        });
        // Where the shape is a whole number of pixels from the origin, it is worked out there
        // once, and kept for the next time the same shadow is seen anywhere.
        if let Some(steps) = self.transform.pixel_steps()
            && let Some((x, y, area)) = path.origin_and_area(steps.scale as f32, 3.0 * sigma + 2.0)
            && area <= MAX_SHADOW_AREA as f32
        {
            let place = Transform::translate(-x * steps.scale as f32, -y * steps.scale as f32)
                .then_inner(&Transform::scale(steps.scale as f32, steps.scale as f32));
            let device = path.transformed(&place);
            let cut = hole.map(|hole| hole.transformed(&place));
            let mut key = vec![sigma.to_bits()];
            device.key_into(&mut key);
            if let Some(cut) = &cut {
                key.push(u32::MAX);
                cut.key_into(&mut key);
            }
            let shadows = &self.scene.cache.shadows;
            let found = shadows.borrow().get(&key).cloned();
            let mask = found.unwrap_or_else(|| {
                let everywhere = (i32::MIN / 4, i32::MIN / 4, i32::MAX / 4, i32::MAX / 4);
                let mask = Rc::new(blurred_mask(&device, sigma, cut.as_ref(), everywhere));
                let mut shadows = shadows.borrow_mut();
                if shadows.len() >= MAX_SHADOWS {
                    shadows.clear();
                }
                shadows.insert(key, Rc::clone(&mask));
                mask
            });
            let (dx, dy) = (
                x as i32 * steps.scale + steps.dx,
                y as i32 * steps.scale + steps.dy,
            );
            self.fill_mask_at(&mask, dx, dy, Premul::from_rgba(color));
            return;
        }
        let device = path.transformed(&self.transform);
        let cut = hole.map(|hole| hole.transformed(&self.transform));
        let mask = blurred_mask(&device, sigma, cut.as_ref(), self.bounds());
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
        if styles.contains(&BorderStyle::Control) {
            let line = (outer.0 + 1, outer.1 + 1, outer.2 - 1, outer.3 - 1);
            let inner_radii = Self::inner_radii(radii, 1.0, 1.0, 1.0, 1.0);
            self.fill_ring(outer, radii, Some((line, inner_radii)), colors[0]);
            return;
        }
        let inner = (
            outer.0 + widths[3],
            outer.1 + widths[0],
            outer.2 - widths[1],
            outer.3 - widths[2],
        );
        if uniform && (rounded || self.transform.pixel_steps().is_none()) {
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
        let Some(steps) = self.transform.pixel_steps() else {
            return;
        };
        if width <= 0.0 || height <= 0.0 {
            return;
        }
        let device = steps.rect(rect);
        let scale = steps.scale as f32;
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
                        for (step, position) in positions[index..end].iter_mut().enumerate() {
                            *position = Some(from + (to - from) * (step + 1) as f32 / gaps);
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
        let x_range = device.0.max(bounds.0)..device.2.min(bounds.2);
        let y_range = device.1.max(bounds.1)..device.3.min(bounds.3);
        self.canvas
            .touch((x_range.start, y_range.start, x_range.end, y_range.end));
        // The CSS position of a device pixel's centre, from the box's top left corner.
        let position_of = |x: i32, y: i32| {
            (
                ((x - device.0) as f32 + 0.5) / scale,
                ((y - device.1) as f32 + 0.5) / scale,
            )
        };
        match image {
            CssImage::None | CssImage::Url(_) => {}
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
                for y in y_range {
                    for x in x_range.clone() {
                        let (px, py) = position_of(x, y);
                        let (px, py) = (px - width / 2.0, py - height / 2.0);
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
                        let (px, py) = position_of(x, y);
                        let (px, py) = (px - cx, py - cy);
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

    /// Paints what a script drew, smoothed to the size it is shown at.
    fn paint_bitmap(&mut self, frag: &BoxFragment, bitmap: &Bitmap) {
        let content = LRect {
            x: frag.rect.x + frag.border.left + frag.padding.left,
            y: frag.rect.y + frag.border.top + frag.padding.top,
            w: frag.rect.w - frag.border.horizontal() - frag.padding.horizontal(),
            h: frag.rect.h - frag.border.vertical() - frag.padding.vertical(),
        };
        let (x0, y0, x1, y1) = as_f32(snap(content));
        let (width, height) = (x1 - x0, y1 - y0);
        if width <= 0.0 || height <= 0.0 || bitmap.width() == 0 || bitmap.height() == 0 {
            return;
        }
        let place = self
            .transform
            .then_inner(&Transform::translate(x0, y0))
            .then_inner(&Transform::scale(
                width / bitmap.width() as f32,
                height / bitmap.height() as f32,
            ));
        let Some(back) = super::canvas::inverse(&place) else {
            return;
        };
        let outline = Path::rect(x0, y0, width, height).transformed(&self.transform);
        let mask = fill(&outline, FillRule::NonZero, self.bounds());
        self.canvas.touch((
            mask.x,
            mask.y,
            mask.x + mask.width as i32,
            mask.y + mask.height as i32,
        ));
        for row in 0..mask.height {
            for column in 0..mask.width {
                let (x, y) = (mask.x + column as i32, mask.y + row as i32);
                let coverage = mask.data[row * mask.width + column] * self.clip_coverage(x, y);
                if coverage <= 0.0 {
                    continue;
                }
                let (u, v) = back.apply(x as f32 + 0.5, y as f32 + 0.5);
                let [r, g, b, a] = bitmap.sample(u, v);
                if a > 0.0 {
                    let color = Premul { r, g, b, a };
                    self.canvas
                        .blend(x as usize, y as usize, color.scaled(coverage));
                }
            }
        }
    }

    /// Draws the form controls that are no text.
    fn paint_control(&mut self, frag: &BoxFragment) {
        const GREY: Rgba = Rgba {
            r: 0.463,
            g: 0.463,
            b: 0.463,
            a: 1.0,
        };
        let Some(element) = self.scene.doc.element(frag.node) else {
            return;
        };
        let style = &frag.style;
        let attribute = |name: &str| element.attribute(name);
        let disabled = attribute("disabled").is_some();
        let accent = match style.accent_color {
            _ if disabled => Rgba { a: 0.4, ..GREY },
            Some(color) => color.resolve(style.color),
            None => Rgba::from_u8(0, 117, 255, 255),
        };
        let edge = if disabled {
            Rgba { a: 0.4, ..GREY }
        } else {
            GREY
        };
        let number = |name: &str| attribute(name).and_then(|v| v.trim().parse::<f32>().ok());
        let (left, top, right, bottom) = as_f32(snap(Self::box_area(frag, BoxArea::Content)));
        let (width, height) = (right - left, bottom - top);
        let kind = attribute("type").unwrap_or_default().to_ascii_lowercase();
        let scene = self.scene;
        let mut shape = |path: &Path, color: Rgba| {
            self.fill_path(path, FillRule::EvenOdd, color, false);
        };
        let rounded =
            |x: f32, y: f32, w: f32, h: f32, r: f32| Path::rounded_rect(x, y, w, h, [(r, r); 4]);
        match (element.name.as_str(), kind.as_str()) {
            ("select", _) => {
                let (x, y) = (right - 7.0, (top + bottom) / 2.0);
                let mut path = Path::new();
                let points = [
                    (-4.0, -2.2),
                    (-2.9, -3.2),
                    (0.0, -0.3),
                    (2.9, -3.2),
                    (4.0, -2.2),
                    (0.0, 1.8),
                ];
                for (index, (dx, dy)) in points.into_iter().enumerate() {
                    match index {
                        0 => path.move_to(x + dx, y + dy + 0.5),
                        _ => path.line_to(x + dx, y + dy + 0.5),
                    }
                }
                path.close();
                shape(&path, if disabled { edge } else { style.color });
            }
            ("input", "range") => {
                let (low, high) = (number("min").unwrap_or(0.0), number("max").unwrap_or(100.0));
                let typed = scene.values.get(&frag.node);
                let value = typed
                    .and_then(|text| text.parse::<f32>().ok())
                    .or_else(|| number("value"))
                    .unwrap_or((low + high) / 2.0);
                let share = ((value - low) / (high - low).max(1e-6)).clamp(0.0, 1.0);
                let middle = (top + bottom) / 2.0;
                let knob = left + 8.0 + (width - 16.0) * share;
                shape(
                    &rounded(left, middle - 4.0, width, 8.0, 4.0),
                    Rgba::from_u8(239, 239, 239, 255),
                );
                shape(&rounded(left, middle - 4.0, knob - left, 8.0, 4.0), accent);
                shape(&rounded(knob - 8.0, middle - 8.0, 16.0, 16.0, 8.0), accent);
            }
            ("progress" | "meter", _) => {
                let (low, high) = (number("min").unwrap_or(0.0), number("max").unwrap_or(1.0));
                let share = number("value").map_or(0.0, |v| {
                    ((v - low) / (high - low).max(1e-6)).clamp(0.0, 1.0)
                });
                let thick = (height * 0.5).max(1.0);
                let y = top + (height - thick) / 2.0;
                let radius = thick / 2.0;
                let fill = match element.name.as_str() {
                    "meter" => Rgba::from_u8(16, 124, 16, 255),
                    _ => accent,
                };
                shape(
                    &rounded(left, y, width, thick, radius),
                    Rgba::from_u8(239, 239, 239, 255),
                );
                if share > 0.0 {
                    shape(&rounded(left, y, width * share, thick, radius), fill);
                }
            }
            _ => {
                let side = width.min(height);
                let unit = side / 13.0;
                let (x, y) = (left + (width - side) / 2.0, top + (height - side) / 2.0);
                let radio = kind == "radio";
                let radius = if radio { side / 2.0 } else { 2.0 * unit };
                let on = super::layout::replaced::is_checked(
                    self.scene.doc,
                    self.scene.values,
                    frag.node,
                );
                let ring = |inset: f32| {
                    rounded(
                        x + inset,
                        y + inset,
                        side - 2.0 * inset,
                        side - 2.0 * inset,
                        (radius - inset).max(0.0),
                    )
                };
                if on && !radio {
                    self.fill_path(&ring(0.0), FillRule::EvenOdd, accent, false);
                    let mut path = Path::new();
                    let points = [
                        (2.6, 6.8),
                        (3.9, 5.5),
                        (5.4, 7.1),
                        (9.1, 3.1),
                        (10.4, 4.4),
                        (5.4, 9.8),
                    ];
                    for (index, (px, py)) in points.into_iter().enumerate() {
                        match index {
                            0 => path.move_to(x + px * unit, y + py * unit),
                            _ => path.line_to(x + px * unit, y + py * unit),
                        }
                    }
                    path.close();
                    self.fill_path(&path, FillRule::NonZero, Rgba::WHITE, false);
                    return;
                }
                self.fill_path(&ring(0.0), FillRule::EvenOdd, Rgba::WHITE, false);
                let mut outline = ring(0.0);
                outline.segments.extend(ring(unit.min(2.0)).segments);
                let color = if on { accent } else { edge };
                self.fill_path(&outline, FillRule::EvenOdd, color, false);
                if on {
                    self.fill_path(&ring(3.0 * unit), FillRule::EvenOdd, accent, false);
                }
            }
        }
    }

    fn paint_image(&mut self, frag: &BoxFragment) {
        if let Some(bitmap) = self.scene.canvases.get(&frag.node) {
            self.paint_bitmap(frag, bitmap);
            return;
        }
        let Some(media) = self.scene.images.get(&frag.node) else {
            return;
        };
        let media = Rc::clone(media);
        let content = Self::box_area(frag, BoxArea::Content);
        let snapped = snap(content);
        let area = as_f32(snapped);
        let room = (area.2 - area.0, area.3 - area.1);
        let (width, height) = media.size();
        if width <= 0.0 || height <= 0.0 || room.0 <= 0.0 || room.1 <= 0.0 {
            return;
        }
        let style = &frag.style;
        let contain = (room.0 / width).min(room.1 / height);
        let scale = match style.object_fit {
            ObjectFit::Fill => None,
            ObjectFit::Contain => Some(contain),
            ObjectFit::Cover => Some((room.0 / width).max(room.1 / height)),
            ObjectFit::None => Some(1.0),
            ObjectFit::ScaleDown => Some(contain.min(1.0)),
        };
        let shown = scale.map_or(room, |scale| (width * scale, height * scale));
        let at = |position: LengthPct, room: f32, size: f32| {
            position.px + position.pct / 100.0 * (room - size)
        };
        let x = area.0 + at(style.object_position.0, room.0, shown.0);
        let y = area.1 + at(style.object_position.1, room.1, shown.1);
        let saved = self.push_clip(snapped, [(0.0, 0.0); 4]);
        self.draw_picture((x, y, x + shown.0, y + shown.1), &|w, h| media.at(w, h));
        self.clip = saved;
    }

    /// The part of a box a background is placed in or covers.
    fn box_area(frag: &BoxFragment, area: BoxArea) -> LRect {
        let (mut x, mut y, mut w, mut h) = (frag.rect.x, frag.rect.y, frag.rect.w, frag.rect.h);
        let mut inset = |sides: &super::layout::Sides| {
            x += sides.left;
            y += sides.top;
            w -= sides.horizontal();
            h -= sides.vertical();
        };
        if area != BoxArea::Border {
            inset(&frag.border);
        }
        if area == BoxArea::Content {
            inset(&frag.padding);
        }
        LRect { x, y, w, h }
    }

    /// Paints the images behind a box, the last one first.
    fn paint_background_images(
        &mut self,
        frag: &BoxFragment,
        outer: (i32, i32, i32, i32),
        radii: [(f32, f32); 4],
    ) {
        let style = Rc::clone(&frag.style);
        for (index, image) in style.background_image.iter().enumerate().rev() {
            let clip = cycled(&style.background_clip, index, BoxArea::Border);
            if *image == CssImage::None || clip == BoxArea::Text {
                continue;
            }
            let (rect, corners) = match clip {
                BoxArea::Border => (outer, radii),
                _ => {
                    let rect = snap(Self::box_area(frag, clip));
                    let by = |value: i32| value as f32;
                    let corners = Self::inner_radii(
                        radii,
                        by(rect.1 - outer.1),
                        by(outer.2 - rect.2),
                        by(outer.3 - rect.3),
                        by(rect.0 - outer.0),
                    );
                    (rect, corners)
                }
            };
            let size = cycled(&style.background_size, index, ImageSize::Exact(None, None));
            let gradient = !matches!(image, CssImage::Url(_));
            if gradient && size == ImageSize::Exact(None, None) {
                self.paint_gradient(image, rect, corners, &style);
                continue;
            }
            let layer = Layer {
                image,
                size,
                position: (
                    cycled(&style.background_x, index, LengthPct::ZERO),
                    cycled(&style.background_y, index, LengthPct::ZERO),
                ),
                repeat: cycled(
                    &style.background_repeat,
                    index,
                    (Repeat::Repeat, Repeat::Repeat),
                ),
                area: Self::box_area(
                    frag,
                    cycled(&style.background_origin, index, BoxArea::Padding),
                ),
            };
            let saved = self.push_clip(rect, corners);
            self.paint_layer(&layer, rect, &style);
            self.clip = saved;
        }
    }

    /// Clips what follows to the opaque parts of a box's masks.
    fn push_mask(&mut self, frag: &BoxFragment) {
        let style = Rc::clone(&frag.style);
        let outer = snap(frag.rect);
        let _ = self.push_clip(outer, [(0.0, 0.0); 4]);
        let bounds = self.bounds();
        let (width, height) = (
            (bounds.2 - bounds.0).max(0) as usize,
            (bounds.3 - bounds.1).max(0) as usize,
        );
        let layer = Canvas::new(self.canvas.width, self.canvas.height);
        let below = std::mem::replace(&mut self.canvas, layer);
        let masks = std::mem::take(&mut self.clip.masks);
        for (index, image) in style.mask_image.iter().enumerate().rev() {
            if *image == CssImage::None {
                continue;
            }
            let layer = Layer {
                image,
                size: cycled(&style.mask_size, index, ImageSize::Exact(None, None)),
                position: cycled(
                    &style.mask_position,
                    index,
                    (LengthPct::ZERO, LengthPct::ZERO),
                ),
                repeat: cycled(&style.mask_repeat, index, (Repeat::Repeat, Repeat::Repeat)),
                area: frag.rect,
            };
            self.paint_layer(&layer, outer, &style);
        }
        let drawn = std::mem::replace(&mut self.canvas, below);
        self.clip.masks = masks;
        let mut data = Vec::with_capacity(width * height);
        for y in bounds.1..bounds.1 + height as i32 {
            for x in bounds.0..bounds.0 + width as i32 {
                data.push(drawn.pixel(x as usize, y as usize).a);
            }
        }
        self.clip.masks.push(Rc::new(Mask {
            x: bounds.0,
            y: bounds.1,
            width,
            height,
            data,
        }));
    }

    /// Draws an image over and over, as a background or mask layer asks for.
    fn paint_layer(
        &mut self,
        layer: &Layer<'_>,
        clip: (i32, i32, i32, i32),
        style: &ComputedStyle,
    ) {
        const MAX_TILES: usize = 100_000;
        let media = match layer.image {
            CssImage::Url(address) => match self.scene.pictures.get(address) {
                Some(Some(media)) => Some(Rc::clone(media)),
                _ => return,
            },
            _ => None,
        };
        let area = as_f32(snap(layer.area));
        let room = (area.2 - area.0, area.3 - area.1);
        let natural = media.as_ref().map_or((None, None, None), |m| m.natural());
        let Some(mut tile) = layer_size(layer.size, natural, room) else {
            return;
        };
        let axis = |repeat: Repeat, room: f32, tile: &mut f32, at: LengthPct| -> (f32, f32) {
            if repeat == Repeat::Round && *tile > 0.0 {
                *tile = room / (room / *tile).round().max(1.0);
            }
            let start = at.px + at.pct / 100.0 * (room - *tile);
            let fits = (room / *tile).floor();
            match repeat {
                Repeat::Space if fits >= 2.0 => (0.0, (room - *tile * fits) / (fits - 1.0)),
                _ => (start, 0.0),
            }
        };
        let (start_x, gap_x) = axis(layer.repeat.0, room.0, &mut tile.0, layer.position.0);
        let (start_y, gap_y) = axis(layer.repeat.1, room.1, &mut tile.1, layer.position.1);
        if tile.0 <= 0.0 || tile.1 <= 0.0 {
            return;
        }
        // The tiles that can be seen, as far as that is easy to tell.
        let visible = match self.transform.pixel_steps() {
            Some(steps) => {
                let bounds = self.bounds();
                let back = |value: i32, offset: i32| (value - offset) as f32 / steps.scale as f32;
                (
                    back(bounds.0, steps.dx).max(clip.0 as f32),
                    back(bounds.1, steps.dy).max(clip.1 as f32),
                    back(bounds.2, steps.dx).min(clip.2 as f32),
                    back(bounds.3, steps.dy).min(clip.3 as f32),
                )
            }
            None => as_f32(clip),
        };
        let range = |repeat: Repeat, from: f32, step: f32, low: f32, high: f32| match repeat {
            Repeat::Once => (0, 0),
            _ => (
                ((low - from) / step).floor() as i64,
                ((high - from) / step).ceil() as i64 - 1,
            ),
        };
        let (left, top) = (area.0 + start_x, area.1 + start_y);
        let (step_x, step_y) = (tile.0 + gap_x, tile.1 + gap_y);
        let columns = range(layer.repeat.0, left, step_x, visible.0, visible.2);
        let rows = range(layer.repeat.1, top, step_y, visible.1, visible.3);
        let mut left_over = MAX_TILES;
        let mut drawn: Vec<((u32, u32), Rc<Image>)> = Vec::new();
        for row in rows.0..=rows.1 {
            for column in columns.0..=columns.1 {
                left_over -= 1;
                if left_over == 0 {
                    return;
                }
                let x = left + column as f32 * step_x;
                let y = top + row as f32 * step_y;
                let rect = (x, y, x + tile.0, y + tile.1);
                match &media {
                    Some(media) => self.draw_picture(rect, &|w, h| media.at(w, h)),
                    None => {
                        let found = std::mem::take(&mut drawn);
                        let cache = RefCell::new(found);
                        let image = layer.image;
                        // A gradient is drawn once for each size it is needed in.
                        let size = self.device_size(rect);
                        if !cache.borrow().iter().any(|(known, _)| *known == size) {
                            let tile = self.gradient_tile(image, size, style);
                            cache.borrow_mut().push((size, Rc::new(tile)));
                        }
                        let get = |w: u32, h: u32| {
                            let known = cache.borrow();
                            let found = known.iter().find(|(size, _)| *size == (w, h));
                            found.or(known.first()).map_or_else(
                                || Rc::new(Image::new(1, 1, [0; 4])),
                                |(_, tile)| Rc::clone(tile),
                            )
                        };
                        self.draw_picture(rect, &get);
                        drawn = cache.into_inner();
                    }
                }
            }
        }
    }

    fn gradient_tile(
        &mut self,
        image: &CssImage,
        (width, height): (u32, u32),
        style: &ComputedStyle,
    ) -> Image {
        let canvas = Canvas::new(width as usize, height as usize);
        let canvas = std::mem::replace(&mut self.canvas, canvas);
        let rect = (0, 0, width as i32, height as i32);
        let whole = Clip {
            rect,
            masks: Vec::new(),
        };
        let clip = std::mem::replace(&mut self.clip, whole);
        let transform = std::mem::replace(&mut self.transform, Transform::translate(0.0, 0.0));
        self.paint_gradient(image, rect, [(0.0, 0.0); 4], style);
        self.transform = transform;
        self.clip = clip;
        let drawn = std::mem::replace(&mut self.canvas, canvas);
        Image::from_rgba(width, height, straight(&drawn.data))
    }

    /// How many pixels a box given as left, top, right and bottom takes up.
    fn device_size(&self, rect: (f32, f32, f32, f32)) -> (u32, u32) {
        match self.transform.pixel_steps() {
            Some(steps) => {
                let (x0, y0, x1, y1) = device_rect(&steps, rect);
                ((x1 - x0).max(1) as u32, (y1 - y0).max(1) as u32)
            }
            None => {
                let scale = self.transform.mean_scale();
                let side = |length: f32| ((length * scale).round().max(1.0)) as u32;
                (side(rect.2 - rect.0), side(rect.3 - rect.1))
            }
        }
    }

    /// Draws a picture into a box given as left, top, right and bottom. `get` makes it in a size.
    fn draw_picture(&mut self, rect: (f32, f32, f32, f32), get: &dyn Fn(u32, u32) -> Rc<Image>) {
        let bounds = self.bounds();
        if let Some(steps) = self.transform.pixel_steps() {
            let target = device_rect(&steps, rect);
            let (x0, y0) = (target.0.max(bounds.0), target.1.max(bounds.1));
            let (x1, y1) = (target.2.min(bounds.2), target.3.min(bounds.3));
            if x0 >= x1 || y0 >= y1 {
                return;
            }
            let image = get((target.2 - target.0) as u32, (target.3 - target.1) as u32);
            let width = image.width() as usize;
            self.canvas.touch((x0, y0, x1, y1));
            for y in y0..y1 {
                let row = (y - target.1) as usize * width;
                for x in x0..x1 {
                    let at = (row + (x - target.0) as usize) * 4;
                    let Some(&[r, g, b, a]) = image.data().get(at..at + 4) else {
                        continue;
                    };
                    if a > 0 {
                        let color = Premul::from_rgba(Rgba::from_u8(r, g, b, a));
                        let coverage = self.clip_coverage(x, y);
                        self.canvas
                            .blend(x as usize, y as usize, color.scaled(coverage));
                    }
                }
            }
            return;
        }
        let (width, height) = self.device_size(rect);
        let image = get(width, height);
        let (width, height) = (image.width() as f32, image.height() as f32);
        let place = self
            .transform
            .then_inner(&Transform::translate(rect.0, rect.1))
            .then_inner(&Transform::scale(
                (rect.2 - rect.0) / width,
                (rect.3 - rect.1) / height,
            ));
        let Some(back) = super::canvas::inverse(&place) else {
            return;
        };
        let outline = Path::rect(0.0, 0.0, width, height).transformed(&place);
        let mask = fill(&outline, FillRule::NonZero, bounds);
        self.canvas.touch((
            mask.x,
            mask.y,
            mask.x + mask.width as i32,
            mask.y + mask.height as i32,
        ));
        for y in mask.y..mask.y + mask.height as i32 {
            for x in mask.x..mask.x + mask.width as i32 {
                let coverage = mask.get(x, y) * self.clip_coverage(x, y);
                if coverage <= 0.0 {
                    continue;
                }
                let (u, v) = back.apply(x as f32 + 0.5, y as f32 + 0.5);
                let color = smooth(&image, u, v);
                if color.a > 0.0 {
                    self.canvas
                        .blend(x as usize, y as usize, color.scaled(coverage));
                }
            }
        }
    }

    fn glyph_mask(&self, font: usize, glyph: u16, size: f32, phase: u8, plain: bool) -> Rc<Mask> {
        let key = (font, glyph, size.to_bits(), phase | u8::from(plain) << 2);
        let glyphs = &self.scene.cache.glyphs;
        if let Some(found) = glyphs.borrow().get(&key) {
            return Rc::clone(found);
        }
        let path = self.glyph_path(font, glyph, size, (f32::from(phase) / 4.0, 0.0), plain);
        let mask = Rc::new(fill_glyph(&path));
        let mut glyphs = glyphs.borrow_mut();
        if glyphs.len() >= MAX_GLYPHS {
            glyphs.clear();
        }
        glyphs.insert(key, Rc::clone(&mask));
        mask
    }

    fn glyph_path(
        &self,
        font: usize,
        glyph: u16,
        size: f32,
        (x, y): (f32, f32),
        plain: bool,
    ) -> Path {
        let mut path = Path::new();
        for command in self.scene.fonts.glyph_path(font, glyph, size, plain) {
            match command {
                PathCommand::MoveTo(px, py) => path.move_to(x + px, y - py),
                PathCommand::LineTo(px, py) => path.line_to(x + px, y - py),
                PathCommand::QuadTo(cx, cy, px, py) => {
                    path.quad_to(x + cx, y - cy, x + px, y - py);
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
        let scale = self.transform.whole_scale();
        if let Some(scale) = scale {
            let (tx, ty) = (self.transform.m[4], self.transform.m[5]);
            let size = text.shaped.size * scale;
            let line_y = (baseline * scale + ty).round() as i32;
            // No glyph reaches further than this from its baseline.
            let reach = (size * 4.0) as i32 + 1;
            let visible = line_y + reach >= self.clip.rect.1 && line_y - reach <= self.clip.rect.3;
            for glyph in glyphs.iter().filter(|_| visible) {
                // Glyphs sit on a quarter-pixel grid horizontally and whole pixels vertically.
                let x = (origin_x + glyph.x) * scale + tx;
                let quarter = (x * 4.0 + 0.5).floor();
                let (whole, phase) = (
                    (quarter / 4.0).floor() as i32,
                    (quarter as i64).rem_euclid(4) as u8,
                );
                let mask = self.glyph_mask(
                    glyph.font,
                    glyph.id,
                    size,
                    phase,
                    style.font_smoothing_antialiased,
                );
                let raised = (glyph.y * scale).round() as i32;
                self.fill_mask_at(&mask, whole, line_y - raised, color);
            }
        } else {
            for glyph in glyphs {
                let path = self.glyph_path(
                    glyph.font,
                    glyph.id,
                    text.shaped.size,
                    (origin_x + glyph.x, baseline - glyph.y),
                    style.font_smoothing_antialiased,
                );
                self.fill_path(&path, FillRule::NonZero, style.color, false);
            }
        }
        for decoration in style.decorations.iter() {
            self.paint_decoration(text, decoration);
        }
    }

    fn paint_decoration(&mut self, text: &TextFragment, decoration: &Decoration) {
        let baseline = px(text.baseline);
        let thickness = decoration.thickness;
        let (left, right) = (px(text.x), px(text.x) + px(text.width));
        let height = thickness.floor().max(1.0);
        let lines = decoration.lines;
        let double = decoration.style == DecorationStyle::Double;
        if lines.underline {
            let gap = match decoration.offset {
                Some(offset) => offset.round(),
                None => (thickness / 2.0).ceil().max(1.0),
            };
            let top = baseline + gap;
            let reach = if double { 2.0 * height + 1.0 } else { height };
            let mut holes = Vec::new();
            if text.style.skip_ink {
                holes = self.ink_in_band(text, top, reach);
                for hole in &mut holes {
                    let spread = thickness.min(13.0);
                    *hole = (hole.0 - spread, hole.1 + spread);
                }
            }
            self.paint_line((left, right, top, height), decoration, &holes);
            if double {
                let second = top + height + 1.0;
                self.paint_line((left, right, second, height), decoration, &holes);
            }
        }
        let ascent = self.scene.fonts.metrics(&text.style).ascent;
        if lines.overline {
            let top = baseline - ascent;
            self.paint_line((left, right, top, height), decoration, &[]);
        }
        if lines.line_through {
            let top = baseline - ascent + 2.0 * ascent / 3.0 - (thickness / 2.0).floor();
            self.paint_line((left, right, top, height), decoration, &[]);
        }
    }

    fn paint_line(
        &mut self,
        (left, right, top, height): (f32, f32, f32, f32),
        decoration: &Decoration,
        holes: &[(f32, f32)],
    ) {
        let top = (top + 0.5).floor();
        let mut start = left;
        let mut ends: Vec<(f32, f32)> = Vec::new();
        for &(from, to) in holes {
            if from > start {
                ends.push((start, from.min(right)));
            }
            start = start.max(to);
        }
        ends.push((start, right));
        for (from, to) in ends {
            let (mut at, step, length) = match decoration.style {
                DecorationStyle::Dotted => (from, 2.0 * height, height),
                DecorationStyle::Dashed => (from, 5.0 * height, 3.0 * height),
                _ => (from, f32::INFINITY, f32::INFINITY),
            };
            while at < to {
                let end = (at + length).min(to);
                let mut path = Path::new();
                path.move_to(at, top);
                path.line_to(end, top);
                path.line_to(end, top + height);
                path.line_to(at, top + height);
                path.close();
                self.fill_path(&path, FillRule::NonZero, decoration.color, false);
                at += step;
            }
        }
    }

    /// Where a run's glyphs cross a band below the baseline, from left to right.
    fn ink_in_band(&self, text: &TextFragment, top: f32, height: f32) -> Vec<(f32, f32)> {
        let glyphs = &text.shaped.glyphs[text.glyphs.0..text.glyphs.1];
        let Some(first) = glyphs.first() else {
            return Vec::new();
        };
        let origin = px(text.x) - first.x;
        let baseline = px(text.baseline);
        // Glyph outlines have their vertical axis pointing up.
        let (low, high) = (baseline - top - height, baseline - top);
        let mut out = Vec::new();
        for glyph in glyphs {
            let outline = self
                .scene
                .fonts
                .outline_at(glyph.font, glyph.id, text.shaped.size);
            let mut range = (f32::INFINITY, f32::NEG_INFINITY);
            let mut segment = |(x0, y0): (f32, f32), (x1, y1): (f32, f32)| {
                if y0.max(y1) < low || y0.min(y1) > high {
                    return;
                }
                let at = |y: f32| match y1 == y0 {
                    true => x0,
                    false => x0 + (x1 - x0) * (y - y0) / (y1 - y0),
                };
                for x in [
                    at(y0.clamp(low, high)),
                    at(y1.clamp(low, high)),
                    if (y1 - y0).abs() < 1e-6 {
                        x1
                    } else {
                        at(y0.clamp(low, high))
                    },
                ] {
                    range = (range.0.min(x), range.1.max(x));
                }
            };
            let (mut from, mut start) = ((0.0, 0.0), (0.0, 0.0));
            for command in outline {
                match command {
                    PathCommand::MoveTo(x, y) => (from, start) = ((x, y), (x, y)),
                    PathCommand::LineTo(x, y) => {
                        segment(from, (x, y));
                        from = (x, y);
                    }
                    PathCommand::QuadTo(cx, cy, x, y) => {
                        const STEPS: usize = 8;
                        let begin = from;
                        for step in 1..=STEPS {
                            let t = step as f32 / STEPS as f32;
                            let u = 1.0 - t;
                            let mix =
                                |a: f32, b: f32, c: f32| u * u * a + 2.0 * u * t * b + t * t * c;
                            let point = (mix(begin.0, cx, x), mix(begin.1, cy, y));
                            segment(from, point);
                            from = point;
                        }
                    }
                    PathCommand::Close => {
                        segment(from, start);
                        from = start;
                    }
                }
            }
            if range.0 <= range.1 {
                out.push((origin + glyph.x + range.0, origin + glyph.x + range.1));
            }
        }
        out.sort_by(|a, b| a.0.total_cmp(&b.0));
        out
    }
}

/// One image of a background or mask, and how it fills its box.
struct Layer<'a> {
    image: &'a CssImage,
    size: ImageSize,
    position: (LengthPct, LengthPct),
    repeat: (Repeat, Repeat),
    area: LRect,
}

/// What a list gives the layer at `index`; shorter lists start over.
fn cycled<T: Copy>(list: &[T], index: usize, default: T) -> T {
    match list.len() {
        0 => default,
        length => list[index % length],
    }
}

/// The size an image is drawn in, or `None` if there is nothing to draw.
fn layer_size(size: ImageSize, natural: NaturalSize, room: (f32, f32)) -> Option<(f32, f32)> {
    let ratio = natural.2;
    let fit = |cover: bool| match ratio {
        None => room,
        Some(ratio) => {
            let wide = (room.0, room.0 / ratio);
            let tall = (room.1 * ratio, room.1);
            if (wide.1 >= room.1) == cover {
                wide
            } else {
                tall
            }
        }
    };
    let (width, height) = match size {
        ImageSize::Contain => fit(false),
        ImageSize::Cover => fit(true),
        ImageSize::Exact(width, height) => {
            let width = width.map(|length| length.resolve(room.0));
            let height = height.map(|length| length.resolve(room.1));
            match (width, height, ratio) {
                (Some(width), Some(height), _) => (width, height),
                (Some(width), None, Some(ratio)) => (width, width / ratio),
                (None, Some(height), Some(ratio)) => (height * ratio, height),
                (Some(width), None, None) => (width, natural.1.unwrap_or(room.1)),
                (None, Some(height), None) => (natural.0.unwrap_or(room.0), height),
                (None, None, _) => match natural {
                    (Some(width), Some(height), _) => (width, height),
                    (Some(width), None, Some(ratio)) => (width, width / ratio),
                    (None, Some(height), Some(ratio)) => (height * ratio, height),
                    (None, None, Some(_)) => fit(false),
                    (width, height, None) => (width.unwrap_or(room.0), height.unwrap_or(room.1)),
                },
            }
        }
    };
    (width > 0.0 && height > 0.0).then_some((width, height))
}

fn device_rect(
    steps: &super::raster::PixelSteps,
    rect: (f32, f32, f32, f32),
) -> (i32, i32, i32, i32) {
    let map = |value: f32, offset: i32| (value * steps.scale as f32).round() as i32 + offset;
    let (x0, y0) = (map(rect.0, steps.dx), map(rect.1, steps.dy));
    (
        x0,
        y0,
        map(rect.2, steps.dx).max(x0 + 1),
        map(rect.3, steps.dy).max(y0 + 1),
    )
}

/// Undoes the multiplication of colours by their opacity.
fn straight(data: &[u8]) -> Vec<u8> {
    data.chunks_exact(4)
        .flat_map(|pixel| {
            let alpha = u32::from(pixel[3]);
            let part = |value: u8| match alpha {
                0 | 255 => value,
                _ => ((u32::from(value) * 255 + alpha / 2) / alpha).min(255) as u8,
            };
            [part(pixel[0]), part(pixel[1]), part(pixel[2]), pixel[3]]
        })
        .collect()
}

/// The colour between the pixels of an image around a point.
fn smooth(image: &Image, u: f32, v: f32) -> Premul {
    let (x, y) = (u - 0.5, v - 0.5);
    let (a, b) = (x - x.floor(), y - y.floor());
    let mut sum = Premul {
        r: 0.0,
        g: 0.0,
        b: 0.0,
        a: 0.0,
    };
    for (dx, dy, weight) in [
        (0, 0, (1.0 - a) * (1.0 - b)),
        (1, 0, a * (1.0 - b)),
        (0, 1, (1.0 - a) * b),
        (1, 1, a * b),
    ] {
        let place = |value: f32, size: u32| (value.max(0.0) as u32).min(size.saturating_sub(1));
        let at = (
            place(x.floor() + dx as f32, image.width()),
            place(y.floor() + dy as f32, image.height()),
        );
        if let Some([r, g, b, a]) = image.pixel(at.0, at.1) {
            let color = Premul::from_rgba(Rgba::from_u8(r, g, b, a)).scaled(weight);
            sum.r += color.r;
            sum.g += color.g;
            sum.b += color.b;
            sum.a += color.a;
        }
    }
    sum
}

/// The coverage of a shape blurred by a Gaussian, with a hole left clear.
pub(crate) fn blurred_mask(
    device: &Path,
    sigma: f32,
    hole: Option<&Path>,
    bounds: (i32, i32, i32, i32),
) -> Mask {
    let margin = (sigma * 3.0).ceil() as i32 + 1;
    let grown = (
        bounds.0 - margin,
        bounds.1 - margin,
        bounds.2 + margin,
        bounds.3 + margin,
    );
    let sharp = fill(device, FillRule::EvenOdd, grown);
    if sharp.width == 0 {
        return Mask::default();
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
    if let Some(cut) = hole {
        let inside = fill(
            cut,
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
    mask
}
