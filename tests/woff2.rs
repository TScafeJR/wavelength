//! Decodes real WOFF2 fonts and checks the result against values taken from
//! fontTools decoding the same files.

#![allow(clippy::expect_used, reason = "a test should fail loudly")]

use wavelength::font::Font;
use wavelength::woff2;

const DM_MONO: &[u8] = include_bytes!("data/dm-mono.woff2");
const PUBLIC_SANS: &[u8] = include_bytes!("data/public-sans-variable.woff2");
/// DM Mono re-encoded with a transformed `hmtx`, hinting and overlap flags.
const DM_MONO_HINTED: &[u8] = include_bytes!("data/dm-mono-hinted.woff2");

fn u16_at(data: &[u8], at: usize) -> u16 {
    u16::from_be_bytes([data[at], data[at + 1]])
}

fn i16_at(data: &[u8], at: usize) -> i32 {
    i32::from(u16_at(data, at) as i16)
}

fn u32_at(data: &[u8], at: usize) -> u32 {
    u32::from_be_bytes([data[at], data[at + 1], data[at + 2], data[at + 3]])
}

fn checksum(data: &[u8]) -> u32 {
    data.chunks(4).fold(0u32, |sum, chunk| {
        let mut word = [0; 4];
        word[..chunk.len()].copy_from_slice(chunk);
        sum.wrapping_add(u32::from_be_bytes(word))
    })
}

/// Checks the table directory and returns every tag with its data.
fn tables(font: &[u8]) -> Vec<(String, &[u8])> {
    assert_eq!(u32_at(font, 0), 0x0001_0000);
    assert_eq!(checksum(font), 0xb1b0_afba, "whole-file checksum");
    let count = usize::from(u16_at(font, 4));
    let mut tables = Vec::new();
    for index in 0..count {
        let record = &font[12 + index * 16..28 + index * 16];
        let tag = String::from_utf8_lossy(&record[..4]).into_owned();
        let (offset, length) = (u32_at(record, 8) as usize, u32_at(record, 12) as usize);
        assert_eq!(offset % 4, 0, "{tag} is aligned");
        let data = &font[offset..offset + length];
        let mut summed = data.to_vec();
        if tag == "head" {
            summed[8..12].fill(0);
        }
        assert_eq!(checksum(&summed), u32_at(record, 4), "{tag} checksum");
        tables.push((tag, data));
    }
    assert!(
        tables.windows(2).all(|pair| pair[0].0 < pair[1].0),
        "sorted directory"
    );
    tables
}

fn table<'a>(tables: &[(String, &'a [u8])], tag: &str) -> &'a [u8] {
    tables
        .iter()
        .find(|(name, _)| name == tag)
        .expect("table is present")
        .1
}

/// Hashes every glyph's outline and metrics the same way the oracle script did.
fn outline_hash(tables: &[(String, &[u8])]) -> (usize, u32) {
    let (glyf, loca, hmtx) = (
        table(tables, "glyf"),
        table(tables, "loca"),
        table(tables, "hmtx"),
    );
    let long = u16_at(table(tables, "head"), 50) != 0;
    let glyph_count = usize::from(u16_at(table(tables, "maxp"), 4));
    let metric_count = usize::from(u16_at(table(tables, "hhea"), 34));
    assert_eq!(loca.len(), (glyph_count + 1) * if long { 4 } else { 2 });
    let offset = |glyph: usize| {
        if long {
            u32_at(loca, glyph * 4) as usize
        } else {
            usize::from(u16_at(loca, glyph * 2)) * 2
        }
    };
    let mut hash = 0u32;
    let mut add = |value: i32| hash = hash.wrapping_mul(31).wrapping_add(value as u32);
    for glyph in 0..glyph_count {
        let (start, end) = (offset(glyph), offset(glyph + 1));
        assert!(start <= end && end <= glyf.len());
        if start == end {
            add(0);
            continue;
        }
        let data = &glyf[start..end];
        let contours = i16_at(data, 0);
        add(contours);
        for edge in 0..4 {
            add(i16_at(data, 2 + edge * 2));
        }
        if contours > 0 {
            let contours = contours as usize;
            let mut points = 0;
            for contour in 0..contours {
                points = usize::from(u16_at(data, 10 + contour * 2)) + 1;
                add(points as i32 - 1);
            }
            let hinting = usize::from(u16_at(data, 10 + contours * 2));
            let mut at = 12 + contours * 2 + hinting;
            let mut flags = Vec::new();
            while flags.len() < points {
                let flag = data[at];
                at += 1;
                let mut times = 1;
                if flag & 8 != 0 {
                    times += usize::from(data[at]);
                    at += 1;
                }
                flags.extend(std::iter::repeat_n(flag, times));
            }
            let mut read_axis = |short: u8, same: u8| {
                let mut value = 0;
                let mut values = Vec::new();
                for &flag in &flags {
                    if flag & short != 0 {
                        let delta = i32::from(data[at]);
                        at += 1;
                        value += if flag & same != 0 { delta } else { -delta };
                    } else if flag & same == 0 {
                        value += i16_at(data, at);
                        at += 2;
                    }
                    values.push(value);
                }
                values
            };
            let xs = read_axis(0x02, 0x10);
            let ys = read_axis(0x04, 0x20);
            assert!(at <= data.len());
            for index in 0..points {
                add(xs[index]);
                add(ys[index]);
                add(i32::from(flags[index] & 0x41));
            }
            add(hinting as i32);
        }
        let metric = glyph.min(metric_count - 1);
        add(i32::from(u16_at(hmtx, metric * 4)));
        add(if glyph < metric_count {
            i16_at(hmtx, glyph * 4 + 2)
        } else {
            i16_at(hmtx, metric_count * 4 + (glyph - metric_count) * 2)
        });
    }
    (glyph_count, hash)
}

fn tags(tables: &[(String, &[u8])]) -> String {
    tables
        .iter()
        .map(|(tag, _)| tag.as_str())
        .collect::<Vec<_>>()
        .join(" ")
}

#[test]
fn recognises_the_signature() {
    assert!(woff2::is_woff2(DM_MONO));
    assert!(!woff2::is_woff2(b"\0\x01\0\0 not a web font"));
    assert!(!woff2::is_woff2(b"wOF"));
}

#[test]
fn static_font_matches_the_oracle() {
    let font = woff2::decode(DM_MONO).expect("font decodes");
    let tables = tables(&font);
    assert_eq!(
        tags(&tables),
        "GDEF GPOS GSUB OS/2 cmap gasp glyf head hhea hmtx loca maxp name post"
    );
    assert_eq!(outline_hash(&tables), (199, 964_435_047));
}

#[test]
fn variable_font_matches_the_oracle() {
    let font = woff2::decode(PUBLIC_SANS).expect("font decodes");
    let tables = tables(&font);
    assert_eq!(
        tags(&tables),
        "GDEF GPOS GSUB HVAR OS/2 STAT avar cmap fvar gasp glyf gvar head hhea hmtx loca maxp \
         name post"
    );
    assert_eq!(outline_hash(&tables), (141, 4_141_219_881));
}

#[test]
fn transformed_hmtx_and_hinting_match_the_oracle() {
    let font = woff2::decode(DM_MONO_HINTED).expect("font decodes");
    assert_eq!(outline_hash(&tables(&font)), (199, 1_242_460_189));
}

#[test]
fn decoded_font_loads_in_the_engine() {
    let decoded = woff2::decode(DM_MONO).expect("font decodes");
    let font = Font::parse(decoded).expect("engine accepts the font");
    assert_ne!(font.glyph_id('A'), 0);
    assert!(font.advance(font.glyph_id('A'), 16.0) > 0.0);
}

#[test]
fn rejects_other_data() {
    assert_eq!(woff2::decode(b""), None);
    assert_eq!(woff2::decode(b"wOF2"), None);
    let sfnt = woff2::decode(DM_MONO).expect("font decodes");
    assert_eq!(woff2::decode(&sfnt), None);
    let mut collection = DM_MONO.to_vec();
    collection[4..8].copy_from_slice(b"ttcf");
    assert_eq!(woff2::decode(&collection), None);
}

#[test]
fn damaged_files_do_not_panic() {
    for length in (0..DM_MONO_HINTED.len()).step_by(61) {
        let _ = woff2::decode(&DM_MONO_HINTED[..length]);
    }
    for index in (0..DM_MONO_HINTED.len()).step_by(13) {
        let mut damaged = DM_MONO_HINTED.to_vec();
        damaged[index] ^= 0x55;
        let _ = woff2::decode(&damaged);
    }
}
