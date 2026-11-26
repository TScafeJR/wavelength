//! What the window asks and tells about the page on a small card: whether a site may listen,
//! and that it is listening.

use crate::dom::NodeId;
use crate::error::Result;
use crate::image::Image;
use crate::page::{Page, Viewport};
use crate::pages::{self, FONT, STYLE};
use crate::session::escape;

/// The size of the card, in CSS pixels.
pub const SIZE: (u32, u32) = (336, 124);

const CARD_STYLE: &str = "
html { background: var(--ground); }
body { width: 336px; height: 124px; padding: 16px; background: var(--surface); border: 1px solid var(--control); overflow: hidden; }
.head { display: flex; align-items: center; gap: 10px; height: 44px; font-weight: 500; }
.head svg { color: var(--w4); }
.say { flex: 1; min-width: 0; }
.say span { display: block; white-space: nowrap; overflow: hidden; text-overflow: ellipsis; }
.say .what { font-weight: 400; color: var(--muted); font-size: 13px; }
.keys { display: flex; justify-content: flex-end; gap: 8px; margin-top: 14px; }
.key { height: 32px; line-height: 30px; padding: 0 14px; border-radius: 6px; border: 1px solid var(--control); font-weight: 500; cursor: default; }
.key.hover { background: var(--raised); }
.key.main { background: var(--accent); border-color: var(--accent); color: var(--surface); }
.key.main.hover { opacity: 0.9; }
";

const MIC: &str = "<svg width=20 height=20 viewBox='0 0 20 20' fill=none stroke=currentColor stroke-width=1.5 \
    stroke-linecap=round><rect x=7.25 y=2.5 width=5.5 height=9 rx=2.75 /><path d='M4.5 9.5 A5.5 5.5 0 0 0 15.5 9.5 M10 15 V17.5'/></svg>";

const SAVED: &str = "<svg width=20 height=20 viewBox='0 0 20 20' fill=none stroke=currentColor stroke-width=1.5 \
    stroke-linecap=round stroke-linejoin=round><path d='M10 3 V12 M6 8.5 L10 12.5 L14 8.5 M4 15.5 H16'/></svg>";
const BOARD: &str = "<svg width=20 height=20 viewBox='0 0 20 20' fill=none stroke=currentColor stroke-width=1.5 \
    stroke-linejoin=round><rect x=4 y=4 width=12 height=13.5 rx=2 /><path d='M7.5 2.5 H12.5 V5.5 H7.5 Z'/></svg>";

/// What the card says.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Card {
    /// A site wants to listen.
    Ask(String),
    /// A site is listening.
    Listening(String),
    /// A site wants to read the clipboard.
    Paste(String),
    /// A file was saved in the downloads, with this name.
    Saved(String),
}

/// What can be pressed on it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Answer {
    /// The site may listen.
    Allow,
    /// It may not.
    Block,
    /// It should stop listening.
    Stop,
    /// What was saved is to be shown in the Finder.
    Reveal,
    /// The card is to go.
    Done,
}

impl Answer {
    fn parse(name: &str) -> Option<Self> {
        Some(match name {
            "allow" => Self::Allow,
            "block" => Self::Block,
            "stop" => Self::Stop,
            "reveal" => Self::Reveal,
            "done" => Self::Done,
            _ => return None,
        })
    }
}

/// The card, drawn when what it says changes.
pub struct Prompt {
    page: Page,
    shown: Option<(Card, Option<Answer>)>,
    drawn: Option<(u32, Image)>,
}

impl Prompt {
    /// A card with nothing on it.
    pub fn new(dark: bool) -> Self {
        let class = if dark { "dark" } else { "light" };
        let html = format!(
            "<!doctype html><html class={class}><style>{STYLE}{CARD_STYLE}</style><body></body>"
        );
        let viewport = Viewport {
            width: SIZE.0,
            height: SIZE.1,
        };
        let mut loader = |url: &str| (url == pages::FONT_URL).then(|| FONT.to_vec());
        Self {
            page: Page::open(&html, "wavelength://window", viewport, &mut loader),
            shown: None,
            drawn: None,
        }
    }

    /// Shows a card, or none. `over` is what the mouse is over. Returns whether that changed
    /// anything.
    pub fn show(&mut self, card: Option<Card>, over: Option<Answer>) -> Result<bool> {
        let wanted = card.map(|card| (card, over));
        if self.shown == wanted {
            return Ok(false);
        }
        if let Some((card, over)) = &wanted {
            let body = body(card, *over);
            let node: Option<NodeId> = self.page.select("body")?.first().copied();
            if let Some(node) = node {
                self.page.mutate(|doc| doc.set_inner_html(node, &body));
            }
        }
        self.shown = wanted;
        self.drawn = None;
        Ok(true)
    }

    /// Whether a card is shown.
    pub fn is_shown(&self) -> bool {
        self.shown.is_some()
    }

    /// The card as a picture, with `scale` pixels to a CSS pixel.
    pub fn image(&mut self, scale: u32) -> &Image {
        if !matches!(&self.drawn, Some((drawn, _)) if *drawn == scale) {
            self.drawn = None;
        }
        let page = &self.page;
        &self
            .drawn
            .get_or_insert_with(|| (scale, page.render_scaled(0.0, scale)))
            .1
    }

    /// What is at a point of the card.
    pub fn answer_at(&self, x: f32, y: f32) -> Option<Answer> {
        let document = self.page.document();
        std::iter::successors(self.page.hit_test(x, y), |&id| document.node(id).parent)
            .find_map(|id| Answer::parse(document.element(id)?.attribute("data-do")?))
    }
}

fn body(card: &Card, over: Option<Answer>) -> String {
    let key = |answer: Answer, name: &str, label: &str, main: bool| {
        let main = if main { " main" } else { "" };
        let hover = if over == Some(answer) { " hover" } else { "" };
        format!("<span class='key{main}{hover}' data-do={name}>{label}</span>")
    };
    let (site, what, keys) = match card {
        Card::Ask(site) => (
            site,
            "wants to use your microphone",
            key(Answer::Block, "block", "Block", false)
                + &key(Answer::Allow, "allow", "Allow", true),
        ),
        Card::Paste(site) => (
            site,
            "wants to read your clipboard",
            key(Answer::Block, "block", "Block", false)
                + &key(Answer::Allow, "allow", "Allow", true),
        ),
        Card::Saved(name) => (
            name,
            "was saved in Downloads",
            key(Answer::Done, "done", "OK", false)
                + &key(Answer::Reveal, "reveal", "Show in Finder", true),
        ),
        Card::Listening(site) => (
            site,
            "is listening to your microphone",
            key(Answer::Stop, "stop", "Stop", true),
        ),
    };
    let site = match card {
        Card::Saved(_) => site.as_str(),
        _ => site
            .split_once("://")
            .map_or(site.as_str(), |(_, host)| host),
    };
    format!(
        "<div class=head>{}<div class=say><span>{}</span><span class=what>{what}</span></div></div>\
         <div class=keys>{keys}</div>",
        match card {
            Card::Paste(_) => BOARD,
            Card::Saved(_) => SAVED,
            _ => MIC,
        },
        escape(site)
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn its_keys_can_be_pressed() -> Result<()> {
        let mut prompt = Prompt::new(true);
        let site = "https://talk.example".to_owned();
        assert!(prompt.show(Some(Card::Ask(site.clone())), None)?);
        assert!(!prompt.show(Some(Card::Ask(site.clone())), None)?);
        assert_eq!(prompt.answer_at(300.0, 90.0), Some(Answer::Allow));
        assert_eq!(prompt.answer_at(230.0, 90.0), Some(Answer::Block));
        assert_eq!(prompt.answer_at(20.0, 20.0), None);
        assert!(prompt.show(Some(Card::Listening(site)), Some(Answer::Stop))?);
        assert_eq!(prompt.answer_at(300.0, 90.0), Some(Answer::Stop));
        assert_eq!(prompt.image(2).width(), 672);
        assert!(prompt.show(None, None)? && !prompt.is_shown());
        Ok(())
    }
}
