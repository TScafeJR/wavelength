//! Pictures as pages use them: photographs and drawings, at whatever size they are shown.

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use super::layout::NaturalSize;
use crate::image::{Image, Movie};
use crate::page::{Page, Viewport};

/// A picture.
#[derive(Debug)]
pub struct Media {
    kind: Kind,
    /// The sizes it was last shown at.
    shown: RefCell<Vec<Shown>>,
    /// The size it is to have, where its picture is smaller, as a video's frames are.
    sized: Option<(u32, u32)>,
}

type Shown = ((u32, u32), Rc<Image>);

#[derive(Debug)]
enum Kind {
    Raster(Image),
    Vector(Box<Vector>),
    Moving(Box<Moving>),
}

/// A picture that moves.
#[derive(Debug)]
struct Moving {
    movie: RefCell<Movie>,
    /// When it started, in milliseconds.
    start: Cell<Option<f64>>,
    frame: Cell<usize>,
}

/// A drawing in SVG.
#[derive(Debug)]
struct Vector {
    page: RefCell<Page>,
    width: Option<f32>,
    height: Option<f32>,
    ratio: Option<f32>,
}

/// How many sizes of a picture are kept.
const MAX_SHOWN: usize = 4;
/// Pictures are never shown with more pixels than this at once.
const MAX_PIXELS: u64 = 40_000_000;
const DEFAULT_SIZE: (f32, f32) = (300.0, 150.0);

impl Media {
    /// Decodes a picture file. One that nothing here understands is `None`.
    pub fn decode(bytes: &[u8]) -> Option<Self> {
        Self::decoded(bytes, Image::decode(bytes).ok())
    }

    /// A picture whose still image has been decoded already, perhaps on another thread.
    pub fn decoded(bytes: &[u8], image: Option<Image>) -> Option<Self> {
        let kind = match (Movie::decode(bytes), image.ok_or(())) {
            (Some(movie), Ok(_)) => Kind::Moving(Box::new(Moving {
                movie: RefCell::new(movie),
                start: Cell::new(None),
                frame: Cell::new(0),
            })),
            (_, Ok(image)) => Kind::Raster(image),
            (_, Err(_)) => Kind::Vector(Box::new(Vector::parse(bytes)?)),
        };
        Some(Self {
            kind,
            shown: RefCell::default(),
            sized: None,
        })
    }

    /// A picture that has been decoded already.
    pub fn raster(image: Image) -> Self {
        Self {
            kind: Kind::Raster(image),
            shown: RefCell::default(),
            sized: None,
        }
    }

    /// A frame of a video, its picture made smaller than the video is.
    pub fn frame(image: Image, size: (u32, u32)) -> Self {
        Self {
            sized: Some(size),
            ..Self::raster(image)
        }
    }

    /// The natural width and height, where it has them, and their ratio.
    pub fn natural(&self) -> NaturalSize {
        if let Some((width, height)) = self.sized {
            let (width, height) = (width as f32, height as f32);
            return (Some(width), Some(height), Some(width / height.max(1.0)));
        }
        match &self.kind {
            Kind::Raster(image) => {
                let (width, height) = (image.width() as f32, image.height() as f32);
                (Some(width), Some(height), Some(width / height.max(1.0)))
            }
            Kind::Moving(moving) => {
                let (width, height) = moving.movie.borrow().size();
                let (width, height) = (width as f32, height as f32);
                (Some(width), Some(height), Some(width / height.max(1.0)))
            }
            Kind::Vector(vector) => (vector.width, vector.height, vector.ratio),
        }
    }

    /// The size it has where nothing else decides that.
    pub fn size(&self) -> (f32, f32) {
        match self.natural() {
            (Some(width), Some(height), _) => (width, height),
            (Some(width), None, Some(ratio)) => (width, width / ratio),
            (None, Some(height), Some(ratio)) => (height * ratio, height),
            (None, None, Some(ratio)) if ratio >= DEFAULT_SIZE.0 / DEFAULT_SIZE.1 => {
                (DEFAULT_SIZE.0, DEFAULT_SIZE.0 / ratio)
            }
            (None, None, Some(ratio)) => (DEFAULT_SIZE.1 * ratio, DEFAULT_SIZE.1),
            (width, height, _) => (
                width.unwrap_or(DEFAULT_SIZE.0),
                height.unwrap_or(DEFAULT_SIZE.1),
            ),
        }
    }

    /// Moves on to what is to be seen at a time, in milliseconds. Returns whether that is
    /// something else than before.
    pub fn animate(&self, now: f64) -> bool {
        let Kind::Moving(moving) = &self.kind else {
            return false;
        };
        let start = moving.start.get().unwrap_or(now);
        moving.start.set(Some(start));
        let frame = moving.movie.borrow().frame_at(now - start);
        let changed = moving.frame.replace(frame) != frame;
        if changed {
            self.shown.borrow_mut().clear();
        }
        changed
    }

    /// The picture at its own size.
    pub fn image(&self) -> Rc<Image> {
        let (width, height) = self.size();
        self.at(
            (width.round().max(1.0)) as u32,
            (height.round().max(1.0)) as u32,
        )
    }

    /// The picture drawn at a size in pixels.
    pub fn at(&self, width: u32, height: u32) -> Rc<Image> {
        let (width, height) = (width.max(1), height.max(1));
        if u64::from(width) * u64::from(height) > MAX_PIXELS {
            return Rc::new(Image::new(1, 1, [0; 4]));
        }
        let mut shown = self.shown.borrow_mut();
        if let Some((_, image)) = shown.iter().find(|(size, _)| *size == (width, height)) {
            return Rc::clone(image);
        }
        let image = Rc::new(match &self.kind {
            Kind::Raster(image) => scaled(image, width, height),
            Kind::Vector(vector) => vector.draw(width, height),
            Kind::Moving(moving) => {
                let frame = moving.movie.borrow_mut().frame(moving.frame.get());
                scaled(&frame, width, height)
            }
        });
        if shown.len() >= MAX_SHOWN {
            shown.remove(0);
        }
        shown.push(((width, height), Rc::clone(&image)));
        image
    }
}

impl From<Image> for Media {
    fn from(image: Image) -> Self {
        Self::raster(image)
    }
}

impl Vector {
    fn parse(bytes: &[u8]) -> Option<Self> {
        let text = String::from_utf8_lossy(bytes);
        let start = text.find("<svg")?;
        let before = &text[..start];
        let prologue = before.trim_start_matches('\u{FEFF}').trim_start();
        // A page that has a drawing in it is not one.
        let mut rest = prologue;
        while !rest.is_empty() {
            let end = match rest {
                _ if rest.starts_with("<!--") => rest.find("-->")? + 3,
                _ if rest.starts_with("<?") => rest.find("?>")? + 2,
                _ if rest.get(..13)?.eq_ignore_ascii_case("<!doctype svg") => {
                    // It may have declarations of its own in brackets.
                    match (rest.find('['), rest.find('>')?) {
                        (Some(open), close) if open < close => {
                            let inner = rest.find(']')?;
                            inner + rest[inner..].find('>')? + 1
                        }
                        (_, close) => close + 1,
                    }
                }
                _ => return None,
            };
            rest = rest[end..].trim_start();
        }
        let html = format!(
            "<!doctype html><style>html,body{{margin:0;background:none}}\
             body>svg:first-of-type{{display:block;width:100vw;height:100vh}}</style>{}",
            &text[start..]
        );
        let mut page = Page::load(
            &html,
            Viewport {
                width: 300,
                height: 150,
            },
        );
        let root = *page.select("body > svg").ok()?.first()?;
        let element = page.document().element(root)?;
        let length = |name: &str| {
            let text = element.attribute(name)?.trim();
            let digits = text.trim_end_matches(|c: char| c.is_ascii_alphabetic());
            let value: f32 = digits.parse().ok()?;
            let unit = match &text[digits.len()..] {
                "" | "px" => 1.0,
                "pt" => 4.0 / 3.0,
                "pc" => 16.0,
                "mm" => 96.0 / 25.4,
                "cm" => 96.0 / 2.54,
                "in" => 96.0,
                "em" | "rem" => 16.0,
                "ex" => 8.0,
                _ => return None,
            };
            (value > 0.0).then_some(value * unit)
        };
        let (width, height) = (length("width"), length("height"));
        let view_box: Option<Vec<f32>> = element.attribute("viewbox").map(|text| {
            text.split(|c: char| c.is_whitespace() || c == ',')
                .filter_map(|part| part.parse().ok())
                .collect()
        });
        let ratio = match (width, height, view_box.as_deref()) {
            (Some(width), Some(height), _) => Some(width / height),
            (_, _, Some([_, _, width, height])) if *width > 0.0 && *height > 0.0 => {
                Some(width / height)
            }
            _ => None,
        };
        // Without a coordinate system of its own the drawing scales by its size.
        if let (Some(width), Some(height), None) = (width, height, &view_box) {
            page.set_attribute(root, "viewbox", &format!("0 0 {width} {height}"));
            page.set_attribute(root, "preserveaspectratio", "none");
        }
        Some(Self {
            page: RefCell::new(page),
            width,
            height,
            ratio,
        })
    }

    fn draw(&self, width: u32, height: u32) -> Image {
        let mut page = self.page.borrow_mut();
        page.resize(Viewport { width, height });
        page.render_clear()
    }
}

/// Scales a picture the way browsers do: halved until it is nearly small enough, then smoothed.
fn scaled(image: &Image, width: u32, height: u32) -> Image {
    if (image.width(), image.height()) == (width, height) {
        return image.clone();
    }
    let opaque = image.data().chunks_exact(4).all(|pixel| pixel[3] == 255);
    let mut level = (
        image.width() as usize,
        image.height() as usize,
        match opaque {
            true => image.data().to_vec(),
            false => premultiplied(image.data()),
        },
    );
    let (width, height) = (width as usize, height as usize);
    while level.0 / 2 >= width && level.1 / 2 >= height && (level.0 > 1 || level.1 > 1) {
        level = halved(&level);
    }
    let (from_w, from_h, data) = &level;
    let place = |count: usize, from: usize| -> Vec<(usize, usize, f32)> {
        let step = from as f32 / count as f32;
        (0..count)
            .map(|index| {
                let at = (index as f32 + 0.5) * step - 0.5;
                let low = at.floor();
                let clamp = |value: f32| (value.max(0.0) as usize).min(from - 1);
                (clamp(low), clamp(low + 1.0), at - low)
            })
            .collect()
    };
    let (columns, rows) = (place(width, *from_w), place(height, *from_h));
    let mut out = Vec::with_capacity(width * height * 4);
    for &(y0, y1, down) in &rows {
        let (upper, lower) = (&data[y0 * from_w * 4..], &data[y1 * from_w * 4..]);
        for &(x0, x1, across) in &columns {
            for channel in 0..4 {
                let at = |row: &[u8], x: usize| f32::from(row[x * 4 + channel]);
                let top = at(upper, x0) + (at(upper, x1) - at(upper, x0)) * across;
                let bottom = at(lower, x0) + (at(lower, x1) - at(lower, x0)) * across;
                out.push((top + (bottom - top) * down + 0.5) as u8);
            }
        }
    }
    if !opaque {
        for pixel in out.chunks_exact_mut(4) {
            let alpha = u32::from(pixel[3]);
            if alpha > 0 && alpha < 255 {
                for channel in &mut pixel[..3] {
                    *channel = ((u32::from(*channel) * 255 + alpha / 2) / alpha).min(255) as u8;
                }
            }
        }
    }
    Image::from_rgba(width as u32, height as u32, out)
}

fn premultiplied(data: &[u8]) -> Vec<u8> {
    let mut out = data.to_vec();
    for pixel in out.chunks_exact_mut(4) {
        let alpha = u32::from(pixel[3]);
        for channel in &mut pixel[..3] {
            *channel = ((u32::from(*channel) * alpha + 127) / 255) as u8;
        }
    }
    out
}

type Level = (usize, usize, Vec<u8>);

fn halved((width, height, data): &Level) -> Level {
    let (to_w, to_h) = ((width / 2).max(1), (height / 2).max(1));
    // Odd sizes weigh three neighbours, so that nothing is left out.
    let taps = |index: usize, size: usize| -> [(usize, u32); 3] {
        if size == 1 {
            [(0, 1), (0, 0), (0, 0)]
        } else if size.is_multiple_of(2) {
            [(index * 2, 1), (index * 2 + 1, 1), (0, 0)]
        } else {
            [(index * 2, 1), (index * 2 + 1, 2), (index * 2 + 2, 1)]
        }
    };
    let mut out = Vec::with_capacity(to_w * to_h * 4);
    for y in 0..to_h {
        let rows = taps(y, *height);
        for x in 0..to_w {
            let columns = taps(x, *width);
            let mut sums = [0u32; 4];
            let mut weight = 0;
            for (row, by_row) in rows {
                for (column, by_column) in columns {
                    let by = by_row * by_column;
                    if by > 0 {
                        weight += by;
                        let at = (row * width + column) * 4;
                        for (sum, &value) in sums.iter_mut().zip(&data[at..at + 4]) {
                            *sum += u32::from(value) * by;
                        }
                    }
                }
            }
            out.extend(sums.map(|sum| (sum / weight) as u8));
        }
    }
    (to_w, to_h, out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pictures_shrink_and_grow_smoothly() {
        let pixels: Vec<u8> = (0..64u8).flat_map(|v| [v * 4, v * 4, v * 4, 255]).collect();
        let media = Media::from(Image::from_rgba(64, 1, pixels));
        let small = media.at(16, 1);
        assert_eq!(small.pixel(0, 0), Some([6, 6, 6, 255]));
        assert_eq!(small.pixel(15, 0), Some([246, 246, 246, 255]));
        let large = media.at(128, 2);
        assert_eq!(large.pixel(1, 1), Some([1, 1, 1, 255]));
        assert_eq!(media.image().pixel(63, 0), Some([252, 252, 252, 255]));
    }

    #[test]
    fn drawings_have_the_size_they_ask_for() -> Result<(), &'static str> {
        let svg = |text: &str| Media::decode(text.as_bytes()).ok_or("not understood");
        let boxed = svg(
            "<?xml version='1.0'?><svg xmlns='x' viewBox='0 0 10 10'><rect width='5' height='10' fill='red'/></svg>",
        )?;
        assert_eq!(boxed.size(), (150.0, 150.0));
        let drawn = boxed.at(20, 20);
        assert_eq!(drawn.pixel(2, 2), Some([255, 0, 0, 255]));
        assert_eq!(drawn.pixel(15, 2), Some([0, 0, 0, 0]));
        let sized = svg("<svg width='40' height='1in'><circle cx='20' cy='20' r='19'/></svg>")?;
        assert_eq!(sized.size(), (40.0, 96.0));
        // Scaled as a whole, for want of a view box.
        assert_eq!(sized.at(80, 192).pixel(40, 70), Some([0, 0, 0, 255]));
        assert_eq!(sized.at(80, 192).pixel(40, 100), Some([0, 0, 0, 0]));
        for other in [
            "hello <svg>",
            "<!doctype html><svg></svg>",
            "<p><svg></svg>",
            "<!--",
        ] {
            assert!(Media::decode(other.as_bytes()).is_none(), "{other}");
        }
        assert!(svg("<!-- a --><!DOCTYPE svg PUBLIC 'x' [<!ENTITY a 'b'>]><svg></svg>").is_ok());
        Ok(())
    }
}
