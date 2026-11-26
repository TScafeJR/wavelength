//! Pages people keep. They are written to disk in the format browsers exchange bookmarks in,
//! a small HTML document, so that the file can be taken elsewhere.

use std::path::PathBuf;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use crate::disk::{folder, store};
use crate::dom::{Document, NodeId};
use crate::html;
use crate::session::escape;

const FILE: &str = "bookmarks.html";
const MAX_FILE: u64 = 32 * 1024 * 1024;

/// A page that is kept.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Bookmark {
    /// Its address.
    pub url: String,
    /// What it is called, or an empty string.
    pub title: String,
    /// When it was kept, in seconds since 1970.
    pub added: u64,
    /// How long it last took to load, if that is known.
    pub took: Option<Duration>,
}

/// All pages that are kept, in order.
#[derive(Debug, Default)]
pub struct Bookmarks {
    list: Vec<Bookmark>,
    hidden: bool,
    path: Option<PathBuf>,
    /// The file as it was last read or written.
    seen: Option<SystemTime>,
    /// Whether there is a file that could not be read, which is then left alone.
    unreadable: bool,
}

/// Whether an address is one that can be kept.
pub fn can_keep(url: &str) -> bool {
    ["http://", "https://", "file://"]
        .iter()
        .any(|scheme| url.starts_with(scheme))
}

impl Bookmarks {
    /// Reads the bookmarks of the person using this computer.
    pub fn open() -> Self {
        Self::at(folder().map(|folder| folder.join(FILE)))
    }

    /// Reads bookmarks from a file, or starts without any. Without a path nothing is written.
    pub fn at(path: Option<PathBuf>) -> Self {
        let mut bookmarks = Self {
            path,
            ..Self::default()
        };
        bookmarks.refresh();
        bookmarks
    }

    /// Reads the file again if something else has written it.
    pub fn refresh(&mut self) -> bool {
        let Some(path) = &self.path else {
            return false;
        };
        let Ok(about) = std::fs::metadata(path) else {
            return false;
        };
        let written = about.modified().ok();
        if written == self.seen && self.seen.is_some() {
            return false;
        }
        let text = match about.len() <= MAX_FILE {
            true => std::fs::read_to_string(path).ok(),
            false => None,
        };
        self.seen = written;
        self.unreadable = text.is_none();
        if let Some(text) = text {
            (self.list, self.hidden) = read(&text);
        }
        true
    }

    fn save(&mut self) {
        let Some(path) = self.path.as_ref().filter(|_| !self.unreadable) else {
            return;
        };
        let written = store(path, &write(&self.list, self.hidden));
        if written {
            self.seen = std::fs::metadata(path)
                .and_then(|about| about.modified())
                .ok();
        }
    }

    fn change(&mut self, change: impl FnOnce(&mut Vec<Bookmark>)) {
        // Another window may have changed them since.
        self.refresh();
        change(&mut self.list);
        self.save();
    }

    /// The pages that are kept.
    pub fn list(&self) -> &[Bookmark] {
        &self.list
    }

    /// The file they are in, as people write it.
    pub fn place(&self) -> Option<String> {
        let path = self.path.as_ref()?.to_string_lossy().into_owned();
        let home = std::env::var("HOME").unwrap_or_default();
        Some(
            match path.strip_prefix(&home).filter(|_| !home.is_empty()) {
                Some(rest) => format!("~{rest}"),
                None => path,
            },
        )
    }

    /// Whether a page is kept.
    pub fn has(&self, url: &str) -> bool {
        self.list.iter().any(|kept| kept.url == url)
    }

    /// Keeps a page, or no longer keeps it. Returns whether it is kept now.
    pub fn toggle(&mut self, url: &str, title: &str, took: Option<Duration>) -> bool {
        self.refresh();
        if self.has(url) {
            self.remove(url);
            return false;
        }
        if !can_keep(url) {
            return false;
        }
        let added = SystemTime::now().duration_since(UNIX_EPOCH);
        let bookmark = Bookmark {
            url: url.to_owned(),
            title: title.trim().to_owned(),
            added: added.map_or(0, |since| since.as_secs()),
            took,
        };
        self.change(|list| list.push(bookmark));
        true
    }

    /// No longer keeps a page.
    pub fn remove(&mut self, url: &str) {
        self.change(|list| list.retain(|kept| kept.url != url));
    }

    /// Calls a page something else.
    pub fn rename(&mut self, url: &str, title: &str) {
        self.change(|list| {
            if let Some(kept) = list.iter_mut().find(|kept| kept.url == url) {
                title.trim().clone_into(&mut kept.title);
            }
        });
    }

    /// Moves a page one place up or down the list.
    pub fn shift(&mut self, url: &str, down: bool) {
        self.change(|list| {
            let Some(at) = list.iter().position(|kept| kept.url == url) else {
                return;
            };
            let to = if down { at + 1 } else { at.wrapping_sub(1) };
            if to < list.len() {
                list.swap(at, to);
            }
        });
    }

    /// Notes how long a kept page took to load. It is written with the next change.
    pub fn note(&mut self, url: &str, took: Duration) {
        if let Some(kept) = self.list.iter_mut().find(|kept| kept.url == url) {
            kept.took = Some(took);
        }
    }

    /// Whether the bookmarks bar is to be shown.
    pub fn shows_bar(&self) -> bool {
        !self.hidden && !self.list.is_empty()
    }

    /// Whether the bookmarks bar is shown once there is something to show on it.
    pub fn wants_bar(&self) -> bool {
        !self.hidden
    }

    /// Shows the bookmarks bar, or hides it.
    pub fn toggle_bar(&mut self) {
        self.refresh();
        self.hidden = !self.hidden;
        self.save();
    }
}

fn write(list: &[Bookmark], hidden: bool) -> String {
    let mut out = String::from(
        "<!DOCTYPE NETSCAPE-Bookmark-file-1>\n\
         <META HTTP-EQUIV=\"Content-Type\" CONTENT=\"text/html; charset=UTF-8\">\n",
    );
    if hidden {
        out.push_str("<META NAME=\"wavelength-bar\" CONTENT=\"hidden\">\n");
    }
    out.push_str("<TITLE>Bookmarks</TITLE>\n<H1>Bookmarks</H1>\n<DL><p>\n");
    for kept in list {
        let took = kept
            .took
            .map(|took| format!(" DATA-TOOK=\"{}\"", took.as_millis()));
        out.push_str(&format!(
            "    <DT><A HREF=\"{}\" ADD_DATE=\"{}\"{}>{}</A>\n",
            escape(&kept.url),
            kept.added,
            took.unwrap_or_default(),
            escape(&kept.title),
        ));
    }
    out.push_str("</DL><p>\n");
    out
}

fn read(text: &str) -> (Vec<Bookmark>, bool) {
    let doc: Document = html::parse(text);
    let mut list: Vec<Bookmark> = Vec::new();
    let mut hidden = false;
    for id in doc.ids() {
        let Some(element) = doc.element(id) else {
            continue;
        };
        if element.name == "meta" && element.attribute("name") == Some("wavelength-bar") {
            hidden = element.attribute("content") == Some("hidden");
        }
        let bookmark = (element.name == "a").then(|| bookmark(&doc, id)).flatten();
        if let Some(bookmark) = bookmark
            && !list.iter().any(|kept| kept.url == bookmark.url)
        {
            list.push(bookmark);
        }
    }
    (list, hidden)
}

fn bookmark(doc: &Document, id: NodeId) -> Option<Bookmark> {
    let element = doc.element(id)?;
    let number = |name: &str| element.attribute(name)?.trim().parse::<u64>().ok();
    let url = element.attribute("href").filter(|url| can_keep(url))?;
    Some(Bookmark {
        url: url.to_owned(),
        title: doc.text_content(id).trim().to_owned(),
        added: number("add_date").unwrap_or(0),
        took: number("data-took").map(Duration::from_millis),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn file(name: &str) -> PathBuf {
        let name = format!("wavelength-{}-{name}", std::process::id());
        std::env::temp_dir().join(name).join(FILE)
    }

    #[test]
    fn pages_are_kept_on_disk() {
        let path = file("kept");
        let mut first = Bookmarks::at(Some(path.clone()));
        let took = Some(Duration::from_millis(420));
        assert!(first.toggle("https://a.test/?x=1&y=\"2\"", " A <b>page</b> ", took));
        assert!(first.toggle("https://b.test/", "", None));
        assert!(!first.toggle("javascript:alert(1)", "no", None));
        assert!(first.shows_bar());
        // Another window reads them, and what it changes is seen here.
        let mut second = Bookmarks::at(Some(path.clone()));
        assert_eq!(second.list(), first.list());
        assert_eq!(second.list()[0].title, "A <b>page</b>");
        assert_eq!(second.list()[0].took, took);
        second.rename("https://b.test/", "Bee");
        second.shift("https://b.test/", false);
        second.shift("https://b.test/", false);
        second.toggle_bar();
        first.seen = None;
        assert!(first.toggle("https://c.test/", "Sea", None));
        let titles: Vec<&str> = first
            .list()
            .iter()
            .map(|kept| kept.title.as_str())
            .collect();
        assert_eq!(titles, ["Bee", "A <b>page</b>", "Sea"]);
        assert!(!first.shows_bar());
        assert!(!first.toggle("https://c.test/", "Sea", None) && !first.has("https://c.test/"));
        let _ = path.parent().map(std::fs::remove_dir_all);
    }

    #[test]
    fn files_of_other_browsers_can_be_read() {
        let text = "<!DOCTYPE NETSCAPE-Bookmark-file-1><DL><p><DT><H3>Folder</H3><DL><p>
            <DT><A HREF='https://x.test/' ADD_DATE='1700000000' ICON='data:,'>X &amp; Y</A>
            <DT><A HREF='javascript:void 0'>No</A><DT><A HREF='https://x.test/'>Again</A></DL><p></DL>";
        let (list, hidden) = read(text);
        assert_eq!(list.len(), 1);
        assert_eq!(
            (list[0].title.as_str(), list[0].added),
            ("X & Y", 1_700_000_000)
        );
        assert!(!hidden);
    }

    #[test]
    fn a_file_that_cannot_be_read_is_left_alone() {
        let path = file("damaged");
        assert!(
            path.parent()
                .is_some_and(|folder| std::fs::create_dir_all(folder).is_ok())
        );
        assert!(std::fs::write(&path, [0xFF, 0xFE, 0x00]).is_ok());
        let mut bookmarks = Bookmarks::at(Some(path.clone()));
        bookmarks.toggle("https://a.test/", "A", None);
        assert_eq!(std::fs::read(&path).ok(), Some(vec![0xFF, 0xFE, 0x00]));
        let _ = path.parent().map(std::fs::remove_dir_all);
    }
}
