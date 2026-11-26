//! Font file access: sfnt tables, variation instances, metrics and outlines.
//!
//! A [`FontFile`] owns the bytes of one TrueType or OpenType font (or one
//! member of a `.ttc` collection). A [`Face`] is that file pinned to a point in
//! its variation space, and answers every per-glyph question: which glyph a
//! character maps to, how far it advances, and what its outline looks like.
//!
//! Variable fonts follow HarfBuzz: axis values are normalised to 2.14 fixed
//! point and run through `avar` before any delta is computed, so instances
//! land on exactly the coordinates Chrome uses.
//!
//! Outlines come from `glyf`, or from `CFF ` and `CFF2` through [`crate::cff`].

use std::sync::Arc;

use crate::cff;

/// Composite glyphs nested deeper than this are treated as empty.
const MAX_COMPOSITE_DEPTH: u32 = 8;
/// The most component glyphs one outline may pull in, however it nests.
const MAX_COMPONENTS: u32 = 2048;

/// A bounds-checked big-endian view of table bytes.
///
/// Reads past the end return zero, so a truncated table reads as empty
/// counts and null offsets instead of failing.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Bytes<'a>(pub(crate) &'a [u8]);

impl<'a> Bytes<'a> {
    pub(crate) fn is_empty(self) -> bool {
        self.0.is_empty()
    }

    pub(crate) fn u8(self, at: usize) -> u8 {
        self.0.get(at).copied().unwrap_or(0)
    }

    pub(crate) fn u16(self, at: usize) -> u16 {
        match self.0.get(at..).and_then(|rest| rest.get(..2)) {
            Some(&[a, b]) => u16::from_be_bytes([a, b]),
            _ => 0,
        }
    }

    pub(crate) fn i16(self, at: usize) -> i16 {
        self.u16(at) as i16
    }

    pub(crate) fn u32(self, at: usize) -> u32 {
        match self.0.get(at..).and_then(|rest| rest.get(..4)) {
            Some(&[a, b, c, d]) => u32::from_be_bytes([a, b, c, d]),
            _ => 0,
        }
    }

    pub(crate) fn i32(self, at: usize) -> i32 {
        self.u32(at) as i32
    }

    /// The bytes from `at` onwards, or nothing if `at` is past the end.
    pub(crate) fn at(self, at: usize) -> Bytes<'a> {
        Bytes(self.0.get(at..).unwrap_or(&[]))
    }

    /// The subtable an offset points to. A zero offset means "absent".
    pub(crate) fn sub(self, offset: usize) -> Bytes<'a> {
        if offset == 0 {
            Bytes(&[])
        } else {
            self.at(offset)
        }
    }

    fn slice(self, start: usize, len: usize) -> Bytes<'a> {
        let rest = self.at(start);
        Bytes(rest.0.get(..len).unwrap_or(rest.0))
    }
}

/// One variation axis from the `fvar` table, in user-space units.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Axis {
    /// The four-byte axis tag, such as `wght`.
    pub tag: [u8; 4],
    /// The smallest value the axis accepts.
    pub min: f32,
    /// The value the font's stored outlines correspond to.
    pub default: f32,
    /// The largest value the axis accepts.
    pub max: f32,
}

/// The names a font file gives itself, used to match installed fonts.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct FontNames {
    /// The family name (name ID 1), such as "Arial".
    pub family: String,
    /// The typographic family (name ID 16), when it differs from `family`.
    pub typographic_family: Option<String>,
    /// The style within the family (name ID 2), such as "Bold Italic".
    pub subfamily: String,
    /// The full name (name ID 4), such as "Arial Bold Italic".
    pub full: String,
    /// The PostScript name (name ID 6), such as "Arial-BoldItalicMT".
    pub postscript: String,
}

/// Vertical metrics and decoration geometry of a [`Face`], in font units.
///
/// The three sets of ascent and descent a font carries are all reported; which
/// one applies is a platform decision left to the caller. Positive is up,
/// except for `win_descent` and `strikeout_size`/`underline_thickness`, which
/// are magnitudes.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct FaceMetrics {
    /// The average width of a character, from `OS/2`.
    pub average_width: f32,
    /// How wide the box around all glyphs is, from `head`.
    pub widest: f32,
    /// `hhea` ascender.
    pub hhea_ascender: f32,
    /// `hhea` descender, normally negative.
    pub hhea_descender: f32,
    /// `hhea` line gap.
    pub hhea_line_gap: f32,
    /// Whether the font has an `OS/2` table; the fields below are zero if not.
    pub has_os2: bool,
    /// `OS/2` typographic ascender.
    pub typo_ascender: f32,
    /// `OS/2` typographic descender, normally negative.
    pub typo_descender: f32,
    /// `OS/2` typographic line gap.
    pub typo_line_gap: f32,
    /// `OS/2` Windows ascent.
    pub win_ascent: f32,
    /// `OS/2` Windows descent, a positive distance below the baseline.
    pub win_descent: f32,
    /// The `USE_TYPO_METRICS` bit of `OS/2` `fsSelection`.
    pub use_typo_metrics: bool,
    /// Height of lowercase letters, when the font records it.
    pub x_height: Option<f32>,
    /// Height of capital letters, when the font records it.
    pub cap_height: Option<f32>,
    /// Top of the underline relative to the baseline, from `post`.
    pub underline_position: f32,
    /// Thickness of the underline, from `post`.
    pub underline_thickness: f32,
    /// Top of the strikeout relative to the baseline, from `OS/2`.
    pub strikeout_position: f32,
    /// Thickness of the strikeout, from `OS/2`.
    pub strikeout_size: f32,
}

/// A point of a glyph outline, in font units with the y axis pointing up.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct OutlinePoint {
    /// Horizontal position.
    pub x: f32,
    /// Vertical position; positive is above the baseline.
    pub y: f32,
    /// Whether the outline passes through this point. Off-curve points are
    /// quadratic control points.
    pub on_curve: bool,
}

/// A glyph outline as closed TrueType contours.
///
/// Points follow the TrueType convention: two consecutive off-curve points
/// imply an on-curve point midway between them, the last point connects back
/// to the first, and a contour may start on an off-curve point.
/// [`Outline::to_path`] expands this into explicit segments.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Outline {
    /// The closed contours, each a cyclic list of points.
    pub contours: Vec<Vec<OutlinePoint>>,
}

/// One drawing command of an expanded outline.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum PathCommand {
    /// Start a new contour at `(x, y)`.
    MoveTo(f32, f32),
    /// A straight line to `(x, y)`.
    LineTo(f32, f32),
    /// A quadratic curve with control point `(cx, cy)` ending at `(x, y)`.
    QuadTo(f32, f32, f32, f32),
    /// Close the contour. The command before it already returns to the start.
    Close,
}

impl Outline {
    /// Makes every stroke thicker by `amount`, half of it on either side.
    pub fn embolden(&mut self, amount: f32) {
        // Twice the area; which way the outside runs decides which side is out.
        let area: f32 = self
            .contours
            .iter()
            .flat_map(|contour| {
                let next = contour.iter().cycle().skip(1);
                contour.iter().zip(next).map(|(a, b)| a.x * b.y - b.x * a.y)
            })
            .sum();
        let half = amount / 2.0 * if area < 0.0 { 1.0 } else { -1.0 };
        for contour in &mut self.contours {
            let points: Vec<(f32, f32)> = contour.iter().map(|p| (p.x, p.y)).collect();
            let count = points.len();
            let toward = |from: (f32, f32), to: (f32, f32)| {
                let (x, y) = (to.0 - from.0, to.1 - from.1);
                let length = (x * x + y * y).sqrt();
                (length > 0.0).then(|| (x / length, y / length, length))
            };
            for (index, point) in contour.iter_mut().enumerate() {
                let at = points[index];
                // Points on top of each other turn together.
                let before =
                    (1..count).find_map(|back| toward(points[(index + count - back) % count], at));
                let after = (1..count).find_map(|on| toward(at, points[(index + on) % count]));
                let (Some(before), Some(after)) = (before, after) else {
                    continue;
                };
                let along = before.0 * after.0 + before.1 * after.1;
                if along <= -0.9375 {
                    continue;
                }
                let spread = along + 1.0;
                let shift = (-(before.1 + after.1), before.0 + after.0);
                let turn = (before.0 * after.1 - before.1 * after.0).max(0.0);
                let shortest = before.2.min(after.2);
                let factor = match half.abs() * turn <= shortest * spread {
                    true => half / spread,
                    false => half.signum() * shortest / turn,
                };
                point.x += shift.0 * factor;
                point.y += shift.1 * factor;
            }
        }
    }

    /// Whether the glyph draws nothing.
    pub fn is_empty(&self) -> bool {
        self.contours.is_empty()
    }

    /// Expands the contours into move, line and quadratic commands.
    ///
    /// Implied on-curve points become explicit, and every contour ends with a
    /// segment back to its start followed by [`PathCommand::Close`]. A
    /// contour that begins off the curve starts from its last point, or from
    /// the implied point before its first. The command sequence is the one
    /// HarfBuzz emits for the same glyph.
    pub fn to_path(&self) -> Vec<PathCommand> {
        let mid = |a: (f32, f32), b: (f32, f32)| ((a.0 + b.0) / 2.0, (a.1 + b.1) / 2.0);
        let mut path = Vec::new();
        for contour in &self.contours {
            let (Some(first), Some(last)) = (contour.first(), contour.last()) else {
                continue;
            };
            let (start, rest) = if first.on_curve {
                ((first.x, first.y), &contour[1..])
            } else if last.on_curve {
                ((last.x, last.y), &contour[..contour.len() - 1])
            } else {
                (mid((last.x, last.y), (first.x, first.y)), &contour[..])
            };
            path.push(PathCommand::MoveTo(start.0, start.1));
            let mut control: Option<(f32, f32)> = None;
            for point in rest {
                let p = (point.x, point.y);
                match (control, point.on_curve) {
                    (Some(c), true) => {
                        path.push(PathCommand::QuadTo(c.0, c.1, p.0, p.1));
                        control = None;
                    }
                    (Some(c), false) => {
                        let m = mid(c, p);
                        path.push(PathCommand::QuadTo(c.0, c.1, m.0, m.1));
                        control = Some(p);
                    }
                    (None, true) => path.push(PathCommand::LineTo(p.0, p.1)),
                    (None, false) => control = Some(p),
                }
            }
            path.push(match control {
                Some(c) => PathCommand::QuadTo(c.0, c.1, start.0, start.1),
                None => PathCommand::LineTo(start.0, start.1),
            });
            path.push(PathCommand::Close);
        }
        path
    }
}

#[derive(Debug, Clone, Copy)]
struct TableRecord {
    tag: [u8; 4],
    offset: usize,
    len: usize,
}

#[derive(Debug, Clone, Copy)]
enum CmapFormat {
    Segments,
    Trimmed,
    Groups,
}

#[derive(Debug)]
struct Inner {
    data: Vec<u8>,
    tables: Vec<TableRecord>,
    units_per_em: u16,
    glyph_count: u16,
    hmetric_count: u16,
    long_loca: bool,
    cmap: Option<(usize, CmapFormat)>,
    axes: Vec<Axis>,
}

/// A parsed font file. Cloning is cheap: the bytes are shared.
#[derive(Debug, Clone)]
pub struct FontFile {
    inner: Arc<Inner>,
}

impl FontFile {
    /// Parses a TrueType or OpenType font, or member `index` of a `.ttc`
    /// collection. `index` must be zero for a single font.
    ///
    /// Returns `None` if the bytes are not an sfnt font or lack the tables
    /// every font needs (`head`, `hhea`, `maxp`).
    pub fn parse(data: Vec<u8>, index: u32) -> Option<Self> {
        let bytes = Bytes(&data);
        let directory = if data.get(..4)? == b"ttcf" {
            if index >= bytes.u32(8) {
                return None;
            }
            bytes.u32(12 + 4 * index as usize) as usize
        } else if index == 0 {
            0
        } else {
            return None;
        };
        let header = bytes.at(directory);
        let magic = header.u32(0);
        if ![0x0001_0000, 0x7472_7565, 0x4F54_544F].contains(&magic) {
            return None;
        }
        let mut tables = Vec::new();
        for i in 0..header.u16(4) as usize {
            let record = header.at(12 + 16 * i);
            let offset = record.u32(8) as usize;
            let len = record.u32(12) as usize;
            // A table running past the end of the file is dropped, not trusted.
            if data
                .len()
                .checked_sub(offset)
                .is_some_and(|rest| rest >= len)
            {
                let tag = record.u32(0).to_be_bytes();
                tables.push(TableRecord { tag, offset, len });
            }
        }
        let find = |tag: &[u8; 4]| {
            tables
                .iter()
                .find(|t| &t.tag == tag)
                .map(|t| bytes.slice(t.offset, t.len))
        };
        let head = find(b"head")?;
        let hhea = find(b"hhea")?;
        let maxp = find(b"maxp")?;
        let units_per_em = head.u16(18);
        if units_per_em == 0 {
            return None;
        }
        let glyph_count = maxp.u16(4);
        let cmap = find(b"cmap").and_then(|cmap| {
            let (offset, format) = pick_cmap(cmap)?;
            let base = tables.iter().find(|t| &t.tag == b"cmap")?.offset;
            Some((base + offset, format))
        });
        let axes = find(b"fvar").map(parse_axes).unwrap_or_default();
        let inner = Inner {
            units_per_em,
            glyph_count,
            hmetric_count: hhea.u16(34).min(glyph_count),
            long_loca: head.i16(50) != 0,
            cmap,
            axes,
            tables,
            data,
        };
        Some(Self {
            inner: Arc::new(inner),
        })
    }

    /// The raw bytes of a table, if the font has it.
    pub fn table(&self, tag: &[u8; 4]) -> Option<&[u8]> {
        let record = self.inner.tables.iter().find(|t| &t.tag == tag)?;
        self.inner
            .data
            .get(record.offset..record.offset + record.len)
    }

    pub(crate) fn bytes(&self, tag: &[u8; 4]) -> Bytes<'_> {
        Bytes(self.table(tag).unwrap_or(&[]))
    }

    /// The variation axes of a variable font; empty for a static font.
    pub fn axes(&self) -> Vec<Axis> {
        self.inner.axes.clone()
    }

    /// Pins the font at the given axis values, in user-space units such as
    /// `(*b"wght", 600.0)`.
    ///
    /// Values are clamped to each axis's range, unknown tags are ignored and
    /// axes left out stay at their default. The `avar` table's remapping is
    /// applied.
    pub fn instance(&self, coords: &[([u8; 4], f32)]) -> Face {
        let avar = self.bytes(b"avar");
        let mut segment_map = 8;
        let has_avar = avar.u16(0) == 1 && avar.u16(6) as usize == self.inner.axes.len();
        let mut normalized = Vec::with_capacity(self.inner.axes.len());
        for axis in &self.inner.axes {
            let value = coords
                .iter()
                .rev()
                .find(|(tag, _)| *tag == axis.tag)
                .map_or(axis.default, |&(_, value)| value);
            let mut coord = normalize(axis, value);
            if has_avar {
                let pairs = avar.u16(segment_map) as usize;
                coord = map_segments(avar.at(segment_map + 2), pairs, coord);
                segment_map += 2 + 4 * pairs;
            }
            // Sixteen fractional bits down to the fourteen deltas are stored at.
            normalized.push((coord + 2) >> 2);
        }
        Face {
            file: self.clone(),
            coords: normalized,
        }
    }

    /// The family, style, full and PostScript names from the `name` table.
    ///
    /// Windows English names are preferred, then any Unicode name, then
    /// Macintosh Roman names. Missing names are empty strings.
    pub fn names(&self) -> FontNames {
        Self::names_in(self.bytes(b"name").0)
    }

    /// The names in the bytes of a `name` table.
    pub(crate) fn names_in(table: &[u8]) -> FontNames {
        let name = |id| Self::name(Bytes(table), id).unwrap_or_default();
        let family = name(1);
        FontNames {
            typographic_family: Self::name(Bytes(table), 16)
                .filter(|typographic| *typographic != family),
            family,
            subfamily: name(2),
            full: name(4),
            postscript: name(6),
        }
    }

    fn name(table: Bytes, id: u16) -> Option<String> {
        let strings = table.at(table.u16(4) as usize);
        let mut best: Option<(u8, String)> = None;
        for i in 0..table.u16(2) as usize {
            let record = table.at(6 + 12 * i);
            if record.u16(6) != id {
                continue;
            }
            let (platform, language) = (record.u16(0), record.u16(4));
            let rank = match (platform, language) {
                (3, 0x409) => 4,
                (3, _) => 3,
                (0, _) => 2,
                (1, 0) => 1,
                _ => continue,
            };
            if best.as_ref().is_some_and(|(seen, _)| *seen >= rank) {
                continue;
            }
            let raw = strings
                .slice(record.u16(10) as usize, record.u16(8) as usize)
                .0;
            let text = if platform == 1 {
                raw.iter()
                    .map(|&b| if b.is_ascii() { b as char } else { '\u{FFFD}' })
                    .collect()
            } else {
                let units: Vec<u16> = raw
                    .chunks_exact(2)
                    .map(|pair| u16::from_be_bytes([pair[0], pair[1]]))
                    .collect();
                String::from_utf16_lossy(&units)
            };
            best = Some((rank, text));
        }
        best.map(|(_, text)| text)
    }

    /// The weight class the font declares (`OS/2` `usWeightClass`), from 1 to
    /// 1000. Fonts without an `OS/2` table report 700 if `head` marks them
    /// bold and 400 otherwise.
    pub fn os2_weight(&self) -> u16 {
        let os2 = self.bytes(b"OS/2");
        if os2.is_empty() {
            return if self.bytes(b"head").u16(44) & 1 != 0 {
                700
            } else {
                400
            };
        }
        os2.u16(4)
    }

    /// Whether the font declares itself italic or oblique.
    pub fn is_italic(&self) -> bool {
        let os2 = self.bytes(b"OS/2");
        if os2.is_empty() {
            return self.bytes(b"head").u16(44) & 2 != 0;
        }
        // Bit 0 is ITALIC, bit 9 is OBLIQUE.
        os2.u16(62) & 0x201 != 0
    }
}

/// Normalises a user-space axis value to 16.16 fixed point, as HarfBuzz does.
fn normalize(axis: &Axis, value: f32) -> i32 {
    // Not `clamp`, which panics on the inverted range a damaged font can have.
    let value = value.max(axis.min).min(axis.max);
    let normalized = if value == axis.default {
        0.0
    } else if value < axis.default {
        (value - axis.default) / (axis.default - axis.min)
    } else {
        (value - axis.default) / (axis.max - axis.default)
    };
    (normalized * 65536.0).round() as i32
}

/// Applies one `avar` segment map to a normalised 16.16 coordinate.
fn map_segments(pairs: Bytes, count: usize, value: i32) -> i32 {
    let from = |i: usize| i32::from(pairs.i16(4 * i)) * 4;
    let to = |i: usize| i32::from(pairs.i16(4 * i + 2)) * 4;
    if count == 0 {
        return value;
    }
    if count == 1 || value <= from(0) {
        return value - from(0) + to(0);
    }
    let mut i = 1;
    while i < count - 1 && value > from(i) {
        i += 1;
    }
    if value >= from(i) {
        return value - from(i) + to(i);
    }
    if from(i - 1) == from(i) {
        return to(i - 1);
    }
    let span = (from(i) - from(i - 1)) as f32;
    let rise = (to(i) - to(i - 1)) as f32;
    (to(i - 1) as f32 + rise * (value - from(i - 1)) as f32 / span).round() as i32
}

fn parse_axes(fvar: Bytes) -> Vec<Axis> {
    let fixed = |at: usize| fvar.i32(at) as f32 / 65536.0;
    let start = fvar.u16(4) as usize;
    let size = fvar.u16(10) as usize;
    if size < 20 {
        return Vec::new();
    }
    (0..fvar.u16(8) as usize)
        .map(|i| {
            let at = start + size * i;
            Axis {
                tag: fvar.u32(at).to_be_bytes(),
                min: fixed(at + 4),
                default: fixed(at + 8),
                max: fixed(at + 12),
            }
        })
        .collect()
}

/// Picks the best Unicode subtable, in HarfBuzz's order of preference.
fn pick_cmap(cmap: Bytes) -> Option<(usize, CmapFormat)> {
    const PREFERENCE: [(u16, u16); 9] = [
        (3, 10),
        (0, 6),
        (0, 4),
        (3, 1),
        (0, 3),
        (0, 2),
        (0, 1),
        (0, 0),
        (3, 0),
    ];
    let mut best: Option<(usize, usize, CmapFormat)> = None;
    for i in 0..cmap.u16(2) as usize {
        let record = cmap.at(4 + 8 * i);
        let key = (record.u16(0), record.u16(2));
        let Some(rank) = PREFERENCE.iter().position(|&wanted| wanted == key) else {
            continue;
        };
        let offset = record.u32(4) as usize;
        let format = match cmap.u16(offset) {
            4 => CmapFormat::Segments,
            6 => CmapFormat::Trimmed,
            12 => CmapFormat::Groups,
            _ => continue,
        };
        if best.is_none_or(|(seen, _, _)| rank < seen) {
            best = Some((rank, offset, format));
        }
    }
    best.map(|(_, offset, format)| (offset, format))
}

/// The scaled contribution of one variation region at `coords`.
///
/// `axis` returns the (start, peak, end) of the region along an axis.
fn region_scalar(coords: &[i32], axis: impl Fn(usize) -> (i32, i32, i32)) -> f32 {
    let mut scalar = 1.0;
    for (i, &coord) in coords.iter().enumerate() {
        let (start, peak, end) = axis(i);
        if peak == 0 || coord == peak {
            continue;
        }
        if start > peak || peak > end || (start < 0 && end > 0) {
            continue;
        }
        if coord <= start || end <= coord {
            return 0.0;
        }
        scalar *= if coord < peak {
            (coord - start) as f32 / (peak - start) as f32
        } else {
            (end - coord) as f32 / (end - peak) as f32
        };
    }
    scalar
}

/// How much each region of one set of an ItemVariationStore counts at `coords`.
pub(crate) fn region_scalars(store: Bytes, set: u16, coords: &[i32]) -> Vec<f32> {
    if store.is_empty() || set >= store.u16(6) {
        return Vec::new();
    }
    let regions = store.at(store.u32(2) as usize);
    let axis_count = regions.u16(0) as usize;
    let data = store.at(store.u32(8 + 4 * set as usize) as usize);
    (0..data.u16(4) as usize)
        .map(|column| {
            let axes = regions.at(4 + 6 * axis_count * data.u16(6 + 2 * column) as usize);
            region_scalar(coords, |i| match i < axis_count {
                true => (
                    i32::from(axes.i16(6 * i)),
                    i32::from(axes.i16(6 * i + 2)),
                    i32::from(axes.i16(6 * i + 4)),
                ),
                false => (0, 0, 0),
            })
        })
        .collect()
}

/// Evaluates one delta set of an ItemVariationStore at `coords`.
pub(crate) fn item_delta(store: Bytes, outer: u16, inner: u16, coords: &[i32]) -> f32 {
    if store.is_empty() || outer >= store.u16(6) || coords.iter().all(|&c| c == 0) {
        return 0.0;
    }
    let regions = store.at(store.u32(2) as usize);
    let axis_count = regions.u16(0) as usize;
    let region_count = regions.u16(2) as usize;
    let data = store.at(store.u32(8 + 4 * outer as usize) as usize);
    if inner >= data.u16(0) {
        return 0.0;
    }
    let word_field = data.u16(2);
    let long_words = word_field & 0x8000 != 0;
    let word_count = (word_field & 0x7FFF) as usize;
    let column_count = data.u16(4) as usize;
    let word_count = word_count.min(column_count);
    let (wide, narrow) = if long_words { (4, 2) } else { (2, 1) };
    let row_size = word_count * wide + (column_count - word_count) * narrow;
    let row = data.at(6 + 2 * column_count + row_size * inner as usize);
    let mut delta = 0.0;
    let mut at = 0;
    for column in 0..column_count {
        let raw = match (column < word_count, long_words) {
            (true, true) => row.i32(at),
            (true, false) | (false, true) => i32::from(row.i16(at)),
            (false, false) => i32::from(row.u8(at) as i8),
        };
        at += if column < word_count { wide } else { narrow };
        if raw == 0 {
            continue;
        }
        let region = data.u16(6 + 2 * column) as usize;
        if region >= region_count {
            continue;
        }
        let axes = regions.at(4 + 6 * axis_count * region);
        let scalar = region_scalar(coords, |i| {
            if i >= axis_count {
                return (0, 0, 0);
            }
            (
                i32::from(axes.i16(6 * i)),
                i32::from(axes.i16(6 * i + 2)),
                i32::from(axes.i16(6 * i + 4)),
            )
        });
        delta += scalar * raw as f32;
    }
    delta
}

/// A [`FontFile`] pinned to one point of its variation space.
///
/// For a static font there is only one such point. Cloning is cheap.
#[derive(Debug, Clone)]
pub struct Face {
    file: FontFile,
    coords: Vec<i32>,
}

/// The points of one glyph after variation, before contours are split out.
struct Loaded {
    points: Vec<OutlinePoint>,
    /// Index of the last point of each contour.
    ends: Vec<usize>,
    /// Where the glyph's origin and advance points ended up horizontally.
    origin: f32,
    advance_point: f32,
}

struct Component {
    flags: u16,
    glyph: u16,
    arg1: i32,
    arg2: i32,
    transform: [f32; 4],
}

impl Face {
    /// The font file this face was instanced from.
    pub fn file(&self) -> &FontFile {
        &self.file
    }

    /// The normalised axis coordinates in 2.14 fixed point, one per axis.
    pub fn normalized_coords(&self) -> &[i32] {
        &self.coords
    }

    fn is_varied(&self) -> bool {
        self.coords.iter().any(|&c| c != 0)
    }

    /// The number of font units per em.
    pub fn units_per_em(&self) -> u16 {
        self.file.inner.units_per_em
    }

    /// The number of glyphs in the font.
    pub fn glyph_count(&self) -> u16 {
        self.file.inner.glyph_count
    }

    /// Vertical metrics and decoration geometry, with `MVAR` deltas applied.
    pub fn metrics(&self) -> FaceMetrics {
        let hhea = self.file.bytes(b"hhea");
        let os2 = self.file.bytes(b"OS/2");
        let post = self.file.bytes(b"post");
        let var = |tag: &[u8; 4]| self.metric_delta(tag);
        let has_heights = os2.u16(0) >= 2 && os2.0.len() >= 90;
        let head = self.file.bytes(b"head");
        FaceMetrics {
            average_width: f32::from(os2.i16(2)),
            widest: f32::from(head.i16(40)) - f32::from(head.i16(36)),
            hhea_ascender: f32::from(hhea.i16(4)) + var(b"hasc"),
            hhea_descender: f32::from(hhea.i16(6)) + var(b"hdsc"),
            hhea_line_gap: f32::from(hhea.i16(8)) + var(b"hlgp"),
            has_os2: !os2.is_empty(),
            typo_ascender: f32::from(os2.i16(68)) + var(b"hasc"),
            typo_descender: f32::from(os2.i16(70)) + var(b"hdsc"),
            typo_line_gap: f32::from(os2.i16(72)) + var(b"hlgp"),
            win_ascent: f32::from(os2.u16(74)) + var(b"hcla"),
            win_descent: f32::from(os2.u16(76)) + var(b"hcld"),
            use_typo_metrics: os2.u16(62) & 0x80 != 0,
            x_height: has_heights.then(|| f32::from(os2.i16(86)) + var(b"xhgt")),
            cap_height: has_heights.then(|| f32::from(os2.i16(88)) + var(b"cpht")),
            underline_position: f32::from(post.i16(8)) + var(b"undo"),
            underline_thickness: f32::from(post.i16(10)) + var(b"unds"),
            strikeout_position: f32::from(os2.i16(28)) + var(b"stro"),
            strikeout_size: f32::from(os2.i16(26)) + var(b"strs"),
        }
    }

    fn metric_delta(&self, tag: &[u8; 4]) -> f32 {
        let mvar = self.file.bytes(b"MVAR");
        if mvar.is_empty() || !self.is_varied() {
            return 0.0;
        }
        let record_size = mvar.u16(6) as usize;
        let store = mvar.sub(mvar.u16(10) as usize);
        let wanted = u32::from_be_bytes(*tag);
        for i in 0..mvar.u16(8) as usize {
            let record = mvar.at(12 + record_size * i);
            if record.u32(0) == wanted {
                return item_delta(store, record.u16(4), record.u16(6), &self.coords);
            }
        }
        0.0
    }

    /// The glyph for a character, or `None` if the font has none.
    pub fn glyph_id(&self, c: char) -> Option<u16> {
        let (offset, format) = self.file.inner.cmap?;
        let table = Bytes(&self.file.inner.data).at(offset);
        let code = c as u32;
        let glyph = match format {
            CmapFormat::Segments => cmap_segments(table, code)?,
            CmapFormat::Trimmed => {
                let index = code.checked_sub(u32::from(table.u16(6)))?;
                if index >= u32::from(table.u16(8)) {
                    return None;
                }
                table.u16(10 + 2 * index as usize)
            }
            CmapFormat::Groups => cmap_groups(table, code)?,
        };
        (glyph != 0 && glyph < self.glyph_count()).then_some(glyph)
    }

    fn hmtx_advance(&self, glyph: u16) -> u16 {
        let count = self.file.inner.hmetric_count;
        if count == 0 || glyph >= self.glyph_count() {
            return 0;
        }
        // Glyphs past the last full record repeat its advance.
        let index = glyph.min(count - 1) as usize;
        self.file.bytes(b"hmtx").u16(4 * index)
    }

    fn advance_delta(&self, glyph: u16) -> f32 {
        if !self.is_varied() || glyph >= self.glyph_count() {
            return 0.0;
        }
        let hvar = self.file.bytes(b"HVAR");
        if hvar.is_empty() {
            let unvaried = f32::from(self.hmtx_advance(glyph));
            return self
                .load(glyph, 0, &mut MAX_COMPONENTS.clone(), false)
                .map_or(0.0, |g| g.advance_point - g.origin - unvaried);
        }
        let store = hvar.sub(hvar.u32(4) as usize);
        let map = hvar.sub(hvar.u32(8) as usize);
        let (outer, inner) = if map.is_empty() {
            (0, glyph)
        } else {
            delta_set_index(map, glyph)
        };
        item_delta(store, outer, inner, &self.coords)
    }

    /// The horizontal advance of a glyph in font units, exactly as the
    /// variation tables give it: `hmtx` plus the unrounded `HVAR` delta (or
    /// the `gvar` phantom point delta for fonts without `HVAR`).
    pub fn advance(&self, glyph: u16) -> f32 {
        f32::from(self.hmtx_advance(glyph)) + self.advance_delta(glyph)
    }

    /// The horizontal advance as HarfBuzz reports it: rounded to a whole font
    /// unit after the variation delta is added. [`crate::shape`]
    /// builds on this value.
    pub fn hb_advance(&self, glyph: u16) -> f32 {
        (f32::from(self.hmtx_advance(glyph)) + self.advance_delta(glyph)).round()
    }

    /// The glyph's outline in font units, y up, unhinted.
    ///
    /// Variation deltas are applied and composite glyphs are flattened into
    /// plain contours. Glyphs without an outline (spaces, missing glyphs)
    /// come back empty.
    pub fn outline(&self, glyph: u16) -> Outline {
        self.outline_with(glyph, false)
    }

    /// The glyph's outline as a hinter loads it: like [`Face::outline`], but
    /// every variation delta is rounded to a whole font unit first, so all
    /// coordinates are integers.
    pub fn grid_outline(&self, glyph: u16) -> Outline {
        self.outline_with(glyph, true)
    }

    fn outline_with(&self, glyph: u16, grid: bool) -> Outline {
        for (tag, second) in [(b"CFF ", false), (b"CFF2", true)] {
            let table = self.file.bytes(tag);
            if !table.is_empty() {
                let units = self.file.inner.units_per_em;
                return cff::outline(table, second, glyph, &self.coords, units).unwrap_or_default();
            }
        }
        let Some(loaded) = self.load(glyph, 0, &mut MAX_COMPONENTS.clone(), grid) else {
            return Outline::default();
        };
        let mut contours = Vec::with_capacity(loaded.ends.len());
        let mut start = 0;
        for &end in &loaded.ends {
            if let Some(points) = loaded.points.get(start..=end) {
                // Rasterisers put the origin point at x = 0, which moves the
                // outline when the glyph's bounds and side bearing disagree.
                let shifted = points.iter().map(|p| OutlinePoint {
                    x: p.x - loaded.origin,
                    ..*p
                });
                contours.push(shifted.collect());
            }
            start = end + 1;
        }
        Outline { contours }
    }

    fn glyph_data(&self, glyph: u16) -> Bytes<'_> {
        let loca = self.file.bytes(b"loca");
        let glyf = self.file.bytes(b"glyf");
        let index = glyph as usize;
        let (start, end) = if self.file.inner.long_loca {
            (
                loca.u32(4 * index) as usize,
                loca.u32(4 * index + 4) as usize,
            )
        } else {
            (
                2 * loca.u16(2 * index) as usize,
                2 * loca.u16(2 * index + 2) as usize,
            )
        };
        if end <= start || end > glyf.0.len() {
            return Bytes(&[]);
        }
        glyf.slice(start, end - start)
    }

    /// The x positions of a glyph's origin and advance phantom points.
    fn phantoms(&self, glyph: u16, data: Bytes, deltas: Option<&[(f32, f32)]>) -> (f32, f32) {
        let count = self.file.inner.hmetric_count as usize;
        let hmtx = self.file.bytes(b"hmtx");
        let index = glyph as usize;
        let bearing = if index < count {
            hmtx.i16(4 * index + 2)
        } else {
            hmtx.i16(4 * count + 2 * (index - count))
        };
        let origin = f32::from(data.i16(2)) - f32::from(bearing);
        let advance_point = origin + f32::from(self.hmtx_advance(glyph));
        match deltas {
            Some(d) if d.len() >= 4 => {
                (origin + d[d.len() - 4].0, advance_point + d[d.len() - 3].0)
            }
            _ => (origin, advance_point),
        }
    }

    /// The glyph's `gvar` deltas, rounded half up to whole units for `grid`.
    fn deltas(
        &self,
        glyph: u16,
        points: &[(f32, f32)],
        ends: &[usize],
        grid: bool,
    ) -> Option<Vec<(f32, f32)>> {
        let mut deltas = self.glyph_deltas(glyph, points, ends)?;
        if grid {
            for delta in &mut deltas {
                *delta = ((delta.0 + 0.5).floor(), (delta.1 + 0.5).floor());
            }
        }
        Some(deltas)
    }

    fn load(&self, glyph: u16, depth: u32, budget: &mut u32, grid: bool) -> Option<Loaded> {
        if glyph >= self.glyph_count() || depth > MAX_COMPOSITE_DEPTH || *budget == 0 {
            return None;
        }
        *budget -= 1;
        let data = self.glyph_data(glyph);
        let contour_count = data.i16(0);
        if data.is_empty() || contour_count == 0 {
            let deltas = self.deltas(glyph, &[(0.0, 0.0); 4], &[], grid);
            let (origin, advance_point) = self.phantoms(glyph, data, deltas.as_deref());
            return Some(Loaded {
                points: Vec::new(),
                ends: Vec::new(),
                origin,
                advance_point,
            });
        }
        if contour_count > 0 {
            self.load_simple(glyph, data, contour_count as usize, grid)
        } else {
            self.load_composite(glyph, data, depth, budget, grid)
        }
    }

    fn load_simple(
        &self,
        glyph: u16,
        data: Bytes,
        contour_count: usize,
        grid: bool,
    ) -> Option<Loaded> {
        let ends: Vec<usize> = (0..contour_count)
            .map(|i| data.u16(10 + 2 * i) as usize)
            .collect();
        if ends.windows(2).any(|pair| pair[1] <= pair[0]) {
            return None;
        }
        let point_count = ends.last()? + 1;
        let mut at = 10 + 2 * contour_count;
        at += 2 + data.u16(at) as usize;

        let mut flags = Vec::with_capacity(point_count);
        while flags.len() < point_count {
            if at >= data.0.len() {
                return None;
            }
            let flag = data.u8(at);
            at += 1;
            flags.push(flag);
            if flag & 0x08 != 0 {
                let repeat = data.u8(at) as usize;
                at += 1;
                let room = point_count - flags.len();
                flags.extend(std::iter::repeat_n(flag, repeat.min(room)));
            }
        }
        let mut read_axis = |short: u8, same: u8| {
            let mut value = 0i32;
            flags
                .iter()
                .map(|flag| {
                    if flag & short != 0 {
                        let step = i32::from(data.u8(at));
                        at += 1;
                        value += if flag & same != 0 { step } else { -step };
                    } else if flag & same == 0 {
                        value += i32::from(data.i16(at));
                        at += 2;
                    }
                    value as f32
                })
                .collect::<Vec<f32>>()
        };
        let xs = read_axis(0x02, 0x10);
        let ys = read_axis(0x04, 0x20);

        let mut coords: Vec<(f32, f32)> = xs.into_iter().zip(ys).collect();
        coords.extend([(0.0, 0.0); 4]);
        let deltas = self.deltas(glyph, &coords, &ends, grid);
        let points = flags
            .iter()
            .enumerate()
            .map(|(i, flag)| {
                let (dx, dy) = deltas.as_ref().map_or((0.0, 0.0), |d| d[i]);
                OutlinePoint {
                    x: coords[i].0 + dx,
                    y: coords[i].1 + dy,
                    on_curve: flag & 0x01 != 0,
                }
            })
            .collect();
        let (origin, advance_point) = self.phantoms(glyph, data, deltas.as_deref());
        Some(Loaded {
            points,
            ends,
            origin,
            advance_point,
        })
    }

    fn load_composite(
        &self,
        glyph: u16,
        data: Bytes,
        depth: u32,
        budget: &mut u32,
        grid: bool,
    ) -> Option<Loaded> {
        let mut components = Vec::new();
        let mut at = 10;
        loop {
            if at >= data.0.len() {
                return None;
            }
            let flags = data.u16(at);
            let child = data.u16(at + 2);
            at += 4;
            let (arg1, arg2) = match (flags & 0x01 != 0, flags & 0x02 != 0) {
                (true, true) => (i32::from(data.i16(at)), i32::from(data.i16(at + 2))),
                (true, false) => (i32::from(data.u16(at)), i32::from(data.u16(at + 2))),
                (false, true) => (
                    i32::from(data.u8(at) as i8),
                    i32::from(data.u8(at + 1) as i8),
                ),
                (false, false) => (i32::from(data.u8(at)), i32::from(data.u8(at + 1))),
            };
            at += if flags & 0x01 != 0 { 4 } else { 2 };
            let f2dot14 = |at: usize| f32::from(data.i16(at)) / 16384.0;
            let transform = if flags & 0x08 != 0 {
                at += 2;
                [f2dot14(at - 2), 0.0, 0.0, f2dot14(at - 2)]
            } else if flags & 0x40 != 0 {
                at += 4;
                [f2dot14(at - 4), 0.0, 0.0, f2dot14(at - 2)]
            } else if flags & 0x80 != 0 {
                at += 8;
                [
                    f2dot14(at - 8),
                    f2dot14(at - 6),
                    f2dot14(at - 4),
                    f2dot14(at - 2),
                ]
            } else {
                [1.0, 0.0, 0.0, 1.0]
            };
            components.push(Component {
                flags,
                glyph: child,
                arg1,
                arg2,
                transform,
            });
            if flags & 0x20 == 0 {
                break;
            }
        }

        // For variation each component counts as one point: its offset.
        let mut anchors: Vec<(f32, f32)> = components
            .iter()
            .map(|c| {
                if c.flags & 0x02 != 0 {
                    (c.arg1 as f32, c.arg2 as f32)
                } else {
                    (0.0, 0.0)
                }
            })
            .collect();
        anchors.extend([(0.0, 0.0); 4]);
        let deltas = self.deltas(glyph, &anchors, &[], grid);

        let (mut origin, mut advance_point) = self.phantoms(glyph, data, deltas.as_deref());
        let mut points: Vec<OutlinePoint> = Vec::new();
        let mut ends = Vec::new();
        for (i, component) in components.iter().enumerate() {
            let Some(child) = self.load(component.glyph, depth + 1, budget, grid) else {
                continue;
            };
            // USE_MY_METRICS: the composite takes this component's metrics.
            if component.flags & 0x0200 != 0 {
                (origin, advance_point) = (child.origin, child.advance_point);
            }
            let [a, b, c, d] = component.transform;
            let snap = |v: f32| {
                if grid && component.flags & 0x00C8 != 0 {
                    (v + 0.5).floor()
                } else {
                    v
                }
            };
            let apply = |x: f32, y: f32| (snap(x * a + y * c), snap(x * b + y * d));
            let (dx, dy) = if component.flags & 0x02 != 0 {
                let delta = deltas.as_ref().map_or((0.0, 0.0), |d| d[i]);
                let offset = (anchors[i].0 + delta.0, anchors[i].1 + delta.1);
                // SCALED_COMPONENT_OFFSET without UNSCALED_COMPONENT_OFFSET.
                if component.flags & 0x1800 == 0x0800 {
                    apply(offset.0, offset.1)
                } else {
                    offset
                }
            } else {
                // Point matching: line up a child point with a parent point.
                let parent = points.get(component.arg1 as usize);
                let own = child.points.get(component.arg2 as usize);
                match (parent, own) {
                    (Some(parent), Some(own)) => {
                        let moved = apply(own.x, own.y);
                        (parent.x - moved.0, parent.y - moved.1)
                    }
                    _ => (0.0, 0.0),
                }
            };
            let base = points.len();
            points.extend(child.points.iter().map(|p| {
                let (x, y) = apply(p.x, p.y);
                OutlinePoint {
                    x: x + dx,
                    y: y + dy,
                    on_curve: p.on_curve,
                }
            }));
            ends.extend(child.ends.iter().map(|end| base + end));
        }
        Some(Loaded {
            points,
            ends,
            origin,
            advance_point,
        })
    }

    /// The `gvar` deltas for every point of a glyph, phantom points included.
    ///
    /// `points` are the unvaried coordinates and `ends` the last point of each
    /// contour; deltas of points a tuple leaves out are interpolated within
    /// those contours. Returns `None` when nothing varies.
    fn glyph_deltas(
        &self,
        glyph: u16,
        points: &[(f32, f32)],
        ends: &[usize],
    ) -> Option<Vec<(f32, f32)>> {
        if !self.is_varied() {
            return None;
        }
        let gvar = self.file.bytes(b"gvar");
        let axis_count = gvar.u16(4) as usize;
        if gvar.is_empty() || axis_count != self.coords.len() || glyph >= gvar.u16(12) {
            return None;
        }
        let shared_tuples = gvar.at(gvar.u32(8) as usize);
        let shared_count = gvar.u16(6) as usize;
        let index = glyph as usize;
        let (start, end) = if gvar.u16(14) & 1 != 0 {
            (
                gvar.u32(20 + 4 * index) as usize,
                gvar.u32(24 + 4 * index) as usize,
            )
        } else {
            (
                2 * gvar.u16(20 + 2 * index) as usize,
                2 * gvar.u16(22 + 2 * index) as usize,
            )
        };
        if end <= start {
            return None;
        }
        let data = gvar.slice(gvar.u32(16) as usize + start, end - start);
        let tuple_field = data.u16(0);
        let tuple_count = (tuple_field & 0x0FFF) as usize;
        let mut serialized = data.u16(2) as usize;
        let shared_points = if tuple_field & 0x8000 != 0 {
            read_point_numbers(data, &mut serialized)
        } else {
            None
        };

        let total = points.len();
        let mut result = vec![(0.0f32, 0.0f32); total];
        let mut header = 4;
        for _ in 0..tuple_count {
            if header >= data.0.len() {
                break;
            }
            let size = data.u16(header) as usize;
            let tuple_index = data.u16(header + 2);
            header += 4;
            let peak = if tuple_index & 0x8000 != 0 {
                header += 2 * axis_count;
                data.at(header - 2 * axis_count)
            } else {
                let shared = (tuple_index & 0x0FFF) as usize;
                if shared >= shared_count {
                    return None;
                }
                shared_tuples.at(2 * axis_count * shared)
            };
            let bounds = (tuple_index & 0x4000 != 0).then(|| {
                header += 4 * axis_count;
                data.at(header - 4 * axis_count)
            });
            let tuple_data = data.slice(serialized, size);
            serialized += size;

            let scalar = self.tuple_scalar(peak, bounds);
            if scalar == 0.0 {
                continue;
            }
            let mut at = 0;
            let private_points;
            let listed = if tuple_index & 0x2000 != 0 {
                private_points = read_point_numbers(tuple_data, &mut at);
                &private_points
            } else {
                &shared_points
            };
            let count = listed.as_ref().map_or(total, Vec::len);
            let xs = read_deltas(tuple_data, &mut at, count);
            let ys = read_deltas(tuple_data, &mut at, count);
            match listed {
                None => {
                    for (i, slot) in result.iter_mut().enumerate() {
                        slot.0 += xs[i] * scalar;
                        slot.1 += ys[i] * scalar;
                    }
                }
                Some(numbers) => {
                    let mut deltas = vec![(0.0f32, 0.0f32); total];
                    let mut touched = vec![false; total];
                    for (k, &number) in numbers.iter().enumerate() {
                        let number = number as usize;
                        if number < total {
                            deltas[number] = (xs[k] * scalar, ys[k] * scalar);
                            touched[number] = true;
                        }
                    }
                    let mut first = 0;
                    for &end in ends {
                        if end < total && first <= end {
                            interpolate_untouched(&mut deltas, &touched, points, first, end);
                        }
                        first = end + 1;
                    }
                    for (slot, delta) in result.iter_mut().zip(&deltas) {
                        slot.0 += delta.0;
                        slot.1 += delta.1;
                    }
                }
            }
        }
        Some(result)
    }

    /// How strongly a `gvar` tuple applies at this face's coordinates.
    fn tuple_scalar(&self, peak: Bytes, bounds: Option<Bytes>) -> f32 {
        let axis_count = self.coords.len();
        let mut scalar = 1.0;
        for (i, &coord) in self.coords.iter().enumerate() {
            let peak = i32::from(peak.i16(2 * i));
            if peak == 0 {
                continue;
            }
            if coord == 0 {
                return 0.0;
            }
            if coord == peak {
                continue;
            }
            if let Some(bounds) = bounds {
                let start = i32::from(bounds.i16(2 * i));
                let end = i32::from(bounds.i16(2 * (axis_count + i)));
                if start > peak || peak > end || (start < 0 && end > 0) {
                    continue;
                }
                if coord < start || coord > end {
                    return 0.0;
                }
                scalar *= if coord < peak {
                    if peak == start {
                        continue;
                    }
                    (coord - start) as f32 / (peak - start) as f32
                } else {
                    if peak == end {
                        continue;
                    }
                    (end - coord) as f32 / (end - peak) as f32
                };
            } else if coord < peak.min(0) || coord > peak.max(0) {
                return 0.0;
            } else {
                scalar *= coord as f32 / peak as f32;
            }
        }
        scalar
    }
}

/// Reads packed point numbers. `None` means "every point of the glyph".
fn read_point_numbers(data: Bytes, at: &mut usize) -> Option<Vec<u16>> {
    let mut count = data.u8(*at) as usize;
    *at += 1;
    if count == 0 {
        return None;
    }
    if count & 0x80 != 0 {
        count = ((count & 0x7F) << 8) | data.u8(*at) as usize;
        *at += 1;
    }
    let mut numbers = Vec::with_capacity(count);
    let mut number = 0u16;
    while numbers.len() < count && *at < data.0.len() {
        let control = data.u8(*at);
        *at += 1;
        let run = (control & 0x7F) as usize + 1;
        for _ in 0..run.min(count - numbers.len()) {
            if control & 0x80 != 0 {
                number = number.wrapping_add(data.u16(*at));
                *at += 2;
            } else {
                number = number.wrapping_add(u16::from(data.u8(*at)));
                *at += 1;
            }
            numbers.push(number);
        }
    }
    Some(numbers)
}

/// Reads `count` packed deltas, padding with zero if the data runs out.
fn read_deltas(data: Bytes, at: &mut usize, count: usize) -> Vec<f32> {
    let mut deltas = Vec::with_capacity(count);
    while deltas.len() < count && *at < data.0.len() {
        let control = data.u8(*at);
        *at += 1;
        let run = (control & 0x3F) as usize + 1;
        for _ in 0..run.min(count - deltas.len()) {
            let value = match control & 0xC0 {
                0x80 => 0.0,
                0x40 => {
                    *at += 2;
                    f32::from(data.i16(*at - 2))
                }
                0xC0 => {
                    *at += 4;
                    data.i32(*at - 4) as f32
                }
                _ => {
                    *at += 1;
                    f32::from(data.u8(*at - 1) as i8)
                }
            };
            deltas.push(value);
        }
    }
    deltas.resize(count, 0.0);
    deltas
}

/// Infers deltas for the untouched points of one contour (`first..=last`)
/// from their touched neighbours, the "IUP" step of glyph variation.
fn interpolate_untouched(
    deltas: &mut [(f32, f32)],
    touched: &[bool],
    points: &[(f32, f32)],
    first: usize,
    last: usize,
) {
    let len = last - first + 1;
    let Some(start) = (first..=last).find(|&i| touched[i]) else {
        return;
    };
    let step = |i: usize| if i == last { first } else { i + 1 };
    let mut previous = start;
    let mut walked = 0;
    while walked < len {
        // Find the next touched point after `previous`, wrapping around.
        let mut next = step(previous);
        let mut gap = Vec::new();
        while !touched[next] {
            gap.push(next);
            next = step(next);
        }
        walked += gap.len() + 1;
        for i in gap {
            deltas[i].0 = infer(
                points[i].0,
                (points[previous].0, deltas[previous].0),
                (points[next].0, deltas[next].0),
            );
            deltas[i].1 = infer(
                points[i].1,
                (points[previous].1, deltas[previous].1),
                (points[next].1, deltas[next].1),
            );
        }
        previous = next;
    }
}

/// One coordinate of an inferred delta, given the (coordinate, delta) of the
/// touched points on either side.
fn infer(coord: f32, a: (f32, f32), b: (f32, f32)) -> f32 {
    if a.0 == b.0 {
        return if a.1 == b.1 { a.1 } else { 0.0 };
    }
    let (low, high) = if a.0 < b.0 { (a, b) } else { (b, a) };
    if coord <= low.0 {
        low.1
    } else if coord >= high.0 {
        high.1
    } else {
        low.1 + (coord - low.0) * (high.1 - low.1) / (high.0 - low.0)
    }
}

/// Looks a glyph up in a DeltaSetIndexMap, giving (outer, inner) indices.
fn delta_set_index(map: Bytes, glyph: u16) -> (u16, u16) {
    let entry_format = map.u8(1);
    let (count, entries) = if map.u8(0) == 1 {
        (map.u32(2) as usize, 6)
    } else {
        (map.u16(2) as usize, 4)
    };
    if count == 0 {
        return (0, glyph);
    }
    let index = (glyph as usize).min(count - 1);
    let width = ((entry_format >> 4) & 3) as usize + 1;
    let inner_bits = u32::from(entry_format & 0x0F) + 1;
    let mut entry = 0u32;
    for byte in 0..width {
        entry = (entry << 8) | u32::from(map.u8(entries + width * index + byte));
    }
    let inner = entry & ((1 << inner_bits) - 1);
    ((entry >> inner_bits) as u16, inner as u16)
}

fn cmap_segments(table: Bytes, code: u32) -> Option<u16> {
    let code = u16::try_from(code).ok()?;
    let segments = (table.u16(6) / 2) as usize;
    let ends = table.at(14);
    let starts = table.at(16 + 2 * segments);
    let deltas = table.at(16 + 4 * segments);
    let ranges = table.at(16 + 6 * segments);
    let (mut low, mut high) = (0, segments);
    while low < high {
        let middle = (low + high) / 2;
        if ends.u16(2 * middle) < code {
            low = middle + 1;
        } else {
            high = middle;
        }
    }
    if low >= segments {
        return None;
    }
    let start = starts.u16(2 * low);
    if code < start {
        return None;
    }
    let delta = deltas.u16(2 * low);
    let range = ranges.u16(2 * low) as usize;
    if range == 0 {
        return Some(code.wrapping_add(delta));
    }
    // The range offset is relative to its own position in the table.
    let glyph = ranges.u16(2 * low + range + 2 * (code - start) as usize);
    (glyph != 0).then(|| glyph.wrapping_add(delta))
}

fn cmap_groups(table: Bytes, code: u32) -> Option<u16> {
    let (mut low, mut high) = (0, table.u32(12) as usize);
    while low < high {
        let middle = (low + high) / 2;
        let group = table.at(16 + 12 * middle);
        if group.u32(4) < code {
            low = middle + 1;
        } else if group.u32(0) > code {
            high = middle;
        } else {
            let glyph = group.u32(8).checked_add(code - group.u32(0))?;
            return u16::try_from(glyph).ok();
        }
    }
    None
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod tests {
    use super::*;

    fn font(name: &str) -> FontFile {
        let path = format!("{}/tests/data/fonts/{name}", env!("CARGO_MANIFEST_DIR"));
        FontFile::parse(std::fs::read(path).unwrap(), 0).unwrap()
    }

    fn public_sans() -> FontFile {
        font("publicsans-ijwRs572Xtc6ZYQws9YVwnNGfJ7QwOk1.ttf")
    }

    fn dm_mono() -> FontFile {
        font("dmmono-aFTU7PB1QTsUX8KYthqQBK6PYK0.ttf")
    }

    #[test]
    fn rejects_bytes_that_are_not_a_font() {
        assert!(FontFile::parse(Vec::new(), 0).is_none());
        assert!(FontFile::parse(b"wOF2 this is not an sfnt".to_vec(), 0).is_none());
        assert!(FontFile::parse(vec![0, 1, 0, 0, 0, 0], 0).is_none());
    }

    #[test]
    fn a_single_font_has_only_index_zero() {
        let path = format!(
            "{}/tests/data/fonts/dmmono-aFTU7PB1QTsUX8KYthqQBK6PYK0.ttf",
            env!("CARGO_MANIFEST_DIR")
        );
        assert!(FontFile::parse(std::fs::read(path).unwrap(), 1).is_none());
    }

    #[test]
    fn reads_a_member_of_a_collection() {
        let path = format!(
            "{}/tests/data/fonts/dmmono-aFTU7PB1QTsUX8KYthqQBK6PYK0.ttf",
            env!("CARGO_MANIFEST_DIR")
        );
        let member = std::fs::read(path).unwrap();
        // A collection of two fonts that share one table directory.
        let mut collection = Vec::new();
        collection.extend(b"ttcf");
        collection.extend([0, 1, 0, 0, 0, 0, 0, 2]);
        collection.extend(20u32.to_be_bytes());
        collection.extend(20u32.to_be_bytes());
        let table_count = u16::from_be_bytes([member[4], member[5]]) as usize;
        let mut shifted = member.clone();
        for i in 0..table_count {
            let at = 12 + 16 * i + 8;
            let offset = u32::from_be_bytes(shifted[at..at + 4].try_into().unwrap()) + 20;
            shifted[at..at + 4].copy_from_slice(&offset.to_be_bytes());
        }
        collection.extend(shifted);

        let file = FontFile::parse(collection.clone(), 1).unwrap();
        assert_eq!(file.names().family, "DM Mono");
        assert_eq!(file.instance(&[]).glyph_id('A'), Some(1));
        assert!(FontFile::parse(collection, 2).is_none());
    }

    #[test]
    fn reads_names_weight_and_style() {
        let mono = dm_mono();
        let names = mono.names();
        assert_eq!(names.family, "DM Mono");
        assert_eq!(names.typographic_family, None);
        assert_eq!(names.subfamily, "Regular");
        assert_eq!(names.full, "DM Mono Regular");
        assert_eq!(names.postscript, "DMMono-Regular");
        assert_eq!(mono.os2_weight(), 400);
        assert!(!mono.is_italic());
        // The variable font describes its default instance, which is thin.
        assert_eq!(public_sans().names().family, "Public Sans Thin");
        assert_eq!(public_sans().os2_weight(), 100);
    }

    #[test]
    fn lists_variation_axes() {
        assert_eq!(
            public_sans().axes(),
            [Axis {
                tag: *b"wght",
                min: 100.0,
                default: 100.0,
                max: 900.0
            }]
        );
        assert!(dm_mono().axes().is_empty());
    }

    #[test]
    fn normalises_through_avar_and_clamps() {
        let file = public_sans();
        let coords = |weight: f32| {
            file.instance(&[(*b"wght", weight)])
                .normalized_coords()
                .to_vec()
        };
        assert_eq!(coords(100.0), [0]);
        // 400 is 0.375 of the way along the axis; avar bends it to 0.34375.
        assert_eq!(coords(400.0), [5632]);
        assert_eq!(coords(900.0), [16384]);
        assert_eq!(coords(5000.0), [16384]);
        assert_eq!(coords(-3.0), [0]);
        assert_eq!(file.instance(&[]).normalized_coords(), [0]);
        assert_eq!(file.instance(&[(*b"opsz", 12.0)]).normalized_coords(), [0]);
        assert!(
            dm_mono()
                .instance(&[(*b"wght", 700.0)])
                .normalized_coords()
                .is_empty()
        );
    }

    #[test]
    fn reports_every_set_of_vertical_metrics() {
        let metrics = public_sans().instance(&[(*b"wght", 600.0)]).metrics();
        assert_eq!(
            metrics,
            FaceMetrics {
                average_width: metrics.average_width,
                widest: metrics.widest,
                hhea_ascender: 1900.0,
                hhea_descender: -450.0,
                hhea_line_gap: 0.0,
                has_os2: true,
                typo_ascender: 1900.0,
                typo_descender: -450.0,
                typo_line_gap: 0.0,
                win_ascent: 2315.0,
                win_descent: 495.0,
                use_typo_metrics: true,
                x_height: Some(1034.0),
                cap_height: Some(1446.0),
                underline_position: -370.0,
                underline_thickness: 140.0,
                strikeout_position: 620.0,
                strikeout_size: 140.0,
            }
        );
        let mono = dm_mono().instance(&[]).metrics();
        assert!(!mono.use_typo_metrics);
        assert_eq!((mono.hhea_ascender, mono.hhea_descender), (992.0, -310.0));
        assert_eq!((mono.x_height, mono.cap_height), (Some(496.0), Some(700.0)));
    }

    #[test]
    fn maps_characters_to_glyphs() {
        let face = public_sans().instance(&[]);
        assert_eq!(face.units_per_em(), 2000);
        assert_eq!(face.glyph_count(), 278);
        assert_eq!(face.glyph_id('A'), Some(1));
        assert_eq!(face.glyph_id(' '), Some(215));
        assert_eq!(face.glyph_id('\u{4E2D}'), None);
        assert_eq!(face.glyph_id('\u{1F600}'), None);
    }

    #[test]
    fn advances_vary_with_weight() {
        let file = public_sans();
        let thin = file.instance(&[]);
        let regular = file.instance(&[(*b"wght", 400.0)]);
        // "oe": 1923 units when thin, 27.5 narrower at regular weight.
        assert_eq!(thin.advance(103), 1923.0);
        assert_eq!(regular.advance(103), 1895.5);
        assert_eq!(regular.hb_advance(103), 1896.0);
        assert_eq!(dm_mono().instance(&[]).advance(1), 600.0);
        assert_eq!(thin.advance(60000), 0.0);
    }

    #[test]
    fn outlines_are_closed_contours() {
        let face = public_sans().instance(&[(*b"wght", 700.0)]);
        let outline = face.outline(face.glyph_id('o').unwrap());
        assert_eq!(outline.contours.len(), 2);
        let path = outline.to_path();
        assert!(matches!(path[0], PathCommand::MoveTo(..)));
        assert_eq!(path.iter().filter(|c| **c == PathCommand::Close).count(), 2);
        assert!(face.outline(face.glyph_id(' ').unwrap()).is_empty());
        assert!(face.outline(60000).is_empty());
    }

    #[test]
    fn a_contour_starting_off_curve_begins_at_an_implied_point() {
        let point = |x, y, on_curve| OutlinePoint { x, y, on_curve };
        let all_off = Outline {
            contours: vec![vec![
                point(0.0, 0.0, false),
                point(4.0, 0.0, false),
                point(4.0, 4.0, false),
                point(0.0, 4.0, false),
            ]],
        };
        assert_eq!(
            all_off.to_path(),
            [
                PathCommand::MoveTo(0.0, 2.0),
                PathCommand::QuadTo(0.0, 0.0, 2.0, 0.0),
                PathCommand::QuadTo(4.0, 0.0, 4.0, 2.0),
                PathCommand::QuadTo(4.0, 4.0, 2.0, 4.0),
                PathCommand::QuadTo(0.0, 4.0, 0.0, 2.0),
                PathCommand::Close,
            ]
        );
        let last_on = Outline {
            contours: vec![vec![
                point(2.0, 2.0, false),
                point(4.0, 0.0, true),
                point(0.0, 0.0, true),
            ]],
        };
        assert_eq!(
            last_on.to_path(),
            [
                PathCommand::MoveTo(0.0, 0.0),
                PathCommand::QuadTo(2.0, 2.0, 4.0, 0.0),
                PathCommand::LineTo(0.0, 0.0),
                PathCommand::Close,
            ]
        );
    }

    #[test]
    fn untouched_points_follow_their_neighbours() {
        // Points 0 and 2 moved; 1 lies between them and 3 lies outside.
        let points = [(0.0, 0.0), (5.0, 0.0), (10.0, 0.0), (20.0, 0.0)];
        let mut deltas = [(2.0, 0.0), (0.0, 0.0), (4.0, 0.0), (0.0, 0.0)];
        let touched = [true, false, true, false];
        interpolate_untouched(&mut deltas, &touched, &points, 0, 3);
        assert_eq!(deltas.map(|d| d.0), [2.0, 3.0, 4.0, 4.0]);
    }
}
