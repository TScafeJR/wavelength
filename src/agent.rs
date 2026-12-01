//! The browser as agents drive it: tabs with no window, signed in where the person is, that
//! any agent speaking the Model Context Protocol can open, read and use.
//!
//! An agent sees a page as [`reading`] reads it, and names what it presses by the references
//! given there. Nothing it does here is shown to the person or kept in their history. Sites
//! where people bank, see doctors or read mail are refused unless the person allowed them
//! when they started it.

use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;
use std::sync::Arc;
use std::time::{Duration, Instant};

use crate::json::Json;
use crate::keep::Keeper;
use crate::mcp::{Content, Reply, Tool, Tools};
use crate::net::{self, Request};
use crate::page::{Page, Viewport};
use crate::pdf::Pdf;
use crate::profile::{Profile, TabStorage};
use crate::reading::{self, Role};
use crate::settings::Settings;
use crate::view::{Outcome, View};

/// How big the page of a tab is.
const VIEWPORT: Viewport = Viewport {
    width: 1280,
    height: 800,
};
/// How long a page that was opened may run before it is read.
const OPENING: Duration = Duration::from_secs(8);
/// How long a page may run after something was done to it.
const AFTER: Duration = Duration::from_secs(4);
/// How much of a page is given at once, in characters, unless asked otherwise.
const LENGTH: usize = 12_000;
/// How many tabs may be open at once.
const MOST_TABS: usize = 12;
/// How long a picture of a whole page may be, in pixels.
const TALLEST: u32 = 8000;
/// The longest an agent may wait for a page.
const LONGEST_WAIT: f64 = 30.0;

/// What the person allowed when they started it.
#[derive(Debug, Clone, Copy, Default)]
pub struct Allowed {
    /// Whether pages run their scripts.
    pub scripts: bool,
    /// Whether sites where people bank, see doctors or read mail may be opened.
    pub sensitive: bool,
}

/// What pages asked while the agent was away, and what to answer.
#[derive(Default)]
struct Answers {
    /// What pages said or asked, to tell the agent.
    said: RefCell<Vec<String>>,
    /// The entry of a menu to choose, when one is opened.
    choice: RefCell<Option<usize>>,
}

#[cfg(feature = "js")]
impl crate::script::Asker for Answers {
    fn shows(&self, _: u64) -> bool {
        true
    }

    fn alert(&self, site: &str, text: &str) {
        self.said.borrow_mut().push(format!("{site} said: {text}"));
    }

    fn confirm(&self, site: &str, text: &str) -> bool {
        let asked = format!("{site} asked \"{text}\", which was answered no");
        self.said.borrow_mut().push(asked);
        false
    }

    fn prompt(&self, site: &str, text: &str, _: &str) -> Option<String> {
        let asked = format!("{site} asked for text, \"{text}\", which was not given");
        self.said.borrow_mut().push(asked);
        None
    }

    fn files(&self, _: &[String], _: bool, _: bool) -> Vec<std::path::PathBuf> {
        self.said
            .borrow_mut()
            .push("The page asked for files, which were not given".to_owned());
        Vec::new()
    }

    fn choose(&self, _: &[(String, bool)], _: Option<usize>) -> Option<usize> {
        self.choice.borrow_mut().take()
    }

    fn date(&self, _: &str, _: &str) -> Option<String> {
        None
    }

    fn color(&self, _: &str) -> Option<String> {
        None
    }
}

/// A tab an agent opened.
struct Tab {
    /// Its number, which stays as long as the tab does.
    id: u32,
    view: View,
    storage: Arc<TabStorage>,
    /// The addresses it went to, and which of them it is at.
    history: Vec<String>,
    at: usize,
    status: u16,
    /// Why what is shown is not the page, if it is not.
    note: Option<String>,
    /// The page that opened it, and the number that page gave it.
    opener: Option<(u64, u32)>,
}

/// Tabs for agents, and what they share with the browser window.
pub struct Host {
    keeper: Keeper,
    settings: Settings,
    allowed: Allowed,
    tabs: Vec<Tab>,
    next: u32,
    cache: HashMap<String, Option<Vec<u8>>>,
    answers: Rc<Answers>,
}

/// A page that was loaded.
struct Loaded {
    view: View,
    url: String,
    status: u16,
    note: Option<String>,
}

fn property(kind: &str, about: &str) -> Json {
    Json::object([("type", kind.into()), ("description", about.into())])
}

fn schema(properties: Vec<(&str, Json)>, required: &[&str]) -> Json {
    let required = required.iter().map(|&name| Json::from(name)).collect();
    Json::object([
        ("type", "object".into()),
        ("properties", Json::object(properties)),
        ("required", Json::Array(required)),
    ])
}

const TAB: &str = "The number of the tab, as `open` or `tabs` gave it.";
const TARGET: &str = "What to act on, by its reference in the page as read, such as `e42`.";

const INSTRUCTIONS: &str = "Wavelength is a web browser. These tools open pages in tabs of their \
own, which nobody sees, signed in wherever the person using this computer is signed in. A page \
is given as the text a person would see on it, in reading order: headings start with #, list \
items with -, and everything that can be pressed or typed in is in brackets with a reference, \
such as [link e12: Pricing] or [textbox e7: Search = \"\"]. Pass that reference as `target` to \
click, type or choose. Text that is hidden from people is never given. References last until \
the page changes; read it again after it does. Nothing done here goes into the person's \
history.";

impl Host {
    /// Starts with no tabs, signed in where the browser is.
    pub fn new(allowed: Allowed) -> Self {
        let answers = Rc::new(Answers::default());
        #[cfg(feature = "js")]
        crate::dialogs::stand_in(Rc::clone(&answers) as Rc<dyn crate::script::Asker>);
        Self {
            keeper: Keeper::open(),
            settings: Settings::open(),
            allowed,
            tabs: Vec::new(),
            next: 1,
            cache: HashMap::from([(
                crate::pages::FONT_URL.to_owned(),
                Some(crate::pages::FONT.to_vec()),
            )]),
            answers,
        }
    }

    fn profile(&self) -> Arc<Profile> {
        Arc::clone(self.keeper.profile())
    }

    /// Fetches and lays out a page, and starts its scripts.
    fn load(
        &mut self,
        request: Request,
        initiator: Option<&str>,
        opened: bool,
        storage: &Arc<TabStorage>,
    ) -> Loaded {
        let target = request.url.clone();
        if let Some(why) = self.refusal(&target) {
            return self.note(&target, 0, why);
        }
        self.keeper.refresh();
        let profile = self.profile();
        let response = match net::load(request, Some(&profile), initiator) {
            Ok(response) => response,
            Err(error) => return self.note(&target, 0, format!("It could not be loaded: {error}")),
        };
        let (html, scripts) = match response.document() {
            Some(html) => (html, self.allowed.scripts),
            None if net::is_pdf(&response.body) => match Pdf::open(response.body) {
                Ok(mut pdf) => {
                    let name = crate::pages::file_name(&response.url);
                    (pdf.html(VIEWPORT.width, &name, false), false)
                }
                Err(_) => {
                    let why = "It is a PDF that could not be opened.".to_owned();
                    return self.note(&response.url, response.status, why);
                }
            },
            None => {
                let why = format!(
                    "It is a file of type {} and {} bytes, which is not shown.",
                    response.content_type,
                    response.body.len()
                );
                return self.note(&response.url, response.status, why);
            }
        };
        let url = response.url.clone();
        Page::fetch_resources(&html, &url, VIEWPORT, &mut self.cache, Some(&profile));
        let cache = &self.cache;
        let mut loader = |resource: &str| cache.get(resource).cloned().flatten();
        let mut page = Page::open(&html, &url, VIEWPORT, &mut loader);
        page.fetch_fonts(&mut self.cache, Some(&profile));
        page.fetch_pictures(&mut self.cache, Some(&profile));
        let view = match scripts {
            true => match View::live(page, &profile, storage, opened) {
                Ok(view) => view,
                Err(_) => {
                    let mut loader = |resource: &str| cache_get(&self.cache, resource);
                    View::still(Page::open(&html, &url, VIEWPORT, &mut loader))
                }
            },
            false => View::still(page),
        };
        let mut view = view;
        view.settle(OPENING);
        Loaded {
            view,
            url,
            status: response.status,
            note: None,
        }
    }

    /// Why an address may not be opened, if it may not.
    fn refusal(&self, address: &str) -> Option<String> {
        let host = crate::policy::host(address)?;
        let sensitive = !self.allowed.sensitive && crate::atlas::is_sensitive(&host);
        sensitive.then(|| {
            format!(
                "{host} looks like a site for banking, health or mail, which agents are not \
                 allowed to open. The person can allow it by starting Wavelength with \
                 --allow-sensitive."
            )
        })
    }

    /// A tab that shows nothing, and says why.
    fn note(&self, url: &str, status: u16, why: String) -> Loaded {
        Loaded {
            view: View::still(Page::open("", url, VIEWPORT, &mut |_| None)),
            url: url.to_owned(),
            status,
            note: Some(why),
        }
    }

    fn index_of(&self, id: u32) -> Result<usize, String> {
        self.tabs
            .iter()
            .position(|tab| tab.id == id)
            .ok_or_else(|| format!("There is no tab {id}. Use `tabs` to see which are open."))
    }

    /// Opens a page in a new tab. Returns its number.
    fn open_tab(&mut self, request: Request, opener: Option<(u64, u32)>) -> Result<u32, String> {
        if self.tabs.len() >= MOST_TABS {
            return Err(format!(
                "{MOST_TABS} tabs are open, which is as many as there may be. Close one first."
            ));
        }
        let url = request.url.clone();
        let storage = Arc::new(TabStorage::default());
        let loaded = self.load(request, None, opener.is_some(), &storage);
        let id = self.next;
        self.next += 1;
        self.tabs.push(Tab {
            id,
            view: loaded.view,
            storage,
            history: vec![if loaded.note.is_some() {
                url
            } else {
                loaded.url
            }],
            at: 0,
            status: loaded.status,
            note: loaded.note,
            opener,
        });
        Ok(id)
    }

    /// Goes to a page in a tab. `record` says whether it is a new entry in its history.
    fn go(&mut self, index: usize, request: Request, record: bool) {
        let from = self.tabs[index].view.page().url().map(str::to_owned);
        let opened = self.tabs[index].opener.is_some();
        let target = request.url.clone();
        let storage = Arc::clone(&self.tabs[index].storage);
        let loaded = self.load(request, from.as_deref(), opened, &storage);
        let tab = &mut self.tabs[index];
        tab.view.hush();
        let url = if loaded.note.is_some() {
            target
        } else {
            loaded.url
        };
        if record {
            tab.history.truncate(tab.at + 1);
            tab.history.push(url);
            tab.at = tab.history.len() - 1;
        }
        tab.view = loaded.view;
        tab.status = loaded.status;
        tab.note = loaded.note;
    }

    /// Lets the pages run what they have waiting, and does what they ask of the browser.
    fn turn(&mut self) {
        for index in 0..self.tabs.len() {
            if index >= self.tabs.len() {
                break;
            }
            self.tabs[index].view.turn();
            if let Some(request) = self.tabs[index].view.take_navigation() {
                self.go(index, request, true);
            }
        }
        #[cfg(feature = "js")]
        self.run_errands();
        self.keeper.turn();
    }

    #[cfg(feature = "js")]
    fn run_errands(&mut self) {
        use crate::script::Errand;
        let mut errands = Vec::new();
        for tab in &mut self.tabs {
            if let Some(page) = tab.view.number() {
                let wanted = tab.view.take_errands().into_iter();
                errands.extend(wanted.map(|errand| (tab.id, page, errand)));
            }
        }
        for (id, page, errand) in errands {
            let Ok(index) = self.index_of(id) else {
                continue;
            };
            match errand {
                Errand::Open(number, target) => {
                    let opener = number.map(|number| (page, number));
                    match self.open_tab(Request::get(&target), opener) {
                        Ok(opened) => self
                            .answers
                            .said
                            .borrow_mut()
                            .push(format!("Tab {id} opened tab {opened}, at {target}")),
                        Err(why) => self.answers.said.borrow_mut().push(why),
                    }
                }
                Errand::Close(None) if self.tabs[index].opener.is_some() => {
                    self.tabs.remove(index).view.hush();
                    self.answers
                        .said
                        .borrow_mut()
                        .push(format!("Tab {id} closed itself"));
                }
                Errand::Paste(number) => {
                    if let Some(live) = self.tabs[index].view.live_page() {
                        live.pasted(number, None);
                    }
                }
                _ => {}
            }
        }
    }

    /// Lets a tab run after something was done to it, and follows where it went.
    fn after(&mut self, index: usize) {
        self.tabs[index].view.settle(AFTER);
        if let Some(request) = self.tabs[index].view.take_navigation() {
            self.go(index, request, true);
        }
        #[cfg(feature = "js")]
        self.run_errands();
    }

    /// What a tab shows, from `offset`, as much as `length`.
    fn shown(&self, index: usize, offset: usize, length: usize) -> String {
        let tab = &self.tabs[index];
        let page = tab.view.page();
        let url = page.url().unwrap_or_default().to_owned();
        let title = page.title().unwrap_or_default();
        let mut out = format!("Tab {}", tab.id);
        if !title.trim().is_empty() {
            out.push_str(&format!(": {}", title.trim()));
        }
        out.push_str(&format!("\n{url}"));
        if tab.status >= 400 {
            out.push_str(&format!(" (HTTP {})", tab.status));
        }
        out.push('\n');
        for said in self.answers.said.borrow_mut().drain(..) {
            out.push_str(&format!("Note: {said}\n"));
        }
        if let Some(note) = &tab.note {
            out.push_str(note);
            return out;
        }
        let text = reading::read(&page).text;
        let (part, end) = part_of(&text, offset, length);
        if offset > 0 || end < text.len() {
            out.push_str(&format!(
                "Characters {offset} to {end} of {}.{}\n",
                text.len(),
                if end < text.len() {
                    format!(" Read from offset {end} for more.")
                } else {
                    String::new()
                }
            ));
        }
        out.push('\n');
        out.push_str(if part.trim().is_empty() {
            "(Nothing on this page can be read.)"
        } else {
            part
        });
        out
    }

    /// The tab and element a call names.
    fn target(&self, arguments: &Json) -> Result<(usize, crate::dom::NodeId), String> {
        let index = self.index_of(tab_of(arguments)?)?;
        let named = arguments.text("target");
        let page = self.tabs[index].view.page();
        let node = reading::referred(&page, named).ok_or_else(|| {
            format!(
                "There is no {named:?} on the page now. It may have changed: read it again for \
                 the references it has."
            )
        })?;
        Ok((index, node))
    }

    /// Scrolls an element into view, and gives where to press it in the tab's window.
    fn bring_into_view(&mut self, index: usize, node: crate::dom::NodeId) -> Option<(f32, f32)> {
        let view = &mut self.tabs[index].view;
        let (x, y) = reading::point_in(&view.page(), node)?;
        let height = VIEWPORT.height as f32;
        let scroll = view.scroll();
        if !(scroll..scroll + height).contains(&y) {
            let room = (view.page().content_height() - height).max(0.0);
            view.set_scroll((y - height / 3.0).clamp(0.0, room).round());
        }
        Some((x, y - view.scroll()))
    }

    fn click(&mut self, arguments: &Json) -> Result<String, String> {
        let (index, node) = self.target(arguments)?;
        let Some((x, y)) = self.bring_into_view(index, node) else {
            return Err("That is not on the page where it can be pressed.".to_owned());
        };
        let view = &mut self.tabs[index].view;
        view.move_mouse(Some((x, y)));
        view.press(x, y, 1, false);
        let outcome = view.release(x, y, 1);
        let new_tab = arguments.get("new_tab").is_some_and(Json::is_true);
        let id = self.tabs[index].id;
        match outcome {
            Outcome::Handled => self.after(index),
            Outcome::Link(target) if !new_tab => {
                self.go(index, Request::get(&target), true);
                self.after(index);
            }
            // A link meant for a window of its own gets a tab of its own.
            Outcome::Link(target) | Outcome::Window(target) => {
                let opened = self.open_tab(Request::get(&target), None)?;
                let at = self.index_of(opened)?;
                let shown = self.shown(at, 0, length_of(arguments));
                return Ok(format!("The link opened tab {opened}.\n{shown}"));
            }
            Outcome::Form(request) => {
                self.go(index, request, true);
                self.after(index);
            }
        }
        let index = self
            .index_of(id)
            .map_err(|_| "The tab closed itself.".to_owned())?;
        Ok(self.shown(index, 0, length_of(arguments)))
    }

    fn type_text(&mut self, arguments: &Json) -> Result<String, String> {
        let (index, node) = self.target(arguments)?;
        let text = arguments.text("text").to_owned();
        let role = {
            let page = self.tabs[index].view.page();
            reading::read(&page)
                .targets
                .into_iter()
                .find(|target| target.node == node)
                .map(|target| target.role)
        };
        if role != Some(Role::TextBox) {
            return Err("Text can only be typed into a field, a [textbox].".to_owned());
        }
        let Some((x, y)) = self.bring_into_view(index, node) else {
            return Err("That field is not where it can be typed in.".to_owned());
        };
        let view = &mut self.tabs[index].view;
        view.press(x, y, 1, false);
        view.release(x, y, 1);
        #[cfg(feature = "js")]
        if let Some(live) = view.live_page() {
            live.focus(Some(node));
            live.type_text(node, &text);
        }
        if let Some(page) = view.still_page() {
            page.focus(Some(node));
            page.set_value(node, text);
        }
        if arguments.get("submit").is_some_and(Json::is_true) {
            self.enter(index);
        }
        self.after(index);
        Ok(self.shown(index, 0, length_of(arguments)))
    }

    /// Presses Enter where the focus is, as people do to send a form.
    fn enter(&mut self, index: usize) {
        let view = &mut self.tabs[index].view;
        if !view.key("Enter", 0) {
            return;
        }
        let request = match view.activate("Enter") {
            Some(Outcome::Link(target) | Outcome::Window(target)) => Some(Request::get(&target)),
            Some(Outcome::Form(request)) => Some(request),
            Some(Outcome::Handled) => None,
            None => view.submit(),
        };
        if let Some(request) = request {
            self.go(index, request, true);
        }
    }

    fn choose(&mut self, arguments: &Json) -> Result<String, String> {
        let (index, node) = self.target(arguments)?;
        let wanted = arguments.text("option").trim().to_lowercase();
        let (entries, _) = self.tabs[index].view.page().menu(node);
        let chosen = entries
            .iter()
            .position(|(label, usable)| *usable && label.trim().to_lowercase() == wanted)
            .or_else(|| {
                let partly = |(label, usable): &(String, bool)| {
                    *usable && label.to_lowercase().contains(&wanted)
                };
                entries.iter().position(partly)
            });
        let Some(chosen) = chosen.filter(|_| !wanted.is_empty()) else {
            let options: Vec<&str> = entries.iter().map(|(label, _)| label.as_str()).collect();
            return Err(format!(
                "No option is {wanted:?}. The options are: {}",
                options.join(", ")
            ));
        };
        #[cfg(feature = "js")]
        let live = self.tabs[index].view.live_page().is_some();
        #[cfg(not(feature = "js"))]
        let live = false;
        match live {
            // The page opens its menu itself, and is answered with the choice.
            true => {
                *self.answers.choice.borrow_mut() = Some(chosen);
                let Some((x, y)) = self.bring_into_view(index, node) else {
                    return Err("That menu is not where it can be opened.".to_owned());
                };
                let view = &mut self.tabs[index].view;
                view.press(x, y, 1, false);
                view.release(x, y, 1);
                self.answers.choice.borrow_mut().take();
            }
            false => {
                if let Some(page) = self.tabs[index].view.still_page() {
                    page.set_value(node, chosen.to_string());
                }
            }
        }
        self.after(index);
        Ok(self.shown(index, 0, length_of(arguments)))
    }

    fn press_key(&mut self, arguments: &Json) -> Result<String, String> {
        let index = self.index_of(tab_of(arguments)?)?;
        let key = arguments.text("key");
        const KEYS: &[&str] = &[
            "Enter",
            "Escape",
            "Tab",
            "Backspace",
            "Delete",
            "ArrowUp",
            "ArrowDown",
            "ArrowLeft",
            "ArrowRight",
            "Home",
            "End",
            "PageUp",
            "PageDown",
            " ",
        ];
        let Some(&key) = KEYS.iter().find(|known| known.eq_ignore_ascii_case(key)) else {
            return Err(format!(
                "{key:?} is not a key this knows. It knows {}.",
                KEYS.join(", ")
            ));
        };
        match key {
            "Enter" => self.enter(index),
            "Tab" => {
                let view = &mut self.tabs[index].view;
                if view.key("Tab", 0) {
                    view.tab(false);
                }
            }
            _ => {
                let view = &mut self.tabs[index].view;
                if view.key(key, 0) {
                    let page = VIEWPORT.height as f32 * 0.9;
                    let by = match key {
                        "PageDown" | " " => page,
                        "PageUp" => -page,
                        "End" => f32::INFINITY,
                        "Home" => f32::NEG_INFINITY,
                        _ => 0.0,
                    };
                    scroll_by(view, by);
                }
            }
        }
        self.after(index);
        Ok(self.shown(index, 0, length_of(arguments)))
    }

    fn scroll(&mut self, arguments: &Json) -> Result<String, String> {
        let index = self.index_of(tab_of(arguments)?)?;
        match arguments.text("to") {
            "top" => scroll_by(&mut self.tabs[index].view, f32::NEG_INFINITY),
            "bottom" => scroll_by(&mut self.tabs[index].view, f32::INFINITY),
            "" => {
                let by = arguments.get("by").and_then(Json::as_f64).unwrap_or(0.0);
                scroll_by(&mut self.tabs[index].view, by as f32);
            }
            _ => {
                let (index, node) = self.target(&Json::object([
                    ("tab", arguments.get("tab").cloned().unwrap_or(Json::Null)),
                    ("target", arguments.text("to").into()),
                ]))?;
                self.bring_into_view(index, node);
            }
        }
        self.after(index);
        let view = &self.tabs[index].view;
        let (scroll, height) = (view.scroll(), view.page().content_height());
        Ok(format!(
            "Scrolled to {scroll:.0} of {:.0} pixels. The page as read is the whole of it, \
             wherever it is scrolled to; scrolling is for pages that load more as they are \
             scrolled.\n\n{}",
            (height - VIEWPORT.height as f32).max(0.0),
            self.shown(index, 0, length_of(arguments))
        ))
    }

    fn travel(&mut self, arguments: &Json, by: i32) -> Result<String, String> {
        let index = self.index_of(tab_of(arguments)?)?;
        // What the page itself put in its history comes first.
        if !self.tabs[index].view.travel(by) {
            let tab = &self.tabs[index];
            let at = tab.at as i64 + i64::from(by);
            let Some(address) = usize::try_from(at).ok().and_then(|at| tab.history.get(at)) else {
                let way = if by < 0 { "back" } else { "forward" };
                return Err(format!(
                    "There is nothing to go {way} to in tab {}.",
                    tab.id
                ));
            };
            let request = Request::get(address);
            self.tabs[index].at = at as usize;
            self.go(index, request, false);
        }
        self.after(index);
        Ok(self.shown(index, 0, length_of(arguments)))
    }

    fn find(&self, arguments: &Json) -> Result<String, String> {
        let index = self.index_of(tab_of(arguments)?)?;
        let wanted = arguments.text("text").trim().to_lowercase();
        if wanted.is_empty() {
            return Err("Give the text to find.".to_owned());
        }
        let text = reading::read(&self.tabs[index].view.page()).text;
        let lines: Vec<&str> = text.lines().collect();
        let mut out = String::new();
        let mut count = 0;
        let mut offset = 0;
        for (number, line) in lines.iter().enumerate() {
            let found = line.to_lowercase().matches(&wanted).count();
            if found > 0 {
                count += found;
                if count <= 50 {
                    let before = number.checked_sub(1).and_then(|before| lines.get(before));
                    out.push_str(&format!("At offset {offset}:\n"));
                    if let Some(before) = before.filter(|line| !line.is_empty()) {
                        out.push_str(&format!("  {before}\n"));
                    }
                    out.push_str(&format!("> {line}\n"));
                }
            }
            offset += line.len() + 1;
        }
        Ok(match count {
            0 => format!("{wanted:?} is not on the page."),
            _ => format!("Found {count} times.\n\n{out}"),
        })
    }

    fn wait(&mut self, arguments: &Json) -> Result<String, String> {
        let id = tab_of(arguments)?;
        let mut index = self.index_of(id)?;
        let seconds = arguments
            .get("seconds")
            .and_then(Json::as_f64)
            .unwrap_or(5.0);
        let limit = Duration::from_secs_f64(seconds.clamp(0.0, LONGEST_WAIT));
        let wanted = arguments.text("text").to_lowercase();
        let started = Instant::now();
        while started.elapsed() < limit {
            self.turn();
            index = self
                .index_of(id)
                .map_err(|_| "The tab closed itself.".to_owned())?;
            if !wanted.is_empty() {
                let text = reading::read(&self.tabs[index].view.page()).text;
                if text.to_lowercase().contains(&wanted) {
                    return Ok(self.shown(index, 0, length_of(arguments)));
                }
            }
            std::thread::sleep(Duration::from_millis(50));
        }
        let shown = self.shown(index, 0, length_of(arguments));
        Ok(match wanted.is_empty() {
            true => shown,
            false => format!("{wanted:?} did not appear in {seconds} seconds.\n\n{shown}"),
        })
    }

    fn screenshot(&self, arguments: &Json) -> Result<Reply, String> {
        let index = self.index_of(tab_of(arguments)?)?;
        let view = &self.tabs[index].view;
        let page = view.page();
        let picture = match arguments.get("whole").is_some_and(Json::is_true) {
            true => {
                let whole = page.render_full(1);
                let height = whole.height().min(TALLEST);
                whole.cropped(whole.width(), height)
            }
            false => page.render_scaled(view.scroll(), 1),
        };
        let png = picture.encode().map_err(|error| error.to_string())?;
        Ok(Reply {
            content: vec![
                Content::Png(png),
                Content::Text(format!(
                    "Tab {} as it looks, {} by {} pixels.",
                    self.tabs[index].id,
                    picture.width(),
                    picture.height()
                )),
            ],
            failed: false,
        })
    }

    fn list(&self) -> String {
        if self.tabs.is_empty() {
            return "No tabs are open. Use `open` to open one.".to_owned();
        }
        let mut out = String::new();
        for tab in &self.tabs {
            let page = tab.view.page();
            let title = page.title().unwrap_or_default();
            let url = page.url().unwrap_or_default();
            out.push_str(&format!("Tab {}: {} {url}\n", tab.id, title.trim()));
        }
        out
    }

    fn open(&mut self, arguments: &Json) -> Result<String, String> {
        let typed = arguments.text("url").trim();
        if typed.is_empty() {
            return Err("Give the address to open, or words to search for.".to_owned());
        }
        let address = self.settings.address_for(typed);
        if !address.starts_with("http://") && !address.starts_with("https://") {
            return Err(format!(
                "{address} is not a web address. Only http and https are opened."
            ));
        }
        if let Some(why) = self.refusal(&address) {
            return Err(why);
        }
        let index = match arguments.get("tab").and_then(Json::as_f64) {
            Some(id) => {
                let index = self.index_of(id as u32)?;
                self.go(index, Request::get(&address), true);
                index
            }
            None => {
                let id = self.open_tab(Request::get(&address), None)?;
                self.index_of(id)?
            }
        };
        Ok(self.shown(index, 0, length_of(arguments)))
    }

    fn close(&mut self, arguments: &Json) -> Result<String, String> {
        let index = self.index_of(tab_of(arguments)?)?;
        let tab = self.tabs.remove(index);
        let mut view = tab.view;
        view.hush();
        Ok(format!("Closed tab {}.", tab.id))
    }
}

fn cache_get(cache: &HashMap<String, Option<Vec<u8>>>, resource: &str) -> Option<Vec<u8>> {
    cache.get(resource).cloned().flatten()
}

/// Scrolls a view, as far as its page goes.
fn scroll_by(view: &mut View, by: f32) {
    let room = (view.page().content_height() - VIEWPORT.height as f32).max(0.0);
    let to = (view.scroll() + by).clamp(0.0, room).round();
    view.set_scroll(to);
}

fn tab_of(arguments: &Json) -> Result<u32, String> {
    let id = arguments.get("tab").and_then(Json::as_f64);
    id.filter(|id| *id >= 0.0 && id.fract() == 0.0)
        .map(|id| id as u32)
        .ok_or_else(|| "Give the number of the tab.".to_owned())
}

fn length_of(arguments: &Json) -> usize {
    let asked = arguments.get("length").and_then(Json::as_f64);
    asked.map_or(LENGTH, |length| length.clamp(500.0, 100_000.0) as usize)
}

/// As much of a text as `length` from `offset`, ending at the end of a line where one is
/// near, and where it ends.
fn part_of(text: &str, offset: usize, length: usize) -> (&str, usize) {
    let mut start = offset.min(text.len());
    while !text.is_char_boundary(start) {
        start -= 1;
    }
    let mut end = (start + length).min(text.len());
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    if end < text.len()
        && let Some(line) = text[start..end].rfind('\n').filter(|&at| at > length / 2)
    {
        end = start + line + 1;
    }
    (&text[start..end], end)
}

impl Tools for Host {
    fn name(&self) -> (&str, &str) {
        ("wavelength", env!("CARGO_PKG_VERSION"))
    }

    fn instructions(&self) -> &str {
        INSTRUCTIONS
    }

    fn tools(&self) -> Vec<Tool> {
        let tab = || ("tab", property("integer", TAB));
        let target = || ("target", property("string", TARGET));
        let length = || {
            let about = "How many characters of the page to give at most. 12000 if not given.";
            ("length", property("integer", about))
        };
        vec![
            Tool {
                name: "open",
                description: "Opens a web page in a new tab, or in `tab` if one is given, and \
                    gives the page as read. Words that are not an address are searched for.",
                input: schema(
                    vec![
                        (
                            "url",
                            property("string", "The address, or words to search for."),
                        ),
                        tab(),
                        length(),
                    ],
                    &["url"],
                ),
                read_only: true,
                destructive: false,
            },
            Tool {
                name: "read",
                description: "Gives the page in a tab as read: its text in reading order, \
                    with references for what can be pressed or typed in. Long pages come in \
                    parts; `offset` gives the part from there.",
                input: schema(
                    vec![
                        tab(),
                        (
                            "offset",
                            property("integer", "Where to start, in characters."),
                        ),
                        length(),
                    ],
                    &["tab"],
                ),
                read_only: true,
                destructive: false,
            },
            Tool {
                name: "find",
                description: "Finds text on the page in a tab, without regard to case, and \
                    gives each line it is on with the offset to read from.",
                input: schema(
                    vec![tab(), ("text", property("string", "The text to find."))],
                    &["tab", "text"],
                ),
                read_only: true,
                destructive: false,
            },
            Tool {
                name: "click",
                description: "Presses a link, button, checkbox or anything else with a \
                    reference, as a person would, and gives the page that follows. It can send \
                    forms.",
                input: schema(
                    vec![
                        tab(),
                        target(),
                        (
                            "new_tab",
                            property("boolean", "Whether a link opens in a new tab instead."),
                        ),
                        length(),
                    ],
                    &["tab", "target"],
                ),
                read_only: false,
                destructive: true,
            },
            Tool {
                name: "type",
                description: "Puts text in a field in place of what is there, as if typed. \
                    With `submit` it then presses Enter, which usually sends the form.",
                input: schema(
                    vec![
                        tab(),
                        target(),
                        ("text", property("string", "What to type.")),
                        (
                            "submit",
                            property("boolean", "Whether to press Enter after."),
                        ),
                        length(),
                    ],
                    &["tab", "target", "text"],
                ),
                read_only: false,
                destructive: true,
            },
            Tool {
                name: "choose",
                description: "Chooses an option of a menu, a [select], by what it says.",
                input: schema(
                    vec![
                        tab(),
                        target(),
                        ("option", property("string", "What the option says.")),
                        length(),
                    ],
                    &["tab", "target", "option"],
                ),
                read_only: false,
                destructive: true,
            },
            Tool {
                name: "press",
                description: "Presses a key where the focus is: Enter, Escape, Tab, Backspace, \
                    Delete, the arrows, Home, End, PageUp or PageDown.",
                input: schema(
                    vec![tab(), ("key", property("string", "The key.")), length()],
                    &["tab", "key"],
                ),
                read_only: false,
                destructive: true,
            },
            Tool {
                name: "scroll",
                description: "Scrolls a tab to the top, the bottom, a reference, or `by` so \
                    many pixels. Only needed for pages that load more as they are scrolled.",
                input: schema(
                    vec![
                        tab(),
                        (
                            "to",
                            property("string", "`top`, `bottom`, or a reference such as `e42`."),
                        ),
                        (
                            "by",
                            property("number", "Pixels to scroll, down or, if less than 0, up."),
                        ),
                        length(),
                    ],
                    &["tab"],
                ),
                read_only: true,
                destructive: false,
            },
            Tool {
                name: "back",
                description: "Goes back in a tab, and gives the page.",
                input: schema(vec![tab(), length()], &["tab"]),
                read_only: true,
                destructive: false,
            },
            Tool {
                name: "forward",
                description: "Goes forward in a tab, and gives the page.",
                input: schema(vec![tab(), length()], &["tab"]),
                read_only: true,
                destructive: false,
            },
            Tool {
                name: "wait",
                description: "Lets a tab run for up to `seconds`, or until `text` appears on \
                    it, for pages that are still loading. Gives the page.",
                input: schema(
                    vec![
                        tab(),
                        ("text", property("string", "Text to wait for.")),
                        (
                            "seconds",
                            property("number", "How long to wait at most, up to 30."),
                        ),
                        length(),
                    ],
                    &["tab"],
                ),
                read_only: true,
                destructive: false,
            },
            Tool {
                name: "screenshot",
                description: "A picture of a tab as it looks, or with `whole` of all of its \
                    page. Reading is usually better; this is for what is in pictures.",
                input: schema(
                    vec![
                        tab(),
                        (
                            "whole",
                            property("boolean", "Whether to show the whole page."),
                        ),
                    ],
                    &["tab"],
                ),
                read_only: true,
                destructive: false,
            },
            Tool {
                name: "tabs",
                description: "Lists the open tabs, with their numbers, titles and addresses.",
                input: schema(Vec::new(), &[]),
                read_only: true,
                destructive: false,
            },
            Tool {
                name: "close",
                description: "Closes a tab.",
                input: schema(vec![tab()], &["tab"]),
                read_only: false,
                destructive: false,
            },
        ]
    }

    fn call(&mut self, name: &str, arguments: &Json) -> Reply {
        let outcome = match name {
            "open" => self.open(arguments),
            "read" => {
                let offset = arguments
                    .get("offset")
                    .and_then(Json::as_f64)
                    .unwrap_or(0.0);
                tab_of(arguments)
                    .and_then(|id| self.index_of(id))
                    .map(|index| self.shown(index, offset.max(0.0) as usize, length_of(arguments)))
            }
            "find" => self.find(arguments),
            "click" => self.click(arguments),
            "type" => self.type_text(arguments),
            "choose" => self.choose(arguments),
            "press" => self.press_key(arguments),
            "scroll" => self.scroll(arguments),
            "back" => self.travel(arguments, -1),
            "forward" => self.travel(arguments, 1),
            "wait" => self.wait(arguments),
            "screenshot" => return self.screenshot(arguments).unwrap_or_else(Reply::failure),
            "tabs" => Ok(self.list()),
            "close" => self.close(arguments),
            _ => Err(format!("There is no tool called {name}.")),
        };
        match outcome {
            Ok(text) => Reply::text(text),
            Err(why) => Reply::failure(why),
        }
    }

    fn idle(&mut self) {
        self.turn();
    }
}

/// Serves agents over standard input and output until they go.
pub fn serve(allowed: Allowed) -> crate::error::Result<()> {
    let mut host = Host::new(allowed);
    let input = std::io::BufReader::new(std::io::stdin());
    crate::mcp::serve(&mut host, input, std::io::stdout())
        .map_err(|error| crate::error::Error::Usage(error.to_string()))?;
    host.keeper.save();
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn long_pages_come_in_parts_that_end_with_lines() {
        let text = "one\ntwo\nthree\nfour";
        assert_eq!(part_of(text, 0, 100), (text, text.len()));
        assert_eq!(part_of(text, 0, 10), ("one\ntwo\n", 8));
        assert_eq!(part_of(text, 8, 100), ("three\nfour", text.len()));
        assert_eq!(part_of("é", 1, 1), ("", 0));
    }
}
