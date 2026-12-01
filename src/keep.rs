//! Keeps what a session remembers for sites on disk, so that people stay signed in.
//!
//! The file says who is signed in where, so only the person themselves can read it.

use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime};

use crate::disk::{folder, newer, pack, store, unpack, written};
use crate::profile::Profile;

const FILE: &str = "sites.tsv";
const FIRST_LINE: &str = "wavelength sites 1";
/// How long changes are gathered before they are written.
const PATIENCE: Duration = Duration::from_millis(500);

/// Keeps a profile on disk.
pub struct Keeper {
    profile: Arc<Profile>,
    path: Option<PathBuf>,
    /// The file as it was last read or written.
    seen: Option<SystemTime>,
    unreadable: bool,
    /// When the first change was noticed that is not written yet.
    waiting: Option<Instant>,
}

impl Keeper {
    /// Reads what was kept for the person using this computer.
    pub fn open() -> Self {
        Self::at(folder().map(|folder| folder.join(FILE)))
    }

    /// Reads what was kept in a file, if there is one. Without a path nothing is written.
    pub fn at(path: Option<PathBuf>) -> Self {
        let mut keeper = Self {
            profile: Arc::default(),
            path,
            seen: None,
            unreadable: false,
            waiting: None,
        };
        if let Some(folder) = keeper.path.as_ref().and_then(|path| path.parent()) {
            keeper.profile.databases().keep_in(folder.join("databases"));
        }
        keeper.read();
        keeper
    }

    /// What is remembered.
    pub fn profile(&self) -> &Arc<Profile> {
        &self.profile
    }

    /// Takes in what another window has written since, so that what it signed in to here is
    /// signed in to there.
    pub fn refresh(&mut self) {
        self.read();
    }

    /// Takes in what another window has written.
    fn read(&mut self) {
        let Some((when, text)) = self.path.as_ref().and_then(|path| newer(path, self.seen)) else {
            return;
        };
        self.seen = Some(when);
        let text = text.filter(|text| text.lines().next() == Some(FIRST_LINE));
        self.unreadable = text.is_none();
        if let Some(text) = text {
            let row = |line: &str| line.split('\t').map(unpack).collect::<Vec<_>>();
            let rows: Vec<Vec<String>> = text.lines().skip(1).map(row).collect();
            self.profile.adopt(&rows);
        }
    }

    /// Writes what changed, once it has had a moment to settle.
    pub fn turn(&mut self) {
        if self.profile.take_changed() && self.waiting.is_none() {
            self.waiting = Some(Instant::now());
        }
        if self
            .waiting
            .is_some_and(|since| since.elapsed() >= PATIENCE)
        {
            self.save();
        }
    }

    /// Writes what changed now.
    pub fn save(&mut self) {
        self.waiting = None;
        if !self.profile.is_touched() {
            return;
        }
        self.read();
        let Some(path) = self.path.as_ref().filter(|_| !self.unreadable) else {
            return;
        };
        let mut out = format!("{FIRST_LINE}\n");
        for row in self.profile.kept() {
            let fields: Vec<String> = row.iter().map(|field| pack(field)).collect();
            out.push_str(&fields.join("\t"));
            out.push('\n');
        }
        if store(path, &out) {
            self.seen = written(path);
        }
    }
}

impl Drop for Keeper {
    fn drop(&mut self) {
        self.save();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::net::Reply;

    fn file(name: &str) -> PathBuf {
        let name = format!("wavelength-{}-{name}", std::process::id());
        std::env::temp_dir().join(name).join(FILE)
    }

    fn set(profile: &Profile, cookie: &str) {
        profile.keep(&Reply {
            url: "https://app.test/login".to_owned(),
            headers: vec![("set-cookie".to_owned(), cookie.to_owned())],
            ..Reply::default()
        });
    }

    fn cookies(profile: &Profile) -> String {
        let mut request = crate::net::Request::get("https://app.test/");
        profile.attach(&mut request, crate::cookies::From::SameSite);
        request.headers.pop().map_or(String::new(), |(_, v)| v)
    }

    fn store_item(profile: &Profile, key: &str, value: Option<&str>) {
        let page = (1, "https://app.test/");
        assert!(profile.write("https://app.test", Some(key), value, page));
    }

    fn item(profile: &Profile, key: &str) -> Option<String> {
        profile.read("https://app.test", |items| {
            items.get(key).map(str::to_owned)
        })
    }

    #[test]
    fn people_stay_signed_in() {
        let path = file("keeps");
        let mut first = Keeper::at(Some(path.clone()));
        set(
            first.profile(),
            "token=a\\b; Max-Age=3600; Path=/; HttpOnly; Secure",
        );
        set(first.profile(), "passing=1; Path=/");
        store_item(first.profile(), "sb", Some("{\"t\":\"a\\tb\nc\\\"}"));
        first.turn();
        assert!(!path.exists());
        first.save();
        // What ends with the session is not written.
        let text = std::fs::read_to_string(&path).unwrap_or_default();
        assert!(text.contains("token") && !text.contains("passing"));
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(&path).map(|about| about.permissions().mode());
            assert_eq!(mode.ok().map(|mode| mode & 0o777), Some(0o600));
        }
        let mut second = Keeper::at(Some(path.clone()));
        assert_eq!(cookies(second.profile()), "token=a\\b");
        assert_eq!(second.profile().script_cookies("https://app.test/"), "");
        assert_eq!(
            item(second.profile(), "sb").as_deref(),
            Some("{\"t\":\"a\\tb\nc\\\"}")
        );
        assert_eq!(second.profile().site_count(), 1);
        // Two windows do not undo what the other did.
        set(second.profile(), "other=2; Max-Age=3600; Path=/");
        second.save();
        first.seen = None;
        set(first.profile(), "token=; Max-Age=0; Path=/; Secure");
        first.save();
        assert_eq!(cookies(first.profile()), "passing=1; other=2");
        let third = Keeper::at(Some(path.clone()));
        assert_eq!(cookies(third.profile()), "other=2");
        store_item(third.profile(), "sb", None);
        third.profile().clear();
        drop(third);
        let text = std::fs::read_to_string(&path).unwrap_or_default();
        assert_eq!(text, format!("{FIRST_LINE}\n"));
        drop((first, second));
        let _ = path.parent().map(std::fs::remove_dir_all);
    }

    #[test]
    fn what_is_not_ours_is_left_alone() {
        let path = file("notours");
        let made = path.parent().map(std::fs::create_dir_all);
        assert!(made.is_some_and(|made| made.is_ok()) && std::fs::write(&path, "mine").is_ok());
        let mut keeper = Keeper::at(Some(path.clone()));
        set(keeper.profile(), "a=1; Max-Age=60");
        keeper.save();
        assert_eq!(std::fs::read_to_string(&path).ok().as_deref(), Some("mine"));
        let _ = path.parent().map(std::fs::remove_dir_all);
    }
}
