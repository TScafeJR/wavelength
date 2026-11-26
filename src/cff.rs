//! Glyph outlines in `CFF ` and `CFF2` tables, which OpenType fonts with
//! PostScript curves have instead of `glyf`.

use crate::sfnt::{Bytes, Outline, OutlinePoint, region_scalars};

/// The most operators one glyph may run.
const MAX_STEPS: u32 = 200_000;
/// Subroutines nested deeper than this are not called.
const MAX_DEPTH: u32 = 10;
const MAX_STACK: usize = 513;
/// No table is larger than this.
const LARGEST: f64 = 2e9;

/// Where the parts of a table are.
#[derive(Debug, Clone, Copy)]
struct Index {
    count: usize,
    offset_size: usize,
    offsets: usize,
    /// Where offset 1 is.
    data: usize,
    end: usize,
}

impl Index {
    fn read(table: Bytes<'_>, at: usize, wide: bool) -> Option<Self> {
        let (count, head) = match wide {
            true => (table.u32(at) as usize, 4),
            false => (usize::from(table.u16(at)), 2),
        };
        if count == 0 {
            return Some(Self {
                count,
                offset_size: 1,
                offsets: at,
                data: at,
                end: at + head,
            });
        }
        let offset_size = usize::from(table.u8(at + head));
        if !(1..=4).contains(&offset_size) || count > table.0.len() {
            return None;
        }
        let offsets = at + head + 1;
        let mut index = Self {
            count,
            offset_size,
            offsets,
            data: offsets + (count + 1) * offset_size - 1,
            end: 0,
        };
        index.end = index.data.checked_add(index.offset(table, count))?;
        Some(index)
    }

    fn offset(&self, table: Bytes<'_>, item: usize) -> usize {
        let at = self.offsets + item * self.offset_size;
        (0..self.offset_size).fold(0, |value, byte| {
            value << 8 | usize::from(table.u8(at + byte))
        })
    }

    fn item<'a>(&self, table: Bytes<'a>, item: usize) -> Option<&'a [u8]> {
        if item >= self.count {
            return None;
        }
        let start = self.data.checked_add(self.offset(table, item))?;
        let end = self.data.checked_add(self.offset(table, item + 1))?;
        table.0.get(start..end)
    }
}

/// The operands before each operator of a dictionary. Two-byte operators are 1200 and up.
fn dict(data: &[u8]) -> Vec<(u16, Vec<f64>)> {
    let (mut entries, mut operands) = (Vec::new(), Vec::new());
    let mut at = 0;
    let byte = |at: usize| data.get(at).copied().unwrap_or(0);
    while at < data.len() {
        let first = byte(at);
        at += 1;
        match first {
            12 => {
                entries.push((1200 + u16::from(byte(at)), std::mem::take(&mut operands)));
                at += 1;
            }
            0..=24 => entries.push((first.into(), std::mem::take(&mut operands))),
            28 => {
                operands.push(i16::from_be_bytes([byte(at), byte(at + 1)]).into());
                at += 2;
            }
            29 => {
                let four = [byte(at), byte(at + 1), byte(at + 2), byte(at + 3)];
                operands.push(i32::from_be_bytes(four).into());
                at += 4;
            }
            30 => {
                let mut text = String::new();
                'number: while at < data.len() {
                    let pair = byte(at);
                    at += 1;
                    for nibble in [pair >> 4, pair & 15] {
                        match nibble {
                            0..=9 => text.push(char::from(b'0' + nibble)),
                            10 => text.push('.'),
                            11 => text.push('E'),
                            12 => text.push_str("E-"),
                            14 => text.push('-'),
                            _ => break 'number,
                        }
                    }
                }
                operands.push(text.parse().unwrap_or(0.0));
            }
            32..=246 => operands.push(f64::from(first) - 139.0),
            247..=250 => {
                operands.push((f64::from(first) - 247.0) * 256.0 + f64::from(byte(at)) + 108.0);
                at += 1;
            }
            251..=254 => {
                operands.push(-(f64::from(first) - 251.0) * 256.0 - f64::from(byte(at)) - 108.0);
                at += 1;
            }
            _ => {}
        }
        if operands.len() > MAX_STACK {
            break;
        }
    }
    entries
}

fn find(entries: &[(u16, Vec<f64>)], operator: u16) -> Option<&[f64]> {
    let found = entries.iter().find(|(name, _)| *name == operator)?;
    Some(&found.1)
}

fn place(entries: &[(u16, Vec<f64>)], operator: u16) -> Option<usize> {
    let place = *find(entries, operator)?.first()?;
    (1.0..LARGEST).contains(&place).then_some(place as usize)
}

struct Reader<'a> {
    table: Bytes<'a>,
    global: Index,
    local: Option<Index>,
    /// The variation store of a `CFF2` table, and the coordinates to use it at.
    store: Bytes<'a>,
    coords: &'a [i32],
    scalars: Vec<f32>,
    /// Whether the table is `CFF2`.
    second: bool,
    stack: Vec<f32>,
    hints: usize,
    width_seen: bool,
    point: (f32, f32),
    outline: Outline,
    tolerance: f32,
    steps: u32,
    done: bool,
}

/// The outline of a glyph, in font units, or `None` if the table has none for it.
///
/// Curves are turned into quadratic ones that differ by less than can be seen.
pub(crate) fn outline(
    table: Bytes<'_>,
    second: bool,
    glyph: u16,
    coords: &[i32],
    units: u16,
) -> Option<Outline> {
    let head = usize::from(table.u8(2));
    let (top, global) = if second {
        let length = usize::from(table.u16(3));
        let top = table.0.get(head..head + length)?;
        (top, Index::read(table, head + length, true)?)
    } else {
        let names = Index::read(table, head, false)?;
        let tops = Index::read(table, names.end, false)?;
        let strings = Index::read(table, tops.end, false)?;
        (
            tops.item(table, 0)?,
            Index::read(table, strings.end, false)?,
        )
    };
    let top = dict(top);
    let glyphs = Index::read(table, place(&top, 17)?, second)?;
    let code = glyphs.item(table, glyph.into())?;
    // Where there are several private dictionaries, each glyph says which is its own.
    let owner = match place(&top, 1236) {
        Some(fonts) => {
            let fonts = Index::read(table, fonts, second)?;
            let choice = place(&top, 1237).map_or(0, |at| choose(table.at(at), glyph));
            dict(fonts.item(table, choice)?)
        }
        None => top.clone(),
    };
    let private = match find(&owner, 18) {
        Some(&[size, offset])
            if (1.0..LARGEST).contains(&offset) && (0.0..LARGEST).contains(&size) =>
        {
            Some((offset as usize, size as usize))
        }
        _ => None,
    };
    let entries = private
        .and_then(|(offset, size)| table.0.get(offset..offset.checked_add(size)?))
        .map(dict)
        .unwrap_or_default();
    let local = private.zip(place(&entries, 19));
    let local = local.and_then(|((offset, _), subrs)| Index::read(table, offset + subrs, second));
    let store = place(&top, 24).map_or(Bytes(&[]), |at| table.at(at + 2));
    let mut reader = Reader {
        table,
        global,
        local,
        store,
        coords,
        scalars: Vec::new(),
        second,
        stack: Vec::new(),
        hints: 0,
        width_seen: second,
        point: (0.0, 0.0),
        outline: Outline::default(),
        tolerance: f32::from(units) * 0.0002,
        steps: MAX_STEPS,
        done: false,
    };
    reader.scalars = region_scalars(
        store,
        find(&entries, 22).map_or(0, |v| v.first().map_or(0, |&v| v as u16)),
        coords,
    );
    reader.run(code, 0)?;
    Some(reader.outline)
}

fn choose(table: Bytes<'_>, glyph: u16) -> usize {
    match table.u8(0) {
        0 => table.u8(1 + usize::from(glyph)).into(),
        3 => {
            let count = usize::from(table.u16(1));
            let range = (0..count)
                .take_while(|range| table.u16(3 + range * 3) <= glyph)
                .last();
            range.map_or(0, |range| table.u8(5 + range * 3).into())
        }
        4 => {
            let count = table.u32(1) as usize;
            let range = (0..count.min(table.0.len()))
                .take_while(|range| table.u32(5 + range * 6) <= u32::from(glyph))
                .last();
            range.map_or(0, |range| table.u16(9 + range * 6).into())
        }
        _ => 0,
    }
}

impl Reader<'_> {
    fn run(&mut self, code: &[u8], depth: u32) -> Option<()> {
        let mut at = 0;
        let byte = |at: usize| code.get(at).copied().unwrap_or(0);
        while at < code.len() && !self.done {
            self.steps = self.steps.checked_sub(1)?;
            let first = byte(at);
            at += 1;
            match first {
                28 => {
                    self.push(f32::from(i16::from_be_bytes([byte(at), byte(at + 1)])))?;
                    at += 2;
                }
                32..=246 => self.push(f32::from(first) - 139.0)?,
                247..=250 => {
                    self.push((f32::from(first) - 247.0) * 256.0 + f32::from(byte(at)) + 108.0)?;
                    at += 1;
                }
                251..=254 => {
                    self.push(-(f32::from(first) - 251.0) * 256.0 - f32::from(byte(at)) - 108.0)?;
                    at += 1;
                }
                255 => {
                    let four = [byte(at), byte(at + 1), byte(at + 2), byte(at + 3)];
                    self.push(i32::from_be_bytes(four) as f32 / 65536.0)?;
                    at += 4;
                }
                // Hints, which only count here for how long their masks are.
                1 | 3 | 18 | 23 => {
                    self.take_width(self.stack.len() % 2 == 1);
                    self.hints += self.stack.len() / 2;
                    self.stack.clear();
                }
                19 | 20 => {
                    self.take_width(self.stack.len() % 2 == 1);
                    self.hints += self.stack.len() / 2;
                    self.stack.clear();
                    at += self.hints.div_ceil(8);
                }
                10 | 29 => {
                    let index = match first {
                        10 => self.local,
                        _ => Some(self.global),
                    };
                    let number = self.stack.pop()?;
                    let index = index?;
                    let bias = match index.count {
                        ..1240 => 107.0,
                        1240..33900 => 1131.0,
                        _ => 32768.0,
                    };
                    let number = number + bias;
                    if number < 0.0 || depth >= MAX_DEPTH {
                        return None;
                    }
                    let code = index.item(self.table, number as usize)?;
                    self.run(code, depth + 1)?;
                }
                11 => return Some(()),
                12 => {
                    let second = byte(at);
                    at += 1;
                    self.flex(second);
                }
                _ => self.operator(first)?,
            }
        }
        Some(())
    }

    fn push(&mut self, value: f32) -> Option<()> {
        self.stack.push(value);
        (self.stack.len() <= MAX_STACK).then_some(())
    }

    /// The width comes before the operands of the first operator that has any.
    fn take_width(&mut self, extra: bool) {
        if !self.width_seen && extra && !self.stack.is_empty() {
            self.stack.remove(0);
        }
        self.width_seen = true;
    }

    fn operator(&mut self, operator: u8) -> Option<()> {
        match operator {
            21 => self.take_width(self.stack.len() > 2),
            4 | 22 => self.take_width(self.stack.len() > 1),
            14 => {
                self.take_width(!matches!(self.stack.len(), 0 | 4));
                self.done = true;
                return Some(());
            }
            // Which list of regions to blend with.
            15 if self.second => {
                let index = self.stack.pop()? as u16;
                self.scalars = region_scalars(self.store, index, self.coords);
                self.stack.clear();
                return Some(());
            }
            16 if self.second => return self.blend(),
            _ => {}
        }
        let stack = std::mem::take(&mut self.stack);
        let mut rest = &stack[..];
        match operator {
            21 if stack.len() >= 2 => self.move_by(stack[0], stack[1]),
            22 if !stack.is_empty() => self.move_by(stack[0], 0.0),
            4 if !stack.is_empty() => self.move_by(0.0, stack[0]),
            5 => {
                for pair in stack.chunks_exact(2) {
                    self.line_by(pair[0], pair[1]);
                }
            }
            6 | 7 => {
                for (index, &step) in stack.iter().enumerate() {
                    match (operator == 6) == (index % 2 == 0) {
                        true => self.line_by(step, 0.0),
                        false => self.line_by(0.0, step),
                    }
                }
            }
            8 | 24 => {
                while let [a, b, c, d, e, f, after @ ..] = rest {
                    self.curve_by([*a, *b, *c, *d, *e, *f]);
                    rest = after;
                }
                if let ([x, y, ..], 24) = (rest, operator) {
                    self.line_by(*x, *y);
                }
            }
            25 => {
                while let [x, y, after @ ..] = rest
                    && after.len() >= 6
                {
                    self.line_by(*x, *y);
                    rest = after;
                }
                if let [a, b, c, d, e, f, ..] = rest {
                    self.curve_by([*a, *b, *c, *d, *e, *f]);
                }
            }
            26 | 27 => {
                let mut aside = 0.0;
                if rest.len() % 4 == 1 {
                    aside = rest[0];
                    rest = &rest[1..];
                }
                for four in rest.chunks_exact(4) {
                    let aside = std::mem::take(&mut aside);
                    match operator {
                        26 => self.curve_by([aside, four[0], four[1], four[2], 0.0, four[3]]),
                        _ => self.curve_by([four[0], aside, four[1], four[2], four[3], 0.0]),
                    }
                }
            }
            30 | 31 => {
                let mut across = operator == 31;
                while let [a, b, c, d, after @ ..] = rest {
                    let last = match after {
                        [last] => *last,
                        _ => 0.0,
                    };
                    match across {
                        true => self.curve_by([*a, 0.0, *b, *c, last, *d]),
                        false => self.curve_by([0.0, *a, *b, *c, *d, last]),
                    }
                    across = !across;
                    rest = after;
                }
            }
            _ => {}
        }
        Some(())
    }

    /// Adds the variation deltas on the stack to the values below them.
    fn blend(&mut self) -> Option<()> {
        let count = self.stack.pop()? as usize;
        let regions = self.scalars.len();
        let needed = count.checked_mul(regions + 1)?;
        let start = self.stack.len().checked_sub(needed)?;
        for index in 0..count {
            let deltas = start + count + index * regions;
            let delta: f32 = (0..regions)
                .map(|region| self.stack[deltas + region] * self.scalars[region])
                .sum();
            self.stack[start + index] += delta;
        }
        self.stack.truncate(start + count);
        Some(())
    }

    /// The operators for two curves that meet almost flat.
    fn flex(&mut self, operator: u8) {
        let stack = std::mem::take(&mut self.stack);
        match (operator, &stack[..]) {
            (35, [a, b, c, d, e, f, g, h, i, j, k, l, ..]) => {
                self.curve_by([*a, *b, *c, *d, *e, *f]);
                self.curve_by([*g, *h, *i, *j, *k, *l]);
            }
            (34, [a, b, c, d, e, f, g]) => {
                self.curve_by([*a, 0.0, *b, *c, *d, 0.0]);
                self.curve_by([*e, 0.0, *f, -c, *g, 0.0]);
            }
            (36, [a, b, c, d, e, f, g, h, i]) => {
                self.curve_by([*a, *b, *c, *d, *e, 0.0]);
                self.curve_by([*f, 0.0, *g, *h, *i, -(b + d + h)]);
            }
            (37, [a, b, c, d, e, f, g, h, i, j, last]) => {
                let (dx, dy) = (a + c + e + g + i, b + d + f + h + j);
                self.curve_by([*a, *b, *c, *d, *e, *f]);
                match dx.abs() > dy.abs() {
                    true => self.curve_by([*g, *h, *i, *j, *last, -dy]),
                    false => self.curve_by([*g, *h, *i, *j, -dx, *last]),
                }
            }
            _ => {}
        }
    }

    fn add(&mut self, (x, y): (f32, f32), on_curve: bool) {
        if let Some(contour) = self.outline.contours.last_mut() {
            contour.push(OutlinePoint { x, y, on_curve });
        }
    }

    fn move_by(&mut self, dx: f32, dy: f32) {
        self.point = (self.point.0 + dx, self.point.1 + dy);
        self.outline.contours.push(Vec::new());
        self.add(self.point, true);
    }

    fn line_by(&mut self, dx: f32, dy: f32) {
        self.point = (self.point.0 + dx, self.point.1 + dy);
        self.add(self.point, true);
    }

    fn curve_by(&mut self, [a, b, c, d, e, f]: [f32; 6]) {
        let p0 = self.point;
        let p1 = (p0.0 + a, p0.1 + b);
        let p2 = (p1.0 + c, p1.1 + d);
        let p3 = (p2.0 + e, p2.1 + f);
        self.point = p3;
        // How far one quadratic curve would be off shrinks with the cube of how many there are.
        let bend = (
            p3.0 - 3.0 * p2.0 + 3.0 * p1.0 - p0.0,
            p3.1 - 3.0 * p2.1 + 3.0 * p1.1 - p0.1,
        );
        let off = bend.0.hypot(bend.1) * 3f32.sqrt() / 36.0;
        let parts = (off / self.tolerance.max(1e-3))
            .cbrt()
            .ceil()
            .clamp(1.0, 16.0);
        let at = |t: f32| {
            let u = 1.0 - t;
            let weights = [u * u * u, 3.0 * u * u * t, 3.0 * u * t * t, t * t * t];
            let sum = |v: [f32; 4]| weights.iter().zip(v).map(|(w, v)| w * v).sum::<f32>();
            (sum([p0.0, p1.0, p2.0, p3.0]), sum([p0.1, p1.1, p2.1, p3.1]))
        };
        let slope = |t: f32| {
            let u = 1.0 - t;
            let along = |v: [f32; 4]| {
                3.0 * (u * u * (v[1] - v[0]) + 2.0 * u * t * (v[2] - v[1]) + t * t * (v[3] - v[2]))
            };
            (
                along([p0.0, p1.0, p2.0, p3.0]),
                along([p0.1, p1.1, p2.1, p3.1]),
            )
        };
        for part in 0..parts as u32 {
            let (t0, t1) = (part as f32 / parts, (part + 1) as f32 / parts);
            let (from, to) = (at(t0), at(t1));
            let (s0, s1) = (slope(t0), slope(t1));
            // Halfway between where the two ends point to.
            let step = (t1 - t0) / 4.0;
            let control = (
                (from.0 + to.0) / 2.0 + (s0.0 - s1.0) * step,
                (from.1 + to.1) / 2.0 + (s0.1 - s1.1) * step,
            );
            self.add(control, false);
            self.add(if part + 1 == parts as u32 { p3 } else { to }, true);
        }
    }
}

#[cfg(test)]
mod tests {
    use crate::sfnt::FontFile;

    const FONT: &str = "/System/Library/Fonts/Supplemental/STIXGeneral.otf";

    #[test]
    fn reads_outlines_where_there_is_a_font_with_them() {
        let Some(file) = std::fs::read(FONT).ok().and_then(|d| FontFile::parse(d, 0)) else {
            return;
        };
        let face = file.instance(&[]);
        let bounds = |c: char| {
            let outline = face.outline(face.glyph_id(c).unwrap_or(0));
            let points: Vec<_> = outline.contours.into_iter().flatten().collect();
            let low = points.iter().map(|p| p.y).fold(f32::INFINITY, f32::min);
            let high = points.iter().map(|p| p.y).fold(0.0, f32::max);
            (low.round(), high.round())
        };
        assert_eq!(bounds('H'), (0.0, 662.0));
        assert_eq!(bounds('o'), (-10.0, 460.0));
        assert!(face.outline(face.glyph_id(' ').unwrap_or(0)).is_empty());
    }

    #[test]
    fn damaged_tables_do_no_harm() {
        let Some(data) = std::fs::read(FONT).ok() else {
            return;
        };
        let Some(file) = FontFile::parse(data.clone(), 0) else {
            return;
        };
        let Some(table) = file.table(b"CFF ") else {
            return;
        };
        let start = data
            .windows(64)
            .position(|window| window == &table[..64])
            .unwrap_or(0);
        let mut seed = 7u32;
        let mut random = move || {
            seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            (seed >> 8) as usize
        };
        for round in 0..60 {
            let mut broken = data.clone();
            let reach = if round % 2 == 0 { 400 } else { table.len() };
            for _ in 0..1 + random() % 20 {
                broken[start + random() % reach] = random() as u8;
            }
            if let Some(file) = FontFile::parse(broken, 0) {
                let face = file.instance(&[]);
                for glyph in 0..40 {
                    face.outline(glyph * 7);
                }
            }
        }
    }
}
