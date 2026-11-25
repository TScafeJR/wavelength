//! Vertical grid fitting of glyph outlines, as Chrome on macOS shows it.
//!
//! Measured from Chrome's pixels, not taken from a specification: at whole
//! pixel sizes from 8 to 18, text is drawn with every glyph of a font put
//! through one vertical warp, the same for all glyphs. Horizontal positions
//! are untouched. The warp moves two lines of the font onto pixel
//! boundaries, the x-height (the top of `o`) and the cap height (the top of
//! `X`), keeps the baseline and the top of the font's bounding box where they
//! are, and is linear in between. Other sizes are not fitted at all.
//!
//! Which pixel boundary each line goes to is a joint decision that this
//! module approximates closely; see [`GridFit::lines`].

use crate::sfnt::{Face, PathCommand};

/// The smallest and largest pixel sizes that are fitted.
const SIZES: std::ops::RangeInclusive<f32> = 8.0..=18.0;

/// How far the band between the lines may be distorted by plain rounding.
const PLAIN: std::ops::RangeInclusive<f32> = 0.9287..=1.0764;
/// The furthest plain rounding may lower the x-height, in pixels.
const MAX_DROP: f32 = 0.3172;
/// How far the text may be scaled up in search of a better pair, and the
/// distortion allowed there.
const MAX_SCALE: f32 = 1.053;
const SCALED: std::ops::RangeInclusive<f32> = 0.8723..=1.1756;
/// The distortion allowed when plain rounding is tried again.
const LENIENT: std::ops::RangeInclusive<f32> = 0.8711..=1.1405;
/// The scale that may lift the x-height to the next pixel on its own, and the
/// distortion allowed when only the x-height moves.
const MAX_SCALE_ALONE: f32 = 1.0376;
const ALONE: std::ops::RangeInclusive<f32> = 0.6371..=1.4674;

/// The reference lines of one face, in font units.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct GridFit {
    x_height: f32,
    cap_height: f32,
    top: f32,
    units_per_em: f32,
}

/// A position rounded to 1/64 pixel, as the fitted lines appear to be.
fn r64(v: f32) -> f32 {
    (v * 64.0 + 0.5).floor() / 64.0
}

fn round_half_up(v: f32) -> f32 {
    (v + 0.5).floor()
}

impl GridFit {
    /// Measures a face. `None` when it lacks an `o` or an `X` to measure, or
    /// when their heights make no sense as an x-height below a cap height.
    pub fn new(face: &Face) -> Option<Self> {
        let top_of = |c: char| {
            let outline = face.outline(face.glyph_id(c).filter(|&g| g != 0)?);
            outline
                .contours
                .iter()
                .flatten()
                .map(|p| p.y)
                .reduce(f32::max)
        };
        let x_height = top_of('o')?;
        let cap_height = top_of('X')?;
        // The top of the font's bounding box, from the `head` table.
        let head = face.file().table(b"head")?;
        let top = f32::from(i16::from_be_bytes([*head.get(42)?, *head.get(43)?]));
        (x_height > 0.0 && cap_height > x_height).then_some(GridFit {
            x_height,
            cap_height,
            top: top.max(cap_height),
            units_per_em: f32::from(face.units_per_em().max(1)),
        })
    }

    /// Where the x-height and the cap height go at `size`, in pixels above
    /// the baseline; `None` for a line that stays where it is.
    ///
    /// Fitted to about a thousand decisions measured from Chrome, of which it
    /// reproduces nine in ten. Both lines are rounded to the nearest pixel if
    /// that keeps the band between them much as it was. Otherwise the text is
    /// scaled up until rounding gives an acceptable pair, then plain rounding
    /// is tried with more leeway, and failing that only the x-height moves.
    fn lines(&self, size: f32) -> (Option<f32>, Option<f32>) {
        let at = |units: f32| r64(units * size / self.units_per_em);
        let (x, c) = (at(self.x_height), at(self.cap_height));
        let band = c - x;
        if band <= 0.0 {
            return (None, None);
        }
        let fits = |nx: f32, nc: f32, range: &std::ops::RangeInclusive<f32>| {
            nc > nx && nx > 0.0 && range.contains(&((nc - nx) / band))
        };
        let (ax, ac) = (round_half_up(x), round_half_up(c));
        if fits(ax, ac, &PLAIN) && x - ax <= MAX_DROP {
            return (Some(ax), Some(ac));
        }
        // The scales at which one of the lines starts to round to the next pixel.
        let mut scales = [
            (x.floor() + 0.5) / x,
            (x.floor() + 1.5) / x,
            (c.floor() + 0.5) / c,
            (c.floor() + 1.5) / c,
        ];
        scales.sort_by(f32::total_cmp);
        for scale in scales {
            if scale <= 1.0 || scale > MAX_SCALE {
                continue;
            }
            let nx = round_half_up(x * scale + 1e-4);
            let nc = round_half_up(c * scale + 1e-4);
            if fits(nx, nc, &SCALED) {
                return (Some(nx), Some(nc));
            }
        }
        if fits(ax, ac, &LENIENT) {
            return (Some(ax), Some(ac));
        }
        let lift = (x.floor() + 0.5) / x;
        let nx = if lift > 1.0 && lift <= MAX_SCALE_ALONE {
            x.floor() + 1.0
        } else {
            ax
        };
        let sound = nx > 0.0 && ALONE.contains(&((c - nx) / band));
        (sound.then_some(nx), None)
    }

    /// The warp at `size` as the points of a piecewise linear function from
    /// unfitted to fitted height, both in pixels. `None` when nothing moves.
    fn warp(&self, size: f32) -> Option<Vec<(f32, f32)>> {
        if !SIZES.contains(&size) || (size - size.round()).abs() > 1e-3 {
            return None;
        }
        let scale = size / self.units_per_em;
        let (x, c, top) = (
            self.x_height * scale,
            self.cap_height * scale,
            self.top * scale,
        );
        let (nx, nc) = self.lines(size);
        let dx = nx.map_or(0.0, |n| n - x);
        let dc = nc.map_or(0.0, |n| n - c);
        if dx == 0.0 && dc == 0.0 {
            return None;
        }
        // Half the band above the baseline and below the cap height moves
        // rigidly with those lines.
        let half = (c - x) / 2.0;
        let mut knots = vec![(half.min(x), half.min(x))];
        if nx.is_some() {
            knots.push((x, x + dx));
        }
        knots.push((c - half, c - half + dc));
        knots.push((c, c + dc));
        if top > c {
            knots.push((top, top));
        }
        Some(knots)
    }

    /// The glyph's outline at `size` pixels per em with the warp applied:
    /// path commands in pixels with y pointing up.
    pub fn fitted_path(&self, face: &Face, glyph: u16, size: f32) -> Vec<PathCommand> {
        let scale = size / self.units_per_em;
        let knots = self.warp(size);
        let fit = |y: f32| {
            let y = y * scale;
            let Some(knots) = &knots else {
                return y;
            };
            let (Some(first), Some(last)) = (knots.first(), knots.last()) else {
                return y;
            };
            if y <= first.0 || y >= last.0 {
                return y;
            }
            let after = knots.iter().position(|k| k.0 >= y).unwrap_or(0).max(1);
            let (a, b) = (knots[after - 1], knots[after]);
            if b.0 <= a.0 {
                return y + (b.1 - b.0);
            }
            a.1 + (y - a.0) * (b.1 - a.1) / (b.0 - a.0)
        };
        // The points themselves are moved; implied points follow from them.
        let mut outline = face.outline(glyph);
        for point in outline.contours.iter_mut().flatten() {
            point.x *= scale;
            point.y = fit(point.y);
        }
        outline.to_path()
    }
}
