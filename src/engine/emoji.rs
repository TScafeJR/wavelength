//! Emoji: the pictures inside the system's colour font, read from disk one at a time.

use std::cell::RefCell;
use std::collections::HashMap;
use std::fs::File;
use std::io::{Read, Seek, SeekFrom};
use std::rc::Rc;

use super::media::Media;

const PATH: &str = "/System/Library/Fonts/Apple Color Emoji.ttc";
/// Tables that are large and of no use here. Of the pictures only one at a time is read.
const SKIPPED: [&[u8; 4]; 5] = [b"sbix", b"morx", b"bgcl", b"cntr", b"DSIG"];
const MAX_PICTURE: u64 = 4 * 1024 * 1024;

/// A picture of a glyph, and where it goes.
#[derive(Debug, Clone)]
pub struct Emoji {
    /// The picture.
    pub picture: Rc<Media>,
    /// What to multiply pixels of it by, in text of a size of one pixel.
    pub unit: f32,
    /// How far the left edge is from the start of the glyph, in pixels of the picture.
    pub left: f32,
}

type Kept = HashMap<(usize, u16), Option<(Rc<Media>, f32)>>;

/// The pictures of a colour font.
#[derive(Debug)]
pub struct EmojiFont {
    file: RefCell<File>,
    /// The size each set of pictures is made for, and where it starts.
    strikes: Vec<(u16, u64)>,
    kept: RefCell<Kept>,
}

/// Opens the system's colour font: the pictures, and the font without them.
pub fn open() -> Option<(EmojiFont, Vec<u8>)> {
    let mut file = File::open(PATH).ok()?;
    let mut read = |at: u64, length: usize| -> Option<Vec<u8>> {
        let mut bytes = vec![0; length];
        file.seek(SeekFrom::Start(at)).ok()?;
        file.read_exact(&mut bytes).ok()?;
        Some(bytes)
    };
    let long = |bytes: &[u8], at: usize| -> Option<u32> {
        Some(u32::from_be_bytes(bytes.get(at..at + 4)?.try_into().ok()?))
    };
    let head = read(0, 16)?;
    let start = match head.starts_with(b"ttcf") {
        true => u64::from(long(&head, 12)?),
        false => 0,
    };
    let head = read(start, 12)?;
    let count = usize::from(u16::from_be_bytes([head[4], head[5]]));
    let directory = read(start + 12, count * 16)?;
    let mut tables: Vec<([u8; 4], Vec<u8>)> = Vec::new();
    let mut sbix = None;
    for record in directory.chunks_exact(16) {
        let tag = [record[0], record[1], record[2], record[3]];
        let (at, length) = (u64::from(long(record, 8)?), long(record, 12)? as usize);
        if tag == *b"sbix" {
            sbix = Some(at);
        }
        if !SKIPPED.contains(&&tag) && length < 1 << 22 {
            tables.push((tag, read(at, length)?));
        }
    }
    let sbix = sbix?;
    let head = read(sbix, 8)?;
    let offsets = read(sbix + 8, (long(&head, 4)? as usize).min(64) * 4)?;
    let mut strikes = Vec::new();
    for offset in offsets.chunks_exact(4) {
        let at = sbix + u64::from(long(offset, 0)?);
        let size = read(at, 2)?;
        strikes.push((u16::from_be_bytes([size[0], size[1]]), at));
    }
    strikes.sort_unstable();
    // The other tables, put together again as a font of their own.
    let mut font = head_of(tables.len());
    let mut at = 12 + tables.len() * 16;
    for (tag, data) in &tables {
        font.extend(tag);
        font.extend([0; 4]);
        font.extend((at as u32).to_be_bytes());
        font.extend((data.len() as u32).to_be_bytes());
        at += data.len().next_multiple_of(4);
    }
    for (_, data) in &tables {
        font.extend(data);
        font.resize(font.len().next_multiple_of(4), 0);
    }
    let pictures = EmojiFont {
        file: RefCell::new(file),
        strikes,
        kept: RefCell::default(),
    };
    Some((pictures, font))
}

fn head_of(count: usize) -> Vec<u8> {
    let mut head = vec![0, 1, 0, 0];
    head.extend((count as u16).to_be_bytes());
    head.extend([0; 6]);
    head
}

impl EmojiFont {
    /// The picture of a glyph, for text of the given size in pixels.
    pub fn picture(&self, glyph: u16, size: f32) -> Option<Emoji> {
        let strike = self
            .strikes
            .iter()
            .position(|(made_for, _)| f32::from(*made_for) >= size)
            .unwrap_or(self.strikes.len().checked_sub(1)?);
        let mut kept = self.kept.borrow_mut();
        let found = kept
            .entry((strike, glyph))
            .or_insert_with(|| self.read(strike, glyph));
        let (picture, left) = found.clone()?;
        Some(Emoji {
            picture,
            unit: 1.0 / f32::from(self.strikes[strike].0.max(1)),
            left,
        })
    }

    fn read(&self, strike: usize, glyph: u16) -> Option<(Rc<Media>, f32)> {
        let at = self.strikes.get(strike)?.1;
        let mut file = self.file.borrow_mut();
        let mut offsets = [0; 8];
        file.seek(SeekFrom::Start(at + 4 + 4 * u64::from(glyph)))
            .ok()?;
        file.read_exact(&mut offsets).ok()?;
        let [a, b, c, d, e, f, g, h] = offsets;
        let start = u64::from(u32::from_be_bytes([a, b, c, d]));
        let end = u64::from(u32::from_be_bytes([e, f, g, h]));
        let length = end.checked_sub(start)?;
        if !(9..MAX_PICTURE).contains(&length) {
            return None;
        }
        let mut data = vec![0; length as usize];
        file.seek(SeekFrom::Start(at + start)).ok()?;
        file.read_exact(&mut data).ok()?;
        let left = f32::from(i16::from_be_bytes([data[0], data[1]]));
        if &data[4..8] != b"png " {
            return None;
        }
        Some((Rc::new(Media::decode(&data[8..])?), left))
    }
}

/// How large the system draws emoji in text of a size: small ones stand out more.
pub fn shown_size(size: f32) -> f32 {
    match size {
        ..16.0 => size * 1.25,
        16.0..24.0 => 20.0 + (size - 16.0) / 2.0,
        _ => size,
    }
}

/// Whether a character is a picture unless something else is asked for.
pub fn is_emoji(c: char) -> bool {
    matches!(c as u32,
        0x1F004 | 0x1F0CF | 0x1F18E | 0x1F191..=0x1F19A | 0x1F1E6..=0x1F1FF | 0x1F201 | 0x1F21A
        | 0x1F22F | 0x1F232..=0x1F236 | 0x1F238..=0x1F23A | 0x1F250..=0x1F251
        | 0x1F300..=0x1F64F | 0x1F680..=0x1F6FF | 0x1F7E0..=0x1F7EB | 0x1F900..=0x1F9FF
        | 0x1FA70..=0x1FAFF | 0x231A..=0x231B | 0x23E9..=0x23EC | 0x23F0 | 0x23F3
        | 0x25FD..=0x25FE | 0x2614..=0x2615 | 0x2648..=0x2653 | 0x267F | 0x2693 | 0x26A1
        | 0x26AA..=0x26AB | 0x26BD..=0x26BE | 0x26C4..=0x26C5 | 0x26CE | 0x26D4 | 0x26EA
        | 0x26F2..=0x26F3 | 0x26F5 | 0x26FA | 0x26FD | 0x2705 | 0x270A..=0x270B | 0x2728
        | 0x274C | 0x274E | 0x2753..=0x2755 | 0x2757 | 0x2795..=0x2797 | 0x27B0 | 0x27BF
        | 0x2B1B..=0x2B1C | 0x2B50 | 0x2B55)
}
