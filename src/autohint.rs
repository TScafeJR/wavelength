//! Automatic grid-fitting of glyph outlines, compatible with FreeType's
//! autofitter (`src/autofit`, Latin writing system) as ported to Skrifa,
//! which is what Chrome draws uninstructed web fonts with.
//!
//! Only the mode Chrome uses is implemented: "light" hinting that keeps
//! linear metrics. Points move vertically only, stem heights are kept as
//! designed, and advances are untouched. The arithmetic is FreeType's 16.16
//! and 26.6 fixed point throughout, because the results are compared with
//! Chrome's pixels.
//!
//! A face is analysed once ([`Autohinter::new`]): every glyph gets a style
//! from the code points that map to it, and each style gets blue zones
//! (heights such as the baseline, x-height and cap height, measured from
//! reference characters) and standard stem widths. Hinting a glyph
//! ([`Autohinter::hinted_path`]) scales those to the pixel size, finds the
//! glyph's horizontal segments and edges, snaps edges to blue zones and to
//! the pixel grid, and interpolates the remaining points.

use std::collections::HashMap;

use crate::sfnt::{Face, PathCommand};

/// `FT_MulFix`: a 16.16 product, rounded to nearest.
fn mul_fix(a: i32, b: i32) -> i32 {
    let ab = i64::from(a) * i64::from(b);
    ((ab + 0x8000 - i64::from(ab < 0)) >> 16) as i32
}

/// `FT_MulDiv`: `a * b / c`, rounded to nearest.
fn mul_div(a: i32, b: i32, c: i32) -> i32 {
    let negative = (a < 0) ^ (b < 0) ^ (c < 0);
    let (a, b, c) = (
        u64::from(a.unsigned_abs()),
        u64::from(b.unsigned_abs()),
        u64::from(c.unsigned_abs()),
    );
    let q = if c == 0 {
        0x7FFF_FFFF
    } else {
        ((a * b + (c >> 1)) / c) as i64
    };
    (if negative { -q } else { q }) as i32
}

/// `FT_DivFix`: a 16.16 quotient, rounded to nearest.
fn div_fix(a: i32, b: i32) -> i32 {
    let negative = (a < 0) ^ (b < 0);
    let (a, b) = (u64::from(a.unsigned_abs()), u64::from(b.unsigned_abs()));
    let q = if b == 0 {
        0x7FFF_FFFF
    } else {
        (((a << 16) + (b >> 1)) / b) as i64
    };
    (if negative { -q } else { q }) as i32
}

/// `FT_PIX_ROUND`: the nearest whole pixel in 26.6.
fn pix_round(a: i32) -> i32 {
    (a + 32) & !63
}

/// A heuristic constant, given for 2048 units per em, in this font's units.
fn derived_constant(units_per_em: i32, value: i32) -> i32 {
    value * units_per_em / 2048
}

const MAX_WIDTHS: usize = 16;
const MAX_SCORE: i32 = 32000;
const MIN_SCORE: i32 = -32000;

/// A reference character set and the kind of blue zone it measures.
struct BlueString {
    chars: &'static str,
    top: bool,
    x_height: bool,
}

const fn blue(chars: &'static str, top: bool, x_height: bool) -> BlueString {
    BlueString {
        chars,
        top,
        x_height,
    }
}

/// A script the hinter knows: its standard characters and blue strings.
struct Script {
    standard: &'static str,
    blues: &'static [BlueString],
}

// In FreeType's style order, which decides who wins a shared glyph.
const SCRIPTS: [Script; 5] = [
    // Cyrillic
    Script {
        standard: "оО",
        blues: &[
            blue("БВЕПЗОСЭ", true, false),
            blue("БВЕШЗОСЭ", false, false),
            blue("хпншезос", true, true),
            blue("хпншезос", false, false),
            blue("руф", false, false),
        ],
    },
    // Greek
    Script {
        standard: "οΟ",
        blues: &[
            blue("ΓΒΕΖΘΟΩ", true, false),
            blue("ΒΔΖΞΘΟ", false, false),
            blue("βθδζλξ", true, false),
            blue("αειοπστω", true, true),
            blue("αειοπστω", false, false),
            blue("βγημρφχψ", false, false),
        ],
    },
    // Latin
    Script {
        standard: "oO0",
        blues: &[
            blue("THEZOCQS", true, false),
            blue("HEZLOCUS", false, false),
            blue("fijkdbh", true, false),
            blue("uvxzoesc", true, true),
            blue("nrxzoesc", false, false),
            blue("pqgjy", false, false),
        ],
    },
    // Latin subscript fallback
    Script {
        standard: "ₒ₀",
        blues: &[
            blue("₀₃₅₇₈", true, false),
            blue("₀₁₂₃₈", false, false),
            blue("ᵢⱼₕₖₗ", true, false),
            blue("ₐₑₒₓₙₛᵥᵤᵣ", true, true),
            blue("ₐₑₒₓₙₛᵥᵤᵣ", false, false),
            blue("ᵦᵧᵨᵩₚ", false, false),
        ],
    },
    // Latin superscript fallback
    Script {
        standard: "ᵒᴼ⁰",
        blues: &[
            blue("⁰³⁵⁷ᵀᴴᴱᴼ", true, false),
            blue("⁰¹²³ᴱᴸᴼᵁ", false, false),
            blue("ᵇᵈᵏʰʲᶠⁱ", true, false),
            blue("ᵉᵒʳˢˣᶜᶻ", true, true),
            blue("ᵉᵒʳˢˣᶜᶻ", false, false),
            blue("ᵖʸᵍ", false, false),
        ],
    },
];

const CYRL: u8 = 0;
const GREK: u8 = 1;
const LATN: u8 = 2;
const LATB: u8 = 3;
const LATP: u8 = 4;

/// Code point ranges and their style: `(first, last, script, is_base)`.
/// Non-base characters (marks, modifiers) are not aligned to blue zones.
const RANGES: &[(u32, u32, u8, bool)] = &[
    (32, 93, LATN, true),
    (94, 96, LATN, false),
    (97, 125, LATN, true),
    (126, 126, LATN, false),
    (127, 127, LATN, true),
    (160, 167, LATN, true),
    (168, 169, LATN, false),
    (170, 170, LATP, true),
    (171, 173, LATN, true),
    (174, 176, LATN, false),
    (177, 177, LATN, true),
    (178, 179, LATP, true),
    (180, 180, LATN, false),
    (181, 183, LATN, true),
    (184, 184, LATN, false),
    (185, 186, LATP, true),
    (187, 187, LATN, true),
    (188, 190, LATN, false),
    (191, 687, LATN, true),
    (688, 696, LATP, true),
    (697, 735, LATN, false),
    (736, 740, LATP, true),
    (741, 879, LATN, false),
    (880, 889, GREK, true),
    (890, 890, GREK, false),
    (891, 899, GREK, true),
    (900, 901, GREK, false),
    (902, 1023, GREK, true),
    (1024, 1154, CYRL, true),
    (1155, 1161, CYRL, false),
    (1162, 1327, CYRL, true),
    (6832, 6846, LATN, false),
    (7296, 7311, CYRL, true),
    (7424, 7467, LATN, true),
    (7468, 7521, LATP, true),
    (7522, 7530, LATB, true),
    (7531, 7543, LATN, true),
    (7544, 7544, LATP, true),
    (7545, 7578, LATN, true),
    (7579, 7615, LATP, true),
    (7616, 7679, LATN, false),
    (7680, 7935, LATN, true),
    (7936, 8124, GREK, true),
    (8125, 8129, GREK, false),
    (8130, 8140, GREK, true),
    (8141, 8143, GREK, false),
    (8144, 8156, GREK, true),
    (8157, 8159, GREK, false),
    (8160, 8172, GREK, true),
    (8173, 8175, GREK, false),
    (8176, 8188, GREK, true),
    (8189, 8190, GREK, false),
    (8191, 8191, GREK, true),
    (8192, 8214, LATN, true),
    (8215, 8215, LATN, false),
    (8216, 8253, LATN, true),
    (8254, 8254, LATN, false),
    (8255, 8303, LATN, true),
    (8304, 8319, LATP, true),
    (8320, 8348, LATB, true),
    (8352, 8376, LATN, true),
    (8378, 8399, LATN, true),
    (8528, 8591, LATN, true),
    (11360, 11387, LATN, true),
    (11388, 11388, LATB, true),
    (11389, 11389, LATP, true),
    (11390, 11391, LATN, true),
    (11744, 11775, CYRL, false),
    (11776, 11903, LATN, true),
    (42560, 42606, CYRL, true),
    (42607, 42623, CYRL, false),
    (42624, 42653, CYRL, true),
    (42654, 42655, CYRL, false),
    (42784, 42863, LATN, true),
    (42864, 42864, LATP, true),
    (42865, 42887, LATN, true),
    (42888, 42888, LATN, false),
    (42889, 42999, LATN, true),
    (43000, 43001, LATP, true),
    (43002, 43002, LATN, false),
    (43003, 43007, LATN, true),
    (43824, 43867, LATN, true),
    (43868, 43871, LATP, true),
    (43872, 43887, LATN, true),
    (64256, 64262, LATN, true),
    (119_808, 120_831, LATN, true),
];

/// `AF_Direction`; opposite directions sum to zero.
#[derive(Clone, Copy, PartialEq, Eq, Default, Debug)]
enum Dir {
    #[default]
    None = 4,
    Right = 1,
    Left = -1,
    Up = 2,
    Down = -2,
}

impl Dir {
    /// `af_direction_compute`.
    fn of(dx: i32, dy: i32) -> Self {
        let (dir, long_arm, short_arm) = if dy >= dx {
            if dy >= -dx {
                (Dir::Up, dy, dx)
            } else {
                (Dir::Left, -dx, dy)
            }
        } else if dy >= -dx {
            (Dir::Right, dx, dy)
        } else {
            (Dir::Down, -dy, dx)
        };
        if long_arm <= 14 * short_arm.abs() {
            Dir::None
        } else {
            dir
        }
    }

    fn is_opposite(self, other: Self) -> bool {
        self as i8 + other as i8 == 0
    }

    fn is_same_axis(self, other: Self) -> bool {
        (self as i8).abs() == (other as i8).abs()
    }

    fn normalize(self) -> Self {
        match self {
            Dir::Left => Dir::Right,
            Dir::Down => Dir::Up,
            other => other,
        }
    }
}

/// `AF_Point`: an outline point with its hinting state.
#[derive(Clone, Copy, Default, Debug)]
struct Point {
    on_curve: bool,
    weak: bool,
    touched: bool,
    /// Font units.
    fx: i32,
    fy: i32,
    /// Scaled, 26.6.
    ox: i32,
    oy: i32,
    /// Hinted vertical position, 26.6.
    y: i32,
    in_dir: Dir,
    out_dir: Dir,
    /// Scratch values whose meaning depends on the pass.
    u: i32,
    v: i32,
}

/// `AF_GlyphHints`: the points of one glyph.
#[derive(Default, Debug)]
struct Glyph {
    units_per_em: i32,
    clockwise: Option<bool>,
    points: Vec<Point>,
    /// First and last point index of each contour.
    contours: Vec<(usize, usize)>,
}

fn next_in(contour: (usize, usize), index: usize) -> usize {
    if index >= contour.1 {
        contour.0
    } else {
        index + 1
    }
}

fn prev_in(contour: (usize, usize), index: usize) -> usize {
    if index <= contour.0 {
        contour.1
    } else {
        index - 1
    }
}

/// `ft_corner_is_flat`.
fn is_corner_flat(in_x: i32, in_y: i32, out_x: i32, out_y: i32) -> bool {
    fn hypot(x: i32, y: i32) -> i32 {
        let (x, y) = (x.abs(), y.abs());
        if x > y {
            x + ((3 * y) >> 3)
        } else {
            y + ((3 * x) >> 3)
        }
    }
    let d_in = hypot(in_x, in_y);
    let d_out = hypot(out_x, out_y);
    let d_hypot = hypot(in_x + out_x, in_y + out_y);
    (d_in + d_out - d_hypot) < (d_hypot >> 4)
}

impl Glyph {
    /// `af_glyph_hints_reload`: loads a glyph and classifies its points.
    fn load(face: &Face, glyph: u16) -> Self {
        let mut out = Glyph {
            units_per_em: i32::from(face.units_per_em()),
            ..Glyph::default()
        };
        for contour in &face.grid_outline(glyph).contours {
            if contour.is_empty() {
                continue;
            }
            let first = out.points.len();
            out.points.extend(contour.iter().map(|p| Point {
                on_curve: p.on_curve,
                fx: p.x.round() as i32,
                fy: p.y.round() as i32,
                ..Point::default()
            }));
            out.contours.push((first, out.points.len() - 1));
        }
        let near_limit = 20 * out.units_per_em / 2048;
        out.compute_directions(near_limit);
        out.simplify_topology();
        out.check_remaining_weak_points();
        out.compute_orientation();
        out
    }

    fn compute_directions(&mut self, near_limit: i32) {
        let near_limit2 = 2 * near_limit - 1;
        let points = &mut self.points;
        for &contour in &self.contours {
            // Walk backwards to the first point that is not near its successor.
            let mut first = contour.0;
            let mut ix = first;
            let mut prev = prev_in(contour, first);
            let mut point = points[first];
            while prev != first {
                let before = points[prev];
                let out_x = point.fx - before.fx;
                let out_y = point.fy - before.fy;
                if out_x.abs() + out_y.abs() >= near_limit2 {
                    break;
                }
                point = before;
                ix = prev;
                prev = prev_in(contour, prev);
            }
            first = ix;
            // u and v hold the indices of the next and previous non-near points.
            points[first].u = first as i32;
            points[first].v = first as i32;
            let mut next = first;
            let mut ix = first;
            let (mut out_x, mut out_y) = (0, 0);
            loop {
                let current = next;
                next = next_in(contour, current);
                out_x += points[next].fx - points[current].fx;
                out_y += points[next].fy - points[current].fy;
                if out_x.abs() + out_y.abs() < near_limit {
                    points[next].weak = true;
                    if next == first {
                        break;
                    }
                    continue;
                }
                let out_dir = Dir::of(out_x, out_y);
                points[next].in_dir = out_dir;
                points[next].v = ix as i32;
                points[ix].u = next as i32;
                points[ix].out_dir = out_dir;
                let mut between = next_in(contour, ix);
                while between != next {
                    points[between].in_dir = out_dir;
                    points[between].out_dir = out_dir;
                    between = next_in(contour, between);
                }
                ix = next;
                points[ix].u = first as i32;
                points[first].v = ix as i32;
                out_x = 0;
                out_y = 0;
                if next == first {
                    break;
                }
            }
        }
    }

    fn simplify_topology(&mut self) {
        let points = &mut self.points;
        for i in 0..points.len() {
            let point = points[i];
            if point.weak {
                continue;
            }
            if point.in_dir == Dir::None && point.out_dir == Dir::None {
                let (u, v) = (point.u as usize, point.v as usize);
                let in_x = point.fx - points[v].fx;
                let in_y = point.fy - points[v].fy;
                let out_x = points[u].fx - point.fx;
                let out_y = points[u].fy - point.fy;
                if (in_x ^ out_x) >= 0 && (in_y ^ out_y) >= 0 {
                    points[i].weak = true;
                    points[v].u = u as i32;
                    points[u].v = v as i32;
                }
            }
        }
    }

    fn check_remaining_weak_points(&mut self) {
        let points = &mut self.points;
        for i in 0..points.len() {
            let point = points[i];
            if point.weak {
                continue;
            }
            let mut make_weak = false;
            if !point.on_curve {
                make_weak = true;
            } else if point.out_dir == point.in_dir {
                if point.out_dir != Dir::None {
                    make_weak = true;
                } else {
                    let (u, v) = (point.u as usize, point.v as usize);
                    if is_corner_flat(
                        point.fx - points[v].fx,
                        point.fy - points[v].fy,
                        points[u].fx - point.fx,
                        points[u].fy - point.fy,
                    ) {
                        make_weak = true;
                        points[v].u = u as i32;
                        points[u].v = v as i32;
                    }
                }
            } else if point.in_dir.is_opposite(point.out_dir) {
                make_weak = true;
            }
            if make_weak {
                points[i].weak = true;
            }
        }
    }

    /// `FT_Outline_Get_Orientation`, by signed area.
    fn compute_orientation(&mut self) {
        let mut area = 0i64;
        for &(first, last) in &self.contours {
            let mut prev = &self.points[last];
            for point in &self.points[first..=last] {
                area += i64::from(point.fy - prev.fy) * i64::from(point.fx + prev.fx);
                prev = point;
            }
        }
        self.clockwise = match area {
            0 => None,
            a => Some(a > 0),
        };
    }

    fn scale(&mut self, x_scale: i32, y_scale: i32) {
        for point in &mut self.points {
            point.ox = mul_fix(point.fx, x_scale);
            point.oy = mul_fix(point.fy, y_scale);
            point.y = point.oy;
        }
    }

    /// The outline as path commands in pixels, from 26.6 coordinates.
    fn to_path(&self) -> Vec<PathCommand> {
        let at = |p: &Point| (p.ox, p.y);
        // FreeType halves with a truncating integer division.
        let mid = |a: (i32, i32), b: (i32, i32)| ((a.0 + b.0) / 2, (a.1 + b.1) / 2);
        let px = |v: i32| v as f32 / 64.0;
        let mut path = Vec::new();
        for &(first, last) in &self.contours {
            let contour = &self.points[first..=last];
            let (head, tail) = (&contour[0], &contour[contour.len() - 1]);
            let (start, rest) = if head.on_curve {
                (at(head), &contour[1..])
            } else if tail.on_curve {
                (at(tail), &contour[..contour.len() - 1])
            } else {
                (mid(at(tail), at(head)), contour)
            };
            path.push(PathCommand::MoveTo(px(start.0), px(start.1)));
            let mut control: Option<(i32, i32)> = None;
            for point in rest {
                let p = at(point);
                match (control, point.on_curve) {
                    (Some(c), true) => {
                        path.push(PathCommand::QuadTo(px(c.0), px(c.1), px(p.0), px(p.1)));
                        control = None;
                    }
                    (Some(c), false) => {
                        let m = mid(c, p);
                        path.push(PathCommand::QuadTo(px(c.0), px(c.1), px(m.0), px(m.1)));
                        control = Some(p);
                    }
                    (None, true) => path.push(PathCommand::LineTo(px(p.0), px(p.1))),
                    (None, false) => control = Some(p),
                }
            }
            path.push(match control {
                Some(c) => PathCommand::QuadTo(px(c.0), px(c.1), px(start.0), px(start.1)),
                None => PathCommand::LineTo(px(start.0), px(start.1)),
            });
            path.push(PathCommand::Close);
        }
        path
    }
}

/// `AF_Segment`: a run of points along one horizontal line.
#[derive(Clone, Copy, Default, Debug)]
struct Segment {
    round: bool,
    dir: Dir,
    /// Height of the segment in font units, and how far points stray from it.
    pos: i32,
    delta: i32,
    min_coord: i32,
    max_coord: i32,
    height: i32,
    score: i32,
    link: Option<usize>,
    serif: Option<usize>,
    first: usize,
    last: usize,
    edge: Option<usize>,
    edge_next: Option<usize>,
}

/// `AF_Edge`: segments at one height, moved together.
#[derive(Clone, Copy, Default, Debug)]
struct Edge {
    fpos: i32,
    opos: i32,
    pos: i32,
    round: bool,
    done: bool,
    dir: Dir,
    /// The fitted position of the blue zone this edge sits on.
    blue: Option<i32>,
    link: Option<usize>,
    serif: Option<usize>,
    scale: i32,
    first: usize,
    last: usize,
}

/// `AF_AxisHints` for the vertical dimension.
#[derive(Default, Debug)]
struct Axis {
    major_dir: Dir,
    segments: Vec<Segment>,
    edges: Vec<Edge>,
}

/// Running extents of the segment being built.
#[derive(Clone, Copy)]
struct Extent {
    min_pos: i32,
    max_pos: i32,
    min_coord: i32,
    max_coord: i32,
    min_on_curve: bool,
    max_on_curve: bool,
    min_on_coord: i32,
    max_on_coord: i32,
}

impl Extent {
    fn new() -> Self {
        Extent {
            min_pos: MAX_SCORE,
            max_pos: MIN_SCORE,
            min_coord: MAX_SCORE,
            max_coord: MIN_SCORE,
            min_on_curve: false,
            max_on_curve: false,
            min_on_coord: MAX_SCORE,
            max_on_coord: MIN_SCORE,
        }
    }

    fn apply(&self, segment: &mut Segment, flat_threshold: i32) {
        segment.pos = (self.min_pos + self.max_pos) >> 1;
        segment.delta = (self.max_pos - self.min_pos) >> 1;
        if (!self.min_on_curve || !self.max_on_curve)
            && (self.max_on_coord - self.min_on_coord) < flat_threshold
        {
            segment.round = true;
        }
        segment.min_coord = self.min_coord;
        segment.max_coord = self.max_coord;
        segment.height = self.max_coord - self.min_coord;
    }
}

impl Axis {
    fn new(clockwise: Option<bool>) -> Self {
        Axis {
            major_dir: if clockwise == Some(true) {
                Dir::Right
            } else {
                Dir::Left
            },
            ..Axis::default()
        }
    }

    /// `af_latin_hints_compute_segments` for horizontal segments.
    fn compute_segments(&mut self, glyph: &mut Glyph) {
        for point in &mut glyph.points {
            point.u = point.fy;
            point.v = point.fx;
        }
        let flat_threshold = glyph.units_per_em / 14;
        let major_dir = self.major_dir.normalize();
        let mut segment_dir = major_dir;
        let points = &glyph.points;
        let segments = &mut self.segments;
        segments.clear();
        for &contour in &glyph.contours {
            let single_point = contour.0 == contour.1;
            let mut point_ix = contour.0;
            let mut last_ix = prev_in(contour, point_ix);
            let mut state = Extent::new();
            let mut prev_state = state;
            let mut prev_segment: Option<usize> = None;
            let mut segment_ix = 0;
            // When the contour starts on an edge, back up to where it begins.
            if points[point_ix].out_dir.is_same_axis(major_dir)
                && points[last_ix].out_dir.is_same_axis(major_dir)
            {
                last_ix = point_ix;
                loop {
                    point_ix = prev_in(contour, point_ix);
                    if !points[point_ix].out_dir.is_same_axis(major_dir) {
                        point_ix = next_in(contour, point_ix);
                        break;
                    }
                    if point_ix == last_ix {
                        break;
                    }
                }
            }
            last_ix = point_ix;
            let mut on_edge = false;
            let mut passed = false;
            loop {
                if on_edge {
                    let point = points[point_ix];
                    state.min_pos = state.min_pos.min(point.u);
                    state.max_pos = state.max_pos.max(point.u);
                    if point.v < state.min_coord {
                        state.min_coord = point.v;
                        state.min_on_curve = point.on_curve;
                    }
                    if point.v > state.max_coord {
                        state.max_coord = point.v;
                        state.max_on_curve = point.on_curve;
                    }
                    if point.on_curve {
                        state.min_on_coord = state.min_on_coord.min(point.v);
                        state.max_on_coord = state.max_on_coord.max(point.v);
                    }
                    if point.out_dir != segment_dir || point_ix == last_ix {
                        match prev_segment {
                            Some(prev) if segments[segment_ix].first == segments[prev].last => {
                                // The two segments share a point: merge them.
                                if points[segments[prev].last].in_dir == point.in_dir {
                                    state.min_pos = prev_state.min_pos.min(state.min_pos);
                                    state.max_pos = prev_state.max_pos.max(state.max_pos);
                                    if prev_state.min_coord < state.min_coord {
                                        state.min_coord = prev_state.min_coord;
                                        state.min_on_curve = prev_state.min_on_curve;
                                    }
                                    if prev_state.max_coord > state.max_coord {
                                        state.max_coord = prev_state.max_coord;
                                        state.max_on_curve = prev_state.max_on_curve;
                                    }
                                    state.min_on_coord =
                                        prev_state.min_on_coord.min(state.min_on_coord);
                                    state.max_on_coord =
                                        prev_state.max_on_coord.max(state.max_on_coord);
                                    segments[prev].last = point_ix;
                                    state.apply(&mut segments[prev], flat_threshold);
                                } else if (prev_state.max_coord - prev_state.min_coord).abs()
                                    > (state.max_coord - state.min_coord).abs()
                                {
                                    // Keep the longer, previous segment.
                                    prev_state.min_pos = prev_state.min_pos.min(state.min_pos);
                                    prev_state.max_pos = prev_state.max_pos.max(state.max_pos);
                                    segments[prev].last = point_ix;
                                    segments[prev].pos =
                                        (prev_state.min_pos + prev_state.max_pos) >> 1;
                                    segments[prev].delta =
                                        (prev_state.max_pos - prev_state.min_pos) >> 1;
                                } else {
                                    // Keep the longer, current segment.
                                    state.min_pos = state.min_pos.min(prev_state.min_pos);
                                    state.max_pos = state.max_pos.max(prev_state.max_pos);
                                    let mut segment = segments[segment_ix];
                                    segment.last = point_ix;
                                    state.apply(&mut segment, flat_threshold);
                                    segments[prev] = segment;
                                    prev_state = state;
                                }
                                segments.pop();
                            }
                            _ => {
                                let segment = &mut segments[segment_ix];
                                segment.last = point_ix;
                                state.apply(segment, flat_threshold);
                                prev_segment = Some(segment_ix);
                                prev_state = state;
                            }
                        }
                        on_edge = false;
                    }
                }
                if point_ix == last_ix {
                    if passed {
                        break;
                    }
                    passed = true;
                }
                let point = points[point_ix];
                if !on_edge && (point.out_dir.is_same_axis(major_dir) || single_point) {
                    if segments.len() > 1000 {
                        segments.clear();
                        return;
                    }
                    segment_ix = segments.len();
                    segment_dir = point.out_dir;
                    let mut segment = Segment {
                        dir: segment_dir,
                        first: point_ix,
                        last: point_ix,
                        score: MAX_SCORE,
                        ..Segment::default()
                    };
                    state.min_pos = point.u;
                    state.max_pos = point.u;
                    state.min_coord = point.v;
                    state.max_coord = point.v;
                    state.min_on_curve = point.on_curve;
                    state.max_on_curve = point.on_curve;
                    if point.on_curve {
                        state.min_on_coord = point.v;
                        state.max_on_coord = point.v;
                    } else {
                        state.min_on_coord = MAX_SCORE;
                        state.max_on_coord = MIN_SCORE;
                    }
                    on_edge = true;
                    if single_point {
                        segment.pos = state.min_pos;
                        segment.round = !point.on_curve;
                        segment.min_coord = point.v;
                        segment.max_coord = point.v;
                        segment.height = 0;
                        on_edge = false;
                    }
                    segments.push(segment);
                }
                point_ix = next_in(contour, point_ix);
            }
        }
        // Lengthen segments a little where the outline continues past them,
        // so that serifs are told apart more reliably.
        for segment in segments.iter_mut() {
            let first = points[segment.first];
            let last = points[segment.last];
            let prev = points[prev_point(&glyph.contours, segment.first)];
            let next = points[next_point(&glyph.contours, segment.last)];
            if first.v < last.v {
                if prev.v < first.v {
                    segment.height += (first.v - prev.v) >> 1;
                }
                if next.v > last.v {
                    segment.height += (next.v - last.v) >> 1;
                }
            } else {
                if prev.v > first.v {
                    segment.height += (prev.v - first.v) >> 1;
                }
                if next.v < last.v {
                    segment.height += (last.v - next.v) >> 1;
                }
            }
        }
    }

    /// `af_latin_hints_link_segments`: pairs segments into stems and serifs.
    fn link_segments(&mut self, units_per_em: i32, max_width: i32) {
        let len_threshold = derived_constant(units_per_em, 8).max(1);
        let len_score = derived_constant(units_per_em, 6000);
        let dist_score = 3000;
        let segments = &mut self.segments;
        for ix1 in 0..segments.len() {
            if segments[ix1].dir != self.major_dir {
                continue;
            }
            let pos1 = segments[ix1].pos;
            for ix2 in 0..segments.len() {
                let seg1 = segments[ix1];
                let seg2 = segments[ix2];
                let pos2 = seg2.pos;
                if !seg1.dir.is_opposite(seg2.dir) || pos2 <= pos1 {
                    continue;
                }
                let min = seg1.min_coord.max(seg2.min_coord);
                let max = seg1.max_coord.min(seg2.max_coord);
                let len = max - min;
                if len < len_threshold {
                    continue;
                }
                let dist = pos2 - pos1;
                let dist_demerit = if max_width != 0 {
                    let delta = (dist << 10) / max_width - (1 << 10);
                    if delta > 10_000 {
                        MAX_SCORE
                    } else if delta > 0 {
                        delta * delta / dist_score
                    } else {
                        0
                    }
                } else {
                    dist
                };
                let score = dist_demerit + len_score / len;
                if score < seg1.score {
                    segments[ix1].score = score;
                    segments[ix1].link = Some(ix2);
                }
                if score < seg2.score {
                    segments[ix2].score = score;
                    segments[ix2].link = Some(ix1);
                }
            }
        }
        for ix1 in 0..segments.len() {
            let Some(ix2) = segments[ix1].link else {
                continue;
            };
            let back = segments[ix2].link;
            if back != Some(ix1) {
                segments[ix1].link = None;
                segments[ix1].serif = back;
            }
        }
    }

    /// `af_latin_hints_compute_edges`.
    fn compute_edges(&mut self, scale: i32, edge_distance_threshold: i32) {
        self.edges.clear();
        let segment_width_threshold = div_fix(32, scale);
        let edge_distance_threshold =
            div_fix(mul_fix(edge_distance_threshold, scale).min(64 / 4), scale);
        for segment_ix in 0..self.segments.len() {
            let segment = self.segments[segment_ix];
            // Horizontal segments have no minimum length, so only wide or
            // directionless ones are dropped here.
            if segment.height < 0
                || segment.delta > segment_width_threshold
                || segment.dir == Dir::None
            {
                continue;
            }
            if segment.serif.is_some() && 2 * segment.height < 0 {
                continue;
            }
            let found = self.edges.iter().position(|edge| {
                (segment.pos - edge.fpos).abs() < edge_distance_threshold && edge.dir == segment.dir
            });
            if let Some(edge_ix) = found {
                self.append_segment(segment_ix, edge_ix);
            } else {
                let opos = mul_fix(segment.pos, scale);
                self.insert_edge(Edge {
                    fpos: segment.pos,
                    opos,
                    pos: opos,
                    dir: segment.dir,
                    first: segment_ix,
                    last: segment_ix,
                    ..Edge::default()
                });
                self.segments[segment_ix].edge_next = Some(segment_ix);
            }
        }
        // Single points without a direction join an edge at their height.
        for segment_ix in 0..self.segments.len() {
            let segment = self.segments[segment_ix];
            if segment.dir != Dir::None {
                continue;
            }
            let found = self
                .edges
                .iter()
                .position(|edge| (segment.pos - edge.fpos).abs() < edge_distance_threshold);
            if let Some(edge_ix) = found {
                self.append_segment(segment_ix, edge_ix);
            }
        }
        for edge_ix in 0..self.edges.len() {
            let edge = self.edges[edge_ix];
            let mut ix = edge.first;
            loop {
                self.segments[ix].edge = Some(edge_ix);
                if ix == edge.last {
                    break;
                }
                ix = self.segments[ix].edge_next.unwrap_or(edge.last);
            }
        }
        self.compute_edge_properties();
    }

    /// Inserts an edge, keeping the list sorted from bottom to top.
    fn insert_edge(&mut self, edge: Edge) {
        self.edges.push(edge);
        let edges = &mut self.edges;
        let mut ix = edges.len() - 1;
        while ix > 0 {
            let prev_fpos = edges[ix - 1].fpos;
            if prev_fpos < edge.fpos {
                break;
            }
            // At one height, edges against the major direction come first.
            if prev_fpos == edge.fpos && edge.dir == self.major_dir {
                break;
            }
            edges[ix] = edges[ix - 1];
            ix -= 1;
        }
        edges[ix] = edge;
    }

    fn append_segment(&mut self, segment_ix: usize, edge_ix: usize) {
        let edge = &mut self.edges[edge_ix];
        let (first, last) = (edge.first, edge.last);
        edge.last = segment_ix;
        self.segments[segment_ix].edge_next = Some(first);
        self.segments[last].edge_next = Some(segment_ix);
    }

    fn compute_edge_properties(&mut self) {
        let segments = &self.segments;
        let edges = &mut self.edges;
        for edge_ix in 0..edges.len() {
            let mut roundness = 0;
            let mut straightness = 0;
            let mut segment_ix = edges[edge_ix].first;
            let last_segment_ix = edges[edge_ix].last;
            loop {
                let edge = edges[edge_ix];
                let segment = &segments[segment_ix];
                if segment.round {
                    roundness += 1;
                } else {
                    straightness += 1;
                }
                let is_serif = segment.serif.is_some_and(|serif| {
                    segments[serif].edge.is_some() && segments[serif].edge != Some(edge_ix)
                });
                let has_link = segment.link.is_some_and(|l| segments[l].edge.is_some());
                if is_serif || has_link {
                    let (edge2, segment2) = if is_serif {
                        (edge.serif, segment.serif)
                    } else {
                        (edge.link, segment.link)
                    };
                    let edge2 = match (edge2, segment2) {
                        (Some(edge2), Some(segment2)) => {
                            let edge_delta = (edge.fpos - edges[edge2].fpos).abs();
                            let segment_delta = (segment.pos - segments[segment2].pos).abs();
                            if segment_delta < edge_delta {
                                segments[segment2].edge
                            } else {
                                Some(edge2)
                            }
                        }
                        (None, Some(segment2)) => segments[segment2].edge,
                        (edge2, None) => edge2,
                    };
                    if is_serif {
                        edges[edge_ix].serif = edge2;
                    } else {
                        edges[edge_ix].link = edge2;
                    }
                }
                if segment_ix == last_segment_ix {
                    break;
                }
                segment_ix = segment.edge_next.unwrap_or(last_segment_ix);
            }
            let edge = &mut edges[edge_ix];
            edge.round = roundness > 0 && roundness >= straightness;
            if edge.serif.is_some() && edge.link.is_some() {
                edge.serif = None;
            }
        }
    }

    /// `af_latin_hints_compute_blue_edges`.
    fn compute_blue_edges(&mut self, units_per_em: i32, scale: i32, blues: &[(Blue, ScaledBlue)]) {
        let initial = mul_fix(units_per_em / 40, scale).min(64 / 2);
        for edge in &mut self.edges {
            let mut best = None;
            let mut best_dist = initial;
            for (unscaled, scaled) in blues {
                if !scaled.active {
                    continue;
                }
                let is_major = edge.dir == self.major_dir;
                if !(unscaled.top ^ is_major) {
                    continue;
                }
                let dist = mul_fix((edge.fpos - unscaled.position).abs(), scale);
                if dist < best_dist {
                    best_dist = dist;
                    best = Some(scaled.position_fitted);
                }
                // Round edges may sit on the overshoot line instead.
                if edge.round && dist != 0 {
                    let is_under = edge.fpos < unscaled.position;
                    if unscaled.top ^ is_under {
                        let dist = mul_fix((edge.fpos - unscaled.overshoot).abs(), scale);
                        if dist < best_dist {
                            best_dist = dist;
                            best = Some(scaled.overshoot_fitted);
                        }
                    }
                }
            }
            if best.is_some() {
                edge.blue = best;
            }
        }
    }

    /// `af_latin_hint_edges`: the grid-fitting proper.
    fn hint_edges(&mut self) {
        let edges = &mut self.edges;
        let mut anchor: Option<usize> = None;
        // Blue edges first.
        for edge_ix in 0..edges.len() {
            if edges[edge_ix].done {
                continue;
            }
            let link = edges[edge_ix].link;
            let (blue, edge1, edge2) = if let Some(blue) = edges[edge_ix].blue {
                (blue, edge_ix, link)
            } else if let Some((blue, l)) = link.and_then(|l| Some((edges[l].blue?, l))) {
                (blue, l, Some(edge_ix))
            } else {
                continue;
            };
            edges[edge1].pos = blue;
            edges[edge1].done = true;
            if let Some(edge2) = edge2 {
                if edges[edge2].blue.is_none() {
                    edges[edge2].done = true;
                    align_linked_edge(edges, edge1, edge2);
                }
            }
            if anchor.is_none() {
                anchor = Some(edge_ix);
            }
        }
        // Then the remaining stems, bottom to top.
        let mut serif_count = 0;
        for edge_ix in 0..edges.len() {
            if edges[edge_ix].done {
                continue;
            }
            let Some(edge2_ix) = edges[edge_ix].link else {
                serif_count += 1;
                continue;
            };
            if edges[edge2_ix].blue.is_some() {
                edges[edge2_ix].done = true;
                align_linked_edge(edges, edge2_ix, edge_ix);
                continue;
            }
            let edge = edges[edge_ix];
            let edge2 = edges[edge2_ix];
            let original_len = edge2.opos - edge.opos;
            let cur_len = stem_width(original_len);
            let (u_off, d_off) = if cur_len <= 64 { (32, 32) } else { (38, 26) };
            if let Some(anchor_ix) = anchor {
                let anchor = edges[anchor_ix];
                let original_pos = anchor.pos + (edge.opos - anchor.opos);
                let original_center = original_pos + (original_len >> 1);
                if edge2.done {
                    edges[edge_ix].pos = edge2.pos - cur_len;
                } else if cur_len < 96 {
                    let rounded = pix_round(original_center);
                    let delta1 = (original_center - (rounded - u_off)).abs();
                    let delta2 = (original_center - (rounded + d_off)).abs();
                    let center = if delta1 < delta2 {
                        rounded - u_off
                    } else {
                        rounded + d_off
                    };
                    edges[edge_ix].pos = center - cur_len / 2;
                    edges[edge2_ix].pos = center + cur_len / 2;
                } else {
                    let pos1 = pix_round(original_pos);
                    let delta1 = (pos1 + (cur_len >> 1) - original_center).abs();
                    let pos2 = pix_round(original_pos + original_len) - cur_len;
                    let delta2 = (pos2 + (cur_len >> 1) - original_center).abs();
                    let pos = if delta1 < delta2 { pos1 } else { pos2 };
                    edges[edge_ix].pos = pos;
                    edges[edge2_ix].pos = pos + cur_len;
                }
                edges[edge_ix].done = true;
                edges[edge2_ix].done = true;
                if edge_ix > 0 {
                    keep_order_below(edges, edge_ix);
                }
            } else {
                // The first stem becomes the anchor for all others.
                if cur_len < 96 {
                    let original_center = edge.opos + (original_len >> 1);
                    let mut center = pix_round(original_center);
                    let error1 = (original_center - (center - u_off)).abs();
                    let error2 = (original_center - (center + d_off)).abs();
                    if error1 < error2 {
                        center -= u_off;
                    } else {
                        center += d_off;
                    }
                    edges[edge_ix].pos = center - cur_len / 2;
                    edges[edge2_ix].pos = edges[edge_ix].pos + cur_len;
                } else {
                    edges[edge_ix].pos = pix_round(edge.opos);
                }
                edges[edge_ix].done = true;
                align_linked_edge(edges, edge_ix, edge2_ix);
                anchor = Some(edge_ix);
            }
        }
        if serif_count == 0 && anchor.is_some() {
            return;
        }
        // Finally serifs and edges that belong to no stem.
        for edge_ix in 0..edges.len() {
            let edge = edges[edge_ix];
            if edge.done {
                continue;
            }
            let near_serif = edge
                .serif
                .filter(|&serif| (edges[serif].opos - edge.opos).abs() < 64 + 16);
            if let Some(serif) = near_serif {
                edges[edge_ix].pos = edges[serif].pos + (edge.opos - edges[serif].opos);
            } else if let Some(anchor_ix) = anchor {
                let before = edges[..edge_ix].iter().rposition(|e| e.done);
                let after = edges[edge_ix + 1..]
                    .iter()
                    .position(|e| e.done)
                    .map(|i| i + edge_ix + 1);
                edges[edge_ix].pos = match (before, after) {
                    (Some(before), Some(after)) => {
                        let (before, after) = (edges[before], edges[after]);
                        if after.opos == before.opos {
                            before.pos
                        } else {
                            before.pos
                                + mul_div(
                                    edge.opos - before.opos,
                                    after.pos - before.pos,
                                    after.opos - before.opos,
                                )
                        }
                    }
                    _ => {
                        let anchor = edges[anchor_ix];
                        anchor.pos + ((edge.opos - anchor.opos + 16) & !31)
                    }
                };
            } else {
                anchor = Some(edge_ix);
                edges[edge_ix].pos = pix_round(edge.opos);
            }
            edges[edge_ix].done = true;
            keep_order_below(edges, edge_ix);
            keep_order_above(edges, edge_ix);
        }
    }

    /// `af_glyph_hints_align_edge_points`.
    fn align_edge_points(&self, glyph: &mut Glyph) {
        for segment in &self.segments {
            let Some(edge) = segment.edge else {
                continue;
            };
            let pos = self.edges[edge].pos;
            let mut point_ix = segment.first;
            loop {
                let point = &mut glyph.points[point_ix];
                point.y = pos;
                point.touched = true;
                if point_ix == segment.last {
                    break;
                }
                point_ix = next_point(&glyph.contours, point_ix);
            }
        }
    }

    /// `af_glyph_hints_align_strong_points`: places untouched strong points
    /// between the edges that enclose them.
    fn align_strong_points(&mut self, glyph: &mut Glyph) {
        let edges = &mut self.edges;
        let (Some(&first), Some(&last)) = (edges.first(), edges.last()) else {
            return;
        };
        for point in &mut glyph.points {
            if point.touched || point.weak {
                continue;
            }
            let (u, ou) = (point.fy, point.oy);
            point.touched = true;
            if first.fpos - u >= 0 {
                point.y = first.pos - (first.opos - ou);
                continue;
            }
            if u - last.fpos >= 0 {
                point.y = last.pos + (ou - last.opos);
                continue;
            }
            // Short edge lists are searched linearly, which picks a different
            // edge than bisection when several share a height.
            let min_ix = if edges.len() <= 8 {
                edges.iter().position(|e| e.fpos >= u).unwrap_or(0)
            } else {
                let (mut min_ix, mut max_ix) = (0, edges.len());
                let mut exact = None;
                while min_ix < max_ix {
                    let mid_ix = (min_ix + max_ix) >> 1;
                    let fpos = edges[mid_ix].fpos;
                    if u < fpos {
                        max_ix = mid_ix;
                    } else if u > fpos {
                        min_ix = mid_ix + 1;
                    } else {
                        exact = Some(mid_ix);
                        break;
                    }
                }
                exact.unwrap_or(min_ix)
            };
            if edges.get(min_ix).is_some_and(|e| e.fpos == u) {
                point.y = edges[min_ix].pos;
                continue;
            }
            let Some(before_ix) = min_ix.checked_sub(1) else {
                point.touched = false;
                continue;
            };
            let before = edges[before_ix];
            let scale = if before.scale == 0 {
                let after = edges[min_ix];
                let scale = div_fix(after.pos - before.pos, after.fpos - before.fpos);
                edges[before_ix].scale = scale;
                scale
            } else {
                before.scale
            };
            point.y = before.pos + mul_fix(u - before.fpos, scale);
        }
    }
}

fn next_point(contours: &[(usize, usize)], index: usize) -> usize {
    match contours.iter().find(|c| c.0 <= index && index <= c.1) {
        Some(&contour) => next_in(contour, index),
        None => index,
    }
}

fn prev_point(contours: &[(usize, usize)], index: usize) -> usize {
    match contours.iter().find(|c| c.0 <= index && index <= c.1) {
        Some(&contour) => prev_in(contour, index),
        None => index,
    }
}

/// `af_latin_compute_stem_width` without `AF_LATIN_HINTS_STEM_ADJUST`, as
/// light hinting runs it: stems keep their scaled thickness.
fn stem_width(width: i32) -> i32 {
    width
}

/// `af_latin_align_linked_edge`.
fn align_linked_edge(edges: &mut [Edge], base: usize, stem: usize) {
    let width = edges[stem].opos - edges[base].opos;
    edges[stem].pos = edges[base].pos + stem_width(width);
}

/// Pulls an edge up to the one below it when hinting swapped their order.
fn keep_order_below(edges: &mut [Edge], edge_ix: usize) {
    let Some(below_ix) = edge_ix.checked_sub(1) else {
        return;
    };
    let below = edges[below_ix];
    if edges[edge_ix].pos >= below.pos {
        return;
    }
    let Some(link) = edges[edge_ix].link else {
        return;
    };
    if (edges[link].pos - below.pos).abs() > 16 {
        edges[edge_ix].pos = below.pos;
    }
}

/// Pulls an edge down to the finished one above it when hinting swapped them.
fn keep_order_above(edges: &mut [Edge], edge_ix: usize) {
    let Some(&above) = edges.get(edge_ix + 1) else {
        return;
    };
    if !above.done || edges[edge_ix].pos <= above.pos {
        return;
    }
    let Some(below_ix) = edge_ix.checked_sub(1) else {
        return;
    };
    let Some(link) = edges[edge_ix].link else {
        return;
    };
    if (edges[link].pos - edges[below_ix].pos).abs() > 16 {
        edges[edge_ix].pos = above.pos;
    }
}

/// `af_glyph_hints_align_weak_points`: interpolates untouched points between
/// their touched neighbours, like the TrueType `IUP` instruction.
fn align_weak_points(glyph: &mut Glyph) {
    for point in &mut glyph.points {
        point.u = point.y;
        point.v = point.oy;
    }
    for &(first, last) in &glyph.contours {
        let points = &mut glyph.points[first..=last];
        let Some(first_touched) = points.iter().position(|p| p.touched) else {
            continue;
        };
        let last_ix = points.len() - 1;
        let mut point_ix = first_touched;
        let mut last_touched;
        'outer: loop {
            while point_ix < last_ix && points[point_ix + 1].touched {
                point_ix += 1;
            }
            last_touched = point_ix;
            point_ix += 1;
            loop {
                if point_ix > last_ix {
                    break 'outer;
                }
                if points[point_ix].touched {
                    break;
                }
                point_ix += 1;
            }
            iup_interpolate(
                points,
                last_touched + 1,
                point_ix - 1,
                last_touched,
                point_ix,
            );
        }
        if last_touched == first_touched {
            // One touched point shifts the whole contour.
            let delta = points[first_touched].u - points[first_touched].v;
            if delta != 0 {
                for (ix, point) in points.iter_mut().enumerate() {
                    if ix != first_touched {
                        point.u = point.v + delta;
                    }
                }
            }
        } else {
            if last_touched < last_ix {
                iup_interpolate(
                    points,
                    last_touched + 1,
                    last_ix,
                    last_touched,
                    first_touched,
                );
            }
            if first_touched > 0 {
                iup_interpolate(points, 0, first_touched - 1, last_touched, first_touched);
            }
        }
    }
    for point in &mut glyph.points {
        point.y = point.u;
    }
}

fn iup_interpolate(points: &mut [Point], p1: usize, p2: usize, ref1: usize, ref2: usize) {
    if p1 > p2 {
        return;
    }
    let (mut a, mut b) = (points[ref1], points[ref2]);
    if a.v > b.v {
        std::mem::swap(&mut a, &mut b);
    }
    let (u1, v1, u2, v2) = (a.u, a.v, b.u, b.v);
    let (d1, d2) = (u1 - v1, u2 - v2);
    let scale = if u1 == u2 || v1 == v2 {
        None
    } else {
        Some(div_fix(u2 - u1, v2 - v1))
    };
    for point in &mut points[p1..=p2] {
        point.u = if point.v <= v1 {
            point.v + d1
        } else if point.v >= v2 {
            point.v + d2
        } else {
            match scale {
                Some(scale) => u1 + mul_fix(point.v - v1, scale),
                None => u1,
            }
        };
    }
}

/// `AF_LatinBlue` in font units.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Blue {
    position: i32,
    overshoot: i32,
    ascender: i32,
    descender: i32,
    top: bool,
    /// The x-height zone, which the vertical scale is adjusted to.
    adjustment: bool,
}

/// A blue zone at one pixel size.
#[derive(Clone, Copy, Debug)]
struct ScaledBlue {
    position_fitted: i32,
    overshoot_fitted: i32,
    active: bool,
}

/// `AF_LatinMetrics` for the vertical axis of one script.
#[derive(Debug, Default)]
struct Metrics {
    blues: Vec<Blue>,
    widths: Vec<i32>,
    edge_distance_threshold: i32,
}

/// `af_sort_and_quantize_widths`.
fn sort_and_quantize_widths(widths: &mut Vec<i32>, threshold: i32) {
    if widths.len() <= 1 {
        return;
    }
    widths.sort_unstable();
    let table = widths.as_mut_slice();
    let mut cur_ix = 0;
    let mut cur_val = table[cur_ix];
    let last_ix = table.len() - 1;
    let mut ix = 1;
    while ix < table.len() {
        if (table[ix] - cur_val) > threshold || ix == last_ix {
            let mut sum = 0;
            if (table[ix] - cur_val <= threshold) && ix == last_ix {
                ix += 1;
            }
            for value in &mut table[cur_ix..ix] {
                sum += *value;
                *value = 0;
            }
            // Dividing by the index, not the cluster size, is FreeType's quirk.
            table[cur_ix] = sum / ix as i32;
            if ix < last_ix {
                cur_ix = ix + 1;
                cur_val = table[cur_ix];
            }
        }
        ix += 1;
    }
    cur_ix = 1;
    for ix in 1..table.len() {
        if table[ix] != 0 {
            table[cur_ix] = table[ix];
            cur_ix += 1;
        }
    }
    widths.truncate(cur_ix);
}

/// A glyph's points in font units, by contour, for measuring blue zones.
fn unit_contours(face: &Face, glyph: u16) -> Vec<Vec<(i32, i32, bool)>> {
    face.grid_outline(glyph)
        .contours
        .iter()
        .filter(|contour| !contour.is_empty())
        .map(|contour| {
            contour
                .iter()
                .map(|p| (p.x.round() as i32, p.y.round() as i32, p.on_curve))
                .collect()
        })
        .collect()
}

impl Metrics {
    fn new(face: &Face, script: &Script) -> Self {
        let units_per_em = i32::from(face.units_per_em());
        let widths = Self::widths(face, script, units_per_em);
        let standard = widths
            .first()
            .copied()
            .unwrap_or_else(|| derived_constant(units_per_em, 50));
        Metrics {
            blues: Self::blues(face, script, units_per_em),
            widths,
            edge_distance_threshold: standard / 5,
        }
    }

    /// `af_latin_metrics_init_widths`: stem heights of the standard character.
    fn widths(face: &Face, script: &Script, units_per_em: i32) -> Vec<i32> {
        let mut widths = Vec::new();
        let standard = script
            .standard
            .chars()
            .find_map(|c| face.glyph_id(c).filter(|&g| g != 0));
        let Some(standard) = standard else {
            return widths;
        };
        let mut glyph = Glyph::load(face, standard);
        if glyph.points.is_empty() {
            return widths;
        }
        let mut axis = Axis::new(glyph.clockwise);
        axis.compute_segments(&mut glyph);
        axis.link_segments(units_per_em, 0);
        for (ix, segment) in axis.segments.iter().enumerate() {
            let Some(link) = segment.link else {
                continue;
            };
            if link > ix && axis.segments[link].link == Some(ix) {
                if widths.len() >= MAX_WIDTHS {
                    break;
                }
                widths.push((segment.pos - axis.segments[link].pos).abs());
            }
        }
        if widths.is_empty() {
            widths.push(0);
        }
        sort_and_quantize_widths(&mut widths, units_per_em / 100);
        widths
    }

    /// `af_latin_metrics_init_blues`.
    fn blues(face: &Face, script: &Script, units_per_em: i32) -> Vec<Blue> {
        let flat_threshold = units_per_em / 14;
        let mut blues: Vec<Blue> = Vec::new();
        for string in script.blues {
            let mut ascender = i32::MIN;
            let mut descender = i32::MAX;
            let mut flats = Vec::new();
            let mut rounds = Vec::new();
            for ch in string.chars.chars() {
                let Some(glyph) = face.glyph_id(ch).filter(|&g| g != 0) else {
                    continue;
                };
                let contours = unit_contours(face, glyph);
                if contours.iter().map(Vec::len).sum::<usize>() <= 2 {
                    continue;
                }
                // The contour holding the extreme point, and the point.
                let mut best_y: Option<i32> = None;
                let mut best: Option<(usize, usize)> = None;
                for (contour_ix, contour) in contours.iter().enumerate() {
                    if contour.len() < 2 {
                        continue;
                    }
                    for (point_ix, &(_, y, _)) in contour.iter().enumerate() {
                        let better = match best_y {
                            None => true,
                            Some(best_y) if string.top => y > best_y,
                            Some(best_y) => y < best_y,
                        };
                        if better {
                            best_y = Some(y);
                            best = Some((contour_ix, point_ix));
                        }
                        if better == string.top {
                            ascender = ascender.max(y);
                        } else {
                            descender = descender.min(y);
                        }
                    }
                }
                let (Some((contour_ix, best_ix)), Some(best_y)) = (best, best_y) else {
                    continue;
                };
                let contour = &contours[contour_ix];
                let len = contour.len();
                let best_x = contour[best_ix].0;
                let on = |ix: usize| contour[ix].2;
                let (mut on_first, mut on_last) = if on(best_ix) {
                    (Some(best_ix), Some(best_ix))
                } else {
                    (None, None)
                };
                let (mut segment_first, mut segment_last) = (best_ix, best_ix);
                // Extend the flat part around the extremum in both directions.
                let leaves = |ix: usize| {
                    let dist = (contour[ix].1 - best_y).abs();
                    dist > 5 && (contour[ix].0 - best_x).abs() <= 20 * dist
                };
                for step in (0..len).rev() {
                    let ix = (step + best_ix) % len;
                    if leaves(ix) {
                        break;
                    }
                    segment_first = ix;
                    if on(ix) {
                        on_first = Some(ix);
                        if on_last.is_none() {
                            on_last = Some(ix);
                        }
                    }
                }
                for step in 0..len {
                    let ix = (step + best_ix + 1) % len;
                    if leaves(ix) {
                        break;
                    }
                    segment_last = ix;
                    if on(ix) {
                        on_last = Some(ix);
                        if on_first.is_none() {
                            on_first = Some(ix);
                        }
                    }
                }
                let is_round = match (on_first, on_last) {
                    (Some(first), Some(last))
                        if (contour[last].0 - contour[first].0).abs() > flat_threshold =>
                    {
                        false
                    }
                    _ => !on(segment_first) || !on(segment_last),
                };
                if is_round {
                    rounds.push(best_y);
                } else {
                    flats.push(best_y);
                }
            }
            if flats.is_empty() && rounds.is_empty() {
                continue;
            }
            rounds.sort_unstable();
            flats.sort_unstable();
            let (mut position, mut overshoot) = if flats.is_empty() {
                (rounds[rounds.len() / 2], rounds[rounds.len() / 2])
            } else if rounds.is_empty() {
                (flats[flats.len() / 2], flats[flats.len() / 2])
            } else {
                (flats[flats.len() / 2], rounds[rounds.len() / 2])
            };
            if overshoot != position && (string.top ^ (overshoot > position)) {
                position = (overshoot + position) / 2;
                overshoot = position;
            }
            blues.push(Blue {
                position,
                overshoot,
                ascender,
                descender,
                top: string.top,
                adjustment: string.x_height,
            });
        }
        // Keep neighbouring zones from overlapping: sort bottom to top, then
        // clip each zone against the next.
        let mut order: Vec<usize> = (0..blues.len()).collect();
        let low = |b: &Blue| if b.top { b.position } else { b.overshoot };
        let high = |b: &Blue| if b.top { b.overshoot } else { b.position };
        for i in 1..order.len() {
            for j in (1..=i).rev() {
                if low(&blues[order[j]]) >= low(&blues[order[j - 1]]) {
                    break;
                }
                order.swap(j, j - 1);
            }
        }
        for pair in order.windows(2) {
            let limit = high(&blues[pair[1]]);
            let zone = &mut blues[pair[0]];
            if high(zone) > limit {
                if zone.top {
                    zone.overshoot = limit;
                } else {
                    zone.position = limit;
                }
            }
        }
        blues
    }

    /// `af_latin_metrics_scale_dim` for the vertical axis: the adjusted
    /// vertical scale and the blue zones at that scale.
    fn scale(&self, scale: i32, units_per_em: i32) -> (i32, Vec<ScaledBlue>) {
        let mut y_scale = scale;
        // Nudge the scale so that the x-height lands on a pixel boundary.
        if let Some(blue) = self.blues.iter().find(|b| b.adjustment) {
            let scaled = mul_fix(y_scale, blue.overshoot);
            let fitted = (scaled + 40) & !63;
            if scaled != fitted {
                let new_scale = mul_div(y_scale, fitted, scaled);
                let max_height = self
                    .blues
                    .iter()
                    .fold(units_per_em, |m, b| m.max(b.ascender).max(-b.descender));
                // The change may not move any height by two pixels or more.
                let dist = mul_fix(max_height, new_scale - y_scale).abs() & !127;
                if dist == 0 {
                    y_scale = new_scale;
                }
            }
        }
        let blues = self
            .blues
            .iter()
            .map(|blue| {
                let position = mul_fix(y_scale, blue.position);
                let overshoot = mul_fix(y_scale, blue.overshoot);
                let mut scaled = ScaledBlue {
                    position_fitted: position,
                    overshoot_fitted: overshoot,
                    active: false,
                };
                // Only zones flatter than three quarters of a pixel are used.
                let dist = mul_fix(blue.position - blue.overshoot, y_scale);
                if (-48..=48).contains(&dist) {
                    let mut delta = match dist.abs() {
                        d if d < 32 => 0,
                        d if d < 48 => 32,
                        _ => 64,
                    };
                    if dist < 0 {
                        delta = -delta;
                    }
                    scaled.position_fitted = pix_round(position);
                    scaled.overshoot_fitted = scaled.position_fitted - delta;
                    scaled.active = true;
                }
                scaled
            })
            .collect();
        (y_scale, blues)
    }
}

/// Per-face hinting data: the style of every mapped glyph, and blue zones
/// and standard stem widths per style, computed once from reference glyphs.
#[derive(Debug)]
pub struct Autohinter {
    metrics: [Metrics; SCRIPTS.len()],
    /// Script index and whether the glyph is a base character.
    styles: HashMap<u16, (u8, bool)>,
}

impl Autohinter {
    /// Analyses a face. This reads a few dozen reference glyphs.
    pub fn new(face: &Face) -> Self {
        let mut styles: HashMap<u16, (u8, bool)> = HashMap::new();
        for &(first, last, script, base) in RANGES {
            for glyph in (first..=last)
                .filter_map(char::from_u32)
                .filter_map(|c| face.glyph_id(c))
            {
                // A glyph shared between scripts takes the earlier style, and
                // stays a non-base glyph once any character marked it so.
                let entry = styles.entry(glyph).or_insert((script, base));
                if script <= entry.0 {
                    *entry = (script, entry.1 && base);
                }
            }
        }
        let metrics = std::array::from_fn(|ix| {
            if styles
                .values()
                .any(|&(script, _)| usize::from(script) == ix)
            {
                Metrics::new(face, &SCRIPTS[ix])
            } else {
                Metrics::default()
            }
        });
        Autohinter { metrics, styles }
    }

    /// The glyph's outline hinted for `size` pixels per em: path commands in
    /// pixels with y pointing up.
    ///
    /// Horizontal positions are the unhinted ones, on FreeType's 1/64 pixel
    /// grid. Glyphs of scripts the hinter does not know only get that scaling.
    pub fn hinted_path(&self, face: &Face, glyph: u16, size: f32) -> Vec<PathCommand> {
        self.hint(face, glyph, size).to_path()
    }

    /// The glyph's points hinted for `size` pixels per em, in 26.6 fixed
    /// point pixels and in the order of [`Face::grid_outline`]. This is the
    /// form FreeType reports hinted outlines in.
    pub fn hinted_points(&self, face: &Face, glyph: u16, size: f32) -> Vec<(i32, i32)> {
        let outline = self.hint(face, glyph, size);
        outline.points.iter().map(|p| (p.ox, p.y)).collect()
    }

    fn hint(&self, face: &Face, glyph: u16, size: f32) -> Glyph {
        let mut outline = Glyph::load(face, glyph);
        if outline.points.is_empty() || outline.units_per_em == 0 || size.is_nan() || size <= 0.0 {
            return Glyph::default();
        }
        let scale = div_fix((size * 64.0) as i32, outline.units_per_em);
        let style = self.styles.get(&glyph).copied();
        let metrics = style.map(|(script, _)| &self.metrics[usize::from(script)]);
        let Some(metrics) = metrics.filter(|m| !m.blues.is_empty()) else {
            outline.scale(scale, scale);
            return outline;
        };
        let (y_scale, scaled_blues) = metrics.scale(scale, outline.units_per_em);
        outline.scale(scale, y_scale);
        let mut axis = Axis::new(outline.clockwise);
        axis.compute_segments(&mut outline);
        axis.link_segments(
            outline.units_per_em,
            metrics.widths.last().copied().unwrap_or(0),
        );
        axis.compute_edges(y_scale, metrics.edge_distance_threshold);
        if style.is_none_or(|(_, base)| base) {
            let blues: Vec<(Blue, ScaledBlue)> =
                metrics.blues.iter().copied().zip(scaled_blues).collect();
            axis.compute_blue_edges(outline.units_per_em, y_scale, &blues);
        }
        axis.hint_edges();
        axis.align_edge_points(&mut outline);
        axis.align_strong_points(&mut outline);
        align_weak_points(&mut outline);
        outline
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]
    use super::*;
    use crate::sfnt::FontFile;

    #[test]
    fn dump() {
        let path = format!(
            "{}/tests/data/fonts/publicsans-ijwRs572Xtc6ZYQws9YVwnNGfJ7QwOk1.ttf",
            env!("CARGO_MANIFEST_DIR")
        );
        let file = FontFile::parse(std::fs::read(path).unwrap(), 0).unwrap();
        let face = file.instance(&[(*b"wght", 400.0)]);
        let hinter = Autohinter::new(&face);
        println!("{:#?}", hinter.metrics[2]);
    }
}
