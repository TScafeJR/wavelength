//! Checks `sfnt` and `shape` against HarfBuzz and fontTools.
//!
//! The expectations in `tests/data/font_oracle.txt` come from
//! `tools/font_oracle.py`, which documents the line formats. Set
//! `WAVELENGTH_FONT_ORACLE` to a file generated with `--full` to check every
//! string, glyph and weight instead of the committed sample; run with
//! `--nocapture` to see the totals.

#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::collections::BTreeMap;

use wavelength::sfnt::{Face, FontFile, PathCommand};
use wavelength::shape::{Feature, shape};

/// Advances and offsets must be this close to HarfBuzz, in font units.
const SHAPE_TOLERANCE: f32 = 0.01;
/// Outline coordinates must be this close to HarfBuzz, in font units.
const OUTLINE_TOLERANCE: f32 = 0.01;
/// fontTools normalises axis values without rounding to 2.14, so its
/// unrounded advances sit a little off ours.
const UNROUNDED_TOLERANCE: f32 = 0.05;

fn oracle() -> String {
    match std::env::var("WAVELENGTH_FONT_ORACLE") {
        Ok(path) => std::fs::read_to_string(path).unwrap(),
        Err(_) => include_str!("data/font_oracle.txt").to_string(),
    }
}

/// Loads a font by its key in the oracle: one of the three test fonts, or a
/// path with an optional `#N` collection index.
fn font(key: &str) -> FontFile {
    let name = match key {
        "publicsans" => "publicsans-ijwRs572Xtc6ZYQws9YVwnNGfJ7QwOk1.ttf",
        "syne" => "syne-8vIH7w4qzmVxm2BL9G78HEY.ttf",
        "dmmono" => "dmmono-aFTU7PB1QTsUX8KYthqQBK6PYK0.ttf",
        path => {
            let (path, index) = path.split_once('#').unwrap_or((path, "0"));
            let data = std::fs::read(path).unwrap();
            return FontFile::parse(data, index.parse().unwrap()).unwrap();
        }
    };
    let path = format!("{}/tests/data/fonts/{name}", env!("CARGO_MANIFEST_DIR"));
    FontFile::parse(std::fs::read(path).unwrap(), 0).unwrap()
}

/// Instances a font at axis settings such as `wght=600,opsz=17`, or `-`.
fn face(key: &str, instance: &str) -> Face {
    let coords: Vec<([u8; 4], f32)> = instance
        .split(',')
        .filter_map(|setting| setting.split_once('='))
        .map(|(tag, value)| (tag.as_bytes().try_into().unwrap(), value.parse().unwrap()))
        .collect();
    font(key).instance(&coords)
}

/// Lines of one kind, as tab-separated fields after the kind.
fn lines<'a>(oracle: &'a str, kind: &str) -> Vec<Vec<&'a str>> {
    oracle
        .lines()
        .map(|line| line.split('\t').collect::<Vec<_>>())
        .filter(|fields| fields[0] == kind)
        .map(|fields| fields[1..].to_vec())
        .collect()
}

/// The values of a field. Commas separate them, since long runs of digits with only spaces
/// between look like card numbers to tools that scan for personal data.
fn items(field: &str) -> impl Iterator<Item = &str> {
    field
        .split(|c: char| c == ',' || c.is_whitespace())
        .filter(|item| !item.is_empty())
}

fn numbers(field: &str) -> Vec<f32> {
    items(field).map(|n| n.parse().unwrap()).collect()
}

#[test]
fn axis_values_normalise_like_harfbuzz() {
    let oracle = oracle();
    let mut checked = 0;
    for fields in lines(&oracle, "C") {
        let file = font(fields[0]);
        for pair in items(fields[1]) {
            let (weight, coord) = pair.split_once(':').unwrap();
            let face = file.instance(&[(*b"wght", weight.parse().unwrap())]);
            let expected: i32 = coord.parse().unwrap();
            assert_eq!(
                face.normalized_coords(),
                [expected],
                "{} wght {weight}",
                fields[0]
            );
            checked += 1;
        }
    }
    println!("normalised coordinates: {checked} checked");
}

#[test]
fn advances_match_harfbuzz_and_fonttools() {
    let oracle = oracle();
    let mut checked = 0;
    for fields in lines(&oracle, "A") {
        let face = face(fields[0], fields[1]);
        let expected = numbers(fields[2]);
        assert_eq!(expected.len(), face.glyph_count() as usize);
        for (glyph, &advance) in expected.iter().enumerate() {
            let ours = face.hb_advance(glyph as u16);
            assert_eq!(ours, advance, "{} {} glyph {glyph}", fields[0], fields[1]);
            checked += 1;
        }
    }
    let mut worst = 0.0f32;
    for fields in lines(&oracle, "U") {
        let face = face(fields[0], fields[1]);
        for (glyph, &advance) in numbers(fields[2]).iter().enumerate() {
            let error = (face.advance(glyph as u16) - advance).abs();
            assert!(
                error <= UNROUNDED_TOLERANCE,
                "{} {} glyph {glyph}: off by {error}",
                fields[0],
                fields[1]
            );
            worst = worst.max(error);
            checked += 1;
        }
    }
    println!("advances: {checked} checked, worst unrounded error {worst}");
    assert!(checked > 0);
}

fn parse_path(field: &str) -> Vec<PathCommand> {
    let mut tokens = items(field);
    let mut path = Vec::new();
    while let Some(op) = tokens.next() {
        let mut n = || tokens.next().unwrap().parse::<f32>().unwrap();
        path.push(match op {
            "M" => PathCommand::MoveTo(n(), n()),
            "L" => PathCommand::LineTo(n(), n()),
            "Q" => PathCommand::QuadTo(n(), n(), n(), n()),
            "Z" => PathCommand::Close,
            other => panic!("unknown path op {other}"),
        });
    }
    path
}

fn path_numbers(command: &PathCommand) -> (u8, Vec<f32>) {
    match *command {
        PathCommand::MoveTo(x, y) => (0, vec![x, y]),
        PathCommand::LineTo(x, y) => (1, vec![x, y]),
        PathCommand::QuadTo(cx, cy, x, y) => (2, vec![cx, cy, x, y]),
        PathCommand::Close => (3, vec![]),
    }
}

#[test]
fn outlines_match_harfbuzz() {
    let oracle = oracle();
    let mut faces: BTreeMap<(String, String), Face> = BTreeMap::new();
    let mut worst: BTreeMap<(String, String), (usize, usize, f32)> = BTreeMap::new();
    for fields in lines(&oracle, "O") {
        let key = (fields[0].to_string(), fields[1].to_string());
        let face = faces
            .entry(key.clone())
            .or_insert_with(|| face(fields[0], fields[1]));
        let glyph: u16 = fields[2].parse().unwrap();
        let expected = parse_path(fields.get(3).copied().unwrap_or(""));
        let ours = face.outline(glyph).to_path();
        let entry = worst.entry(key.clone()).or_insert((0, 0, 0.0));
        entry.0 += 1;
        let mut error = if ours.len() == expected.len() {
            0.0f32
        } else {
            f32::INFINITY
        };
        for (a, b) in ours.iter().zip(&expected) {
            let (kind_a, values_a) = path_numbers(a);
            let (kind_b, values_b) = path_numbers(b);
            if kind_a != kind_b {
                error = f32::INFINITY;
            }
            for (x, y) in values_a.iter().zip(&values_b) {
                error = error.max((x - y).abs());
            }
        }
        if error > OUTLINE_TOLERANCE {
            if entry.1 < 3 {
                println!("MISMATCH {key:?} glyph {glyph}: off by {error}");
            }
            entry.1 += 1;
        } else {
            entry.2 = entry.2.max(error);
        }
    }
    for ((font, instance), (glyphs, bad, error)) in &worst {
        println!(
            "outlines: {font} {instance}: {glyphs} glyphs, {bad} mismatches, max error {error}"
        );
    }
    assert!(!worst.is_empty());
    assert!(worst.values().all(|&(_, bad, _)| bad == 0));
}

fn parse_features(field: &str) -> Vec<Feature> {
    if field == "-" {
        return Vec::new();
    }
    field
        .split(',')
        .map(|setting| {
            let (tag, value) = setting.split_once('=').unwrap();
            Feature {
                tag: tag.as_bytes().try_into().unwrap(),
                value: value.parse().unwrap(),
            }
        })
        .collect()
}

#[test]
fn shaping_matches_harfbuzz() {
    let oracle = oracle();
    let mut faces: BTreeMap<(String, String), Face> = BTreeMap::new();
    let (mut strings, mut glyphs, mut mismatches) = (0, 0, 0);
    let (mut kerned, mut substituted) = (0, 0);
    let mut per_font: BTreeMap<String, (usize, usize)> = BTreeMap::new();
    let mut worst = 0.0f32;
    for fields in lines(&oracle, "S") {
        let key = (fields[0].to_string(), fields[1].to_string());
        let face = faces
            .entry(key.clone())
            .or_insert_with(|| face(fields[0], fields[1]));
        let features = parse_features(fields[2]);
        let text: String = items(fields[3])
            .map(|code| char::from_u32(u32::from_str_radix(code, 16).unwrap()).unwrap())
            .collect();
        let expected: Vec<Vec<f32>> = items(fields.get(4).copied().unwrap_or(""))
            .map(|glyph| glyph.split(':').map(|n| n.parse().unwrap()).collect())
            .collect();
        let ours = shape(face, &text, &features);
        strings += 1;
        glyphs += expected.len();

        let mut same = ours.len() == expected.len();
        let mut string_kerned = false;
        for (glyph, want) in ours.iter().zip(&expected) {
            same &= f32::from(glyph.glyph) == want[0] && glyph.cluster as f32 == want[1];
            // Offsets are left out of the oracle when both are zero.
            let offset = |i: usize| want.get(i).copied().unwrap_or(0.0);
            let errors = [
                glyph.x_advance - want[2],
                glyph.x_offset - offset(3),
                glyph.y_offset - offset(4),
            ];
            for error in errors {
                same &= error.abs() <= SHAPE_TOLERANCE;
                if ours.len() == expected.len() {
                    worst = worst.max(error.abs());
                }
            }
            string_kerned |= glyph.x_advance != face.hb_advance(glyph.glyph);
        }
        kerned += usize::from(string_kerned);
        let plain: Vec<u16> = text
            .chars()
            .map(|c| face.glyph_id(c).unwrap_or(0))
            .collect();
        let shaped: Vec<u16> = ours.iter().map(|g| g.glyph).collect();
        substituted += usize::from(plain != shaped);
        let tally = per_font.entry(fields[0].to_string()).or_insert((0, 0));
        tally.0 += 1;
        if !same {
            mismatches += 1;
            tally.1 += 1;
            if tally.1 <= 3 {
                println!("MISMATCH {key:?} {} {text:?}", fields[2]);
                for (i, want) in expected.iter().enumerate() {
                    let got = ours.get(i).map(|g| {
                        let numbers = [g.x_advance, g.x_offset, g.y_offset];
                        (g.glyph, g.cluster, numbers)
                    });
                    println!("  want {want:?} got {got:?}");
                }
            }
        }
    }
    for (font, (strings, mismatches)) in &per_font {
        println!("shaping: {font}: {strings} strings, {mismatches} mismatches");
    }
    println!(
        "shaping: {strings} strings, {glyphs} glyphs, {mismatches} mismatches, \
         max error {worst}; {kerned} strings kerned, {substituted} with substitutions"
    );
    assert!(strings > 0);
    assert_eq!(mismatches, 0);
}
