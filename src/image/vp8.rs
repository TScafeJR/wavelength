//! VP8: the pictures inside lossy WebP files, with the arithmetic of the reference library.

use super::vp8_tables::{
    AC_STEPS, DC_STEPS, DEFAULT_PROBABILITIES, MODE_PROBABILITIES, UPDATE_PROBABILITIES,
};
use super::{Image, check_size};

type Outcome<T> = std::result::Result<T, &'static str>;
type Probabilities = [[[[u8; 11]; 3]; 8]; 4];

const ZIGZAG: [usize; 16] = [0, 1, 4, 8, 5, 2, 3, 6, 9, 12, 13, 10, 7, 11, 14, 15];
const BANDS: [usize; 17] = [0, 1, 2, 3, 6, 4, 5, 6, 6, 6, 6, 6, 6, 6, 6, 7, 0];

// Modes of small blocks.
const B_DC: u8 = 0;
const B_TM: u8 = 1;
const B_VE: u8 = 2;
const B_HE: u8 = 3;
const B_LD: u8 = 4;
const B_RD: u8 = 5;
const B_VR: u8 = 6;
const B_VL: u8 = 7;
const B_HD: u8 = 8;
const B_HU: u8 = 9;

/// Reads yes-or-no answers of known likelihood.
struct Bool<'a> {
    data: &'a [u8],
    at: usize,
    value: u64,
    /// How many bits of `value` beyond the top eight are there.
    spare: i32,
    range: u32,
}

impl<'a> Bool<'a> {
    fn new(data: &'a [u8]) -> Self {
        Self {
            data,
            at: 0,
            value: 0,
            spare: -8,
            range: 255,
        }
    }

    fn get(&mut self, probability: u8) -> bool {
        while self.spare < 0 {
            let byte = self.data.get(self.at).copied().unwrap_or(0);
            self.at += 1;
            self.value = self.value << 8 | u64::from(byte);
            self.spare += 8;
        }
        let split = 1 + (((self.range - 1) * u32::from(probability)) >> 8);
        let wide = u64::from(split) << self.spare;
        let answer = self.value >= wide;
        if answer {
            self.value -= wide;
            self.range -= split;
        } else {
            self.range = split;
        }
        let shift = self.range.leading_zeros() - 24;
        self.range <<= shift;
        self.spare -= shift as i32;
        answer
    }

    fn flag(&mut self) -> bool {
        self.get(128)
    }

    fn number(&mut self, bits: u32) -> i32 {
        (0..bits).fold(0, |value, _| value << 1 | i32::from(self.flag()))
    }

    fn signed(&mut self, bits: u32) -> i32 {
        let value = self.number(bits);
        if self.flag() { -value } else { value }
    }

    fn optional(&mut self, bits: u32) -> i32 {
        if self.flag() { self.signed(bits) } else { 0 }
    }

    /// Whether far more was read than there is.
    fn spent(&self) -> bool {
        self.at > self.data.len() + 64
    }
}

/// How coarsely each kind of coefficient was stored: the average, then the details.
#[derive(Clone, Copy, Default)]
struct Steps {
    y: [i32; 2],
    y2: [i32; 2],
    uv: [i32; 2],
}

#[derive(Clone, Copy, Default)]
struct Filter {
    limit: i32,
    inner_limit: i32,
    edge: i32,
    inside: bool,
}

/// A plane of samples with a border above and to the left for predictions.
struct Plane {
    data: Vec<u8>,
    stride: usize,
}

impl Plane {
    /// The border is one sample to the left, one row above and a few samples to the right.
    fn new(width: usize, height: usize) -> Self {
        let stride = width + 1 + 4;
        let mut data = vec![0; stride * (height + 1)];
        data[..stride].fill(127);
        for row in data.chunks_exact_mut(stride).skip(1) {
            row[0] = 129;
        }
        Self { data, stride }
    }

    fn at(&self, x: usize, y: usize) -> usize {
        (y + 1) * self.stride + x + 1
    }
}

struct Frame {
    columns: usize,
    rows: usize,
    planes: [Plane; 3],
    filters: Vec<Filter>,
}

/// Decodes a VP8 key frame.
pub(super) fn decode(data: &[u8], alpha: Option<&[u8]>) -> Outcome<Image> {
    let [a, b, c, 0x9D, 1, 0x2A, w0, w1, h0, h1, rest @ ..] = data else {
        return Err("not a key frame");
    };
    let tag = u32::from(*a) | u32::from(*b) << 8 | u32::from(*c) << 16;
    if tag & 1 != 0 || tag >> 1 & 7 > 3 {
        return Err("not a key frame");
    }
    let width = (usize::from(*w0) | usize::from(*w1) << 8) & 0x3FFF;
    let height = (usize::from(*h0) | usize::from(*h1) << 8) & 0x3FFF;
    check_size(width, height)?;
    let first = (tag >> 5) as usize;
    let mut head = Bool::new(rest.get(..first).ok_or("cut short")?);
    let frame = read(
        &mut head,
        &rest[first..],
        width.div_ceil(16),
        height.div_ceil(16),
    )?;
    Ok(to_rgba(&frame, width, height, alpha))
}

fn read(head: &mut Bool, body: &[u8], columns: usize, rows: usize) -> Outcome<Frame> {
    head.number(2);
    let segmented = head.flag();
    let mut mapped = false;
    let mut absolute = false;
    let mut segment_steps = [0; 4];
    let mut segment_levels = [0; 4];
    let mut segment_tree = [255u8; 3];
    if segmented {
        mapped = head.flag();
        if head.flag() {
            absolute = head.flag();
            segment_steps = std::array::from_fn(|_| head.optional(7));
            segment_levels = std::array::from_fn(|_| head.optional(6));
        }
        if mapped {
            for probability in &mut segment_tree {
                if head.flag() {
                    *probability = head.number(8) as u8;
                }
            }
        }
    }
    let simple = head.flag();
    let level = head.number(6);
    let sharpness = head.number(3);
    let (mut frame_delta, mut mode_delta) = (0, 0);
    if head.flag() && head.flag() {
        let deltas: [i32; 8] = std::array::from_fn(|_| head.optional(6));
        (frame_delta, mode_delta) = (deltas[0], deltas[4]);
    }
    let count = 1 << head.number(2);
    let sizes = body.get(..3 * (count - 1)).ok_or("cut short")?;
    let mut rest = &body[sizes.len()..];
    let mut parts = Vec::new();
    for size in sizes.chunks_exact(3) {
        let size = usize::from(size[0]) | usize::from(size[1]) << 8 | usize::from(size[2]) << 16;
        let (part, after) = rest.split_at(size.min(rest.len()));
        parts.push(Bool::new(part));
        rest = after;
    }
    parts.push(Bool::new(rest));

    let base = head.number(7);
    let deltas: [i32; 5] = std::array::from_fn(|_| head.optional(4));
    let steps: [Steps; 4] = std::array::from_fn(|segment| {
        let base = match (segmented, absolute) {
            (false, _) => base,
            (true, true) => segment_steps[segment],
            (true, false) => base + segment_steps[segment],
        };
        let dc =
            |delta: i32, most: i32| i32::from(DC_STEPS[(base + delta).clamp(0, most) as usize]);
        let ac = |delta: i32| i32::from(AC_STEPS[(base + delta).clamp(0, 127) as usize]);
        Steps {
            y: [dc(deltas[0], 127), ac(0)],
            y2: [
                dc(deltas[1], 127) * 2,
                ((ac(deltas[2]) * 101_581) >> 16).max(8),
            ],
            uv: [dc(deltas[3], 117), ac(deltas[4])],
        }
    });
    let strengths: [[Filter; 2]; 4] = std::array::from_fn(|segment| {
        std::array::from_fn(|small| {
            let base = match (segmented, absolute) {
                (false, _) => level,
                (true, true) => segment_levels[segment],
                (true, false) => level + segment_levels[segment],
            };
            let level = base + frame_delta + if small == 1 { mode_delta } else { 0 };
            let level = level.clamp(0, 63);
            if level == 0 {
                return Filter::default();
            }
            let mut inner = level;
            if sharpness > 0 {
                inner >>= if sharpness > 4 { 2 } else { 1 };
                inner = inner.min(9 - sharpness);
            }
            let inner = inner.max(1);
            Filter {
                limit: 2 * level + inner,
                inner_limit: inner,
                edge: match level {
                    40.. => 2,
                    15.. => 1,
                    _ => 0,
                },
                inside: small == 1,
            }
        })
    });
    head.flag();
    let mut probabilities = DEFAULT_PROBABILITIES;
    for (kind, updates) in probabilities.iter_mut().zip(&UPDATE_PROBABILITIES) {
        for (band, updates) in kind.iter_mut().zip(updates) {
            for (context, updates) in band.iter_mut().zip(updates) {
                for (probability, &update) in context.iter_mut().zip(updates) {
                    if head.get(update) {
                        *probability = head.number(8) as u8;
                    }
                }
            }
        }
    }
    let skipping = head.flag().then(|| head.number(8) as u8);

    let mut frame = Frame {
        columns,
        rows,
        planes: [
            Plane::new(columns * 16, rows * 16),
            Plane::new(columns * 8, rows * 8),
            Plane::new(columns * 8, rows * 8),
        ],
        filters: vec![Filter::default(); columns * rows],
    };
    let mut modes_above = vec![B_DC; columns * 4];
    // Which blocks above had coefficients: four of brightness, two each of colour, one of averages.
    let mut above = vec![[0u8; 9]; columns];
    'rows: for row in 0..rows {
        let part = &mut parts[row & (count - 1)];
        let mut modes_left = [B_DC; 4];
        let mut left = [0u8; 9];
        for column in 0..columns {
            if head.spent() || part.spent() {
                break 'rows;
            }
            let mut segment = 0;
            if mapped {
                segment = match head.get(segment_tree[0]) {
                    false => usize::from(head.get(segment_tree[1])),
                    true => 2 + usize::from(head.get(segment_tree[2])),
                };
            }
            let skip = skipping.is_some_and(|probability| head.get(probability));
            let small = !head.get(145);
            let mut modes = [B_DC; 16];
            let top = &mut modes_above[column * 4..column * 4 + 4];
            if small {
                for (index, mode) in modes.iter_mut().enumerate() {
                    let (x, y) = (index % 4, index / 4);
                    *mode = small_mode(
                        head,
                        &MODE_PROBABILITIES[usize::from(top[x])][usize::from(modes_left[y])],
                    );
                    (top[x], modes_left[y]) = (*mode, *mode);
                }
            } else {
                let mode = match head.get(156) {
                    true if head.get(128) => B_TM,
                    true => B_HE,
                    false if head.get(163) => B_VE,
                    false => B_DC,
                };
                modes = [mode; 16];
                top.fill(mode);
                modes_left = [mode; 4];
            }
            let colour_mode = match () {
                () if !head.get(142) => B_DC,
                () if !head.get(114) => B_VE,
                () if head.get(183) => B_TM,
                () => B_HE,
            };

            let mut coefficients = [0i16; 384];
            let mut filled = [false; 24];
            if skip {
                let keep = |nonzero: &mut [u8; 9]| {
                    let averages = nonzero[8];
                    *nonzero = [0; 9];
                    if small {
                        nonzero[8] = averages;
                    }
                };
                keep(&mut left);
                keep(&mut above[column]);
            } else {
                residuals(
                    part,
                    &probabilities,
                    &steps[segment],
                    small,
                    (&mut above[column], &mut left),
                    &mut coefficients,
                    &mut filled,
                );
            }
            let mut filter = strengths[segment][usize::from(small)];
            filter.inside |= filled.contains(&true);
            frame.filters[row * columns + column] = filter;
            frame.predict(
                column,
                row,
                small,
                &modes,
                colour_mode,
                &coefficients,
                &filled,
            );
        }
    }
    frame.smooth(simple);
    Ok(frame)
}

fn small_mode(head: &mut Bool, p: &[u8; 9]) -> u8 {
    if !head.get(p[0]) {
        B_DC
    } else if !head.get(p[1]) {
        B_TM
    } else if !head.get(p[2]) {
        B_VE
    } else if !head.get(p[3]) {
        if !head.get(p[4]) {
            B_HE
        } else if !head.get(p[5]) {
            B_RD
        } else {
            B_VR
        }
    } else if !head.get(p[6]) {
        B_LD
    } else if !head.get(p[7]) {
        B_VL
    } else if !head.get(p[8]) {
        B_HD
    } else {
        B_HU
    }
}

/// Reads the coefficients of one block. Returns where the last of them is, plus one.
fn block(
    part: &mut Bool,
    probabilities: &[[[u8; 11]; 3]; 8],
    context: usize,
    steps: [i32; 2],
    first: usize,
    out: &mut [i16],
) -> usize {
    let mut n = first;
    let mut p = &probabilities[BANDS[n]][context];
    while n < 16 {
        if !part.get(p[0]) {
            return n;
        }
        while !part.get(p[1]) {
            n += 1;
            p = &probabilities[BANDS[n]][0];
            if n == 16 {
                return 16;
            }
        }
        let (value, context) = if !part.get(p[2]) {
            (1, 1)
        } else {
            (large_value(part, p), 2)
        };
        p = &probabilities[BANDS[n + 1]][context];
        let value = if part.flag() { -value } else { value };
        out[ZIGZAG[n]] = (value * steps[usize::from(n > 0)]) as i16;
        n += 1;
    }
    16
}

fn large_value(part: &mut Bool, p: &[u8; 11]) -> i32 {
    const EXTRA: [&[u8]; 4] = [
        &[173, 148, 140],
        &[176, 155, 140, 135],
        &[180, 157, 141, 134, 130],
        &[254, 254, 243, 230, 196, 177, 153, 140, 133, 130, 129],
    ];
    if !part.get(p[3]) {
        if !part.get(p[4]) {
            2
        } else {
            3 + i32::from(part.get(p[5]))
        }
    } else if !part.get(p[6]) {
        if !part.get(p[7]) {
            5 + i32::from(part.get(159))
        } else {
            let high = 2 * i32::from(part.get(165));
            7 + high + i32::from(part.get(145))
        }
    } else {
        let high = usize::from(part.get(p[8]));
        let low = usize::from(part.get(p[9 + high]));
        let kind = 2 * high + low;
        let extra = EXTRA[kind]
            .iter()
            .fold(0, |value, &p| value << 1 | i32::from(part.get(p)));
        extra + 3 + (8 << kind)
    }
}

fn residuals(
    part: &mut Bool,
    probabilities: &Probabilities,
    steps: &Steps,
    small: bool,
    (above, left): (&mut [u8; 9], &mut [u8; 9]),
    out: &mut [i16; 384],
    filled: &mut [bool; 24],
) {
    let (mut first, mut kind) = (0, 3);
    if !small {
        let mut averages = [0; 16];
        let context = usize::from(above[8] + left[8]);
        let found = block(part, &probabilities[1], context, steps.y2, 0, &mut averages);
        (above[8], left[8]) = (u8::from(found > 0), u8::from(found > 0));
        spread_averages(&averages, out);
        (first, kind) = (1, 0);
    }
    let mut one = |index: usize, kind: usize, steps, first, place: (usize, usize)| {
        let context = usize::from(above[place.0] + left[place.1]);
        let target = &mut out[index * 16..index * 16 + 16];
        let found = block(part, &probabilities[kind], context, steps, first, target);
        let some = u8::from(found > first);
        (above[place.0], left[place.1]) = (some, some);
        filled[index] = found > 1 || target[0] != 0;
    };
    for index in 0..16 {
        one(index, kind, steps.y, first, (index % 4, index / 4));
    }
    for plane in 0..2 {
        for index in 0..4 {
            let start = 4 + plane * 2;
            let place = (start + index % 2, start + index / 2);
            one(16 + plane * 4 + index, 2, steps.uv, 0, place);
        }
    }
}

/// Turns the averages of sixteen blocks back from their own transform.
fn spread_averages(input: &[i16; 16], out: &mut [i16; 384]) {
    let mut work = [0i32; 16];
    for i in 0..4 {
        let at = |row: usize| i32::from(input[row * 4 + i]);
        let (a0, a1) = (at(0) + at(3), at(1) + at(2));
        let (a2, a3) = (at(1) - at(2), at(0) - at(3));
        work[i] = a0 + a1;
        work[8 + i] = a0 - a1;
        work[4 + i] = a3 + a2;
        work[12 + i] = a3 - a2;
    }
    for i in 0..4 {
        let row = &work[i * 4..i * 4 + 4];
        let dc = row[0] + 3;
        let (a0, a1) = (dc + row[3], row[1] + row[2]);
        let (a2, a3) = (row[1] - row[2], dc - row[3]);
        for (x, value) in [a0 + a1, a3 + a2, a0 - a1, a3 - a2].into_iter().enumerate() {
            out[(i * 4 + x) * 16] = (value >> 3) as i16;
        }
    }
}

fn clip(value: i32) -> u8 {
    value.clamp(0, 255) as u8
}

impl Frame {
    #[allow(clippy::too_many_arguments)]
    fn predict(
        &mut self,
        column: usize,
        row: usize,
        small: bool,
        modes: &[u8; 16],
        colour_mode: u8,
        coefficients: &[i16; 384],
        filled: &[bool; 24],
    ) {
        let y_plane = &mut self.planes[0];
        let corner = y_plane.at(column * 16, row * 16);
        let stride = y_plane.stride;
        let edges = (column > 0, row > 0);
        if small {
            // Blocks on the right look at the row above the whole unit for what is beyond them.
            let beyond: [u8; 4] = std::array::from_fn(|x| {
                let start = corner - stride + 16;
                match column + 1 < self.columns || row == 0 {
                    true => y_plane.data[start + x],
                    false => y_plane.data[start - 1],
                }
            });
            for (index, &mode) in modes.iter().enumerate() {
                let (x, y) = (index % 4, index / 4);
                let at = corner + y * 4 * stride + x * 4;
                let mut above: [u8; 8] = std::array::from_fn(|x| y_plane.data[at - stride + x]);
                if x == 3 {
                    above[4..].copy_from_slice(&beyond);
                }
                predict_small(&mut y_plane.data, at, stride, mode, above);
                add(&mut y_plane.data, at, stride, coefficients, index, filled);
            }
        } else {
            predict_large(&mut y_plane.data, corner, stride, 16, modes[0], edges);
            for index in 0..16 {
                let at = corner + index / 4 * 4 * stride + index % 4 * 4;
                add(&mut y_plane.data, at, stride, coefficients, index, filled);
            }
        }
        for plane in 0..2 {
            let target = &mut self.planes[1 + plane];
            let corner = target.at(column * 8, row * 8);
            let stride = target.stride;
            predict_large(&mut target.data, corner, stride, 8, colour_mode, edges);
            for index in 0..4 {
                let at = corner + index / 2 * 4 * stride + index % 2 * 4;
                let block = 16 + plane * 4 + index;
                add(&mut target.data, at, stride, coefficients, block, filled);
            }
        }
    }

    /// Softens the edges between blocks.
    fn smooth(&mut self, simple: bool) {
        for row in 0..self.rows {
            for column in 0..self.columns {
                let filter = self.filters[row * self.columns + column];
                if filter.limit == 0 {
                    continue;
                }
                let planes = if simple { 1 } else { 3 };
                for (index, plane) in self.planes[..planes].iter_mut().enumerate() {
                    let size = if index == 0 { 16 } else { 8 };
                    let corner = plane.at(column * size, row * size);
                    let stride = plane.stride;
                    let mut edge = |at: usize, across: bool, outer: bool| {
                        let (step, along) = if across { (1, stride) } else { (stride, 1) };
                        let limit = filter.limit + if outer { 4 } else { 0 };
                        for n in 0..size {
                            let at = at + n * along;
                            if simple {
                                smooth_simple(&mut plane.data, at, step, 2 * limit + 1);
                            } else {
                                smooth_edge(
                                    &mut plane.data,
                                    at,
                                    step,
                                    2 * limit + 1,
                                    filter,
                                    outer,
                                );
                            }
                        }
                    };
                    let inner = (4..size).step_by(4);
                    if column > 0 {
                        edge(corner, true, true);
                    }
                    if filter.inside {
                        inner.clone().for_each(|x| edge(corner + x, true, false));
                    }
                    if row > 0 {
                        edge(corner, false, true);
                    }
                    if filter.inside {
                        inner.for_each(|y| edge(corner + y * stride, false, false));
                    }
                }
            }
        }
    }
}

/// Adds a block's differences to what was predicted.
fn add(
    data: &mut [u8],
    at: usize,
    stride: usize,
    coefficients: &[i16; 384],
    block: usize,
    filled: &[bool; 24],
) {
    if !filled[block] {
        return;
    }
    let input = &coefficients[block * 16..block * 16 + 16];
    let mul1 = |a: i32| (a.wrapping_mul(20_091) >> 16) + a;
    let mul2 = |a: i32| a.wrapping_mul(35_468) >> 16;
    let mut work = [0i32; 16];
    for i in 0..4 {
        let value = |row: usize| i32::from(input[row * 4 + i]);
        let (a, b) = (value(0) + value(2), value(0) - value(2));
        let c = mul2(value(1)) - mul1(value(3));
        let d = mul1(value(1)) + mul2(value(3));
        work[i * 4..i * 4 + 4].copy_from_slice(&[a + d, b + c, b - c, a - d]);
    }
    for y in 0..4 {
        let dc = work[y] + 4;
        let (a, b) = (dc + work[8 + y], dc - work[8 + y]);
        let c = mul2(work[4 + y]) - mul1(work[12 + y]);
        let d = mul1(work[4 + y]) + mul2(work[12 + y]);
        for (x, value) in [a + d, b + c, b - c, a - d].into_iter().enumerate() {
            let pixel = &mut data[at + y * stride + x];
            *pixel = clip(i32::from(*pixel) + (value >> 3));
        }
    }
}

/// Predicts a whole unit from what is above and to the left of it.
fn predict_large(
    data: &mut [u8],
    at: usize,
    stride: usize,
    size: usize,
    mode: u8,
    (has_left, has_above): (bool, bool),
) {
    let shift = size.trailing_zeros();
    match mode {
        B_DC => {
            let above: u32 = data[at - stride..at - stride + size]
                .iter()
                .map(|&value| u32::from(value))
                .sum();
            let left: u32 = (0..size)
                .map(|y| u32::from(data[at + y * stride - 1]))
                .sum();
            let value = match (has_left, has_above) {
                (true, true) => (above + left + size as u32) >> (shift + 1),
                (true, false) => (left + size as u32 / 2) >> shift,
                (false, true) => (above + size as u32 / 2) >> shift,
                (false, false) => 128,
            };
            for y in 0..size {
                data[at + y * stride..at + y * stride + size].fill(value as u8);
            }
        }
        B_TM => gradient(data, at, stride, size),
        B_VE => {
            for y in 0..size {
                data.copy_within(at - stride..at - stride + size, at + y * stride);
            }
        }
        _ => {
            for y in 0..size {
                let row = at + y * stride;
                let value = data[row - 1];
                data[row..row + size].fill(value);
            }
        }
    }
}

fn gradient(data: &mut [u8], at: usize, stride: usize, size: usize) {
    let corner = i32::from(data[at - stride - 1]);
    for y in 0..size {
        let row = at + y * stride;
        let left = i32::from(data[row - 1]);
        for x in 0..size {
            data[row + x] = clip(left + i32::from(data[at - stride + x]) - corner);
        }
    }
}

fn predict_small(data: &mut [u8], at: usize, stride: usize, mode: u8, above: [u8; 8]) {
    if mode == B_TM {
        return gradient(data, at, stride, 4);
    }
    // The samples around the corner, from the lowest on the left to the last on the right.
    let mut edge = [0i32; 13];
    for (n, value) in edge.iter_mut().enumerate() {
        *value = i32::from(match n {
            0..4 => data[at + (3 - n) * stride - 1],
            4 => data[at - stride - 1],
            _ => above[n - 5],
        });
    }
    let two = |a: usize, b: usize| (edge[a] + edge[b] + 1) >> 1;
    let three = |a: usize, b: usize, c: usize| (edge[a] + 2 * edge[b] + edge[c] + 2) >> 2;
    let along = |n: usize| three(n - 1, n, n + 1);
    for y in 0..4usize {
        for x in 0..4usize {
            let value = match mode {
                B_DC => (edge[..4].iter().sum::<i32>() + edge[5..9].iter().sum::<i32>() + 4) >> 3,
                B_VE => along(5 + x),
                B_HE => match y {
                    3 => three(1, 0, 0),
                    _ => along(3 - y),
                },
                B_LD => match x + y {
                    6 => three(11, 12, 12),
                    n => along(6 + n),
                },
                B_RD => along(4 + x - y),
                B_VR => match (2 * x).checked_sub(y) {
                    Some(n) if n % 2 == 0 => two(4 + n / 2, 5 + n / 2),
                    Some(n) => along(5 + n / 2),
                    None if y == 1 => along(4),
                    None if x == 0 => along(5 - y),
                    None => along(4),
                },
                B_VL => match (x, y) {
                    (3, 2) => along(10),
                    (3, 3) => along(11),
                    (_, 0 | 2) => two(5 + x + y / 2, 6 + x + y / 2),
                    _ => along(6 + x + y / 2),
                },
                B_HD => match (2 * y).checked_sub(x) {
                    Some(n) if n % 2 == 0 => two(3 - n / 2, 4 - n / 2),
                    Some(n) => along(3 - n / 2),
                    None => along(3 + x - 2 * y),
                },
                _ => match x + 2 * y {
                    n @ (0 | 2 | 4) => two(3 - n / 2, 2 - n / 2),
                    n @ (1 | 3) => along(2 - n / 2),
                    5 => three(1, 0, 0),
                    _ => edge[0],
                },
            };
            data[at + y * stride + x] = value as u8;
        }
    }
}

fn difference(a: u8, b: u8) -> i32 {
    i32::from(a.abs_diff(b))
}

/// Moves the two samples at an edge towards each other.
fn soften(data: &mut [u8], at: usize, step: usize, outer: bool) {
    let value = |n: usize| i32::from(data[n]);
    let (p1, p0) = (value(at - 2 * step), value(at - step));
    let (q0, q1) = (value(at), value(at + step));
    let tilt = if outer { (p1 - q1).clamp(-128, 127) } else { 0 };
    let a = 3 * (q0 - p0) + tilt;
    let a1 = ((a + 4) >> 3).clamp(-16, 15);
    let a2 = ((a + 3) >> 3).clamp(-16, 15);
    data[at - step] = clip(p0 + a2);
    data[at] = clip(q0 - a1);
    if !outer {
        let a3 = (a1 + 1) >> 1;
        data[at - 2 * step] = clip(p1 + a3);
        data[at + step] = clip(q1 - a3);
    }
}

fn smooth_simple(data: &mut [u8], at: usize, step: usize, limit: i32) {
    let apart = 4 * difference(data[at - step], data[at])
        + difference(data[at - 2 * step], data[at + step]);
    if apart <= limit {
        soften(data, at, step, true);
    }
}

fn smooth_edge(data: &mut [u8], at: usize, step: usize, limit: i32, filter: Filter, outer: bool) {
    let apart = 4 * difference(data[at - step], data[at])
        + difference(data[at - 2 * step], data[at + step]);
    if apart > limit {
        return;
    }
    let start = at - 4 * step;
    let calm = (0..7).filter(|&n| n != 3).all(|n| {
        difference(data[start + n * step], data[start + (n + 1) * step]) <= filter.inner_limit
    });
    if !calm {
        return;
    }
    let sharp = difference(data[at - 2 * step], data[at - step]) > filter.edge
        || difference(data[at + step], data[at]) > filter.edge;
    if sharp {
        soften(data, at, step, true);
    } else if !outer {
        soften(data, at, step, false);
    } else {
        let value = |n: usize| i32::from(data[start + n * step]);
        let (p2, p1, p0) = (value(1), value(2), value(3));
        let (q0, q1, q2) = (value(4), value(5), value(6));
        let a = (3 * (q0 - p0) + (p1 - q1).clamp(-128, 127)).clamp(-128, 127);
        let a1 = (27 * a + 63) >> 7;
        let a2 = (18 * a + 63) >> 7;
        let a3 = (9 * a + 63) >> 7;
        for (n, value) in [p2 + a3, p1 + a2, p0 + a1, q0 - a1, q1 - a2, q2 - a3]
            .into_iter()
            .enumerate()
        {
            data[start + (n + 1) * step] = clip(value);
        }
    }
}

fn to_rgba(frame: &Frame, width: usize, height: usize, alpha: Option<&[u8]>) -> Image {
    let [luma, u, v] = &frame.planes;
    let (half_width, half_height) = (width.div_ceil(2), height.div_ceil(2));
    let mut pixels = vec![255; width * height * 4];
    let mut colour = [vec![0u8; width], vec![0u8; width]];
    for (y, row) in pixels.chunks_exact_mut(width * 4).enumerate() {
        // Colour is stored at half the size; each sample leans on its four neighbours.
        let near = y / 2;
        let far = match y % 2 {
            0 => near.saturating_sub(1),
            _ => (near + 1).min(half_height - 1),
        };
        for (plane, out) in [u, v].into_iter().zip(&mut colour) {
            let line = |y: usize| &plane.data[plane.at(0, y)..plane.at(half_width, y)];
            let (near, far) = (line(near), line(far));
            for (x, out) in out.iter_mut().enumerate() {
                let this = x / 2;
                let side = match x % 2 {
                    0 => this.checked_sub(1),
                    _ => Some(this + 1).filter(|&side| side < half_width),
                };
                let at = |line: &[u8], x: usize| u32::from(line[x]);
                *out = match side {
                    None => ((3 * at(near, this) + at(far, this) + 2) >> 2) as u8,
                    Some(side) => {
                        let (a, b) = (at(near, this), at(near, side));
                        let (c, d) = (at(far, this), at(far, side));
                        let across = (a + b + c + d + 8 + 2 * (b + c)) >> 3;
                        ((across + a) >> 1) as u8
                    }
                };
            }
        }
        let line = &luma.data[luma.at(0, y)..];
        for (x, pixel) in row.chunks_exact_mut(4).enumerate() {
            let y = i32::from(line[x]);
            let (u, v) = (i32::from(colour[0][x]), i32::from(colour[1][x]));
            let part = |value: i32, weight: i32| (value * weight) >> 8;
            let y = part(y, 19_077);
            pixel[0] = clip((y + part(v, 26_149) - 14_234) >> 6);
            pixel[1] = clip((y - part(u, 6419) - part(v, 13_320) + 8708) >> 6);
            pixel[2] = clip((y + part(u, 33_050) - 17_685) >> 6);
        }
    }
    if let Some(alpha) = alpha {
        for (pixel, &alpha) in pixels.chunks_exact_mut(4).zip(alpha) {
            pixel[3] = alpha;
        }
    }
    Image::from_rgba(width as u32, height as u32, pixels)
}
