//! Damaged fonts must never panic or hang the font layer: web fonts are
//! untrusted input. Each test font is corrupted in many reproducible ways and
//! then put through every public entry point.

#![allow(clippy::unwrap_used, clippy::expect_used)]

use wavelength::sfnt::FontFile;
use wavelength::shape::{Feature, shape};

const FONTS: [&str; 3] = [
    "publicsans-ijwRs572Xtc6ZYQws9YVwnNGfJ7QwOk1.ttf",
    "syne-8vIH7w4qzmVxm2BL9G78HEY.ttf",
    "dmmono-aFTU7PB1QTsUX8KYthqQBK6PYK0.ttf",
];
const TEXT: &str = "Office waffle AV To. 1\u{2044}2 $1,234 \u{e9}\u{2009}\u{2014}";

/// A small deterministic generator, so failures reproduce.
struct Random(u64);

impl Random {
    fn next(&mut self) -> u64 {
        self.0 = self
            .0
            .wrapping_mul(6364136223846793005)
            .wrapping_add(1442695040888963407);
        self.0 >> 33
    }

    fn below(&mut self, limit: usize) -> usize {
        (self.next() % limit.max(1) as u64) as usize
    }
}

/// The byte range of a table, read straight from the directory.
fn table_range(data: &[u8], tag: &[u8; 4]) -> Option<(usize, usize)> {
    let count = u16::from_be_bytes([data[4], data[5]]) as usize;
    (0..count)
        .map(|i| &data[12 + 16 * i..28 + 16 * i])
        .find_map(|record| {
            let word =
                |at: usize| u32::from_be_bytes(record[at..at + 4].try_into().unwrap()) as usize;
            (&record[..4] == tag).then(|| (word(8), word(12)))
        })
}

fn exercise(data: Vec<u8>) {
    let Some(file) = FontFile::parse(data, 0) else {
        return;
    };
    let _ = (
        file.names(),
        file.axes(),
        file.os2_weight(),
        file.is_italic(),
    );
    let features = [Feature {
        tag: *b"tnum",
        value: 1,
    }];
    for face in [file.instance(&[]), file.instance(&[(*b"wght", 600.0)])] {
        let _ = face.metrics();
        for glyph in (0..face.glyph_count().min(400)).step_by(3) {
            let _ = (face.advance(glyph), face.outline(glyph).to_path());
        }
        let shaped = shape(&face, TEXT, &features);
        assert!(shaped.len() <= TEXT.len() * 64);
    }
}

#[test]
fn corrupted_tables_do_not_panic() {
    let tables: [&[u8; 4]; 12] = [
        b"GSUB", b"GPOS", b"GDEF", b"gvar", b"glyf", b"loca", b"cmap", b"hmtx", b"HVAR", b"avar",
        b"fvar", b"name",
    ];
    let mut random = Random(0x5EED);
    for name in FONTS {
        let path = format!("{}/tests/data/fonts/{name}", env!("CARGO_MANIFEST_DIR"));
        let original = std::fs::read(path).unwrap();
        for round in 0..240 {
            let mut data = original.clone();
            let tag = tables[round % tables.len()];
            let Some((offset, len)) = table_range(&original, tag) else {
                continue;
            };
            // Early bytes hold headers and offsets, where damage does the most.
            let reach = if round % 3 == 0 { len } else { len.min(600) };
            for _ in 0..1 + random.below(12) {
                let at = offset + random.below(reach);
                data[at] = match random.below(4) {
                    0 => 0x00,
                    1 => 0xFF,
                    _ => random.below(256) as u8,
                };
            }
            exercise(data);
        }
    }
}

#[test]
fn truncated_files_do_not_panic() {
    let mut random = Random(0xC0FFEE);
    for name in FONTS {
        let path = format!("{}/tests/data/fonts/{name}", env!("CARGO_MANIFEST_DIR"));
        let original = std::fs::read(path).unwrap();
        for _ in 0..40 {
            let keep = random.below(original.len());
            exercise(original[..keep].to_vec());
        }
        // Zeroing a tail keeps the directory valid but empties the tables.
        for _ in 0..40 {
            let mut data = original.clone();
            let from = random.below(original.len());
            data[from..].fill(0);
            exercise(data);
        }
    }
}
