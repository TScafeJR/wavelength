//! What people choose about the browser itself: how it looks, where new tabs start, what it
//! searches with and what it remembers. Kept on disk as lines of a name and a value.

use std::path::PathBuf;
use std::time::SystemTime;

use crate::disk::{folder, newer, pack, store, unpack, written};
use crate::url::{encode_form, from_input};

const FILE: &str = "settings.tsv";
const FIRST_LINE: &str = "wavelength settings 1";
/// Longer values are not taken.
const LONGEST: usize = 2000;

/// Whether the window is light or dark.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum Theme {
    /// As the system is.
    #[default]
    System,
    /// Light.
    Light,
    /// Dark.
    Dark,
}

impl Theme {
    /// Every theme, with the name it is kept by and the one people read.
    pub const ALL: [(Self, &str, &str); 3] = [
        (Self::System, "system", "System"),
        (Self::Light, "light", "Light"),
        (Self::Dark, "dark", "Dark"),
    ];
}

/// What looks up words typed in the place of an address.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum Search {
    /// Google.
    #[default]
    Google,
    /// DuckDuckGo.
    DuckDuckGo,
    /// Bing.
    Bing,
    /// Nothing: what is typed is always an address.
    Off,
}

impl Search {
    /// Every choice, with the name it is kept by and the one people read.
    pub const ALL: [(Self, &str, &str); 4] = [
        (Self::Google, "google", "Google"),
        (Self::DuckDuckGo, "duckduckgo", "DuckDuckGo"),
        (Self::Bing, "bing", "Bing"),
        (Self::Off, "off", "Off"),
    ];

    /// The address that looks up some words.
    fn address(self, words: &str) -> Option<String> {
        let start = match self {
            Self::Google => "https://www.google.com/search",
            Self::DuckDuckGo => "https://duckduckgo.com/",
            Self::Bing => "https://www.bing.com/search",
            Self::Off => return None,
        };
        let query = encode_form(&[("q".to_owned(), words.to_owned())]);
        Some(format!("{start}?{query}"))
    }
}

/// How far a key scrolls a page.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum Step {
    /// A little.
    Small,
    /// A few lines.
    #[default]
    Medium,
    /// A good part of the window.
    Large,
}

impl Step {
    /// Every step, with the name it is kept by and the one people read.
    pub const ALL: [(Self, &str, &str); 3] = [
        (Self::Small, "small", "Small"),
        (Self::Medium, "medium", "Medium"),
        (Self::Large, "large", "Large"),
    ];

    /// The step in pixels.
    pub fn pixels(self) -> f32 {
        match self {
            Self::Small => 24.0,
            Self::Medium => 48.0,
            Self::Large => 120.0,
        }
    }
}

/// The words that are looked up when something is typed that is not an address: several words,
/// or anything after a question mark.
fn words(typed: &str) -> Option<&str> {
    let typed = typed.trim();
    if let Some(asked) = typed.strip_prefix('?') {
        return Some(asked.trim()).filter(|asked| !asked.is_empty());
    }
    let spaced = typed.contains(char::is_whitespace);
    // A file with spaces in its name is still a file.
    (spaced && !typed.contains("://") && std::fs::metadata(typed).is_err()).then_some(typed)
}

/// What a change to the settings came to.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Change {
    /// It was made.
    Made,
    /// There is no such setting, or no such value of it.
    Unknown,
    /// The value cannot be used, for this reason.
    Refused(String),
}

/// What people chose.
#[derive(Debug, Default)]
pub struct Settings {
    /// Whether the window is light or dark.
    pub theme: Theme,
    /// The address new tabs open on, or an empty string for the start page.
    pub home: String,
    /// What looks up words typed in the place of an address.
    pub search: Search,
    /// Whether pages may not run scripts.
    pub no_scripts: bool,
    /// Whether the pages that were visited are not remembered after the window closes.
    pub no_history: bool,
    /// The folder downloads go to, or an empty string for the usual one.
    pub downloads: String,
    /// Whether letters move through pages and tabs as they do in Vim.
    pub vim: bool,
    /// How far a key scrolls a page.
    pub scroll: Step,
    /// The letters put over links to follow them, or an empty string for the usual ones.
    pub hints: String,
    /// Lines of a newer version, which are kept as they are.
    others: Vec<(String, String)>,
    path: Option<PathBuf>,
    /// The file as it was last read or written.
    seen: Option<SystemTime>,
    /// Whether there is a file that could not be read, which is then left alone.
    unreadable: bool,
}

/// A folder as people write it, with `~` for their own.
fn expand(folder: &str) -> PathBuf {
    let home = std::env::var_os("HOME").map(PathBuf::from);
    match (folder.strip_prefix('~'), home) {
        (Some(rest), Some(home)) if rest.is_empty() || rest.starts_with('/') => {
            home.join(rest.trim_start_matches('/'))
        }
        _ => PathBuf::from(folder),
    }
}

impl Settings {
    /// Reads the settings of the person using this computer.
    pub fn open() -> Self {
        Self::at(folder().map(|folder| folder.join(FILE)))
    }

    /// Reads settings from a file, or starts with the usual ones. Without a path nothing is
    /// written.
    pub fn at(path: Option<PathBuf>) -> Self {
        let mut settings = Self {
            path,
            ..Self::default()
        };
        settings.refresh();
        settings
    }

    /// Reads the file again if something else has written it. Returns whether it did.
    pub fn refresh(&mut self) -> bool {
        let Some((when, text)) = self.path.as_ref().and_then(|path| newer(path, self.seen)) else {
            return false;
        };
        self.seen = Some(when);
        let text = text.filter(|text| text.lines().next() == Some(FIRST_LINE));
        self.unreadable = text.is_none();
        let Some(text) = text else {
            return false;
        };
        let path = self.path.take();
        *self = Self {
            path,
            seen: self.seen,
            ..Self::default()
        };
        for line in text.lines().skip(1) {
            let Some((name, value)) = line.split_once('\t') else {
                continue;
            };
            let value = unpack(value);
            // What this version does not know, or cannot use, a newer one may.
            if self.take(name, &value) != Change::Made {
                self.others.push((name.to_owned(), value));
            }
        }
        true
    }

    /// Takes a value as it is kept. Nothing is written.
    fn take(&mut self, name: &str, value: &str) -> Change {
        if value.len() > LONGEST {
            return Change::Refused("That is too long to keep.".to_owned());
        }
        let on = |value: &str| match value {
            "on" => Some(true),
            "off" => Some(false),
            _ => None,
        };
        let known = match name {
            "theme" => Theme::ALL
                .iter()
                .find(|(_, kept, _)| *kept == value)
                .map(|(theme, ..)| self.theme = *theme),
            "search" => Search::ALL
                .iter()
                .find(|(_, kept, _)| *kept == value)
                .map(|(search, ..)| self.search = *search),
            "scripts" => on(value).map(|on| self.no_scripts = !on),
            "vim" => on(value).map(|on| self.vim = on),
            "scroll" => Step::ALL
                .iter()
                .find(|(_, kept, _)| *kept == value)
                .map(|(step, ..)| self.scroll = *step),
            "hints" => {
                self.hints = match value.trim() {
                    "" => String::new(),
                    typed => crate::vim::letters(typed).unwrap_or_default(),
                };
                Some(())
            }
            "history" => on(value).map(|on| self.no_history = !on),
            "home" => {
                let typed = value.trim();
                self.home = match typed {
                    "" => String::new(),
                    typed => from_input(typed),
                };
                Some(())
            }
            "downloads" => {
                value.trim().clone_into(&mut self.downloads);
                Some(())
            }
            _ => None,
        };
        match known {
            Some(()) => Change::Made,
            None => Change::Unknown,
        }
    }

    /// Changes a setting, and keeps the change.
    pub fn set(&mut self, name: &str, value: &str) -> Change {
        // Another window may have changed others since.
        self.refresh();
        let typed = value.trim();
        if name == "downloads" && !typed.is_empty() && !expand(typed).is_dir() {
            return Change::Refused(format!("There is no folder at {typed}."));
        }
        if name == "hints" && !typed.is_empty() && crate::vim::letters(typed).is_none() {
            return Change::Refused("Links need at least two different letters.".to_owned());
        }
        let change = self.take(name, value);
        if change == Change::Made {
            self.others.retain(|(other, _)| other != name);
            self.save();
        }
        change
    }

    fn save(&mut self) {
        let Some(path) = self.path.as_ref().filter(|_| !self.unreadable) else {
            return;
        };
        let on = |on: bool| if on { "on" } else { "off" };
        let name_of = |names: &[(&str, bool)]| {
            let chosen = names.iter().find(|(_, chosen)| *chosen);
            chosen.map_or("", |(name, _)| name).to_owned()
        };
        let theme = Theme::ALL.map(|(theme, kept, _)| (kept, theme == self.theme));
        let search = Search::ALL.map(|(search, kept, _)| (kept, search == self.search));
        let scroll = Step::ALL.map(|(step, kept, _)| (kept, step == self.scroll));
        let mut lines = vec![
            ("theme".to_owned(), name_of(&theme)),
            ("home".to_owned(), self.home.clone()),
            ("search".to_owned(), name_of(&search)),
            ("scripts".to_owned(), on(!self.no_scripts).to_owned()),
            ("history".to_owned(), on(!self.no_history).to_owned()),
            ("downloads".to_owned(), self.downloads.clone()),
            ("vim".to_owned(), on(self.vim).to_owned()),
            ("scroll".to_owned(), name_of(&scroll)),
            ("hints".to_owned(), self.hints.clone()),
        ];
        lines.extend(self.others.iter().cloned());
        let mut out = format!("{FIRST_LINE}\n");
        for (name, value) in lines {
            out.push_str(&format!("{name}\t{}\n", pack(&value)));
        }
        if store(path, &out) {
            self.seen = written(path);
        }
    }

    /// The file they are in, as people write it.
    pub fn place(&self) -> Option<String> {
        self.path.as_deref().map(crate::disk::shown)
    }

    /// The address to load for what was typed: what looks up words, or the address itself.
    pub fn address_for(&self, typed: &str) -> String {
        let looked_up = words(typed).and_then(|words| self.search.address(words));
        looked_up.unwrap_or_else(|| from_input(typed))
    }

    /// The letters that are put over links.
    pub fn hint_letters(&self) -> &str {
        match self.hints.as_str() {
            "" => crate::vim::LETTERS,
            chosen => chosen,
        }
    }

    /// The folder downloads go to, if one was chosen and is still there.
    pub fn downloads_folder(&self) -> Option<PathBuf> {
        let folder = (!self.downloads.is_empty()).then(|| expand(&self.downloads));
        folder.filter(|folder| folder.is_dir())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn file(name: &str) -> PathBuf {
        let name = format!("wavelength-{}-{name}", std::process::id());
        std::env::temp_dir().join(name).join(FILE)
    }

    #[test]
    fn choices_are_kept_and_read_again() {
        let path = file("settings");
        let mut first = Settings::at(Some(path.clone()));
        assert_eq!((first.theme, first.search), (Theme::System, Search::Google));
        assert_eq!(first.set("theme", "dark"), Change::Made);
        assert_eq!(first.set("home", " example.com "), Change::Made);
        assert_eq!(first.set("scripts", "off"), Change::Made);
        assert_eq!(first.set("theme", "purple"), Change::Unknown);
        assert_eq!(first.set("nothing", "on"), Change::Unknown);
        let mut second = Settings::at(Some(path.clone()));
        assert_eq!(second.theme, Theme::Dark);
        assert_eq!(second.home, "https://example.com");
        assert!(second.no_scripts && !second.no_history);
        // Two windows do not undo what the other chose.
        assert_eq!(second.set("search", "duckduckgo"), Change::Made);
        first.seen = None;
        assert_eq!(first.set("history", "off"), Change::Made);
        let third = Settings::at(Some(path.clone()));
        assert_eq!(third.search, Search::DuckDuckGo);
        assert!(third.no_history && third.no_scripts);
        assert_eq!(third.theme, Theme::Dark);
        let _ = path.parent().map(std::fs::remove_dir_all);
    }

    #[test]
    fn what_is_not_known_is_left_alone() {
        let path = file("newer");
        let made = path.parent().map(std::fs::create_dir_all);
        assert!(made.is_some_and(|made| made.is_ok()));
        let text = format!("{FIRST_LINE}\ntheme\tsepia\nzoom\t1.5\nsearch\tbing\n");
        assert!(std::fs::write(&path, text).is_ok());
        let mut settings = Settings::at(Some(path.clone()));
        assert_eq!(
            (settings.theme, settings.search),
            (Theme::System, Search::Bing)
        );
        assert_eq!(settings.set("history", "off"), Change::Made);
        let text = std::fs::read_to_string(&path).unwrap_or_default();
        assert!(
            text.contains("zoom\t1.5\n") && text.contains("history\toff\n"),
            "{text}"
        );
        // A file of something else is not written over.
        assert!(std::fs::write(&path, "mine").is_ok());
        let mut settings = Settings::at(Some(path.clone()));
        assert_eq!(settings.set("theme", "dark"), Change::Made);
        assert_eq!(std::fs::read_to_string(&path).ok().as_deref(), Some("mine"));
        let _ = path.parent().map(std::fs::remove_dir_all);
    }

    #[test]
    fn words_are_looked_up_and_addresses_are_not() {
        let mut settings = Settings::at(None);
        assert_eq!(
            settings.address_for("rust & lang"),
            "https://www.google.com/search?q=rust+%26+lang"
        );
        assert_eq!(settings.address_for("example.com"), "https://example.com");
        assert_eq!(settings.address_for("localhost"), "http://localhost");
        assert_eq!(
            settings.address_for("https://a.test/?q=a b"),
            "https://a.test/?q=a b"
        );
        assert_eq!(settings.set("search", "duckduckgo"), Change::Made);
        assert_eq!(
            settings.address_for("? rust"),
            "https://duckduckgo.com/?q=rust"
        );
        assert_eq!(settings.set("search", "off"), Change::Made);
        // As it was before there was anything to look words up with.
        assert_eq!(settings.address_for("rust lang"), from_input("rust lang"));
    }

    #[test]
    fn keys_are_chosen_and_kept() {
        let path = file("keys");
        let mut settings = Settings::at(Some(path.clone()));
        assert!(!settings.vim && settings.scroll == Step::Medium);
        assert_eq!(settings.hint_letters(), crate::vim::LETTERS);
        assert_eq!(settings.set("vim", "on"), Change::Made);
        assert_eq!(settings.set("scroll", "large"), Change::Made);
        assert_eq!(settings.set("scroll", "huge"), Change::Unknown);
        assert_eq!(settings.set("hints", " JK l "), Change::Made);
        assert!(matches!(settings.set("hints", "a"), Change::Refused(_)));
        let again = Settings::at(Some(path.clone()));
        assert!(again.vim && again.scroll == Step::Large);
        assert_eq!(again.hint_letters(), "jkl");
        assert_eq!(settings.set("hints", ""), Change::Made);
        assert_eq!(settings.hint_letters(), crate::vim::LETTERS);
        let _ = path.parent().map(std::fs::remove_dir_all);
    }

    #[test]
    fn downloads_go_to_a_folder_that_is_there() {
        let mut settings = Settings::at(None);
        let folder = std::env::temp_dir();
        let folder = folder.to_string_lossy();
        assert_eq!(settings.set("downloads", &folder), Change::Made);
        assert!(settings.downloads_folder().is_some());
        let missing = format!("{folder}/wavelength-no-such-folder");
        assert!(matches!(
            settings.set("downloads", &missing),
            Change::Refused(_)
        ));
        assert_eq!(settings.downloads, folder);
        assert_eq!(settings.set("downloads", ""), Change::Made);
        assert!(settings.downloads_folder().is_none());
    }
}
