//! What scripts draw on `canvas` elements: shapes, text and pictures on a bitmap.

use std::rc::Rc;

use super::paint::blurred_mask;
use super::raster::{Canvas, FillRule, Mask, Path, Segment, Transform, fill_sampled};
use crate::image::Image;

/// The most pixels one bitmap may have.
const MAX_PIXELS: usize = 64 * 1024 * 1024;

/// A colour with straight alpha, each part from 0 to 1.
pub type Color = [f32; 4];

/// What a shape is filled with.
#[derive(Debug, Clone)]
pub enum Paint {
    /// One colour.
    Solid(Color),
    /// Colours along a line between two points.
    Linear([f32; 4], Vec<(f32, Color)>, Transform),
    /// Colours between two circles, each a centre and a radius.
    Radial([f32; 6], Vec<(f32, Color)>, Transform),
    /// Colours around a point, from an angle.
    Conic([f32; 3], Vec<(f32, Color)>, Transform),
    /// A picture, repeated across or down as the flags say.
    Pattern(Rc<Picture>, (bool, bool), Transform),
}

/// Pixels to draw from, with premultiplied alpha.
#[derive(Debug, Clone, PartialEq)]
pub struct Picture {
    /// The width.
    pub width: usize,
    /// The height.
    pub height: usize,
    /// Premultiplied RGBA bytes.
    pub data: Vec<u8>,
}

/// How drawing combines with what is there.
#[derive(Debug, Clone)]
pub struct State {
    /// The opacity of everything drawn.
    pub alpha: f32,
    /// The name of the compositing operation.
    pub operation: Operation,
    /// The clip, as a number [`Bitmap::add_clip`] gave out, or 0 for none.
    pub clip: usize,
    /// The shadow's colour, blur and offset.
    pub shadow: (Color, f32, f32, f32),
    /// Whether pictures are smoothed when they are scaled.
    pub smooth: bool,
}

impl Default for State {
    fn default() -> Self {
        Self {
            alpha: 1.0,
            operation: Operation::SourceOver,
            clip: 0,
            shadow: ([0.0; 4], 0.0, 0.0, 0.0),
            smooth: true,
        }
    }
}

/// A compositing operation.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Operation {
    /// Draws over what is there.
    SourceOver,
    /// The other ways two pictures can overlap: the share of the new one and of the old one
    /// that is kept, each a function of the other's coverage.
    Overlap(Share, Share),
    /// Adds the two up.
    Lighter,
    /// Mixes the colours, then draws over.
    Blend(Blend),
}

/// How much of one picture is kept where the other covers it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Share {
    /// None.
    Zero,
    /// All of it.
    One,
    /// As much as the other covers.
    Covered,
    /// As much as the other leaves uncovered.
    Uncovered,
}

/// A way to mix two colours.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[allow(missing_docs)]
pub enum Blend {
    Multiply,
    Screen,
    Overlay,
    Darken,
    Lighten,
    ColorDodge,
    ColorBurn,
    HardLight,
    SoftLight,
    Difference,
    Exclusion,
}

impl Operation {
    /// The operation with the given name in `globalCompositeOperation`.
    pub fn parse(name: &str) -> Option<Self> {
        use Share::{Covered, One, Uncovered, Zero};
        Some(match name {
            "source-over" => Self::SourceOver,
            "source-in" => Self::Overlap(Covered, Zero),
            "source-out" => Self::Overlap(Uncovered, Zero),
            "source-atop" => Self::Overlap(Covered, Uncovered),
            "destination-over" => Self::Overlap(Uncovered, One),
            "destination-in" => Self::Overlap(Zero, Covered),
            "destination-out" => Self::Overlap(Zero, Uncovered),
            "destination-atop" => Self::Overlap(Uncovered, Covered),
            "xor" => Self::Overlap(Uncovered, Uncovered),
            "copy" => Self::Overlap(One, Zero),
            "lighter" => Self::Lighter,
            "multiply" => Self::Blend(Blend::Multiply),
            "screen" => Self::Blend(Blend::Screen),
            "overlay" => Self::Blend(Blend::Overlay),
            "darken" => Self::Blend(Blend::Darken),
            "lighten" => Self::Blend(Blend::Lighten),
            "color-dodge" => Self::Blend(Blend::ColorDodge),
            "color-burn" => Self::Blend(Blend::ColorBurn),
            "hard-light" => Self::Blend(Blend::HardLight),
            "soft-light" => Self::Blend(Blend::SoftLight),
            "difference" => Self::Blend(Blend::Difference),
            "exclusion" => Self::Blend(Blend::Exclusion),
            _ => return None,
        })
    }

    /// Whether what lies outside a shape changes too.
    fn reaches_outside(self) -> bool {
        matches!(self, Self::Overlap(_, Share::Zero | Share::Covered))
    }

    /// Combines premultiplied colours.
    fn apply(self, source: Color, below: Color) -> Color {
        let (sa, da) = (source[3], below[3]);
        let share = |share: Share, other: f32| match share {
            Share::Zero => 0.0,
            Share::One => 1.0,
            Share::Covered => other,
            Share::Uncovered => 1.0 - other,
        };
        match self {
            Self::SourceOver => std::array::from_fn(|i| source[i] + below[i] * (1.0 - sa)),
            Self::Overlap(own, kept) => {
                let (own, kept) = (share(own, da), share(kept, sa));
                std::array::from_fn(|i| source[i] * own + below[i] * kept)
            }
            Self::Lighter => std::array::from_fn(|i| (source[i] + below[i]).min(1.0)),
            Self::Blend(blend) => {
                let mut out = [0.0; 4];
                out[3] = sa + da * (1.0 - sa);
                for i in 0..3 {
                    let straight = |value: f32, alpha: f32| {
                        if alpha > 0.0 {
                            (value / alpha).min(1.0)
                        } else {
                            0.0
                        }
                    };
                    let mixed = blend.mix(straight(source[i], sa), straight(below[i], da));
                    out[i] = source[i] * (1.0 - da) + below[i] * (1.0 - sa) + sa * da * mixed;
                }
                out
            }
        }
    }
}

impl Blend {
    fn mix(self, s: f32, b: f32) -> f32 {
        let hard = |s: f32, b: f32| {
            if s <= 0.5 {
                2.0 * s * b
            } else {
                1.0 - 2.0 * (1.0 - s) * (1.0 - b)
            }
        };
        match self {
            Self::Multiply => s * b,
            Self::Screen => s + b - s * b,
            Self::Overlay => hard(b, s),
            Self::HardLight => hard(s, b),
            Self::Darken => s.min(b),
            Self::Lighten => s.max(b),
            Self::ColorDodge if b <= 0.0 => 0.0,
            Self::ColorDodge if s >= 1.0 => 1.0,
            Self::ColorDodge => (b / (1.0 - s)).min(1.0),
            Self::ColorBurn if b >= 1.0 => 1.0,
            Self::ColorBurn if s <= 0.0 => 0.0,
            Self::ColorBurn => 1.0 - ((1.0 - b) / s).min(1.0),
            Self::SoftLight if s <= 0.5 => b - (1.0 - 2.0 * s) * b * (1.0 - b),
            Self::SoftLight => {
                let d = if b <= 0.25 {
                    ((16.0 * b - 12.0) * b + 4.0) * b
                } else {
                    b.sqrt()
                };
                b + (2.0 * s - 1.0) * (d - b)
            }
            Self::Difference => (s - b).abs(),
            Self::Exclusion => s + b - 2.0 * s * b,
        }
    }
}

fn premultiply([r, g, b, a]: Color) -> Color {
    [r * a, g * a, b * a, a]
}

/// The transform that undoes another, if there is one.
pub fn inverse(transform: &Transform) -> Option<Transform> {
    let [a, b, c, d, e, f] = transform.m;
    let det = a * d - b * c;
    (det.abs() > 1e-12 && det.is_finite()).then(|| Transform {
        m: [
            d / det,
            -b / det,
            -c / det,
            a / det,
            (c * f - d * e) / det,
            (b * e - a * f) / det,
        ],
    })
}

fn color_along(stops: &[(f32, Color)], t: f32) -> Color {
    let (Some(first), Some(last)) = (stops.first(), stops.last()) else {
        return [0.0; 4];
    };
    if t < first.0 {
        return premultiply(first.1);
    }
    for pair in stops.windows(2) {
        let ((from, a), (to, b)) = (pair[0], pair[1]);
        if t < to {
            let k = if to > from {
                (t - from) / (to - from)
            } else {
                1.0
            };
            return premultiply(std::array::from_fn(|i| a[i] + (b[i] - a[i]) * k));
        }
    }
    premultiply(last.1)
}

/// A paint that is ready to be asked for colours at device positions.
pub(crate) struct Brush<'a> {
    paint: &'a Paint,
    inverse: Option<Transform>,
    smooth: bool,
}

impl<'a> Brush<'a> {
    pub(crate) fn new(paint: &'a Paint, smooth: bool) -> Self {
        let inverse = match paint {
            Paint::Solid(_) => None,
            Paint::Linear(_, _, transform)
            | Paint::Radial(_, _, transform)
            | Paint::Conic(_, _, transform)
            | Paint::Pattern(_, _, transform) => inverse(transform),
        };
        Self {
            paint,
            inverse,
            smooth,
        }
    }

    /// The premultiplied colour at a point.
    pub(crate) fn at(&self, x: f32, y: f32) -> Color {
        let point = |transform: &Option<Transform>| transform.map(|t| t.apply(x, y));
        match self.paint {
            Paint::Solid(color) => premultiply(*color),
            Paint::Linear([x0, y0, x1, y1], stops, _) => {
                let Some((px, py)) = point(&self.inverse) else {
                    return [0.0; 4];
                };
                let (dx, dy) = (x1 - x0, y1 - y0);
                let length = dx * dx + dy * dy;
                if length <= 0.0 {
                    return [0.0; 4];
                }
                color_along(stops, ((px - x0) * dx + (py - y0) * dy) / length)
            }
            Paint::Radial([x0, y0, r0, x1, y1, r1], stops, _) => {
                let Some((px, py)) = point(&self.inverse) else {
                    return [0.0; 4];
                };
                // The largest circle between the two, or beyond them, that passes through the point.
                let (dx, dy, dr) = (x1 - x0, y1 - y0, r1 - r0);
                let (qx, qy) = (px - x0, py - y0);
                let a = dx * dx + dy * dy - dr * dr;
                let b = qx * dx + qy * dy + r0 * dr;
                let c = qx * qx + qy * qy - r0 * r0;
                let valid = |t: f32| (r0 + t * dr >= 0.0).then_some(t);
                let t = if a.abs() < 1e-9 {
                    (b.abs() > 1e-9).then(|| c / (2.0 * b)).and_then(valid)
                } else {
                    let root = b * b - a * c;
                    if root < 0.0 {
                        None
                    } else {
                        let root = root.sqrt();
                        let (one, two) = ((b + root) / a, (b - root) / a);
                        valid(one.max(two)).or_else(|| valid(one.min(two)))
                    }
                };
                t.map_or([0.0; 4], |t| color_along(stops, t))
            }
            Paint::Conic([angle, cx, cy], stops, _) => {
                let Some((px, py)) = point(&self.inverse) else {
                    return [0.0; 4];
                };
                let turn = std::f32::consts::TAU;
                let at = ((py - cy).atan2(px - cx) - angle).rem_euclid(turn) / turn;
                color_along(stops, at)
            }
            Paint::Pattern(picture, (across, down), _) => {
                let Some((px, py)) = point(&self.inverse) else {
                    return [0.0; 4];
                };
                let outside = |at: f32, size: usize, repeats: bool| {
                    !repeats && (at < 0.0 || at >= size as f32)
                };
                if outside(px, picture.width, *across) || outside(py, picture.height, *down) {
                    return [0.0; 4];
                }
                picture.sample(px, py, self.smooth, (*across, *down))
            }
        }
    }
}

impl Picture {
    /// The pixels of a decoded image.
    pub fn from_image(image: &Image) -> Self {
        let data = image
            .data()
            .chunks_exact(4)
            .flat_map(|p| {
                let alpha = u32::from(p[3]);
                let part = |value: u8| ((u32::from(value) * alpha + 127) / 255) as u8;
                [part(p[0]), part(p[1]), part(p[2]), p[3]]
            })
            .collect();
        Self {
            width: image.width() as usize,
            height: image.height() as usize,
            data,
        }
    }

    /// The premultiplied colour at a position, which wraps around where the flags say so.
    pub fn sample(&self, x: f32, y: f32, smooth: bool, wrap: (bool, bool)) -> Color {
        if self.width == 0 || self.height == 0 || !x.is_finite() || !y.is_finite() {
            return [0.0; 4];
        }
        let texel = |x: i64, y: i64| -> Color {
            let index = |at: i64, size: usize, wrap: bool| {
                if wrap {
                    at.rem_euclid(size as i64) as usize
                } else {
                    at.clamp(0, size as i64 - 1) as usize
                }
            };
            let (x, y) = (index(x, self.width, wrap.0), index(y, self.height, wrap.1));
            let offset = (y * self.width + x) * 4;
            std::array::from_fn(|i| f32::from(self.data[offset + i]) / 255.0)
        };
        if !smooth {
            return texel(x.floor() as i64, y.floor() as i64);
        }
        let (x, y) = (x - 0.5, y - 0.5);
        let (x0, y0) = (x.floor(), y.floor());
        let (fx, fy) = (x - x0, y - y0);
        let (x0, y0) = (x0 as i64, y0 as i64);
        let (a, b) = (texel(x0, y0), texel(x0 + 1, y0));
        let (c, d) = (texel(x0, y0 + 1), texel(x0 + 1, y0 + 1));
        std::array::from_fn(|i| {
            let top = a[i] + (b[i] - a[i]) * fx;
            let bottom = c[i] + (d[i] - c[i]) * fx;
            top + (bottom - top) * fy
        })
    }
}

/// The bitmap of a `canvas` element.
#[derive(Debug, Clone)]
pub struct Bitmap {
    canvas: Canvas,
    clips: Vec<Rc<Mask>>,
}

impl Bitmap {
    /// A transparent bitmap, or `None` if it would be too large.
    pub fn new(width: u32, height: u32) -> Option<Self> {
        let (width, height) = (width as usize, height as usize);
        (width.checked_mul(height)? <= MAX_PIXELS).then(|| Self {
            canvas: Canvas::new(width, height),
            clips: Vec::new(),
        })
    }

    /// The width in pixels.
    pub fn width(&self) -> usize {
        self.canvas.width
    }

    /// The height in pixels.
    pub fn height(&self) -> usize {
        self.canvas.height
    }

    /// A copy of the pixels.
    pub fn picture(&self) -> Picture {
        Picture {
            width: self.width(),
            height: self.height(),
            data: self.canvas.data.clone(),
        }
    }

    fn bounds(&self) -> (i32, i32, i32, i32) {
        (0, 0, self.width() as i32, self.height() as i32)
    }

    fn clip(&self, clip: usize) -> Option<&Mask> {
        self.clips.get(clip.checked_sub(1)?).map(Rc::as_ref)
    }

    /// Narrows a clip down to a path, and returns the number of the new one.
    pub fn add_clip(&mut self, path: &Path, rule: FillRule, outer: usize) -> usize {
        const MAX_CLIPS: usize = 10_000;
        let mut mask = fill_sampled(path, rule, self.bounds());
        if let Some(outer) = self.clip(outer) {
            for row in 0..mask.height {
                for column in 0..mask.width {
                    mask.data[row * mask.width + column] *=
                        outer.get(mask.x + column as i32, mask.y + row as i32);
                }
            }
        }
        if self.clips.len() >= MAX_CLIPS {
            self.clips.clear();
        }
        self.clips.push(Rc::new(mask));
        self.clips.len()
    }

    /// Fills a path, given in device pixels.
    pub fn fill(&mut self, path: &Path, rule: FillRule, paint: &Paint, state: &State) {
        let mask = fill_sampled(path, rule, self.bounds());
        self.cast_shadow(path, paint, state);
        self.draw(&mask, paint, state);
    }

    fn cast_shadow(&mut self, path: &Path, paint: &Paint, state: &State) {
        let (color, blur, dx, dy) = state.shadow;
        if color[3] <= 0.0 || (blur <= 0.0 && dx == 0.0 && dy == 0.0) {
            return;
        }
        let opacity = match paint {
            Paint::Solid(own) => own[3],
            _ => 1.0,
        };
        let moved = path.transformed(&Transform::translate(dx, dy));
        let mask = if blur > 0.0 {
            blurred_mask(&moved, blur / 2.0, None, self.bounds())
        } else {
            fill_sampled(&moved, FillRule::NonZero, self.bounds())
        };
        let [r, g, b, a] = color;
        let state = state.clone();
        self.draw(&mask, &Paint::Solid([r, g, b, a * opacity]), &state);
    }

    /// Draws a paint through a mask.
    fn draw(&mut self, mask: &Mask, paint: &Paint, state: &State) {
        let brush = Brush::new(paint, state.smooth);
        let coverage = |x: i32, y: i32| mask.get(x, y);
        let area = (
            mask.x,
            mask.y,
            mask.x + mask.width as i32,
            mask.y + mask.height as i32,
        );
        self.composite(area, state, &coverage, &|x, y| brush.at(x, y));
    }

    /// Combines colours with the bitmap, as much as `coverage` and the clip say.
    fn composite(
        &mut self,
        area: (i32, i32, i32, i32),
        state: &State,
        coverage: &dyn Fn(i32, i32) -> f32,
        color: &dyn Fn(f32, f32) -> Color,
    ) {
        let clip = state
            .clip
            .checked_sub(1)
            .and_then(|index| self.clips.get(index))
            .map(Rc::clone);
        let bounds = self.bounds();
        let area = if state.operation.reaches_outside() {
            bounds
        } else {
            area
        };
        let (x0, y0) = (area.0.max(0), area.1.max(0));
        let (x1, y1) = (area.2.min(bounds.2), area.3.min(bounds.3));
        for y in y0..y1 {
            for x in x0..x1 {
                let within = clip.as_ref().map_or(1.0, |clip| clip.get(x, y));
                if within <= 0.0 {
                    continue;
                }
                let covered = coverage(x, y) * state.alpha;
                if covered <= 0.0 && !state.operation.reaches_outside() {
                    continue;
                }
                let source = if covered > 0.0 {
                    color(x as f32 + 0.5, y as f32 + 0.5).map(|part| part * covered)
                } else {
                    [0.0; 4]
                };
                let offset = (y as usize * self.canvas.width + x as usize) * 4;
                let pixel = &mut self.canvas.data[offset..offset + 4];
                let below: Color = std::array::from_fn(|i| f32::from(pixel[i]) / 255.0);
                let mut result = state.operation.apply(source, below);
                if within < 1.0 {
                    result = std::array::from_fn(|i| below[i] + (result[i] - below[i]) * within);
                }
                for (byte, value) in pixel.iter_mut().zip(result) {
                    *byte = (value * 255.0 + 0.5).clamp(0.0, 255.0) as u8;
                }
            }
        }
    }

    /// Makes what a path covers transparent.
    pub fn clear(&mut self, path: &Path, clip: usize) {
        let state = State {
            operation: Operation::Overlap(Share::Zero, Share::Uncovered),
            clip,
            ..State::default()
        };
        let mask = fill_sampled(path, FillRule::NonZero, self.bounds());
        self.draw(&mask, &Paint::Solid([0.0, 0.0, 0.0, 1.0]), &state);
    }

    /// Draws part of a picture, given as left, top, width and height, into a box of the
    /// same form under a transform.
    pub fn draw_picture(
        &mut self,
        picture: &Picture,
        from: [f32; 4],
        to: [f32; 4],
        transform: &Transform,
        state: &State,
    ) {
        let place = transform
            .then_inner(&Transform::translate(to[0], to[1]))
            .then_inner(&Transform::scale(to[2] / from[2], to[3] / from[3]))
            .then_inner(&Transform::translate(-from[0], -from[1]));
        let Some(back) = inverse(&place) else {
            return;
        };
        let outline = Path::rect(from[0], from[1], from[2], from[3]).transformed(&place);
        self.cast_shadow(&outline, &Paint::Solid([0.0, 0.0, 0.0, 1.0]), state);
        let mask = fill_sampled(&outline, FillRule::NonZero, self.bounds());
        let area = (
            mask.x,
            mask.y,
            mask.x + mask.width as i32,
            mask.y + mask.height as i32,
        );
        // Samples stay half a pixel inside the part that was asked for.
        let inside = |at: f32, start: f32, size: f32| {
            let (low, high) = (start + 0.5, start + size - 0.5);
            if low < high {
                at.clamp(low, high)
            } else {
                start + size / 2.0
            }
        };
        let smooth = state.smooth;
        // Shrinking takes the average of several samples, so that thin lines survive.
        let steps = (back.mean_scale().ceil() as i32).clamp(1, 8);
        self.composite(area, state, &|x, y| mask.get(x, y), &|x, y| {
            let mut total = [0.0f32; 4];
            let count = if smooth { steps } else { 1 };
            for row in 0..count {
                for column in 0..count {
                    let part = |index: i32| (index as f32 + 0.5) / count as f32 - 0.5;
                    let (u, v) = back.apply(x + part(column), y + part(row));
                    let (u, v) = if smooth {
                        (inside(u, from[0], from[2]), inside(v, from[1], from[3]))
                    } else {
                        (u, v)
                    };
                    let sample = picture.sample(u, v, smooth, (false, false));
                    total = std::array::from_fn(|i| total[i] + sample[i]);
                }
            }
            total.map(|part| part / (count * count) as f32)
        });
    }

    /// Straight RGBA bytes of a box, transparent outside the bitmap.
    pub fn read(&self, x: i32, y: i32, width: usize, height: usize) -> Vec<u8> {
        let mut out = Vec::with_capacity(width * height * 4);
        for row in 0..height as i64 {
            for column in 0..width as i64 {
                let (x, y) = (i64::from(x) + column, i64::from(y) + row);
                if x < 0 || y < 0 || x >= self.width() as i64 || y >= self.height() as i64 {
                    out.extend([0; 4]);
                    continue;
                }
                let offset = (y as usize * self.width() + x as usize) * 4;
                let pixel = &self.canvas.data[offset..offset + 4];
                let alpha = u32::from(pixel[3]);
                let part = |value: u8| match alpha {
                    0 => 0,
                    _ => ((u32::from(value) * 255 + alpha / 2) / alpha).min(255) as u8,
                };
                out.extend([part(pixel[0]), part(pixel[1]), part(pixel[2]), pixel[3]]);
            }
        }
        out
    }

    /// Replaces pixels with straight RGBA bytes, `width` to a row. Only the given part of them,
    /// as left, top, right and bottom, is used.
    pub fn write(
        &mut self,
        bytes: &[u8],
        width: usize,
        (x, y): (i32, i32),
        part: (usize, usize, usize, usize),
    ) {
        for row in part.1..part.3 {
            for column in part.0..part.2 {
                let Some(source) = bytes
                    .get((row * width + column) * 4..)
                    .and_then(|b| b.get(..4))
                else {
                    return;
                };
                let (tx, ty) = (i64::from(x) + column as i64, i64::from(y) + row as i64);
                if tx < 0 || ty < 0 || tx >= self.width() as i64 || ty >= self.height() as i64 {
                    continue;
                }
                let alpha = u32::from(source[3]);
                let offset = (ty as usize * self.width() + tx as usize) * 4;
                let target = &mut self.canvas.data[offset..offset + 4];
                for (to, from) in target.iter_mut().zip(&source[..3]) {
                    *to = ((u32::from(*from) * alpha + 127) / 255) as u8;
                }
                target[3] = source[3];
            }
        }
    }

    /// The bitmap as an image.
    pub fn image(&self) -> Image {
        let bytes = self.read(0, 0, self.width(), self.height());
        Image::from_rgba(self.width() as u32, self.height() as u32, bytes)
    }

    /// The premultiplied colour at a position, smoothed.
    pub(crate) fn sample(&self, x: f32, y: f32) -> Color {
        let (width, height) = (self.width() as i64, self.height() as i64);
        let texel = |x: i64, y: i64| -> Color {
            let (x, y) = (x.clamp(0, width - 1), y.clamp(0, height - 1));
            let offset = (y * width + x) as usize * 4;
            std::array::from_fn(|i| f32::from(self.canvas.data[offset + i]) / 255.0)
        };
        let (x, y) = (x - 0.5, y - 0.5);
        let (x0, y0) = (x.floor(), y.floor());
        let (fx, fy) = (x - x0, y - y0);
        let (x0, y0) = (x0 as i64, y0 as i64);
        if fx == 0.0 && fy == 0.0 {
            return texel(x0, y0);
        }
        let (a, b) = (texel(x0, y0), texel(x0 + 1, y0));
        let (c, d) = (texel(x0, y0 + 1), texel(x0 + 1, y0 + 1));
        std::array::from_fn(|i| {
            let top = a[i] + (b[i] - a[i]) * fx;
            let bottom = c[i] + (d[i] - c[i]) * fx;
            top + (bottom - top) * fy
        })
    }
}

/// How a path is stroked.
#[derive(Debug, Clone)]
pub struct Stroke {
    /// The width.
    pub width: f32,
    /// 0 for butt, 1 for round, 2 for square ends.
    pub cap: u8,
    /// 0 for miter, 1 for round, 2 for bevel joins.
    pub join: u8,
    /// How far miters may reach.
    pub miter_limit: f32,
    /// The lengths of dashes and gaps. Empty for a solid line.
    pub dash: Vec<f32>,
    /// Where in the dashes the line starts.
    pub dash_offset: f32,
}

impl Stroke {
    /// The outline of a path that is stroked under a transform. The path and the outline are
    /// in device pixels, the widths are not.
    pub fn outline(&self, path: &Path, transform: &Transform) -> Path {
        let Some(back) = inverse(transform) else {
            return Path::new();
        };
        let own = path.transformed(&back);
        let own = if self.dash.iter().sum::<f32>() > 0.0 {
            dashed(&own, &self.dash, self.dash_offset)
        } else {
            own
        };
        // Curves are flattened for the size they are drawn at, so the scale is applied first.
        let scale = transform.mean_scale().max(1e-6);
        let grown = own.transformed(&Transform::scale(scale, scale));
        let outline = grown.stroke(self.width * scale, self.cap, self.join, self.miter_limit);
        outline.transformed(&transform.then_inner(&Transform::scale(1.0 / scale, 1.0 / scale)))
    }
}

fn dashed(path: &Path, dash: &[f32], offset: f32) -> Path {
    const MAX_DASHES: usize = 100_000;
    // An odd number of lengths is gone through twice.
    let lengths: Vec<f32> = if dash.len() % 2 == 1 {
        [dash, dash].concat()
    } else {
        dash.to_vec()
    };
    let total: f32 = lengths.iter().sum();
    let mut out = Path::new();
    let mut count = 0;
    for (mut points, closed) in path.flatten() {
        if closed && let Some(&first) = points.first() {
            points.push(first);
        }
        let mut left = offset.rem_euclid(total);
        let mut index = 0;
        while left >= lengths[index] {
            left -= lengths[index];
            index = (index + 1) % lengths.len();
        }
        let mut remaining = lengths[index] - left;
        let Some(&start) = points.first() else {
            continue;
        };
        if index % 2 == 0 {
            out.move_to(start.0, start.1);
        }
        for pair in points.windows(2) {
            let ((x0, y0), (x1, y1)) = (pair[0], pair[1]);
            let length = ((x1 - x0).powi(2) + (y1 - y0).powi(2)).sqrt();
            let mut at = 0.0;
            while length - at > remaining {
                at += remaining;
                let (x, y) = (x0 + (x1 - x0) * at / length, y0 + (y1 - y0) * at / length);
                if index % 2 == 0 {
                    out.line_to(x, y);
                } else {
                    out.move_to(x, y);
                }
                index = (index + 1) % lengths.len();
                remaining = lengths[index];
                count += 1;
                if count > MAX_DASHES {
                    return out;
                }
            }
            remaining -= length - at;
            if index % 2 == 0 {
                out.line_to(x1, y1);
            }
        }
    }
    out
}

/// Reads a path from numbers: for each segment its kind, then its points.
pub fn path_from(numbers: &[f64]) -> Path {
    let mut path = Path::new();
    let mut at = 0;
    while let Some(&kind) = numbers.get(at) {
        let count = match kind as u8 {
            0 | 1 => 2,
            2 => 4,
            3 => 6,
            _ => 0,
        };
        let Some(points) = numbers.get(at + 1..at + 1 + count) else {
            break;
        };
        let n = |index: usize| points[index].clamp(-1e7, 1e7) as f32;
        if points.iter().any(|value| value.is_nan()) {
            break;
        }
        match kind as u8 {
            0 => path.move_to(n(0), n(1)),
            1 => path.line_to(n(0), n(1)),
            2 => path.quad_to(n(0), n(1), n(2), n(3)),
            3 => path.cubic_to(n(0), n(1), n(2), n(3), n(4), n(5)),
            _ => path.close(),
        }
        at += 1 + count;
    }
    path
}

/// Writes a path as numbers, the way [`path_from`] reads them.
pub fn path_to(path: &Path) -> Vec<f64> {
    let mut out: Vec<f64> = Vec::new();
    let mut add = |kind: f64, points: &[f32]| {
        out.push(kind);
        out.extend(points.iter().map(|&value| f64::from(value)));
    };
    for segment in &path.segments {
        match *segment {
            Segment::Move(x, y) => add(0.0, &[x, y]),
            Segment::Line(x, y) => add(1.0, &[x, y]),
            Segment::Quad(a, b, x, y) => add(2.0, &[a, b, x, y]),
            Segment::Cubic(a, b, c, d, x, y) => add(3.0, &[a, b, c, d, x, y]),
            Segment::Close => add(4.0, &[]),
        }
    }
    out
}

/// Whether a point is inside a path.
pub fn contains(path: &Path, rule: FillRule, x: f32, y: f32) -> bool {
    let mut winding = 0;
    for (points, _) in path.flatten() {
        for (index, &(ax, ay)) in points.iter().enumerate() {
            let (bx, by) = points[(index + 1) % points.len()];
            if (ay <= y) == (by <= y) {
                continue;
            }
            if x < ax + (y - ay) / (by - ay) * (bx - ax) {
                winding += if by > ay { 1 } else { -1 };
            }
        }
    }
    match rule {
        FillRule::NonZero => winding != 0,
        FillRule::EvenOdd => winding % 2 != 0,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const RED: Paint = Paint::Solid([1.0, 0.0, 0.0, 1.0]);
    const BLUE: Paint = Paint::Solid([0.0, 0.0, 1.0, 1.0]);

    fn bitmap() -> Bitmap {
        Bitmap::new(10, 10).unwrap_or_else(|| panic!("too large"))
    }

    fn pixel(bitmap: &Bitmap, x: i32, y: i32) -> Vec<u8> {
        bitmap.read(x, y, 1, 1)
    }

    fn with(operation: &str) -> State {
        State {
            operation: Operation::parse(operation).unwrap_or(Operation::SourceOver),
            ..State::default()
        }
    }

    #[test]
    fn operations_combine_as_the_standard_says() {
        // Red on the left half, then blue on the top half.
        let cases: &[(&str, [&str; 4])] = &[
            ("source-over", ["blue", "blue", "red", "none"]),
            ("source-in", ["blue", "none", "none", "none"]),
            ("source-out", ["none", "blue", "none", "none"]),
            ("source-atop", ["blue", "none", "red", "none"]),
            ("destination-over", ["red", "blue", "red", "none"]),
            ("destination-in", ["red", "none", "none", "none"]),
            ("destination-out", ["none", "none", "red", "none"]),
            ("destination-atop", ["red", "blue", "none", "none"]),
            ("xor", ["none", "blue", "red", "none"]),
            ("copy", ["blue", "blue", "none", "none"]),
            ("lighter", ["both", "blue", "red", "none"]),
            ("multiply", ["black", "blue", "red", "none"]),
            ("difference", ["both", "blue", "red", "none"]),
        ];
        for (name, expected) in cases {
            let mut bitmap = bitmap();
            let (left, top) = (
                Path::rect(0.0, 0.0, 5.0, 10.0),
                Path::rect(0.0, 0.0, 10.0, 5.0),
            );
            bitmap.fill(&left, FillRule::NonZero, &RED, &State::default());
            bitmap.fill(&top, FillRule::NonZero, &BLUE, &with(name));
            let corners =
                [(2, 2), (7, 2), (2, 7), (7, 7)].map(|(x, y)| match pixel(&bitmap, x, y)[..] {
                    [255, 0, 0, 255] => "red",
                    [0, 0, 255, 255] => "blue",
                    [255, 0, 255, 255] => "both",
                    [0, 0, 0, 255] => "black",
                    [0, 0, 0, 0] => "none",
                    _ => "other",
                });
            assert_eq!(corners, *expected, "{name}");
        }
    }

    #[test]
    fn clips_limit_what_is_drawn() {
        let mut bitmap = bitmap();
        let outer = bitmap.add_clip(&Path::rect(0.0, 0.0, 6.0, 10.0), FillRule::NonZero, 0);
        let inner = bitmap.add_clip(&Path::rect(3.0, 0.0, 7.0, 10.0), FillRule::NonZero, outer);
        let state = State {
            clip: inner,
            ..with("copy")
        };
        bitmap.fill(
            &Path::rect(0.0, 0.0, 10.0, 10.0),
            FillRule::NonZero,
            &RED,
            &state,
        );
        let reds: Vec<bool> = (0..10).map(|x| pixel(&bitmap, x, 4)[0] == 255).collect();
        assert_eq!(
            reds,
            (0..10).map(|x| (3..6).contains(&x)).collect::<Vec<_>>()
        );
    }

    #[test]
    fn gradients_and_patterns_vary() {
        let stops = vec![(0.0, [0.0, 0.0, 0.0, 1.0]), (1.0, [1.0, 1.0, 1.0, 1.0])];
        let all = Path::rect(0.0, 0.0, 10.0, 10.0);
        let mut bitmap = bitmap();
        let linear = Paint::Linear([0.0, 0.0, 10.0, 0.0], stops.clone(), Transform::IDENTITY);
        bitmap.fill(&all, FillRule::NonZero, &linear, &State::default());
        assert_eq!(pixel(&bitmap, 0, 5)[0], 13);
        assert_eq!(pixel(&bitmap, 9, 5)[0], 242);
        let radial = Paint::Radial([5.0, 5.0, 0.0, 5.0, 5.0, 5.0], stops, Transform::IDENTITY);
        bitmap.fill(&all, FillRule::NonZero, &radial, &State::default());
        assert!(pixel(&bitmap, 5, 5)[0] < 50 && pixel(&bitmap, 0, 0)[0] == 255);
        let picture = Rc::new(Picture {
            width: 2,
            height: 1,
            data: vec![255, 0, 0, 255, 0, 0, 255, 255],
        });
        let state = State {
            smooth: false,
            ..with("copy")
        };
        let pattern = Paint::Pattern(picture, (true, false), Transform::IDENTITY);
        bitmap.fill(&all, FillRule::NonZero, &pattern, &state);
        let row: Vec<u8> = (0..4).map(|x| pixel(&bitmap, x, 0)[0]).collect();
        assert_eq!(row, [255, 0, 255, 0]);
        assert_eq!(pixel(&bitmap, 0, 1), [0; 4]);
    }

    #[test]
    fn pictures_are_scaled_and_bytes_survive() {
        let mut source = bitmap();
        source.write(&[10, 20, 30, 128, 1, 2, 3, 255], 2, (9, 0), (0, 0, 2, 1));
        assert_eq!(pixel(&source, 9, 0), [10, 20, 30, 128]);
        assert_eq!(source.read(-1, -1, 1, 1), [0; 4]);
        let mut target = bitmap();
        source.fill(
            &Path::rect(0.0, 0.0, 2.0, 2.0),
            FillRule::NonZero,
            &RED,
            &State::default(),
        );
        let state = State::default();
        target.draw_picture(
            &source.picture(),
            [0.0, 0.0, 2.0, 2.0],
            [1.0, 1.0, 8.0, 4.0],
            &Transform::IDENTITY,
            &state,
        );
        assert_eq!(pixel(&target, 1, 1), [255, 0, 0, 255]);
        assert_eq!(pixel(&target, 8, 4), [255, 0, 0, 255]);
        assert_eq!(pixel(&target, 9, 4), [0; 4]);
        assert_eq!(pixel(&target, 5, 5), [0; 4]);
    }

    #[test]
    fn strokes_follow_the_transform_and_dash() {
        let line = path_from(&[0.0, 0.0, 5.0, 1.0, 10.0, 5.0]);
        let stroke = |dash: &[f32]| Stroke {
            width: 2.0,
            cap: 0,
            join: 0,
            miter_limit: 10.0,
            dash: dash.to_vec(),
            dash_offset: 0.0,
        };
        let mut bitmap = bitmap();
        let outline = stroke(&[2.0, 3.0]).outline(&line, &Transform::IDENTITY);
        bitmap.fill(&outline, FillRule::NonZero, &RED, &State::default());
        let row: Vec<bool> = (0..10).map(|x| pixel(&bitmap, x, 4)[3] > 0).collect();
        assert_eq!(
            row,
            [
                true, true, false, false, false, true, true, false, false, false
            ]
        );
        // Under a stretch the pen is an ellipse: a level line gets thicker, not longer.
        let tall = stroke(&[]).outline(&line, &Transform::scale(1.0, 3.0));
        assert!(contains(&tall, FillRule::NonZero, 5.0, 7.5));
        assert!(!contains(&tall, FillRule::NonZero, 5.0, 8.5));
        assert!(Bitmap::new(100_000, 100_000).is_none());
    }
}
