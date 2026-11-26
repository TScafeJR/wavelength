//! GIF: the first picture of the file.

use super::movie::{Disposal, Frame, MAX_FRAMES, Reel, delay};
use super::{Image, check_size};

type Outcome<T> = std::result::Result<T, &'static str>;

struct Reader<'a> {
    data: &'a [u8],
    at: usize,
}

impl<'a> Reader<'a> {
    fn take(&mut self, count: usize) -> Outcome<&'a [u8]> {
        let taken = self.data.get(self.at..self.at + count).ok_or("cut short")?;
        self.at += count;
        Ok(taken)
    }

    fn byte(&mut self) -> Outcome<u8> {
        Ok(self.take(1)?[0])
    }

    fn word(&mut self) -> Outcome<usize> {
        let bytes = self.take(2)?;
        Ok(usize::from(bytes[0]) | usize::from(bytes[1]) << 8)
    }

    fn palette(&mut self, flags: u8) -> Outcome<&'a [u8]> {
        self.take(if flags & 0x80 == 0 {
            0
        } else {
            3 << ((flags & 7) + 1)
        })
    }

    /// The place, flags and palette of a frame.
    #[allow(clippy::type_complexity)]
    fn frame_head(&mut self) -> Outcome<(usize, usize, usize, usize, u8, &'a [u8])> {
        let (left, top) = (self.word()?, self.word()?);
        let (columns, rows) = (self.word()?, self.word()?);
        let flags = self.byte()?;
        Ok((left, top, columns, rows, flags, self.palette(flags)?))
    }

    fn skip_blocks(&mut self) {
        while let Ok(length @ 1..) = self.byte() {
            self.at = (self.at + usize::from(length)).min(self.data.len());
        }
    }

    /// The contents of a chain of blocks, as far as they go.
    fn blocks(&mut self) -> Vec<u8> {
        let mut out = Vec::new();
        while let Ok(length @ 1..) = self.byte() {
            let rest = &self.data[self.at..];
            let length = usize::from(length).min(rest.len());
            out.extend(&rest[..length]);
            self.at += length;
        }
        out
    }
}

/// Decodes the first picture of a GIF file.
pub(super) fn decode(data: &[u8]) -> Outcome<Image> {
    let reel = read(data, 1)?;
    let first = reel.frames.first().ok_or("no picture")?;
    check_size(reel.width, reel.height)?;
    let picture = frame(data, first)?;
    let (left, top, columns, _) = first.area;
    if (left, top) == (0, 0)
        && (picture.width as usize, picture.height as usize) == (reel.width, reel.height)
    {
        return Ok(picture);
    }
    let mut image = Image::new(reel.width as u32, reel.height as u32, [0; 4]);
    for (y, row) in picture.pixels.chunks_exact(columns * 4).enumerate() {
        let start = ((top + y) * reel.width + left) * 4;
        image.pixels[start..start + columns * 4].copy_from_slice(row);
    }
    Ok(image)
}

/// Reads where the frames of a GIF file are and when they are shown.
pub(super) fn reel(data: &[u8]) -> Outcome<Reel> {
    read(data, MAX_FRAMES)
}

fn read(data: &[u8], most: usize) -> Outcome<Reel> {
    let mut input = Reader { data, at: 6 };
    let (width, height) = (input.word()?, input.word()?);
    let flags = input.byte()?;
    input.take(2)?;
    input.palette(flags)?;
    let mut reel = Reel {
        width,
        height,
        frames: Vec::new(),
        plays: Some(1),
    };
    let (mut clear, mut wait, mut disposal) = (None, 0, Disposal::Keep);
    while reel.frames.len() < most {
        match input.byte() {
            Ok(0x21) => {
                let Ok(label) = input.byte() else { break };
                let body = input.blocks();
                match (label, &body[..]) {
                    (0xF9, [flags, low, high, index, ..]) => {
                        clear = (flags & 1 != 0).then_some(usize::from(*index));
                        wait = (u32::from(*low) | u32::from(*high) << 8) * 10;
                        disposal = match flags >> 2 & 7 {
                            2 => Disposal::Clear,
                            3 => Disposal::Restore,
                            _ => Disposal::Keep,
                        };
                    }
                    (0xFF, body) if body.len() >= 14 && body.starts_with(b"NETSCAPE2.0\x01") => {
                        let count = u32::from(body[12]) | u32::from(body[13]) << 8;
                        reel.plays = (count > 0).then_some(count + 1);
                    }
                    _ => {}
                }
            }
            Ok(0x2C) => {
                let at = input.at;
                let Ok((left, top, columns, rows, _, _)) = input.frame_head() else {
                    break;
                };
                // Everything that is drawn has to fit, whatever the file says.
                if reel.frames.is_empty() {
                    reel.width = width.max(left + columns);
                    reel.height = height.max(top + rows);
                }
                reel.frames.push(Frame {
                    at,
                    area: (left, top, columns, rows),
                    delay: delay(wait),
                    disposal,
                    blends: true,
                    clear: clear.take(),
                });
                (wait, disposal) = (0, Disposal::Keep);
                if reel.frames.len() < most && input.byte().is_ok() {
                    input.skip_blocks();
                }
            }
            Ok(0x3B) | Err(_) => break,
            Ok(_) => {}
        }
    }
    match reel.frames.is_empty() {
        true => Err("no picture"),
        false => Ok(reel),
    }
}

/// Decodes one frame.
pub(super) fn frame(data: &[u8], frame: &Frame) -> Outcome<Image> {
    let mut input = Reader { data, at: 10 };
    let flags = input.byte()?;
    input.take(2)?;
    let shared = input.palette(flags)?;
    input.at = frame.at;
    let (_, _, columns, rows, flags, own) = input.frame_head()?;
    let palette = if own.is_empty() { shared } else { own };
    let least = u32::from(input.byte()?);
    if !(2..=11).contains(&least) {
        return Err("bad code size");
    }
    check_size(columns, rows)?;
    let indices = unpack(&input.blocks(), least, columns * rows);
    let mut image = Image::new(columns as u32, rows as u32, [0; 4]);
    let order: Vec<usize> = match flags & 0x40 {
        0 => (0..rows).collect(),
        _ => [(0, 8), (4, 8), (2, 4), (1, 2)]
            .into_iter()
            .flat_map(|(start, step)| (start..rows).step_by(step))
            .collect(),
    };
    for (row, y) in indices.chunks(columns).zip(order) {
        for (x, &index) in row.iter().enumerate() {
            let index = usize::from(index);
            let color = palette.get(index * 3..index * 3 + 3);
            if let Some(color) = color.filter(|_| frame.clear != Some(index)) {
                let place = (y * columns + x) * 4;
                image.pixels[place..place + 4]
                    .copy_from_slice(&[color[0], color[1], color[2], 255]);
            }
        }
    }
    Ok(image)
}

/// Undoes the compression, up to `total` values.
fn unpack(data: &[u8], least: u32, total: usize) -> Vec<u8> {
    const MOST: usize = 4096;
    let (clear, end) = (1usize << least, (1usize << least) + 1);
    let mut out = Vec::with_capacity(total.min(data.len() * 64));
    // Each entry is an earlier stretch of the output and how long it is.
    let mut entries: Vec<(usize, usize)> = Vec::with_capacity(MOST);
    let mut size = least + 1;
    let mut last: Option<(usize, usize)> = None;
    let (mut held, mut count) = (0u32, 0);
    let mut bytes = data.iter();
    while out.len() < total {
        while count < size {
            let Some(&byte) = bytes.next() else {
                return out;
            };
            held |= u32::from(byte) << count;
            count += 8;
        }
        let code = (held & ((1 << size) - 1)) as usize;
        held >>= size;
        count -= size;
        if code == clear {
            entries.clear();
            size = least + 1;
            last = None;
            continue;
        }
        if code == end {
            break;
        }
        let start = out.len();
        let next = end + 1 + entries.len();
        if code < clear {
            out.push(code as u8);
        } else if let Some(&(from, length)) = entries.get(code - end - 1) {
            for index in from..from + length {
                out.push(out[index]);
            }
        } else if let (true, Some((from, length))) = (code == next, last) {
            for index in from..from + length {
                out.push(out[index]);
            }
            out.push(out[from]);
        } else {
            break;
        }
        if let Some((from, length)) = last
            && next < MOST
        {
            // What came before and the first value after it lie next to each other.
            entries.push((from, length + 1));
            if next + 1 == 1 << size && size < 12 {
                size += 1;
            }
        }
        last = Some((start, out.len() - start));
    }
    out.truncate(total);
    out
}
