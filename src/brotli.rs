//! Brotli decompression as specified by RFC 7932.
//!
//! WOFF2 fonts store every table in a single Brotli stream, so the engine
//! needs a decoder before it can read a web font. This one decodes a whole
//! stream held in memory and returns `None` for anything malformed.

/// The static dictionary from RFC 7932 appendix A.
const DICTIONARY: &[u8; 122_784] = include_bytes!("brotli_dictionary.bin");

/// Output limit used by [`decompress`].
pub const DEFAULT_LIMIT: usize = 1 << 28;

/// Bits of the word index for each dictionary word length.
const DICTIONARY_BITS: [u8; 25] = [
    0, 0, 0, 0, 10, 10, 11, 11, 10, 10, 10, 10, 10, 9, 9, 8, 7, 7, 8, 7, 7, 6, 6, 5, 5,
];

/// Length-prefixed prefix and suffix strings of the word transforms.
const AFFIXES: &[u8; 217] = b"\x01 \x02, \x08 of the \x04 of \x02s \x01.\x05 and \x04 in \x01\"\x04 to \x02\">\x01\n\x02. \x01]\x05 for \x03 a \x06 that \x01'\x06 with \x06 from \x04 by \x01(\x06. The \x04 on \x04 as \x04 is \x04ing \x02\n\t\x01:\x03ed \x02=\"\x04 at \x03ly \x01,\x02='\x05.com/\x07. This \x05 not \x03er \x03al \x04ful \x04ive \x05less \x04est \x04ize \x02\xc2\xa0\x04ous \x05 the \x02e \x00";

/// Offset of each affix inside [`AFFIXES`]; entry 49 is the empty string.
const AFFIX_OFFSETS: [u8; 50] = [
    0, 2, 5, 14, 19, 22, 24, 30, 35, 37, 42, 45, 47, 50, 52, 58, 62, 69, 71, 78, 85, 90, 92, 99,
    104, 109, 114, 119, 122, 124, 128, 131, 136, 140, 142, 145, 151, 159, 165, 169, 173, 178, 183,
    189, 194, 199, 202, 207, 213, 216,
];

/// The 121 word transforms as (prefix, operation, suffix) triples.
const TRANSFORMS: [u8; 363] = [
    49, 0, 49, 49, 0, 0, 0, 0, 0, 49, 12, 49, 49, 10, 0, 49, 0, 47, 0, 0, 49, 4, 0, 0, 49, 0, 3,
    49, 10, 49, 49, 0, 6, 49, 13, 49, 49, 1, 49, 1, 0, 0, 49, 0, 1, 0, 10, 0, 49, 0, 7, 49, 0, 9,
    48, 0, 0, 49, 0, 8, 49, 0, 5, 49, 0, 10, 49, 0, 11, 49, 3, 49, 49, 0, 13, 49, 0, 14, 49, 14,
    49, 49, 2, 49, 49, 0, 15, 49, 0, 16, 0, 10, 49, 49, 0, 12, 5, 0, 49, 0, 0, 1, 49, 15, 49, 49,
    0, 18, 49, 0, 17, 49, 0, 19, 49, 0, 20, 49, 16, 49, 49, 17, 49, 47, 0, 49, 49, 4, 49, 49, 0,
    22, 49, 11, 49, 49, 0, 23, 49, 0, 24, 49, 0, 25, 49, 7, 49, 49, 1, 26, 49, 0, 27, 49, 0, 28, 0,
    0, 12, 49, 0, 29, 49, 20, 49, 49, 18, 49, 49, 6, 49, 49, 0, 21, 49, 10, 1, 49, 8, 49, 49, 0,
    31, 49, 0, 32, 47, 0, 3, 49, 5, 49, 49, 9, 49, 0, 10, 1, 49, 10, 8, 5, 0, 21, 49, 11, 0, 49,
    10, 10, 49, 0, 30, 0, 0, 5, 35, 0, 49, 47, 0, 2, 49, 10, 17, 49, 0, 36, 49, 0, 33, 5, 0, 0, 49,
    10, 21, 49, 10, 5, 49, 0, 37, 0, 0, 30, 49, 0, 38, 0, 11, 0, 49, 0, 39, 0, 11, 49, 49, 0, 34,
    49, 11, 8, 49, 10, 12, 0, 0, 21, 49, 0, 40, 0, 10, 12, 49, 0, 41, 49, 0, 42, 49, 11, 17, 49, 0,
    43, 0, 10, 5, 49, 11, 10, 0, 0, 34, 49, 10, 33, 49, 0, 44, 49, 11, 5, 45, 0, 49, 0, 0, 33, 49,
    10, 30, 49, 11, 30, 49, 0, 46, 49, 11, 1, 49, 10, 34, 0, 10, 33, 0, 11, 30, 0, 11, 1, 49, 11,
    33, 49, 11, 21, 49, 11, 12, 0, 11, 5, 49, 11, 34, 0, 11, 12, 0, 10, 30, 0, 11, 34, 0, 10, 34,
];

/// Base value and extra bit count of each block length code.
const BLOCK_LENGTHS: [(u32, u8); 26] = [
    (1, 2),
    (5, 2),
    (9, 2),
    (13, 2),
    (17, 3),
    (25, 3),
    (33, 3),
    (41, 3),
    (49, 4),
    (65, 4),
    (81, 4),
    (97, 4),
    (113, 5),
    (145, 5),
    (177, 5),
    (209, 5),
    (241, 6),
    (305, 6),
    (369, 7),
    (497, 8),
    (753, 9),
    (1265, 10),
    (2289, 11),
    (4337, 12),
    (8433, 13),
    (16625, 24),
];

/// Base value and extra bit count of each insert length code.
const INSERT_LENGTHS: [(u32, u8); 24] = [
    (0, 0),
    (1, 0),
    (2, 0),
    (3, 0),
    (4, 0),
    (5, 0),
    (6, 1),
    (8, 1),
    (10, 2),
    (14, 2),
    (18, 3),
    (26, 3),
    (34, 4),
    (50, 4),
    (66, 5),
    (98, 5),
    (130, 6),
    (194, 7),
    (322, 8),
    (578, 9),
    (1090, 10),
    (2114, 12),
    (6210, 14),
    (22594, 24),
];

/// Base value and extra bit count of each copy length code.
const COPY_LENGTHS: [(u32, u8); 24] = [
    (2, 0),
    (3, 0),
    (4, 0),
    (5, 0),
    (6, 0),
    (7, 0),
    (8, 0),
    (9, 0),
    (10, 1),
    (12, 1),
    (14, 2),
    (18, 2),
    (22, 3),
    (30, 3),
    (38, 4),
    (54, 4),
    (70, 5),
    (102, 5),
    (134, 6),
    (198, 7),
    (326, 8),
    (582, 9),
    (1094, 10),
    (2118, 24),
];

/// First insert and copy length code of each 64-symbol command range.
const COMMAND_RANGES: [(u8, u8); 11] = [
    (0, 0),
    (0, 8),
    (0, 0),
    (0, 8),
    (8, 0),
    (8, 8),
    (0, 16),
    (16, 0),
    (8, 16),
    (16, 8),
    (16, 16),
];

/// Order in which the code length code lengths are stored.
const CODE_LENGTH_ORDER: [u8; 18] = [1, 2, 3, 4, 0, 5, 17, 6, 16, 7, 8, 9, 10, 11, 12, 13, 14, 15];

/// Decompresses a Brotli stream, giving up past [`DEFAULT_LIMIT`] bytes.
pub fn decompress(input: &[u8]) -> Option<Vec<u8>> {
    decompress_with_limit(input, DEFAULT_LIMIT)
}

/// Decompresses a Brotli stream whose output must not exceed `limit` bytes.
///
/// Returns `None` if the stream is malformed, truncated or too large.
pub fn decompress_with_limit(input: &[u8], limit: usize) -> Option<Vec<u8>> {
    let mut decoder = Decoder::new(input, limit)?;
    while decoder.meta_block()? {}
    Some(decoder.out)
}

/// Reads bits from the least significant end of each byte.
struct Bits<'a> {
    data: &'a [u8],
    next: usize,
    hold: u64,
    held: u32,
}

impl<'a> Bits<'a> {
    fn new(data: &'a [u8]) -> Self {
        Bits {
            data,
            next: 0,
            hold: 0,
            held: 0,
        }
    }

    /// Looks at the next `count` bits (at most 24), reading zeros past the end.
    fn peek(&mut self, count: u32) -> u32 {
        while self.held <= 56 {
            let byte = self.data.get(self.next).copied().unwrap_or(0);
            self.hold |= u64::from(byte) << self.held;
            self.next += 1;
            self.held += 8;
        }
        (self.hold & ((1 << count) - 1)) as u32
    }

    fn consume(&mut self, count: u32) -> Option<()> {
        self.hold >>= count;
        self.held -= count;
        (self.next * 8 - self.held as usize <= self.data.len() * 8).then_some(())
    }

    fn read(&mut self, count: u32) -> Option<u32> {
        let value = self.peek(count);
        self.consume(count)?;
        Some(value)
    }

    fn bit(&mut self) -> Option<bool> {
        Some(self.read(1)? == 1)
    }

    /// Skips to the next byte boundary; the skipped bits must be zero.
    fn align(&mut self) -> Option<()> {
        self.peek(0);
        (self.read(self.held % 8)? == 0).then_some(())
    }

    /// Takes `count` whole bytes; the reader must be byte aligned.
    fn bytes(&mut self, count: usize) -> Option<&'a [u8]> {
        self.peek(0);
        let start = self.next - (self.held / 8) as usize;
        let bytes = self.data.get(start..start.checked_add(count)?)?;
        self.next = start + count;
        self.hold = 0;
        self.held = 0;
        Some(bytes)
    }
}

/// A canonical prefix code with a lookup table for codes of up to 8 bits.
struct Code {
    root: [(u8, u16); 256],
    counts: [u16; 16],
    symbols: Vec<u16>,
}

impl Code {
    /// Builds the code from one length per symbol; zero means unused.
    fn from_lengths(lengths: &[u8]) -> Option<Code> {
        let mut counts = [0u16; 16];
        for &length in lengths {
            *counts.get_mut(usize::from(length))? += 1;
        }
        counts[0] = 0;
        let mut starts = [0usize; 16];
        let mut used = 0;
        let mut space = 0u32;
        for length in 1..16 {
            starts[length] = used;
            used += usize::from(counts[length]);
            space += u32::from(counts[length]) << (15 - length);
        }
        let mut symbols = vec![0u16; used];
        for (symbol, &length) in lengths.iter().enumerate() {
            if length != 0 {
                symbols[starts[usize::from(length)]] = symbol as u16;
                starts[usize::from(length)] += 1;
            }
        }
        if used == 1 {
            // A lone symbol takes no bits at all.
            return Some(Code {
                root: [(0, symbols[0]); 256],
                counts: [0; 16],
                symbols,
            });
        }
        if space != 1 << 15 {
            return None;
        }
        let mut root = [(u8::MAX, 0); 256];
        let mut code = 0u32;
        let mut index = 0;
        for (length, &count) in counts.iter().enumerate().take(9).skip(1) {
            for _ in 0..count {
                let mut slot = (code.reverse_bits() >> (32 - length)) as usize;
                while slot < 256 {
                    root[slot] = (length as u8, symbols[index]);
                    slot += 1 << length;
                }
                index += 1;
                code += 1;
            }
            code <<= 1;
        }
        Some(Code {
            root,
            counts,
            symbols,
        })
    }

    fn read(&self, bits: &mut Bits) -> Option<usize> {
        let (length, symbol) = self.root[bits.peek(8) as usize];
        if length <= 8 {
            bits.consume(u32::from(length))?;
            return Some(usize::from(symbol));
        }
        let mut code = 0;
        let mut first = 0;
        let mut index = 0;
        for length in 1..16 {
            code |= bits.read(1)?;
            let count = u32::from(self.counts[length]);
            if code < first + count {
                return self
                    .symbols
                    .get((index + code - first) as usize)
                    .map(|&s| usize::from(s));
            }
            index += count;
            first = (first + count) << 1;
            code <<= 1;
        }
        None
    }

    /// Reads a prefix code description for an alphabet of `alphabet` symbols.
    fn parse(bits: &mut Bits, alphabet: usize) -> Option<Code> {
        let skip = bits.read(2)? as usize;
        let mut lengths = vec![0u8; alphabet];
        if skip == 1 {
            let count = bits.read(2)? as usize + 1;
            let width = usize::BITS - alphabet.saturating_sub(1).leading_zeros();
            let mut symbols = [0usize; 4];
            for index in 0..count {
                let symbol = bits.read(width)? as usize;
                if symbol >= alphabet || symbols[..index].contains(&symbol) {
                    return None;
                }
                symbols[index] = symbol;
            }
            let shape: [u8; 4] = match count {
                1 | 2 => [1, 1, 0, 0],
                3 => [1, 2, 2, 0],
                _ if bits.bit()? => [1, 2, 3, 3],
                _ => [2, 2, 2, 2],
            };
            for index in 0..count {
                lengths[symbols[index]] = shape[index];
            }
            return Code::from_lengths(&lengths);
        }

        let mut meta = [0u8; 18];
        let mut space = 32i32;
        let mut used = 0;
        for &symbol in &CODE_LENGTH_ORDER[skip..] {
            let peeked = bits.peek(4) as usize;
            let (width, length) = match peeked & 3 {
                0 => (2, 0),
                1 => (2, 4),
                2 => (2, 3),
                _ if peeked & 4 == 0 => (3, 2),
                _ if peeked & 8 == 0 => (4, 1),
                _ => (4, 5),
            };
            bits.consume(width)?;
            meta[usize::from(symbol)] = length;
            if length != 0 {
                space -= 32 >> length;
                used += 1;
                if space <= 0 {
                    break;
                }
            }
        }
        if used != 1 && space != 0 {
            return None;
        }
        let meta = Code::from_lengths(&meta)?;

        let mut symbol = 0;
        let mut previous = 8u8;
        let mut repeat = 0usize;
        let mut repeated = 0u8;
        let mut space = 1i32 << 15;
        while symbol < alphabet && space > 0 {
            let length = meta.read(bits)? as u8;
            if length < 16 {
                repeat = 0;
                lengths[symbol] = length;
                symbol += 1;
                if length != 0 {
                    previous = length;
                    space -= 1 << (15 - length);
                }
                continue;
            }
            let (extra, filler) = if length == 16 { (2, previous) } else { (3, 0) };
            if repeated != filler {
                repeat = 0;
                repeated = filler;
            }
            let before = repeat;
            if repeat > 0 {
                repeat = (repeat - 2) << extra;
            }
            repeat += bits.read(extra)? as usize + 3;
            let run = repeat - before;
            lengths.get_mut(symbol..symbol + run)?.fill(filler);
            symbol += run;
            if filler != 0 {
                space -= (run as i32) << (15 - filler);
            }
        }
        if space != 0 {
            return None;
        }
        Code::from_lengths(&lengths)
    }
}

/// Reads a count between 1 and 256, as used for block types and trees.
fn read_count(bits: &mut Bits) -> Option<usize> {
    if !bits.bit()? {
        return Some(1);
    }
    let width = bits.read(3)?;
    Some((1 << width) + bits.read(width)? as usize + 1)
}

fn read_block_length(code: &Code, bits: &mut Bits) -> Option<u32> {
    let (base, extra) = *BLOCK_LENGTHS.get(code.read(bits)?)?;
    Some(base + bits.read(u32::from(extra))?)
}

/// Tracks the block type of one of the three symbol categories.
struct Blocks {
    types: usize,
    codes: Option<(Code, Code)>,
    remaining: u32,
    current: usize,
    previous: usize,
}

impl Blocks {
    fn parse(bits: &mut Bits) -> Option<Blocks> {
        let types = read_count(bits)?;
        let mut blocks = Blocks {
            types,
            codes: None,
            remaining: 1 << 24,
            current: 0,
            previous: 1,
        };
        if types >= 2 {
            let type_code = Code::parse(bits, types + 2)?;
            let length_code = Code::parse(bits, 26)?;
            blocks.remaining = read_block_length(&length_code, bits)?;
            blocks.codes = Some((type_code, length_code));
        }
        Some(blocks)
    }

    /// Accounts for one symbol, switching to the next block when one ends.
    fn advance(&mut self, bits: &mut Bits) -> Option<()> {
        if self.remaining == 0 {
            let (type_code, length_code) = self.codes.as_ref()?;
            let next = match type_code.read(bits)? {
                0 => self.previous,
                1 => (self.current + 1) % self.types,
                code => code - 2,
            };
            if next >= self.types {
                return None;
            }
            self.previous = self.current;
            self.current = next;
            self.remaining = read_block_length(length_code, bits)?;
        }
        self.remaining -= 1;
        Some(())
    }
}

/// Reads a context map of `size` entries and the number of trees it refers to.
fn read_context_map(bits: &mut Bits, size: usize) -> Option<(Vec<u8>, usize)> {
    let trees = read_count(bits)?;
    let mut map = vec![0u8; size];
    if trees < 2 {
        return Some((map, trees));
    }
    let run_codes = if bits.bit()? {
        bits.read(4)? as usize + 1
    } else {
        0
    };
    let code = Code::parse(bits, trees + run_codes)?;
    let mut index = 0;
    while index < size {
        let symbol = code.read(bits)?;
        if symbol == 0 {
            index += 1;
        } else if symbol <= run_codes {
            index += (1 << symbol) + bits.read(symbol as u32)? as usize;
            if index > size {
                return None;
            }
        } else {
            map[index] = (symbol - run_codes) as u8;
            index += 1;
        }
    }
    if bits.bit()? {
        let mut order: Vec<u8> = (0..=255).collect();
        for entry in &mut map {
            let position = usize::from(*entry);
            let value = order[position];
            order.copy_within(0..position, 1);
            order[0] = value;
            *entry = value;
        }
    }
    Some((map, trees))
}

/// Context contribution of the last byte in UTF-8 mode.
fn utf8_last(byte: u8) -> u8 {
    match byte {
        b'\t' | b'\n' | b'\r' => 4,
        b' ' => 8,
        b'"' | b'\'' => 16,
        b'%' => 20,
        b'(' | b'<' | b'[' | b'{' => 24,
        b')' | b'>' | b']' | b'}' => 28,
        b',' | b':' | b';' => 32,
        b'.' => 36,
        b'=' => 40,
        b'0'..=b'9' => 44,
        b'A' | b'E' | b'I' | b'O' | b'U' => 48,
        b'A'..=b'Z' => 52,
        b'a' | b'e' | b'i' | b'o' | b'u' => 56,
        b'a'..=b'z' => 60,
        0..=31 | 127 => 0,
        128..=191 => byte & 1,
        192..=255 => 2 + (byte & 1),
        _ => 12,
    }
}

/// Context contribution of the byte before last in UTF-8 mode.
fn utf8_earlier(byte: u8) -> u8 {
    match byte {
        0..=32 | 127..=223 => 0,
        b'0'..=b'9' | b'A'..=b'Z' | 224..=255 => 2,
        b'a'..=b'z' => 3,
        _ => 1,
    }
}

/// Magnitude class of a byte in signed context mode.
fn signed_class(byte: u8) -> u8 {
    match byte {
        0 => 0,
        1..=15 => 1,
        16..=63 => 2,
        64..=127 => 3,
        128..=191 => 4,
        192..=239 => 5,
        240..=254 => 6,
        255 => 7,
    }
}

/// Uppercases the UTF-8 character at the start of `word`, returning its width.
fn uppercase(word: &mut [u8]) -> usize {
    let Some(&first) = word.first() else { return 1 };
    if first < 0xc0 {
        if first.is_ascii_lowercase() {
            word[0] ^= 32;
        }
        1
    } else if first < 0xe0 {
        if let Some(byte) = word.get_mut(1) {
            *byte ^= 32;
        }
        2
    } else {
        if let Some(byte) = word.get_mut(2) {
            *byte ^= 5;
        }
        3
    }
}

fn affix(index: u8) -> Option<&'static [u8]> {
    let start = usize::from(*AFFIX_OFFSETS.get(usize::from(index))?);
    let length = usize::from(*AFFIXES.get(start)?);
    AFFIXES.get(start + 1..start + 1 + length)
}

/// Appends a dictionary word to `out` after applying transform `id`.
fn push_transformed(out: &mut Vec<u8>, word: &[u8], id: usize) -> Option<()> {
    let transform = TRANSFORMS.get(id * 3..id * 3 + 3)?;
    out.extend_from_slice(affix(transform[0])?);
    let start = out.len();
    let operation = usize::from(transform[1]);
    let word = match operation {
        1..=9 => &word[..word.len().saturating_sub(operation)],
        12..=20 => word.get(operation - 11..).unwrap_or(&[]),
        _ => word,
    };
    out.extend_from_slice(word);
    if operation == 10 {
        uppercase(&mut out[start..]);
    } else if operation == 11 {
        let mut at = start;
        while at < out.len() {
            at += uppercase(&mut out[at..]);
        }
    }
    out.extend_from_slice(affix(transform[2])?);
    Some(())
}

struct Decoder<'a> {
    bits: Bits<'a>,
    out: Vec<u8>,
    limit: usize,
    window: usize,
    /// The last four distances, most recent first.
    distances: [usize; 4],
    /// Context lookups for the last byte, the one before, and signed mode.
    contexts: [[u8; 256]; 3],
    word_offsets: [usize; 25],
}

impl<'a> Decoder<'a> {
    fn new(input: &'a [u8], limit: usize) -> Option<Self> {
        let mut bits = Bits::new(input);
        let window_bits = if !bits.bit()? {
            16
        } else {
            match bits.read(3)? {
                0 => match bits.read(3)? {
                    0 => 17,
                    // Reserved for the large window extension.
                    1 => return None,
                    low => 8 + low,
                },
                high => 17 + high,
            }
        };
        let mut contexts = [[0u8; 256]; 3];
        for byte in 0..=255u8 {
            contexts[0][usize::from(byte)] = utf8_last(byte);
            contexts[1][usize::from(byte)] = utf8_earlier(byte);
            contexts[2][usize::from(byte)] = signed_class(byte);
        }
        let mut word_offsets = [0usize; 25];
        let mut offset = 0;
        for length in 4..25 {
            word_offsets[length] = offset;
            offset += length << DICTIONARY_BITS[length];
        }
        Some(Decoder {
            bits,
            out: Vec::new(),
            limit,
            window: (1 << window_bits) - 16,
            distances: [4, 11, 15, 16],
            contexts,
            word_offsets,
        })
    }

    /// Decodes one meta-block; returns whether another follows.
    fn meta_block(&mut self) -> Option<bool> {
        let bits = &mut self.bits;
        let last = bits.bit()?;
        if last && bits.bit()? {
            return Some(false);
        }
        let nibbles = match bits.read(2)? {
            3 => 0,
            count => count + 4,
        };
        if nibbles == 0 {
            if bits.bit()? {
                return None;
            }
            let count = bits.read(2)?;
            let mut skip = 0usize;
            for index in 0..count {
                let byte = bits.read(8)? as usize;
                if byte == 0 && count > 1 && index + 1 == count {
                    return None;
                }
                skip |= byte << (8 * index);
            }
            if count > 0 {
                skip += 1;
            }
            bits.align()?;
            bits.bytes(skip)?;
            return Some(!last);
        }
        let mut length = 0usize;
        for index in 0..nibbles {
            let nibble = bits.read(4)? as usize;
            if nibble == 0 && nibbles > 4 && index + 1 == nibbles {
                return None;
            }
            length |= nibble << (4 * index);
        }
        length += 1;
        if self.out.len().checked_add(length)? > self.limit {
            return None;
        }
        if !last && bits.bit()? {
            bits.align()?;
            self.out.extend_from_slice(bits.bytes(length)?);
            return Some(true);
        }
        self.compressed(length)?;
        Some(!last)
    }

    /// Decodes the commands of a compressed meta-block of `length` bytes.
    fn compressed(&mut self, length: usize) -> Option<()> {
        let bits = &mut self.bits;
        let mut literal_blocks = Blocks::parse(bits)?;
        let mut command_blocks = Blocks::parse(bits)?;
        let mut distance_blocks = Blocks::parse(bits)?;
        let postfix = bits.read(2)?;
        let direct = (bits.read(4)? << postfix) as usize;
        let mut modes = Vec::with_capacity(literal_blocks.types);
        for _ in 0..literal_blocks.types {
            modes.push(bits.read(2)?);
        }
        let (literal_map, literal_trees) = read_context_map(bits, 64 * literal_blocks.types)?;
        let (distance_map, distance_trees) = read_context_map(bits, 4 * distance_blocks.types)?;
        let mut read_codes = |count: usize, alphabet: usize| {
            (0..count)
                .map(|_| Code::parse(bits, alphabet))
                .collect::<Option<Vec<Code>>>()
        };
        let literal_codes = read_codes(literal_trees, 256)?;
        let command_codes = read_codes(command_blocks.types, 704)?;
        let distance_codes = read_codes(distance_trees, 16 + direct + (48 << postfix))?;

        let end = self.out.len() + length;
        while self.out.len() < end {
            command_blocks.advance(bits)?;
            let command = command_codes.get(command_blocks.current)?.read(bits)?;
            let (insert_code, copy_code) = *COMMAND_RANGES.get(command >> 6)?;
            let (base, extra) = INSERT_LENGTHS[usize::from(insert_code) + ((command >> 3) & 7)];
            let insert = (base + bits.read(u32::from(extra))?) as usize;
            let (base, extra) = COPY_LENGTHS[usize::from(copy_code) + (command & 7)];
            let copy = (base + bits.read(u32::from(extra))?) as usize;

            if insert > end - self.out.len() {
                return None;
            }
            for _ in 0..insert {
                literal_blocks.advance(bits)?;
                let size = self.out.len();
                let last = if size > 0 { self.out[size - 1] } else { 0 };
                let earlier = if size > 1 { self.out[size - 2] } else { 0 };
                let context = match modes[literal_blocks.current] {
                    0 => last & 0x3f,
                    1 => last >> 2,
                    2 => {
                        self.contexts[0][usize::from(last)] | self.contexts[1][usize::from(earlier)]
                    }
                    _ => {
                        (self.contexts[2][usize::from(last)] << 3)
                            | self.contexts[2][usize::from(earlier)]
                    }
                };
                let tree = literal_map[64 * literal_blocks.current + usize::from(context)];
                let literal = literal_codes.get(usize::from(tree))?.read(bits)?;
                self.out.push(literal as u8);
            }
            if self.out.len() == end {
                break;
            }

            let mut remember = false;
            let distance = if command < 128 {
                self.distances[0]
            } else {
                distance_blocks.advance(bits)?;
                let context = copy.clamp(2, 5) - 2;
                let tree = distance_map[4 * distance_blocks.current + context];
                let code = distance_codes.get(usize::from(tree))?.read(bits)?;
                remember = code != 0;
                if code < 16 {
                    let base = self.distances[if code < 4 { code } else { (code - 4) / 6 }];
                    let delta = if code < 4 {
                        0
                    } else {
                        ((code - 4) % 6 / 2 + 1) as isize
                    };
                    let delta = if code % 2 == 0 { -delta } else { delta };
                    base.checked_add_signed(delta)
                        .filter(|&distance| distance > 0)?
                } else if code < 16 + direct {
                    code - 15
                } else {
                    let code = code - direct - 16;
                    let width = 1 + (code >> (postfix + 1)) as u32;
                    let high = code >> postfix;
                    let low = code & ((1 << postfix) - 1);
                    let offset = ((2 + (high & 1)) << width) - 4;
                    ((offset + bits.read(width)? as usize) << postfix) + low + direct + 1
                }
            };

            let reach = self.out.len().min(self.window);
            if distance <= reach {
                if copy > end - self.out.len() {
                    return None;
                }
                if remember {
                    self.distances.copy_within(0..3, 1);
                    self.distances[0] = distance;
                }
                let start = self.out.len() - distance;
                for index in start..start + copy {
                    self.out.push(self.out[index]);
                }
            } else {
                let width = *DICTIONARY_BITS.get(copy).filter(|&&width| width > 0)?;
                let id = distance - reach - 1;
                let word = self.word_offsets[copy] + (id & ((1 << width) - 1)) * copy;
                push_transformed(
                    &mut self.out,
                    DICTIONARY.get(word..word + copy)?,
                    id >> width,
                )?;
                if self.out.len() > end {
                    return None;
                }
            }
        }
        Some(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // Every vector below was produced by the reference encoder.

    const TEXT: &[u8] = b"The quick brown fox jumps over the lazy dog. \
        Information about the international government.";

    const TEXT_QUALITY_5: &[u8] = &[
        19, 91, 0, 0, 196, 220, 70, 169, 94, 72, 107, 201, 80, 38, 78, 69, 166, 19, 229, 119, 140,
        3, 135, 107, 120, 193, 85, 38, 29, 196, 134, 141, 177, 179, 12, 132, 198, 137, 226, 178,
        192, 249, 133, 31, 118, 26, 162, 93, 148, 85, 251, 132, 109, 25, 31, 24, 151, 242, 127, 8,
        150, 168, 77, 67, 128, 12, 103, 201, 64, 138, 21, 30, 17,
    ];

    const TEXT_QUALITY_11: &[u8] = &[
        31, 91, 0, 160, 156, 9, 118, 44, 100, 50, 138, 176, 67, 94, 83, 133, 161, 189, 73, 50, 51,
        182, 60, 195, 211, 107, 16, 151, 185, 188, 224, 144, 3, 135, 3, 6, 121, 68, 45, 197, 192,
        99, 120, 125, 139, 194, 71, 116, 54, 68, 37, 166, 35, 193, 3, 248, 247, 179, 246, 123, 219,
        214, 9, 7,
    ];

    fn runs() -> Vec<u8> {
        (0..40usize)
            .flat_map(|i| vec![65 + (i % 7) as u8; i * 37 % 900 + 1])
            .collect()
    }

    fn noise() -> Vec<u8> {
        (0..48usize)
            .map(|i| ((i * 197 + 91) * (i + 13) % 251) as u8)
            .collect()
    }

    #[test]
    fn empty_stream() {
        assert_eq!(decompress(&[59]), Some(Vec::new()));
        assert_eq!(decompress(&[]), None);
    }

    #[test]
    fn uncompressed_meta_block() {
        // Quality 0 with a 1 KiB window stores this text verbatim.
        let mut stream = vec![131, 45, 128];
        stream.extend_from_slice(TEXT);
        stream.push(3);
        assert_eq!(decompress(&stream).as_deref(), Some(TEXT));
    }

    #[test]
    fn quality_1_with_64k_window() {
        let stream = [
            131, 45, 0, 0, 128, 170, 170, 170, 234, 255, 116, 229, 195, 201, 46, 119, 187, 219,
            225, 34, 106, 38, 186, 152, 169, 138, 152, 137, 137, 170, 45, 176, 1, 247, 224, 22, 78,
            56, 8, 78, 56, 28, 192, 153, 192, 123, 201, 140, 171, 151, 245, 64, 48, 125, 4, 81, 95,
            236, 189, 157, 55, 116, 176, 193, 51, 163, 210, 255, 97, 211, 52, 97, 150, 168, 214,
            200, 139, 10, 40, 104, 119, 60, 170, 34, 206, 38, 197, 131, 42, 146, 14, 54, 105, 44,
            62, 13,
        ];
        assert_eq!(decompress(&stream).as_deref(), Some(TEXT));
    }

    #[test]
    fn static_dictionary_words_and_transforms() {
        assert_eq!(decompress(TEXT_QUALITY_5).as_deref(), Some(TEXT));
        assert_eq!(decompress(TEXT_QUALITY_11).as_deref(), Some(TEXT));
    }

    #[test]
    fn utf8_literal_contexts() {
        let text = "Привет, мир! Это небольшой текст на русском языке. \
            Größe und Maße; déjà vu, naïve café.";
        let stream = [
            27, 133, 0, 224, 29, 9, 229, 230, 202, 196, 230, 214, 215, 32, 130, 168, 93, 164, 155,
            55, 129, 52, 30, 37, 244, 245, 240, 144, 125, 0, 114, 32, 123, 54, 55, 10, 185, 50, 42,
            129, 16, 207, 74, 210, 185, 157, 223, 132, 30, 14, 171, 147, 11, 27, 112, 2, 146, 209,
            70, 131, 190, 240, 6, 183, 109, 84, 139, 221, 34, 197, 227, 148, 169, 149, 207, 81,
            104, 92, 96, 74, 207, 98, 229, 157, 242, 197, 116, 240, 243, 127, 148, 159, 116, 119,
            154, 79, 54, 198, 172, 192, 230, 63, 139, 25, 236, 206, 18, 159, 198, 125, 229, 20,
            253, 22, 121, 122, 35, 26,
        ];
        assert_eq!(decompress(&stream).as_deref(), Some(text.as_bytes()));
    }

    #[test]
    fn several_meta_blocks() {
        // Text, a flush, raw noise, another flush, then more text.
        let stream = [
            176, 5, 0, 128, 152, 219, 40, 213, 11, 105, 45, 25, 202, 196, 169, 200, 116, 162, 252,
            142, 113, 224, 112, 13, 47, 184, 202, 164, 131, 216, 176, 49, 118, 150, 129, 208, 56,
            81, 92, 22, 56, 191, 240, 195, 78, 67, 180, 139, 178, 106, 159, 176, 45, 227, 3, 227,
            82, 254, 15, 193, 18, 181, 105, 8, 144, 225, 44, 25, 72, 177, 194, 35, 50, 0, 120, 1,
            8, 179, 16, 247, 119, 134, 41, 91, 33, 118, 95, 215, 227, 131, 178, 117, 199, 173, 39,
            48, 200, 244, 180, 8, 230, 93, 99, 248, 38, 222, 47, 15, 126, 129, 24, 62, 243, 65, 30,
            138, 138, 30, 65, 243, 62, 24, 129, 126, 15, 113, 2, 0, 64, 2, 32, 140, 9, 77, 30,
        ];
        let mut expected = TEXT.to_vec();
        expected.extend_from_slice(&noise());
        expected.extend_from_slice(&TEXT[..40]);
        assert_eq!(decompress(&stream), Some(expected));
    }

    #[test]
    fn long_runs_in_a_small_window() {
        let quality_2 = [
            161, 56, 225, 1, 0, 84, 85, 85, 85, 255, 231, 51, 241, 58, 0, 7, 99, 65, 36, 38, 137,
            1, 238, 180, 177, 122, 68, 140, 32, 6, 70, 166, 0, 163, 156, 2, 163, 230, 1, 163, 49,
            7, 70, 247, 0, 70, 139, 5, 140, 57, 48, 48, 134, 37, 192, 152, 168, 2, 99, 236, 6, 140,
            217, 60, 48, 6, 24, 96, 76, 185, 128, 177, 10, 12, 140, 125, 17, 96, 44, 149, 2, 99,
            243, 12, 24, 235, 233, 192, 216, 97, 0, 99, 209, 9, 24, 219, 208, 192, 88, 153, 1, 200,
            172, 228, 113, 35, 250, 129, 81, 2, 192, 168, 83, 192, 104, 134, 129, 209, 177, 0, 163,
            173, 5, 70, 239, 7, 140, 1, 57, 48, 166, 8, 96, 140, 154, 128, 49, 143, 6, 198, 208, 6,
            24, 147, 93, 0,
        ];
        let quality_11 = [
            161, 56, 225, 193, 47, 176, 1, 99, 123, 99, 130, 168, 7, 32, 79, 14, 78, 23, 244, 125,
            109, 11, 0, 4, 222, 209, 33, 246, 83, 172, 83, 59, 15, 152, 163, 7, 196, 226, 129, 201,
            18, 70, 149, 118, 227, 230, 9, 12, 203, 37, 5, 214, 139, 136, 74, 149, 103, 242, 116,
            13, 67, 232, 164, 134, 150, 204, 56, 235, 197, 77, 191, 21, 176, 167, 192, 48, 98, 129,
            181, 216, 143, 32, 103, 17, 84, 19, 31, 77, 218, 48, 187, 0,
        ];
        assert_eq!(decompress(&quality_2), Some(runs()));
        assert_eq!(decompress(&quality_11), Some(runs()));
    }

    #[test]
    fn output_limit() {
        assert!(decompress_with_limit(TEXT_QUALITY_11, TEXT.len()).is_some());
        assert_eq!(decompress_with_limit(TEXT_QUALITY_11, TEXT.len() - 1), None);
    }

    #[test]
    fn truncated_streams_fail_cleanly() {
        for length in 0..TEXT_QUALITY_11.len() {
            assert_eq!(decompress(&TEXT_QUALITY_11[..length]), None);
        }
    }

    #[test]
    fn corrupt_streams_do_not_panic() {
        for index in 0..TEXT_QUALITY_5.len() {
            for bit in 0..8 {
                let mut stream = TEXT_QUALITY_5.to_vec();
                stream[index] ^= 1 << bit;
                let _ = decompress_with_limit(&stream, 1 << 20);
            }
        }
    }
}
