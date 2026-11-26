//! Fonts that are installed on the computer, found by the names they give themselves.

use std::collections::HashMap;
use std::fs::File;
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::sync::OnceLock;

use crate::sfnt::FontFile;

/// A font in a file.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Place {
    path: PathBuf,
    index: u32,
}

#[derive(Debug, Default)]
struct Catalog {
    families: HashMap<String, Vec<Place>>,
    /// By full name and by PostScript name.
    faces: HashMap<String, Place>,
}

/// More than any collection holds, and deeper than fonts are kept.
const MAX_MEMBERS: u32 = 64;
const MAX_DEPTH: u32 = 5;
const MAX_NAMES: u32 = 1 << 20;

fn folders() -> Vec<PathBuf> {
    let mut folders: Vec<PathBuf> = [
        "/Library/Fonts",
        "/System/Library/Fonts",
        "/usr/share/fonts",
        "/usr/local/share/fonts",
        "C:\\Windows\\Fonts",
    ]
    .map(PathBuf::from)
    .to_vec();
    if let Some(home) = std::env::var_os("HOME").map(PathBuf::from) {
        for own in ["Library/Fonts", ".fonts", ".local/share/fonts"] {
            folders.insert(0, home.join(own));
        }
    }
    folders
}

fn catalog() -> &'static Catalog {
    static CATALOG: OnceLock<Catalog> = OnceLock::new();
    CATALOG.get_or_init(|| {
        let mut catalog = Catalog::default();
        for folder in folders() {
            visit(&folder, 0, &mut catalog);
        }
        catalog
    })
}

fn visit(folder: &Path, depth: u32, catalog: &mut Catalog) {
    let Ok(entries) = std::fs::read_dir(folder) else {
        return;
    };
    let mut paths: Vec<PathBuf> = entries.flatten().map(|entry| entry.path()).collect();
    paths.sort();
    for path in paths {
        let kind = path.extension().and_then(|kind| kind.to_str());
        let kind = kind.unwrap_or_default().to_ascii_lowercase();
        if matches!(kind.as_str(), "ttf" | "otf" | "ttc" | "otc") {
            let _ = read(&path, catalog);
        } else if depth < MAX_DEPTH && path.is_dir() {
            visit(&path, depth + 1, catalog);
        }
    }
}

/// Reads the names in a file, and nothing else of it.
fn read(path: &Path, catalog: &mut Catalog) -> Option<()> {
    let mut file = File::open(path).ok()?;
    let mut bytes = |at: u32, length: u32| -> Option<Vec<u8>> {
        let mut bytes = vec![0; length as usize];
        file.seek(SeekFrom::Start(at.into())).ok()?;
        file.read_exact(&mut bytes).ok()?;
        Some(bytes)
    };
    let long = |bytes: &[u8], at: usize| -> Option<u32> {
        Some(u32::from_be_bytes(bytes.get(at..at + 4)?.try_into().ok()?))
    };
    let head = bytes(0, 12)?;
    let starts: Vec<u32> = match head.starts_with(b"ttcf") {
        true => {
            let count = long(&head, 8)?.min(MAX_MEMBERS);
            let list = bytes(12, count * 4)?;
            (0..count as usize)
                .filter_map(|member| long(&list, member * 4))
                .collect()
        }
        false => vec![0],
    };
    for (index, start) in starts.into_iter().enumerate() {
        let head = bytes(start, 12)?;
        let count = u32::from(u16::from_be_bytes([head[4], head[5]]));
        let directory = bytes(start.checked_add(12)?, count * 16)?;
        let record = directory
            .chunks_exact(16)
            .find(|record| record.starts_with(b"name"))?;
        let length = long(record, 12)?;
        if length > MAX_NAMES {
            continue;
        }
        let table = bytes(long(record, 8)?, length)?;
        let names = FontFile::names_in(&table);
        let place = Place {
            path: path.to_owned(),
            index: index as u32,
        };
        let families = [Some(names.family), names.typographic_family];
        for family in families.into_iter().flatten() {
            // Names that start with a dot are the system's own business.
            if !family.is_empty() && !family.starts_with('.') {
                let places = catalog.families.entry(family.to_lowercase()).or_default();
                if !places.contains(&place) {
                    places.push(place.clone());
                }
            }
        }
        for face in [names.full, names.postscript] {
            if !face.is_empty() && !face.starts_with('.') {
                let known = catalog.faces.entry(face.to_lowercase());
                known.or_insert_with(|| place.clone());
            }
        }
    }
    Some(())
}

fn open(place: &Place) -> Option<FontFile> {
    FontFile::parse(std::fs::read(&place.path).ok()?, place.index)
}

/// The fonts of a family, whose name is in lower case.
pub fn family(name: &str) -> Vec<FontFile> {
    let places = catalog().families.get(name);
    places.into_iter().flatten().filter_map(open).collect()
}

/// The font with a full name or PostScript name.
pub fn face(name: &str) -> Option<FontFile> {
    open(catalog().faces.get(&name.to_lowercase())?)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_what_is_installed() {
        // Only where there are fonts at all.
        for (family_name, places) in catalog().families.iter().take(3) {
            assert!(!places.is_empty());
            assert!(!family(family_name).is_empty(), "{family_name}");
        }
        assert!(face("no font has this name").is_none());
        if Path::new("/System/Library/Fonts/Supplemental/Arial.ttf").exists() {
            assert!(face("Arial-BoldMT").is_some_and(|face| face.os2_weight() == 700));
            assert_eq!(family("arial").len(), 4);
        }
    }
}
