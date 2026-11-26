//! WebP files: what is in them and how it is put together.

use super::movie::{Disposal, Frame, MAX_FRAMES, Reel, delay};
use super::{Image, check_size, vp8, vp8l};

type Outcome<T> = std::result::Result<T, &'static str>;

/// Goes through the parts of a file: the name and contents of each.
fn chunks(mut data: &[u8]) -> impl Iterator<Item = (&[u8], &[u8])> {
    std::iter::from_fn(move || {
        let size: [u8; 4] = data.get(4..8)?.try_into().ok()?;
        let size = u32::from_le_bytes(size) as usize;
        let (name, rest) = (&data[..4], &data[8..]);
        // One that breaks off is used as far as it goes.
        let body = &rest[..size.min(rest.len())];
        data = rest.get(size.checked_add(size % 2)?..).unwrap_or(&[]);
        Some((name, body))
    })
}

/// Decodes the picture of a WebP file, or the first of them.
pub(super) fn decode(data: &[u8]) -> Outcome<Image> {
    picture(&data[12..])
}

/// Reads where the frames of an animated WebP file are and when they are shown.
pub(super) fn reel(data: &[u8]) -> Outcome<Reel> {
    let mut reel = Reel {
        width: 0,
        height: 0,
        frames: Vec::new(),
        plays: None,
    };
    let start = data.as_ptr() as usize;
    for (name, body) in chunks(data.get(12..).ok_or("cut short")?) {
        let number = |at: usize, length: usize| {
            body.get(at..at + length).map_or(0, |bytes| {
                bytes
                    .iter()
                    .rev()
                    .fold(0, |value, &byte| value << 8 | usize::from(byte))
            })
        };
        match name {
            b"VP8X" => (reel.width, reel.height) = (number(4, 3) + 1, number(7, 3) + 1),
            b"ANIM" => {
                let plays = number(4, 2) as u32;
                reel.plays = (plays > 0).then_some(plays);
            }
            b"ANMF" if reel.frames.len() < MAX_FRAMES && body.len() > 16 => {
                let flags = body[15];
                reel.frames.push(Frame {
                    at: body.as_ptr() as usize - start,
                    area: (
                        number(0, 3) * 2,
                        number(3, 3) * 2,
                        number(6, 3) + 1,
                        number(9, 3) + 1,
                    ),
                    delay: delay(number(12, 3) as u32),
                    disposal: match flags & 1 {
                        1 => Disposal::Clear,
                        _ => Disposal::Keep,
                    },
                    blends: flags & 2 == 0,
                    clear: None,
                });
            }
            _ => {}
        }
    }
    Ok(reel)
}

/// Decodes one frame.
pub(super) fn frame(data: &[u8], frame: &Frame) -> Outcome<Image> {
    picture(data.get(frame.at + 16..).ok_or("cut short")?)
}

fn picture(data: &[u8]) -> Outcome<Image> {
    let mut alpha = None;
    let mut canvas = None;
    for (name, body) in chunks(data) {
        let number = |at: usize| {
            body.get(at..at + 3).map_or(0, |bytes| {
                usize::from(bytes[0]) | usize::from(bytes[1]) << 8 | usize::from(bytes[2]) << 16
            })
        };
        match name {
            b"VP8X" => canvas = Some((number(4) + 1, number(7) + 1)),
            b"ALPH" => alpha = Some(body),
            b"VP8L" => return vp8l::decode(body),
            b"VP8 " => {
                let size = body.get(6..10).ok_or("cut short")?;
                let side =
                    |at: usize| (usize::from(size[at]) | usize::from(size[at + 1]) << 8) & 0x3FFF;
                let opacity = alpha.and_then(|part| transparency(part, side(0), side(2)).ok());
                return vp8::decode(body, opacity.as_deref());
            }
            b"ANMF" => {
                let frame = picture(body.get(16..).ok_or("cut short")?)?;
                let (width, height) = canvas.unwrap_or((0, 0));
                return place(frame, (number(0) * 2, number(3) * 2), (width, height));
            }
            _ => {}
        }
    }
    Err("no picture")
}

/// Puts the first frame of an animation where it belongs.
fn place(
    frame: Image,
    (left, top): (usize, usize),
    (width, height): (usize, usize),
) -> Outcome<Image> {
    if (width, height) == (frame.width as usize, frame.height as usize) {
        return Ok(frame);
    }
    check_size(width, height)?;
    let mut out = Image::new(width as u32, height as u32, [0; 4]);
    for y in 0..frame.height {
        for x in 0..frame.width {
            let (to_x, to_y) = (left + x as usize, top + y as usize);
            if let Some(pixel) = frame.pixel(x, y).filter(|_| to_x < width && to_y < height) {
                let at = (to_y * width + to_x) * 4;
                out.pixels[at..at + 4].copy_from_slice(&pixel);
            }
        }
    }
    Ok(out)
}

/// The opacity of each pixel of a lossy picture.
fn transparency(data: &[u8], width: usize, height: usize) -> Outcome<Vec<u8>> {
    check_size(width, height)?;
    let (&head, body) = data.split_first().ok_or("cut short")?;
    let mut out = match head & 3 {
        0 => body.get(..width * height).ok_or("cut short")?.to_vec(),
        1 => vp8l::decode_greens(body, width, height)?,
        _ => return Err("unknown compression"),
    };
    let filter = head >> 2 & 3;
    if filter == 0 {
        return Ok(out);
    }
    for at in 0..out.len() {
        let (x, y) = (at % width, at / width);
        let left = |out: &[u8]| out[at - 1];
        let above = |out: &[u8]| out[at - width];
        let guess = match (x, y, filter) {
            (0, 0, _) => 0,
            (_, 0, _) => left(&out),
            (0, _, _) => above(&out),
            (_, _, 1) => left(&out),
            (_, _, 2) => above(&out),
            _ => {
                let corner = i32::from(out[at - width - 1]);
                (i32::from(left(&out)) + i32::from(above(&out)) - corner).clamp(0, 255) as u8
            }
        };
        out[at] = out[at].wrapping_add(guess);
    }
    Ok(out)
}
