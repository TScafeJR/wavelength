//! Where the browser keeps things on this computer, and how it writes them.

use std::path::{Path, PathBuf};
use std::time::SystemTime;

/// Set this to a folder to keep things in, in the place of the usual one.
pub const DATA_ENV: &str = "WAVELENGTH_DATA";
/// Larger files are not read.
const MAX_FILE: u64 = 256 * 1024 * 1024;

/// The folder the browser keeps things in.
pub fn folder() -> Option<PathBuf> {
    if let Some(folder) = std::env::var_os(DATA_ENV) {
        return Some(folder.into());
    }
    let home = || std::env::var_os("HOME").map(PathBuf::from);
    if cfg!(target_os = "macos") {
        return Some(home()?.join("Library/Application Support/Wavelength"));
    }
    if cfg!(windows) {
        return Some(PathBuf::from(std::env::var_os("APPDATA")?).join("Wavelength"));
    }
    match std::env::var_os("XDG_DATA_HOME") {
        Some(data) => Some(PathBuf::from(data).join("wavelength")),
        None => Some(home()?.join(".local/share/wavelength")),
    }
}

/// Writes a file that only this person can read. Returns whether that went well.
pub fn store(path: &Path, text: &str) -> bool {
    use std::io::Write;
    // Written next to it first, so that the old file is there until the new one is whole.
    let fresh = path.with_extension(format!("{}.new", std::process::id()));
    let folder = path.parent().map(std::fs::create_dir_all);
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create(true).truncate(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
    let written = folder.is_none_or(|made| made.is_ok())
        && options
            .open(&fresh)
            .and_then(|mut file| file.write_all(text.as_bytes()))
            .is_ok()
        && std::fs::rename(&fresh, path).is_ok();
    if !written {
        let _ = std::fs::remove_file(&fresh);
    }
    written
}

/// Reads a file if it is not the one that was `seen`. Returns when it was written, and its text
/// if that can be read.
pub fn newer(path: &Path, seen: Option<SystemTime>) -> Option<(SystemTime, Option<String>)> {
    let about = std::fs::metadata(path).ok()?;
    let written = about.modified().ok()?;
    if seen == Some(written) {
        return None;
    }
    let text = match about.len() <= MAX_FILE {
        true => std::fs::read_to_string(path).ok(),
        false => None,
    };
    Some((written, text))
}

/// Where things that are downloaded go.
pub fn downloads() -> Option<PathBuf> {
    if let Some(folder) = std::env::var_os("WAVELENGTH_DOWNLOADS") {
        return Some(folder.into());
    }
    Some(PathBuf::from(std::env::var_os("HOME")?).join("Downloads"))
}

/// A name that is safe for a file: nothing that leads to another folder, nothing hidden, and
/// nothing that is not text.
pub fn safe_name(name: &str) -> String {
    let cleaned: String = name
        .chars()
        .map(|c| match c {
            '/' | '\\' | ':' | '\0'..='\u{1f}' | '\u{7f}' => '_',
            c => c,
        })
        .collect();
    let cleaned = cleaned.trim().trim_start_matches('.').trim();
    let mut cleaned: String = cleaned.chars().take(180).collect();
    if cleaned.is_empty() {
        cleaned = "download".to_owned();
    }
    cleaned
}

/// Saves something in the downloads under a name no file there has yet, marked as having come
/// from the internet, so that the system asks before it is opened. Returns where it went.
pub fn download(name: &str, bytes: &[u8]) -> Option<PathBuf> {
    let folder = downloads()?;
    std::fs::create_dir_all(&folder).ok()?;
    save_in(&folder, name, bytes)
}

/// Saves something in a folder that was chosen, as [`download`] does in the usual one.
pub fn download_in(folder: &Path, name: &str, bytes: &[u8]) -> Option<PathBuf> {
    save_in(folder, name, bytes)
}

/// A place on this computer as people write it, with `~` for their own folder.
pub fn shown(path: &Path) -> String {
    let path = path.to_string_lossy().into_owned();
    let home = std::env::var("HOME").unwrap_or_default();
    match path.strip_prefix(&home).filter(|_| !home.is_empty()) {
        Some(rest) => format!("~{rest}"),
        None => path,
    }
}

fn save_in(folder: &Path, name: &str, bytes: &[u8]) -> Option<PathBuf> {
    use std::io::Write;
    let name = safe_name(name);
    let (stem, ending) = match name.rfind('.').filter(|&at| at > 0) {
        Some(at) => (&name[..at], &name[at..]),
        None => (name.as_str(), ""),
    };
    for number in 0..1000 {
        let candidate = match number {
            0 => name.clone(),
            n => format!("{stem} ({n}){ending}"),
        };
        let path = folder.join(candidate);
        // Made anew, so that nothing is ever written over.
        let file = std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&path);
        let mut file = match file {
            Ok(file) => file,
            Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(_) => return None,
        };
        if file.write_all(bytes).is_err() {
            let _ = std::fs::remove_file(&path);
            return None;
        }
        if cfg!(target_os = "macos") {
            let now = SystemTime::now().duration_since(SystemTime::UNIX_EPOCH);
            let now = now.map_or(0, |since| since.as_secs());
            let mark = format!("0083;{now:x};Wavelength;");
            let _ = std::process::Command::new("/usr/bin/xattr")
                .args(["-w", "com.apple.quarantine", &mark])
                .arg(&path)
                .status();
        }
        return Some(path);
    }
    None
}

/// When a file was last written.
pub fn written(path: &Path) -> Option<SystemTime> {
    std::fs::metadata(path).ok()?.modified().ok()
}

/// A text without the signs that separate others.
pub fn pack(text: &str) -> String {
    text.replace('\\', "\\\\")
        .replace('\t', "\\t")
        .replace('\n', "\\n")
        .replace('\r', "\\r")
}

/// The text that was packed.
pub fn unpack(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut chars = text.chars();
    while let Some(c) = chars.next() {
        match c {
            '\\' => out.push(match chars.next() {
                Some('t') => '\t',
                Some('n') => '\n',
                Some('r') => '\r',
                Some(other) => other,
                None => '\\',
            }),
            c => out.push(c),
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn downloads_never_write_over_anything() {
        let folder = std::env::temp_dir().join(format!("wavelength-{}-saved", std::process::id()));
        let _ = std::fs::remove_dir_all(&folder);
        assert!(std::fs::create_dir_all(&folder).is_ok());
        assert!(std::fs::write(folder.join("a.txt"), "mine").is_ok());
        let saved = |name: &str| save_in(&folder, name, b"new");
        assert_eq!(saved("a.txt"), Some(folder.join("a (1).txt")));
        assert_eq!(saved("a.txt"), Some(folder.join("a (2).txt")));
        assert_eq!(saved("../a"), Some(folder.join("_a")));
        assert_eq!(
            std::fs::read_to_string(folder.join("a.txt"))
                .ok()
                .as_deref(),
            Some("mine")
        );
        let _ = std::fs::remove_dir_all(&folder);
    }

    #[test]
    fn packed_texts_come_back() {
        assert_eq!(safe_name("../../.ssh/x\0y"), "_.._.ssh_x_y");
        assert_eq!(safe_name(" ..."), "download");
        for text in ["", "a\tb\nc\r\\d", "\\t", "é\\\\n\n", "plain"] {
            let packed = pack(text);
            assert!(!packed.contains(['\t', '\n', '\r']));
            assert_eq!(unpack(&packed), text);
        }
    }
}
