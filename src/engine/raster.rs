//! Vector rasterisation: paths, strokes, coverage masks and an 8-bit canvas.

/// A 2D affine transform: `x' = a·x + c·y + e`, `y' = b·x + d·y + f`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Transform {
    /// The matrix entries in CSS `matrix()` order.
    pub m: [f32; 6],
}

impl Transform {
    /// The identity.
    pub const IDENTITY: Self = Self {
        m: [1.0, 0.0, 0.0, 1.0, 0.0, 0.0],
    };

    /// A translation.
    pub fn translate(x: f32, y: f32) -> Self {
        Self {
            m: [1.0, 0.0, 0.0, 1.0, x, y],
        }
    }

    /// A scale.
    pub fn scale(x: f32, y: f32) -> Self {
        Self {
            m: [x, 0.0, 0.0, y, 0.0, 0.0],
        }
    }

    /// A clockwise rotation in degrees.
    pub fn rotate(degrees: f32) -> Self {
        let (sin, cos) = f64::from(degrees).to_radians().sin_cos();
        Self {
            m: [cos as f32, sin as f32, -sin as f32, cos as f32, 0.0, 0.0],
        }
    }

    /// The transform that applies `inner` first and then `self`.
    pub fn then_inner(&self, inner: &Transform) -> Self {
        let [a, b, c, d, e, f] = self.m;
        let [a2, b2, c2, d2, e2, f2] = inner.m;
        Self {
            m: [
                a * a2 + c * b2,
                b * a2 + d * b2,
                a * c2 + c * d2,
                b * c2 + d * d2,
                a * e2 + c * f2 + e,
                b * e2 + d * f2 + f,
            ],
        }
    }

    /// Maps a point.
    pub fn apply(&self, x: f32, y: f32) -> (f32, f32) {
        let [a, b, c, d, e, f] = self.m;
        (a * x + c * y + e, b * x + d * y + f)
    }

    /// The whole-number scale and whole-pixel offset the transform amounts to, if that is all it does.
    pub fn pixel_steps(&self) -> Option<PixelSteps> {
        let [a, b, c, d, e, f] = self.m;
        let whole = |value: f32| value.fract() == 0.0;
        (a == d && a >= 1.0 && b == 0.0 && c == 0.0 && whole(a) && whole(e) && whole(f)).then_some(
            PixelSteps {
                scale: a as i32,
                dx: e as i32,
                dy: f as i32,
            },
        )
    }

    /// The whole number the transform scales by, if it does nothing else but move things.
    pub fn whole_scale(&self) -> Option<f32> {
        let [a, b, c, d, ..] = self.m;
        (a == d && a >= 1.0 && a.fract() == 0.0 && b == 0.0 && c == 0.0).then_some(a)
    }

    /// The factor lengths grow by, taken as the mean of both axes.
    pub fn mean_scale(&self) -> f32 {
        let [a, b, c, d, ..] = self.m;
        (a * d - b * c).abs().sqrt()
    }
}

/// A whole-number scale followed by a whole-pixel offset.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PixelSteps {
    /// The scale.
    pub scale: i32,
    /// The horizontal offset, in device pixels.
    pub dx: i32,
    /// The vertical offset.
    pub dy: i32,
}

impl PixelSteps {
    /// Maps a box given as left, top, right and bottom.
    pub fn rect(&self, rect: (i32, i32, i32, i32)) -> (i32, i32, i32, i32) {
        let map = |value: i32, offset: i32| value.saturating_mul(self.scale).saturating_add(offset);
        (
            map(rect.0, self.dx),
            map(rect.1, self.dy),
            map(rect.2, self.dx),
            map(rect.3, self.dy),
        )
    }

    /// Maps corner radii.
    pub fn radii(&self, radii: [(f32, f32); 4]) -> [(f32, f32); 4] {
        let scale = self.scale as f32;
        radii.map(|(h, v)| (h * scale, v * scale))
    }
}

/// One segment of a path.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Segment {
    /// Starts a new contour.
    Move(f32, f32),
    /// A straight line.
    Line(f32, f32),
    /// A quadratic curve: control point, then end point.
    Quad(f32, f32, f32, f32),
    /// A cubic curve: two control points, then the end point.
    Cubic(f32, f32, f32, f32, f32, f32),
    /// Closes the contour.
    Close,
}

/// A vector path.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Path {
    /// The segments, in drawing order.
    pub segments: Vec<Segment>,
}

/// How tightly curves are flattened, in pixels.
const TOLERANCE: f32 = 0.02;

impl Path {
    /// An empty path.
    pub fn new() -> Self {
        Self::default()
    }

    /// Starts a contour.
    pub fn move_to(&mut self, x: f32, y: f32) {
        self.segments.push(Segment::Move(x, y));
    }

    /// Adds a line.
    pub fn line_to(&mut self, x: f32, y: f32) {
        self.segments.push(Segment::Line(x, y));
    }

    /// Adds a quadratic curve.
    pub fn quad_to(&mut self, cx: f32, cy: f32, x: f32, y: f32) {
        self.segments.push(Segment::Quad(cx, cy, x, y));
    }

    /// Adds a cubic curve.
    pub fn cubic_to(&mut self, c1x: f32, c1y: f32, c2x: f32, c2y: f32, x: f32, y: f32) {
        self.segments.push(Segment::Cubic(c1x, c1y, c2x, c2y, x, y));
    }

    /// Closes the current contour.
    pub fn close(&mut self) {
        self.segments.push(Segment::Close);
    }

    /// An axis-aligned rectangle.
    pub fn rect(x: f32, y: f32, w: f32, h: f32) -> Self {
        let mut path = Self::new();
        path.move_to(x, y);
        path.line_to(x + w, y);
        path.line_to(x + w, y + h);
        path.line_to(x, y + h);
        path.close();
        path
    }

    /// An ellipse.
    pub fn ellipse(cx: f32, cy: f32, rx: f32, ry: f32) -> Self {
        // Four cubic arcs, the same construction Skia uses for ovals.
        const K: f32 = 0.552_284_8;
        let mut path = Self::new();
        path.move_to(cx + rx, cy);
        path.cubic_to(cx + rx, cy + ry * K, cx + rx * K, cy + ry, cx, cy + ry);
        path.cubic_to(cx - rx * K, cy + ry, cx - rx, cy + ry * K, cx - rx, cy);
        path.cubic_to(cx - rx, cy - ry * K, cx - rx * K, cy - ry, cx, cy - ry);
        path.cubic_to(cx + rx * K, cy - ry, cx + rx, cy - ry * K, cx + rx, cy);
        path.close();
        path
    }

    /// A rectangle with elliptical corners, given as (rx, ry) for top-left, top-right, bottom-right, bottom-left.
    pub fn rounded_rect(x: f32, y: f32, w: f32, h: f32, radii: [(f32, f32); 4]) -> Self {
        const K: f32 = 0.552_284_8;
        let [(tlx, tly), (trx, tr_y), (brx, bry), (blx, bly)] = radii;
        let (right, bottom) = (x + w, y + h);
        let mut path = Self::new();
        path.move_to(x + tlx, y);
        path.line_to(right - trx, y);
        if trx > 0.0 && tr_y > 0.0 {
            path.cubic_to(
                right - trx * (1.0 - K),
                y,
                right,
                y + tr_y * (1.0 - K),
                right,
                y + tr_y,
            );
        }
        path.line_to(right, bottom - bry);
        if brx > 0.0 && bry > 0.0 {
            path.cubic_to(
                right,
                bottom - bry * (1.0 - K),
                right - brx * (1.0 - K),
                bottom,
                right - brx,
                bottom,
            );
        }
        path.line_to(x + blx, bottom);
        if blx > 0.0 && bly > 0.0 {
            path.cubic_to(
                x + blx * (1.0 - K),
                bottom,
                x,
                bottom - bly * (1.0 - K),
                x,
                bottom - bly,
            );
        }
        path.line_to(x, y + tly);
        if tlx > 0.0 && tly > 0.0 {
            path.cubic_to(x, y + tly * (1.0 - K), x + tlx * (1.0 - K), y, x + tlx, y);
        }
        path.close();
        path
    }

    /// The path with every point mapped through a transform.
    pub fn transformed(&self, transform: &Transform) -> Self {
        let t = |x: f32, y: f32| transform.apply(x, y);
        let segments = self
            .segments
            .iter()
            .map(|segment| match *segment {
                Segment::Move(x, y) => {
                    let (x, y) = t(x, y);
                    Segment::Move(x, y)
                }
                Segment::Line(x, y) => {
                    let (x, y) = t(x, y);
                    Segment::Line(x, y)
                }
                Segment::Quad(cx, cy, x, y) => {
                    let ((cx, cy), (x, y)) = (t(cx, cy), t(x, y));
                    Segment::Quad(cx, cy, x, y)
                }
                Segment::Cubic(ax, ay, bx, by, x, y) => {
                    let ((ax, ay), (bx, by), (x, y)) = (t(ax, ay), t(bx, by), t(x, y));
                    Segment::Cubic(ax, ay, bx, by, x, y)
                }
                Segment::Close => Segment::Close,
            })
            .collect();
        Self { segments }
    }

    /// The box around the path and its control points, as left, top, right and bottom.
    pub fn bounds(&self) -> Option<(f32, f32, f32, f32)> {
        let mut bounds = (f32::MAX, f32::MAX, f32::MIN, f32::MIN);
        let mut include = |x: f32, y: f32| {
            bounds = (
                bounds.0.min(x),
                bounds.1.min(y),
                bounds.2.max(x),
                bounds.3.max(y),
            );
        };
        for segment in &self.segments {
            match *segment {
                Segment::Move(x, y) | Segment::Line(x, y) => include(x, y),
                Segment::Quad(cx, cy, x, y) => {
                    include(cx, cy);
                    include(x, y);
                }
                Segment::Cubic(ax, ay, bx, by, x, y) => {
                    include(ax, ay);
                    include(bx, by);
                    include(x, y);
                }
                Segment::Close => {}
            }
        }
        (bounds.0 <= bounds.2).then_some(bounds)
    }

    /// The whole-pixel corner of the path's bounds, and the area they cover at `scale`
    /// with a margin around them. Returns `None` for an empty path.
    pub fn origin_and_area(&self, scale: f32, margin: f32) -> Option<(f32, f32, f32)> {
        self.bounds().map(|bounds| {
            let side = |from: f32, to: f32| (to - from) * scale + 2.0 * margin;
            (
                bounds.0.floor(),
                bounds.1.floor(),
                side(bounds.0, bounds.2) * side(bounds.1, bounds.3),
            )
        })
    }

    /// Appends the exact shape of the path to a key.
    pub fn key_into(&self, key: &mut Vec<u32>) {
        for segment in &self.segments {
            match *segment {
                Segment::Move(x, y) => key.extend([0, x.to_bits(), y.to_bits()]),
                Segment::Line(x, y) => key.extend([1, x.to_bits(), y.to_bits()]),
                Segment::Quad(a, b, x, y) => {
                    key.push(2);
                    key.extend([a, b, x, y].map(f32::to_bits));
                }
                Segment::Cubic(a, b, c, d, x, y) => {
                    key.push(3);
                    key.extend([a, b, c, d, x, y].map(f32::to_bits));
                }
                Segment::Close => key.push(4),
            }
        }
    }

    /// Flattens the path into polylines, one per contour, with whether each was closed.
    pub fn flatten(&self) -> Vec<(Vec<(f32, f32)>, bool)> {
        let mut contours: Vec<(Vec<(f32, f32)>, bool)> = Vec::new();
        let mut current: Vec<(f32, f32)> = Vec::new();
        let finish = |current: &mut Vec<(f32, f32)>,
                      closed: bool,
                      contours: &mut Vec<(Vec<(f32, f32)>, bool)>| {
            if current.len() > 1 || (closed && !current.is_empty()) {
                contours.push((std::mem::take(current), closed));
            }
            current.clear();
        };
        for segment in &self.segments {
            match *segment {
                Segment::Move(x, y) => {
                    finish(&mut current, false, &mut contours);
                    current.push((x, y));
                }
                Segment::Line(x, y) => current.push((x, y)),
                Segment::Quad(cx, cy, x, y) => {
                    let Some(&(sx, sy)) = current.last() else {
                        continue;
                    };
                    let deviation =
                        ((sx - 2.0 * cx + x).powi(2) + (sy - 2.0 * cy + y).powi(2)).sqrt();
                    let steps =
                        ((deviation / (4.0 * TOLERANCE)).sqrt().ceil() as usize).clamp(1, 200);
                    for step in 1..=steps {
                        let t = step as f32 / steps as f32;
                        let u = 1.0 - t;
                        current.push((
                            u * u * sx + 2.0 * u * t * cx + t * t * x,
                            u * u * sy + 2.0 * u * t * cy + t * t * y,
                        ));
                    }
                }
                Segment::Cubic(ax, ay, bx, by, x, y) => {
                    let Some(&(sx, sy)) = current.last() else {
                        continue;
                    };
                    let d1 = ((sx - 2.0 * ax + bx).powi(2) + (sy - 2.0 * ay + by).powi(2)).sqrt();
                    let d2 = ((ax - 2.0 * bx + x).powi(2) + (ay - 2.0 * by + y).powi(2)).sqrt();
                    let steps = ((3.0 * d1.max(d2) / (4.0 * TOLERANCE)).sqrt().ceil() as usize)
                        .clamp(1, 400);
                    for step in 1..=steps {
                        let t = step as f32 / steps as f32;
                        let u = 1.0 - t;
                        current.push((
                            u * u * u * sx
                                + 3.0 * u * u * t * ax
                                + 3.0 * u * t * t * bx
                                + t * t * t * x,
                            u * u * u * sy
                                + 3.0 * u * u * t * ay
                                + 3.0 * u * t * t * by
                                + t * t * t * y,
                        ));
                    }
                }
                Segment::Close => {
                    let start = current.first().copied();
                    finish(&mut current, true, &mut contours);
                    // A new contour continues from the point that was closed to.
                    if let Some(start) = start {
                        current.push(start);
                    }
                }
            }
        }
        finish(&mut current, false, &mut contours);
        contours
    }

    /// The rectangle this path is, as (left, top, right, bottom), if it is one axis-aligned rectangle.
    pub fn as_rect(&self) -> Option<(f32, f32, f32, f32)> {
        let contours = self.flatten();
        let [(points, _)] = &contours[..] else {
            return None;
        };
        let mut points = points.clone();
        if points.len() == 5 && points.first() == points.last() {
            points.pop();
        }
        if points.len() != 4 {
            return None;
        }
        let aligned = (0..4).all(|index| {
            let (a, b) = (points[index], points[(index + 1) % 4]);
            (a.0 == b.0) != (a.1 == b.1)
        });
        if !aligned {
            return None;
        }
        let xs = points.iter().map(|point| point.0);
        let ys = points.iter().map(|point| point.1);
        Some((
            xs.clone().fold(f32::MAX, f32::min),
            ys.clone().fold(f32::MAX, f32::min),
            xs.fold(f32::MIN, f32::max),
            ys.fold(f32::MIN, f32::max),
        ))
    }

    /// The outline of the path stroked with the given pen, as a path to fill with the non-zero rule.
    ///
    /// `cap` is 0 for butt, 1 for round, 2 for square; `join` is 0 for miter, 1 for round, 2 for bevel.
    pub fn stroke(&self, width: f32, cap: u8, join: u8, miter_limit: f32) -> Path {
        let half = width / 2.0;
        let mut out = Path::new();
        if half <= 0.0 {
            return out;
        }
        let polygon = |points: &[(f32, f32)], out: &mut Path| {
            // Every piece winds the same way so that overlaps add up under the non-zero rule.
            let area: f32 = points
                .iter()
                .zip(points.iter().cycle().skip(1))
                .map(|(a, b)| a.0 * b.1 - b.0 * a.1)
                .sum();
            let mut ordered: Vec<(f32, f32)> = points.to_vec();
            if area < 0.0 {
                ordered.reverse();
            }
            for (index, point) in ordered.iter().enumerate() {
                if index == 0 {
                    out.move_to(point.0, point.1);
                } else {
                    out.line_to(point.0, point.1);
                }
            }
            out.close();
        };
        let round = |center: (f32, f32), out: &mut Path| {
            let disc = Path::ellipse(center.0, center.1, half, half);
            for (points, _) in disc.flatten() {
                let area: f32 = points
                    .iter()
                    .zip(points.iter().cycle().skip(1))
                    .map(|(a, b)| a.0 * b.1 - b.0 * a.1)
                    .sum();
                let mut ordered = points;
                if area < 0.0 {
                    ordered.reverse();
                }
                for (index, point) in ordered.iter().enumerate() {
                    if index == 0 {
                        out.move_to(point.0, point.1);
                    } else {
                        out.line_to(point.0, point.1);
                    }
                }
                out.close();
            }
        };
        for (mut points, closed) in self.flatten() {
            points.dedup_by(|a, b| (a.0 - b.0).abs() < 1e-6 && (a.1 - b.1).abs() < 1e-6);
            if closed && points.len() > 1 && points.first() == points.last() {
                points.pop();
            }
            if points.len() == 1 {
                // A zero-length segment draws only its caps.
                let point = points[0];
                match cap {
                    1 => round(point, &mut out),
                    2 => polygon(
                        &[
                            (point.0 - half, point.1 - half),
                            (point.0 + half, point.1 - half),
                            (point.0 + half, point.1 + half),
                            (point.0 - half, point.1 + half),
                        ],
                        &mut out,
                    ),
                    _ => {}
                }
                continue;
            }
            let count = points.len();
            let segment_count = if closed { count } else { count - 1 };
            let normal = |a: (f32, f32), b: (f32, f32)| {
                let (dx, dy) = (b.0 - a.0, b.1 - a.1);
                let length = (dx * dx + dy * dy).sqrt().max(1e-12);
                (-dy / length * half, dx / length * half)
            };
            for index in 0..segment_count {
                let (a, b) = (points[index], points[(index + 1) % count]);
                let n = normal(a, b);
                let (mut start, mut end) = (a, b);
                if cap == 2 && !closed {
                    let along = (n.1, -n.0);
                    if index == 0 {
                        start = (a.0 - along.0, a.1 - along.1);
                    }
                    if index == segment_count - 1 {
                        end = (b.0 + along.0, b.1 + along.1);
                    }
                }
                polygon(
                    &[
                        (start.0 + n.0, start.1 + n.1),
                        (end.0 + n.0, end.1 + n.1),
                        (end.0 - n.0, end.1 - n.1),
                        (start.0 - n.0, start.1 - n.1),
                    ],
                    &mut out,
                );
            }
            // Joins.
            let joints: Vec<usize> = if closed {
                (0..count).collect()
            } else {
                (1..count - 1).collect()
            };
            for index in joints {
                let previous = points[(index + count - 1) % count];
                let here = points[index];
                let next = points[(index + 1) % count];
                let (n1, n2) = (normal(previous, here), normal(here, next));
                let cross = n1.0 * n2.1 - n1.1 * n2.0;
                if cross.abs() < 1e-9 {
                    continue;
                }
                // The outer side of the turn is where the gap opens.
                let sign = if cross > 0.0 { -1.0 } else { 1.0 };
                let (p1, p2) = (
                    (here.0 + n1.0 * sign, here.1 + n1.1 * sign),
                    (here.0 + n2.0 * sign, here.1 + n2.1 * sign),
                );
                match join {
                    1 => round(here, &mut out),
                    0 => {
                        let dot = (n1.0 * n2.0 + n1.1 * n2.1) / (half * half);
                        let cos_half = ((1.0 + dot) / 2.0).max(0.0).sqrt();
                        if cos_half > 1e-6 && 1.0 / cos_half <= miter_limit {
                            let middle = (n1.0 + n2.0, n1.1 + n2.1);
                            let length = (middle.0 * middle.0 + middle.1 * middle.1)
                                .sqrt()
                                .max(1e-12);
                            let reach = half / cos_half;
                            let tip = (
                                here.0 + middle.0 / length * reach * sign,
                                here.1 + middle.1 / length * reach * sign,
                            );
                            polygon(&[here, p1, tip, p2], &mut out);
                        } else {
                            polygon(&[here, p1, p2], &mut out);
                        }
                    }
                    _ => polygon(&[here, p1, p2], &mut out),
                }
            }
            if !closed && cap == 1 {
                round(points[0], &mut out);
                round(points[count - 1], &mut out);
            }
        }
        out
    }
}

/// Per-pixel coverage of a shape, from 0 to 1, over a pixel rectangle.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Mask {
    /// The left edge, in pixels.
    pub x: i32,
    /// The top edge.
    pub y: i32,
    /// The width.
    pub width: usize,
    /// The height.
    pub height: usize,
    /// Coverage values, row by row.
    pub data: Vec<f32>,
}

impl Mask {
    /// The coverage at a pixel, zero outside the mask.
    pub fn get(&self, x: i32, y: i32) -> f32 {
        let (column, row) = (x - self.x, y - self.y);
        if column < 0 || row < 0 || column as usize >= self.width || row as usize >= self.height {
            return 0.0;
        }
        self.data[row as usize * self.width + column as usize]
    }
}

/// The coverage of a rounded rectangle at a pixel centre, the way Chrome's GPU rasteriser computes it:
/// full inside the straight edges, and in each corner half a pixel around an approximate distance to the ellipse.
///
/// `rect` is (left, top, right, bottom) and `radii` are (rx, ry) for the
/// top-left, top-right, bottom-right and bottom-left corners.
pub fn rounded_rect_coverage(
    x: f32,
    y: f32,
    rect: (f32, f32, f32, f32),
    radii: &[(f32, f32); 4],
) -> f32 {
    let (left, top, right, bottom) = rect;
    // Straight edges are half a pixel wide ramps, which is a hard edge on whole-pixel boxes.
    let edge = (x - left + 0.5)
        .min(right - x + 0.5)
        .min(y - top + 0.5)
        .min(bottom - y + 0.5)
        .clamp(0.0, 1.0);
    if edge <= 0.0 {
        return 0.0;
    }
    // Beyond a square corner the distance is to the corner point itself.
    let (out_x, out_y) = ((left - x).max(x - right), (top - y).max(y - bottom));
    if out_x > 0.0 && out_y > 0.0 {
        let sharp = |radius: (f32, f32)| radius.0 <= 0.0 || radius.1 <= 0.0;
        let which = match (x < left, y < top) {
            (true, true) => 0,
            (false, true) => 1,
            (false, false) => 2,
            (true, false) => 3,
        };
        if sharp(radii[which]) {
            return (0.5 - (out_x * out_x + out_y * out_y).sqrt()).clamp(0.0, 1.0);
        }
    }
    let corner =
        |(rx, ry): (f32, f32), cx: f32, cy: f32, inside_x: bool, inside_y: bool| -> Option<f32> {
            if rx <= 0.0 || ry <= 0.0 || inside_x || inside_y {
                return None;
            }
            let (dx, dy) = (x - cx, y - cy);
            let (zx, zy) = (dx / (rx * rx), dy / (ry * ry));
            let implicit = dx * zx + dy * zy - 1.0;
            let gradient = 4.0 * (zx * zx + zy * zy);
            let distance = implicit / gradient.max(1e-12).sqrt();
            Some((0.5 - distance).clamp(0.0, 1.0))
        };
    let [tl, tr, br, bl] = *radii;
    let covered = corner(
        tl,
        left + tl.0,
        top + tl.1,
        x >= left + tl.0,
        y >= top + tl.1,
    )
    .or_else(|| {
        corner(
            tr,
            right - tr.0,
            top + tr.1,
            x <= right - tr.0,
            y >= top + tr.1,
        )
    })
    .or_else(|| {
        corner(
            br,
            right - br.0,
            bottom - br.1,
            x <= right - br.0,
            y <= bottom - br.1,
        )
    })
    .or_else(|| {
        corner(
            bl,
            left + bl.0,
            bottom - bl.1,
            x >= left + bl.0,
            y <= bottom - bl.1,
        )
    });
    match covered {
        Some(coverage) => coverage.min(edge),
        None => edge,
    }
}

type Point = (f32, f32);

/// A box as left, top, right and bottom, with its corner radii.
pub type RoundedRect = ((f32, f32, f32, f32), [(f32, f32); 4]);

/// The pixels of a row that a rounded rectangle covers completely and that are clear of its corners.
fn solid_span(cy: f32, rect: (f32, f32, f32, f32), radii: &[(f32, f32); 4]) -> (i32, i32) {
    let (left, top, right, bottom) = rect;
    let [tl, tr, br, bl] = *radii;
    if cy - top < 0.5 || bottom - cy < 0.5 {
        return (0, 0);
    }
    let straight = cy >= top + tl.1.max(tr.1) && cy <= bottom - br.1.max(bl.1);
    let (from, to) = if straight {
        (left + 0.5, right - 0.5)
    } else {
        (
            left + tl.0.max(bl.0).max(0.5),
            right - tr.0.max(br.0).max(0.5),
        )
    };
    ((from - 0.5).ceil() as i32, (to - 0.5).floor() as i32 + 1)
}

/// The coverage mask of a rounded rectangle, optionally with a rounded hole cut out of it.
pub fn rounded_rect_mask(
    rect: (f32, f32, f32, f32),
    radii: &[(f32, f32); 4],
    hole: Option<RoundedRect>,
    bounds: (i32, i32, i32, i32),
) -> Mask {
    let x0 = (rect.0.floor() as i32).max(bounds.0);
    let y0 = (rect.1.floor() as i32).max(bounds.1);
    let x1 = (rect.2.ceil() as i32).min(bounds.2);
    let y1 = (rect.3.ceil() as i32).min(bounds.3);
    if x1 <= x0 || y1 <= y0 {
        return Mask::default();
    }
    let (width, height) = ((x1 - x0) as usize, (y1 - y0) as usize);
    let mut data = Vec::with_capacity(width * height);
    for y in y0..y1 {
        let cy = y as f32 + 0.5;
        let exact = |x: i32| {
            let cx = x as f32 + 0.5;
            let coverage = rounded_rect_coverage(cx, cy, rect, radii);
            match &hole {
                Some((inner, inner_radii)) if coverage > 0.0 => {
                    coverage * (1.0 - rounded_rect_coverage(cx, cy, *inner, inner_radii))
                }
                _ => coverage,
            }
        };
        // Most of a row is plainly inside, so only its ends are worked out.
        let (solid, value) = match &hole {
            Some((inner, inner_radii)) => (solid_span(cy, *inner, inner_radii), 0.0),
            None => (solid_span(cy, rect, radii), 1.0),
        };
        let from = solid.0.clamp(x0, x1);
        let to = solid.1.clamp(from, x1);
        data.extend((x0..from).map(exact));
        data.resize(data.len() + (to - from) as usize, value);
        data.extend((to..x1).map(exact));
    }
    Mask {
        x: x0,
        y: y0,
        width,
        height,
        data,
    }
}

/// The fill rule for overlapping contours.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FillRule {
    /// A point is inside when its winding number is not zero.
    NonZero,
    /// A point is inside when it is crossed an odd number of times.
    EvenOdd,
}

/// Rasterises a glyph outline the way CoreGraphics does.
///
/// Each quadratic curve is halved until it bends by no more than a fifth of a
/// pixel along either axis, and coverage is the exact area in 256ths, rounded down.
pub fn fill_glyph(path: &Path) -> Mask {
    const MAX_BEND: f32 = 0.8;
    let mut flat = Path::new();
    let mut current = (0.0f32, 0.0f32);
    for segment in &path.segments {
        match *segment {
            Segment::Quad(cx, cy, x, y) => {
                let (sx, sy) = current;
                let mut bend = (sx - 2.0 * cx + x).abs().max((sy - 2.0 * cy + y).abs());
                let mut steps = 1u32;
                while bend > MAX_BEND && steps < 1024 {
                    bend /= 4.0;
                    steps *= 2;
                }
                for step in 1..=steps {
                    let t = step as f32 / steps as f32;
                    let u = 1.0 - t;
                    flat.line_to(
                        u * u * sx + 2.0 * u * t * cx + t * t * x,
                        u * u * sy + 2.0 * u * t * cy + t * t * y,
                    );
                }
                current = (x, y);
            }
            other => {
                if let Segment::Move(x, y) | Segment::Line(x, y) | Segment::Cubic(.., x, y) = other
                {
                    current = (x, y);
                }
                flat.segments.push(other);
            }
        }
    }
    let everywhere = (i32::MIN / 2, i32::MIN / 2, i32::MAX / 2, i32::MAX / 2);
    let mut mask = fill(&flat, FillRule::NonZero, everywhere);
    for value in &mut mask.data {
        *value = (*value * 256.0).floor().min(255.0) / 255.0;
    }
    mask
}

/// Rasterises a path to exact area coverage, limited to `bounds` as (x0, y0, x1, y1).
///
/// Coverage accumulates signed areas, which is exact for the even-odd rule and
/// for non-zero shapes whose contours do not partly overlap.
pub fn fill(path: &Path, rule: FillRule, bounds: (i32, i32, i32, i32)) -> Mask {
    let contours = path.flatten();
    let (mut min_x, mut min_y, mut max_x, mut max_y) = (f32::MAX, f32::MAX, f32::MIN, f32::MIN);
    for (points, _) in &contours {
        for &(x, y) in points {
            min_x = min_x.min(x);
            min_y = min_y.min(y);
            max_x = max_x.max(x);
            max_y = max_y.max(y);
        }
    }
    if min_x > max_x
        || !min_x.is_finite()
        || !max_x.is_finite()
        || !min_y.is_finite()
        || !max_y.is_finite()
    {
        return Mask::default();
    }
    let x0 = (min_x.floor() as i32).max(bounds.0);
    let y0 = (min_y.floor() as i32).max(bounds.1);
    let x1 = (max_x.ceil() as i32).min(bounds.2);
    let y1 = (max_y.ceil() as i32).min(bounds.3);
    if x1 <= x0 || y1 <= y0 {
        return Mask::default();
    }
    let (width, height) = ((x1 - x0) as usize, (y1 - y0) as usize);
    // One extra cell per row holds what spills past the right edge.
    let stride = width + 2;
    let mut area = vec![0.0f32; stride * height];
    // Edges left of the mask still count towards winding, so points are clamped, not dropped.
    let (ox, oy) = (x0 as f32, y0 as f32);
    for (points, _) in &contours {
        let count = points.len();
        for index in 0..count {
            let (a, b) = (points[index], points[(index + 1) % count]);
            accumulate(
                &mut area,
                stride,
                width,
                height,
                (a.0 - ox, a.1 - oy),
                (b.0 - ox, b.1 - oy),
            );
        }
    }
    let mut data = Vec::with_capacity(width * height);
    for row in area.chunks_exact(stride) {
        let mut sum = 0.0f32;
        for cell in &row[..width] {
            sum += cell;
            let covered = match rule {
                FillRule::NonZero => sum.abs().min(1.0),
                FillRule::EvenOdd => {
                    let folded = sum.abs() % 2.0;
                    if folded > 1.0 { 2.0 - folded } else { folded }
                }
            };
            data.push(covered);
        }
    }
    Mask {
        x: x0,
        y: y0,
        width,
        height,
        data,
    }
}

/// Adds one edge's signed area contribution to the accumulation buffer.
fn accumulate(
    area: &mut [f32],
    stride: usize,
    width: usize,
    height: usize,
    from: (f32, f32),
    to: (f32, f32),
) {
    if from.1 == to.1 {
        return;
    }
    let (direction, top, bottom) = if from.1 < to.1 {
        (1.0, from, to)
    } else {
        (-1.0, to, from)
    };
    let slope = (bottom.0 - top.0) / (bottom.1 - top.1);
    let y_start = top.1.max(0.0);
    let y_end = bottom.1.min(height as f32);
    if y_start >= y_end {
        return;
    }
    let mut x = top.0 + (y_start - top.1) * slope;
    let first_row = y_start as usize;
    let last_row = (y_end.ceil() as usize).min(height);
    let limit = width as f32;
    for row in first_row..last_row {
        let line_top = (row as f32).max(y_start);
        let line_bottom = ((row + 1) as f32).min(y_end);
        let dy = line_bottom - line_top;
        let x_next = x + slope * dy;
        let cells = &mut area[row * stride..(row + 1) * stride];
        let signed = direction * dy;
        let (left, right) = if x < x_next { (x, x_next) } else { (x_next, x) };
        // Clamp horizontally: everything left of the mask lands in column 0, right in the spill cell.
        let (left, right) = (left.clamp(0.0, limit), right.clamp(0.0, limit));
        let left_cell = left.floor();
        let left_index = left_cell as usize;
        let right_ceiling = right.ceil();
        let right_index = right_ceiling as usize;
        if right_index <= left_index + 1 {
            let middle = 0.5 * (left + right) - left_cell;
            cells[left_index] += signed * (1.0 - middle);
            cells[left_index + 1] += signed * middle;
        } else {
            let scale = 1.0 / (right - left);
            let first = 0.5 * scale * (left_cell + 1.0 - left).powi(2);
            cells[left_index] += signed * first;
            if right_index == left_index + 2 {
                let last = 0.5 * scale * (right - (left_cell + 1.0)).powi(2);
                cells[left_index + 1] += signed * (1.0 - first - last);
                cells[left_index + 2] += signed * last;
            } else {
                let second = scale * (left_cell + 1.5 - left);
                cells[left_index + 1] += signed * (second - first);
                for cell in &mut cells[left_index + 2..right_index - 1] {
                    *cell += signed * scale;
                }
                let before_last = second + (right_index - left_index - 3) as f32 * scale;
                let last = 0.5 * scale * (right - (right_ceiling - 1.0)).powi(2);
                cells[right_index - 1] += signed * (1.0 - before_last - last);
                cells[right_index] += signed * last;
            }
        }
        x = x_next;
    }
}

/// Rasterises a path the way Chrome draws vector paths: every vertex is first
/// snapped to the nearest quarter pixel vertically, as Skia's analytic rasteriser
/// does, and coverage is then the area of the snapped shape.
///
/// Unlike [`fill`], this follows the winding of overlapping pieces, so it also
/// suits stroke outlines. Rows are sampled finely enough to stand in for exact area.
pub fn fill_sampled(path: &Path, rule: FillRule, bounds: (i32, i32, i32, i32)) -> Mask {
    const SAMPLES: usize = 32;
    let mut contours = path.flatten();
    let (mut min_x, mut min_y, mut max_x, mut max_y) = (f32::MAX, f32::MAX, f32::MIN, f32::MIN);
    for (points, _) in &mut contours {
        for (x, y) in points.iter_mut() {
            *y = (*y * 4.0 + 0.5).floor() / 4.0;
            min_x = min_x.min(*x);
            min_y = min_y.min(*y);
            max_x = max_x.max(*x);
            max_y = max_y.max(*y);
        }
    }
    if min_x > max_x
        || !(min_x.is_finite() && max_x.is_finite() && min_y.is_finite() && max_y.is_finite())
    {
        return Mask::default();
    }
    let x0 = (min_x.floor() as i32).max(bounds.0);
    let y0 = (min_y.floor() as i32).max(bounds.1);
    let x1 = (max_x.ceil() as i32).min(bounds.2);
    let y1 = (max_y.ceil() as i32).min(bounds.3);
    if x1 <= x0 || y1 <= y0 {
        return Mask::default();
    }
    let (width, height) = ((x1 - x0) as usize, (y1 - y0) as usize);
    let mut edges: Vec<(Point, Point, i32)> = Vec::new();
    for (points, _) in &contours {
        let count = points.len();
        for index in 0..count {
            let (a, b) = (points[index], points[(index + 1) % count]);
            if a.1 < b.1 {
                edges.push((a, b, 1));
            } else if a.1 > b.1 {
                edges.push((b, a, -1));
            }
        }
    }
    let mut data = vec![0.0f32; width * height];
    let weight = 1.0 / SAMPLES as f32;
    let mut crossings: Vec<(f32, i32)> = Vec::new();
    for row in 0..height {
        for sample in 0..SAMPLES {
            let y = y0 as f32 + row as f32 + (sample as f32 + 0.5) * weight;
            crossings.clear();
            for &(top, bottom, direction) in &edges {
                // An edge covers the sample rows in (top, bottom].
                if y > top.1 && y <= bottom.1 {
                    let x = top.0 + (y - top.1) * (bottom.0 - top.0) / (bottom.1 - top.1);
                    crossings.push((x, direction));
                }
            }
            crossings.sort_by(|a, b| a.0.total_cmp(&b.0));
            let mut winding = 0i32;
            let inside = |winding: i32| match rule {
                FillRule::NonZero => winding != 0,
                FillRule::EvenOdd => winding % 2 != 0,
            };
            let mut span_start = 0.0f32;
            for &(x, direction) in &crossings {
                let was_inside = inside(winding);
                winding += direction;
                let is_inside = inside(winding);
                if !was_inside && is_inside {
                    span_start = x;
                } else if was_inside && !is_inside {
                    // Add exact horizontal coverage of [span_start, x).
                    let (left, right) = (
                        (span_start - x0 as f32).max(0.0),
                        (x - x0 as f32).min(width as f32),
                    );
                    if right <= left {
                        continue;
                    }
                    let (first, last) = (left.floor() as usize, (right.ceil() as usize).min(width));
                    let cells = &mut data[row * width..(row + 1) * width];
                    for (column, cell) in cells.iter_mut().enumerate().take(last).skip(first) {
                        let cell_left = (column as f32).max(left);
                        let cell_right = ((column + 1) as f32).min(right);
                        *cell += (cell_right - cell_left).max(0.0) * weight;
                    }
                }
            }
        }
    }
    for value in &mut data {
        // Skia turns coverage into alpha in 256ths, saturating at 255.
        *value = (*value * 256.0).round().min(255.0) / 255.0;
    }
    Mask {
        x: x0,
        y: y0,
        width,
        height,
        data,
    }
}

/// A premultiplied RGBA colour with float channels.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Premul {
    /// Red, already multiplied by alpha.
    pub r: f32,
    /// Green.
    pub g: f32,
    /// Blue.
    pub b: f32,
    /// Alpha.
    pub a: f32,
}

impl Premul {
    /// Premultiplies a straight-alpha colour.
    pub fn from_rgba(color: crate::values::Rgba) -> Self {
        let a = color.a.clamp(0.0, 1.0);
        Self {
            r: color.r * a,
            g: color.g * a,
            b: color.b * a,
            a,
        }
    }

    /// The colour scaled by a coverage or opacity.
    pub fn scaled(self, factor: f32) -> Self {
        Self {
            r: self.r * factor,
            g: self.g * factor,
            b: self.b * factor,
            a: self.a * factor,
        }
    }
}

/// An 8-bit premultiplied RGBA surface.
#[derive(Debug, Clone, PartialEq)]
pub struct Canvas {
    /// The width in pixels.
    pub width: usize,
    /// The height in pixels.
    pub height: usize,
    /// Premultiplied RGBA bytes, row by row.
    pub data: Vec<u8>,
    /// The part that may have been drawn on, as left, top, right and bottom.
    pub touched: (i32, i32, i32, i32),
}

/// A colour at full coverage, with the result of blending it worked out ahead for every byte.
pub enum Brush {
    /// Replaces what is there.
    Opaque([u8; 4]),
    /// Mixes with what is there: one table for each channel.
    Mixed(Box<[[u8; 256]; 4]>),
}

impl Brush {
    /// A brush of one colour.
    pub fn new(color: Premul) -> Self {
        if color.a >= 1.0 {
            return Self::Opaque([quantize(color.r), quantize(color.g), quantize(color.b), 255]);
        }
        let keep = 1.0 - color.a;
        let mut tables = Box::new([[0; 256]; 4]);
        for (table, part) in tables.iter_mut().zip([color.r, color.g, color.b, color.a]) {
            for (below, result) in table.iter_mut().enumerate() {
                *result = quantize(part + below as f32 / 255.0 * keep);
            }
        }
        Self::Mixed(tables)
    }

    /// Blends the colour over one pixel's four bytes.
    #[inline]
    pub fn apply(&self, pixel: &mut [u8]) {
        match self {
            Self::Opaque(bytes) => pixel.copy_from_slice(bytes),
            Self::Mixed(tables) => {
                for (value, table) in pixel.iter_mut().zip(tables.iter()) {
                    *value = table[usize::from(*value)];
                }
            }
        }
    }
}

fn quantize(value: f32) -> u8 {
    (value * 255.0 + 0.5).clamp(0.0, 255.0) as u8
}

impl Canvas {
    /// A transparent canvas.
    pub fn new(width: usize, height: usize) -> Self {
        Self {
            width,
            height,
            data: vec![0; width * height * 4],
            touched: (i32::MAX, i32::MAX, i32::MIN, i32::MIN),
        }
    }

    /// A canvas every pixel of which is `pixel`, made in one pass.
    pub fn filled(width: usize, height: usize, pixel: &[u8]) -> Self {
        let pixel: [u8; 4] = std::array::from_fn(|index| pixel.get(index).copied().unwrap_or(0));
        Self {
            width,
            height,
            data: pixel.repeat(width * height),
            touched: (i32::MAX, i32::MAX, i32::MIN, i32::MIN),
        }
    }

    /// Notes that a box is about to be drawn on.
    pub fn touch(&mut self, rect: (i32, i32, i32, i32)) {
        if rect.0 < rect.2 && rect.1 < rect.3 {
            self.touched = (
                self.touched.0.min(rect.0),
                self.touched.1.min(rect.1),
                self.touched.2.max(rect.2),
                self.touched.3.max(rect.3),
            );
        }
    }

    /// Blends a brush's colour over a run of pixels in a row.
    pub fn blend_run(&mut self, x0: usize, x1: usize, y: usize, brush: &Brush) {
        let row = &mut self.data[(y * self.width + x0) * 4..(y * self.width + x1) * 4];
        for pixel in row.chunks_exact_mut(4) {
            brush.apply(pixel);
        }
    }

    /// Blends a brush's colour over one pixel.
    #[inline]
    pub fn blend_brush(&mut self, x: usize, y: usize, brush: &Brush) {
        let offset = (y * self.width + x) * 4;
        brush.apply(&mut self.data[offset..offset + 4]);
    }

    /// Blends a colour over one pixel.
    #[inline]
    pub fn blend(&mut self, x: usize, y: usize, source: Premul) {
        let offset = (y * self.width + x) * 4;
        Self::blend_pixel(&mut self.data[offset..offset + 4], source);
    }

    /// Blends a colour over one pixel's four bytes.
    #[inline]
    pub fn blend_pixel(pixel: &mut [u8], source: Premul) {
        if source.a >= 1.0 {
            pixel[0] = quantize(source.r);
            pixel[1] = quantize(source.g);
            pixel[2] = quantize(source.b);
            pixel[3] = 255;
            return;
        }
        let keep = 1.0 - source.a;
        pixel[0] = quantize(source.r + f32::from(pixel[0]) / 255.0 * keep);
        pixel[1] = quantize(source.g + f32::from(pixel[1]) / 255.0 * keep);
        pixel[2] = quantize(source.b + f32::from(pixel[2]) / 255.0 * keep);
        pixel[3] = quantize(source.a + f32::from(pixel[3]) / 255.0 * keep);
    }

    /// The premultiplied colour of a pixel.
    /// Sets one pixel to a colour, whatever was there.
    pub fn put(&mut self, x: usize, y: usize, color: Premul) {
        let offset = (y * self.width + x) * 4;
        let pixel = &mut self.data[offset..offset + 4];
        pixel[0] = quantize(color.r);
        pixel[1] = quantize(color.g);
        pixel[2] = quantize(color.b);
        pixel[3] = quantize(color.a);
    }

    /// One pixel's colour, premultiplied by its alpha.
    pub fn pixel(&self, x: usize, y: usize) -> Premul {
        let offset = (y * self.width + x) * 4;
        let pixel = &self.data[offset..offset + 4];
        Premul {
            r: f32::from(pixel[0]) / 255.0,
            g: f32::from(pixel[1]) / 255.0,
            b: f32::from(pixel[2]) / 255.0,
            a: f32::from(pixel[3]) / 255.0,
        }
    }
}
