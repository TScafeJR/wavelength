//! Unpacks WOFF2 web fonts into plain TrueType (sfnt) data.
//!
//! A WOFF2 file is a table directory followed by one Brotli stream holding
//! every table. The `glyf`, `loca` and `hmtx` tables are usually stored in a
//! denser transformed form, which is rebuilt here into the standard layout.
//! Font collections are not supported.

use crate::brotli;

/// Largest total table size that will be decompressed.
const MAX_SIZE: usize = 1 << 27;

/// Tags a directory entry can name with a single index.
const KNOWN_TAGS: [&[u8; 4]; 63] = [
    b"cmap", b"head", b"hhea", b"hmtx", b"maxp", b"name", b"OS/2", b"post", b"cvt ", b"fpgm",
    b"glyf", b"loca", b"prep", b"CFF ", b"VORG", b"EBDT", b"EBLC", b"gasp", b"hdmx", b"kern",
    b"LTSH", b"PCLT", b"VDMX", b"vhea", b"vmtx", b"BASE", b"GDEF", b"GPOS", b"GSUB", b"EBSC",
    b"JSTF", b"MATH", b"CBDT", b"CBLC", b"COLR", b"CPAL", b"SVG ", b"sbix", b"acnt", b"avar",
    b"bdat", b"bloc", b"bsln", b"cvar", b"fdsc", b"feat", b"fmtx", b"fvar", b"gvar", b"hsty",
    b"just", b"lcar", b"mort", b"morx", b"opbd", b"prop", b"trak", b"Zapf", b"Silf", b"Glat",
    b"Gloc", b"Feat", b"Sill",
];

type Tag = [u8; 4];

/// Whether `bytes` starts with the WOFF2 signature.
pub fn is_woff2(bytes: &[u8]) -> bool {
    bytes.starts_with(b"wOF2")
}

/// Converts a WOFF2 file into the equivalent sfnt font file.
///
/// Returns `None` if the data is malformed or holds a font collection.
pub fn decode(bytes: &[u8]) -> Option<Vec<u8>> {
    let mut file = Reader::new(bytes);
    if file.bytes(4)? != b"wOF2" {
        return None;
    }
    let flavor = file.u32()?;
    if flavor == u32::from_be_bytes(*b"ttcf") {
        return None;
    }
    file.u32()?;
    let table_count = usize::from(file.u16()?);
    file.bytes(6)?;
    let compressed_size = file.u32()? as usize;
    file.bytes(24)?;

    let mut entries = Vec::with_capacity(table_count);
    let mut total = 0usize;
    for _ in 0..table_count {
        let flags = file.u8()?;
        let tag = match KNOWN_TAGS.get(usize::from(flags & 0x3f)) {
            Some(tag) => **tag,
            None => file.bytes(4)?.try_into().ok()?,
        };
        let version = flags >> 6;
        let transformed = match (&tag, version) {
            (b"glyf" | b"loca", 0) | (b"hmtx", 1) => true,
            (b"glyf" | b"loca", 3) | (_, 0) => false,
            _ => return None,
        };
        let original = file.base128()? as usize;
        let stored = if transformed {
            file.base128()? as usize
        } else {
            original
        };
        if entries.iter().any(|entry: &Entry| entry.tag == tag) {
            return None;
        }
        total = total
            .checked_add(stored)
            .filter(|&total| total <= MAX_SIZE)?;
        entries.push(Entry {
            tag,
            transformed,
            stored,
        });
    }
    if entries.is_empty() {
        return None;
    }

    let stream = brotli::decompress_with_limit(file.bytes(compressed_size)?, total)?;
    if stream.len() != total {
        return None;
    }
    let mut stream = Reader::new(&stream);
    let mut tables: Vec<(Tag, Vec<u8>)> = Vec::with_capacity(entries.len());
    let mut glyphs = None;
    let mut packed_loca = false;
    let mut packed_hmtx = None;
    for entry in &entries {
        let data = stream.bytes(entry.stored)?;
        let table = match (&entry.tag, entry.transformed) {
            (b"glyf", true) => {
                let rebuilt = rebuild_glyf(data)?;
                let glyf = rebuilt.glyf.clone();
                glyphs = Some(rebuilt);
                glyf
            }
            (b"loca", true) => {
                packed_loca = true;
                if !data.is_empty() {
                    return None;
                }
                Vec::new()
            }
            (b"hmtx", true) => {
                packed_hmtx = Some(data);
                Vec::new()
            }
            _ => data.to_vec(),
        };
        tables.push((entry.tag, table));
    }

    if packed_loca != glyphs.is_some() {
        return None;
    }
    if let Some(glyphs) = &glyphs {
        *find_mut(&mut tables, b"loca")? = glyphs.loca.clone();
        let format = find_mut(&mut tables, b"head")?.get_mut(50..52)?;
        format.copy_from_slice(&u16::from(glyphs.long).to_be_bytes());
    }
    if let Some(data) = packed_hmtx {
        let glyph_count = usize::from(Reader::new(find(&tables, b"maxp")?.get(4..)?).u16()?);
        let metric_count = usize::from(Reader::new(find(&tables, b"hhea")?.get(34..)?).u16()?);
        let left_edges = match &glyphs {
            Some(glyphs) => glyphs.left_edges.clone(),
            None => plain_left_edges(&tables, glyph_count)?,
        };
        *find_mut(&mut tables, b"hmtx")? =
            rebuild_hmtx(data, glyph_count, metric_count, &left_edges)?;
    }
    build_sfnt(flavor, tables)
}

/// One table directory entry.
struct Entry {
    tag: Tag,
    transformed: bool,
    /// Length of the table inside the decompressed stream.
    stored: usize,
}

fn find<'t>(tables: &'t [(Tag, Vec<u8>)], tag: &Tag) -> Option<&'t [u8]> {
    tables
        .iter()
        .find(|(name, _)| name == tag)
        .map(|(_, data)| data.as_slice())
}

fn find_mut<'t>(tables: &'t mut [(Tag, Vec<u8>)], tag: &Tag) -> Option<&'t mut Vec<u8>> {
    tables
        .iter_mut()
        .find(|(name, _)| name == tag)
        .map(|(_, data)| data)
}

/// A cursor over big-endian font data.
struct Reader<'a> {
    data: &'a [u8],
}

impl<'a> Reader<'a> {
    fn new(data: &'a [u8]) -> Self {
        Reader { data }
    }

    fn bytes(&mut self, count: usize) -> Option<&'a [u8]> {
        let (taken, rest) = self.data.split_at_checked(count)?;
        self.data = rest;
        Some(taken)
    }

    fn u8(&mut self) -> Option<u8> {
        Some(self.bytes(1)?[0])
    }

    fn u16(&mut self) -> Option<u16> {
        Some(u16::from_be_bytes(self.bytes(2)?.try_into().ok()?))
    }

    fn i16(&mut self) -> Option<i16> {
        Some(self.u16()? as i16)
    }

    fn u32(&mut self) -> Option<u32> {
        Some(u32::from_be_bytes(self.bytes(4)?.try_into().ok()?))
    }

    /// Reads a `UIntBase128`: seven bits per byte, most significant first.
    fn base128(&mut self) -> Option<u32> {
        let mut value = 0u32;
        for index in 0..5 {
            let byte = self.u8()?;
            if (index == 0 && byte == 0x80) || value >> 25 != 0 {
                return None;
            }
            value = (value << 7) | u32::from(byte & 0x7f);
            if byte & 0x80 == 0 {
                return Some(value);
            }
        }
        None
    }

    /// Reads a `255UInt16`, a one to three byte encoding of a 16-bit value.
    fn short255(&mut self) -> Option<u16> {
        Some(match self.u8()? {
            253 => self.u16()?,
            254 => 506 + u16::from(self.u8()?),
            255 => 253 + u16::from(self.u8()?),
            small => u16::from(small),
        })
    }
}

/// The `glyf` and `loca` tables rebuilt from their transformed form.
struct Glyphs {
    glyf: Vec<u8>,
    loca: Vec<u8>,
    /// Each glyph's `xMin`, which a transformed `hmtx` may rely on.
    left_edges: Vec<i16>,
    /// Whether `loca` holds 32-bit offsets.
    long: bool,
}

fn rebuild_glyf(data: &[u8]) -> Option<Glyphs> {
    let mut data = Reader::new(data);
    data.u16()?;
    let options = data.u16()?;
    let count = usize::from(data.u16()?);
    let index_format = data.u16()?;
    let mut sizes = [0usize; 7];
    for size in &mut sizes {
        *size = data.u32()? as usize;
    }
    let mut contours = Reader::new(data.bytes(sizes[0])?);
    let mut point_counts = Reader::new(data.bytes(sizes[1])?);
    let mut flags = Reader::new(data.bytes(sizes[2])?);
    let mut glyph_data = Reader::new(data.bytes(sizes[3])?);
    let mut composites = Reader::new(data.bytes(sizes[4])?);
    let mut boxes = Reader::new(data.bytes(sizes[5])?);
    let mut instructions = Reader::new(data.bytes(sizes[6])?);
    let has_box = boxes.bytes(4 * count.div_ceil(32))?;
    let overlaps = if options & 1 != 0 {
        data.bytes(count.div_ceil(8))?
    } else {
        &[]
    };
    let bit = |bitmap: &[u8], glyph: usize| {
        bitmap
            .get(glyph >> 3)
            .is_some_and(|byte| byte & (0x80 >> (glyph & 7)) != 0)
    };

    let mut glyf = Vec::new();
    let mut offsets = Vec::with_capacity(count + 1);
    let mut left_edges = Vec::with_capacity(count);
    for glyph in 0..count {
        offsets.push(glyf.len());
        let contour_count = contours.i16()?;
        let explicit_box = bit(has_box, glyph);
        if contour_count == 0 {
            if explicit_box {
                return None;
            }
            left_edges.push(0);
            continue;
        }
        let start = glyf.len();
        glyf.extend_from_slice(&contour_count.to_be_bytes());
        if contour_count > 0 {
            let mut ends = Vec::new();
            let mut total = 0usize;
            for _ in 0..contour_count {
                total += usize::from(point_counts.short255()?);
                ends.push(u16::try_from(total.checked_sub(1)?).ok()?);
            }
            let mut points = Vec::with_capacity(total);
            for &flag in flags.bytes(total)? {
                let (x, y) = read_triplet(flag & 0x7f, &mut glyph_data)?;
                points.push(Point {
                    on_curve: flag & 0x80 == 0,
                    x,
                    y,
                });
            }
            let hinting = instructions.bytes(usize::from(glyph_data.short255()?))?;

            if explicit_box {
                glyf.extend_from_slice(boxes.bytes(8)?);
            } else {
                glyf.extend_from_slice(&bounds(&points));
            }
            for end in ends {
                glyf.extend_from_slice(&end.to_be_bytes());
            }
            glyf.extend_from_slice(&(hinting.len() as u16).to_be_bytes());
            glyf.extend_from_slice(hinting);
            write_points(&mut glyf, &points, bit(overlaps, glyph));
        } else if contour_count == -1 {
            if !explicit_box {
                return None;
            }
            glyf.extend_from_slice(boxes.bytes(8)?);
            let mut hinted = false;
            loop {
                let component = composites.u16()?;
                let mut size = 4;
                size += if component & 0x0001 != 0 { 2 } else { 0 };
                size += match component {
                    _ if component & 0x0008 != 0 => 2,
                    _ if component & 0x0040 != 0 => 4,
                    _ if component & 0x0080 != 0 => 8,
                    _ => 0,
                };
                glyf.extend_from_slice(&component.to_be_bytes());
                glyf.extend_from_slice(composites.bytes(size)?);
                hinted |= component & 0x0100 != 0;
                if component & 0x0020 == 0 {
                    break;
                }
            }
            if hinted {
                let length = glyph_data.short255()?;
                glyf.extend_from_slice(&length.to_be_bytes());
                glyf.extend_from_slice(instructions.bytes(usize::from(length))?);
            }
        } else {
            return None;
        }
        left_edges.push(Reader::new(glyf.get(start + 2..)?).i16()?);
        glyf.resize(glyf.len().next_multiple_of(4), 0);
    }
    offsets.push(glyf.len());

    // Short offsets store half the value in 16 bits.
    let long = index_format != 0 || glyf.len() > 0x1fffe;
    let mut loca = Vec::with_capacity(offsets.len() * 4);
    for offset in offsets {
        if long {
            loca.extend_from_slice(&u32::try_from(offset).ok()?.to_be_bytes());
        } else {
            loca.extend_from_slice(&((offset / 2) as u16).to_be_bytes());
        }
    }
    Some(Glyphs {
        glyf,
        loca,
        left_edges,
        long,
    })
}

/// A glyph outline point, positioned relative to the previous point.
struct Point {
    on_curve: bool,
    x: i32,
    y: i32,
}

/// Decodes one point delta; `kind` selects how the following bytes are packed.
fn read_triplet(kind: u8, data: &mut Reader) -> Option<(i32, i32)> {
    let kind = i32::from(kind);
    let signed = |positive: i32, value: i32| if positive & 1 != 0 { value } else { -value };
    let size = match kind {
        0..84 => 1,
        84..120 => 2,
        120..124 => 3,
        _ => 4,
    };
    let bytes = data.bytes(size)?;
    let byte = |index: usize| bytes.get(index).map_or(0, |&byte| i32::from(byte));
    Some(match kind {
        0..10 => (0, signed(kind, ((kind & 14) << 7) + byte(0))),
        10..20 => (signed(kind, (((kind - 10) & 14) << 7) + byte(0)), 0),
        20..84 => {
            let base = kind - 20;
            let x = 1 + (base & 0x30) + (byte(0) >> 4);
            let y = 1 + ((base & 0x0c) << 2) + (byte(0) & 0x0f);
            (signed(kind, x), signed(kind >> 1, y))
        }
        84..120 => {
            let base = kind - 84;
            let x = 1 + ((base / 12) << 8) + byte(0);
            let y = 1 + (((base % 12) >> 2) << 8) + byte(1);
            (signed(kind, x), signed(kind >> 1, y))
        }
        120..124 => {
            let x = (byte(0) << 4) + (byte(1) >> 4);
            let y = ((byte(1) & 0x0f) << 8) + byte(2);
            (signed(kind, x), signed(kind >> 1, y))
        }
        _ => {
            let x = (byte(0) << 8) + byte(1);
            let y = (byte(2) << 8) + byte(3);
            (signed(kind, x), signed(kind >> 1, y))
        }
    })
}

/// The bounding box of an outline as `xMin, yMin, xMax, yMax`.
fn bounds(points: &[Point]) -> [u8; 8] {
    let (mut x, mut y) = (0i32, 0i32);
    let mut edges: Option<[i32; 4]> = None;
    for point in points {
        x = x.wrapping_add(point.x);
        y = y.wrapping_add(point.y);
        let [left, bottom, right, top] = edges.unwrap_or([x, y, x, y]);
        edges = Some([left.min(x), bottom.min(y), right.max(x), top.max(y)]);
    }
    let mut bytes = [0; 8];
    for (index, edge) in edges.unwrap_or_default().into_iter().enumerate() {
        bytes[index * 2..index * 2 + 2].copy_from_slice(&(edge as i16).to_be_bytes());
    }
    bytes
}

/// Writes the flag and coordinate arrays of a simple glyph.
fn write_points(glyf: &mut Vec<u8>, points: &[Point], overlap: bool) {
    let mut flags: Vec<u8> = Vec::with_capacity(points.len());
    let mut xs = Vec::new();
    let mut ys = Vec::new();
    let mut last = None;
    let mut last_at = 0;
    let mut repeats = 0u8;
    for (index, point) in points.iter().enumerate() {
        let mut flag = u8::from(point.on_curve);
        if overlap && index == 0 {
            flag |= 0x40;
        }
        flag |= write_delta(&mut xs, point.x, 0x02, 0x10);
        flag |= write_delta(&mut ys, point.y, 0x04, 0x20);
        if last == Some(flag) && repeats < 255 {
            repeats += 1;
            if repeats == 1 {
                flags[last_at] |= 0x08;
                flags.push(1);
            } else {
                flags[last_at + 1] = repeats;
            }
        } else {
            last = Some(flag);
            last_at = flags.len();
            repeats = 0;
            flags.push(flag);
        }
    }
    glyf.extend_from_slice(&flags);
    glyf.extend_from_slice(&xs);
    glyf.extend_from_slice(&ys);
}

/// Appends one coordinate delta and returns the flag bits describing it.
fn write_delta(out: &mut Vec<u8>, delta: i32, short: u8, same_or_positive: u8) -> u8 {
    if delta == 0 {
        same_or_positive
    } else if delta.abs() < 256 {
        out.push(delta.unsigned_abs() as u8);
        short | if delta > 0 { same_or_positive } else { 0 }
    } else {
        out.extend_from_slice(&(delta as i16).to_be_bytes());
        0
    }
}

/// Reads each glyph's `xMin` from untransformed `glyf` and `loca` tables.
fn plain_left_edges(tables: &[(Tag, Vec<u8>)], glyph_count: usize) -> Option<Vec<i16>> {
    let glyf = find(tables, b"glyf")?;
    let long = Reader::new(find(tables, b"head")?.get(50..)?).u16()? != 0;
    let mut loca = Reader::new(find(tables, b"loca")?);
    let mut offset = || {
        Some(if long {
            loca.u32()? as usize
        } else {
            usize::from(loca.u16()?) * 2
        })
    };
    let mut start = offset()?;
    let mut left_edges = Vec::with_capacity(glyph_count);
    for _ in 0..glyph_count {
        let end = offset()?;
        left_edges.push(if end > start {
            Reader::new(glyf.get(start.checked_add(2)?..)?).i16()?
        } else {
            0
        });
        start = end;
    }
    Some(left_edges)
}

/// Rebuilds `hmtx`, taking omitted side bearings from the glyphs' `xMin`.
fn rebuild_hmtx(
    data: &[u8],
    glyph_count: usize,
    metric_count: usize,
    left_edges: &[i16],
) -> Option<Vec<u8>> {
    let mut data = Reader::new(data);
    let flags = data.u8()?;
    if flags & 0xfc != 0 || metric_count == 0 || metric_count > glyph_count {
        return None;
    }
    let left_edges = left_edges.get(..glyph_count)?;
    let advances = data.bytes(metric_count * 2)?;
    let mut bearings = Vec::with_capacity(glyph_count);
    for (glyph, &edge) in left_edges.iter().enumerate() {
        let omitted = flags & if glyph < metric_count { 1 } else { 2 } != 0;
        bearings.push(if omitted { edge } else { data.i16()? });
    }
    let mut hmtx = Vec::with_capacity(glyph_count * 2 + metric_count * 2);
    for (glyph, bearing) in bearings.into_iter().enumerate() {
        if let Some(advance) = advances.get(glyph * 2..glyph * 2 + 2) {
            hmtx.extend_from_slice(advance);
        }
        hmtx.extend_from_slice(&bearing.to_be_bytes());
    }
    Some(hmtx)
}

/// Sums `data` as big-endian 32-bit words, padding the end with zeros.
fn checksum(data: &[u8]) -> u32 {
    data.chunks(4).fold(0u32, |sum, chunk| {
        let mut word = [0; 4];
        word[..chunk.len()].copy_from_slice(chunk);
        sum.wrapping_add(u32::from_be_bytes(word))
    })
}

/// Lays the tables out as an sfnt file with a sorted, checksummed directory.
fn build_sfnt(flavor: u32, mut tables: Vec<(Tag, Vec<u8>)>) -> Option<Vec<u8>> {
    tables.sort_by_key(|(tag, _)| *tag);
    if let Some(adjustment) = find_mut(&mut tables, b"head").and_then(|head| head.get_mut(8..12)) {
        adjustment.fill(0);
    }
    let count = u16::try_from(tables.len()).ok()?;
    let selector = count.checked_ilog2()? as u16;
    let range = 16u16.checked_shl(u32::from(selector))?;
    let mut out = Vec::new();
    out.extend_from_slice(&flavor.to_be_bytes());
    for field in [
        count,
        range,
        selector,
        count.wrapping_mul(16).wrapping_sub(range),
    ] {
        out.extend_from_slice(&field.to_be_bytes());
    }
    let mut offset = 12 + 16 * tables.len();
    let mut head_at = None;
    for (tag, data) in &tables {
        if tag == b"head" && data.len() >= 12 {
            head_at = Some(offset);
        }
        out.extend_from_slice(tag);
        out.extend_from_slice(&checksum(data).to_be_bytes());
        out.extend_from_slice(&u32::try_from(offset).ok()?.to_be_bytes());
        out.extend_from_slice(&u32::try_from(data.len()).ok()?.to_be_bytes());
        offset += data.len().next_multiple_of(4);
    }
    for (_, data) in &tables {
        out.extend_from_slice(data);
        out.resize(out.len().next_multiple_of(4), 0);
    }
    if let Some(at) = head_at {
        let value = 0xb1b0_afbau32.wrapping_sub(checksum(&out));
        out[at + 8..at + 12].copy_from_slice(&value.to_be_bytes());
    }
    Some(out)
}
