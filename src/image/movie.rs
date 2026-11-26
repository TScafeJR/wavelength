//! Pictures that move: animated GIF and WebP files, one frame at a time.

use super::{Image, check_size, gif, webp};

/// What happens to a frame when its time is over.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Disposal {
    Keep,
    Clear,
    Restore,
}

/// One frame, before it is decoded.
#[derive(Debug)]
pub(super) struct Frame {
    /// Where its data is in the file.
    pub at: usize,
    /// The place it covers: left, top, width and height.
    pub area: (usize, usize, usize, usize),
    /// How long it is shown, in milliseconds.
    pub delay: u32,
    pub disposal: Disposal,
    /// Whether what is below shows through.
    pub blends: bool,
    /// Which colour of its palette is clear.
    pub clear: Option<usize>,
}

/// What a file says about its frames.
#[derive(Debug)]
pub(super) struct Reel {
    pub width: usize,
    pub height: usize,
    pub frames: Vec<Frame>,
    /// How often it is played, or `None` for ever.
    pub plays: Option<u32>,
}

/// A picture that moves.
#[derive(Debug)]
pub struct Movie {
    data: Vec<u8>,
    reel: Reel,
    is_gif: bool,
    /// What has been drawn so far, and how many frames that was.
    canvas: Image,
    drawn: usize,
    saved: Option<Image>,
}

/// More frames than anyone waits for.
pub(super) const MAX_FRAMES: usize = 10_000;

impl Movie {
    /// Reads a file that has more than one frame.
    pub fn decode(data: &[u8]) -> Option<Self> {
        let is_gif = data.starts_with(b"GIF8");
        let reel = if is_gif {
            gif::reel(data).ok()?
        } else {
            webp::reel(data).ok()?
        };
        if reel.frames.len() < 2 || check_size(reel.width, reel.height).is_err() {
            return None;
        }
        Some(Self {
            canvas: Image::new(reel.width as u32, reel.height as u32, [0; 4]),
            data: data.to_vec(),
            reel,
            is_gif,
            drawn: 0,
            saved: None,
        })
    }

    /// The width and height in pixels.
    pub fn size(&self) -> (u32, u32) {
        (self.canvas.width, self.canvas.height)
    }

    /// The frame to show after so many milliseconds.
    pub fn frame_at(&self, time: f64) -> usize {
        let frames = &self.reel.frames;
        let total: f64 = frames.iter().map(|frame| f64::from(frame.delay)).sum();
        if total <= 0.0 || time < 0.0 {
            return 0;
        }
        if let Some(plays) = self.reel.plays
            && time >= total * f64::from(plays)
        {
            return frames.len() - 1;
        }
        let mut left = time % total;
        for (index, frame) in frames.iter().enumerate() {
            left -= f64::from(frame.delay);
            if left < 0.0 {
                return index;
            }
        }
        frames.len() - 1
    }

    /// The picture with everything up to a frame drawn.
    pub fn frame(&mut self, index: usize) -> Image {
        let index = index.min(self.reel.frames.len() - 1);
        if self.drawn > index + 1 {
            self.canvas.pixels.fill(0);
            self.drawn = 0;
            self.saved = None;
        }
        while self.drawn <= index {
            if let Some(last) = self.drawn.checked_sub(1) {
                let frame = &self.reel.frames[last];
                match (frame.disposal, self.saved.take()) {
                    (Disposal::Clear, _) => {
                        let (x, y, w, h) = frame.area;
                        let (x, y) = (x as u32, y as u32);
                        let (right, bottom) = (x + w as u32, y + h as u32);
                        self.canvas.fill(x, y, right, bottom, [0; 4]);
                    }
                    (Disposal::Restore, Some(saved)) => self.canvas = saved,
                    _ => {}
                }
            }
            let frame = &self.reel.frames[self.drawn];
            if frame.disposal == Disposal::Restore {
                self.saved = Some(self.canvas.clone());
            }
            let decoded = if self.is_gif {
                gif::frame(&self.data, frame)
            } else {
                webp::frame(&self.data, frame)
            };
            if let Ok(decoded) = decoded {
                draw(&mut self.canvas, &decoded, frame);
            }
            self.drawn += 1;
        }
        self.canvas.clone()
    }
}

fn draw(canvas: &mut Image, frame: &Image, how: &Frame) {
    let (left, top) = (how.area.0, how.area.1);
    let columns = (frame.width as usize).min((canvas.width as usize).saturating_sub(left));
    let rows = (frame.height as usize).min((canvas.height as usize).saturating_sub(top));
    let (from_width, to_width) = (frame.width as usize, canvas.width as usize);
    for y in 0..rows {
        for x in 0..columns {
            let from = (y * from_width + x) * 4;
            let to = ((top + y) * to_width + left + x) * 4;
            let over: [u8; 4] = std::array::from_fn(|c| frame.pixels[from + c]);
            let target = &mut canvas.pixels[to..to + 4];
            let alpha = u32::from(over[3]);
            if !how.blends || alpha == 255 {
                target.copy_from_slice(&over);
            } else if alpha > 0 {
                let below = u32::from(target[3]) * (255 - alpha) / 255;
                let sum = alpha + below;
                for (to, &from) in target[..3].iter_mut().zip(&over) {
                    let mixed = u32::from(from) * alpha + u32::from(*to) * below;
                    *to = ((mixed + sum / 2) / sum) as u8;
                }
                target[3] = sum as u8;
            }
        }
    }
}

/// How long a frame is shown, given what the file says: too short counts as not given.
pub(super) fn delay(milliseconds: u32) -> u32 {
    if milliseconds <= 10 {
        100
    } else {
        milliseconds
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Two frames of two by one pixels: red and blue, then green over the left one.
    const GIF: &[u8] = b"GIF89a\x02\x00\x01\x00\x81\x00\x00\
        \xff\x00\x00\x00\x00\xff\x00\xff\x00\x00\x00\x00\
        \x21\xff\x0bNETSCAPE2.0\x03\x01\x00\x00\x00\
        \x21\xf9\x04\x00\x05\x00\x00\x00\x2c\x00\x00\x00\x00\x02\x00\x01\x00\x00\x02\x02\x44\x0a\x00\
        \x21\xf9\x04\x00\x0a\x00\x00\x00\x2c\x00\x00\x00\x00\x01\x00\x01\x00\x00\x02\x02\x54\x01\x00\x3b";

    #[test]
    fn frames_build_on_each_other_and_repeat() {
        let Some(mut movie) = Movie::decode(GIF) else {
            panic!("it has two frames");
        };
        assert_eq!(movie.size(), (2, 1));
        assert_eq!(
            [0.0, 49.0, 50.0, 149.0, 150.0].map(|t| movie.frame_at(t)),
            [0, 0, 1, 1, 0]
        );
        let first = movie.frame(0);
        assert_eq!(&first.data()[..4], &[255, 0, 0, 255]);
        let second = movie.frame(1);
        assert_eq!(&second.data()[..4], &[0, 255, 0, 255]);
        assert_eq!(second.data()[4..], first.data()[4..]);
        assert_eq!(movie.frame(0).data(), first.data());
    }

    #[test]
    fn broken_files_are_no_movies() {
        for length in 0..GIF.len() {
            if let Some(mut movie) = Movie::decode(&GIF[..length]) {
                movie.frame(5);
            }
        }
    }
}
