//! Video and sound for media elements, played by the system's AVFoundation in a program of its
//! own: `wavelength-media`, one for each element that plays, kept from writing files and from
//! starting others.
//!
//! The program fetches and plays what it is given, sound and all, and hands back pictures made
//! no larger than the element shows them. Only the latest picture is kept, so that a page that
//! is slow to draw drops frames rather than falling behind. The time each picture is of comes
//! with it, and is not needed: what the program says of the time is.

use std::io::{BufReader, Read, Write};
use std::path::PathBuf;
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::mpsc::{Receiver, channel};
use std::sync::{Arc, Mutex, PoisonError};

use crate::image::Image;

/// Set this to the program that plays media, in the place of the one next to the browser.
pub const PLAYER_ENV: &str = "WAVELENGTH_MEDIA";
const PLAYER: &str = "wavelength-media";
const SANDBOX: &str = "/usr/bin/sandbox-exec";
const LIMITS: &str = "(version 1)(allow default)(deny file-write*)(deny process-fork)";
/// The most pixels a frame may have.
const MOST: usize = 16_000_000;

/// A picture of the video.
pub struct Frame {
    pub image: Image,
}

/// Media that is playing, or ready to.
pub struct Player {
    child: Child,
    input: ChildStdin,
    said: Receiver<String>,
    frame: Arc<Mutex<Option<Frame>>>,
}

impl Drop for Player {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

fn program() -> Option<PathBuf> {
    let program = match std::env::var_os(PLAYER_ENV) {
        Some(path) => PathBuf::from(path),
        None => std::env::current_exe().ok()?.with_file_name(PLAYER),
    };
    program.is_file().then_some(program)
}

/// Whether media can be played here at all.
pub fn available() -> bool {
    program().is_some()
}

impl Player {
    /// Starts playing nothing yet: opens what is at `address`, to be played when asked.
    pub fn open(address: &str) -> Option<Self> {
        let program = program()?;
        let mut command = match std::path::Path::new(SANDBOX).exists() {
            true => {
                let mut command = Command::new(SANDBOX);
                command.args(["-p", LIMITS]).arg(program);
                command
            }
            false => Command::new(program),
        };
        let mut child = command
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .ok()?;
        let input = child.stdin.take()?;
        let output = child.stdout.take()?;
        let (sender, said) = channel();
        let frame = Arc::new(Mutex::new(None));
        let latest = Arc::clone(&frame);
        std::thread::spawn(move || {
            let mut output = BufReader::new(output);
            let mut kind = [0u8; 1];
            while output.read_exact(&mut kind).is_ok() {
                match kind[0] {
                    b'E' => {
                        let mut length = [0u8; 4];
                        if output.read_exact(&mut length).is_err() {
                            break;
                        }
                        let mut line = vec![0u8; u32::from_be_bytes(length) as usize];
                        if output.read_exact(&mut line).is_err()
                            || sender
                                .send(String::from_utf8_lossy(&line).into_owned())
                                .is_err()
                        {
                            break;
                        }
                    }
                    b'F' => {
                        let mut head = [0u8; 16];
                        if output.read_exact(&mut head).is_err() {
                            break;
                        }
                        let width = u32::from_be_bytes([head[0], head[1], head[2], head[3]]);
                        let height = u32::from_be_bytes([head[4], head[5], head[6], head[7]]);
                        let count = width as usize * height as usize;
                        if count == 0 || count > MOST {
                            break;
                        }
                        let mut pixels = vec![0u8; count * 4];
                        if output.read_exact(&mut pixels).is_err() {
                            break;
                        }
                        let frame = Frame {
                            image: Image::from_rgba(width, height, pixels),
                        };
                        *latest.lock().unwrap_or_else(PoisonError::into_inner) = Some(frame);
                    }
                    _ => break,
                }
            }
        });
        let mut player = Self {
            child,
            input,
            said,
            frame,
        };
        // Addresses never hold tabs or line breaks, and one that does is not sent whole.
        let address = address.replace(['\t', '\n', '\r'], "");
        player.tell(&format!("open\t{address}"));
        Some(player)
    }

    /// Tells the program something: `play`, `pause`, `seek`, `volume`, `muted`, `loop`,
    /// `rate` or `size`, with what goes with it.
    pub fn tell(&mut self, line: &str) {
        let line = line.replace(['\n', '\r'], "");
        let _ = writeln!(self.input, "{line}").and_then(|()| self.input.flush());
    }

    /// What the program has said since this was last asked.
    pub fn news(&self) -> Vec<String> {
        self.said.try_iter().collect()
    }

    /// The latest picture, once each.
    pub fn take_frame(&self) -> Option<Frame> {
        self.frame
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .take()
    }
}
