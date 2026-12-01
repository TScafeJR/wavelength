//! Keys for people whose hands know Vim: letters that move through a page and its tabs while
//! nothing is being typed, and letters over the links of a page that follow them.

use std::time::{Duration, Instant};

/// How long the first key of two waits for the second.
const PATIENCE: Duration = Duration::from_millis(1200);

/// What a key, or two, asks for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Command {
    /// Scrolls by this many lines, down or up.
    Lines(i32),
    /// Scrolls by this many halves of the window, down or up.
    Halves(i32),
    /// Scrolls to the top.
    Top,
    /// Scrolls to the bottom.
    Bottom,
    /// Goes back.
    Back,
    /// Goes forward.
    Forward,
    /// Loads the page again.
    Reload,
    /// Moves this many tabs on, or back.
    Tabs(i32),
    /// Shows the first tab.
    FirstTab,
    /// Shows the last tab.
    LastTab,
    /// Opens a tab.
    NewTab,
    /// Closes the tab.
    CloseTab,
    /// Opens the tab that was closed last.
    Reopen,
    /// Edits the address, in this tab or a new one.
    Address {
        /// Whether a tab is opened for it.
        new_tab: bool,
    },
    /// Puts letters over what can be pressed, to follow it in this tab or a new one.
    Hints {
        /// Whether a tab is opened for it.
        new_tab: bool,
    },
    /// Copies the address of the page.
    Copy,
    /// Opens what was copied, in this tab or a new one.
    Paste {
        /// Whether a tab is opened for it.
        new_tab: bool,
    },
    /// Puts the cursor in the first field of the page.
    Field,
    /// Finds text on the page.
    Find,
    /// Shows the next match of what was found, or with -1 the one before.
    Match(i32),
}

/// The keys as they are pressed, of which some come in twos.
#[derive(Debug, Default)]
pub struct Keys {
    /// The first key of two, and when it was pressed.
    first: Option<(char, Instant)>,
}

impl Keys {
    /// Takes a key. Returns what it asks for, if that is anything yet.
    pub fn press(&mut self, key: char, now: Instant) -> Option<Command> {
        let first = self.first.take();
        let first = first.filter(|(_, when)| now.duration_since(*when) < PATIENCE);
        if let Some((first, _)) = first {
            return match (first, key) {
                ('g', 'g') => Some(Command::Top),
                ('g', 't') => Some(Command::Tabs(1)),
                ('g', 'T') => Some(Command::Tabs(-1)),
                ('g', '0') => Some(Command::FirstTab),
                ('g', '$') => Some(Command::LastTab),
                ('g', 'i') => Some(Command::Field),
                ('y', 'y') => Some(Command::Copy),
                // Not a pair: the second key stands for itself.
                _ => self.press(key, now),
            };
        }
        Some(match key {
            'g' | 'y' => {
                self.first = Some((key, now));
                return None;
            }
            'j' => Command::Lines(1),
            'k' => Command::Lines(-1),
            'd' => Command::Halves(1),
            'u' => Command::Halves(-1),
            'G' => Command::Bottom,
            'H' => Command::Back,
            'L' => Command::Forward,
            'r' => Command::Reload,
            'J' => Command::Tabs(-1),
            'K' => Command::Tabs(1),
            't' => Command::NewTab,
            'x' => Command::CloseTab,
            'X' => Command::Reopen,
            'o' => Command::Address { new_tab: false },
            'O' => Command::Address { new_tab: true },
            'f' => Command::Hints { new_tab: false },
            'F' => Command::Hints { new_tab: true },
            'p' => Command::Paste { new_tab: false },
            'P' => Command::Paste { new_tab: true },
            '/' => Command::Find,
            'n' => Command::Match(1),
            'N' => Command::Match(-1),
            _ => return None,
        })
    }

    /// Forgets a first key that waits for its second.
    pub fn forget(&mut self) {
        self.first = None;
    }
}

/// What every key does, for people to read: the keys, and what they are for.
pub const HELP: &[(&str, &str)] = &[
    ("j k", "Scroll down, up"),
    ("d u", "Half a page down, up"),
    ("gg G", "Top, bottom"),
    ("f F", "Follow a link, in a new tab"),
    ("H L", "Back, forward"),
    ("J K", "Previous, next tab"),
    ("t x X", "New tab, close, reopen"),
    ("o O", "Address, in a new tab"),
    ("yy p P", "Copy address, open what was copied"),
    ("/ n N", "Find, next, previous match"),
    ("gi", "First field"),
    ("r", "Reload"),
];

/// The same in a few lines.
pub const BRIEF: &str = "j k scroll \u{b7} d u half a page \u{b7} gg G top, bottom \u{b7} f F follow a link \u{b7} \
    H L back, forward \u{b7} J K tabs \u{b7} t x X new, close, reopen \u{b7} o O address \u{b7} \
    yy copy address \u{b7} p P open what was copied \u{b7} / n N find \u{b7} gi first field \u{b7} r reload";

/// The letters that are put over links when none were chosen.
pub const LETTERS: &str = "sadfjklewcmpgh";

/// The letters links can be given: lower case, each once. `None` if there are too few.
pub fn letters(chosen: &str) -> Option<String> {
    let mut letters = String::new();
    for letter in chosen.chars().filter_map(|c| {
        let c = c.to_ascii_lowercase();
        c.is_ascii_lowercase().then_some(c)
    }) {
        if !letters.contains(letter) {
            letters.push(letter);
        }
    }
    (letters.len() >= 2).then_some(letters)
}

/// A name for each of `count` things, made of the letters: all as long as each other, so that
/// none begins another, and as short as that allows.
pub fn names(count: usize, letters: &str) -> Vec<String> {
    let letters: Vec<char> = letters.chars().collect();
    if letters.len() < 2 || count == 0 {
        return Vec::new();
    }
    let mut length = 1;
    let mut room = letters.len();
    while room < count {
        length += 1;
        room = room.saturating_mul(letters.len());
    }
    (0..count)
        .map(|mut index| {
            let mut name = vec![letters[0]; length];
            for place in (0..length).rev() {
                name[place] = letters[index % letters.len()];
                index /= letters.len();
            }
            name.into_iter().collect()
        })
        .collect()
}

/// Something on a page that can be pressed, with the letters that stand for it.
#[derive(Debug, Clone, PartialEq)]
pub struct Target {
    /// Its letters.
    pub name: String,
    /// Where it is in the window's view of the page: left, top, width and height.
    pub place: (f32, f32, f32, f32),
}

/// Letters over what can be pressed on a page, while one of them is being typed.
#[derive(Debug, Clone, PartialEq)]
pub struct Hints {
    /// What can be pressed.
    pub targets: Vec<Target>,
    /// The letters typed so far.
    pub typed: String,
    /// Whether what is chosen opens in a new tab.
    pub new_tab: bool,
}

/// What a letter typed for a hint came to.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Typed {
    /// More letters are needed.
    More,
    /// This one was chosen: the middle of where it is.
    Chosen((f32, f32)),
    /// Nothing has these letters.
    Nothing,
}

impl Hints {
    /// Names what can be pressed, from where each thing is.
    pub fn new(places: Vec<(f32, f32, f32, f32)>, letters: &str, new_tab: bool) -> Self {
        let names = names(places.len(), letters);
        let targets = names.into_iter().zip(places);
        Self {
            targets: targets
                .map(|(name, place)| Target { name, place })
                .collect(),
            typed: String::new(),
            new_tab,
        }
    }

    /// The targets that what was typed so far can still mean.
    pub fn left(&self) -> impl Iterator<Item = &Target> {
        let typed = &self.typed;
        self.targets
            .iter()
            .filter(move |target| target.name.starts_with(typed.as_str()))
    }

    /// Takes a letter.
    pub fn press(&mut self, key: char) -> Typed {
        self.typed.push(key.to_ascii_lowercase());
        let mut left = self.left();
        match (left.next(), left.next()) {
            (None, _) => Typed::Nothing,
            (Some(only), None) if only.name == self.typed => {
                let (x, y, width, height) = only.place;
                Typed::Chosen((x + width / 2.0, y + height / 2.0))
            }
            _ => Typed::More,
        }
    }
}

/// The letters of hints as pictures, to lay over a page.
pub struct Chips {
    /// All of them in one picture.
    pub image: crate::image::Image,
    /// Where each is in it, in its pixels: left, top, width and height.
    pub places: Vec<(usize, usize, usize, usize)>,
}

impl Chips {
    /// Draws a chip for each name, `scale` pixels to a CSS pixel.
    pub fn new(names: &[String], scale: u32) -> Self {
        use crate::page::{Page, Viewport};
        use crate::pages::{FONT, FONT_URL, STYLE};
        const CHIP: &str = "html { background: #c9952b; } body { margin: 0; font-size: 0; }
            b { display: inline-block; margin: 0 2px 2px 0; padding: 0 3px; border: 1px solid #c9952b;
              background: #ffe38a; color: #2b2204; font: 600 11px/14px 'IBM Plex Sans', system-ui, sans-serif;
              letter-spacing: 0.04em; }";
        let chips: String = names
            .iter()
            .map(|name| format!("<b>{}</b>", name.to_ascii_uppercase()))
            .collect();
        let html = format!("<!doctype html><style>{STYLE}{CHIP}</style><body>{chips}</body>");
        let mut viewport = Viewport {
            width: 900,
            height: 1,
        };
        let mut loader = |url: &str| (url == FONT_URL).then(|| FONT.to_vec());
        let mut page = Page::open(&html, "wavelength://window", viewport, &mut loader);
        viewport.height = page.content_height().ceil().max(1.0) as u32;
        page.resize(viewport);
        let scale = scale.max(1);
        let image = page.render_scaled(0.0, scale);
        let units = scale as f32;
        let nodes = page.select("b").unwrap_or_default();
        let places = nodes.into_iter().map(|node| {
            let rect = page.bounds(node);
            rect.map_or((0, 0, 0, 0), |rect| {
                let (left, top) = ((rect.x * units).round(), (rect.y * units).round());
                let right = ((rect.x + rect.width) * units).round();
                let bottom = ((rect.y + rect.height) * units).round();
                (
                    left as usize,
                    top as usize,
                    (right - left).max(0.0) as usize,
                    (bottom - top).max(0.0) as usize,
                )
            })
        });
        Self {
            places: places.collect(),
            image,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keys_come_alone_and_in_twos() {
        let mut keys = Keys::default();
        let now = Instant::now();
        assert_eq!(keys.press('j', now), Some(Command::Lines(1)));
        assert_eq!(keys.press('g', now), None);
        assert_eq!(keys.press('g', now), Some(Command::Top));
        assert_eq!(keys.press('g', now), None);
        assert_eq!(keys.press('T', now), Some(Command::Tabs(-1)));
        assert_eq!(keys.press('y', now), None);
        assert_eq!(keys.press('y', now), Some(Command::Copy));
        // A first key without its second gives way to what comes instead.
        assert_eq!(keys.press('g', now), None);
        assert_eq!(keys.press('j', now), Some(Command::Lines(1)));
        assert_eq!(keys.press('y', now), None);
        assert_eq!(keys.press('g', now), None);
        assert_eq!(keys.press('g', now), Some(Command::Top));
        // And is forgotten after a while.
        assert_eq!(keys.press('g', now), None);
        assert_eq!(keys.press('g', now + PATIENCE), None);
        keys.forget();
        assert_eq!(keys.press('G', now), Some(Command::Bottom));
        assert_eq!(keys.press('?', now), None);
        assert_eq!(keys.press('F', now), Some(Command::Hints { new_tab: true }));
        assert_eq!(keys.press('/', now), Some(Command::Find));
        assert_eq!(keys.press('N', now), Some(Command::Match(-1)));
    }

    #[test]
    fn links_get_names_none_of_which_begins_another() {
        assert_eq!(names(3, "abc"), ["a", "b", "c"]);
        assert_eq!(names(4, "abc"), ["aa", "ab", "ac", "ba"]);
        assert_eq!(names(0, "abc"), [""; 0]);
        assert_eq!(names(3, "a"), [""; 0]);
        let many = names(200, LETTERS);
        assert!(many.iter().all(|name| name.len() == 3));
        let mut once = many.clone();
        once.dedup();
        assert_eq!(once.len(), 200);
        assert_eq!(letters(" J k;J1").as_deref(), Some("jk"));
        assert_eq!(letters("a1"), None);
        assert_eq!(letters(LETTERS).as_deref(), Some(LETTERS));
    }

    #[test]
    fn every_hint_has_a_chip_with_its_letters() {
        let names = names(40, LETTERS);
        let chips = Chips::new(&names, 2);
        assert_eq!(chips.places.len(), 40);
        let (width, height) = (chips.image.width() as usize, chips.image.height() as usize);
        for (index, &(left, top, wide, high)) in chips.places.iter().enumerate() {
            assert!(wide >= 20 && high >= 28, "{index}: {wide}x{high}");
            assert!(left + wide <= width && top + high <= height);
            // Light inside, with dark letters on it somewhere.
            let inside = chips.image.pixel((left + 3) as u32, (top + 3) as u32);
            assert_eq!(inside, Some([0xff, 0xe3, 0x8a, 255]));
            let dark = (left..left + wide).any(|x| {
                (top..top + high).any(|y| {
                    let pixel = chips.image.pixel(x as u32, y as u32);
                    pixel.is_some_and(|[r, ..]| r < 0x60)
                })
            });
            assert!(dark, "{index}");
        }
        // No two are in the same place.
        let mut places = chips.places.clone();
        places.sort_unstable();
        places.dedup_by_key(|place| (place.0, place.1));
        assert_eq!(places.len(), 40);
    }

    #[test]
    fn a_hint_is_chosen_once_its_letters_are_typed() {
        let place = |x: f32| (x, 10.0, 20.0, 10.0);
        let places = vec![place(0.0), place(100.0), place(200.0), place(300.0)];
        let mut hints = Hints::new(places, "abc", false);
        assert_eq!(hints.left().count(), 4);
        assert_eq!(hints.press('A'), Typed::More);
        assert_eq!(hints.left().count(), 3);
        assert_eq!(hints.press('c'), Typed::Chosen((210.0, 15.0)));
        hints.typed.clear();
        assert_eq!(hints.press('c'), Typed::Nothing);
    }
}
