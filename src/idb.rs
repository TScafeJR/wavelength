//! What `indexedDB` keeps: for every origin its databases, each a description and named spaces
//! of keys and values, in key order. Keys come from scripts already written so that their order
//! as text is the order the standard gives them.
//!
//! Changes are made in transactions that hold them apart until they are committed. Databases of
//! web origins are kept on disk as a log of committed transactions, one file per origin.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::io::Write;
use std::ops::Bound;
use std::path::PathBuf;

/// A database, by its origin and name.
type Name = (String, String);
/// A key in a space.
type Place = (String, String);

#[derive(Debug, Default)]
struct Database {
    /// How the scripts describe it: its version, stores and indexes.
    meta: Option<String>,
    spaces: HashMap<String, BTreeMap<String, String>>,
}

#[derive(Debug)]
struct Transaction {
    database: Name,
    writes: BTreeMap<Place, Option<String>>,
    /// Spaces emptied, and everything written to them before.
    emptied: HashSet<String>,
    meta: Option<Option<String>>,
}

/// A range of keys to look at.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Range {
    /// The lowest key, and whether it is left out.
    pub low: Option<(String, bool)>,
    /// The highest key, and whether it is left out.
    pub high: Option<(String, bool)>,
}

fn bound(end: Option<&(String, bool)>) -> Bound<&str> {
    match end {
        None => Bound::Unbounded,
        Some((key, true)) => Bound::Excluded(key.as_str()),
        Some((key, false)) => Bound::Included(key.as_str()),
    }
}

impl Range {
    fn bounds(&self) -> (Bound<&str>, Bound<&str>) {
        (bound(self.low.as_ref()), bound(self.high.as_ref()))
    }

    fn holds(&self, key: &str) -> bool {
        let above = match &self.low {
            None => true,
            Some((low, open)) => key > low.as_str() || (!open && key == low),
        };
        let below = match &self.high {
            None => true,
            Some((high, open)) => key < high.as_str() || (!open && key == high),
        };
        above && below
    }
}

/// All databases of a session.
#[derive(Debug, Default)]
pub struct Store {
    databases: HashMap<Name, Database>,
    transactions: HashMap<u64, Transaction>,
    next: u64,
    /// Where origins keep their logs, if anywhere.
    folder: Option<PathBuf>,
    /// The origins that have been read from disk.
    read: HashSet<String>,
}

/// Escapes what separates the parts of a line of the log.
fn pack(text: &str) -> String {
    text.replace('\\', "\\\\")
        .replace('\t', "\\t")
        .replace('\n', "\\n")
        .replace('\r', "\\r")
}

fn unpack(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut chars = text.chars();
    while let Some(c) = chars.next() {
        match c {
            '\\' => out.push(match chars.next() {
                Some('t') => '\t',
                Some('n') => '\n',
                Some('r') => '\r',
                Some(other) => other,
                None => '\\',
            }),
            c => out.push(c),
        }
    }
    out
}

/// Whether an origin's databases are kept on disk.
fn lasts(origin: &str) -> bool {
    origin.starts_with("https://") || origin.starts_with("http://")
}

impl Store {
    /// Keeps the databases of web origins in a folder from now on.
    pub fn keep_in(&mut self, folder: PathBuf) {
        self.folder = Some(folder);
    }

    fn file(&self, origin: &str) -> Option<PathBuf> {
        let name: String = origin.bytes().map(|byte| format!("{byte:02x}")).collect();
        let folder = self.folder.as_ref().filter(|_| lasts(origin))?;
        Some(folder.join(format!("{name}.log")))
    }

    /// Reads what an origin has on disk, the first time it is asked about.
    fn load(&mut self, origin: &str) {
        if !self.read.insert(origin.to_owned()) {
            return;
        }
        let Some(text) = self
            .file(origin)
            .and_then(|file| std::fs::read_to_string(file).ok())
        else {
            return;
        };
        // Only transactions that were written to the end count.
        let mut pending: Vec<Vec<String>> = Vec::new();
        for line in text.lines() {
            let fields: Vec<String> = line.split('\t').map(unpack).collect();
            if fields.first().map(String::as_str) == Some("C") {
                for fields in pending.drain(..) {
                    self.replay(origin, &fields);
                }
            } else {
                pending.push(fields);
            }
        }
    }

    fn replay(&mut self, origin: &str, fields: &[String]) {
        let name = |db: &str| (origin.to_owned(), db.to_owned());
        match fields {
            [kind, db] if kind == "X" => {
                self.databases.remove(&name(db));
            }
            [kind, db, meta] if kind == "M" => {
                self.databases.entry(name(db)).or_default().meta = Some(meta.clone());
            }
            [kind, db, space] if kind == "E" => {
                let database = self.databases.entry(name(db)).or_default();
                database.spaces.remove(space);
            }
            [kind, db, space, key] if kind == "D" => {
                let database = self.databases.entry(name(db)).or_default();
                if let Some(entries) = database.spaces.get_mut(space) {
                    entries.remove(key);
                }
            }
            [kind, db, space, key, value] if kind == "P" => {
                let database = self.databases.entry(name(db)).or_default();
                let entries = database.spaces.entry(space.clone()).or_default();
                entries.insert(key.clone(), value.clone());
            }
            _ => {}
        }
    }

    /// The names of an origin's databases, with how scripts describe them.
    pub fn databases(&mut self, origin: &str) -> Vec<(String, String)> {
        self.load(origin);
        let mut found: Vec<(String, String)> = self
            .databases
            .iter()
            .filter(|((own, _), _)| own == origin)
            .filter_map(|((_, name), database)| Some((name.clone(), database.meta.clone()?)))
            .collect();
        found.sort();
        found
    }

    /// How scripts describe a database, if it exists.
    pub fn meta(&mut self, origin: &str, db: &str) -> Option<String> {
        self.load(origin);
        let name = (origin.to_owned(), db.to_owned());
        self.databases.get(&name)?.meta.clone()
    }

    /// Removes a database.
    pub fn delete(&mut self, origin: &str, db: &str) {
        self.load(origin);
        let name = (origin.to_owned(), db.to_owned());
        if self.databases.remove(&name).is_some() {
            self.append(origin, &[vec!["X".to_owned(), db.to_owned()]]);
        }
    }

    /// Starts a transaction on a database. Returns its number.
    pub fn begin(&mut self, origin: &str, db: &str) -> u64 {
        self.load(origin);
        self.next += 1;
        self.transactions.insert(
            self.next,
            Transaction {
                database: (origin.to_owned(), db.to_owned()),
                writes: BTreeMap::new(),
                emptied: HashSet::new(),
                meta: None,
            },
        );
        self.next
    }

    /// The description a transaction sees.
    pub fn meta_in(&self, transaction: u64) -> Option<String> {
        let open = self.transactions.get(&transaction)?;
        match &open.meta {
            Some(meta) => meta.clone(),
            None => self.databases.get(&open.database)?.meta.clone(),
        }
    }

    /// Changes the description, as a transaction.
    pub fn set_meta(&mut self, transaction: u64, meta: &str) {
        if let Some(open) = self.transactions.get_mut(&transaction) {
            open.meta = Some(Some(meta.to_owned()));
        }
    }

    /// The value under a key, as a transaction sees it.
    pub fn get(&self, transaction: u64, space: &str, key: &str) -> Option<String> {
        let open = self.transactions.get(&transaction)?;
        let place = (space.to_owned(), key.to_owned());
        if let Some(written) = open.writes.get(&place) {
            return written.clone();
        }
        if open.emptied.contains(space) {
            return None;
        }
        let database = self.databases.get(&open.database)?;
        database.spaces.get(space)?.get(key).cloned()
    }

    /// Writes a value under a key, or removes it.
    pub fn put(&mut self, transaction: u64, space: &str, key: &str, value: Option<&str>) {
        if let Some(open) = self.transactions.get_mut(&transaction) {
            let place = (space.to_owned(), key.to_owned());
            open.writes.insert(place, value.map(str::to_owned));
        }
    }

    /// Empties a space.
    pub fn empty(&mut self, transaction: u64, space: &str) {
        if let Some(open) = self.transactions.get_mut(&transaction) {
            open.writes.retain(|(own, _), _| own != space);
            open.emptied.insert(space.to_owned());
        }
    }

    /// The keys and values in a range of a space, in order or the other way round, as far as
    /// `most` goes.
    pub fn scan(
        &self,
        transaction: u64,
        space: &str,
        range: &Range,
        reverse: bool,
        most: usize,
    ) -> Vec<(String, String)> {
        let Some(open) = self.transactions.get(&transaction) else {
            return Vec::new();
        };
        let base = self
            .databases
            .get(&open.database)
            .and_then(|database| database.spaces.get(space))
            .filter(|_| !open.emptied.contains(space));
        let (low, high) = range.bounds();
        let empty = BTreeMap::new();
        let base = base.unwrap_or(&empty).range::<str, _>((low, high));
        let start = (space.to_owned(), String::new());
        let written = open
            .writes
            .range(start..)
            .take_while(|((own, _), _)| own == space)
            .filter(|((_, key), _)| range.holds(key))
            .map(|((_, key), value)| (key, value));
        // Both are in order; what was written wins.
        let mut merged: BTreeMap<&String, Option<&String>> =
            written.map(|(key, value)| (key, value.as_ref())).collect();
        let mut out = Vec::new();
        let take = |key: &String, value: &String, out: &mut Vec<(String, String)>| {
            out.push((key.clone(), value.clone()));
            out.len() >= most
        };
        if reverse {
            let mut base = base.rev().peekable();
            loop {
                let next_base = base.peek().map(|(key, _)| *key);
                let next_written = merged.keys().next_back().copied();
                let key = match (next_base, next_written) {
                    (None, None) => break,
                    (Some(a), Some(b)) if a > b => a,
                    (Some(a), None) => a,
                    (_, Some(b)) => b,
                };
                let shadowed = merged.remove(key);
                if next_base == Some(key) {
                    base.next();
                }
                let value = match shadowed {
                    Some(written) => written,
                    None => self.base_value(open, space, key),
                };
                if let Some(value) = value
                    && take(key, value, &mut out)
                {
                    break;
                }
            }
        } else {
            let mut base = base.peekable();
            loop {
                let next_base = base.peek().map(|(key, _)| *key);
                let next_written = merged.keys().next().copied();
                let key = match (next_base, next_written) {
                    (None, None) => break,
                    (Some(a), Some(b)) if a < b => a,
                    (Some(a), None) => a,
                    (_, Some(b)) => b,
                };
                let shadowed = merged.remove(key);
                if next_base == Some(key) {
                    base.next();
                }
                let value = match shadowed {
                    Some(written) => written,
                    None => self.base_value(open, space, key),
                };
                if let Some(value) = value
                    && take(key, value, &mut out)
                {
                    break;
                }
            }
        }
        out
    }

    fn base_value<'a>(&'a self, open: &Transaction, space: &str, key: &str) -> Option<&'a String> {
        let database = self.databases.get(&open.database)?;
        database.spaces.get(space)?.get(key)
    }

    /// Makes what a transaction did stand, and writes it down.
    pub fn commit(&mut self, transaction: u64) {
        let Some(open) = self.transactions.remove(&transaction) else {
            return;
        };
        let (origin, db) = open.database.clone();
        let mut log = Vec::new();
        let database = self.databases.entry(open.database).or_default();
        if let Some(meta) = open.meta {
            database.meta = meta.clone();
            if let Some(meta) = meta {
                log.push(vec!["M".to_owned(), db.clone(), meta]);
            }
        }
        for space in open.emptied {
            database.spaces.remove(&space);
            log.push(vec!["E".to_owned(), db.clone(), space]);
        }
        for ((space, key), value) in open.writes {
            let entries = database.spaces.entry(space.clone()).or_default();
            match value {
                Some(value) => {
                    entries.insert(key.clone(), value.clone());
                    log.push(vec!["P".to_owned(), db.clone(), space, key, value]);
                }
                None => {
                    entries.remove(&key);
                    log.push(vec!["D".to_owned(), db.clone(), space, key]);
                }
            }
        }
        if !log.is_empty() {
            self.append(&origin, &log);
        }
    }

    /// Gives up a transaction and everything it did.
    pub fn abort(&mut self, transaction: u64) {
        self.transactions.remove(&transaction);
    }

    /// Writes committed changes at the end of an origin's log.
    fn append(&mut self, origin: &str, lines: &[Vec<String>]) {
        let Some(file) = self.file(origin) else {
            return;
        };
        let mut text = String::new();
        for line in lines.iter().chain([&vec!["C".to_owned()]]) {
            let fields: Vec<String> = line.iter().map(|field| pack(field)).collect();
            text.push_str(&fields.join("\t"));
            text.push('\n');
        }
        if let Some(folder) = file.parent() {
            let _ = std::fs::create_dir_all(folder);
        }
        let mut options = std::fs::OpenOptions::new();
        options.append(true).create(true);
        #[cfg(unix)]
        std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
        if let Ok(mut out) = options.open(&file) {
            let _ = out.write_all(text.as_bytes());
        }
    }

    /// Removes everything of every origin, on disk too.
    pub fn clear(&mut self) {
        self.databases.clear();
        self.transactions.clear();
        if let Some(folder) = &self.folder {
            let _ = std::fs::remove_dir_all(folder);
        }
    }

    /// How many origins have databases.
    pub fn origins(&self) -> HashSet<String> {
        let origins = self.databases.keys().map(|(origin, _)| origin.clone());
        origins.collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn range(low: Option<(&str, bool)>, high: Option<(&str, bool)>) -> Range {
        let own = |end: Option<(&str, bool)>| end.map(|(key, open)| (key.to_owned(), open));
        Range {
            low: own(low),
            high: own(high),
        }
    }

    fn keys(found: &[(String, String)]) -> Vec<&str> {
        found.iter().map(|(key, _)| key.as_str()).collect()
    }

    #[test]
    fn transactions_see_their_own_writes_and_others_do_not() {
        let mut store = Store::default();
        let one = store.begin("https://a.test", "db");
        for key in ["b", "d", "f"] {
            store.put(one, "s", key, Some(&key.to_uppercase()));
        }
        store.put(one, "t", "a", Some("other"));
        store.commit(one);
        let two = store.begin("https://a.test", "db");
        store.put(two, "s", "c", Some("C"));
        store.put(two, "s", "d", None);
        store.put(two, "s", "e", Some("E2"));
        let all = Range::default();
        assert_eq!(
            keys(&store.scan(two, "s", &all, false, 100)),
            ["b", "c", "e", "f"]
        );
        assert_eq!(keys(&store.scan(two, "s", &all, true, 2)), ["f", "e"]);
        let some = range(Some(("b", true)), Some(("f", true)));
        assert_eq!(keys(&store.scan(two, "s", &some, false, 100)), ["c", "e"]);
        let three = store.begin("https://a.test", "db");
        assert_eq!(
            keys(&store.scan(three, "s", &all, false, 100)),
            ["b", "d", "f"]
        );
        assert_eq!(store.get(three, "s", "c"), None);
        store.abort(two);
        store.empty(three, "s");
        store.put(three, "s", "z", Some("Z"));
        assert_eq!(keys(&store.scan(three, "s", &all, false, 100)), ["z"]);
        assert_eq!(store.get(three, "t", "a").as_deref(), Some("other"));
        store.commit(three);
        let four = store.begin("https://a.test", "db");
        assert_eq!(keys(&store.scan(four, "s", &all, false, 100)), ["z"]);
        assert!(store.databases("https://b.test").is_empty());
    }

    #[test]
    fn web_origins_keep_theirs_on_disk() {
        let folder = std::env::temp_dir().join(format!("wavelength-{}-idb", std::process::id()));
        let _ = std::fs::remove_dir_all(&folder);
        let open = |folder: &PathBuf| {
            let mut store = Store::default();
            store.keep_in(folder.clone());
            store
        };
        let mut first = open(&folder);
        let one = first.begin("https://a.test", "notes");
        first.set_meta(one, "{\"version\":1}");
        first.put(one, "s", "k\t1", Some("line\nwith\\tabs"));
        first.commit(one);
        let gone = first.begin("https://a.test", "notes");
        first.put(gone, "s", "never", Some("x"));
        first.abort(gone);
        let page = first.begin("page 7", "notes");
        first.put(page, "s", "k", Some("v"));
        first.commit(page);
        let mut second = open(&folder);
        assert_eq!(
            second.databases("https://a.test"),
            [("notes".to_owned(), "{\"version\":1}".to_owned())]
        );
        let look = second.begin("https://a.test", "notes");
        assert_eq!(
            second.get(look, "s", "k\t1").as_deref(),
            Some("line\nwith\\tabs")
        );
        assert_eq!(second.get(look, "s", "never"), None);
        assert!(second.databases("page 7").is_empty());
        second.delete("https://a.test", "notes");
        assert!(open(&folder).databases("https://a.test").is_empty());
        // A transaction cut off half way through writing is left out.
        let file = second.file("https://a.test");
        if let Some(file) = file {
            let mut options = std::fs::OpenOptions::new();
            if let Ok(mut out) = options.append(true).open(&file) {
                let _ = out.write_all(b"M\tnotes\t{}\nP\tnotes\ts\tk\tv\n");
            }
        }
        assert!(open(&folder).databases("https://a.test").is_empty());
        let _ = std::fs::remove_dir_all(&folder);
    }
}
