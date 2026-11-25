//! GIF: the first picture of the file.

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
    let mut input = Reader { data, at: 6 };
    let (mut width, mut height) = (input.word()?, input.word()?);
    let flags = input.byte()?;
    input.take(2)?;
    let shared = input.palette(flags)?;
    let mut clear = None;
    loop {
        match input.byte()? {
            0x21 => {
                let label = input.byte()?;
                let body = input.blocks();
                if let (0xF9, [flags, _, _, index, ..]) = (label, &body[..]) {
                    clear = (flags & 1 != 0).then_some(usize::from(*index));
                }
            }
            0x2C => break,
            0x3B => return Err("no picture"),
            _ => {}
        }
    }
    let (left, top) = (input.word()?, input.word()?);
    let (columns, rows) = (input.word()?, input.word()?);
    let flags = input.byte()?;
    let own = input.palette(flags)?;
    let palette = if own.is_empty() { shared } else { own };
    let least = u32::from(input.byte()?);
    if !(2..=11).contains(&least) {
        return Err("bad code size");
    }
    (width, height) = (width.max(left + columns), height.max(top + rows));
    check_size(width, height)?;
    check_size(columns, rows)?;
    let indices = unpack(&input.blocks(), least, columns * rows);
    let mut image = Image::new(width as u32, height as u32, [0; 4]);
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
            if let Some(color) = color.filter(|_| clear != Some(index)) {
                let place = ((top + y) * width + left + x) * 4;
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
