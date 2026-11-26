//! The pages that have been visited, for finding them again while an address is typed.
//!
//! How much a page is liked is its heat: every visit counts for half as much two weeks later.
//! It is kept as a logarithm of visits counted from 1970, which only a visit changes, so that
//! the order of pages stays right in the tries without going over them as time passes.

use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use crate::bookmarks::{Bookmark, can_keep};
use crate::disk::{folder, store};
use crate::trie::Trie;

const FILE: &str = "visited.tsv";
const FIRST_LINE: &str = "wavelength visited 1";
const MAX_FILE: u64 = 32 * 1024 * 1024;
/// The most pages that are remembered.
const MOST: usize = 4000;
/// Longer addresses are not remembered.
const LONGEST: usize = 2000;
const HALF_LIFE: f64 = 14.0 * 24.0 * 3600.0;
/// How many visits it counts for that an address was typed, and that a page was kept.
const TYPED: f64 = 2.0;
const KEPT: f64 = 4.0;
/// How much more a page counts for, as a logarithm, where its address starts with what is typed.
const ADDRESS: f64 = 3.0;
/// How much more the front page of a host counts for, while the host is typed.
const FRONT: f64 = 1.0;
/// How many words of a title are looked up.
const WORDS: usize = 12;

/// A page that has been visited, or is kept.
#[derive(Debug, Clone, PartialEq)]
pub struct Site {
    /// Its address.
    pub url: String,
    /// What it is called, or an empty string.
    pub title: String,
    /// How often it was visited.
    pub visits: u32,
    /// When it was last visited, in seconds since 1970.
    pub last: u64,
    /// How long it last took to load, if that is known.
    pub took: Option<Duration>,
    heat: f64,
}

/// The front page of a host.
#[derive(Debug, Clone)]
struct Home {
    key: String,
    url: String,
    heat: f64,
}

/// How an address being typed could go on.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Ending {
    /// What is left to type.
    pub rest: String,
    /// The whole address it then is.
    pub url: String,
}

/// A part that addresses being typed go on with.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Turn {
    /// The part, which ends in a slash.
    pub name: String,
    /// The address up to there, as it is typed.
    pub typed: String,
    /// How many pages lie beyond it.
    pub pages: usize,
}

/// All pages that are remembered.
#[derive(Debug, Default)]
pub struct Sites {
    list: Vec<Option<Site>>,
    by_url: HashMap<String, u32>,
    homes: Vec<Home>,
    /// Hosts, for the numbers of their homes.
    hosts: Trie,
    /// Whole addresses, for the numbers of pages.
    pages: Trie,
    /// Titles and hosts from each of their words on, for the numbers of pages.
    words: Trie,
    path: Option<PathBuf>,
    /// The file as it was last read or written.
    seen: Option<SystemTime>,
    unreadable: bool,
    /// Pages that were forgotten here, and may still be in the file.
    forgotten: HashSet<String>,
}

fn seconds(when: SystemTime) -> u64 {
    when.duration_since(UNIX_EPOCH)
        .map_or(0, |since| since.as_secs())
}

/// The logarithm of one visit at a time.
fn heat_at(seconds: u64) -> f64 {
    seconds as f64 / HALF_LIFE
}

fn add_heat(a: f64, b: f64) -> f64 {
    let (more, less) = (a.max(b), a.min(b));
    if less == f64::NEG_INFINITY {
        return more;
    }
    more + (less - more).exp2().ln_1p() / std::f64::consts::LN_2
}

/// An address as it is typed: its scheme, and the rest without what every address has.
fn split(url: &str) -> (&str, &str) {
    let (scheme, rest) = url.split_once("://").unwrap_or(("", url));
    let bare = rest
        .get(..4)
        .is_some_and(|w| w.eq_ignore_ascii_case("www."));
    (scheme, if bare { &rest[4..] } else { rest })
}

/// What an address is found under. It is as long as the address without its scheme.
fn key_of(url: &str) -> String {
    split(url).1.to_ascii_lowercase()
}

/// The end of the host in an address without its scheme.
fn host_end(rest: &str) -> usize {
    rest.find(['/', '?', '#']).unwrap_or(rest.len())
}

/// An address as it is remembered, if it is one that can be.
fn clean(url: &str) -> Option<String> {
    let url = url.split('#').next().unwrap_or_default();
    let plain = !url.contains(|c: char| c.is_control() || c.is_whitespace());
    if !can_keep(url) || !plain || url.len() > LONGEST {
        return None;
    }
    let (_, rest) = url.split_once("://")?;
    let end = host_end(rest);
    // Addresses with a name and password in them are nobody's to find.
    if rest[..end].contains('@') {
        return None;
    }
    let slash = if end == rest.len() { "/" } else { "" };
    Some(format!("{url}{slash}"))
}

/// A text from each of its words on.
fn from_words(text: &str) -> Vec<String> {
    let text = text.to_lowercase();
    let mut before = ' ';
    let mut starts = Vec::new();
    for (at, c) in text.char_indices() {
        if c.is_alphanumeric() && !before.is_alphanumeric() && starts.len() < WORDS {
            starts.push(at);
        }
        before = c;
    }
    let cut = |at: usize| text[at..].chars().take(48).collect();
    starts.into_iter().map(cut).collect()
}

impl Site {
    /// The texts it is found under besides its address.
    fn words(&self) -> Vec<String> {
        let key = key_of(&self.url);
        let host = &key[..host_end(&key)];
        let labels = host
            .char_indices()
            .filter(|&(at, c)| c == '.' && host[at + 1..].contains('.'))
            .map(|(at, _)| host[at + 1..].to_owned());
        let mut words: Vec<String> = from_words(&self.title).into_iter().chain(labels).collect();
        words.sort();
        words.dedup();
        words
    }

    /// Whether it goes on disk. What was asked for once may have been meant to be used once.
    fn lasts(&self) -> bool {
        self.visits > 1 || (self.visits == 1 && !self.url.contains('?'))
    }

    fn is_secure(&self) -> bool {
        self.url.starts_with("https:")
    }
}

impl Sites {
    /// Reads the pages the person using this computer has visited.
    pub fn open() -> Self {
        Self::at(folder().map(|folder| folder.join(FILE)))
    }

    /// Reads pages from a file, or starts without any. Without a path nothing is written.
    pub fn at(path: Option<PathBuf>) -> Self {
        let mut sites = Self {
            path,
            ..Self::default()
        };
        sites.refresh();
        sites
    }

    fn site(&self, id: u32) -> Option<&Site> {
        self.list.get(id as usize)?.as_ref()
    }

    fn all(&self) -> impl Iterator<Item = &Site> {
        self.list.iter().flatten()
    }

    /// Puts a page in, or what is new about one.
    fn put(&mut self, site: Site) {
        let id = match self.by_url.get(&site.url) {
            Some(&id) => id,
            None => {
                self.list.push(None);
                let id = self.list.len() as u32 - 1;
                self.by_url.insert(site.url.clone(), id);
                id
            }
        };
        let words = site.words();
        if let Some(before) = self.list[id as usize].take() {
            for old in before.words() {
                if !words.contains(&old) {
                    self.words.remove(&old, id);
                }
            }
        }
        for word in &words {
            self.words.set(word, id, site.heat);
        }
        self.pages.set(&key_of(&site.url), id, site.heat);
        self.list[id as usize] = Some(site);
    }

    /// Adds to the heat of the host of an address.
    fn warm(&mut self, url: &str, heat: f64) {
        let (scheme, rest) = split(url);
        let end = host_end(rest);
        if end == 0 || !scheme.starts_with("http") {
            return;
        }
        let key = rest[..end].to_ascii_lowercase();
        let front = url.len() - rest.len() + end;
        let home = format!("{}/", &url[..front]);
        let known = self.hosts.exact(&key).first().map(|&(id, _)| id);
        let id = known.unwrap_or_else(|| {
            self.homes.push(Home {
                key: key.clone(),
                url: home.clone(),
                heat: f64::NEG_INFINITY,
            });
            self.homes.len() as u32 - 1
        });
        let entry = &mut self.homes[id as usize];
        entry.heat = add_heat(entry.heat, heat);
        // The way it was last reached, but never from a safe one to one that is not.
        if scheme == "https" || !entry.url.starts_with("https:") {
            entry.url = home;
        }
        let heat = entry.heat;
        self.hosts.set(&key, id, heat);
    }

    /// A page was visited.
    pub fn visit(&mut self, url: &str, title: &str, took: Duration, now: SystemTime) {
        let Some(url) = clean(url) else {
            return;
        };
        self.refresh();
        self.forgotten.remove(&url);
        let heat = heat_at(seconds(now));
        let known = self.by_url.get(&url).and_then(|&id| self.site(id)).cloned();
        let before = known.as_ref().map_or(f64::NEG_INFINITY, |site| site.heat);
        let title: String = title.split_whitespace().collect::<Vec<_>>().join(" ");
        self.put(Site {
            title: match (title.is_empty(), &known) {
                (true, Some(known)) => known.title.clone(),
                _ => title,
            },
            visits: known.map_or(0, |known| known.visits).saturating_add(1),
            last: seconds(now),
            took: Some(took),
            heat: add_heat(before, heat),
            url: url.clone(),
        });
        self.warm(&url, heat);
        self.trim();
        self.save();
    }

    /// The address of a page that was just visited had been typed.
    pub fn was_typed(&mut self, url: &str, now: SystemTime) {
        let known = clean(url).and_then(|url| self.by_url.get(&url).copied());
        if let Some(mut site) = known.and_then(|id| self.site(id)).cloned() {
            let more = heat_at(seconds(now)) + TYPED.log2();
            site.heat = add_heat(site.heat, more);
            let url = site.url.clone();
            self.put(site);
            self.warm(&url, more);
            self.save();
        }
    }

    /// Makes pages that are kept findable.
    pub fn know(&mut self, kept: &[Bookmark]) {
        for page in kept {
            let Some(url) = clean(&page.url) else {
                continue;
            };
            let heat = heat_at(page.added) + KEPT.log2();
            let known = self.by_url.get(&url).and_then(|&id| self.site(id));
            if known.is_some_and(|site| site.heat >= heat) {
                continue;
            }
            let known = known.cloned();
            self.put(Site {
                title: match page.title.as_str() {
                    "" => known.as_ref().map_or("", |known| &known.title).to_owned(),
                    title => title.to_owned(),
                },
                visits: known.as_ref().map_or(0, |known| known.visits),
                last: known.as_ref().map_or(0, |known| known.last),
                took: page.took.or(known.and_then(|known| known.took)),
                heat,
                url: url.clone(),
            });
            self.warm(&url, heat);
        }
    }

    fn drop_page(&mut self, url: &str) {
        let Some(id) = self.by_url.remove(url) else {
            return;
        };
        let Some(site) = self.list[id as usize].take() else {
            return;
        };
        for word in site.words() {
            self.words.remove(&word, id);
        }
        let key = key_of(url);
        self.pages.remove(&key, id);
        // What is left of its host is counted again.
        let host = key[..host_end(&key)].to_owned();
        let Some(&(home, _)) = self.hosts.exact(&host).first() else {
            return;
        };
        let mut heat = f64::NEG_INFINITY;
        for found in self.pages.top(&host) {
            if found.key[host.len()..].starts_with(['/', '?']) {
                heat = add_heat(heat, found.score);
            }
        }
        self.homes[home as usize].heat = heat;
        match heat == f64::NEG_INFINITY {
            true => self.hosts.remove(&host, home),
            false => self.hosts.set(&host, home, heat),
        }
    }

    /// Forgets a page.
    pub fn forget(&mut self, url: &str) {
        self.refresh();
        self.drop_page(url);
        self.forgotten.insert(url.to_owned());
        self.save();
    }

    /// Forgets all pages.
    pub fn forget_all(&mut self) {
        self.refresh();
        let urls: Vec<String> = self.all().map(|site| site.url.clone()).collect();
        self.forgotten.extend(urls);
        *self = Self {
            path: self.path.take(),
            seen: self.seen,
            unreadable: self.unreadable,
            forgotten: std::mem::take(&mut self.forgotten),
            ..Self::default()
        };
        self.save();
    }

    /// How many pages are remembered.
    pub fn len(&self) -> usize {
        self.all().filter(|site| site.visits > 0).count()
    }

    /// Forgets the pages that are liked least, when there are too many.
    fn trim(&mut self) {
        if self.by_url.len() <= MOST {
            return;
        }
        let mut pages: Vec<(f64, String)> = self
            .all()
            .map(|site| (site.heat, site.url.clone()))
            .collect();
        pages.sort_by(|a, b| a.0.total_cmp(&b.0));
        for (_, url) in pages.iter().take(MOST / 10) {
            self.drop_page(url);
        }
    }

    /// How an address is most likely to go on: up to the end of the host, and after that to the
    /// end of a page's address. Nothing is left to type where it is already one.
    pub fn ending(&self, typed: &str) -> Option<Ending> {
        let typed = typed.trim_start();
        if typed.contains(char::is_whitespace) {
            return None;
        }
        let (scheme, rest) = split(typed);
        let needle = rest.to_ascii_lowercase();
        if needle.is_empty() {
            return None;
        }
        let fits = |url: &str| scheme.is_empty() || split(url).0.eq_ignore_ascii_case(scheme);
        let whole = |url: &str| {
            let full = split(url).1;
            Some(Ending {
                rest: full.get(needle.len()..)?.to_owned(),
                url: url.to_owned(),
            })
        };
        if host_end(&needle) == needle.len() {
            let home = |id: u32| self.homes.get(id as usize);
            let exact = self.hosts.exact(&needle).iter().map(|&(id, _)| id);
            let id = exact.chain(self.hosts.top(&needle).map(|found| found.id));
            let home = id.filter_map(home).find(|home| fits(&home.url))?;
            return Some(Ending {
                rest: home.key[needle.len()..].to_owned(),
                url: home.url.clone(),
            });
        }
        // Between addresses that only differ in their scheme, the safe one is meant.
        let mut exact: Vec<&Site> = self
            .pages
            .exact(&needle)
            .iter()
            .filter_map(|&(id, _)| self.site(id))
            .filter(|site| fits(&site.url))
            .collect();
        exact.sort_by_key(|site| !site.is_secure());
        if let Some(site) = exact.first() {
            return whole(&site.url);
        }
        let mut pages = self.pages.top(&needle).filter_map(|p| self.site(p.id));
        whole(&pages.find(|site| fits(&site.url))?.url)
    }

    /// The pages that are most likely meant, best first, and whether what is typed has to be
    /// read with a slip of the fingers for that.
    pub fn suggest(&self, typed: &str, most: usize) -> (Vec<&Site>, bool) {
        let typed = typed.trim();
        let (scheme, rest) = split(typed);
        let needle = rest.to_ascii_lowercase();
        let lower = typed.to_lowercase();
        let tokens: Vec<&str> = lower.split_whitespace().collect();
        let fits =
            |site: &Site| scheme.is_empty() || split(&site.url).0.eq_ignore_ascii_case(scheme);
        let reach = most * 8;
        let mut found: Vec<(f64, u32)> = Vec::new();
        if tokens.len() < 2 {
            let pages = self.pages.top(&needle).take(reach);
            let in_host = host_end(&needle) == needle.len() && !needle.is_empty();
            found.extend(pages.map(|page| {
                let front = in_host && host_end(&page.key) + 1 == page.key.len();
                let more = if front { ADDRESS + FRONT } else { ADDRESS };
                (page.score + more, page.id)
            }));
        }
        // The longest word leaves the fewest pages, and the others have to be there too.
        let longest = tokens.iter().max_by_key(|token| token.len());
        if let Some(longest) = longest.filter(|_| scheme.is_empty()) {
            let has = |site: &Site| {
                let words = site.words();
                let key = key_of(&site.url);
                let there = |token: &&str| {
                    key.contains(*token) || words.iter().any(|word| word.starts_with(*token))
                };
                tokens.iter().all(there)
            };
            let pages = self.words.top(longest).chain(self.pages.top(longest));
            let pages = pages.filter(|page| self.site(page.id).is_some_and(has));
            found.extend(pages.take(reach).map(|page| (page.score, page.id)));
        }
        let mut slipped = false;
        if found.is_empty() && tokens.len() == 1 && needle.len() > 3 {
            let end = host_end(&needle);
            let hosts = self.hosts.near(&needle[..end]).take(most);
            for host in hosts {
                let pages = self.pages.top(&host.key).take(most);
                let pages = pages.filter(|page| page.key[host.key.len()..].starts_with('/'));
                found.extend(pages.map(|page| {
                    let front = page.key.len() == host.key.len() + 1;
                    (page.score + if front { FRONT } else { 0.0 }, page.id)
                }));
            }
            slipped = !found.is_empty();
        }
        found.sort_by(|a, b| b.0.total_cmp(&a.0));
        let mut keys = HashSet::new();
        let pages = found
            .into_iter()
            .filter_map(|(_, id)| self.site(id))
            .filter(|site| fits(site) && keys.insert(key_of(&site.url)))
            .take(most)
            .collect();
        (pages, slipped)
    }

    /// Where pages that begin with an address being typed divide, best first.
    pub fn turns(&self, typed: &str, most: usize) -> Vec<Turn> {
        let (_, rest) = split(typed.trim_start());
        let before = &typed[..typed.len() - rest.len()];
        let mut needle = rest.to_ascii_lowercase();
        if needle.is_empty() || needle.contains(char::is_whitespace) {
            return Vec::new();
        }
        if host_end(&needle) == needle.len() {
            match self.hosts.exact(&needle) {
                [] => return Vec::new(),
                _ => needle.push('/'),
            }
        }
        let start = needle.rfind('/').map_or(0, |at| at + 1);
        let mut branches = self.pages.branches(&needle);
        // What follows a question mark is no folder.
        branches.retain(|branch| !branch.key.contains('?'));
        // A single way on is what is suggested anyway.
        if branches.len() < 2 {
            return Vec::new();
        }
        let turn = |key: &str, pages: usize| {
            let first = self.pages.top(key).next()?;
            let full = split(&self.site(first.id)?.url).1.get(..key.len())?;
            Some(Turn {
                name: full.get(start..)?.to_owned(),
                typed: format!("{before}{full}"),
                pages,
            })
        };
        let turns = branches.iter().take(most);
        turns.filter_map(|b| turn(&b.key, b.count)).collect()
    }

    /// Reads the file again if something else has written it.
    fn refresh(&mut self) {
        let Some(path) = &self.path else {
            return;
        };
        let Ok(about) = std::fs::metadata(path) else {
            return;
        };
        let written = about.modified().ok();
        if written == self.seen && self.seen.is_some() {
            return;
        }
        let text = match about.len() <= MAX_FILE {
            true => std::fs::read_to_string(path).ok(),
            false => None,
        };
        let text = text.filter(|text| text.lines().next() == Some(FIRST_LINE));
        self.seen = written;
        self.unreadable = text.is_none();
        let newest = heat_at(seconds(SystemTime::now())) + 16.0;
        for line in text.unwrap_or_default().lines().skip(1) {
            let Some(site) = read(line) else {
                continue;
            };
            if self.forgotten.contains(&site.url) || !site.heat.is_finite() || site.heat > newest {
                continue;
            }
            let known = self.by_url.get(&site.url).and_then(|&id| self.site(id));
            let before = known.map_or(f64::NEG_INFINITY, |known| known.heat);
            if site.heat <= before {
                continue;
            }
            let (url, heat) = (site.url.clone(), site.heat);
            self.put(site);
            self.warm(&url, heat);
        }
    }

    fn save(&mut self) {
        let Some(path) = self.path.as_ref().filter(|_| !self.unreadable) else {
            return;
        };
        let mut out = format!("{FIRST_LINE}\n");
        for site in self.all().filter(|site| site.lasts()) {
            let took = site.took.map(|took| took.as_millis().to_string());
            out.push_str(&format!(
                "{}\t{}\t{}\t{}\t{}\t{}\n",
                site.heat,
                site.visits,
                site.last,
                took.unwrap_or_default(),
                site.url,
                site.title.replace(char::is_control, " "),
            ));
        }
        if store(path, &out) {
            let about = std::fs::metadata(path);
            self.seen = about.and_then(|about| about.modified()).ok();
        }
    }
}

fn read(line: &str) -> Option<Site> {
    let mut fields = line.splitn(6, '\t');
    let heat = fields.next()?.parse().ok()?;
    let visits = fields.next()?.parse().ok()?;
    let last = fields.next()?.parse().ok()?;
    let took = fields.next()?.parse().ok().map(Duration::from_millis);
    let url = fields.next()?;
    Some(Site {
        url: clean(url).filter(|clean| clean == url)?,
        title: fields.next()?.to_owned(),
        visits,
        last,
        took,
        heat,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    const DAY: u64 = 24 * 3600;
    const NOW: u64 = 1_790_000_000;

    fn at(seconds: u64) -> SystemTime {
        UNIX_EPOCH + Duration::from_secs(seconds)
    }

    fn visit(sites: &mut Sites, url: &str, title: &str, seconds: u64) {
        sites.visit(url, title, Duration::from_millis(300), at(seconds));
    }

    fn some() -> Sites {
        let mut sites = Sites::default();
        visit(
            &mut sites,
            "https://news.ycombinator.com/",
            "Hacker News",
            NOW,
        );
        visit(
            &mut sites,
            "https://news.ycombinator.com/newest",
            "New Links",
            NOW,
        );
        visit(
            &mut sites,
            "https://www.Example.com/Docs/A?q=1",
            "Read Me First",
            NOW,
        );
        visit(&mut sites, "http://localhost:61000/", "Storybook", NOW);
        visit(
            &mut sites,
            "https://github.com/rust-lang/rust",
            "The Rust repository",
            NOW,
        );
        visit(
            &mut sites,
            "https://github.com/rust-lang/book",
            "The Book",
            NOW,
        );
        visit(&mut sites, "https://github.com/servo/servo", "Servo", NOW);
        sites
    }

    fn urls(sites: &Sites, typed: &str) -> Vec<String> {
        let found = sites.suggest(typed, 6).0.into_iter();
        found.map(|site| site.url.clone()).collect()
    }

    fn ending(sites: &Sites, typed: &str) -> Option<(String, String)> {
        let ending = sites.ending(typed)?;
        Some((ending.rest, ending.url))
    }

    fn pair(rest: &str, url: &str) -> Option<(String, String)> {
        Some((rest.to_owned(), url.to_owned()))
    }

    #[test]
    fn addresses_are_completed_to_the_host_and_then_to_the_page() {
        let sites = some();
        let front = "https://news.ycombinator.com/";
        assert_eq!(ending(&sites, "new"), pair("s.ycombinator.com", front));
        assert_eq!(ending(&sites, "NEW"), pair("s.ycombinator.com", front));
        assert_eq!(
            ending(&sites, "https://n").map(|e| e.1),
            Some(front.to_owned())
        );
        assert_eq!(ending(&sites, "http://n"), None);
        let newest = format!("{front}newest");
        assert_eq!(
            ending(&sites, "news.ycombinator.com/n"),
            pair("ewest", &newest)
        );
        // Without `www.`, and in the letters the page is written in.
        assert_eq!(
            ending(&sites, "exam"),
            pair("ple.com", "https://www.Example.com/")
        );
        assert_eq!(
            ending(&sites, "www.example.com/do"),
            pair("cs/A?q=1", "https://www.Example.com/Docs/A?q=1")
        );
        assert_eq!(
            ending(&sites, "localh"),
            pair("ost:61000", "http://localhost:61000/")
        );
        assert_eq!(
            ending(&sites, "localhost:61000"),
            pair("", "http://localhost:61000/")
        );
        assert!(ending(&sites, "hacker").is_none() && ending(&sites, "a b").is_none());
        assert!(ending(&sites, "").is_none() && ending(&sites, "https://").is_none());
    }

    #[test]
    fn pages_are_found_by_words_and_parts_of_the_host_too() {
        let sites = some();
        assert_eq!(urls(&sites, "ycomb").len(), 2);
        assert_eq!(urls(&sites, "hack"), ["https://news.ycombinator.com/"]);
        assert_eq!(urls(&sites, "news hack"), ["https://news.ycombinator.com/"]);
        assert_eq!(
            urls(&sites, "repository github"),
            ["https://github.com/rust-lang/rust"]
        );
        assert!(urls(&sites, "repository servo").is_empty());
        assert_eq!(urls(&sites, "").len(), 6);
        // The beginning of an address counts for more than a word.
        assert_eq!(urls(&sites, "ne")[0], "https://news.ycombinator.com/");
        let (found, slipped) = sites.suggest("gihtub", 2);
        assert!(slipped && found.len() == 2 && found[0].url.contains("github"));
        assert!(!sites.suggest("github", 2).1);
        assert!(urls(&sites, "qqqq").is_empty());
    }

    #[test]
    fn what_is_visited_often_and_lately_comes_first() {
        let mut sites = Sites::default();
        for _ in 0..8 {
            visit(&mut sites, "https://old.test/", "", NOW - 70 * DAY);
        }
        visit(&mut sites, "https://often.test/", "", NOW - 2 * DAY);
        visit(&mut sites, "https://often.test/", "", NOW - DAY);
        visit(&mut sites, "https://once.test/", "", NOW);
        assert_eq!(
            urls(&sites, "o"),
            [
                "https://often.test/",
                "https://once.test/",
                "https://old.test/"
            ]
        );
        sites.was_typed("https://once.test", at(NOW));
        assert_eq!(urls(&sites, "o")[0], "https://once.test/");
        // All pages of a host count for it.
        for page in ["a", "b", "c", "d"] {
            visit(&mut sites, &format!("https://old.test/{page}"), "", NOW);
        }
        assert_eq!(ending(&sites, "o"), pair("ld.test", "https://old.test/"));
    }

    #[test]
    fn the_ways_on_are_counted() {
        let sites = some();
        let turns = sites.turns("https://github.com", 4);
        let turns: Vec<_> = turns.iter().map(|t| (&t.name[..], t.pages)).collect();
        assert_eq!(turns, [("rust-lang/", 2), ("servo/", 1)]);
        let typed = &sites.turns("www.github.com/", 4)[1].typed;
        assert_eq!(typed, "www.github.com/servo/");
        assert!(sites.turns("github.com/servo/", 4).is_empty());
        assert!(sites.turns("git", 4).is_empty() && sites.turns("", 4).is_empty());
    }

    #[test]
    fn every_beginning_can_be_typed() {
        let mut sites = some();
        let local = "file:///Users/me/Some%20slides.html";
        visit(&mut sites, local, "Slides", NOW);
        visit(&mut sites, "https://münchen.test/straße?ö=1", "Über", NOW);
        for address in [
            local,
            "/users/ME/some%20slides.htmlx",
            " file:///Users/me/Not there.pdf",
            "https://www.MÜNCHEN.test/straße?ö=1#ü",
            "www.www.//::@?#%\\[::1]:80/é",
        ] {
            for (end, _) in address.char_indices().chain([(address.len(), ' ')]) {
                let typed = &address[..end];
                let rest = sites.ending(typed).map(|ending| ending.rest);
                let _ = (rest, sites.suggest(typed, 6), sites.turns(typed, 4));
            }
        }
        assert_eq!(
            ending(&sites, "file:///Users/me/S"),
            pair("ome%20slides.html", local)
        );
    }

    #[test]
    fn some_addresses_are_not_remembered() {
        let mut sites = Sites::default();
        for url in [
            "https://me:secret@a.test/",
            "javascript:alert(1)",
            "wavelength://start",
            "https://a.test/a b",
            &format!("https://a.test/{}", "x".repeat(LONGEST)),
        ] {
            visit(&mut sites, url, "No", NOW);
        }
        assert_eq!(sites.len(), 0);
        visit(&mut sites, "https://a.test#part", "A", NOW);
        visit(&mut sites, "https://a.test/", "", NOW);
        assert_eq!(sites.len(), 1);
        let site = sites.suggest("a.test", 1).0[0];
        assert_eq!((site.visits, &site.title[..]), (2, "A"));
    }

    fn file(name: &str) -> PathBuf {
        let name = format!("wavelength-{}-{name}", std::process::id());
        std::env::temp_dir().join(name).join(FILE)
    }

    #[test]
    fn they_are_kept_on_disk_until_they_are_forgotten() {
        let path = file("visited");
        let now = seconds(SystemTime::now());
        let mut first = Sites::at(Some(path.clone()));
        visit(&mut first, "https://a.test/", "A\tpage\nhere", now);
        visit(&mut first, "https://a.test/once?token=1", "Once", now);
        visit(&mut first, "https://b.test/twice?q=1", "Twice", now);
        visit(&mut first, "https://b.test/twice?q=1", "Twice", now);
        let text = std::fs::read_to_string(&path).unwrap_or_default();
        assert!(!text.contains("token") && text.contains("twice?q=1"));
        let mut second = Sites::at(Some(path.clone()));
        assert_eq!(urls(&second, "page"), ["https://a.test/"]);
        assert_eq!(second.suggest("b.test", 1).0[0].visits, 2);
        second.forget("https://a.test/");
        first.seen = None;
        assert!(urls(&Sites::at(Some(path.clone())), "a.test").is_empty());
        assert!(ending(&second, "a.t").is_none());
        second.forget_all();
        assert_eq!((second.len(), Sites::at(Some(path.clone())).len()), (0, 0));
        // Something else that is there is left alone.
        assert!(std::fs::write(&path, "mine").is_ok());
        let mut third = Sites::at(Some(path.clone()));
        visit(&mut third, "https://c.test/", "C", now);
        assert_eq!(std::fs::read_to_string(&path).ok(), Some("mine".to_owned()));
        let _ = path.parent().map(std::fs::remove_dir_all);
    }

    #[test]
    fn kept_pages_are_found_before_they_are_visited() {
        let mut sites = Sites::default();
        let kept = Bookmark {
            url: "https://kept.test/".to_owned(),
            title: "Kept for later".to_owned(),
            added: NOW,
            took: None,
        };
        sites.know(std::slice::from_ref(&kept));
        sites.know(&[kept]);
        assert_eq!(urls(&sites, "later"), ["https://kept.test/"]);
        assert_eq!(ending(&sites, "ke"), pair("pt.test", "https://kept.test/"));
        assert_eq!(sites.len(), 0);
    }

    #[test]
    fn only_so_many_are_remembered() {
        let mut sites = Sites::default();
        for index in 0..=MOST as u64 {
            visit(
                &mut sites,
                &format!("https://h{index}.test/"),
                "Page",
                NOW + index,
            );
        }
        assert_eq!(sites.len(), MOST + 1 - MOST / 10);
        assert!(urls(&sites, "h0.test").is_empty());
        assert_eq!(urls(&sites, &format!("h{MOST}.test")).len(), 1);
    }
}
