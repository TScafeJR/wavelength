//! The small pictures sites name themselves by, shown in their tabs.
//!
//! A page names its icon with `<link rel=icon>`; one that does not has it at `/favicon.ico` of
//! its site. Icons are fetched on threads of their own, without cookies, and kept by address
//! for as long as the window is open.

use std::collections::HashMap;
use std::rc::Rc;
use std::sync::mpsc::{Receiver, Sender, channel};

use crate::image::Image;
use crate::page::{Page, Viewport};

/// How many pixels across an icon is kept at: a tab's sixteen points, on a sharp screen.
pub const SIDE: u32 = 32;
/// The most an icon may weigh.
const LARGEST: usize = 1 << 20;

/// Where a page's icon is.
pub fn wanted(page: &Page) -> Option<String> {
    let url = page.url()?;
    if !(url.starts_with("https://") || url.starts_with("http://")) {
        return None;
    }
    let document = page.document();
    let mut best: Option<((u8, u32), String)> = None;
    for id in document.ids() {
        let Some(element) = document.element(id).filter(|e| e.name == "link") else {
            continue;
        };
        let rel = element
            .attribute("rel")
            .unwrap_or_default()
            .to_ascii_lowercase();
        let words: Vec<&str> = rel.split_ascii_whitespace().collect();
        let Some(href) = element
            .attribute("href")
            .filter(|href| !href.trim().is_empty())
        else {
            continue;
        };
        // Icons for tabs come first; those for home screens are larger, and do if need be.
        let kind = if words.contains(&"icon") {
            0
        } else if words.contains(&"apple-touch-icon") {
            1
        } else {
            continue;
        };
        // The one nearest the size it is shown at, with drawings that fit any size best of all.
        let sizes = element
            .attribute("sizes")
            .unwrap_or_default()
            .to_ascii_lowercase();
        let vector = sizes == "any" || element.attribute("type") == Some("image/svg+xml");
        let side = sizes
            .split_ascii_whitespace()
            .filter_map(|size| size.split_once('x')?.0.parse::<u32>().ok())
            .map(|side| side.abs_diff(SIDE))
            .min()
            .unwrap_or(if vector { 0 } else { 16 });
        let rank = (kind, side);
        if best.as_ref().is_none_or(|(known, _)| rank < *known) {
            best = Some((rank, href.trim().to_owned()));
        }
    }
    match best {
        Some((_, href)) => crate::url::resolve(url, &href),
        None => Some(format!("{}/favicon.ico", crate::policy::origin(url)?)),
    }
}

/// An icon as it is kept: square, `SIDE` pixels across. A drawing is drawn for a dark theme or
/// a light one.
pub fn picture(bytes: &[u8], dark: bool) -> Option<Image> {
    let start = String::from_utf8_lossy(&bytes[..bytes.len().min(512)]).to_ascii_lowercase();
    let image = if start.trim_start().starts_with("<svg") || start.contains("<svg") {
        // A drawing is drawn by the engine, at the size it is kept at.
        let html = format!(
            "<body style='margin:0'><img src='wavelength://icon' style='display:block;width:{SIDE}px;height:{SIDE}px;object-fit:contain'>"
        );
        let viewport = Viewport {
            width: SIDE,
            height: SIDE,
        };
        crate::css::preferring_dark(dark, || {
            let mut load = |_: &str| Some(bytes.to_vec());
            Page::open(&html, "wavelength://icon", viewport, &mut load).render_clear()
        })
    } else {
        Image::decode(bytes).ok()?
    };
    (image.width() > 0 && image.height() > 0).then(|| fit(&image, SIDE))
}

/// A picture made `side` pixels square, its whole shown in the middle, by averaging the
/// pixels each new one covers.
pub fn fit(image: &Image, side: u32) -> Image {
    let (width, height) = (image.width() as f32, image.height() as f32);
    let scale = (side as f32 / width).min(side as f32 / height);
    let (shown_w, shown_h) = (width * scale, height * scale);
    let (left, top) = ((side as f32 - shown_w) / 2.0, (side as f32 - shown_h) / 2.0);
    let mut out = vec![0u8; (side * side * 4) as usize];
    for y in 0..side {
        for x in 0..side {
            // The part of the picture this pixel covers.
            let x0 = ((x as f32 - left) / scale).max(0.0);
            let x1 = ((x as f32 + 1.0 - left) / scale).min(width);
            let y0 = ((y as f32 - top) / scale).max(0.0);
            let y1 = ((y as f32 + 1.0 - top) / scale).min(height);
            if x1 <= x0 || y1 <= y0 {
                continue;
            }
            let mut sum = [0f32; 4];
            let mut count = 0f32;
            for sy in y0 as u32..(y1.ceil() as u32).max(y0 as u32 + 1) {
                for sx in x0 as u32..(x1.ceil() as u32).max(x0 as u32 + 1) {
                    let Some([r, g, b, a]) = image.pixel(sx, sy) else {
                        continue;
                    };
                    let alpha = f32::from(a) / 255.0;
                    sum[0] += f32::from(r) * alpha;
                    sum[1] += f32::from(g) * alpha;
                    sum[2] += f32::from(b) * alpha;
                    sum[3] += alpha;
                    count += 1.0;
                }
            }
            if count == 0.0 || sum[3] <= 0.0 {
                continue;
            }
            let at = ((y * side + x) * 4) as usize;
            for channel in 0..3 {
                out[at + channel] = (sum[channel] / sum[3]).round().clamp(0.0, 255.0) as u8;
            }
            out[at + 3] = (sum[3] / count * 255.0).round().clamp(0.0, 255.0) as u8;
        }
    }
    Image::from_rgba(side, side, out)
}

/// The icons of a window: those that have arrived, and those on their way.
pub struct Icons {
    known: HashMap<String, Option<Rc<Image>>>,
    /// Whether icons are shown on a dark theme.
    dark: bool,
    sender: Sender<(String, Option<Vec<u8>>)>,
    receiver: Receiver<(String, Option<Vec<u8>>)>,
}

impl Icons {
    /// No icons yet, for a window with a dark theme or a light one.
    pub fn new(dark: bool) -> Self {
        let (sender, receiver) = channel();
        Self {
            known: HashMap::new(),
            dark,
            sender,
            receiver,
        }
    }

    /// The icon at an address, once it has arrived. The first time it is asked for, it is sent
    /// for.
    pub fn get(&mut self, url: &str) -> Option<Rc<Image>> {
        if let Some(known) = self.known.get(url) {
            return known.clone();
        }
        // Pages that make their icons themselves give them in the address.
        if url.starts_with("data:") {
            let picture = crate::url::data(url).and_then(|bytes| picture(&bytes, self.dark));
            let picture = picture.map(Rc::new);
            self.known.insert(url.to_owned(), picture.clone());
            return picture;
        }
        self.known.insert(url.to_owned(), None);
        let (url, sender) = (url.to_owned(), self.sender.clone());
        std::thread::spawn(move || {
            let fetched = crate::net::fetch(&url).ok();
            let body = fetched
                .filter(|response| response.status == 200)
                .map(|response| response.body)
                .filter(|body| !body.is_empty() && body.len() <= LARGEST);
            let _ = sender.send((url, body));
        });
        None
    }

    /// Takes in the icons that have arrived. Returns whether any did.
    pub fn turn(&mut self) -> bool {
        let mut arrived = false;
        while let Ok((url, body)) = self.receiver.try_recv() {
            let picture = body.as_deref().and_then(|body| picture(body, self.dark));
            let picture = picture.map(Rc::new);
            arrived |= picture.is_some();
            self.known.insert(url, picture);
        }
        arrived
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pages_name_their_icons_or_have_one_where_sites_keep_it() {
        let viewport = Viewport {
            width: 100,
            height: 100,
        };
        let open = |html: &str| Page::open(html, "https://site.test/a/b", viewport, &mut |_| None);
        let named = "<link rel=apple-touch-icon href=/touch.png><link rel='shortcut icon' href=big.png sizes=192x192>\
            <link rel=icon href=small.png sizes=32x32>";
        assert_eq!(
            wanted(&open(named)).as_deref(),
            Some("https://site.test/a/small.png")
        );
        assert_eq!(
            wanted(&open("<link rel=icon href=/i.svg type=image/svg+xml><link rel=icon href=/i.png sizes=16x16>")).as_deref(),
            Some("https://site.test/i.svg")
        );
        assert_eq!(
            wanted(&open("<p>none")).as_deref(),
            Some("https://site.test/favicon.ico")
        );
        let square = fit(&Image::new(4, 2, [10, 20, 30, 255]), 8);
        assert_eq!(
            square.pixel(0, 0),
            Some([0, 0, 0, 0]),
            "above the picture is clear"
        );
        assert_eq!(square.pixel(3, 4), Some([10, 20, 30, 255]));
        let drawn = picture(b"<svg xmlns='http://www.w3.org/2000/svg' viewBox='0 0 2 2'><rect width='2' height='2' fill='#f00'/></svg>", false);
        assert_eq!(
            drawn.and_then(|image| image.pixel(16, 16)),
            Some([255, 0, 0, 255])
        );
        // Drawings that change with the theme are drawn for the window's.
        let themed = b"<svg xmlns='http://www.w3.org/2000/svg' viewBox='0 0 2 2'><style>rect { fill: #000 } @media (prefers-color-scheme: dark) { rect { fill: #fff } }</style><rect width='2' height='2'/></svg>";
        let pixel = |dark| picture(themed, dark).and_then(|image| image.pixel(16, 16));
        assert_eq!(
            (pixel(false), pixel(true)),
            (Some([0, 0, 0, 255]), Some([255, 255, 255, 255]))
        );
        // Icons made by the page itself arrive in their address.
        let mut icons = Icons::new(false);
        let png = Image::new(2, 2, [0, 128, 0, 255])
            .encode()
            .unwrap_or_default();
        let bytes: String = png.iter().map(|byte| format!("%{byte:02X}")).collect();
        let address = format!("data:image/png,{bytes}");
        assert_eq!(
            icons.get(&address).and_then(|icon| icon.pixel(5, 5)),
            Some([0, 128, 0, 255])
        );
    }
}
