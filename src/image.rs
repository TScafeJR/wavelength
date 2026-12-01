//! An RGBA bitmap that can be read from image files and written to PNG files.

mod gif;
mod ico;
mod jpeg;
mod movie;
mod system;
mod vp8;
mod vp8_tables;
mod vp8l;
mod webp;

use std::fs::File;
use std::io::{BufRead, BufReader, BufWriter, Cursor, Seek};
use std::path::Path;

use crate::error::{Error, Result};

pub use movie::Movie;

/// An image with 8 bits per channel, stored row by row as RGBA.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Image {
    width: u32,
    height: u32,
    pixels: Vec<u8>,
}

impl Image {
    /// Creates an image filled with one colour.
    pub fn new(width: u32, height: u32, rgba: [u8; 4]) -> Self {
        Self {
            width,
            height,
            pixels: rgba.repeat(width as usize * height as usize),
        }
    }

    /// The top left part of the picture, clear where there is nothing of it.
    pub fn cropped(&self, width: u32, height: u32) -> Self {
        let mut out = Self::new(width, height, [0; 4]);
        let columns = self.width.min(width) as usize * 4;
        let rows = self.height.min(height) as usize;
        for row in 0..rows {
            let from = row * self.width as usize * 4;
            let to = row * width as usize * 4;
            out.pixels[to..to + columns].copy_from_slice(&self.pixels[from..from + columns]);
        }
        out
    }

    /// The width in pixels.
    pub fn width(&self) -> u32 {
        self.width
    }

    /// The height in pixels.
    pub fn height(&self) -> u32 {
        self.height
    }

    /// The pixel at (`x`, `y`), or `None` outside the image.
    pub fn pixel(&self, x: u32, y: u32) -> Option<[u8; 4]> {
        if x >= self.width || y >= self.height {
            return None;
        }
        let start = (y as usize * self.width as usize + x as usize) * 4;
        self.pixels[start..start + 4].try_into().ok()
    }

    /// Fills the pixels with `x0 <= x < x1` and `y0 <= y < y1`, clipped to the image.
    pub fn fill(&mut self, x0: u32, y0: u32, x1: u32, y1: u32, rgba: [u8; 4]) {
        let (x0, x1) = (x0.min(self.width) as usize, x1.min(self.width) as usize);
        if x0 >= x1 {
            return;
        }
        for y in y0.min(self.height) as usize..y1.min(self.height) as usize {
            let row = y * self.width as usize * 4;
            for pixel in self.pixels[row + x0 * 4..row + x1 * 4].chunks_exact_mut(4) {
                pixel.copy_from_slice(&rgba);
            }
        }
    }

    /// Replaces every pixel with RGBA bytes of the same dimensions, making them opaque.
    pub fn copy_rgba(&mut self, rgba: &[u8]) {
        if rgba.len() == self.pixels.len() {
            self.pixels.copy_from_slice(rgba);
            for alpha in self.pixels.iter_mut().skip(3).step_by(4) {
                *alpha = 255;
            }
        }
    }

    /// Writes the image as a PNG file.
    pub fn save(&self, path: &Path) -> Result<()> {
        let file = BufWriter::new(File::create(path)?);
        self.write(file, &path.display().to_string())
    }

    fn write(&self, target: impl std::io::Write, name: &str) -> Result<()> {
        let failed = |error: png::EncodingError| Error::Image(format!("{name}: {error}"));
        let mut encoder = png::Encoder::new(target, self.width, self.height);
        encoder.set_color(png::ColorType::Rgba);
        encoder.set_depth(png::BitDepth::Eight);
        let mut writer = encoder.write_header().map_err(failed)?;
        writer.write_image_data(&self.pixels).map_err(failed)?;
        writer.finish().map_err(failed)
    }

    /// The image as the bytes of a PNG file.
    pub fn png(&self) -> Result<Vec<u8>> {
        let mut bytes = Vec::new();
        self.write(&mut bytes, "picture")?;
        Ok(bytes)
    }

    /// Reads a PNG file, converting it to 8-bit RGBA.
    pub fn load(path: &Path) -> Result<Self> {
        Self::read(
            BufReader::new(File::open(path)?),
            &path.display().to_string(),
        )
    }

    /// Decodes a PNG, JPEG, WebP, GIF, icon, AVIF or HEIC file held in memory. The last two
    /// are decoded by the system. Of one that moves, only the
    /// first picture.
    pub fn decode(bytes: &[u8]) -> Result<Self> {
        let failed = |error: &str| Error::Image(format!("image data: {error}"));
        match bytes {
            [0xFF, 0xD8, ..] => jpeg::decode(bytes).map_err(failed),
            [b'G', b'I', b'F', b'8', b'7' | b'9', b'a', ..] => gif::decode(bytes).map_err(failed),
            [
                b'R',
                b'I',
                b'F',
                b'F',
                _,
                _,
                _,
                _,
                b'W',
                b'E',
                b'B',
                b'P',
                ..,
            ] => webp::decode(bytes).map_err(failed),
            [0, 0, 1, 0, ..] => ico::decode(bytes).map_err(failed),
            _ if system::is_heif(bytes) => system::decode(bytes).map_err(failed),
            _ => Self::read(Cursor::new(bytes), "image data"),
        }
    }

    fn read(source: impl BufRead + Seek, name: &str) -> Result<Self> {
        let failed = |error: &dyn std::fmt::Display| Error::Image(format!("{name}: {error}"));
        let mut decoder = png::Decoder::new(source);
        decoder.set_transformations(png::Transformations::normalize_to_color8());
        let mut reader = decoder.read_info().map_err(|e| failed(&e))?;
        let size = reader
            .output_buffer_size()
            .ok_or_else(|| failed(&"image is too large"))?;
        let mut buffer = vec![0; size];
        let info = reader.next_frame(&mut buffer).map_err(|e| failed(&e))?;
        buffer.truncate(info.buffer_size());
        let pixels = match info.color_type {
            png::ColorType::Rgba => buffer,
            png::ColorType::Rgb => buffer
                .chunks_exact(3)
                .flat_map(|p| [p[0], p[1], p[2], 255])
                .collect(),
            png::ColorType::Grayscale => buffer.iter().flat_map(|&g| [g, g, g, 255]).collect(),
            png::ColorType::GrayscaleAlpha => buffer
                .chunks_exact(2)
                .flat_map(|p| [p[0], p[0], p[0], p[1]])
                .collect(),
            png::ColorType::Indexed => return Err(failed(&"palette was not expanded")),
        };
        Ok(Self {
            width: info.width,
            height: info.height,
            pixels,
        })
    }

    /// An image of the given RGBA bytes, which must be as many as its size needs.
    pub fn from_rgba(width: u32, height: u32, mut pixels: Vec<u8>) -> Self {
        pixels.resize(width as usize * height as usize * 4, 0);
        Self {
            width,
            height,
            pixels,
        }
    }

    /// The image as a PNG file.
    pub fn encode(&self) -> Result<Vec<u8>> {
        let mut out = Vec::new();
        self.write(&mut out, "image data")?;
        Ok(out)
    }

    /// The raw pixels, row by row, four bytes each in RGBA order.
    /// Copies `rows` rows of another picture as wide as this one, from its row `from` to this
    /// one's row `to`.
    pub fn copy_rows(&mut self, other: &Self, from: usize, to: usize, rows: usize) {
        let stride = self.width as usize * 4;
        if other.width != self.width || stride == 0 {
            return;
        }
        let rows = rows
            .min((other.pixels.len() / stride).saturating_sub(from))
            .min((self.pixels.len() / stride).saturating_sub(to));
        self.pixels[to * stride..(to + rows) * stride]
            .copy_from_slice(&other.pixels[from * stride..(from + rows) * stride]);
    }

    /// The pixels, red, green, blue and alpha, row by row.
    pub fn data(&self) -> &[u8] {
        &self.pixels
    }

    /// Draws one pixel over what is already there. `coverage` scales the colour's own alpha.
    ///
    /// Coordinates outside the image are ignored. The image itself stays opaque.
    pub fn blend(&mut self, x: i64, y: i64, rgba: [u8; 4], coverage: u8) {
        if x < 0 || y < 0 || x >= i64::from(self.width) || y >= i64::from(self.height) {
            return;
        }
        let alpha = u32::from(rgba[3]) * u32::from(coverage);
        if alpha == 0 {
            return;
        }
        let start = (y as usize * self.width as usize + x as usize) * 4;
        for (target, &source) in self.pixels[start..start + 3].iter_mut().zip(&rgba[..3]) {
            let (source, current) = (u32::from(source), u32::from(*target));
            let mixed =
                (source * alpha + current * (255 * 255 - alpha) + 255 * 255 / 2) / (255 * 255);
            *target = mixed as u8;
        }
        self.pixels[start + 3] = 255;
    }
}

/// The most pixels an image may have.
const MAX_PIXELS: usize = 100_000_000;

fn check_size(width: usize, height: usize) -> std::result::Result<(), &'static str> {
    match width.checked_mul(height) {
        Some(1..=MAX_PIXELS) => Ok(()),
        Some(0) => Err("empty"),
        _ => Err("too large"),
    }
}

/// How a camera was held, as photographs record it: 1 is upright.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Orientation(u8);

impl Default for Orientation {
    fn default() -> Self {
        Self(1)
    }
}

impl Orientation {
    fn from_exif(data: &[u8]) -> Self {
        Self::find(data)
            .filter(|value| (1..=8).contains(value))
            .map(|value| Self(value as u8))
            .unwrap_or_default()
    }

    fn find(data: &[u8]) -> Option<usize> {
        let little = data.starts_with(b"II");
        let number = |at: usize, length: usize| {
            let bytes = data.get(at..at.checked_add(length)?)?;
            let add = |value: usize, &byte: &u8| value << 8 | usize::from(byte);
            Some(match little {
                true => bytes.iter().rev().fold(0, add),
                false => bytes.iter().fold(0, add),
            })
        };
        let start = number(4, 4)?;
        (0..number(start, 2)?)
            .map(|index| start + 2 + index * 12)
            .find(|&at| number(at, 2) == Some(0x112))
            .and_then(|at| number(at + 8, 2))
    }

    /// Turns a picture the right way up.
    fn apply(self, image: Image) -> Image {
        if self.0 == 1 {
            return image;
        }
        let (width, height) = (image.width as usize, image.height as usize);
        let turned = self.0 >= 5;
        let (across, down) = if turned {
            (height, width)
        } else {
            (width, height)
        };
        let mut pixels = Vec::with_capacity(image.pixels.len());
        for y in 0..down {
            for x in 0..across {
                let (from_x, from_y) = match self.0 {
                    2 => (width - 1 - x, y),
                    3 => (width - 1 - x, height - 1 - y),
                    4 => (x, height - 1 - y),
                    5 => (y, x),
                    6 => (y, height - 1 - x),
                    7 => (width - 1 - y, height - 1 - x),
                    _ => (width - 1 - y, x),
                };
                let at = (from_y * width + from_x) * 4;
                pixels.extend(&image.pixels[at..at + 4]);
            }
        }
        Image::from_rgba(across as u32, down as u32, pixels)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fixtures() -> Vec<(String, Vec<u8>)> {
        let folder = concat!(env!("CARGO_MANIFEST_DIR"), "/fixtures/images");
        let files = std::fs::read_dir(folder).unwrap_or_else(|e| panic!("{e}"));
        files
            .flatten()
            .map(|entry| entry.path().display().to_string())
            .filter(|path| !path.ends_with(".png"))
            .map(|path| {
                let bytes = std::fs::read(&path).unwrap_or_default();
                (path, bytes)
            })
            .collect()
    }

    /// The expected pictures come from libjpeg-turbo, libwebp and Pillow.
    #[test]
    fn every_format_decodes_to_the_same_pixels_as_elsewhere() -> Result<()> {
        assert_eq!(fixtures().len(), 11);
        for (path, bytes) in fixtures() {
            let expected = Image::load(Path::new(&format!("{path}.png")))?;
            assert!(Image::decode(&bytes)? == expected, "{path}");
        }
        Ok(())
    }

    #[test]
    fn broken_files_never_panic() {
        let mut seed = 7u32;
        let mut random = |below: usize| {
            seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            (seed >> 8) as usize % below
        };
        for (_, bytes) in fixtures() {
            for end in (0..bytes.len()).step_by(bytes.len() / 60 + 1) {
                let _ = Image::decode(&bytes[..end]);
            }
            for _ in 0..150 {
                let mut broken = bytes.clone();
                for _ in 0..=random(6) {
                    let reach = 1 << random(13);
                    let at = random(broken.len().min(reach));
                    broken[at] = random(256) as u8;
                }
                // Dimensions may have become enormous, which would only be slow.
                if Image::decode(&broken).is_ok_and(|image| image.data().is_empty()) {
                    panic!("an image without pixels");
                }
            }
        }
    }

    #[test]
    fn enormous_images_are_refused() {
        let mut gif = b"GIF89a\xff\xff\xff\xff\0\0\0,\0\0\0\0".to_vec();
        gif.extend(b"\xff\xff\xff\xff\0\x02\x01\x00\x00");
        assert!(Image::decode(&gif).is_err());
        assert!(Image::decode(b"RIFF\0\0\0\0WEBPVP8L\x05\0\0\0\x2f\xff\xff\xff\x0f").is_err());
    }
}
