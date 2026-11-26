//! Windows icon files, as sites serve `/favicon.ico`: a list of pictures of several sizes, each
//! a PNG or a bitmap with a mask that says which of its pixels show.

use super::Image;

type Outcome<T> = std::result::Result<T, &'static str>;

/// The size a picture is chosen for: a tab's icon, twice as large for sharp screens.
const WANTED: u32 = 32;

fn u16_at(data: &[u8], at: usize) -> Outcome<u16> {
    let bytes = data.get(at..at + 2).ok_or("the icon is cut short")?;
    Ok(u16::from_le_bytes([bytes[0], bytes[1]]))
}

fn u32_at(data: &[u8], at: usize) -> Outcome<u32> {
    let bytes = data.get(at..at + 4).ok_or("the icon is cut short")?;
    Ok(u32::from_le_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]))
}

/// Decodes the picture of an icon file that best fits a tab.
pub(super) fn decode(data: &[u8]) -> Outcome<Image> {
    if u16_at(data, 0)? != 0 || u16_at(data, 2)? != 1 {
        return Err("not an icon");
    }
    let count = usize::from(u16_at(data, 4)?);
    let mut best: Option<(u32, u16, usize, usize)> = None;
    for index in 0..count {
        let entry = 6 + index * 16;
        let side = match data.get(entry).copied().ok_or("the icon is cut short")? {
            0 => 256,
            side => u32::from(side),
        };
        let depth = u16_at(data, entry + 6)?;
        let (length, offset) = (u32_at(data, entry + 8)?, u32_at(data, entry + 12)?);
        // The smallest that is at least as large as wanted, or else the largest.
        let fits = |side: u32| (side < WANTED, side.abs_diff(WANTED));
        let better = best.is_none_or(|(known, known_depth, ..)| {
            (fits(side), std::cmp::Reverse(depth)) < (fits(known), std::cmp::Reverse(known_depth))
        });
        if better {
            best = Some((side, depth, offset as usize, length as usize));
        }
    }
    let (_, _, offset, length) = best.ok_or("the icon holds no pictures")?;
    let picture = data
        .get(offset..offset.saturating_add(length).min(data.len()))
        .ok_or("the icon is cut short")?;
    if picture.starts_with(b"\x89PNG") {
        return Image::decode(picture).map_err(|_| "the icon's PNG could not be read");
    }
    bitmap(picture)
}

/// A bitmap as icons hold them: upside down, followed by a mask of the pixels that do not show.
fn bitmap(data: &[u8]) -> Outcome<Image> {
    let header = u32_at(data, 0)? as usize;
    let width = u32_at(data, 4)? as i32;
    // The height counts the mask as well as the picture.
    let height = u32_at(data, 8)? as i32 / 2;
    let depth = u16_at(data, 14)?;
    let compression = u32_at(data, 16)?;
    if width <= 0 || height <= 0 || width > 512 || height > 512 || compression != 0 {
        return Err("the icon's bitmap is not one that can be read");
    }
    let (width, height) = (width as usize, height as usize);
    let colors = match u32_at(data, 32)? {
        0 if depth <= 8 => 1usize << depth,
        used => used as usize,
    };
    let palette_at = header;
    let pixels_at = palette_at + if depth <= 8 { colors * 4 } else { 0 };
    let stride = (width * usize::from(depth)).div_ceil(32) * 4;
    let mask_at = pixels_at + stride * height;
    let mask_stride = width.div_ceil(32) * 4;
    let mut out = vec![0u8; width * height * 4];
    let mut any_alpha = false;
    for row in 0..height {
        // Rows run from the bottom up.
        let source = pixels_at + (height - 1 - row) * stride;
        for column in 0..width {
            let rgba = match depth {
                32 => {
                    let at = source + column * 4;
                    let p = data.get(at..at + 4).ok_or("the icon is cut short")?;
                    any_alpha |= p[3] != 0;
                    [p[2], p[1], p[0], p[3]]
                }
                24 => {
                    let at = source + column * 3;
                    let p = data.get(at..at + 3).ok_or("the icon is cut short")?;
                    [p[2], p[1], p[0], 255]
                }
                1 | 4 | 8 => {
                    let bit = column * usize::from(depth);
                    let byte = *data.get(source + bit / 8).ok_or("the icon is cut short")?;
                    let shift = 8 - usize::from(depth) - bit % 8;
                    let index = usize::from(byte >> shift) & ((1 << depth) - 1);
                    let at = palette_at + index * 4;
                    let p = data
                        .get(at..at + 4)
                        .ok_or("the icon's colours are cut short")?;
                    [p[2], p[1], p[0], 255]
                }
                _ => return Err("the icon's bitmap is not one that can be read"),
            };
            out[(row * width + column) * 4..][..4].copy_from_slice(&rgba);
        }
    }
    // Pictures without their own alpha say by the mask which pixels do not show.
    if !any_alpha || depth != 32 {
        for row in 0..height {
            let source = mask_at + (height - 1 - row) * mask_stride;
            for column in 0..width {
                let hidden = data
                    .get(source + column / 8)
                    .is_some_and(|byte| byte >> (7 - column % 8) & 1 == 1);
                out[(row * width + column) * 4 + 3] = if hidden { 0 } else { 255 };
            }
        }
    }
    Ok(Image::from_rgba(width as u32, height as u32, out))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// An icon of one 2 by 2 bitmap at `depth` bits a pixel.
    fn icon(depth: u16, pixels: &[u8], palette: &[u8], mask: [u8; 2]) -> Vec<u8> {
        let mut bitmap = Vec::new();
        for value in [40u32, 2, 4] {
            bitmap.extend(value.to_le_bytes());
        }
        bitmap.extend(1u16.to_le_bytes());
        bitmap.extend(depth.to_le_bytes());
        bitmap.extend([0u8; 16]);
        bitmap.extend((palette.len() as u32 / 4).to_le_bytes());
        bitmap.extend([0u8; 4]);
        bitmap.extend(palette);
        bitmap.extend(pixels);
        for row in mask {
            bitmap.extend([row, 0, 0, 0]);
        }
        let mut file = vec![0, 0, 1, 0, 1, 0, 2, 2, 0, 0, 1, 0];
        file.extend(depth.to_le_bytes());
        file.extend((bitmap.len() as u32).to_le_bytes());
        file.extend(22u32.to_le_bytes());
        file.extend(bitmap);
        file
    }

    #[test]
    fn bitmaps_are_read_right_way_up_with_their_mask() {
        // Bottom row first: blue, green; then red, white. The top right pixel is masked off.
        let pixels = [255, 0, 0, 0, 255, 0, 0, 0, 0, 0, 255, 255, 255, 255, 0, 0];
        let read =
            decode(&icon(24, &pixels, &[], [0, 0b0100_0000])).unwrap_or_else(|e| panic!("{e}"));
        assert_eq!((read.width(), read.height()), (2, 2));
        assert_eq!(read.pixel(0, 0), Some([255, 0, 0, 255]));
        assert_eq!(read.pixel(1, 0), Some([255, 255, 255, 0]));
        assert_eq!(read.pixel(0, 1), Some([0, 0, 255, 255]));
        // Four bits a pixel, from a palette of black and yellow.
        let palette = [0, 0, 0, 0, 0, 255, 255, 0];
        let pixels = [0x10, 0, 0, 0, 0x01, 0, 0, 0];
        let read = decode(&icon(4, &pixels, &palette, [0, 0])).unwrap_or_else(|e| panic!("{e}"));
        assert_eq!(read.pixel(0, 0), Some([0, 0, 0, 255]));
        assert_eq!(read.pixel(1, 0), Some([255, 255, 0, 255]));
        assert_eq!(read.pixel(0, 1), Some([255, 255, 0, 255]));
        assert!(decode(b"\0\0\x02\0").is_err());
    }
}
