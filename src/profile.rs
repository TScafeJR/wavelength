//! What a session remembers for the sites it visits: cookies and storage.
//!
//! It is kept in memory. The window also keeps it on disk, for the next session: cookies that
//! are meant to last, and `localStorage`.

use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicBool, Ordering};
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
    /// The origins whose items changed since they were last kept.
    touched: HashSet<String>,
}

/// What a session remembers, shared by all of its pages.
#[derive(Debug, Default)]
pub struct Profile {
    cookies: Mutex<Cookies>,
    storage: Mutex<Shared>,
    /// Whether there may be something to keep.
    changed: AtomicBool,
    /// What `indexedDB` keeps.
    databases: Mutex<crate::idb::Store>,
    /// The pages that have each database open, and how often.
    connected: Mutex<HashMap<(String, String), HashMap<u64, usize>>>,
    /// The databases whose pages are asked to close them, by the pages that ask.
    closing: Mutex<HashMap<(String, String), u64>>,
    /// Whether each site may listen, as far as that was decided in this session.
    listening: Mutex<HashMap<String, bool>>,
    /// The same for reading the clipboard.
    pasting: Mutex<HashMap<String, bool>>,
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
    /// Whether a site may listen, if that has been decided.
    pub fn may_listen(&self, origin: &str) -> Option<bool> {
        lock(&self.listening).get(origin).copied()
    }

    /// Whether a site may read the clipboard, if that has been decided.
    pub fn may_paste(&self, origin: &str) -> Option<bool> {
        lock(&self.pasting).get(origin).copied()
    }

    /// Decides whether a site may read the clipboard.
    pub fn let_paste(&self, origin: &str, allowed: bool) {
        lock(&self.pasting).insert(origin.to_owned(), allowed);
    }

    /// Decides whether a site may listen.
    pub fn let_listen(&self, origin: &str, allowed: bool) {
        lock(&self.listening).insert(origin.to_owned(), allowed);
    }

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
                self.changed.store(true, Ordering::Relaxed);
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
        self.changed.store(true, Ordering::Relaxed);
    }

    /// Where a request from a page counts as coming from. `None` means no cookies go with it.
    pub fn subrequest(page: &str, target: &str) -> Option<From> {
        same_site(page, target).then_some(From::SameSite)
    }

    /// A number no other page has, in this session or another.
    pub fn new_page(&self) -> u64 {
        static PAGES: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
        PAGES.fetch_add(1, Ordering::Relaxed) + 1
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
        shared.touched.insert(origin.to_owned());
        self.changed.store(true, Ordering::Relaxed);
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

    /// Whether something changed since it was last asked.
    pub fn take_changed(&self) -> bool {
        self.changed.swap(false, Ordering::Relaxed)
    }

    /// Whether there is something that is not on disk yet.
    pub fn is_touched(&self) -> bool {
        lock(&self.cookies).is_touched() || !lock(&self.storage).touched.is_empty()
    }

    /// Takes in what is kept on disk, except where something changed here since: rows of a
    /// cookie's fields, or of an origin, a key and a value.
    pub fn adopt(&self, rows: &[Vec<String>]) {
        let cookies = rows.iter().filter(|row| row.len() > 3);
        let cookies: Vec<Vec<String>> = cookies.cloned().collect();
        lock(&self.cookies).adopt(&cookies, SystemTime::now());
        let mut shared = lock(&self.storage);
        let touched = shared.touched.clone();
        shared.items.retain(|origin, _| touched.contains(origin));
        for row in rows {
            if let [origin, key, value] = &row[..]
                && !touched.contains(origin)
            {
                let items = shared.items.entry(origin.clone()).or_default();
                items.set(key, value);
            }
        }
    }

    /// What is to be kept on disk, as [`Profile::adopt`] takes it in.
    pub fn kept(&self) -> Vec<Vec<String>> {
        let mut rows = lock(&self.cookies).kept(SystemTime::now());
        let mut shared = lock(&self.storage);
        shared.touched.clear();
        let mut origins: Vec<_> = shared.items.iter().collect();
        origins.sort_by_key(|(origin, _)| origin.as_str());
        for (origin, items) in origins {
            // Other pages have an origin of their own, which nothing can return to.
            if origin.starts_with("http") {
                let row = |(key, value): &(String, String)| {
                    vec![origin.clone(), key.clone(), value.clone()]
                };
                rows.extend(items.0.iter().map(row));
            }
        }
        rows
    }

    /// What `indexedDB` keeps.
    pub fn databases(&self) -> MutexGuard<'_, crate::idb::Store> {
        lock(&self.databases)
    }

    /// Notes that a page opened a database, or closed it.
    pub fn connect(&self, database: (String, String), page: u64, opened: bool) {
        let mut connected = lock(&self.connected);
        let pages = connected.entry(database).or_default();
        let count = pages.entry(page).or_default();
        *count = if opened {
            *count + 1
        } else {
            count.saturating_sub(1)
        };
        pages.retain(|_, count| *count > 0);
    }

    /// Forgets the databases a page had open, as it goes.
    pub fn disconnect(&self, page: u64) {
        let mut connected = lock(&self.connected);
        for pages in connected.values_mut() {
            pages.remove(&page);
        }
        lock(&self.closing).retain(|_, asking| *asking != page);
    }

    /// How often other pages have a database open.
    pub fn others(&self, database: &(String, String), page: u64) -> usize {
        let connected = lock(&self.connected);
        let pages = connected.get(database);
        let others = pages.into_iter().flatten().filter(|(own, _)| **own != page);
        others.map(|(_, count)| count).sum()
    }

    /// Asks the other pages that have a database open to close it.
    pub fn ask_to_close(&self, database: (String, String), page: u64) {
        lock(&self.closing).insert(database, page);
    }

    /// The databases of an origin that a page is asked to close.
    pub fn asked_to_close(&self, origin: &str, page: u64) -> Vec<String> {
        let mut closing = lock(&self.closing);
        let connected = lock(&self.connected);
        let mine = |database: &(String, String)| {
            connected
                .get(database)
                .is_some_and(|pages| pages.contains_key(&page))
        };
        let asked: Vec<(String, String)> = closing
            .iter()
            .filter(|((own, _), asking)| own == origin && **asking != page)
            .map(|(database, _)| database.clone())
            .filter(mine)
            .collect();
        // Once all have closed it, nobody waits any more.
        closing.retain(|database, asking| {
            connected
                .get(database)
                .is_some_and(|pages| pages.keys().any(|own| own != asking))
        });
        asked.into_iter().map(|(_, name)| name).collect()
    }

    /// Removes the cookies and what is stored of every site.
    pub fn clear(&self) {
        lock(&self.databases).clear();
        lock(&self.cookies).clear();
        let mut shared = lock(&self.storage);
        let origins: Vec<String> = shared.items.drain().map(|(origin, _)| origin).collect();
        shared.touched.extend(origins);
        self.changed.store(true, Ordering::Relaxed);
    }

    /// How many sites there is something kept of.
    pub fn site_count(&self) -> usize {
        let mut sites = lock(&self.cookies).sites();
        let databases = lock(&self.databases).origins();
        let hosts = databases
            .iter()
            .filter_map(|origin| crate::policy::host(origin));
        sites.extend(hosts.map(|host| crate::cookies::site(&host).to_owned()));
        let shared = lock(&self.storage);
        let stored = shared.items.iter().filter(|(_, items)| !items.0.is_empty());
        sites.extend(
            stored
                .filter_map(|(origin, _)| crate::policy::host(origin))
                .map(|host| crate::cookies::site(&host).to_owned()),
        );
        sites.len()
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
