//! Lossless pictures inside WebP files.

use super::{Image, check_size};

type Outcome<T> = std::result::Result<T, &'static str>;

const LOOKUP_BITS: u32 = 8;

/// Where the numbers for nearby pixels point: the row above in the high half, and how far
/// to the left of eight columns further on in the low half.
#[rustfmt::skip]
const NEARBY: [u8; 120] = [
    0x18, 0x07, 0x17, 0x19, 0x28, 0x06, 0x27, 0x29, 0x16, 0x1a, 0x26, 0x2a,
    0x38, 0x05, 0x37, 0x39, 0x15, 0x1b, 0x36, 0x3a, 0x25, 0x2b, 0x48, 0x04,
    0x47, 0x49, 0x14, 0x1c, 0x35, 0x3b, 0x46, 0x4a, 0x24, 0x2c, 0x58, 0x45,
    0x4b, 0x34, 0x3c, 0x03, 0x57, 0x59, 0x13, 0x1d, 0x56, 0x5a, 0x23, 0x2d,
    0x44, 0x4c, 0x55, 0x5b, 0x33, 0x3d, 0x68, 0x02, 0x67, 0x69, 0x12, 0x1e,
    0x66, 0x6a, 0x22, 0x2e, 0x54, 0x5c, 0x43, 0x4d, 0x65, 0x6b, 0x32, 0x3e,
    0x78, 0x01, 0x77, 0x79, 0x53, 0x5d, 0x11, 0x1f, 0x64, 0x6c, 0x42, 0x4e,
    0x76, 0x7a, 0x21, 0x2f, 0x75, 0x7b, 0x31, 0x3f, 0x63, 0x6d, 0x52, 0x5e,
    0x00, 0x74, 0x7c, 0x41, 0x4f, 0x10, 0x20, 0x62, 0x6e, 0x30, 0x73, 0x7d,
    0x51, 0x5f, 0x40, 0x72, 0x7e, 0x61, 0x6f, 0x50, 0x71, 0x7f, 0x60, 0x70,
];

struct Bits<'a> {
    data: &'a [u8],
    at: usize,
    held: u64,
    count: u32,
}

impl Bits<'_> {
    fn fill(&mut self) {
        while self.count <= 56 {
            let byte = self.data.get(self.at).copied().unwrap_or(0);
            self.at += 1;
            self.held |= u64::from(byte) << self.count;
            self.count += 8;
        }
    }

    fn peek(&mut self, count: u32) -> usize {
        if self.count < count {
            self.fill();
        }
        (self.held & ((1 << count) - 1)) as usize
    }

    fn skip(&mut self, count: u32) {
        self.held >>= count;
        self.count -= count;
    }

    fn take(&mut self, count: u32) -> usize {
        let value = self.peek(count);
        self.skip(count);
        value
    }

    fn flag(&mut self) -> bool {
        self.take(1) == 1
    }

    /// Whether more was read than there is.
    fn spent(&self) -> bool {
        self.at > self.data.len() + (self.count / 8) as usize
    }
}

/// A set of codes of different lengths.
#[derive(Default)]
struct Codes {
    /// The only symbol, which then takes no bits.
    only: Option<u16>,
    /// For each run of bits as they arrive, the symbol and its length, or length 0.
    lookup: Vec<(u16, u8)>,
    bits: u32,
    counts: [u16; 16],
    symbols: Vec<u16>,
}

impl Codes {
    fn new(lengths: &[u8]) -> Outcome<Self> {
        let mut counts = [0u16; 16];
        for &length in lengths {
            counts[usize::from(length)] += 1;
        }
        counts[0] = 0;
        let mut starts = [0usize; 17];
        for length in 1..16 {
            starts[length + 1] = starts[length] + usize::from(counts[length]);
        }
        let mut symbols = vec![0; starts[16]];
        let mut next = starts;
        for (symbol, &length) in lengths
            .iter()
            .enumerate()
            .filter(|(_, length)| **length > 0)
        {
            symbols[next[usize::from(length)]] = symbol as u16;
            next[usize::from(length)] += 1;
        }
        if let [only] = symbols[..] {
            return Ok(Self {
                only: Some(only),
                ..Self::default()
            });
        }
        let used: u32 = (1..16)
            .map(|length| u32::from(counts[length]) << (15 - length))
            .sum();
        if used != 1 << 15 {
            return Err("bad codes");
        }
        let longest = (1..16u32).rev().find(|&length| counts[length as usize] > 0);
        let bits = longest.unwrap_or(1).min(LOOKUP_BITS);
        let mut lookup = vec![(0, 0); 1 << bits];
        let (mut code, mut index) = (0usize, 0);
        for length in 1..=bits {
            for _ in 0..counts[length as usize] {
                let reversed = code.reverse_bits() >> (usize::BITS - length);
                for place in (reversed..1 << bits).step_by(1 << length) {
                    lookup[place] = (symbols[index], length as u8);
                }
                code += 1;
                index += 1;
            }
            code <<= 1;
        }
        Ok(Self {
            only: None,
            lookup,
            bits,
            counts,
            symbols,
        })
    }

    fn read(&self, bits: &mut Bits) -> usize {
        if let Some(only) = self.only {
            return usize::from(only);
        }
        let (symbol, length) = self.lookup[bits.peek(self.bits)];
        if length > 0 {
            bits.skip(u32::from(length));
            return usize::from(symbol);
        }
        let mut waiting = bits.peek(15);
        let (mut code, mut first, mut index) = (0usize, 0usize, 0usize);
        for length in 1..16 {
            code |= waiting & 1;
            waiting >>= 1;
            let count = usize::from(self.counts[length]);
            if code < first + count {
                bits.skip(length as u32);
                return usize::from(self.symbols[index + code - first]);
            }
            index += count;
            first = (first + count) << 1;
            code <<= 1;
        }
        0
    }
}

/// The codes for greens and lengths, reds, blues, opacities and distances.
type Group = [Codes; 5];

enum Transform {
    Predict {
        bits: u32,
        modes: Vec<u32>,
    },
    Cross {
        bits: u32,
        factors: Vec<u32>,
    },
    AddGreen,
    Palette {
        bits: u32,
        colors: Vec<u32>,
        width: usize,
    },
}

/// Decodes a lossless picture.
pub(super) fn decode(data: &[u8]) -> Outcome<Image> {
    let [0x2F, body @ ..] = data else {
        return Err("not a picture");
    };
    let mut bits = reader(body);
    let width = bits.take(14) + 1;
    let height = bits.take(14) + 1;
    let transparent = bits.flag();
    if bits.take(3) != 0 {
        return Err("unknown version");
    }
    let colors = decode_body(&mut bits, width, height)?;
    let mut pixels = Vec::with_capacity(colors.len() * 4);
    for color in colors {
        let [a, r, g, b] = color.to_be_bytes();
        pixels.extend([r, g, b, if transparent { a } else { 255 }]);
    }
    Ok(Image::from_rgba(width as u32, height as u32, pixels))
}

/// Decodes a picture without a header that keeps its values in the greens.
pub(super) fn decode_greens(data: &[u8], width: usize, height: usize) -> Outcome<Vec<u8>> {
    let colors = decode_body(&mut reader(data), width, height)?;
    Ok(colors.into_iter().map(|color| (color >> 8) as u8).collect())
}

fn reader(data: &[u8]) -> Bits<'_> {
    Bits {
        data,
        at: 0,
        held: 0,
        count: 0,
    }
}

fn blocks(size: usize, bits: u32) -> usize {
    size.div_ceil(1 << bits)
}

fn decode_body(bits: &mut Bits, width: usize, height: usize) -> Outcome<Vec<u32>> {
    check_size(width, height)?;
    let mut across = width;
    let mut transforms = Vec::new();
    let mut seen = [false; 4];
    while bits.flag() {
        let kind = bits.take(2);
        if std::mem::replace(&mut seen[kind], true) {
            return Err("transformed twice");
        }
        transforms.push(match kind {
            0 | 1 => {
                let size = bits.take(3) as u32 + 2;
                let data = entropy(bits, blocks(across, size), blocks(height, size), false)?;
                match kind {
                    0 => Transform::Predict {
                        bits: size,
                        modes: data,
                    },
                    _ => Transform::Cross {
                        bits: size,
                        factors: data,
                    },
                }
            }
            2 => Transform::AddGreen,
            _ => {
                let count = bits.take(8) + 1;
                let mut colors = entropy(bits, count, 1, false)?;
                for index in 1..count {
                    colors[index] = add(colors[index], colors[index - 1]);
                }
                let size = match count {
                    17.. => 0,
                    5.. => 1,
                    3.. => 2,
                    _ => 3,
                };
                let width = across;
                across = blocks(width, size);
                Transform::Palette {
                    bits: size,
                    colors,
                    width,
                }
            }
        });
    }
    let mut pixels = entropy(bits, across, height, true)?;
    for transform in transforms.into_iter().rev() {
        match transform {
            Transform::Predict { bits, modes } => predict(&mut pixels, across, bits, &modes),
            Transform::Cross { bits, factors } => uncross(&mut pixels, across, bits, &factors),
            Transform::AddGreen => {
                for pixel in &mut pixels {
                    let green = *pixel >> 8 & 0xFF;
                    *pixel = add(*pixel, green << 16 | green);
                }
            }
            Transform::Palette {
                bits,
                colors,
                width,
            } => {
                let mut out = Vec::with_capacity(width * height);
                let (each, mask) = (8 >> bits, (1u32 << (8 >> bits)) - 1);
                for row in pixels.chunks_exact(across) {
                    out.extend((0..width).map(|x| {
                        let packed = row[x >> bits] >> 8 & 0xFF;
                        let index = packed >> ((x & ((1 << bits) - 1)) * each) & mask;
                        colors.get(index as usize).copied().unwrap_or(0)
                    }));
                }
                (pixels, across) = (out, width);
            }
        }
    }
    Ok(pixels)
}

/// Reads pixels as they are stored, before any transform is undone.
fn entropy(bits: &mut Bits, width: usize, height: usize, main: bool) -> Outcome<Vec<u32>> {
    let cache_bits = if bits.flag() { bits.take(4) as u32 } else { 0 };
    if cache_bits > 11 {
        return Err("bad cache");
    }
    let mut cache = vec![0u32; if cache_bits > 0 { 1 << cache_bits } else { 0 }];
    let (mut map, mut map_bits, mut count) = (Vec::new(), 0, 1);
    if main && bits.flag() {
        map_bits = bits.take(3) as u32 + 2;
        map = entropy(
            bits,
            blocks(width, map_bits),
            blocks(height, map_bits),
            false,
        )?;
        for entry in &mut map {
            *entry = *entry >> 8 & 0xFFFF;
            count = count.max(*entry as usize + 1);
        }
    }
    let mut groups: Vec<Group> = Vec::new();
    for _ in 0..count {
        if bits.spent() {
            return Err("cut short");
        }
        groups.push([
            codes(bits, 256 + 24 + cache.len())?,
            codes(bits, 256)?,
            codes(bits, 256)?,
            codes(bits, 256)?,
            codes(bits, 40)?,
        ]);
    }
    let total = width * height;
    let mut pixels: Vec<u32> = Vec::with_capacity(total);
    let map_width = blocks(width, map_bits);
    let hash = |color: u32| (0x1E35_A7BDu32.wrapping_mul(color) >> (32 - cache_bits)) as usize;
    while pixels.len() < total {
        if bits.spent() {
            // What is missing stays empty.
            pixels.resize(total, 0);
            break;
        }
        let (x, y) = (pixels.len() % width, pixels.len() / width);
        let group = match map.is_empty() {
            true => &groups[0],
            false => &groups[map[(y >> map_bits) * map_width + (x >> map_bits)] as usize],
        };
        let symbol = group[0].read(bits);
        match symbol {
            0..256 => {
                let red = group[1].read(bits);
                let blue = group[2].read(bits);
                let alpha = group[3].read(bits);
                pixels.push((alpha << 24 | red << 16 | symbol << 8 | blue) as u32);
            }
            256..280 => {
                let length = extended(bits, symbol - 256);
                let far = group[4].read(bits);
                let distance = match extended(bits, far) {
                    far @ 121.. => far - 120,
                    near => {
                        let place = usize::from(NEARBY[near - 1]);
                        let back = (place >> 4) * width + 8;
                        back.saturating_sub(place & 15).max(1)
                    }
                };
                let Some(start) = pixels.len().checked_sub(distance) else {
                    return Err("reference to nothing");
                };
                for index in start..start + length.min(total - pixels.len()) {
                    let color = pixels[index];
                    if cache_bits > 0 {
                        cache[hash(color)] = color;
                    }
                    pixels.push(color);
                }
                continue;
            }
            _ => match cache.get(symbol - 280) {
                Some(&color) => pixels.push(color),
                None => return Err("bad cache entry"),
            },
        }
        if let (1.., Some(&color)) = (cache_bits, pixels.last()) {
            cache[hash(color)] = color;
        }
    }
    Ok(pixels)
}

/// A number stored as its magnitude and then the rest of it.
fn extended(bits: &mut Bits, symbol: usize) -> usize {
    if symbol < 4 {
        return symbol + 1;
    }
    let extra = (symbol - 2) >> 1;
    let base = (2 + (symbol & 1)) << extra;
    base + bits.take(extra as u32) + 1
}

fn codes(bits: &mut Bits, size: usize) -> Outcome<Codes> {
    const ORDER: [usize; 19] = [
        17, 18, 0, 1, 2, 3, 4, 5, 16, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15,
    ];
    let mut lengths = vec![0u8; size];
    if bits.flag() {
        let two = bits.flag();
        let wide = if bits.flag() { 8 } else { 1 };
        let first = bits.take(wide);
        *lengths.get_mut(first).ok_or("bad codes")? = 1;
        if two {
            let second = bits.take(8);
            *lengths.get_mut(second).ok_or("bad codes")? = 1;
        }
        return Codes::new(&lengths);
    }
    let count = 4 + bits.take(4);
    let mut outer = [0u8; 19];
    for &place in &ORDER[..count] {
        outer[place] = bits.take(3) as u8;
    }
    let outer = Codes::new(&outer)?;
    let mut left = size;
    if bits.flag() {
        let wide = 2 + 2 * bits.take(3) as u32;
        left = 2 + bits.take(wide);
        if left > size {
            return Err("bad codes");
        }
    }
    let (mut symbol, mut previous) = (0, 8u8);
    while symbol < size && left > 0 {
        left -= 1;
        let length = outer.read(bits);
        let (value, repeat) = match length {
            16 => (previous, 3 + bits.take(2)),
            17 => (0, 3 + bits.take(3)),
            18 => (0, 11 + bits.take(7)),
            _ => (length as u8, 1),
        };
        let run = lengths
            .get_mut(symbol..symbol + repeat)
            .ok_or("bad codes")?;
        run.fill(value);
        if (1..16).contains(&length) {
            previous = value;
        }
        symbol += repeat;
    }
    Codes::new(&lengths)
}

/// Adds two colours channel by channel.
fn add(a: u32, b: u32) -> u32 {
    let even = (a & 0xFF00_FF00).wrapping_add(b & 0xFF00_FF00);
    let odd = (a & 0x00FF_00FF).wrapping_add(b & 0x00FF_00FF);
    even & 0xFF00_FF00 | odd & 0x00FF_00FF
}

fn average(a: u32, b: u32) -> u32 {
    ((a ^ b) & 0xFEFE_FEFE).wrapping_shr(1) + (a & b)
}

fn channels(color: u32) -> [i32; 4] {
    color.to_be_bytes().map(i32::from)
}

fn combine(value: impl Fn(usize) -> i32) -> u32 {
    u32::from_be_bytes(std::array::from_fn(|index| {
        value(index).clamp(0, 255) as u8
    }))
}

fn predict(pixels: &mut [u32], width: usize, bits: u32, modes: &[u32]) {
    const BLACK: u32 = 0xFF00_0000;
    let blocks_across = blocks(width, bits);
    for at in 0..pixels.len() {
        let (x, y) = (at % width, at / width);
        let guess = if y == 0 {
            if x == 0 { BLACK } else { pixels[at - 1] }
        } else if x == 0 {
            pixels[at - width]
        } else {
            let mode = modes[(y >> bits) * blocks_across + (x >> bits)] >> 8 & 15;
            let (left, above) = (pixels[at - 1], pixels[at - width]);
            let (corner, right) = (pixels[at - width - 1], pixels[at - width + 1]);
            match mode {
                1 => left,
                2 => above,
                3 => right,
                4 => corner,
                5 => average(average(left, right), above),
                6 => average(left, corner),
                7 => average(left, above),
                8 => average(corner, above),
                9 => average(above, right),
                10 => average(average(left, corner), average(above, right)),
                11 => {
                    let (l, a, c) = (channels(left), channels(above), channels(corner));
                    let apart = |other: [i32; 4]| -> i32 {
                        (0..4).map(|index| (other[index] - c[index]).abs()).sum()
                    };
                    if apart(a) < apart(l) { left } else { above }
                }
                12 => {
                    let (l, a, c) = (channels(left), channels(above), channels(corner));
                    combine(|index| l[index] + a[index] - c[index])
                }
                13 => {
                    let (m, c) = (channels(average(left, above)), channels(corner));
                    combine(|index| m[index] + (m[index] - c[index]) / 2)
                }
                _ => BLACK,
            }
        };
        pixels[at] = add(pixels[at], guess);
    }
}

fn uncross(pixels: &mut [u32], width: usize, bits: u32, factors: &[u32]) {
    let blocks_across = blocks(width, bits);
    let part = |factor: u32, value: u32| (i32::from(factor as i8) * i32::from(value as i8)) >> 5;
    for (at, pixel) in pixels.iter_mut().enumerate() {
        let (x, y) = (at % width, at / width);
        let factor = factors[(y >> bits) * blocks_across + (x >> bits)];
        let green = *pixel >> 8 & 0xFF;
        let red = (*pixel >> 16).wrapping_add(part(factor, green) as u32) & 0xFF;
        let blue = pixel
            .wrapping_add(part(factor >> 8, green) as u32)
            .wrapping_add(part(factor >> 16, red) as u32)
            & 0xFF;
        *pixel = *pixel & 0xFF00_FF00 | red << 16 | blue;
    }
}
