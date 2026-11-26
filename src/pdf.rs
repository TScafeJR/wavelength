//! PDFs, drawn by a program of its own that uses the system's PDFKit. It is kept from the
//! network and from writing files, and is stopped when the document is no longer shown.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::io::{BufRead, BufReader, Write};
use std::path::PathBuf;
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::mpsc::{Receiver, channel};
use std::time::Duration;

use crate::dom::NodeId;
use crate::image::Image;
use crate::page::{Page, Viewport};
use crate::session::escape;

/// Names a program to draw PDFs with, in the place of the one that comes with the browser.
pub const DRAWER_ENV: &str = "WAVELENGTH_PDF";
const DRAWER: &str = "wavelength-pdf";
const SANDBOX: &str = "/usr/bin/sandbox-exec";
const LIMITS: &str =
    "(version 1)(allow default)(deny network*)(deny file-write*)(deny process-fork)";
/// How long a document may take to open.
const PATIENCE: Duration = Duration::from_secs(10);
const MOST_PAGES: usize = 5000;
/// How many pages have their pictures kept.
const KEPT: usize = 10;
const MARGIN: f32 = 24.0;
const WIDEST: f32 = 1000.0;

/// The program that draws PDFs, if there is one.
fn drawer() -> Option<PathBuf> {
    let program = match std::env::var_os(DRAWER_ENV) {
        Some(path) => PathBuf::from(path),
        None => std::env::current_exe().ok()?.with_file_name(DRAWER),
    };
    program.is_file().then_some(program)
}

/// Something on a page that lies over its picture.
#[derive(Debug, Clone, PartialEq)]
struct Piece {
    /// Left, top, width and height in points.
    place: [f32; 4],
    what: What,
}

#[derive(Debug, Clone, PartialEq)]
enum What {
    Text(String),
    Link(String),
    Page(usize),
}

enum Answer {
    Opened(String, Vec<(f32, f32)>),
    Failed(Why),
    Picture(usize, Image),
    Pieces(usize, Vec<Piece>),
}

/// Why a document cannot be shown.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Why {
    /// There is nothing to draw it with.
    NoDrawer,
    /// It needs a password.
    Locked,
    /// It is damaged, or takes too long.
    Damaged,
}

/// A document that is shown.
pub struct Pdf {
    child: Child,
    input: ChildStdin,
    answers: Receiver<Answer>,
    /// What it is called, or an empty string.
    pub title: String,
    /// The sizes of its pages in points.
    pages: Vec<(f32, f32)>,
    /// What has been asked for, with the width it was asked for at.
    asked: HashMap<usize, u32>,
    asked_pieces: HashSet<usize>,
    pieces: BTreeMap<usize, Vec<Piece>>,
    /// The pages whose pictures are on the page, the last one seen last.
    drawn: Vec<usize>,
    /// The width of the window it was laid out for.
    width: u32,
}

impl Drop for Pdf {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

/// The element of a page with a letter in its name.
fn node(page: &Page, kind: &str, index: usize) -> Option<NodeId> {
    page.select(&format!("#{kind}{index}"))
        .ok()?
        .first()
        .copied()
}

fn answer(reader: &mut impl BufRead) -> Option<Answer> {
    let mut line = String::new();
    if reader.read_line(&mut line).ok()? == 0 {
        return None;
    }
    let line = line.trim_end_matches('\n');
    let (kind, rest) = line.split_once(' ').unwrap_or((line, ""));
    let number = |text: Option<&str>| text?.parse::<usize>().ok();
    let mut words = rest.split(' ');
    Some(match kind {
        "pages" => {
            let (count, title) = rest.split_once(' ').unwrap_or((rest, ""));
            let count = count.parse().ok().filter(|&count| count <= MOST_PAGES)?;
            let mut pages = Vec::new();
            for _ in 0..count {
                let mut line = String::new();
                reader.read_line(&mut line).ok()?;
                let mut sides = line.split_whitespace().map(|side| side.parse::<f32>().ok());
                let side = |side: Option<Option<f32>>| side.flatten().filter(|s| *s >= 1.0);
                let size = side(sides.next()).zip(side(sides.next()));
                pages.push(size.unwrap_or((612.0, 792.0)));
            }
            Answer::Opened(title.trim().to_owned(), pages)
        }
        "locked" => Answer::Failed(Why::Locked),
        "picture" => {
            let page = number(words.next())?;
            let (width, height) = (number(words.next())?, number(words.next())?);
            let size = width.checked_mul(height)?.checked_mul(4)?;
            if size > 1 << 30 {
                return None;
            }
            let mut pixels = vec![0; size];
            reader.read_exact(&mut pixels).ok()?;
            Answer::Picture(page, Image::from_rgba(width as u32, height as u32, pixels))
        }
        "text" => {
            let page = number(words.next())?;
            let count = number(words.next())?;
            let mut pieces = Vec::new();
            for _ in 0..count.min(100_000) {
                let mut line = String::new();
                reader.read_line(&mut line).ok()?;
                pieces.extend(piece(line.trim_end_matches('\n')));
            }
            Answer::Pieces(page, pieces)
        }
        _ => Answer::Failed(Why::Damaged),
    })
}

fn piece(line: &str) -> Option<Piece> {
    let mut parts = line.splitn(6, ' ');
    let mut place = [0.0; 4];
    for side in &mut place {
        *side = parts.next()?.parse().ok().filter(|s: &f32| s.is_finite())?;
    }
    let (kind, what) = (parts.next()?, parts.next()?);
    let what = match kind {
        "t" => What::Text(what.to_owned()),
        // Nothing but the web is linked to from a document.
        "l" if what.starts_with("http://") || what.starts_with("https://") => {
            What::Link(what.to_owned())
        }
        "p" => What::Page(what.parse().ok()?),
        _ => return None,
    };
    Some(Piece { place, what })
}

impl Pdf {
    /// Opens a document.
    pub fn open(content: Vec<u8>) -> Result<Self, Why> {
        let drawer = drawer().ok_or(Why::NoDrawer)?;
        let mut command = match std::path::Path::new(SANDBOX).exists() {
            true => {
                let mut command = Command::new(SANDBOX);
                command.args(["-p", LIMITS]).arg(drawer);
                command
            }
            false => Command::new(drawer),
        };
        let mut child = command
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .map_err(|_| Why::NoDrawer)?;
        let (input, output) = (child.stdin.take(), child.stdout.take());
        let (Some(mut input), Some(output)) = (input, output) else {
            let _ = child.kill();
            return Err(Why::NoDrawer);
        };
        let (sender, answers) = channel();
        std::thread::spawn(move || {
            let mut reader = BufReader::with_capacity(1 << 16, output);
            while let Some(answer) = answer(&mut reader) {
                if sender.send(answer).is_err() {
                    return;
                }
            }
        });
        // The program reads all of it before it says anything.
        let length = (content.len() as u64).to_be_bytes();
        let written = input
            .write_all(&length)
            .and_then(|()| input.write_all(&content));
        drop(content);
        let mut pdf = Self {
            child,
            input,
            answers,
            title: String::new(),
            pages: Vec::new(),
            asked: HashMap::new(),
            asked_pieces: HashSet::new(),
            pieces: BTreeMap::new(),
            drawn: Vec::new(),
            width: 0,
        };
        written.map_err(|_| Why::Damaged)?;
        match pdf.answers.recv_timeout(PATIENCE) {
            Ok(Answer::Opened(title, pages)) if !pages.is_empty() => {
                (pdf.title, pdf.pages) = (title, pages);
                Ok(pdf)
            }
            Ok(Answer::Failed(why)) => Err(why),
            _ => Err(Why::Damaged),
        }
    }

    /// How many pixels a point takes.
    fn scale(&self) -> f32 {
        let widest = self.pages.iter().map(|page| page.0).fold(1.0, f32::max);
        (self.width as f32 - 2.0 * MARGIN).clamp(100.0, WIDEST) / widest
    }

    /// Where each page begins, and its size, in pixels.
    fn places(&self) -> impl Iterator<Item = (f32, f32, f32)> {
        let scale = self.scale();
        let mut top = MARGIN;
        self.pages.iter().map(move |&(width, height)| {
            let place = (
                top,
                (width * scale).round().max(1.0),
                (height * scale).round().max(1.0),
            );
            top += place.2 + MARGIN;
            place
        })
    }

    /// Where a page begins.
    pub fn top_of(&self, page: usize) -> Option<f32> {
        self.places().nth(page).map(|place| place.0 - MARGIN)
    }

    /// The page that shows it in a window of a width.
    pub fn html(&mut self, width: u32, name: &str, dark: bool) -> String {
        self.width = width;
        self.asked.clear();
        self.drawn.clear();
        let title = if self.title.is_empty() {
            name
        } else {
            &self.title
        };
        let ground = if dark { "#2c3037" } else { "#d9dfe6" };
        let mut html = format!(
            "<!doctype html><title>{}</title><style>body{{margin:0;background:{ground}}}\
             .p{{position:absolute;left:0;right:0;margin:0 auto;background:#fff;overflow:hidden}}\
             img,.o,.o *{{position:absolute;display:block}} img,.o{{left:0;top:0;width:100%;height:100%}}\
             .o span{{color:transparent;white-space:pre;overflow:hidden;font-family:Helvetica,Arial}}</style>",
            escape(title)
        );
        let mut end = MARGIN;
        for (index, (top, width, height)) in self.places().enumerate() {
            let over = self
                .pieces
                .get(&index)
                .map_or(String::new(), |pieces| self.over(pieces));
            html.push_str(&format!(
                "<div class=p style='top:{top}px;width:{width}px;height:{height}px'>\
                 <img id=i{index} alt=''><div class=o id=o{index}>{over}</div></div>"
            ));
            end = top + height + MARGIN;
        }
        html.push_str(&format!("<div style='height:{end}px'></div>"));
        html
    }

    /// What lies over the picture of a page.
    fn over(&self, pieces: &[Piece]) -> String {
        let scale = self.scale();
        let mut html = String::new();
        for piece in pieces {
            let [left, top, width, height] = piece.place.map(|side| side * scale);
            let place = format!(
                "left:{left}px;top:{top}px;width:{:.2}px;height:{height}px",
                width + 2.0
            );
            html.push_str(&match &piece.what {
                What::Text(text) => format!(
                    "<span style='{place};font-size:{:.2}px;line-height:{height}px'>{}</span>",
                    height * 0.8,
                    escape(text)
                ),
                What::Link(url) => format!("<a style='{place}' href=\"{}\"></a>", escape(url)),
                What::Page(page) => format!("<a style='{place}' href='#page={}'></a>", page + 1),
            });
        }
        html
    }

    /// Whether it was laid out for another width.
    pub fn is_outdated(&self, width: u32) -> bool {
        self.width != width
    }

    /// Asks for what is seen, and puts what has arrived on the page.
    pub fn turn(&mut self, page: &mut Page, scroll: f32, viewport: Viewport, density: u32) -> bool {
        let (from, to) = (scroll, scroll + viewport.height as f32);
        let places: Vec<_> = self.places().collect();
        let near = |room: f32| {
            let inside = move |&(_, &(top, _, height)): &(usize, &(f32, f32, f32))| {
                top < to + room && top + height > from - room
            };
            places.iter().enumerate().filter(inside)
        };
        let mut wishes = Vec::new();
        // What is seen comes before what is about to be.
        for room in [0.0, viewport.height as f32] {
            for (index, &(_, width, _)) in near(room) {
                let width = (width as u32 * density).clamp(1, 4096);
                if self.asked.get(&index) != Some(&width) {
                    self.asked.insert(index, width);
                    wishes.push(format!("draw {index} {width}\n"));
                }
                if self.asked_pieces.insert(index) {
                    wishes.push(format!("text {index}\n"));
                }
            }
        }
        for wish in wishes {
            let _ = self.input.write_all(wish.as_bytes());
        }
        let seen: Vec<usize> = near(viewport.height as f32)
            .map(|(index, _)| index)
            .collect();
        let mut changed = false;
        while let Ok(answer) = self.answers.try_recv() {
            match answer {
                // One for another width has been asked for again.
                Answer::Picture(index, image) if self.asked.get(&index) == Some(&image.width()) => {
                    if let Some(node) = node(page, "i", index) {
                        page.set_picture(node, Some(image));
                        self.drawn.retain(|&drawn| drawn != index);
                        self.drawn.push(index);
                        changed = true;
                    }
                }
                Answer::Pieces(index, pieces) => {
                    let over = self.over(&pieces);
                    if let Some(node) = node(page, "o", index) {
                        page.mutate(|doc| doc.set_inner_html(node, &over));
                        changed = true;
                    }
                    self.pieces.insert(index, pieces);
                }
                _ => {}
            }
        }
        // Pictures are large, and those far away can be drawn again.
        while self.drawn.len() > KEPT.max(seen.len()) {
            let Some(at) = self.drawn.iter().position(|index| !seen.contains(index)) else {
                break;
            };
            let index = self.drawn.remove(at);
            self.asked.remove(&index);
            if let Some(node) = node(page, "i", index) {
                page.set_picture(node, None);
            }
        }
        changed
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn answers_are_read() {
        let mut input = b"pages 2 A title\n612 792\nx 5\npicture 1 2 1\n".to_vec();
        input.extend([1, 2, 3, 255, 4, 5, 6, 255]);
        input.extend(b"text 0 4\n1 2 3 4 t some <b> text\n1 2 3 4 l file:///etc\n1 2 3 4 l https://a.test/ b\n0 0 1 NaN t x\nlocked\npicture 0 99999999 99999999\n");
        let mut reader = &input[..];
        let Some(Answer::Opened(title, pages)) = answer(&mut reader) else {
            panic!("not opened");
        };
        assert_eq!((&title[..], pages), ("A title", vec![(612.0, 792.0); 2]));
        let Some(Answer::Picture(1, image)) = answer(&mut reader) else {
            panic!("no picture");
        };
        assert_eq!(image.pixel(1, 0), Some([4, 5, 6, 255]));
        let Some(Answer::Pieces(0, pieces)) = answer(&mut reader) else {
            panic!("no text");
        };
        assert_eq!(pieces.len(), 2);
        assert_eq!(pieces[1].what, What::Link("https://a.test/ b".to_owned()));
        assert!(matches!(
            answer(&mut reader),
            Some(Answer::Failed(Why::Locked))
        ));
        assert!(answer(&mut reader).is_none());
    }

    #[test]
    fn without_a_drawer_there_is_nothing_to_see() {
        if drawer().is_none() {
            assert_eq!(Pdf::open(Vec::new()).err(), Some(Why::NoDrawer));
        }
    }
}
