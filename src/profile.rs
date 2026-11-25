//! What a session remembers for the sites it visits: cookies and storage.
//!
//! All of it is kept in memory. Nothing is written to disk, so it ends with the session.

use std::collections::HashMap;
use std::sync::{Mutex, MutexGuard, PoisonError};
use std::time::SystemTime;

use crate::cookies::{Cookies, From, same_site};
use crate::net::{Reply, Request};

/// How much one origin may store, in bytes of keys and values.
const QUOTA: usize = 5 * 1024 * 1024;
/// How many changes are remembered for other pages to catch up with.
const MAX_CHANGES: usize = 500;

/// One origin's stored items, in the order they were first added.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Items(Vec<(String, String)>);

impl Items {
    /// The value of a key.
    pub fn get(&self, key: &str) -> Option<&str> {
        let entry = self.0.iter().find(|(name, _)| name == key)?;
        Some(&entry.1)
    }

    /// Every key.
    pub fn keys(&self) -> impl Iterator<Item = &str> {
        self.0.iter().map(|(key, _)| key.as_str())
    }

    /// Stores a value. Returns `false` if there is no room for it.
    pub fn set(&mut self, key: &str, value: &str) -> bool {
        let others: usize = self
            .0
            .iter()
            .filter(|(name, _)| name != key)
            .map(|(name, value)| name.len() + value.len())
            .sum();
        if others + key.len() + value.len() > QUOTA {
            return false;
        }
        match self.0.iter_mut().find(|(name, _)| name == key) {
            Some((_, current)) => value.clone_into(current),
            None => self.0.push((key.to_owned(), value.to_owned())),
        }
        true
    }

    /// Removes a key.
    pub fn remove(&mut self, key: &str) {
        self.0.retain(|(name, _)| name != key);
    }

    /// Removes everything.
    pub fn clear(&mut self) {
        self.0.clear();
    }
}

/// A change to what an origin stores, which its other open pages are told about.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Change {
    /// The origin.
    pub origin: String,
    /// The page that made the change.
    pub page: u64,
    /// The address of that page.
    pub url: String,
    /// The key, or `None` when everything was removed.
    pub key: Option<String>,
    /// The value before.
    pub old: Option<String>,
    /// The value after.
    pub new: Option<String>,
}

#[derive(Debug, Default)]
struct Shared {
    items: HashMap<String, Items>,
    changes: Vec<Change>,
    /// How many changes were made before the first one still remembered.
    forgotten: usize,
    pages: u64,
}

/// What a session remembers, shared by all of its pages.
#[derive(Debug, Default)]
pub struct Profile {
    cookies: Mutex<Cookies>,
    storage: Mutex<Shared>,
}

/// Storage that belongs to one tab: `sessionStorage`, by origin.
#[derive(Debug, Default)]
pub struct TabStorage(Mutex<HashMap<String, Items>>);

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

impl TabStorage {
    /// Works on one origin's items.
    pub fn with<T>(&self, origin: &str, work: impl FnOnce(&mut Items) -> T) -> T {
        work(lock(&self.0).entry(origin.to_owned()).or_default())
    }
}

impl Profile {
    /// Adds the cookies a request should carry. They replace any it had.
    pub fn attach(&self, request: &mut Request, from: From) {
        request
            .headers
            .retain(|(name, _)| !name.eq_ignore_ascii_case("cookie"));
        if let Some(value) = lock(&self.cookies).get(&request.url, from, SystemTime::now()) {
            request.headers.push(("Cookie".to_owned(), value));
        }
    }

    /// Keeps the cookies a reply sets.
    pub fn keep(&self, reply: &Reply) {
        let mut cookies = lock(&self.cookies);
        for (name, value) in &reply.headers {
            if name == "set-cookie" {
                cookies.set(&reply.url, value, false, SystemTime::now());
            }
        }
    }

    /// What `document.cookie` says on a page.
    pub fn script_cookies(&self, url: &str) -> String {
        lock(&self.cookies)
            .get(url, From::Script, SystemTime::now())
            .unwrap_or_default()
    }

    /// Sets a cookie as `document.cookie = …` does.
    pub fn set_script_cookie(&self, url: &str, text: &str) {
        lock(&self.cookies).set(url, text, true, SystemTime::now());
    }

    /// Where a request from a page counts as coming from. `None` means no cookies go with it.
    pub fn subrequest(page: &str, target: &str) -> Option<From> {
        same_site(page, target).then_some(From::SameSite)
    }

    /// A number no other page of the session has.
    pub fn new_page(&self) -> u64 {
        let mut shared = lock(&self.storage);
        shared.pages += 1;
        shared.pages
    }

    /// Reads one origin's `localStorage`.
    pub fn read<T>(&self, origin: &str, work: impl FnOnce(&Items) -> T) -> T {
        work(
            lock(&self.storage)
                .items
                .entry(origin.to_owned())
                .or_default(),
        )
    }

    /// Changes `localStorage`: a value sets the key, no value removes it, and no key removes
    /// everything. Returns `false` if there is no room.
    pub fn write(
        &self,
        origin: &str,
        key: Option<&str>,
        value: Option<&str>,
        (page, url): (u64, &str),
    ) -> bool {
        let mut shared = lock(&self.storage);
        let items = shared.items.entry(origin.to_owned()).or_default();
        let old = key.and_then(|key| items.get(key)).map(str::to_owned);
        let nothing = match key {
            Some(_) => old.as_deref() == value,
            None => items.0.is_empty(),
        };
        if nothing {
            return true;
        }
        match (key, value) {
            (Some(key), Some(value)) => {
                if !items.set(key, value) {
                    return false;
                }
            }
            (Some(key), None) => items.remove(key),
            (None, _) => items.clear(),
        }
        shared.changes.push(Change {
            origin: origin.to_owned(),
            page,
            url: url.to_owned(),
            key: key.map(str::to_owned),
            old,
            new: value.map(str::to_owned),
        });
        if shared.changes.len() > MAX_CHANGES {
            shared.changes.remove(0);
            shared.forgotten += 1;
        }
        true
    }

    /// How many changes there have been.
    pub fn change_count(&self) -> usize {
        let shared = lock(&self.storage);
        shared.forgotten + shared.changes.len()
    }

    /// The changes after the first `seen` that a page should be told about, and the new count.
    pub fn changes(&self, seen: usize, origin: &str, page: u64) -> (Vec<Change>, usize) {
        let shared = lock(&self.storage);
        let start = seen
            .saturating_sub(shared.forgotten)
            .min(shared.changes.len());
        let news = shared.changes[start..]
            .iter()
            .filter(|change| change.origin == origin && change.page != page)
            .cloned()
            .collect();
        (news, shared.forgotten + shared.changes.len())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn origins_do_not_share_storage_and_pages_hear_of_changes() {
        let profile = Profile::default();
        let (one, two) = (profile.new_page(), profile.new_page());
        assert!(profile.write("https://a", Some("k"), Some("v"), (one, "https://a/")));
        assert_eq!(
            profile
                .read("https://a", |items| items.get("k").map(str::to_owned))
                .as_deref(),
            Some("v")
        );
        assert_eq!(profile.read("https://b", |items| items.keys().count()), 0);
        // Storing the same value again is not a change.
        assert!(profile.write("https://a", Some("k"), Some("v"), (one, "https://a/")));
        let (news, seen) = profile.changes(0, "https://a", two);
        assert_eq!((news.len(), seen), (1, 1));
        assert_eq!(news[0].new.as_deref(), Some("v"));
        assert_eq!(profile.changes(0, "https://a", one).0, []);
        assert_eq!(profile.changes(0, "https://b", two).0, []);
        assert_eq!(profile.changes(seen, "https://a", two).0, []);
    }

    #[test]
    fn storage_has_a_limit() {
        let mut items = Items::default();
        assert!(items.set("a", &"x".repeat(QUOTA - 1)));
        assert!(!items.set("b", "y"));
        assert!(items.set("a", "small") && items.set("b", "y"));
        assert_eq!(items.keys().collect::<Vec<_>>(), ["a", "b"]);
    }
}
