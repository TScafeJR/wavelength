//! JPEG: baseline and progressive, with the arithmetic browsers use, so pixels agree exactly.

use super::{Image, Orientation, check_size};

type Outcome<T> = std::result::Result<T, &'static str>;

const ZIGZAG: [u8; 64] = [
    0, 1, 8, 16, 9, 2, 3, 10, 17, 24, 32, 25, 18, 11, 4, 5, 12, 19, 26, 33, 40, 48, 41, 34, 27, 20,
    13, 6, 7, 14, 21, 28, 35, 42, 49, 56, 57, 50, 43, 36, 29, 22, 15, 23, 30, 37, 44, 51, 58, 59,
    52, 45, 38, 31, 39, 46, 53, 60, 61, 54, 47, 55, 62, 63,
];

/// More scans than any encoder makes; decoding each costs time.
const MAX_SCANS: usize = 256;
const LOOKUP_BITS: u32 = 9;

#[derive(Clone)]
struct Huffman {
    /// For each prefix of [`LOOKUP_BITS`] bits, the symbol and its length, or length 0.
    lookup: Vec<(u8, u8)>,
    values: Vec<u8>,
    /// For each length, one more than the last code, shifted to 16 bits.
    limits: [u32; 18],
    /// For each length, what turns a code into an index of `values`.
    offsets: [i32; 17],
}

impl Huffman {
    fn new(counts: &[u8], values: &[u8]) -> Option<Self> {
        let mut lookup = vec![(0, 0); 1 << LOOKUP_BITS];
        let mut limits = [0; 18];
        let mut offsets = [0; 17];
        let (mut code, mut index) = (0u32, 0usize);
        for length in 1..=16usize {
            offsets[length] = index as i32 - code as i32;
            for _ in 0..counts[length - 1] {
                if code >= 1 << length {
                    return None;
                }
                if length as u32 <= LOOKUP_BITS {
                    let shift = LOOKUP_BITS - length as u32;
                    let start = (code << shift) as usize;
                    lookup[start..start + (1 << shift)].fill((values[index], length as u8));
                }
                code += 1;
                index += 1;
            }
            limits[length] = code << (16 - length);
            code <<= 1;
        }
        limits[17] = u32::MAX;
        Some(Self {
            lookup,
            values: values.to_vec(),
            limits,
            offsets,
        })
    }
}

struct Component {
    id: u8,
    horizontal: usize,
    vertical: usize,
    table: usize,
    quantization: Option<[u16; 64]>,
    /// The size in samples, without padding.
    width: usize,
    height: usize,
    /// The size in blocks, with padding to whole units.
    columns: usize,
    rows: usize,
    coefficients: Vec<i16>,
    previous: i32,
}

struct Bits<'a> {
    data: &'a [u8],
    at: usize,
    held: u64,
    count: u32,
    /// How many bits were made up after the data ended.
    invented: u32,
}

impl Bits<'_> {
    fn fill(&mut self) {
        while self.count <= 48 {
            let byte = match (self.data.get(self.at), self.data.get(self.at + 1)) {
                (Some(0xFF), Some(0)) => {
                    self.at += 2;
                    0xFF
                }
                (Some(0xFF), _) | (None, _) => {
                    self.invented += 8;
                    0
                }
                (Some(&byte), _) => {
                    self.at += 1;
                    byte
                }
            };
            self.held = self.held << 8 | u64::from(byte);
            self.count += 8;
        }
    }

    fn peek(&mut self, count: u32) -> u32 {
        if self.count < count {
            self.fill();
        }
        (self.held >> (self.count - count)) as u32 & ((1 << count) - 1)
    }

    fn take(&mut self, count: u32) -> u32 {
        if count == 0 {
            return 0;
        }
        let value = self.peek(count);
        self.count -= count;
        value
    }

    /// Whether everything there was has been read.
    fn spent(&self) -> bool {
        self.invented > self.count
    }

    fn symbol(&mut self, table: &Huffman) -> Outcome<u8> {
        let (symbol, length) = table.lookup[self.peek(LOOKUP_BITS) as usize];
        if length > 0 {
            self.count -= u32::from(length);
            return Ok(symbol);
        }
        let code = self.peek(16);
        let length = (LOOKUP_BITS as usize + 1..=17)
            .find(|&length| code < table.limits[length])
            .unwrap_or(17);
        if length == 17 {
            return Err("bad code");
        }
        self.count -= length as u32;
        let index = (code >> (16 - length)) as i32 + table.offsets[length];
        table.values.get(index as usize).copied().ok_or("bad code")
    }

    /// Reads a number that takes `size` bits, small negatives coming first.
    fn number(&mut self, size: u32) -> i32 {
        let value = self.take(size) as i32;
        if size > 0 && value < 1 << (size - 1) {
            value - (1 << size) + 1
        } else {
            value
        }
    }

    /// Moves past a restart marker. Returns whether there was one.
    fn restart(&mut self) -> bool {
        (self.held, self.count, self.invented) = (0, 0, 0);
        while let Some(found) = self.data.get(self.at..).and_then(|rest| {
            let next = rest
                .windows(2)
                .position(|pair| pair[0] == 0xFF && pair[1] != 0);
            next.map(|at| (at, rest[at + 1]))
        }) {
            match found.1 {
                0xD0..=0xD7 => {
                    self.at += found.0 + 2;
                    return true;
                }
                0xFF => self.at += found.0 + 1,
                _ => return false,
            }
        }
        false
    }
}

#[derive(Default)]
struct Decoder {
    width: usize,
    height: usize,
    progressive: bool,
    components: Vec<Component>,
    quantization: [Option<[u16; 64]>; 4],
    dc: [Option<Huffman>; 4],
    ac: [Option<Huffman>; 4],
    restart: usize,
    adobe: Option<u8>,
    jfif: bool,
    orientation: Orientation,
}

/// What one scan adds to the coefficients.
struct Scan {
    parts: Vec<(usize, usize, usize)>,
    start: usize,
    end: usize,
    high: u32,
    low: u32,
}

fn word(data: &[u8], at: usize) -> Outcome<usize> {
    let bytes = data.get(at..at + 2).ok_or("cut short")?;
    Ok(usize::from(bytes[0]) << 8 | usize::from(bytes[1]))
}

/// Decodes a JPEG file. One that breaks off yields as much as there is.
pub(super) fn decode(data: &[u8]) -> Outcome<Image> {
    let mut decoder = Decoder::default();
    let (mut at, mut scans) = (2, 0);
    let mut trouble = None;
    while let Some(&byte) = data.get(at) {
        // Anything between markers is skipped.
        let Some(&marker) = data.get(at + 1) else {
            break;
        };
        if byte != 0xFF || marker == 0 || marker == 0xFF {
            at += 1;
            continue;
        }
        at += 2;
        if marker == 0xD9 {
            break;
        }
        if matches!(marker, 0x01 | 0xD0..=0xD8) {
            continue;
        }
        let segment = word(data, at)
            .ok()
            .filter(|&length| length >= 2)
            .and_then(|length| data.get(at + 2..at + length));
        let Some(segment) = segment else {
            trouble = Some("cut short");
            break;
        };
        at += segment.len() + 2;
        let outcome = if marker == 0xDA {
            scans += 1;
            if scans > MAX_SCANS {
                break;
            }
            decoder.scan(segment, data, &mut at)
        } else {
            decoder.segment(marker, segment)
        };
        if let Err(error) = outcome {
            trouble = Some(error);
            break;
        }
    }
    if scans == 0 || decoder.components.is_empty() {
        return Err(trouble.unwrap_or("no picture"));
    }
    Ok(decoder.finish())
}

impl Decoder {
    fn segment(&mut self, marker: u8, data: &[u8]) -> Outcome<()> {
        match marker {
            0xC0..=0xC2 => self.frame(data, marker == 0xC2),
            0xC4 => self.huffman(data),
            0xDB => self.quantizers(data),
            0xDD => {
                self.restart = word(data, 0)?;
                Ok(())
            }
            0xE0 => {
                self.jfif |= data.starts_with(b"JFIF\0");
                Ok(())
            }
            0xE1 => {
                if let Some(exif) = data.strip_prefix(b"Exif\0\0") {
                    self.orientation = Orientation::from_exif(exif);
                }
                Ok(())
            }
            0xEE => {
                if data.starts_with(b"Adobe") {
                    self.adobe = data.get(11).copied();
                }
                Ok(())
            }
            0xC3 | 0xC5..=0xC7 | 0xC9..=0xCB | 0xCD..=0xCF => Err("unsupported kind"),
            _ => Ok(()),
        }
    }

    fn frame(&mut self, data: &[u8], progressive: bool) -> Outcome<()> {
        if !self.components.is_empty() {
            return Err("more than one frame");
        }
        let [precision, _, _, _, _, count, ..] = *data else {
            return Err("cut short");
        };
        if precision != 8 {
            return Err("unsupported precision");
        }
        self.progressive = progressive;
        self.height = word(data, 1)?;
        self.width = word(data, 3)?;
        check_size(self.width, self.height)?;
        if !matches!(count, 1 | 3 | 4) {
            return Err("unsupported colours");
        }
        let specs = data.get(6..6 + usize::from(count) * 3).ok_or("cut short")?;
        let sampling = |spec: &[u8]| (usize::from(spec[1] >> 4), usize::from(spec[1] & 15));
        let sizes = specs.chunks_exact(3).map(sampling);
        if sizes
            .clone()
            .any(|(h, v)| !(1..=4).contains(&h) || !(1..=4).contains(&v))
        {
            return Err("bad sampling");
        }
        let (most_h, most_v) = sizes.fold((1, 1), |most, size| {
            (most.0.max(size.0), most.1.max(size.1))
        });
        let units_across = self.width.div_ceil(8 * most_h);
        let units_down = self.height.div_ceil(8 * most_v);
        for spec in specs.chunks_exact(3) {
            let (horizontal, vertical) = sampling(spec);
            let (columns, rows) = (units_across * horizontal, units_down * vertical);
            self.components.push(Component {
                id: spec[0],
                horizontal,
                vertical,
                table: usize::from(spec[2] & 3),
                quantization: None,
                width: (self.width * horizontal).div_ceil(most_h),
                height: (self.height * vertical).div_ceil(most_v),
                columns,
                rows,
                coefficients: vec![0; columns * rows * 64],
                previous: 0,
            });
        }
        Ok(())
    }

    fn huffman(&mut self, mut data: &[u8]) -> Outcome<()> {
        while let [kind, rest @ ..] = data {
            let counts = rest.get(..16).ok_or("cut short")?;
            let total = counts
                .iter()
                .map(|&count| usize::from(count))
                .sum::<usize>();
            let values = rest.get(16..16 + total).ok_or("cut short")?;
            let table = Huffman::new(counts, values).ok_or("bad table")?;
            let tables = if kind & 0x10 == 0 {
                &mut self.dc
            } else {
                &mut self.ac
            };
            tables[usize::from(kind & 3)] = Some(table);
            data = &rest[16 + total..];
        }
        Ok(())
    }

    fn quantizers(&mut self, mut data: &[u8]) -> Outcome<()> {
        while let [kind, rest @ ..] = data {
            let wide = kind >> 4 != 0;
            let length = if wide { 128 } else { 64 };
            let values = rest.get(..length).ok_or("cut short")?;
            let mut table = [0; 64];
            for (index, &place) in ZIGZAG.iter().enumerate() {
                table[usize::from(place)] = match wide {
                    true => word(values, index * 2)? as u16,
                    false => u16::from(values[index]),
                };
            }
            self.quantization[usize::from(kind & 3)] = Some(table);
            data = &rest[length..];
        }
        Ok(())
    }

    fn scan(&mut self, header: &[u8], data: &[u8], at: &mut usize) -> Outcome<()> {
        if self.components.is_empty() {
            return Err("no frame");
        }
        let count = usize::from(*header.first().ok_or("cut short")?);
        let [start, end, shifts] = *header
            .get(1 + count * 2..4 + count * 2)
            .ok_or("cut short")?
        else {
            return Err("cut short");
        };
        let mut scan = Scan {
            parts: Vec::new(),
            start: usize::from(start),
            end: usize::from(end),
            high: u32::from(shifts >> 4),
            low: u32::from(shifts & 15),
        };
        for spec in header[1..1 + count * 2].chunks_exact(2) {
            let index = self.components.iter().position(|part| part.id == spec[0]);
            let index = index.ok_or("unknown component")?;
            if scan.parts.iter().any(|part| part.0 == index) {
                return Err("component given twice");
            }
            let (dc, ac) = (usize::from(spec[1] >> 4 & 3), usize::from(spec[1] & 3));
            scan.parts.push((index, dc, ac));
            let part = &mut self.components[index];
            part.previous = 0;
            if part.quantization.is_none() {
                part.quantization = self.quantization[part.table];
            }
        }
        if !self.progressive {
            (scan.start, scan.end, scan.high, scan.low) = (0, 63, 0, 0);
        }
        let sound = scan.start <= scan.end
            && scan.end < 64
            && scan.low <= 13
            && scan.high <= 13
            && !scan.parts.is_empty()
            // Frequencies other than the lowest come one component at a time.
            && (!self.progressive || scan.start > 0 && count == 1 || scan.start == 0 && scan.end == 0);
        if !sound {
            return Err("bad scan");
        }
        for &(_, dc, ac) in &scan.parts {
            let needs_dc = scan.start == 0 && scan.high == 0;
            if needs_dc && self.dc[dc].is_none() || scan.end > 0 && self.ac[ac].is_none() {
                return Err("missing table");
            }
        }
        let mut bits = Bits {
            data,
            at: *at,
            held: 0,
            count: 0,
            invented: 0,
        };
        let outcome = self.blocks(&scan, &mut bits);
        *at = bits.at;
        outcome
    }

    fn blocks(&mut self, scan: &Scan, bits: &mut Bits) -> Outcome<()> {
        let first = &self.components[scan.parts[0].0];
        let single = scan.parts.len() == 1;
        let (across, down) = match single {
            true => (first.width.div_ceil(8), first.height.div_ceil(8)),
            false => (
                first.columns / first.horizontal,
                first.rows / first.vertical,
            ),
        };
        let mut run = 0;
        for unit in 0..across * down {
            if self.restart > 0 && unit > 0 && unit % self.restart == 0 {
                if !bits.restart() {
                    return Ok(());
                }
                run = 0;
                for part in &mut self.components {
                    part.previous = 0;
                }
            }
            let (x, y) = (unit % across, unit / across);
            for &(index, dc, ac) in &scan.parts {
                let part = &mut self.components[index];
                let (wide, tall) = match single {
                    true => (1, 1),
                    false => (part.horizontal, part.vertical),
                };
                for v in 0..tall {
                    for h in 0..wide {
                        let place = (y * tall + v) * part.columns + x * wide + h;
                        let Some(block) = part.coefficients.get_mut(place * 64..place * 64 + 64)
                        else {
                            return Err("too many blocks");
                        };
                        if bits.spent() && run == 0 {
                            return Ok(());
                        }
                        let tables = (self.dc[dc].as_ref(), self.ac[ac].as_ref());
                        let previous = &mut part.previous;
                        if self.progressive {
                            progress(scan, bits, tables, previous, &mut run, block)?;
                        } else {
                            let (Some(dc), Some(ac)) = tables else {
                                return Err("missing table");
                            };
                            let size = u32::from(bits.symbol(dc)?.min(16));
                            *previous = previous.wrapping_add(bits.number(size));
                            block[0] = *previous as i16;
                            let mut k = 1;
                            while k < 64 {
                                let symbol = bits.symbol(ac)?;
                                let (skip, size) = (usize::from(symbol >> 4), symbol & 15);
                                if size == 0 {
                                    if skip != 15 {
                                        break;
                                    }
                                    k += 16;
                                    continue;
                                }
                                k += skip;
                                let value = bits.number(u32::from(size));
                                let Some(&place) = ZIGZAG.get(k) else { break };
                                block[usize::from(place)] = value as i16;
                                k += 1;
                            }
                        }
                    }
                }
            }
        }
        Ok(())
    }

    fn finish(self) -> Image {
        let (width, height) = (self.width, self.height);
        let planes: Vec<Vec<u8>> = self
            .components
            .iter()
            .map(|part| full_size(part, &samples(part), &self))
            .collect();
        let ids: Vec<u8> = self.components.iter().map(|part| part.id).collect();
        let coded = match (self.components.len(), self.adobe) {
            (3, Some(transform)) => transform != 0,
            (3, None) => self.jfif || ids != *b"RGB",
            (4, Some(transform)) => transform == 2,
            _ => false,
        };
        let mut pixels = Vec::with_capacity(width * height * 4);
        for index in 0..width * height {
            let at = |plane: usize| planes[plane][index];
            let [r, g, b] = match planes.len() {
                1 => [at(0); 3],
                _ if coded => rgb(at(0), at(1), at(2)),
                _ => [at(0), at(1), at(2)],
            };
            if planes.len() == 4 {
                let k = u32::from(at(3));
                // Adobe programs store how much ink is left out.
                let ink = |value: u8| match (self.adobe.is_some(), coded) {
                    (true, false) => value,
                    (true, true) => 255 - value,
                    (false, _) => 255 - value,
                };
                let k = if self.adobe.is_some() { k } else { 255 - k };
                let mix = |value: u8| ((u32::from(ink(value)) * k + 127) / 255) as u8;
                pixels.extend([mix(r), mix(g), mix(b), 255]);
            } else {
                pixels.extend([r, g, b, 255]);
            }
        }
        let image = Image::from_rgba(width as u32, height as u32, pixels);
        self.orientation.apply(image)
    }
}

/// Reads one block of one scan of a progressive picture.
fn progress(
    scan: &Scan,
    bits: &mut Bits,
    (dc, ac): (Option<&Huffman>, Option<&Huffman>),
    previous: &mut i32,
    run: &mut u32,
    block: &mut [i16],
) -> Outcome<()> {
    if scan.start == 0 {
        if scan.high > 0 {
            block[0] |= (bits.take(1) << scan.low) as i16;
            return Ok(());
        }
        let size = u32::from(bits.symbol(dc.ok_or("missing table")?)?.min(16));
        *previous = previous.wrapping_add(bits.number(size));
        block[0] = (*previous << scan.low) as i16;
        return Ok(());
    }
    let table = ac.ok_or("missing table")?;
    if scan.high == 0 {
        if *run > 0 {
            *run -= 1;
            return Ok(());
        }
        let mut k = scan.start;
        while k <= scan.end {
            let symbol = bits.symbol(table)?;
            let (skip, size) = (u32::from(symbol >> 4), u32::from(symbol & 15));
            if size > 0 {
                k += skip as usize;
                let value = bits.number(size) << scan.low;
                let Some(&place) = ZIGZAG.get(k) else { break };
                block[usize::from(place)] = value as i16;
                k += 1;
            } else if skip == 15 {
                k += 16;
            } else {
                *run = (1 << skip) - 1 + bits.take(skip);
                break;
            }
        }
        return Ok(());
    }
    let one = 1i16 << scan.low;
    let mut k = scan.start;
    let sharpen = |value: &mut i16, bits: &mut Bits| {
        if bits.take(1) == 1 && *value & one == 0 {
            *value = value.wrapping_add(if *value >= 0 { one } else { -one });
        }
    };
    if *run == 0 {
        while k <= scan.end {
            let symbol = bits.symbol(table)?;
            let (mut skip, size) = (u32::from(symbol >> 4), symbol & 15);
            let mut fresh = 0;
            if size > 0 {
                fresh = if bits.take(1) == 1 { one } else { -one };
            } else if skip < 15 {
                *run = (1 << skip) + bits.take(skip);
                break;
            }
            while k <= scan.end {
                let value = &mut block[usize::from(ZIGZAG[k])];
                if *value != 0 {
                    sharpen(value, bits);
                } else if skip == 0 {
                    if fresh != 0 {
                        *value = fresh;
                    }
                    k += 1;
                    break;
                } else {
                    skip -= 1;
                }
                k += 1;
            }
        }
    }
    if *run > 0 {
        while k <= scan.end {
            let value = &mut block[usize::from(ZIGZAG[k])];
            if *value != 0 {
                sharpen(value, bits);
            }
            k += 1;
        }
        *run -= 1;
    }
    Ok(())
}

/// The samples of a component, with padding.
fn samples(part: &Component) -> Vec<u8> {
    let stride = part.columns * 8;
    let mut out = vec![0; stride * part.rows * 8];
    let table = part.quantization.unwrap_or([1; 64]);
    for (index, block) in part.coefficients.chunks_exact(64).enumerate() {
        let corner = (index / part.columns) * 8 * stride + (index % part.columns) * 8;
        inverse(block, &table, &mut out[corner..], stride);
    }
    out
}

/// The inverse cosine transform, as the reference library computes it in whole numbers.
fn inverse(block: &[i16], table: &[u16; 64], out: &mut [u8], stride: usize) {
    const BITS: u32 = 13;
    const EXTRA: u32 = 2;
    let mut work = [0i32; 64];
    let pass = |input: [i32; 8], shift: u32| -> [i32; 8] {
        let mul = |a: i32, b: i32| a.wrapping_mul(b);
        let add = |a: i32, b: i32| a.wrapping_add(b);
        let sub = |a: i32, b: i32| a.wrapping_sub(b);
        let z1 = mul(add(input[2], input[6]), 4433);
        let even2 = add(z1, mul(input[6], -15_137));
        let even3 = add(z1, mul(input[2], 6270));
        let even0 = add(input[0], input[4]).wrapping_shl(BITS);
        let even1 = sub(input[0], input[4]).wrapping_shl(BITS);
        let (t10, t13) = (add(even0, even3), sub(even0, even3));
        let (t11, t12) = (add(even1, even2), sub(even1, even2));
        let (o0, o1, o2, o3) = (input[7], input[5], input[3], input[1]);
        let (z1, z2) = (add(o0, o3), add(o1, o2));
        let (z3, z4) = (add(o0, o2), add(o1, o3));
        let z5 = mul(add(z3, z4), 9633);
        let (z1, z2) = (mul(z1, -7373), mul(z2, -20_995));
        let z3 = add(mul(z3, -16_069), z5);
        let z4 = add(mul(z4, -3196), z5);
        let o0 = add(add(mul(o0, 2446), z1), z3);
        let o1 = add(add(mul(o1, 16_819), z2), z4);
        let o2 = add(add(mul(o2, 25_172), z2), z3);
        let o3 = add(add(mul(o3, 12_299), z1), z4);
        let round = |value: i32| add(value, 1 << (shift - 1)) >> shift;
        [
            round(add(t10, o3)),
            round(add(t11, o2)),
            round(add(t12, o1)),
            round(add(t13, o0)),
            round(sub(t13, o0)),
            round(sub(t12, o1)),
            round(sub(t11, o2)),
            round(sub(t10, o3)),
        ]
    };
    for x in 0..8 {
        let input =
            std::array::from_fn(|y| i32::from(block[y * 8 + x]) * i32::from(table[y * 8 + x]));
        for (y, value) in pass(input, BITS - EXTRA).into_iter().enumerate() {
            work[y * 8 + x] = value;
        }
    }
    for y in 0..8 {
        let input = std::array::from_fn(|x| work[y * 8 + x]);
        for (x, value) in pass(input, BITS + EXTRA + 3).into_iter().enumerate() {
            // Out of range values wrap, then saturate, as in the reference library.
            let wrapped = (value.wrapping_add(128) & 1023) as u16;
            out[y * stride + x] = match wrapped {
                0..256 => wrapped as u8,
                256..640 => 255,
                _ => 0,
            };
        }
    }
}

/// Brings a component to the size of the picture.
fn full_size(part: &Component, samples: &[u8], decoder: &Decoder) -> Vec<u8> {
    let (width, height) = (decoder.width, decoder.height);
    let stride = part.columns * 8;
    let most =
        |size: fn(&Component) -> usize| decoder.components.iter().map(size).max().unwrap_or(1);
    let most_h = most(|part| part.horizontal);
    let most_v = most(|part| part.vertical);
    let row = |y: usize| &samples[y * stride..y * stride + part.width];
    let (h, v) = (part.horizontal, part.vertical);
    let twice_across = h * 2 == most_h;
    let twice_down = v * 2 == most_v;
    let smooth = part.width > 2;
    let mut out = vec![0; width * height];
    let mut wide = vec![0u8; part.width * 2];
    for (y, target) in out.chunks_exact_mut(width).enumerate() {
        if h == most_h && v == most_v {
            target.copy_from_slice(&row(y)[..width]);
        } else if twice_across && v == most_v && smooth {
            spread(row(y), &mut wide);
            target.copy_from_slice(&wide[..width]);
        } else if twice_down && (h == most_h || twice_across && smooth) {
            let near = row(y / 2);
            let far = row(match y % 2 {
                0 => (y / 2).saturating_sub(1),
                _ => (y / 2 + 1).min(part.height - 1),
            });
            let sum = |x: usize| i32::from(near[x]) * 3 + i32::from(far[x]);
            if h == most_h {
                let bias = if y % 2 == 0 { 1 } else { 2 };
                for (x, pixel) in target.iter_mut().enumerate() {
                    *pixel = ((sum(x) + bias) >> 2) as u8;
                }
            } else {
                let last = part.width - 1;
                for (x, pixel) in target.iter_mut().enumerate() {
                    let this = sum(x / 2);
                    let (side, bias) = match x % 2 {
                        0 => ((x / 2).checked_sub(1), 8),
                        _ => (Some(x / 2 + 1).filter(|&x| x <= last), 7),
                    };
                    *pixel = match side {
                        Some(side) => (this * 3 + sum(side) + bias) >> 4,
                        None => (this * 4 + bias) >> 4,
                    } as u8;
                }
            }
        } else {
            let source = row((y * v / most_v).min(part.height - 1));
            for (x, pixel) in target.iter_mut().enumerate() {
                *pixel = source[(x * h / most_h).min(part.width - 1)];
            }
        }
    }
    out
}

/// Doubles a row of samples, each new one leaning towards its nearest neighbour.
fn spread(row: &[u8], out: &mut [u8]) {
    let last = row.len() - 1;
    for (x, &sample) in row.iter().enumerate() {
        let weight = u32::from(sample) * 3;
        out[2 * x] = match x {
            0 => sample,
            _ => ((weight + u32::from(row[x - 1]) + 1) >> 2) as u8,
        };
        out[2 * x + 1] = match x {
            _ if x == last => sample,
            _ => ((weight + u32::from(row[x + 1]) + 2) >> 2) as u8,
        };
    }
}

fn rgb(y: u8, cb: u8, cr: u8) -> [u8; 3] {
    const HALF: i32 = 1 << 15;
    let (y, cb, cr) = (i32::from(y), i32::from(cb) - 128, i32::from(cr) - 128);
    let clamp = |value: i32| value.clamp(0, 255) as u8;
    [
        clamp(y + ((91_881 * cr + HALF) >> 16)),
        clamp(y + ((-22_554 * cb - 46_802 * cr + HALF) >> 16)),
        clamp(y + ((116_130 * cb + HALF) >> 16)),
    ]
}
