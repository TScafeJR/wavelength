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
//! module only approximates; see [`GridFit::lines`].

use crate::sfnt::{Face, PathCommand};

/// The smallest and largest pixel sizes that are fitted.
const SIZES: std::ops::RangeInclusive<f32> = 8.0..=18.0;

/// How far the band between the two lines may shrink or grow when both are
/// rounded at the true size without looking further.
const PLAIN: std::ops::RangeInclusive<f32> = 0.9..=1.1;
/// The least the band may shrink to in any case.
const BAND_MIN: f32 = 0.87;
/// The most the band may grow to: for lines rounded at the true size, and for
/// lines rounded as if the text were one pixel larger.
const BAND_MAX: f32 = 8.0 / 7.0;
const BAND_MAX_LARGER: f32 = 7.0 / 6.0;
/// The most either line may be scaled up by.
const LINE_MAX: f32 = 1.12;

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
    /// This reproduces about four in five of Chrome's decisions. Both lines
    /// rounded to the nearest pixel are taken when the band between them
    /// keeps its height within a tenth. Otherwise the lines are rounded as
    /// they would be one pixel size up, which is how Chrome often ends up
    /// rounding both of them upwards, then again at the true size with more
    /// leeway. Failing all that, only the x-height is rounded.
    fn lines(&self, size: f32) -> (Option<f32>, Option<f32>) {
        let at = |units: f32, size: f32| r64(units * size / self.units_per_em);
        let (x, c) = (at(self.x_height, size), at(self.cap_height, size));
        let band = c - x;
        if band <= 0.0 {
            return (None, None);
        }
        let growth = |nx: f32, nc: f32| (nc - nx) / band;
        let sound = |nx: f32, nc: f32| nc > nx && nx > 0.0;
        let (ax, ac) = (round_half_up(x), round_half_up(c));
        if sound(ax, ac) && PLAIN.contains(&growth(ax, ac)) {
            return (Some(ax), Some(ac));
        }
        let bx = round_half_up(at(self.x_height, size + 1.0));
        let bc = round_half_up(at(self.cap_height, size + 1.0));
        if sound(bx, bc)
            && (BAND_MIN..BAND_MAX_LARGER).contains(&growth(bx, bc))
            && bx / x < LINE_MAX
            && bc / c < LINE_MAX
        {
            return (Some(bx), Some(bc));
        }
        if sound(ax, ac) && (BAND_MIN..BAND_MAX).contains(&growth(ax, ac)) {
            return (Some(ax), Some(ac));
        }
        ((ax > 0.0).then_some(ax), None)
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
