//! What a browsing session remembers: each tab's back and forward list, and
//! the pages visited since the window opened.
//!
//! Nothing here is written to disk, so a session's history ends with it.

use std::time::{Duration, SystemTime};

/// One tab's back and forward list.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct History {
    entries: Vec<String>,
    /// The index of the page being shown. Meaningless while `entries` is empty.
    position: usize,
}

impl History {
    /// Records a newly visited page, dropping anything that was ahead of the current one.
    pub fn visit(&mut self, url: &str) {
        if self.current() == Some(url) {
            return;
        }
        if !self.entries.is_empty() {
            self.entries.truncate(self.position + 1);
        }
        self.entries.push(url.to_owned());
        self.position = self.entries.len() - 1;
    }

    /// The page being shown.
    pub fn current(&self) -> Option<&str> {
        self.entries.get(self.position).map(String::as_str)
    }

    /// Whether there is an earlier page to return to.
    pub fn can_go_back(&self) -> bool {
        self.position > 0
    }

    /// Whether a page was left by going back and can be returned to.
    pub fn can_go_forward(&self) -> bool {
        self.position + 1 < self.entries.len()
    }

    /// Steps back and returns the page to show, or `None` at the start of the list.
    pub fn back(&mut self) -> Option<&str> {
        if !self.can_go_back() {
            return None;
        }
        self.position -= 1;
        self.current()
    }

    /// Steps forward and returns the page to show, or `None` at the end of the list.
    pub fn forward(&mut self) -> Option<&str> {
        if !self.can_go_forward() {
            return None;
        }
        self.position += 1;
        self.current()
    }
}

/// A page that was loaded during the session.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Visit {
    /// The address that was loaded, after redirects.
    pub url: String,
    /// The page's title, or an empty string if it had none.
    pub title: String,
    /// How long it took to load.
    pub took: Duration,
    /// When it was loaded.
    pub at: SystemTime,
}

/// Escapes text for use in HTML content and double-quoted attributes.
pub fn escape(text: &str) -> String {
    text.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_new_history_has_nowhere_to_go() {
        let mut history = History::default();
        assert_eq!(history.current(), None);
        assert!(!history.can_go_back() && !history.can_go_forward());
        assert_eq!(history.back(), None);
        assert_eq!(history.forward(), None);
    }

    #[test]
    fn back_and_forward_walk_the_list() {
        let mut history = History::default();
        for url in ["a", "b", "c"] {
            history.visit(url);
        }
        assert_eq!(history.current(), Some("c"));
        assert_eq!(history.back(), Some("b"));
        assert_eq!(history.back(), Some("a"));
        assert_eq!(history.back(), None);
        assert!(history.can_go_forward());
        assert_eq!(history.forward(), Some("b"));
        assert_eq!(history.forward(), Some("c"));
        assert_eq!(history.forward(), None);
    }

    #[test]
    fn visiting_after_going_back_drops_the_forward_pages() {
        let mut history = History::default();
        for url in ["a", "b", "c"] {
            history.visit(url);
        }
        history.back();
        history.back();
        history.visit("d");
        assert!(!history.can_go_forward());
        assert_eq!(history.back(), Some("a"));
        assert_eq!(history.forward(), Some("d"));
    }

    #[test]
    fn visiting_the_current_page_again_adds_nothing() {
        let mut history = History::default();
        history.visit("a");
        history.visit("a");
        assert!(!history.can_go_back());
    }
}
