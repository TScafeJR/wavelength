//! Checks `autohint` against FreeType's autohinter in light mode.
//!
//! The expectations in `tests/data/autohint_oracle.txt` come from
//! `tools/autohint_oracle.py`, which documents the line format. Set
//! `WAVELENGTH_AUTOHINT_ORACLE` to a file generated with `--full` to check
//! every glyph, weight and size instead of the committed sample; run with
//! `--nocapture` to see the totals.

#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::collections::BTreeMap;

use wavelength::autohint::Autohinter;
use wavelength::sfnt::{Face, FontFile};

fn oracle() -> (String, bool) {
    match std::env::var("WAVELENGTH_AUTOHINT_ORACLE") {
        Ok(path) => (std::fs::read_to_string(path).unwrap(), true),
        Err(_) => (include_str!("data/autohint_oracle.txt").to_string(), false),
    }
}

fn face(key: &str, instance: &str) -> Face {
    let name = match key {
        "publicsans" => "publicsans-ijwRs572Xtc6ZYQws9YVwnNGfJ7QwOk1.ttf",
        "syne" => "syne-8vIH7w4qzmVxm2BL9G78HEY.ttf",
        "dmmono" => "dmmono-aFTU7PB1QTsUX8KYthqQBK6PYK0.ttf",
        other => panic!("unknown font {other}"),
    };
    let path = format!("{}/tests/data/fonts/{name}", env!("CARGO_MANIFEST_DIR"));
    let file = FontFile::parse(std::fs::read(path).unwrap(), 0).unwrap();
    let coords: Vec<([u8; 4], f32)> = instance
        .split(',')
        .filter_map(|setting| setting.split_once('='))
        .map(|(tag, value)| (tag.as_bytes().try_into().unwrap(), value.parse().unwrap()))
        .collect();
    file.instance(&coords)
}

#[test]
fn hinted_outlines_match_freetype() {
    let (oracle, full) = oracle();
    let mut faces: BTreeMap<(String, String), (Face, Autohinter)> = BTreeMap::new();
    let (mut checked, mut wrong) = (0, 0);
    let mut examples = Vec::new();
    for line in oracle.lines() {
        let fields: Vec<&str> = line.split('\t').collect();
        if fields[0] != "H" {
            continue;
        }
        let key = (fields[1].to_string(), fields[2].to_string());
        let (face, hinter) = faces.entry(key).or_insert_with(|| {
            let face = face(fields[1], fields[2]);
            let hinter = Autohinter::new(&face);
            (face, hinter)
        });
        let size: f32 = fields[3].parse().unwrap();
        let glyph: u16 = fields[4].parse().unwrap();
        let numbers: Vec<i32> = fields[5].split(' ').map(|n| n.parse().unwrap()).collect();
        let expected: Vec<(i32, i32)> = numbers.chunks(2).map(|c| (c[0], c[1])).collect();
        let actual = hinter.hinted_points(face, glyph, size);
        checked += 1;
        if actual != expected {
            wrong += 1;
            if std::env::var("WAVELENGTH_AUTOHINT_DUMP").is_ok() {
                println!("W\t{}\t{}\t{size}\t{glyph}", fields[1], fields[2]);
            }
            if examples.len() < 20 {
                let detail = if actual.len() != expected.len() {
                    format!("{} points for {}", actual.len(), expected.len())
                } else {
                    let (ix, (a, e)) = actual
                        .iter()
                        .zip(&expected)
                        .enumerate()
                        .find(|(_, (a, e))| a != e)
                        .unwrap();
                    format!("point {ix} is {a:?}, FreeType has {e:?}")
                };
                examples.push(format!(
                    "{} {} {size}px glyph {glyph}: {detail}",
                    fields[1], fields[2]
                ));
            }
        }
    }
    println!("{checked} hinted outlines checked, {wrong} differ from FreeType");
    for example in &examples {
        println!("  {example}");
    }
    assert!(checked > 0);
    // The full run covers glyphs FreeType hints with scripts this port leaves
    // unhinted, so only the sample must match exactly.
    assert!(full || wrong == 0, "{wrong} of {checked} outlines differ");
}
