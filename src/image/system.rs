//! Pictures the engine's own decoders do not read, such as AVIF and HEIC, decoded by the
//! system's ImageIO in a program of its own: `wavelength-picture`, kept from the network and
//! from writing files, and kept running for one picture after another. Several run at once
//! when pictures are decoded on several threads.

use std::io::{BufReader, Read, Write};
use std::path::PathBuf;
use std::process::{Child, ChildStdin, ChildStdout, Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, PoisonError};

use super::Image;

type Outcome<T> = std::result::Result<T, &'static str>;

/// Set this to the program that decodes pictures, in the place of the one next to the browser.
pub const DECODER_ENV: &str = "WAVELENGTH_PICTURE";
const DECODER: &str = "wavelength-picture";
const SANDBOX: &str = "/usr/bin/sandbox-exec";
const LIMITS: &str =
    "(version 1)(allow default)(deny network*)(deny file-write*)(deny process-fork)";
/// The most pixels a picture may have.
const MOST: usize = 40_000_000;

/// The program while it runs.
struct Decoder(Child, ChildStdin, BufReader<ChildStdout>);

impl Drop for Decoder {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

/// The programs that are running and not decoding anything.
static IDLE: Mutex<Vec<Decoder>> = Mutex::new(Vec::new());
/// Whether the program could not be run, so that it is not tried for every picture.
static MISSING: AtomicBool = AtomicBool::new(false);

/// Whether these are the bytes of a picture in the HEIF container, as AVIF and HEIC are.
pub(super) fn is_heif(bytes: &[u8]) -> bool {
    let brand = bytes.get(8..12).unwrap_or_default();
    bytes.get(4..8) == Some(b"ftyp")
        && matches!(
            brand,
            b"avif" | b"avis" | b"heic" | b"heix" | b"hevc" | b"mif1" | b"msf1"
        )
}

fn program() -> Option<PathBuf> {
    let program = match std::env::var_os(DECODER_ENV) {
        Some(path) => PathBuf::from(path),
        None => std::env::current_exe().ok()?.with_file_name(DECODER),
    };
    program.is_file().then_some(program)
}

fn start() -> Option<Decoder> {
    let Some(program) = program() else {
        MISSING.store(true, Ordering::Relaxed);
        return None;
    };
    let mut command = match std::path::Path::new(SANDBOX).exists() {
        true => {
            let mut command = Command::new(SANDBOX);
            command.args(["-p", LIMITS]).arg(program);
            command
        }
        false => Command::new(program),
    };
    let started = command
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn();
    let Ok(mut child) = started else {
        MISSING.store(true, Ordering::Relaxed);
        return None;
    };
    match (child.stdin.take(), child.stdout.take()) {
        (Some(input), Some(output)) => Some(Decoder(child, input, BufReader::new(output))),
        _ => {
            let _ = child.kill();
            let _ = child.wait();
            MISSING.store(true, Ordering::Relaxed);
            None
        }
    }
}

/// Decodes a picture with the system's decoders.
pub(super) fn decode(bytes: &[u8]) -> Outcome<Image> {
    const MISSING_PROGRAM: &str = "there is no program to decode this kind of picture";
    if MISSING.load(Ordering::Relaxed) {
        return Err(MISSING_PROGRAM);
    }
    let idle = IDLE.lock().unwrap_or_else(PoisonError::into_inner).pop();
    let Some(mut decoder) = idle.or_else(start) else {
        return Err(MISSING_PROGRAM);
    };
    // A program that fails is dropped, which stops it, so that nothing it was in the middle
    // of saying is taken for its next answer. One that answers is kept for the next picture.
    let decoded = ask(&mut decoder, bytes);
    if decoded.is_ok() {
        IDLE.lock()
            .unwrap_or_else(PoisonError::into_inner)
            .push(decoder);
    }
    decoded.and_then(|image| image)
}

/// Asks a program for the pixels of a picture. The outer error is the program's, which then
/// cannot be asked again; the inner one is the picture's.
fn ask(decoder: &mut Decoder, bytes: &[u8]) -> Outcome<Outcome<Image>> {
    let Decoder(_, input, output) = decoder;
    let asked = input
        .write_all(&(bytes.len() as u64).to_be_bytes())
        .and_then(|()| input.write_all(bytes))
        .and_then(|()| input.flush());
    let mut head = [0u8; 8];
    let answered = asked.and_then(|()| output.read_exact(&mut head));
    if answered.is_err() {
        return Err("the program that decodes pictures stopped");
    }
    let width = u32::from_be_bytes([head[0], head[1], head[2], head[3]]);
    let height = u32::from_be_bytes([head[4], head[5], head[6], head[7]]);
    let count = width as usize * height as usize;
    if count == 0 {
        return Ok(Err("the picture could not be read"));
    }
    if count > MOST {
        return Err("the picture is too large");
    }
    let mut pixels = vec![0u8; count * 4];
    if output.read_exact(&mut pixels).is_err() {
        return Err("the program that decodes pictures stopped");
    }
    Ok(Ok(Image::from_rgba(width, height, pixels)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn heif_pictures_are_known_by_their_brand() {
        let avif = [
            0, 0, 0, 28, b'f', b't', b'y', b'p', b'a', b'v', b'i', b'f', 0, 0,
        ];
        assert!(is_heif(&avif));
        assert!(!is_heif(b"\x00\x00\x00\x1cftypisom"));
        assert!(!is_heif(b"GIF89a"));
    }
}
