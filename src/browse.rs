//! The browser window: its interface on top of a page, both rendered by the engine.
//!
//! This is deliberately small. Loading is synchronous, so the window does not
//! respond while a page and its scripts are being fetched.
//! History lasts as long as the window is open. What pages were visited is remembered longer,
//! for finding them while an address is typed.

use std::collections::HashMap;
use std::sync::Arc;
use std::sync::mpsc::{self, Receiver, Sender};
use std::time::{Duration, Instant, SystemTime};

use minifb::{Key, KeyRepeat, MouseButton, MouseMode, Window, WindowOptions};

use crate::atlas::{self, Atlas, Shown};
use crate::bookmarks::{self, Bookmarks};
use crate::edit::{self, Edit, Selection, Step, UndoStack};
use crate::engine::raster::rounded_rect_coverage;
use crate::engine::style::Pointer;
use crate::error::{Error, Result};
use crate::find;
use crate::image::Image;
use crate::inspect::{self, Inspector};
use crate::keep::Keeper;
use crate::net::{self, Request};
use crate::page::{Page, Viewport};
use crate::pages::{self, Signal};
use crate::pdf::{Pdf, Why};
use crate::preferences::{Asked, Chosen, Preferences};
use crate::profile::{Profile, TabStorage};
use crate::prompt::{self, Answer, Card, Prompt};
#[cfg(feature = "js")]
use crate::script::Errand;
use crate::session::{History, Visit};
use crate::settings::{Change, Settings, Theme};
use crate::sites::{Ending, Sites, Turn};
use crate::suggest::{self, Choice, List, Row};
use crate::toolbar::{self, Action, Toolbar};
use crate::url;
use crate::view::{Outcome, View};
use crate::vim::{self, Command};

/// Set this environment variable to a file path to save the first frame there and exit.
/// It exists so the window can be checked without a person watching it.
pub const SNAPSHOT_ENV: &str = "WAVELENGTH_SNAPSHOT";
/// Set this to `light` or `dark` to override the system's appearance.
pub const THEME_ENV: &str = "WAVELENGTH_THEME";
/// Set this to 1 or 2 to override how many device pixels are drawn to a CSS pixel.
pub const SCALE_ENV: &str = "WAVELENGTH_SCALE";

const LINE_SCROLL: f32 = 48.0;
const WHEEL_SCROLL: f32 = 6.0;
/// How long the scroll bar stays after the page last moved.
/// How long the card about a file that was saved stays.
const SAVED_TIME: Duration = Duration::from_secs(8);
const SCROLLBAR_TIME: Duration = Duration::from_millis(900);
const BLANK_URL: &str = "about:blank";
const START_URL: &str = "wavelength://start";
const HISTORY_URL: &str = "wavelength://history";
const BOOKMARKS_URL: &str = "wavelength://bookmarks";
const PANEL_URL: &str = "wavelength://atlas";
const SETTINGS_URL: &str = pages::SETTINGS;
/// How far the bar text is found with is from the edges of the page.
const FIND_GAP: u32 = 10;
/// How wide Atlas is beside the page, at most.
const PANEL_WIDTH: u32 = 360;

/// Forwards typed characters from the window to the main loop.
struct Typed(Sender<char>);

impl minifb::InputCallback for Typed {
    fn add_char(&mut self, code: u32) {
        // Control characters and the private-use codes macOS sends for arrow keys are not text.
        let printable = code >= 0x20 && code != 0x7F && !(0xF700..=0xF8FF).contains(&code);
        if let Some(character) = char::from_u32(code).filter(|_| printable) {
            let _ = self.0.send(character);
        }
    }
}

/// One open page with its own scroll position and back and forward list.
struct Tab {
    view: View,
    /// The page as it was last drawn, by its revision.
    drawn: u64,
    /// What the address bar shows, which differs from the page's URL while it is being edited.
    address: String,
    title: String,
    history: History,
    signal: Signal,
    storage: Arc<TabStorage>,
    /// The page that opened it, and the number that page gave it.
    opener: Option<(u64, u32)>,
    /// The document it shows, if that is a PDF.
    pdf: Option<Pdf>,
    /// Where its page's icon is, as of the page's look then.
    icon: Option<((u64, u64), Option<String>)>,
    /// Whether its page was made for a dark window.
    dark: bool,
    /// The page it is going to, while that is on its way.
    pending: Option<Pending>,
}

/// A page being fetched in the background, so that the window keeps going meanwhile.
struct Pending {
    request: Request,
    record: bool,
    initiator: Option<String>,
    started: Instant,
    /// What the address bar and signal were before, to go back to if it is saved instead.
    before: (String, Signal),
    arrived: Receiver<Arrived>,
}

/// What was fetched for a page: the document, and what it refers to.
struct Arrived {
    response: crate::error::Result<net::Response>,
    resources: HashMap<String, Option<Vec<u8>>>,
}

/// Finding text on the page being shown, while its bar is open.
struct Finding {
    /// What was typed, what of it is selected, and what was done to it, to take back.
    query: String,
    selection: Selection,
    history: UndoStack,
    /// Whether keys go to it.
    focused: bool,
    /// The matches, from the top, and which of them is shown.
    found: Vec<find::Found>,
    current: usize,
    /// What they were found in and for: the page, its look then, and what was typed.
    key: Option<(usize, (u64, u64), String)>,
    /// When the page was last looked through.
    searched: Option<Instant>,
}

impl Finding {
    fn new(query: String) -> Self {
        Self {
            selection: Selection::all(&query),
            query,
            history: UndoStack::default(),
            focused: true,
            found: Vec::new(),
            current: 0,
            key: None,
            searched: None,
        }
    }
}

/// What is offered while an address is typed.
#[derive(Default)]
struct Offer {
    /// Whether the list is open.
    open: bool,
    /// What was typed, while the address bar shows a page of the list.
    typed: String,
    rows: Vec<Row>,
    slipped: bool,
    turns: Vec<Turn>,
    /// The rest of the address, shown selected behind the cursor. It is not part of the address
    /// until it is taken.
    ending: Option<Ending>,
    /// The page of the list that was moved to.
    picked: Option<usize>,
    /// Whether the address is being put together from its parts.
    walking: bool,
}

struct Browser {
    window: Window,
    /// Whether pages are fetched in the background. Snapshots wait for them instead.
    loads_behind: bool,
    typed: Receiver<char>,
    size: (usize, usize),
    /// Never empty while the window is open: closing the last tab ends the loop.
    tabs: Vec<Tab>,
    active: usize,
    /// The pages that are kept.
    bookmarks: Bookmarks,
    /// What people chose about the browser, and why the last change was not made.
    settings: Settings,
    refused: Option<String>,
    /// The window of settings, where the system has such windows.
    preferences: Preferences,
    /// The keys of Vim as they are pressed, where those are wanted.
    vim: vim::Keys,
    /// Letters over what can be pressed on the page, while one is typed, with their pictures
    /// and what the page was like when they were put there.
    hints: Option<(vim::Hints, vim::Chips, HintKey)>,
    /// The addresses of tabs that were closed, the last one last.
    closed: Vec<String>,
    /// Text being found on the page, the bar it is typed in, what the mouse is over there, and
    /// what was looked for when the bar was last closed.
    find: Option<Finding>,
    find_bar: find::FindBar,
    find_hover: Option<find::Action>,
    last_find: String,
    /// The cookies and storage of sites.
    profile: Arc<Profile>,
    keeper: Keeper,
    /// The pages visited in this session and before.
    sites: Sites,
    /// Every page loaded in this session, oldest first, shown on the history page.
    visits: Vec<Visit>,
    editing_address: bool,
    offer: Offer,
    /// The list of what is offered, and what the mouse is over on it.
    list: List,
    list_hover: Option<Choice>,
    /// What was done to the address while it is being edited, to take back.
    address_history: UndoStack,
    /// What is selected of the address while it is being edited.
    address_selection: Selection,
    /// Where the mouse button was pressed on the address, and where selecting it started.
    address_drag: Option<((f32, f32), Option<usize>)>,
    /// The last press of the mouse button, and how many in a row it was.
    last_press: Option<(Instant, (f32, f32), u32)>,
    /// Where on the page the mouse was, with the page's scroll position and revision then.
    pointed: (Option<(f32, f32)>, f32, u64),
    /// The shape the page gives the pointer.
    pointer: Pointer,
    /// Whether the mouse button was pressed on the page.
    pressed_page: bool,
    /// Bytes already fetched, so resizing or going back does not fetch them again.
    cache: HashMap<String, Option<Vec<u8>>>,
    mouse_was_down: bool,
    toolbar: Toolbar,
    dark: bool,
    /// When the window opened.
    opened: Instant,
    /// Device pixels to a CSS pixel.
    scale: u32,
    hover: Option<Action>,
    /// The card about the page listening, and what the mouse is over on it.
    prompt: Prompt,
    /// The PDF that has been opened for a tab.
    opened_pdf: Option<Pdf>,
    /// The last file that was saved for a page, where it is, and when.
    saved: Option<(String, std::path::PathBuf, Instant)>,
    /// What asks people things for pages.
    #[cfg(feature = "js")]
    dialogs: Option<std::rc::Rc<crate::dialogs::Dialogs>>,
    /// Whether what was asked for last was saved rather than shown.
    downloaded: bool,
    /// The page that waits to read the clipboard, the number of its request, and its site.
    asking_paste: Option<(u64, u32, String)>,
    prompt_hover: Option<Answer>,
    /// When the page last scrolled, while its scroll bar is showing.
    scrolled: Option<Instant>,
    /// The page as it was last drawn, and what it was drawn from.
    sheet: Image,
    sheet_key: Option<SheetKey>,
    /// Whether the page being shown moved by itself in this turn.
    moving: bool,
    frame: Vec<u32>,
    /// Whether the page has to be drawn again.
    dirty: bool,
    /// Bands of the page already painted, shown again while it scrolls without changing.
    tiles: Option<Tiles>,
    /// The icons of sites, shown in their tabs.
    icons: crate::favicon::Icons,
    /// The panel as it was last painted, and what it was painted from.
    panel_picture: Option<(PictureKey, Image)>,
    /// Atlas, and its panel beside the page while that is shown.
    atlas: Atlas,
    panel: Option<View>,
    /// What the panel was drawn from, the page it was about, and whether it is out of date.
    panel_html: String,
    /// The same without the answer being written, which is put in as it arrives.
    panel_outline: String,
    panel_for: String,
    panel_stale: bool,
    /// Whether keys go to the panel, the mouse button was pressed on it, and is over it.
    panel_focused: bool,
    panel_pressed: bool,
    panel_pointed: bool,
    /// The console, shown in the panel's place while it is open, and the page whose console
    /// it has taken in, with how much of it.
    inspect: Inspector,
    #[cfg_attr(
        not(feature = "js"),
        allow(dead_code, reason = "without scripts there is no console to read")
    )]
    console_seen: (Option<u64>, u64),
    /// The menu of a right click: where it is in the window and what on the page it is about,
    /// and which of its choices the mouse is over.
    menu: inspect::Menu,
    menu_at: Option<((f32, f32), (f32, f32))>,
    menu_hover: Option<inspect::Choice>,
    right_was_down: bool,
}

/// Bands of a page painted for one look of it, by their number down the page.
struct Tiles {
    key: (usize, (u64, u64), (u32, u32, u32)),
    painted: HashMap<i64, Image>,
}

/// What a picture of a page was painted from: its look, its scroll position, the scale and
/// its width.
type PictureKey = ((u64, u64), u32, u32, u32);

/// What the sheet with the page on it was drawn from: the page, its look, its scroll position,
/// the scale, the size of the view, and whether the scroll bar shows.
type SheetKey = (usize, (u64, u64), u32, (u32, u32, u32), bool);

/// What a page was like when letters were put over it: the tab, and how far it was scrolled.
type HintKey = (usize, u32);

/// The most links that get letters, and the most closed tabs that are remembered.
const MOST_HINTS: usize = 400;
const MOST_CLOSED: usize = 25;

/// Set this to see how long frames take: every two seconds, and each slow frame by itself.
/// It is written to the terminal and to `frames.log` where the browser keeps its things.
const FRAMES_ENV: &str = "WAVELENGTH_FRAMES";
/// A frame this long is written down by itself.
const SLOW_FRAME: Duration = Duration::from_millis(80);

/// A part of a frame.
#[derive(Clone, Copy)]
enum Phase {
    Input,
    /// Pages arriving, and the scripts of every open page.
    Scripts,
    /// Atlas, the console and the other things beside the page.
    Beside,
    Draw,
    Show,
}

const PHASES: [&str; 5] = [
    "input",
    "pages and scripts",
    "atlas and panels",
    "draw",
    "show",
];

/// How long frames took, and the parts of them, while that is wanted.
struct Frames {
    on: bool,
    since: Instant,
    began: Instant,
    last: Instant,
    /// Time in each part, in this frame alone, the longest frame, frames and frames that
    /// were drawn.
    spent: [Duration; 5],
    frame: [Duration; 5],
    longest: Duration,
    count: u32,
    drawn: u32,
}

impl Frames {
    fn new() -> Self {
        let now = Instant::now();
        Self {
            on: std::env::var_os(FRAMES_ENV).is_some(),
            since: now,
            began: now,
            last: now,
            spent: [Duration::ZERO; 5],
            frame: [Duration::ZERO; 5],
            longest: Duration::ZERO,
            count: 0,
            drawn: 0,
        }
    }

    fn start(&mut self) {
        if self.on {
            self.began = Instant::now();
            self.last = self.began;
            self.frame = [Duration::ZERO; 5];
        }
    }

    /// Writes a line to the terminal and to the file.
    fn write(line: &str) {
        use std::io::Write;
        eprintln!("{line}");
        let file = crate::disk::folder().map(|folder| folder.join("frames.log"));
        let file = file.and_then(|path| {
            let mut options = std::fs::OpenOptions::new();
            options.create(true).append(true).open(path).ok()
        });
        if let Some(mut file) = file {
            let _ = writeln!(file, "{line}");
        }
    }

    fn mark(&mut self, phase: Phase) {
        if self.on {
            let now = Instant::now();
            self.spent[phase as usize] += now - self.last;
            self.frame[phase as usize] += now - self.last;
            self.last = now;
        }
    }

    /// `about` says what was shown, where a frame was slow.
    fn end(&mut self, drawn: bool, about: impl Fn() -> String) {
        if !self.on {
            return;
        }
        self.count += 1;
        self.drawn += u32::from(drawn);
        let took = self.began.elapsed();
        self.longest = self.longest.max(took);
        if took >= SLOW_FRAME {
            let parts: Vec<String> = PHASES
                .iter()
                .zip(self.frame)
                .filter(|(_, spent)| spent.as_millis() > 0)
                .map(|(name, spent)| format!("{name} {} ms", spent.as_millis()))
                .collect();
            Self::write(&format!(
                "slow frame {} ms: {}; {}",
                took.as_millis(),
                parts.join(", "),
                about()
            ));
        }
        let over = self.since.elapsed();
        if over < Duration::from_secs(2) {
            return;
        }
        let each = |spent: Duration| spent.as_secs_f64() * 1000.0 / f64::from(self.count.max(1));
        Self::write(&format!(
            "{:.0} fps, {} of {} drawn; per frame: input {:.1} ms, pages and scripts {:.1}, atlas and panels {:.1}, draw {:.1}, show {:.1}; longest {:.1}",
            f64::from(self.count) / over.as_secs_f64(),
            self.drawn,
            self.count,
            each(self.spent[0]),
            each(self.spent[1]),
            each(self.spent[2]),
            each(self.spent[3]),
            each(self.spent[4]),
            self.longest.as_secs_f64() * 1000.0
        ));
        *self = Self::new();
    }
}

/// Whether the system shows dark interfaces.
fn dark_theme() -> bool {
    if let Ok(theme) = std::env::var(THEME_ENV) {
        return theme == "dark";
    }
    cfg!(target_os = "macos")
        && std::process::Command::new("defaults")
            .args(["read", "-g", "AppleInterfaceStyle"])
            .output()
            .is_ok_and(|output| output.stdout.starts_with(b"Dark"))
}

/// Whether the window is dark, for a theme that was chosen.
fn is_dark(theme: Theme) -> bool {
    match theme {
        Theme::System => dark_theme(),
        Theme::Light => false,
        Theme::Dark => true,
    }
}

/// How many device pixels the display has to a CSS pixel.
fn display_scale() -> u32 {
    if let Some(scale) = std::env::var(SCALE_ENV)
        .ok()
        .and_then(|value| value.parse().ok())
    {
        return u32::clamp(scale, 1, 2);
    }
    let retina = cfg!(target_os = "macos")
        && std::process::Command::new("system_profiler")
            .args(["SPDisplaysDataType", "-json"])
            .output()
            .is_ok_and(|output| {
                String::from_utf8_lossy(&output.stdout)
                    .to_ascii_lowercase()
                    .contains("retina")
            });
    if retina { 2 } else { 1 }
}

/// Opens the browser window with one tab per address, or a start page, and runs until it is closed.
pub fn run(addresses: &[String]) -> Result<()> {
    let window_error = |error: minifb::Error| Error::Window(error.to_string());
    // The window fills the screen but for the menu bar and the Dock. Snapshots keep a size of
    // their own, so that pictures of the window compare.
    let filling = cursor::filling().filter(|_| std::env::var_os(SNAPSHOT_ENV).is_none());
    let size = filling.map_or((1100, 760), |(size, _)| size);
    let options = WindowOptions {
        resize: true,
        ..WindowOptions::default()
    };
    let mut window = Window::new("Wavelength", size.0, size.1, options).map_err(window_error)?;
    if let Some((_, (x, y))) = filling {
        window.set_position(x, y);
    }
    window.set_target_fps(60);
    if std::env::var_os(SNAPSHOT_ENV).is_none() {
        Preferences::add_menu(&mut window);
    }
    let scale = display_scale();
    let (sender, typed) = mpsc::channel();
    window.set_input_callback(Box::new(Typed(sender)));

    let snapshot = std::env::var_os(SNAPSHOT_ENV);
    let bookmarks = Bookmarks::open();
    // What is looked at for a picture is nobody's visit.
    let mut sites = match snapshot {
        Some(_) => Sites::default(),
        None => Sites::open(),
    };
    sites.know(bookmarks.list());
    let keeper = match snapshot {
        Some(_) => Keeper::at(None),
        None => Keeper::open(),
    };
    let settings = match snapshot {
        Some(_) => Settings::at(None),
        None => Settings::open(),
    };
    let dark = is_dark(settings.theme);
    let mut browser = Browser {
        loads_behind: std::env::var_os(SNAPSHOT_ENV).is_none(),
        window,
        typed,
        size,
        tabs: Vec::new(),
        active: 0,
        bookmarks,
        settings,
        refused: None,
        preferences: Preferences::default(),
        vim: vim::Keys::default(),
        hints: None,
        closed: Vec::new(),
        find: None,
        find_bar: find::FindBar::new(dark),
        find_hover: None,
        last_find: String::new(),
        profile: Arc::clone(keeper.profile()),
        keeper,
        sites,
        visits: Vec::new(),
        editing_address: false,
        offer: Offer::default(),
        list: List::new(dark),
        list_hover: None,
        address_history: UndoStack::default(),
        address_selection: Selection::default(),
        address_drag: None,
        last_press: None,
        pointed: (None, 0.0, 0),
        pointer: Pointer::Arrow,
        pressed_page: false,
        cache: HashMap::from([(pages::FONT_URL.to_owned(), Some(pages::FONT.to_vec()))]),
        mouse_was_down: false,
        toolbar: Toolbar::new(dark),
        dark,
        opened: Instant::now(),
        scale,
        hover: None,
        prompt: Prompt::new(dark),
        opened_pdf: None,
        asking_paste: None,
        saved: None,
        #[cfg(feature = "js")]
        dialogs: snapshot.is_none().then(crate::dialogs::Dialogs::start),
        downloaded: false,
        prompt_hover: None,
        scrolled: None,
        sheet: Image::new(1, 1, [255, 255, 255, 255]),
        sheet_key: None,
        moving: false,
        frame: Vec::new(),
        dirty: true,
        tiles: None,
        icons: crate::favicon::Icons::new(dark),
        panel_picture: None,
        atlas: match snapshot {
            Some(_) => Atlas::off(),
            None => Atlas::open(),
        },
        panel: None,
        panel_html: String::new(),
        panel_outline: String::new(),
        panel_for: String::new(),
        panel_stale: false,
        panel_focused: false,
        panel_pressed: false,
        panel_pointed: false,
        inspect: Inspector::default(),
        console_seen: (None, 0),
        menu: inspect::Menu::new(dark),
        menu_at: None,
        menu_hover: None,
        right_was_down: false,
    };
    if addresses.is_empty() {
        browser.open_tab(&browser.home(), None);
    }
    for address in addresses {
        browser.open_tab(&url::from_input(address), None);
    }

    let mut frames = Frames::new();
    while browser.window.is_open() && !browser.tabs.is_empty() {
        frames.start();
        browser.handle_resize();
        if browser.window.is_menu_pressed() == Some(crate::preferences::MENU) {
            browser.open_settings();
        }
        browser.turn_preferences();
        browser.handle_keyboard();
        browser.handle_mouse();
        frames.mark(Phase::Input);
        if browser.tabs.is_empty() {
            break;
        }
        if snapshot.is_some() {
            let patience = std::time::Duration::from_secs(15);
            browser.tab_mut().view.settle(patience);
            let started = Instant::now();
            while browser.tab().pdf.is_some() && started.elapsed() < Duration::from_secs(2) {
                browser.turn_pdf();
                std::thread::sleep(Duration::from_millis(20));
            }
        }
        browser.turn_pending();
        browser.run_scripts();
        frames.mark(Phase::Scripts);
        browser.turn_atlas();
        browser.turn_inspect();
        browser.turn_icons();
        #[cfg(feature = "js")]
        cursor::publish_display(browser.size, browser.scale);
        browser.keeper.turn();
        frames.mark(Phase::Beside);
        if browser.tabs.is_empty() {
            break;
        }
        let drawn = browser.redraw()?;
        frames.mark(Phase::Draw);
        if drawn {
            browser.present().map_err(window_error)?;
        } else {
            browser.window.update();
        }
        frames.mark(Phase::Show);
        frames.end(drawn, || {
            // Only the site is named, never the page.
            let page = browser.tab().view.page();
            let site = page.url().and_then(crate::policy::host).unwrap_or_default();
            let beside = match (browser.atlas.open, browser.inspect.open) {
                (true, _) => ", Atlas open",
                (_, true) => ", console open",
                _ => "",
            };
            format!("{} tabs, showing {site}{beside}", browser.tabs.len())
        });
        if let Some(path) = &snapshot {
            return browser.save_frame(std::path::Path::new(path));
        }
    }
    Ok(())
}

fn page_viewport(size: (usize, usize), bar: bool) -> Viewport {
    Viewport {
        width: (size.0 as u32).saturating_sub(2 * toolbar::INSET).max(1),
        height: (size.1 as u32)
            .saturating_sub(toolbar::height(bar) + toolbar::INSET)
            .max(1),
    }
}

impl Browser {
    /// The height of the interface above the page.
    fn top(&self) -> u32 {
        toolbar::height(self.bookmarks.shows_bar())
    }

    fn viewport(&self) -> Viewport {
        let mut viewport = page_viewport(self.size, self.bookmarks.shows_bar());
        if self.atlas.open || self.inspect.open {
            let room = self.panel_width() + toolbar::INSET;
            viewport.width = viewport.width.saturating_sub(room).max(1);
        }
        viewport
    }

    /// How wide Atlas is beside the page.
    fn panel_width(&self) -> u32 {
        PANEL_WIDTH.min(self.size.0 as u32 / 2)
    }

    fn panel_viewport(&self) -> Viewport {
        Viewport {
            width: self.panel_width(),
            height: self.viewport().height,
        }
    }

    /// Where a point of the window is on the panel, if it is there.
    fn on_panel(&self, (x, y): (f32, f32)) -> Option<(f32, f32)> {
        self.panel.as_ref()?;
        let left = (2 * toolbar::INSET + self.viewport().width) as f32;
        let (x, y) = (x - left, y - self.top() as f32);
        let size = self.panel_viewport();
        let inside = x >= 0.0 && y >= 0.0 && x < size.width as f32 && y < size.height as f32;
        inside.then_some((x, y))
    }

    /// What has the keyboard: the panel, or the page.
    fn focus_view(&mut self) -> &mut View {
        match (self.panel_focused, &mut self.panel) {
            (true, Some(panel)) => panel,
            _ => &mut self.tabs[self.active].view,
        }
    }

    fn focus_ref(&self) -> &View {
        match (self.panel_focused, &self.panel) {
            (true, Some(panel)) => panel,
            _ => &self.tabs[self.active].view,
        }
    }

    /// Shows Atlas beside the page, or hides it.
    fn toggle_atlas(&mut self) {
        // The console is in the same place, and makes way.
        self.inspect.open = false;
        self.inspect.picking = false;
        self.atlas.open = !self.atlas.open;
        self.panel = None;
        self.panel_html.clear();
        self.panel_focused = false;
        self.panel_pressed = false;
        let viewport = self.viewport();
        self.tab_mut().view.resize(viewport);
        self.scroll_by(0.0);
        self.build_panel(true, true);
        self.dirty = true;
    }

    /// The page shown, as Atlas needs it: with its selection and text when it is to be sent.
    fn shown(&self, whole: bool) -> Shown {
        let tab = &self.tabs[self.active];
        let page = tab.view.page();
        let mut shown = Shown {
            url: page.url().unwrap_or_default().to_owned(),
            title: tab.title.clone(),
            ..Shown::default()
        };
        if whole {
            shown.text = page.text();
            drop(page);
            shown.selection = tab.view.selected_text().unwrap_or_default();
        }
        shown
    }

    /// Draws the panel again from what Atlas knows. Unless `force`, not while someone types in
    /// it or presses on it. `read` keeps what was typed in its fields.
    fn build_panel(&mut self, force: bool, read: bool) {
        if self.inspect.open {
            self.build_console(read);
            return;
        }
        if !self.atlas.open {
            return;
        }
        let html = self.atlas.panel(&self.shown(false), self.dark);
        if self.panel.is_some() && html == self.panel_html {
            self.panel_stale = false;
            return;
        }
        // An answer being written changes nothing but itself: its text is put in where it
        // is, which is quick, and keeps what is typed and where the panel is scrolled to.
        let answer = self.atlas.answer();
        let outline = match &answer {
            Some((_, text)) => html.replacen(text.as_str(), "", 1),
            None => html.clone(),
        };
        let height = self.panel_viewport().height as f32;
        if let (Some((element, text)), Some(panel)) = (&answer, &mut self.panel)
            && outline == self.panel_outline
            && outline != html
        {
            let room = |panel: &View| (panel.page().content_height() - height).max(0.0);
            let followed = room(panel) > 0.0 && panel.scroll() >= room(panel) - 2.0;
            let put = panel.still_page().is_some_and(|page| {
                let found = page.select(element).ok();
                let node = found.and_then(|found| found.first().copied());
                node.is_some_and(|node| {
                    page.mutate(|doc| doc.set_inner_html(node, text));
                    true
                })
            });
            if put {
                // Read at its end, it is followed down as it grows.
                let limit = room(panel);
                if followed || panel.scroll() > limit {
                    panel.set_scroll(limit);
                }
                self.panel_html = html;
                self.dirty = true;
                return;
            }
        }
        // What is being typed in is typed in again afterwards, where it was left.
        let mut typing = None;
        if let Some(panel) = &self.panel {
            if self.panel_pressed && !force {
                self.panel_stale = true;
                return;
            }
            let page = panel.page();
            if self.panel_focused && panel.is_typing() {
                let field = page
                    .focused()
                    .and_then(|field| page.document().element(field));
                typing = field.and_then(|field| field.attribute("name").map(str::to_owned));
            }
            if read || typing.is_some() {
                self.atlas.drafts = page.drafts().into_iter().collect();
            }
        }
        let read = read || typing.is_some();
        self.panel_stale = false;
        // What was typed may be part of what is drawn.
        let html = match read {
            true => self.atlas.panel(&self.shown(false), self.dark),
            false => html,
        };
        let outline = match self.atlas.answer() {
            Some((_, text)) => html.replacen(text.as_str(), "", 1),
            None => html.clone(),
        };
        let viewport = self.panel_viewport();
        let scroll = self.panel.as_ref().map_or(0.0, View::scroll);
        let font = |url: &str| (url == pages::FONT_URL).then(|| pages::FONT.to_vec());
        let mut view = View::still(Page::open(&html, PANEL_URL, viewport, &mut |url| font(url)));
        // A field that is typed in shows where, with a cursor that blinks.
        if let Some(page) = view.still_page() {
            page.show_caret();
        }
        let limit = (view.page().content_height() - viewport.height as f32).max(0.0);
        view.set_scroll(scroll.min(limit));
        self.panel = Some(view);
        self.panel_html = html;
        self.panel_outline = outline;
        self.dirty = true;
        if let Some(name) = typing {
            self.focus_panel_field(&name);
        }
    }

    /// Puts the keyboard in a field of the panel, at the end of what it holds.
    fn focus_panel_field(&mut self, name: &str) {
        let Some(page) = self.panel.as_mut().and_then(View::still_page) else {
            return;
        };
        let plain = name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_');
        let found = page
            .select(&format!("[name='{name}']"))
            .ok()
            .filter(|_| plain);
        if let Some(field) = found.and_then(|found| found.first().copied()) {
            let end = page.value(field).len();
            page.focus(Some(field));
            page.select_text(field, Selection::at(end));
            page.show_caret();
            self.editing_address = false;
            self.panel_focused = true;
            self.dirty = true;
        }
    }

    /// Works out where each tab's icon is when its page changes, and takes in icons that
    /// have arrived.
    fn turn_icons(&mut self) {
        self.icons.turn();
        for tab in &mut self.tabs {
            let page = tab.view.page();
            let look = page.appearance();
            if tab.icon.as_ref().is_some_and(|(seen, _)| *seen == look) {
                continue;
            }
            let wanted = crate::favicon::wanted(&page);
            drop(page);
            tab.icon = Some((look, wanted));
        }
    }

    /// Takes in what Atlas has heard, and keeps it up with the page shown.
    fn turn_atlas(&mut self) {
        let url = self.tab().view.page().url().unwrap_or_default().to_owned();
        self.atlas.show(&url);
        let changed = self.atlas.turn();
        if let Some(link) = self.atlas.take_link() {
            self.open_tab(&link, None);
        }
        // What Atlas staged for this browser: pages to open, behind this one where asked.
        for (url, background) in self.atlas.take_opens() {
            let shown = self.active;
            self.open_tab(&url, None);
            if background {
                self.switch_tab(shown);
            }
        }
        // Something to answer or to read shows the panel, where it is.
        if self.atlas.take_attention() && !self.atlas.open {
            self.toggle_atlas();
        }
        if changed {
            self.add_found();
        }
        if self.atlas.open && (changed || self.panel_stale || self.panel_for != url) {
            self.panel_for = url;
            self.build_panel(false, true);
        }
        if changed {
            self.dirty = true;
        }
    }

    /// Adds what Atlas found for what is typed to the list under the address.
    fn add_found(&mut self) {
        if !self.editing_address || !self.offer.open {
            return;
        }
        const MOST: usize = 4;
        let found = self
            .atlas
            .found(&self.offer.typed)
            .iter()
            .take(MOST)
            .map(Row::found);
        let found: Vec<Row> = found.collect();
        self.offer.rows.retain(|row| !row.found);
        for row in found {
            if !self.offer.rows.iter().any(|known| known.url == row.url) {
                self.offer.rows.push(row);
            }
        }
        if self
            .offer
            .picked
            .is_some_and(|at| at >= self.offer.rows.len())
        {
            self.offer.picked = None;
        }
        self.dirty = true;
    }

    /// Shows the console beside the page, or hides it.
    fn toggle_inspect(&mut self) {
        self.inspect.open = !self.inspect.open;
        self.inspect.picking = false;
        if self.inspect.open {
            self.atlas.open = false;
            self.editing_address = false;
            self.unfocus_find();
            self.tab_mut().view.blur();
        }
        self.panel = None;
        self.panel_html.clear();
        // Opened, its line is ready to be typed on.
        self.panel_focused = self.inspect.open;
        self.panel_pressed = false;
        let viewport = self.viewport();
        self.tab_mut().view.resize(viewport);
        self.scroll_by(0.0);
        self.turn_inspect();
        self.build_panel(true, true);
        self.dirty = true;
    }

    /// Draws the console again. `read` keeps what is typed on its line.
    fn build_console(&mut self, read: bool) {
        let viewport = self.panel_viewport();
        let room = |view: &View| (view.page().content_height() - viewport.height as f32).max(0.0);
        // Scrolled back to read, it stays where it is; otherwise the newest line shows.
        let mut kept = None;
        if let Some(panel) = &self.panel {
            if read {
                let drafts = panel.page().drafts();
                let typed = drafts.into_iter().find(|(name, _)| name == "code");
                self.inspect.draft = typed.map(|(_, typed)| typed).unwrap_or_default();
            }
            kept = (panel.scroll() < room(panel) - 2.0).then(|| panel.scroll());
        }
        let html = self.inspect.panel(self.dark);
        if self.panel.is_some() && html == self.panel_html {
            return;
        }
        let font = |url: &str| (url == pages::FONT_URL).then(|| pages::FONT.to_vec());
        let mut view = View::still(Page::open(&html, PANEL_URL, viewport, &mut |url| font(url)));
        // A field that is typed in shows where, with a cursor that blinks.
        if let Some(page) = view.still_page() {
            page.show_caret();
        }
        let limit = room(&view);
        view.set_scroll(kept.map_or(limit, |kept| kept.min(limit)));
        if self.panel_focused
            && let Some(page) = view.still_page()
            && let Some(field) = page
                .select("input")
                .ok()
                .and_then(|found| found.first().copied())
        {
            page.focus(Some(field));
            page.select_text(field, Selection::at(self.inspect.draft.len()));
            page.show_caret();
        }
        self.panel = Some(view);
        self.panel_html = html;
        self.dirty = true;
    }

    /// Takes in what the page has written to its console since this last looked.
    fn turn_inspect(&mut self) {
        if !self.inspect.open {
            return;
        }
        #[cfg(feature = "js")]
        {
            let view = &mut self.tabs[self.active].view;
            let number = view.number();
            // Another page has a console of its own.
            if number != self.console_seen.0 {
                self.console_seen = (number, 0);
                self.inspect.clear();
                self.inspect.picked = None;
                self.panel_html.clear();
                self.panel = None;
                self.dirty = true;
            }
            let mut fresh = Vec::new();
            if let Some(live) = view.live_page() {
                let (lines, all) = live.console_since(self.console_seen.1);
                self.console_seen.1 = all;
                fresh = lines;
            }
            for line in &fresh {
                self.inspect.log(line);
            }
            if fresh.is_empty() && self.panel.is_some() {
                return;
            }
        }
        self.build_console(true);
    }

    /// Does what was asked on the console.
    fn inspect_command(&mut self, target: &str) {
        let verb = target[inspect::COMMAND.len()..].split(['?', '#']).next();
        match verb.unwrap_or_default() {
            "run" => {
                let code = atlas::fields(target).remove("code").unwrap_or_default();
                if code.trim().is_empty() {
                    return;
                }
                self.inspect.asked(&code);
                #[cfg(feature = "js")]
                let outcome = match self.tabs[self.active].view.live_page() {
                    Some(live) => live.evaluate(&code),
                    None => Err("This page runs no scripts.".to_owned()),
                };
                #[cfg(not(feature = "js"))]
                let outcome = Err("This browser was built without scripts.".to_owned());
                // What it logged goes before what it came to.
                self.inspect.draft.clear();
                self.build_console(false);
                self.turn_inspect();
                self.inspect.answered(outcome);
                self.inspect.draft.clear();
                self.build_console(false);
                self.refresh_picked();
            }
            "pick" => {
                self.inspect.picking = !self.inspect.picking;
                self.build_console(true);
            }
            "clear" => {
                self.inspect.clear();
                self.inspect.picked = None;
                self.build_console(true);
            }
            "close" => self.toggle_inspect(),
            _ => {}
        }
        self.dirty = true;
    }

    /// Describes the picked element again, as it is now.
    fn refresh_picked(&mut self) {
        if self.inspect.picked.is_none() {
            return;
        }
        #[cfg(feature = "js")]
        if let Some(live) = self.tabs[self.active].view.live_page() {
            let described = live.evaluate(inspect::DESCRIBE).unwrap_or_default();
            self.inspect.picked = inspect::Picked::read(&described);
        }
        self.build_console(true);
    }

    /// Looks at the element at a point of the page, in the console.
    fn inspect_at(&mut self, (x, y): (f32, f32)) {
        if !self.inspect.open {
            self.toggle_inspect();
        }
        self.inspect.picking = false;
        self.inspect.picked = None;
        #[cfg(feature = "js")]
        {
            let view = &mut self.tabs[self.active].view;
            let scroll = view.scroll();
            let node = {
                let page = view.page();
                let mut at = page.hit_test_at(x, y, scroll);
                while let Some(node) = at
                    && page.document().element(node).is_none()
                {
                    at = page.document().node(node).parent;
                }
                at
            };
            match view.live_page() {
                Some(live) => {
                    live.inspect(node);
                    let described = live.evaluate(inspect::DESCRIBE).unwrap_or_default();
                    self.inspect.picked = inspect::Picked::read(&described);
                    if self.inspect.picked.is_none() {
                        self.inspect.say("Nothing could be picked there.");
                    }
                }
                None => self
                    .inspect
                    .say("This page runs no scripts, so it cannot be inspected."),
            }
        }
        #[cfg(not(feature = "js"))]
        {
            let _ = (x, y);
            self.inspect.say("This browser was built without scripts.");
        }
        self.build_console(true);
        self.dirty = true;
    }

    /// Does what was chosen on the menu of a right click at a point of the page.
    fn choose_menu(&mut self, choice: inspect::Choice, place: (f32, f32)) {
        match choice {
            inspect::Choice::Back => self.go_back(),
            inspect::Choice::Forward => self.go_forward(),
            inspect::Choice::Reload => self.reload(),
            inspect::Choice::Inspect => self.inspect_at(place),
            inspect::Choice::Console => {
                if !self.inspect.open {
                    self.toggle_inspect();
                }
            }
        }
    }

    /// Marks the element being looked at over the page.
    fn draw_picked(&mut self, width: usize) {
        const TINT: [u8; 3] = [80, 150, 240];
        let Some(picked) = self.inspect.picked.as_ref().filter(|_| self.inspect.open) else {
            return;
        };
        let (scale, viewport) = (self.scale as f32, self.viewport());
        let scroll = self.tab().view.scroll();
        let (left, top) = (toolbar::INSET as f32, self.top() as f32);
        let (right, bottom) = (left + viewport.width as f32, top + viewport.height as f32);
        let (x, y, wide, high) = picked.rect;
        let (x, y) = (left + x, top + y - scroll);
        let x0 = (x.max(left) * scale).floor() as usize;
        let x1 = ((x + wide).min(right) * scale).ceil() as usize;
        let y0 = (y.max(top) * scale).floor() as usize;
        let y1 = ((y + high).min(bottom) * scale).ceil() as usize;
        if x0 >= x1 || y0 >= y1 {
            return;
        }
        for row in y0..y1 {
            let Some(pixels) = self.frame.get_mut(row * width + x0..row * width + x1) else {
                return;
            };
            let edge = row == y0 || row + 1 == y1;
            let last = pixels.len().saturating_sub(1);
            for (column, pixel) in pixels.iter_mut().enumerate() {
                let [_, r, g, b] = pixel.to_be_bytes();
                let amount = if edge || column == 0 || column == last {
                    0.9
                } else {
                    0.3
                };
                *pixel = pack(mix([r, g, b], TINT, amount));
            }
        }
    }

    /// What pressing a link or a button on the panel comes to.
    fn panel_outcome(&mut self, outcome: Outcome) {
        let target = match outcome {
            Outcome::Handled => return,
            Outcome::Link(target) | Outcome::Window(target) => target,
            Outcome::Form(request) => request.url,
        };
        if target.starts_with(inspect::COMMAND) {
            self.inspect_command(&target);
        } else if target.starts_with(atlas::COMMAND) {
            self.atlas_command(&target);
        } else if target.starts_with("https://") || target.starts_with("http://") {
            // Links into Atlas open beside the page they were about.
            self.open_tab(&target, None);
        }
    }

    /// Does what was asked on the panel.
    fn atlas_command(&mut self, target: &str) {
        let verb = target[atlas::COMMAND.len()..].split(['?', '#']).next();
        let verb = verb.unwrap_or_default().to_owned();
        let fields = atlas::fields(target);
        let field = |name: &str| fields.get(name).cloned().unwrap_or_default();
        if let Some(panel) = &self.panel {
            self.atlas.drafts = panel.page().drafts().into_iter().collect();
        }
        let used = match verb.as_str() {
            "connect" => self.atlas.connect(&field("address")).then_some("address"),
            "sign-in" => {
                self.atlas.sign_in(&device_name());
                None
            }
            "cancel" => {
                self.atlas.cancel();
                None
            }
            "forget" => {
                self.atlas.forget_address();
                None
            }
            "sign-out" => {
                self.atlas.sign_out();
                None
            }
            "exclude" | "include" => {
                let url = self.shown(false).url;
                self.atlas.exclude(&url, verb == "exclude");
                None
            }
            "capture" => {
                let kind = field("kind");
                let sent = self.atlas.capture(&kind, &self.shown(true), &fields);
                sent.then_some("note")
            }
            "ask" => {
                let question = field("question");
                let web = fields.contains_key("web");
                let mut shown = self.shown(true);
                // A picture of the page as it is shown goes along only when asked for.
                if fields.contains_key("shot") {
                    let view = &self.tabs[self.active].view;
                    let picture = view.page().render_scaled(view.scroll(), 1);
                    shown.picture = picture.png().ok();
                }
                self.atlas.ask(&question, &shown, web);
                Some("question")
            }
            "stop" => {
                self.atlas.stop();
                None
            }
            "answer-now" => {
                self.atlas.answer_now();
                None
            }
            "act" | "dismiss" => {
                self.atlas.answer_staged(verb == "act");
                None
            }
            "drop-note" => {
                self.atlas
                    .drop_told(field("at").parse().unwrap_or(usize::MAX));
                None
            }
            "menu" => {
                self.atlas.toggle_menu();
                None
            }
            "new-chat" => {
                self.atlas.new_chat();
                None
            }
            _ => None,
        };
        if let Some(used) = used {
            self.atlas.drafts.remove(used);
        }
        self.panel_focused = false;
        self.build_panel(true, false);
        // After a question the next one can be typed at once.
        if verb == "ask" {
            self.focus_panel_field("question");
        }
    }

    /// Scrolls the panel.
    fn scroll_panel(&mut self, (x, y): (f32, f32), delta: f32) {
        let height = self.panel_viewport().height as f32;
        let Some(panel) = &mut self.panel else {
            return;
        };
        if panel.scroll_at(x, y, delta) {
            self.dirty = true;
            return;
        }
        let limit = (panel.page().content_height() - height).max(0.0);
        let target = (panel.scroll() + delta).clamp(0.0, limit).round();
        if target != panel.scroll() {
            panel.set_scroll(target);
            self.dirty = true;
        }
    }

    fn tab(&self) -> &Tab {
        &self.tabs[self.active]
    }

    fn tab_mut(&mut self) -> &mut Tab {
        &mut self.tabs[self.active]
    }

    /// Opens a new tab at the end of the strip, switches to it and loads `target`.
    fn open_tab(&mut self, target: &str, initiator: Option<&str>) {
        self.open_tab_for(target, initiator, None);
    }

    /// Opens a new tab on behalf of a page, which keeps hold of it.
    fn open_tab_for(&mut self, target: &str, initiator: Option<&str>, opener: Option<(u64, u32)>) {
        let viewport = self.viewport();
        self.tabs.push(Tab {
            view: View::still(Page::load("", viewport)),
            drawn: 0,
            address: String::new(),
            title: String::new(),
            history: History::default(),
            signal: Signal::Own,
            storage: Arc::default(),
            opener,
            pdf: None,
            icon: None,
            dark: self.dark,
            pending: None,
        });
        if let Some(left) = self.tabs.get_mut(self.active) {
            left.view.hush();
        }
        self.active = self.tabs.len() - 1;
        self.go(Request::get(target), true, initiator);
    }

    /// Closes a tab. Closing the last one leaves no tabs, which ends the session.
    fn close_tab(&mut self, index: usize) {
        if index >= self.tabs.len() {
            return;
        }
        self.tabs[index].view.hush();
        let closed = self.tabs.remove(index);
        if let Some(address) = closed
            .history
            .current()
            .filter(|url| bookmarks::can_keep(url))
        {
            self.closed.push(address.to_owned());
            let over = self.closed.len().saturating_sub(MOST_CLOSED);
            self.closed.drain(..over);
        }
        #[cfg(feature = "js")]
        if let Some((page, number)) = closed.opener
            && let Some(opener) = self.tab_of(page)
        {
            if let Some(live) = self.tabs[opener].view.live_page() {
                live.window_closed(number);
            }
            // Back to where it came from.
            if index == self.active {
                self.active = opener;
                self.switch_tab(opener);
                return;
            }
        }
        drop(closed);
        if index < self.active || self.active >= self.tabs.len() {
            self.active = self.active.saturating_sub(1);
        }
        if !self.tabs.is_empty() {
            self.switch_tab(self.active);
        }
    }

    fn switch_tab(&mut self, index: usize) {
        if index >= self.tabs.len() {
            return;
        }
        if let Some(left) = self
            .tabs
            .get_mut(self.active)
            .filter(|_| index != self.active)
        {
            left.view.hush();
        }
        self.active = index;
        self.editing_address = false;
        self.close_find();
        self.forget_pointer();
        // The browser's own pages are made for a theme, which may have changed since.
        self.retheme_page();
        // The window may have been resized while this tab was in the background.
        let viewport = self.viewport();
        self.tab_mut().view.resize(viewport);
        self.scroll_by(0.0);
        self.update_title();
        self.dirty = true;
    }

    fn update_title(&mut self) {
        let title = self.tab().title.clone();
        let separator = if title.is_empty() { "" } else { " · " };
        self.window
            .set_title(&format!("{title}{separator}Wavelength"));
    }

    /// Fetches and lays out `target`, returning the page and the address to show for it.
    fn load(
        &mut self,
        request: Request,
        record: bool,
        initiator: Option<&str>,
        arrived: Option<Arrived>,
        started: Instant,
    ) -> (View, String, Signal) {
        let target = &request.url.clone();
        let sends = request.method == "POST";
        let viewport = self.viewport();
        // Work out what to show first: the markup, the address it resolves links against,
        // and the address to display.
        let now = SystemTime::now();
        let mut visited = false;
        let mut lost = false;
        let mut worth = false;
        let mut pdf = None;
        let (html, base, shown) = match target.as_str() {
            START_URL => (
                pages::start(&self.visits, self.bookmarks.list(), now, self.dark),
                START_URL.to_owned(),
                String::new(),
            ),
            HISTORY_URL => (
                pages::history(
                    &self.visits,
                    (self.sites.len(), self.profile.site_count()),
                    now,
                    self.dark,
                ),
                HISTORY_URL.to_owned(),
                HISTORY_URL.to_owned(),
            ),
            BOOKMARKS_URL => {
                self.bookmarks.refresh();
                let place = self.bookmarks.place();
                (
                    pages::bookmarks(self.bookmarks.list(), place.as_deref(), self.dark),
                    BOOKMARKS_URL.to_owned(),
                    BOOKMARKS_URL.to_owned(),
                )
            }
            SETTINGS_URL => {
                self.settings.refresh();
                self.bookmarks.refresh();
                let usual = crate::disk::downloads().map(|folder| crate::disk::shown(&folder));
                let told = pages::Told {
                    bar: self.bookmarks.wants_bar(),
                    scripts: cfg!(feature = "js"),
                    downloads: usual.as_deref().unwrap_or_default(),
                    refused: self.refused.as_deref(),
                };
                (
                    pages::settings(&self.settings, told, self.dark),
                    SETTINGS_URL.to_owned(),
                    SETTINGS_URL.to_owned(),
                )
            }
            BLANK_URL => (String::new(), BLANK_URL.to_owned(), BLANK_URL.to_owned()),
            _ => match self.fetched(arrived, request, initiator) {
                Ok(response) if self.should_save(&response) => {
                    self.downloaded = true;
                    let name = response.disposition.as_deref().and_then(net::file_name);
                    let name = name.unwrap_or_else(|| pages::file_name(&response.url));
                    self.keep_file(&name, &response.body);
                    (String::new(), BLANK_URL.to_owned(), String::new())
                }
                Ok(response) => match response.document() {
                    Some(html) => {
                        visited = true;
                        worth = response.status < 400 && !sends;
                        (html, response.url.clone(), response.url)
                    }
                    None => {
                        let (kind, size) = (&response.content_type, response.body.len());
                        let opened = match net::is_pdf(&response.body) {
                            true => Pdf::open(response.body),
                            false => Err(Why::NoDrawer),
                        };
                        match opened {
                            Ok(mut opened) => {
                                worth = response.status < 400 && !sends;
                                let name = pages::file_name(&response.url);
                                let html = opened.html(viewport.width, &name, self.dark);
                                pdf = Some(opened);
                                (html, response.url.clone(), response.url)
                            }
                            Err(why) => {
                                let why = Some(why);
                                let html = pages::file(&response.url, kind, size, why, self.dark);
                                (html, pages::FILE.to_owned(), response.url)
                            }
                        }
                    }
                },
                Err(error) => {
                    lost = true;
                    let html = pages::lost(target, &error.to_string(), self.dark);
                    (html, target.clone(), target.clone())
                }
            },
        };

        let profile = Arc::clone(&self.profile);
        Page::fetch_resources(&html, &base, viewport, &mut self.cache, Some(&profile));
        let storage = Arc::clone(&self.tab().storage);
        let mut open = || {
            let cache = &self.cache;
            let mut loader = |resource: &str| cache.get(resource).cloned().flatten();
            let mut page = Page::open(&html, &base, viewport, &mut loader);
            page.fetch_fonts(&mut self.cache, Some(&profile));
            page.fetch_pictures(&mut self.cache, Some(&profile));
            page.show_caret();
            page
        };
        let page = open();
        let title = page.title().unwrap_or_default();
        let view = if visited && !self.settings.no_scripts {
            // Without working scripts, the page itself is still worth showing.
            let opened = self.tabs[self.active].opener.is_some();
            let start = View::live(page, &profile, &storage, opened);
            start.unwrap_or_else(|_| View::still(open()))
        } else {
            View::still(page)
        };
        let signal = match (visited || pdf.is_some(), lost) {
            (true, _) => Signal::Took(started.elapsed()),
            (false, true) => Signal::Lost,
            (false, false) => Signal::Own,
        };
        if let Signal::Took(took) = signal {
            self.bookmarks.note(&shown, took);
            if worth && record && !self.settings.no_history {
                self.sites.visit(&shown, &title, took, now);
            }
            self.visits.push(Visit {
                url: shown.clone(),
                title,
                took,
                at: now,
            });
        }
        self.opened_pdf = pdf;
        (view, shown, signal)
    }

    /// The document that arrived in the background, with what it refers to kept for opening
    /// it, or the document fetched now.
    fn fetched(
        &mut self,
        arrived: Option<Arrived>,
        request: Request,
        initiator: Option<&str>,
    ) -> crate::error::Result<net::Response> {
        match arrived {
            Some(arrived) => {
                self.cache.extend(arrived.resources);
                arrived.response
            }
            None => net::load(request, Some(&self.profile), initiator),
        }
    }

    /// Loads `target` in the current tab. `record` adds it to the tab's back and forward list.
    fn navigate(&mut self, target: &str, record: bool) {
        self.go(Request::get(target), record, None);
    }

    /// Loads what the page being shown asked for.
    fn follow(&mut self, request: Request) {
        if self.is_command(&request.url) {
            return;
        }
        let from = self.web_address();
        // Pages from the web have no business with files on this computer.
        if from.is_none() || !request.url.starts_with("file:") {
            self.go(request, true, from.as_deref());
        }
    }

    /// Does what an address on the bookmarks page stands for. Returns whether it was one, which
    /// no other page can use.
    fn change_bookmarks(&mut self, address: &str) -> bool {
        let Some(rest) = address.strip_prefix(pages::ACTION) else {
            return false;
        };
        let own =
            self.tab().signal == Signal::Own && self.tab().view.page().url() == Some(BOOKMARKS_URL);
        if !own {
            return true;
        }
        let (action, query) = rest.split_once('?').unwrap_or((rest, ""));
        let field = |name: &str| {
            query
                .split('&')
                .filter_map(|pair| pair.split_once('='))
                .find(|(key, _)| *key == name)
                .map(|(_, value)| url::percent_decode(&value.replace('+', " ")))
                .unwrap_or_default()
        };
        let page = field("u");
        match action {
            "remove" => self.bookmarks.remove(&page),
            "up" => self.bookmarks.shift(&page, false),
            "down" => self.bookmarks.shift(&page, true),
            "rename" => self.bookmarks.rename(&page, &field("t")),
            _ => {}
        }
        let scroll = self.tab().view.scroll();
        self.bar_changed();
        self.navigate(BOOKMARKS_URL, false);
        self.tab_mut().view.set_scroll(scroll);
        true
    }

    /// Changes a setting, if that is what an address stands for. No page but the settings can
    /// use it.
    fn change_settings(&mut self, address: &str) -> bool {
        // From the browser's own pages, the settings open as they do from the menu.
        if address == SETTINGS_URL && self.tab().signal == Signal::Own {
            self.open_settings();
            return true;
        }
        let rest = address.strip_prefix(pages::SET);
        let Some(query) = rest.and_then(|rest| rest.strip_prefix('?')) else {
            return rest == Some("");
        };
        let own =
            self.tab().signal == Signal::Own && self.tab().view.page().url() == Some(SETTINGS_URL);
        if !own {
            return true;
        }
        self.refused = None;
        for (name, value) in query.split('&').filter_map(|pair| pair.split_once('=')) {
            let value = url::percent_decode(&value.replace('+', " "));
            match name {
                "bar" => self.show_bar(value == "on"),
                _ => self.set(name, &value),
            }
        }
        self.theme_changed();
        self.show_settings_again();
        self.refused = None;
        true
    }

    /// Changes a setting, and notes why if it cannot be.
    fn set(&mut self, name: &str, value: &str) {
        if let Change::Refused(why) = self.settings.set(name, value) {
            self.refused = Some(why);
        }
    }

    /// Shows the bookmarks bar when there is something on it, or never.
    fn show_bar(&mut self, shown: bool) {
        self.bookmarks.refresh();
        if self.bookmarks.wants_bar() != shown {
            self.bookmarks.toggle_bar();
        }
        self.bar_changed();
    }

    /// Makes the window light or dark, as was chosen.
    fn theme_changed(&mut self) {
        let dark = is_dark(self.settings.theme);
        if dark == self.dark {
            return;
        }
        self.dark = dark;
        self.toolbar = Toolbar::new(dark);
        self.list = List::new(dark);
        self.prompt = Prompt::new(dark);
        self.find_bar = find::FindBar::new(dark);
        self.menu = inspect::Menu::new(dark);
        self.icons = crate::favicon::Icons::new(dark);
        for tab in &mut self.tabs {
            tab.icon = None;
        }
        self.panel_picture = None;
        self.build_panel(true, true);
        self.retheme_page();
        self.dirty = true;
    }

    /// Loads the page being shown again if it is one of the browser's own, made for a theme
    /// the window no longer has.
    fn retheme_page(&mut self) {
        let tab = self.tab();
        let stale = tab.signal == Signal::Own && tab.dark != self.dark;
        let own = tab.view.page().url().map(str::to_owned).filter(|_| stale);
        let own = own.filter(|url| url.starts_with("wavelength://") && url != pages::FILE);
        if let Some(url) = own {
            let scroll = self.tab().view.scroll();
            self.navigate(&url, false);
            self.tab_mut().view.set_scroll(scroll);
        }
    }

    /// Draws the page of settings again, if that is the page being shown.
    fn show_settings_again(&mut self) {
        let tab = self.tab();
        if tab.signal == Signal::Own && tab.view.page().url() == Some(SETTINGS_URL) {
            let scroll = tab.view.scroll();
            self.navigate(SETTINGS_URL, false);
            self.tab_mut().view.set_scroll(scroll);
        }
    }

    /// What the window of settings shows.
    fn shown_settings(&self) -> Chosen {
        Chosen::of(&self.settings, self.bookmarks.wants_bar())
    }

    /// Does what people did in the window of settings.
    fn turn_preferences(&mut self) {
        let settings = &self.settings;
        let bar = self.bookmarks.wants_bar();
        let asked = self.preferences.turn(|| Chosen::of(settings, bar));
        if asked.is_empty() {
            return;
        }
        for asked in asked {
            match asked {
                Asked::Set(name, value) => self.set(name, &value),
                Asked::Bar(shown) => self.show_bar(shown),
                Asked::Forget => {
                    self.sites.forget_all();
                    self.sites.know(self.bookmarks.list());
                    self.visits.clear();
                }
                Asked::SignOut => {
                    self.profile.clear();
                    self.keeper.save();
                }
            }
        }
        self.refused = None;
        self.theme_changed();
        self.show_settings_again();
    }

    /// Shows the settings: in a window of their own where the system has such, or else in the tab
    /// that has them, in place of a start page, or in a new tab.
    fn open_settings(&mut self) {
        if self.preferences.show(&self.shown_settings()) {
            return;
        }
        let shows =
            |tab: &Tab, url: &str| tab.signal == Signal::Own && tab.view.page().url() == Some(url);
        if let Some(index) = self.tabs.iter().position(|tab| shows(tab, SETTINGS_URL)) {
            self.switch_tab(index);
            self.navigate(SETTINGS_URL, false);
        } else if shows(self.tab(), START_URL) {
            self.navigate(SETTINGS_URL, true);
        } else {
            self.open_tab(SETTINGS_URL, None);
        }
    }

    /// The address new tabs open on.
    fn home(&self) -> String {
        match self.settings.home.as_str() {
            "" => START_URL.to_owned(),
            home => home.to_owned(),
        }
    }

    /// Opens a new tab, ready for an address to be typed.
    fn new_tab(&mut self) {
        self.open_tab(&self.home(), None);
        self.focus_address();
    }

    /// Does what an address on one of the browser's own pages stands for, if it is such a one.
    fn is_command(&mut self, address: &str) -> bool {
        self.change_bookmarks(address)
            || self.change_settings(address)
            || self.forget_all(address)
            || self.open_file(address)
            || self.go_to_page(address)
    }

    /// Hands the file that cannot be shown to the system, if that is what an address stands for.
    /// No page but the one in its place can use it, and files are never run.
    fn open_file(&mut self, address: &str) -> bool {
        if address != pages::OPEN && address != pages::REVEAL {
            return false;
        }
        let tab = self.tab();
        let own = tab.signal == Signal::Own && tab.view.page().url() == Some(pages::FILE);
        let file = tab.history.current().filter(|_| own);
        if let Some(path) = file.and_then(|file| file.strip_prefix("file://")) {
            let opens = address == pages::OPEN && pages::is_pdf(path, "");
            let path = url::percent_decode(path.split(['?', '#']).next().unwrap_or_default());
            if cfg!(target_os = "macos") && path.starts_with('/') {
                let how: &[&str] = if opens { &["-a", "Preview"] } else { &["-R"] };
                let _ = std::process::Command::new("open")
                    .args(how)
                    .arg(path)
                    .spawn();
            }
        }
        true
    }

    /// Forgets all pages that were visited, or what is kept for sites, if that is what an address
    /// stands for. No page but
    /// the history can use it.
    fn forget_all(&mut self, address: &str) -> bool {
        if address != pages::FORGET && address != pages::SIGN_OUT {
            return false;
        }
        let own =
            self.tab().signal == Signal::Own && self.tab().view.page().url() == Some(HISTORY_URL);
        if own && address == pages::SIGN_OUT {
            self.profile.clear();
            self.keeper.save();
            self.navigate(HISTORY_URL, false);
        } else if own {
            self.sites.forget_all();
            self.sites.know(self.bookmarks.list());
            self.visits.clear();
            self.navigate(HISTORY_URL, false);
        }
        true
    }

    /// Makes room for the bookmarks bar, or gives it back to the page.
    fn bar_changed(&mut self) {
        let viewport = self.viewport();
        self.tab_mut().view.resize(viewport);
        self.scroll_by(0.0);
        self.forget_pointer();
        self.dirty = true;
    }

    /// Keeps the page being shown, or no longer keeps it.
    fn toggle_bookmark(&mut self) {
        let tab = self.tab();
        let address = tab.view.page().url().unwrap_or_default().to_owned();
        let took = match tab.signal {
            Signal::Took(took) => Some(took),
            _ => None,
        };
        let title = tab.title.clone();
        if bookmarks::can_keep(&address) && tab.signal != Signal::Lost {
            if self.bookmarks.toggle(&address, &title, took) {
                self.sites.know(self.bookmarks.list());
            }
            self.bar_changed();
        }
    }

    /// The address of the page being shown, if it came from the web.
    fn web_address(&self) -> Option<String> {
        let page = self.tab().view.page();
        let address = page.url().filter(|url| url.starts_with("http"));
        address.map(str::to_owned)
    }

    /// Loads a page in the current tab, on behalf of the one at `initiator` if there is one.
    fn go(&mut self, request: Request, record: bool, initiator: Option<&str>) {
        let started = Instant::now();
        let tab = self.tab_mut();
        let before = (tab.address.clone(), tab.signal);
        tab.view.hush();
        tab.address = if request.url == START_URL {
            String::new()
        } else {
            request.url.clone()
        };
        tab.signal = Signal::Loading;
        self.editing_address = false;
        // What comes over the network is waited for in the background, with the window still
        // going and the wave moving in the address bar.
        let web = request.url.starts_with("https://") || request.url.starts_with("http://");
        if web && self.loads_behind {
            let (sender, arrived) = mpsc::channel();
            let (profile, viewport) = (Arc::clone(&self.profile), self.viewport());
            let (asked, from) = (request.clone(), initiator.map(str::to_owned));
            std::thread::spawn(move || {
                let response = net::load(asked, Some(&profile), from.as_deref());
                let mut resources = HashMap::new();
                if let Ok(response) = &response
                    && let Some(html) = response.document()
                {
                    let profile = Some(&*profile);
                    Page::fetch_resources(&html, &response.url, viewport, &mut resources, profile);
                }
                let _ = sender.send(Arrived {
                    response,
                    resources,
                });
            });
            self.tab_mut().pending = Some(Pending {
                request,
                record,
                initiator: initiator.map(str::to_owned),
                started,
                before,
                arrived,
            });
            self.dirty = true;
            return;
        }
        self.tab_mut().pending = None;
        // Loading holds the window up, so it says so first.
        if self.redraw().is_ok() {
            let _ = self.present();
        }
        self.arrive(request, record, initiator, None, (started, before));
    }

    /// Opens the pages that have arrived in the background, in whichever tab asked for them.
    fn turn_pending(&mut self) {
        let active = self.active;
        for index in 0..self.tabs.len() {
            let Some(pending) = &self.tabs[index].pending else {
                continue;
            };
            let Ok(arrived) = pending.arrived.try_recv() else {
                continue;
            };
            let Some(pending) = self.tabs[index].pending.take() else {
                continue;
            };
            self.active = index;
            let (request, record, initiator) = (pending.request, pending.record, pending.initiator);
            let times = (pending.started, pending.before);
            self.arrive(request, record, initiator.as_deref(), Some(arrived), times);
            self.active = active;
            // A tab in the background named the window after itself while it was opened.
            if index != active {
                self.update_title();
            }
        }
    }

    /// Shows a page that has been fetched, or fetches it now if it has not been.
    fn arrive(
        &mut self,
        request: Request,
        record: bool,
        initiator: Option<&str>,
        arrived: Option<Arrived>,
        (started, before): (Instant, (String, Signal)),
    ) {
        let sends = request.method == "POST";
        let target = request.url.clone();
        self.downloaded = false;
        let (view, shown_url, signal) = self.load(request, record, initiator, arrived, started);
        let pdf = self.opened_pdf.take();
        // What was saved leaves the page as it was.
        if std::mem::take(&mut self.downloaded) {
            let tab = self.tab_mut();
            (tab.address, tab.signal) = before;
            self.dirty = true;
            return;
        }
        let dark = self.dark;
        let tab = self.tab_mut();
        if record {
            // Going back to what a form led to only asks for it: nothing is sent twice.
            tab.history.visit(if sends { &shown_url } else { &target });
        }
        tab.title = view.page().title().unwrap_or_else(|| shown_url.clone());
        tab.view = view;
        tab.dark = dark;
        tab.pdf = pdf;
        tab.signal = signal;
        tab.address = shown_url;
        self.sheet_key = None;
        self.hints = None;
        self.forget_pointer();
        self.update_title();
        self.dirty = true;
    }

    /// Runs what the scripts of every open page have waiting, and shows what they changed.
    fn run_scripts(&mut self) {
        // Only the page people look at may ask them anything.
        #[cfg(feature = "js")]
        if let Some(dialogs) = &self.dialogs {
            dialogs.show(self.tabs[self.active].view.number());
        }
        for tab in &mut self.tabs {
            tab.view.turn();
        }
        let (editing, viewport) = (self.editing_address, self.viewport());
        let now = self.opened.elapsed().as_secs_f64() * 1000.0;
        self.moving = self.tab_mut().view.animate(now);
        if self.moving {
            self.dirty = true;
        }
        // What moves on the panel, as the sign that an answer is being written does.
        if let Some(panel) = &mut self.panel
            && panel.animate(now)
        {
            self.dirty = true;
        }
        let tab = self.tab_mut();
        let (revision, title, address) = {
            let page = tab.view.page();
            let address = page.url().filter(|url| url.starts_with("http"));
            (page.revision(), page.title(), address.map(str::to_owned))
        };
        if revision != tab.drawn {
            tab.drawn = revision;
            let room = tab.view.page().content_height() - viewport.height as f32;
            tab.view.set_scroll(tab.view.scroll().min(room.max(0.0)));
            self.dirty = true;
        }
        let tab = self.tab_mut();
        if let Some(address) = address
            && !editing
            && tab.address != address
        {
            tab.address = address;
            self.dirty = true;
        }
        let tab = self.tab_mut();
        if let Some(title) = title
            && tab.title != title
        {
            tab.title = title;
            self.update_title();
            self.dirty = true;
        }
        if let Some(target) = self.tab_mut().view.take_navigation() {
            self.follow(target);
        }
        self.turn_pdf();
        #[cfg(feature = "js")]
        self.run_errands();
    }

    /// Brings a PDF that is shown up to date.
    fn turn_pdf(&mut self) {
        let (viewport, scale, dark) = (self.viewport(), self.scale, self.dark);
        let tab = &mut self.tabs[self.active];
        let Some(pdf) = &mut tab.pdf else {
            return;
        };
        if pdf.is_outdated(viewport.width) {
            let (scroll, before) = (tab.view.scroll(), tab.view.page().content_height());
            let address = tab.view.page().url().unwrap_or_default().to_owned();
            let html = pdf.html(viewport.width, &pages::file_name(&address), dark);
            tab.view = View::still(Page::open(&html, &address, viewport, &mut |_| None));
            let after = tab.view.page().content_height();
            tab.view
                .set_scroll((scroll * after / before.max(1.0)).round());
            self.dirty = true;
        }
        let scroll = tab.view.scroll();
        if let Some(page) = tab.view.still_page() {
            self.dirty |= pdf.turn(page, scroll, viewport, scale);
        }
    }

    /// Goes to a page of the PDF that is shown, if that is where an address leads.
    fn go_to_page(&mut self, address: &str) -> bool {
        let tab = self.tab();
        let Some((document, page)) = address.split_once("#page=") else {
            return false;
        };
        let here = tab
            .view
            .page()
            .url()
            .is_some_and(|url| url.split('#').next() == Some(document));
        let top = tab.pdf.as_ref().filter(|_| here).and_then(|pdf| {
            let page: usize = page.parse().ok()?;
            pdf.top_of(page.checked_sub(1)?)
        });
        if let Some(top) = top {
            let by = top - tab.view.scroll();
            self.scroll_by(by);
        }
        top.is_some()
    }

    /// The tab that shows a page.
    #[cfg(feature = "js")]
    fn tab_of(&self, page: u64) -> Option<usize> {
        self.tabs
            .iter()
            .position(|tab| tab.view.number() == Some(page))
    }

    /// Does what the pages want of the browser.
    #[cfg(feature = "js")]
    fn run_errands(&mut self) {
        let mut errands = Vec::new();
        // Windows of one origin that opened each other may reach into each other.
        let pairs: Vec<(u64, u32, Option<u64>)> = self
            .tabs
            .iter()
            .filter_map(|tab| {
                let (opener, number) = tab.opener?;
                Some((opener, number, tab.view.number()))
            })
            .collect();
        for (opener, number, page) in pairs {
            if let Some(index) = self.tab_of(opener)
                && let Some(live) = self.tabs[index].view.live_page()
            {
                live.know_window(Some(number), page);
            }
            if let Some(index) = page.and_then(|page| self.tab_of(page))
                && let Some(live) = self.tabs[index].view.live_page()
            {
                live.know_window(None, Some(opener));
            }
        }
        for tab in &mut self.tabs {
            if let Some(page) = tab.view.number() {
                let wanted = tab.view.take_errands().into_iter();
                errands.extend(wanted.map(|errand| (page, errand)));
            }
        }
        for (page, errand) in errands {
            // One errand can close the page of the next.
            if let Some(index) = self.tab_of(page) {
                self.run_errand(page, index, errand);
            }
        }
    }

    #[cfg(feature = "js")]
    fn run_errand(&mut self, page: u64, index: usize, errand: Errand) {
        let opened = |browser: &Self, number: u32| {
            let mut tabs = browser.tabs.iter();
            tabs.position(|tab| tab.opener == Some((page, number)))
        };
        let address = self.tabs[index].view.page().url().map(str::to_owned);
        match errand {
            Errand::Open(number, target) => {
                let opener = number.map(|number| (page, number));
                self.open_tab_for(&target, address.as_deref(), opener);
            }
            Errand::Go(number, target) => {
                if let Some(tab) = opened(self, number) {
                    self.switch_tab(tab);
                    self.go(Request::get(&target), true, address.as_deref());
                }
            }
            Errand::Focus(number) => {
                if let Some(tab) = opened(self, number) {
                    self.switch_tab(tab);
                }
            }
            Errand::Close(Some(number)) => {
                if let Some(tab) = opened(self, number) {
                    self.close_tab(tab);
                }
            }
            Errand::Close(None) => {
                if self.tabs[index].opener.is_some() {
                    self.close_tab(index);
                }
            }
            Errand::Say(Some(number), saying) => {
                let tab = opened(self, number);
                if let Some(live) = tab.and_then(|tab| self.tabs[tab].view.live_page()) {
                    live.told(None, &saying);
                }
            }
            Errand::Say(None, saying) => {
                if let Some((opener, number)) = self.tabs[index].opener
                    && let Some(tab) = self.tab_of(opener)
                    && let Some(live) = self.tabs[tab].view.live_page()
                {
                    live.told(Some(number), &saying);
                }
            }
            // Only the page someone is looking at.
            Errand::Copy(text) if index == self.active => clipboard::write(&text),
            Errand::Paste(number) if index == self.active => {
                let site = address.as_deref().and_then(crate::policy::origin);
                let allowed = site.as_deref().map(|site| self.profile.may_paste(site));
                match (site, allowed) {
                    (Some(site), Some(None)) => self.asking_paste = Some((page, number, site)),
                    (_, allowed) => self.paste_for(page, number, allowed == Some(Some(true))),
                }
            }
            Errand::Save(name, saving) if index == self.active => self.save(&name, saving, address),
            Errand::Copy(_) | Errand::Save(..) => {}
            Errand::Paste(number) => self.paste_for(page, number, false),
        }
    }

    /// Whether what arrived is to be saved in the downloads rather than shown.
    fn should_save(&self, response: &net::Response) -> bool {
        let from_web = response.url.starts_with("http");
        let shown = response.document().is_some() || net::is_pdf(&response.body);
        from_web && (net::is_attachment(response.disposition.as_deref()) || !shown)
    }

    /// Saves what a page asks to, in the downloads.
    #[cfg(feature = "js")]
    fn save(&mut self, name: &str, saving: crate::script::Saving, page: Option<String>) {
        let (name, bytes) = match saving {
            crate::script::Saving::Bytes(bytes) => (name.to_owned(), bytes),
            crate::script::Saving::Address(address) => {
                let request = Request::get(&address);
                let Ok(response) = net::load(request, Some(&self.profile), page.as_deref()) else {
                    return;
                };
                let named = response.disposition.as_deref().and_then(net::file_name);
                let name = Some(name.to_owned()).filter(|name| !name.is_empty());
                let name = name
                    .or(named)
                    .unwrap_or_else(|| pages::file_name(&response.url));
                (name, response.body)
            }
        };
        self.keep_file(&name, &bytes);
    }

    /// Writes a file in the downloads, and says so.
    fn keep_file(&mut self, name: &str, bytes: &[u8]) {
        let chosen = self.settings.downloads_folder();
        let saved = match chosen {
            Some(folder) => crate::disk::download_in(&folder, name, bytes),
            None => crate::disk::download(name, bytes),
        };
        if let Some(path) = saved {
            let shown = path
                .file_name()
                .map(|name| name.to_string_lossy().into_owned());
            self.saved = Some((shown.unwrap_or_default(), path, Instant::now()));
            self.dirty = true;
        }
    }

    /// Gives a page the text on the clipboard, or refuses it.
    #[cfg(feature = "js")]
    fn paste_for(&mut self, page: u64, number: u32, allowed: bool) {
        let text = allowed.then(|| clipboard::read().unwrap_or_default());
        let tab = self.tab_of(page);
        if let Some(live) = tab.and_then(|tab| self.tabs[tab].view.live_page()) {
            live.pasted(number, text);
        }
    }

    /// The site that waits for someone to say whether it may read the clipboard, if it is shown.
    #[cfg(feature = "js")]
    fn asks_to_paste(&self) -> Option<String> {
        let (page, _, site) = self.asking_paste.as_ref()?;
        (self.tab().view.number() == Some(*page)).then(|| site.clone())
    }

    #[cfg(not(feature = "js"))]
    fn asks_to_paste(&self) -> Option<String> {
        None
    }

    /// Takes what someone decided about a page reading the clipboard.
    fn let_paste(&mut self, allowed: bool) {
        if let Some((page, number, site)) = self.asking_paste.take() {
            self.profile.let_paste(&site, allowed);
            #[cfg(feature = "js")]
            self.paste_for(page, number, allowed);
            #[cfg(not(feature = "js"))]
            let _ = (page, number);
        }
    }

    fn go_back(&mut self) {
        if self.tab_mut().view.travel(-1) {
            return;
        }
        if let Some(previous) = self.tab_mut().history.back().map(str::to_owned) {
            self.navigate(&previous, false);
        }
    }

    fn go_forward(&mut self) {
        if self.tab_mut().view.travel(1) {
            return;
        }
        if let Some(next) = self.tab_mut().history.forward().map(str::to_owned) {
            self.navigate(&next, false);
        }
    }

    fn reload(&mut self) {
        if let Some(current) = self.tab().history.current().map(str::to_owned) {
            self.cache.clear();
            self.navigate(&current, false);
        }
    }

    fn handle_resize(&mut self) {
        let size = self.window.get_size();
        if size != self.size && size.0 > 0 && size.1 > 0 {
            self.size = size;
            let viewport = self.viewport();
            self.tab_mut().view.resize(viewport);
            self.scroll_by(0.0);
            let beside = self.panel_viewport();
            if let Some(panel) = &mut self.panel {
                panel.resize(beside);
            }
            self.dirty = true;
        }
    }

    fn scroll_by(&mut self, delta: f32) {
        let view_height = self.viewport().height as f32;
        let tab = self.tab_mut();
        let limit = (tab.view.page().content_height() - view_height).max(0.0);
        let target = (tab.view.scroll() + delta).clamp(0.0, limit).round();
        if target != tab.view.scroll() {
            tab.view.set_scroll(target);
            self.scrolled = Some(Instant::now());
            self.dirty = true;
        }
    }

    /// Applies an edit to whichever text has keyboard focus.
    fn edit_text(&mut self, edit: &Edit) {
        self.dirty = true;
        if !self.editing_address {
            self.focus_view().edit(edit);
            return;
        }
        match (self.offer.ending.is_some(), edit) {
            // What was not typed is taken away first.
            (true, Edit::Delete(..)) => {
                self.look_up(false);
                return;
            }
            (true, Edit::Move(_, true, _)) => {
                self.take_ending(false);
                return;
            }
            (true, Edit::SelectAll) => self.take_ending(false),
            (true, Edit::Move(..) | Edit::MoveLine(..)) => self.offer.ending = None,
            _ => {}
        }
        let selection = self.address_selection;
        let before = self.tab().address.clone();
        let mut history = std::mem::take(&mut self.address_history);
        self.address_selection =
            history.apply(&mut self.tab_mut().address, selection, edit, |_, _| None);
        self.address_history = history;
        let address = &self.tab().address;
        if *address != before {
            // Pasted addresses are meant as they are.
            let typed = matches!(edit, Edit::Insert(text) if text.chars().count() == 1);
            let at_end = self.address_selection == Selection::at(address.len());
            self.look_up(typed && at_end);
        }
    }

    /// Looks for pages that may be meant by the address as it is now. `complete` also offers the
    /// rest of it.
    fn look_up(&mut self, complete: bool) {
        const MOST: usize = 6;
        const TURNS: usize = 4;
        let typed = self.tab().address.clone();
        self.atlas.search(&typed);
        let ending = self.sites.ending(&typed).filter(|_| complete);
        let ending = ending.filter(|ending| !ending.rest.is_empty());
        // The ways on are those from where the address is about to be.
        let ahead = match &ending {
            Some(ending) if !ending.rest.contains('/') => format!("{typed}{}", ending.rest),
            _ => typed.clone(),
        };
        let now = SystemTime::now();
        let (rows, slipped) = self.sites.suggest(&typed, MOST);
        self.offer = Offer {
            open: true,
            rows: rows.into_iter().map(|site| Row::new(site, now)).collect(),
            slipped,
            turns: self.sites.turns(&ahead, TURNS),
            ending,
            picked: None,
            walking: false,
            typed,
        };
        self.add_found();
        self.dirty = true;
    }

    /// Takes the rest of the address that is offered, or its next part.
    fn take_ending(&mut self, part: bool) {
        let Some(ending) = self.offer.ending.take() else {
            return;
        };
        let end = match ending.rest.find('/') {
            Some(slash) if part => slash + 1,
            _ => ending.rest.len(),
        };
        let mut rest = ending.rest[..end].to_owned();
        // A host is followed by the pages on it.
        if part && !pages::shown(&self.tab().address).contains('/') && !rest.contains('/') {
            rest.push('/');
        }
        self.edit_text(&Edit::Insert(rest));
        self.look_up(part);
        self.offer.walking = part;
    }

    /// Goes on with one of the ways the address can.
    fn take_turn(&mut self, index: usize) {
        let Some(turn) = self.offer.turns.get(index) else {
            return;
        };
        let typed = turn.typed.clone();
        self.address_selection = Selection::at(typed.len());
        self.tab_mut().address = typed;
        self.look_up(true);
        self.offer.walking = true;
    }

    /// Moves through the list, with the address bar showing the page that is moved to.
    fn pick(&mut self, down: bool) {
        if !self.offer.open {
            // All of an address is selected until it is changed: then any page may be meant.
            let address = self.tab().address.clone();
            let untouched = self.address_selection == Selection::all(&address);
            if untouched {
                self.tab_mut().address = String::new();
            }
            self.look_up(false);
            if untouched {
                self.offer.typed.clone_from(&address);
                self.tab_mut().address = address;
            }
            return;
        }
        let count = self.offer.rows.len();
        self.offer.picked = match (self.offer.picked, down) {
            (None, true) => Some(0),
            (None, false) => count.checked_sub(1),
            (Some(at), true) => Some(at + 1),
            (Some(at), false) => at.checked_sub(1),
        }
        .filter(|&at| at < count);
        self.offer.ending = None;
        let shown = match self.offer.picked {
            Some(at) => pages::shown(&self.offer.rows[at].url).to_owned(),
            None => self.offer.typed.clone(),
        };
        self.address_selection = Selection::at(shown.len());
        self.tab_mut().address = shown;
        self.dirty = true;
    }

    /// Closes the list, and shows what was typed again.
    fn close_list(&mut self) {
        let typed = std::mem::take(&mut self.offer.typed);
        if self.offer.picked.is_some() {
            self.address_selection = Selection::at(typed.len());
            self.tab_mut().address = typed;
        }
        self.offer = Offer::default();
        self.dirty = true;
    }

    /// Forgets a page of the list.
    fn forget(&mut self, index: usize) {
        let Some(row) = self.offer.rows.get(index) else {
            return;
        };
        let url = row.url.clone();
        self.sites.forget(&url);
        self.visits.retain(|visit| visit.url != url);
        let typed = self.offer.typed.clone();
        self.address_selection = Selection::at(typed.len());
        self.tab_mut().address = typed;
        self.look_up(false);
    }

    /// Loads a page that an address was typed for.
    fn go_typed(&mut self, target: &str) {
        self.navigate(target, true);
        let tab = self.tab();
        if matches!(tab.signal, Signal::Took(_)) && !self.settings.no_history {
            let url = tab.view.page().url().unwrap_or_default().to_owned();
            self.sites.was_typed(&url, SystemTime::now());
        }
    }

    /// The list as it is to be shown, if it is.
    fn offered(&self) -> Option<suggest::State> {
        let offer = &self.offer;
        let any = !offer.rows.is_empty() || !offer.turns.is_empty();
        (self.editing_address && offer.open && any).then(|| suggest::State {
            width: self.list_place().1,
            typed: offer.typed.clone(),
            rows: offer.rows.clone(),
            slipped: offer.slipped,
            turns: offer.turns.clone(),
            picked: offer.picked,
            over: self.list_hover,
        })
    }

    /// Where the list is in the window, and its width.
    fn list_place(&self) -> ((f32, f32), u32) {
        const LEAST: f32 = 440.0;
        let room = (self.size.0 as f32 - 2.0 * toolbar::INSET as f32).max(1.0);
        let (left, width) = self.toolbar.address_place().unwrap_or_default();
        let width = width.max(LEAST).min(room).round();
        let left = left.min(self.size.0 as f32 - toolbar::INSET as f32 - width);
        let left = left.max(toolbar::INSET as f32).round();
        ((left, toolbar::HEIGHT as f32 - 3.0), width as u32)
    }

    /// Where a point of the window is on the list, if it is there.
    fn on_list(&self, (x, y): (f32, f32)) -> Option<(f32, f32)> {
        let (width, height) = self.list.size()?;
        let (left, top) = self.list_place().0;
        let (x, y) = (x - left, y - top);
        let inside = (0.0..width as f32).contains(&x) && (0.0..height as f32).contains(&y);
        inside.then_some((x, y))
    }

    /// Something on the list was pressed.
    fn choose(&mut self, choice: Choice) {
        match choice {
            Choice::Open(index) => {
                let Some(row) = self.offer.rows.get(index) else {
                    return;
                };
                let url = row.url.clone();
                match held::modifiers(&self.window).3 {
                    true => self.open_tab(&url, None),
                    false => self.go_typed(&url),
                }
            }
            Choice::Forget(index) => self.forget(index),
            Choice::Turn(index) => self.take_turn(index),
        }
    }

    /// What is selected of the address being edited.
    fn selected_address(&self) -> Option<String> {
        let address = &self.tab().address;
        let (start, end) = self.address_selection.within(address).range();
        (start < end).then(|| address[start..end].to_owned())
    }

    fn paste(&mut self) {
        let Some(text) = clipboard::read() else {
            return;
        };
        let many = !self.editing_address && self.focus_ref().is_multiline();
        let text = text.replace("\r\n", "\n");
        if !self.editing_address && !self.focus_view().pasting(&text) {
            return;
        }
        let text = if many { text } else { text.replace('\n', " ") };
        self.edit_text(&Edit::Insert(text));
    }

    fn focus_address(&mut self) {
        self.tab_mut().view.blur();
        self.panel_focused = false;
        self.unfocus_find();
        self.editing_address = true;
        self.offer = Offer::default();
        self.address_history = UndoStack::default();
        self.address_selection = Selection::all(&self.tab().address);
        self.dirty = true;
    }

    fn handle_keyboard(&mut self) {
        let (shift, control, alt, system) = held::modifiers(&self.window);
        let command = control || system;
        let held = [shift, control, alt, system]
            .into_iter()
            .enumerate()
            .map(|(bit, held)| u8::from(held) << bit)
            .sum();
        let mut spaced = false;
        let typed: Vec<char> = self.typed.try_iter().collect();
        if !command {
            for character in typed {
                if self.tabs.is_empty() {
                    return;
                }
                // While letters are over the page, what is typed chooses among them.
                if self.hints.is_some() {
                    self.type_hint(character);
                    continue;
                }
                if self.find_focused() {
                    self.find_edit(&Edit::Insert(character.to_string()));
                    continue;
                }
                let proceed = self.press(character.encode_utf8(&mut [0; 4]), held);
                let typing = self.editing_address || self.focus_ref().is_typing();
                // A space presses what has focus, and only otherwise scrolls.
                if character == ' ' && !typing && (!proceed || self.activate(" ")) {
                    spaced = true;
                    self.dirty = true;
                } else if proceed && !typing && !alt && self.settings.vim && !self.panel_focused {
                    if let Some(command) = self.vim.press(character, Instant::now()) {
                        self.obey(command);
                    }
                } else if proceed {
                    self.edit_text(&Edit::Insert(character.to_string()));
                }
            }
        }

        let page_height = self.viewport().height as f32;
        for key in self.window.get_keys_pressed(KeyRepeat::Yes) {
            if self.tabs.is_empty() {
                return;
            }
            if self.hints.is_some() {
                // Escape takes the letters away, and Backspace the last one typed.
                match (key, &mut self.hints) {
                    (Key::Backspace, Some((hints, ..))) if !hints.typed.is_empty() => {
                        hints.typed.pop();
                    }
                    (Key::Escape | Key::Backspace, _) => self.hints = None,
                    _ => {}
                }
                self.dirty = true;
                if matches!(key, Key::Escape | Key::Backspace) {
                    continue;
                }
            }
            if key == Key::Escape {
                self.vim.forget();
            }
            if self.find_focused() {
                match key {
                    Key::Escape => self.close_find(),
                    Key::Enter | Key::NumPadEnter => self.step_find(if shift { -1 } else { 1 }),
                    Key::Tab => {}
                    _ => match edit_of(key, shift, control, alt, system) {
                        Some(edit) => self.find_edit(&edit),
                        None => {
                            self.find_command(key, command, shift);
                        }
                    },
                }
                continue;
            }
            let typing = self.editing_address || self.focus_ref().is_typing();
            let name = match key {
                Key::Backspace => "Backspace",
                Key::Enter | Key::NumPadEnter => "Enter",
                Key::Escape => "Escape",
                Key::Tab => "Tab",
                Key::Down => "ArrowDown",
                Key::Up => "ArrowUp",
                Key::Left => "ArrowLeft",
                Key::Right => "ArrowRight",
                Key::Delete => "Delete",
                Key::Home => "Home",
                Key::End => "End",
                Key::PageUp => "PageUp",
                Key::PageDown => "PageDown",
                _ => "",
            };
            let editing_key = !matches!(key, Key::Tab | Key::Enter | Key::NumPadEnter);
            if !name.is_empty() && (!command || editing_key) && !self.press(name, held) {
                self.dirty = true;
                continue;
            }
            if self.editing_address && !(command || alt) {
                match key {
                    Key::Down | Key::Up if !shift => {
                        self.pick(key == Key::Down);
                        continue;
                    }
                    Key::Delete | Key::Backspace if shift && self.offer.picked.is_some() => {
                        self.forget(self.offer.picked.unwrap_or_default());
                        continue;
                    }
                    Key::Tab if !shift && self.offer.ending.is_some() => {
                        self.take_ending(true);
                        continue;
                    }
                    Key::Tab if !shift && self.offer.walking && !self.offer.turns.is_empty() => {
                        self.take_turn(0);
                        continue;
                    }
                    Key::Escape if self.offer.open => {
                        self.close_list();
                        continue;
                    }
                    _ => {}
                }
            }
            if typing && let Some(edit) = edit_of(key, shift, control, alt, system) {
                self.edit_text(&edit);
                continue;
            }
            match key {
                Key::Escape if self.menu_at.is_some() || self.inspect.picking => {
                    self.menu_at = None;
                    self.inspect.picking = false;
                    self.build_panel(true, true);
                    self.dirty = true;
                }
                Key::J if command && alt => self.toggle_inspect(),
                Key::C if command && shift => {
                    if !self.inspect.open {
                        self.toggle_inspect();
                    }
                    self.inspect.picking = true;
                    self.build_panel(true, true);
                }
                Key::T if command && shift => self.reopen_tab(),
                Key::T if command => self.new_tab(),
                Key::Comma if command => self.open_settings(),
                Key::F if command => self.open_find(),
                Key::G if command => self.step_find(if shift { -1 } else { 1 }),
                Key::W if command => self.close_tab(self.active),
                Key::Tab if command => self.step_tabs(if shift { -1 } else { 1 }),
                Key::L if command => self.focus_address(),
                Key::R if command => self.reload(),
                Key::Y if command => self.navigate(HISTORY_URL, true),
                Key::D if command => self.toggle_bookmark(),
                Key::B if command && shift => {
                    self.bookmarks.toggle_bar();
                    self.bar_changed();
                }
                Key::B if command && alt => self.navigate(BOOKMARKS_URL, true),
                Key::LeftBracket if command && shift => self.step_tabs(-1),
                Key::RightBracket if command && shift => self.step_tabs(1),
                Key::LeftBracket if command => self.go_back(),
                Key::RightBracket if command => self.go_forward(),
                Key::Left if command && !typing => self.go_back(),
                Key::Right if command && !typing => self.go_forward(),
                Key::Up if command && !typing => self.scroll_by(f32::NEG_INFINITY),
                Key::Down if command && !typing => self.scroll_by(f32::INFINITY),
                // The last tab, however many there are.
                Key::Key9 if command => self.switch_tab(self.tabs.len() - 1),
                Key::Key1
                | Key::Key2
                | Key::Key3
                | Key::Key4
                | Key::Key5
                | Key::Key6
                | Key::Key7
                | Key::Key8
                | Key::Key9
                    if command =>
                {
                    self.switch_tab(key as usize - Key::Key1 as usize);
                }
                Key::C | Key::X if command => {
                    let (text, seen_to) = match self.editing_address {
                        true => (self.selected_address(), false),
                        false => self.focus_view().copy(key == Key::X),
                    };
                    if let Some(text) = text {
                        clipboard::write(&text);
                        if key == Key::X && !seen_to {
                            self.edit_text(&Edit::Insert(String::new()));
                        }
                    }
                }
                Key::V if command => self.paste(),
                Key::A if command && shift => self.toggle_atlas(),
                Key::A if command => {
                    self.focus_view().mark_all();
                    self.dirty = true;
                }
                Key::Tab => self.tab_on(shift),
                Key::Enter | Key::NumPadEnter => self.submit(),
                Key::Escape if self.find.is_some() && !self.editing_address && !typing => {
                    self.close_find();
                }
                Key::Escape if self.panel_focused && !self.editing_address => {
                    self.focus_view().blur();
                    self.panel_focused = false;
                    self.dirty = true;
                }
                Key::Escape => {
                    self.editing_address = false;
                    let tab = self.tab_mut();
                    let shown = tab.view.page().url().unwrap_or_default().to_owned();
                    tab.address = if shown == START_URL {
                        String::new()
                    } else {
                        shown
                    };
                    tab.view.blur();
                    self.dirty = true;
                }
                Key::Down => self.scroll_by(self.settings.scroll.pixels()),
                Key::Up => self.scroll_by(-self.settings.scroll.pixels()),
                Key::PageDown => self.scroll_by(page_height * 0.9),
                Key::PageUp => self.scroll_by(-page_height * 0.9),
                Key::Space if !typing && !spaced => self.scroll_by(page_height * 0.9),
                Key::Home if !typing => self.scroll_by(f32::NEG_INFINITY),
                Key::End if !typing => self.scroll_by(f32::INFINITY),
                _ => {}
            }
        }
    }

    /// Shows the tab so many after the one being shown, or before it, around the ends.
    fn step_tabs(&mut self, by: i32) {
        let count = self.tabs.len() as i32;
        self.switch_tab((self.active as i32 + by).rem_euclid(count.max(1)) as usize);
    }

    /// Opens the tab that was closed last, again.
    fn reopen_tab(&mut self) {
        if let Some(address) = self.closed.pop() {
            self.open_tab(&address, None);
        }
    }

    /// Does what a key of Vim asks for.
    fn obey(&mut self, command: Command) {
        let half = self.viewport().height as f32 / 2.0;
        match command {
            Command::Lines(lines) => self.scroll_by(lines as f32 * self.settings.scroll.pixels()),
            Command::Halves(halves) => self.scroll_by(halves as f32 * half),
            Command::Top => self.scroll_by(f32::NEG_INFINITY),
            Command::Bottom => self.scroll_by(f32::INFINITY),
            Command::Back => self.go_back(),
            Command::Forward => self.go_forward(),
            Command::Reload => self.reload(),
            Command::Tabs(by) => self.step_tabs(by),
            Command::FirstTab => self.switch_tab(0),
            Command::LastTab => self.switch_tab(self.tabs.len() - 1),
            Command::NewTab | Command::Address { new_tab: true } => self.new_tab(),
            Command::CloseTab => self.close_tab(self.active),
            Command::Reopen => self.reopen_tab(),
            Command::Address { new_tab: false } => self.focus_address(),
            Command::Hints { new_tab } => self.show_hints(new_tab),
            Command::Copy => {
                if let Some(address) = self.tab().view.page().url() {
                    clipboard::write(address);
                }
            }
            Command::Paste { new_tab } => {
                let copied = clipboard::read().unwrap_or_default();
                let copied = copied.trim();
                if copied.is_empty() {
                    return;
                }
                let target = self.settings.address_for(copied);
                match new_tab {
                    true => self.open_tab(&target, None),
                    false => self.navigate(&target, true),
                }
            }
            Command::Field => self.focus_field(),
            Command::Find => self.open_find(),
            Command::Match(by) => self.step_find(by),
        }
    }

    /// Whether keys go to the bar text is found with.
    fn find_focused(&self) -> bool {
        !self.editing_address && self.find.as_ref().is_some_and(|finding| finding.focused)
    }

    /// Opens the bar text is found with, or goes back to it, with what is in it selected.
    fn open_find(&mut self) {
        self.editing_address = false;
        self.hints = None;
        if std::mem::take(&mut self.panel_focused)
            && let Some(panel) = &mut self.panel
        {
            panel.blur();
        }
        self.tab_mut().view.blur();
        let last = &self.last_find;
        let finding = self.find.get_or_insert_with(|| Finding::new(last.clone()));
        finding.focused = true;
        finding.selection = Selection::all(&finding.query);
        self.dirty = true;
    }

    /// Closes the bar, keeping what was looked for to look for again.
    fn close_find(&mut self) {
        if let Some(finding) = self.find.take() {
            self.last_find = finding.query;
            self.find_hover = None;
            self.dirty = true;
        }
    }

    /// Keys go elsewhere, while the bar stays open.
    fn unfocus_find(&mut self) {
        if let Some(finding) = self.find.as_mut().filter(|finding| finding.focused) {
            finding.focused = false;
            self.dirty = true;
        }
    }

    /// Changes what is looked for.
    fn find_edit(&mut self, edit: &Edit) {
        let Some(finding) = &mut self.find else {
            return;
        };
        let mut history = std::mem::take(&mut finding.history);
        finding.selection = history.apply(&mut finding.query, finding.selection, edit, |_, _| None);
        finding.history = history;
        self.dirty = true;
    }

    /// The keys with Command that mean something while the bar has the keys.
    fn find_command(&mut self, key: Key, command: bool, shift: bool) {
        let selected = |finding: &Finding| {
            let (start, end) = finding.selection.within(&finding.query).range();
            (start < end).then(|| finding.query[start..end].to_owned())
        };
        match key {
            Key::C | Key::X if command => {
                if let Some(text) = self.find.as_ref().and_then(selected) {
                    clipboard::write(&text);
                    if key == Key::X {
                        self.find_edit(&Edit::Insert(String::new()));
                    }
                }
            }
            Key::V if command => {
                if let Some(text) = clipboard::read() {
                    let text = text.replace(['\r', '\n'], " ");
                    self.find_edit(&Edit::Insert(text));
                }
            }
            Key::F if command => self.open_find(),
            Key::G if command => self.step_find(if shift { -1 } else { 1 }),
            Key::L if command => self.focus_address(),
            Key::W if command => self.close_tab(self.active),
            Key::T if command && shift => self.reopen_tab(),
            Key::T if command => self.new_tab(),
            Key::Comma if command => self.open_settings(),
            Key::R if command => self.reload(),
            _ => {}
        }
    }

    /// Looks through the page again when what is looked for, or the page, has changed. While
    /// the page changes by itself, that is only now and then.
    fn turn_find(&mut self) {
        const PAUSE: Duration = Duration::from_millis(250);
        let Some(finding) = &self.find else {
            return;
        };
        let key = {
            let page = self.tabs[self.active].view.page();
            let page_at = std::ptr::from_ref::<Page>(&page) as usize;
            (page_at, page.appearance(), finding.query.clone())
        };
        let before = finding.key.as_ref();
        if before == Some(&key) {
            return;
        }
        let typed = before.is_none_or(|before| before.2 != key.2);
        let other_page = before.is_none_or(|before| before.0 != key.0);
        let recently = finding.searched.is_some_and(|when| when.elapsed() < PAUSE);
        if !typed && !other_page && recently {
            return;
        }
        let found = find::search(&self.tab().view.page(), &key.2);
        let scroll = self.tab().view.scroll();
        let Some(finding) = &mut self.find else {
            return;
        };
        finding.current = match typed || other_page {
            // The first that is where the page is, or after it.
            true => found.iter().position(|found| found.bottom() > scroll),
            false => Some(finding.current.min(found.len().saturating_sub(1))),
        }
        .unwrap_or(0);
        finding.found = found;
        finding.key = Some(key);
        finding.searched = Some(Instant::now());
        self.dirty = true;
        if typed {
            self.reveal_found();
        }
    }

    /// Shows the next match, or one before, around the ends. With the bar closed, it is opened
    /// for what was looked for last.
    fn step_find(&mut self, by: i32) {
        if self.find.is_none() {
            if self.last_find.trim().is_empty() {
                return;
            }
            let mut finding = Finding::new(self.last_find.clone());
            finding.focused = false;
            self.find = Some(finding);
            self.turn_find();
            return;
        }
        self.turn_find();
        let Some(finding) = &mut self.find else {
            return;
        };
        let count = finding.found.len() as i32;
        if count == 0 {
            return;
        }
        finding.current = (finding.current as i32 + by).rem_euclid(count) as usize;
        self.dirty = true;
        self.reveal_found();
    }

    /// Scrolls the match being shown into view, if it is not to be seen there already.
    fn reveal_found(&mut self) {
        let finding = self.find.as_ref();
        let Some(found) = finding.and_then(|finding| finding.found.get(finding.current)) else {
            return;
        };
        let (top, bottom) = (found.top(), found.bottom());
        let height = self.viewport().height as f32;
        let scroll = self.tab().view.scroll();
        // Under the bar is not to be seen either.
        let covered = (find::SIZE.1 + 2 * FIND_GAP) as f32;
        if top < scroll + covered || bottom > scroll + height {
            self.scroll_by(top - height / 3.0 - scroll);
        }
    }

    /// Where the bar text is found with is in the window: at the top right of the page.
    fn find_place(&self) -> (f32, f32) {
        let right = (toolbar::INSET + self.viewport().width) as f32;
        let left = right - (find::SIZE.0 + FIND_GAP) as f32;
        (
            left.max(toolbar::INSET as f32),
            (self.top() + FIND_GAP) as f32,
        )
    }

    /// What the bar shows now.
    fn find_state(&self) -> Option<find::State> {
        let finding = self.find.as_ref()?;
        let count = finding.found.len();
        Some(find::State {
            query: finding.query.clone(),
            selection: finding.selection,
            focused: finding.focused && !self.editing_address,
            count: (if count == 0 { 0 } else { finding.current + 1 }, count),
            hover: self
                .find_hover
                .filter(|&action| action != find::Action::Field),
        })
    }

    /// Marks the matches that can be seen on the page, the one shown in a colour of its own.
    fn draw_found(&mut self, width: usize) {
        const MATCH: [u8; 3] = [255, 225, 70];
        const CURRENT: [u8; 3] = [255, 150, 50];
        const INK: [u8; 3] = [24, 20, 8];
        let Some(finding) = &self.find else {
            return;
        };
        let (scale, viewport) = (self.scale as f32, self.viewport());
        let scroll = self.tab().view.scroll();
        let (left, top) = (toolbar::INSET as f32, self.top() as f32);
        let (right, bottom) = (left + viewport.width as f32, top + viewport.height as f32);
        let height = viewport.height as f32;
        for (index, found) in finding.found.iter().enumerate() {
            if found.bottom() < scroll || found.top() > scroll + height {
                continue;
            }
            let colour = if index == finding.current {
                CURRENT
            } else {
                MATCH
            };
            for &(x, y, wide, high) in &found.rects {
                let (x, y) = (left + x, top + y - scroll);
                let x0 = (x.max(left) * scale).floor() as usize;
                let x1 = ((x + wide).min(right) * scale).ceil() as usize;
                let y0 = (y.max(top) * scale).floor() as usize;
                let y1 = ((y + high).min(bottom) * scale).ceil() as usize;
                if x0 >= x1 || y0 >= y1 {
                    continue;
                }
                // What is behind the text, from its corner, so that the letters stay dark and
                // the rest takes the colour.
                let Some(&ground) = self.frame.get(y0 * width + x0) else {
                    continue;
                };
                let [_, gr, gg, gb] = ground.to_be_bytes();
                for row in y0..y1 {
                    let Some(pixels) = self.frame.get_mut(row * width + x0..row * width + x1)
                    else {
                        break;
                    };
                    for pixel in pixels {
                        let [_, r, g, b] = pixel.to_be_bytes();
                        let far = [(r, gr), (g, gg), (b, gb)]
                            .iter()
                            .map(|&(a, b)| a.abs_diff(b))
                            .max()
                            .unwrap_or(0);
                        let ink = (f32::from(far) / 160.0).min(1.0);
                        *pixel = pack(mix(colour, INK, ink));
                    }
                }
            }
        }
    }

    /// What the page being shown is like, as far as letters over it go.
    fn hint_key(&self) -> HintKey {
        (self.active, self.tab().view.scroll().to_bits())
    }

    /// Where the things matching a selector are in the window's view of the page: those that
    /// can be seen there, from the top.
    fn places(&self, selector: &str) -> Vec<(f32, f32, f32, f32)> {
        let viewport = self.viewport();
        let view = &self.tab().view;
        let (page, scroll) = (view.page(), view.scroll());
        let nodes = page.select(selector).unwrap_or_default();
        let mut places: Vec<(f32, f32, f32, f32)> = nodes
            .into_iter()
            .filter_map(|node| page.bounds_at(node, scroll))
            .map(|rect| (rect.x, rect.y - scroll, rect.width, rect.height))
            .filter(|&(x, y, width, height)| {
                let (middle_x, middle_y) = (x + width / 2.0, y + height / 2.0);
                width >= 2.0
                    && height >= 2.0
                    && (0.0..viewport.width as f32).contains(&middle_x)
                    && (0.0..viewport.height as f32).contains(&middle_y)
            })
            .collect();
        places.sort_by(|a, b| {
            (a.1, a.0)
                .partial_cmp(&(b.1, b.0))
                .unwrap_or(std::cmp::Ordering::Equal)
        });
        // What is inside another thing that can be pressed is the same thing to press.
        places.dedup_by(|a, b| (a.0 - b.0).abs() < 1.0 && (a.1 - b.1).abs() < 1.0);
        places
    }

    /// Puts letters over everything on the page that can be pressed.
    fn show_hints(&mut self, new_tab: bool) {
        const PRESSED: &str = "a[href], button, input, textarea, select, summary, label, \
            [role=button], [role=link], [role=tab], [role=menuitem], [onclick], [contenteditable]";
        let mut places = self.places(PRESSED);
        places.truncate(MOST_HINTS);
        if places.is_empty() {
            return;
        }
        let hints = vim::Hints::new(places, self.settings.hint_letters(), new_tab);
        let names: Vec<String> = hints
            .targets
            .iter()
            .map(|target| target.name.clone())
            .collect();
        let chips = vim::Chips::new(&names, self.scale);
        self.hints = Some((hints, chips, self.hint_key()));
        self.dirty = true;
    }

    /// Takes a letter typed for one of the things with letters over them, and presses that
    /// thing once it is the only one left.
    fn type_hint(&mut self, letter: char) {
        let Some((hints, ..)) = &mut self.hints else {
            return;
        };
        self.dirty = true;
        let new_tab = hints.new_tab;
        match hints.press(letter) {
            vim::Typed::More => {}
            vim::Typed::Nothing => self.hints = None,
            vim::Typed::Chosen((x, y)) => {
                self.hints = None;
                self.click(x, y, new_tab);
            }
        }
    }

    /// Presses and lets go of the mouse button at a place on the page, as people do.
    fn click(&mut self, x: f32, y: f32, new_tab: bool) {
        self.editing_address = false;
        self.dirty = true;
        let view = &mut self.tab_mut().view;
        view.press(x, y, 1, false);
        let outcome = view.release(x, y, 1);
        self.carry_out(outcome, new_tab);
    }

    /// Puts the cursor in the first field of the page that text goes in, scrolling to it.
    fn focus_field(&mut self) {
        const TYPED_IN: [&str; 8] = [
            "text", "search", "email", "url", "password", "tel", "number", "",
        ];
        let viewport = self.viewport();
        let view = &self.tab().view;
        let (page, scroll) = (view.page(), view.scroll());
        let fields = page.select("input, textarea").unwrap_or_default();
        let found = fields.into_iter().find_map(|node| {
            let element = page.document().element(node)?;
            let kind = element.attribute("type").unwrap_or_default();
            let takes_text = element.name == "textarea"
                || TYPED_IN.contains(&kind.to_ascii_lowercase().as_str());
            let rect = page.bounds(node).filter(|_| takes_text)?;
            (rect.width >= 2.0 && rect.height >= 2.0).then_some(rect)
        });
        drop(page);
        let Some(rect) = found else {
            return;
        };
        // Into the upper part of the window, if it is not to be seen.
        let middle = rect.y + rect.height / 2.0;
        if !(scroll..scroll + viewport.height as f32).contains(&middle) {
            self.scroll_by(middle - viewport.height as f32 / 3.0 - scroll);
        }
        let scroll = self.tab().view.scroll();
        self.click(rect.x + rect.width / 2.0, middle - scroll, false);
    }

    /// Offers a key to the page, unless it is meant for the address bar.
    /// Returns whether the browser should still act on it.
    fn press(&mut self, key: &str, held: u8) -> bool {
        self.editing_address || self.focus_view().key(key, held)
    }

    /// Moves focus through the page, and between it and the address bar.
    fn tab_on(&mut self, backwards: bool) {
        self.dirty = true;
        if self.editing_address {
            self.editing_address = false;
            self.focus_view().blur();
        }
        if !self.focus_view().tab(backwards) {
            self.focus_address();
        }
    }

    /// Presses what has focus on the page, with a key. Returns whether there was something.
    fn activate(&mut self, key: &str) -> bool {
        match self.focus_view().activate(key) {
            Some(outcome) if self.panel_focused => {
                self.panel_outcome(outcome);
                true
            }
            Some(outcome) => {
                self.carry_out(outcome, false);
                true
            }
            None => false,
        }
    }

    /// Enter was pressed: load the typed address, or submit the form around the focused field.
    fn submit(&mut self) {
        if self.editing_address {
            let address = &self.tab().address;
            let picked = self.offer.picked.and_then(|at| self.offer.rows.get(at));
            let known = || {
                let ending = self.sites.ending(address)?;
                ending.rest.is_empty().then_some(ending.url)
            };
            let target = match (picked, &self.offer.ending) {
                (Some(row), _) => row.url.clone(),
                (None, Some(ending)) => ending.url.clone(),
                // Typed in full, it is loaded the way it was before.
                (None, None) => known().unwrap_or_else(|| self.settings.address_for(address)),
            };
            self.go_typed(&target);
        } else {
            if self.activate("Enter") {
                self.dirty = true;
            } else if self.focus_ref().is_multiline() {
                self.edit_text(&Edit::Insert("\n".to_owned()));
            } else if let Some(target) = self.focus_ref().submit() {
                match self.panel_focused {
                    true => self.panel_outcome(Outcome::Form(target)),
                    false => self.follow(target),
                }
            }
        }
    }

    fn handle_mouse(&mut self) {
        if let Some((_, vertical)) = self.window.get_scroll_wheel() {
            let delta = -vertical * WHEEL_SCROLL;
            let place = cursor::position(&self.window, MouseMode::Pass, self.size);
            if let Some(at) = place.and_then(|at| self.on_panel(at)) {
                self.scroll_panel(at, delta);
            } else {
                let inside = place.is_some_and(|(x, y)| {
                    let (x, y) = (x - toolbar::INSET as f32, y - self.top() as f32);
                    self.tab_mut().view.scroll_at(x, y, delta)
                });
                match inside {
                    true => self.dirty = true,
                    false => self.scroll_by(delta),
                }
            }
        }
        let down = self.window.get_mouse_down(MouseButton::Left);
        let pressed = down && !self.mouse_was_down;
        let released = !down && self.mouse_was_down;
        self.mouse_was_down = down;
        let anywhere = cursor::position(&self.window, MouseMode::Pass, self.size);
        let position = cursor::position(&self.window, MouseMode::Discard, self.size);
        let top = self.top() as f32;
        let to_page = |(x, y): (f32, f32)| (x - toolbar::INSET as f32, y - top);
        let viewport = self.viewport();
        let on_page = position.map(to_page).filter(|&(x, y)| {
            x >= 0.0 && y >= 0.0 && x < viewport.width as f32 && y < viewport.height as f32
        });
        self.prompt_hover = position.filter(|_| !self.pressed_page).and_then(|(x, y)| {
            let (left, above) = self.prompt_place();
            let inside = self.prompt.is_shown() && x >= left && y >= above;
            inside.then(|| self.prompt.answer_at(x - left, y - above))?
        });
        let right = self.window.get_mouse_down(MouseButton::Right);
        let right_pressed = right && !std::mem::replace(&mut self.right_was_down, right);
        if let Some((at, place)) = self.menu_at {
            let over = position.and_then(|(x, y)| {
                let (x, y) = (x - at.0, y - at.1);
                let inside = (0.0..inspect::MENU_SIZE.0 as f32).contains(&x)
                    && (0.0..inspect::MENU_SIZE.1 as f32).contains(&y);
                inside.then(|| inspect::Menu::choice_at(y))?
            });
            if over != self.menu_hover {
                self.menu_hover = over;
                self.dirty = true;
            }
            // A press anywhere closes it, and one on a choice does that first.
            if pressed || right_pressed {
                self.menu_at = None;
                self.menu_hover = None;
                self.dirty = true;
                if pressed {
                    if let Some(choice) = over {
                        self.choose_menu(choice, place);
                    }
                    return;
                }
            }
        }
        if right_pressed && let (Some((x, y)), Some(place)) = (position, on_page) {
            let room = |size: usize, menu: u32| (size as f32 - menu as f32 - 4.0).max(0.0);
            let left = x.min(room(self.size.0, inspect::MENU_SIZE.0)).round();
            let above = y.min(room(self.size.1, inspect::MENU_SIZE.1)).round();
            self.menu_at = Some(((left, above), place));
            self.menu_hover = None;
            self.dirty = true;
            return;
        }
        let on_card = position.is_some_and(|(x, y)| {
            let (left, above) = self.prompt_place();
            self.prompt.is_shown()
                && (left..left + prompt::SIZE.0 as f32).contains(&x)
                && (above..above + prompt::SIZE.1 as f32).contains(&y)
        });
        let on_list = position.and_then(|at| self.on_list(at));
        let on_find = position
            .filter(|_| self.find.is_some() && !on_card && on_list.is_none() && !self.pressed_page)
            .and_then(|(x, y)| {
                let (left, above) = self.find_place();
                let (x, y) = (x - left, y - above);
                let inside = (0.0..find::SIZE.0 as f32).contains(&x)
                    && (0.0..find::SIZE.1 as f32).contains(&y);
                inside.then_some((x, y))
            });
        let find_hover = on_find.map(|(x, y)| self.find_bar.action_at(x, y));
        if find_hover != self.find_hover {
            self.find_hover = find_hover;
            self.dirty = true;
        }
        let on_page = on_page.filter(|_| !on_card && on_list.is_none() && on_find.is_none());
        let on_panel = position.and_then(|at| self.on_panel(at));
        let on_panel = on_panel.filter(|_| !on_card && on_list.is_none() && !self.pressed_page);
        self.list_hover = on_list
            .filter(|_| !self.pressed_page && self.address_drag.is_none())
            .and_then(|(x, y)| self.list.choice_at(x, y));
        self.hover = position
            .filter(|&(_, y)| y < top && !self.pressed_page && on_list.is_none())
            .and_then(|(x, y)| self.toolbar.action_at(x, y));
        self.point_at(on_page);
        if on_panel.is_some() || std::mem::take(&mut self.panel_pointed) {
            self.panel_pointed = on_panel.is_some();
            if let Some(panel) = &mut self.panel {
                let (pointer, changed) = panel.move_mouse(on_panel);
                self.dirty |= changed;
                if on_panel.is_some() {
                    self.pointer = pointer;
                }
            }
        }
        let panel_place = |browser: &Self, at: (f32, f32)| {
            let left = (2 * toolbar::INSET + browser.viewport().width) as f32;
            (at.0 - left, at.1 - top)
        };
        if let Some(at) = anywhere.filter(|_| down && !pressed) {
            match self.panel_pressed {
                true => {
                    let (x, y) = panel_place(self, at);
                    if let Some(panel) = &mut self.panel {
                        self.dirty |= panel.drag(x, y);
                    }
                }
                false => self.drag_to(at, to_page(at)),
            }
        }
        if let Some(position) = position {
            self.show_pointer(position, on_page.is_some() || on_panel.is_some());
        }
        if released
            && std::mem::take(&mut self.panel_pressed)
            && let Some(at) = anywhere
        {
            let clicks = self.last_press.map_or(1, |(_, _, clicks)| clicks);
            let (x, y) = panel_place(self, at);
            let outcome = self.panel.as_mut().map(|panel| panel.release(x, y, clicks));
            self.dirty = true;
            if let Some(outcome) = outcome {
                self.panel_outcome(outcome);
            }
        }
        if released {
            self.address_drag = None;
            if std::mem::take(&mut self.pressed_page)
                && let Some(at) = anywhere
            {
                let clicks = self.last_press.map_or(1, |(_, _, clicks)| clicks);
                let (x, y) = to_page(at);
                self.release_page(x, y, clicks);
            }
        }
        if !pressed {
            return;
        }
        let Some(position) = position else {
            return;
        };
        let clicks = self.count_click(position);
        if on_list.is_some() {
            if let Some(choice) = self.list_hover {
                self.choose(choice);
            }
        } else if on_card {
            self.answer_prompt();
        } else if let Some((x, y)) = on_find {
            match self.find_bar.action_at(x, y) {
                find::Action::Previous => self.step_find(-1),
                find::Action::Next => self.step_find(1),
                find::Action::Close => self.close_find(),
                find::Action::Field => {
                    let offset = self.find_bar.offset_at(x, y);
                    self.open_find();
                    if let Some(finding) = &mut self.find {
                        finding.selection = match clicks {
                            1 => Selection::at(offset.min(finding.query.len())),
                            _ => Selection::all(&finding.query),
                        };
                    }
                }
            }
        } else if let Some((x, y)) = on_panel {
            let shift = held::modifiers(&self.window).0;
            self.editing_address = false;
            self.unfocus_find();
            self.tab_mut().view.blur();
            self.panel_focused = true;
            self.panel_pressed = true;
            self.dirty = true;
            if let Some(panel) = &mut self.panel {
                panel.press(x, y, clicks, shift);
            }
        } else if let Some(at) = on_page.filter(|_| self.inspect.picking) {
            self.inspect_at(at);
        } else if let Some((x, y)) = on_page {
            let shift = held::modifiers(&self.window).0;
            if std::mem::take(&mut self.panel_focused)
                && let Some(panel) = &mut self.panel
            {
                panel.blur();
            }
            self.editing_address = false;
            self.unfocus_find();
            self.pressed_page = true;
            self.hints = None;
            self.dirty = true;
            self.tab_mut().view.press(x, y, clicks, shift);
        } else if self.hover == Some(Action::Address) {
            self.press_address(position, clicks);
        } else if let Some(action) = self.hover {
            self.act(action);
        } else {
            self.editing_address = false;
        }
    }

    /// Another page is shown, which does not know of the mouse yet.
    fn forget_pointer(&mut self) {
        self.pointed = (None, 0.0, 0);
        self.pointer = Pointer::Arrow;
        self.pressed_page = false;
        self.address_drag = None;
    }

    /// Where the card about the page listening is, in the window.
    fn prompt_place(&self) -> (f32, f32) {
        const GAP: f32 = 10.0;
        let room = self.size.0 as f32 - prompt::SIZE.0 as f32;
        let left = (toolbar::INSET as f32 + GAP).min(room.max(0.0));
        (left, self.top() as f32 + GAP)
    }

    fn answer_prompt(&mut self) {
        if let Some(answer @ (Answer::Reveal | Answer::Done)) = self.prompt_hover {
            if let Some((_, path, _)) = self.saved.take()
                && answer == Answer::Reveal
                && cfg!(target_os = "macos")
            {
                let _ = std::process::Command::new("open")
                    .arg("-R")
                    .arg(path)
                    .spawn();
            }
            return;
        }
        let heard = self.tab().view.listening();
        if heard == (None, None) && self.asks_to_paste().is_some() {
            match self.prompt_hover {
                Some(Answer::Allow) => self.let_paste(true),
                Some(Answer::Block) => self.let_paste(false),
                _ => {}
            }
            return;
        }
        let view = &mut self.tabs[self.active].view;
        match self.prompt_hover {
            Some(Answer::Allow) => view.let_listen(true),
            Some(Answer::Block) => view.let_listen(false),
            Some(Answer::Stop) => view.stop_listening(),
            _ => {}
        }
    }

    /// Tells the page where the mouse is, when that or the page has changed.
    fn point_at(&mut self, place: Option<(f32, f32)>) {
        let (before, scroll, revision) = self.pointed;
        let view = &mut self.tab_mut().view;
        let now = (view.scroll(), view.page().revision());
        if place == before && (place.is_none() || now == (scroll, revision)) {
            return;
        }
        let (pointer, changed) = match place == before {
            true => view.look(place),
            false => view.move_mouse(place),
        };
        let now = (view.scroll(), view.page().revision());
        self.pointed = (place, now.0, now.1);
        self.pointer = pointer;
        self.dirty |= changed;
    }

    /// Selects text while the mouse button is held.
    fn drag_to(&mut self, at: (f32, f32), (x, y): (f32, f32)) {
        const STILL: f32 = 3.0;
        if let Some((start, anchor)) = self.address_drag {
            if anchor.is_none() && (at.0 - start.0).abs() < STILL {
                return;
            }
            let anchor = anchor.or_else(|| self.toolbar.address_offset(start.0, start.1));
            let head = self.toolbar.address_offset(at.0, at.1);
            if let (Some(anchor), Some(head)) = (anchor, head) {
                self.address_drag = Some((start, Some(anchor)));
                self.address_selection = Selection { anchor, head };
            }
        } else if self.pressed_page {
            // Past the edge, the page scrolls on.
            let height = self.viewport().height as f32;
            if self.tab().view.is_selecting() && !(0.0..height).contains(&y) {
                let over = if y < 0.0 { y } else { y - height };
                self.scroll_by(over.clamp(-LINE_SCROLL, LINE_SCROLL) / 2.0);
            }
            if self.tab_mut().view.drag(x, y) {
                self.dirty = true;
            }
        }
    }

    /// How many presses in a row this one is.
    fn count_click(&mut self, (x, y): (f32, f32)) -> u32 {
        const SOON: Duration = Duration::from_millis(450);
        const NEAR: f32 = 5.0;
        let clicks = match self.last_press {
            Some((when, (px, py), clicks))
                if when.elapsed() < SOON && (x - px).abs() < NEAR && (y - py).abs() < NEAR =>
            {
                clicks + 1
            }
            _ => 1,
        };
        self.last_press = Some((Instant::now(), (x, y), clicks));
        clicks
    }

    /// The first press on the address selects all of it; later ones place the cursor.
    fn press_address(&mut self, at: (f32, f32), clicks: u32) {
        if !self.editing_address {
            self.focus_address();
            self.address_drag = Some((at, None));
            return;
        }
        let offset = self.toolbar.address_offset(at.0, at.1).unwrap_or(0);
        self.take_ending(false);
        let address = &self.tab().address;
        let shift = held::modifiers(&self.window).0;
        self.address_selection = match clicks {
            _ if shift => Selection {
                anchor: self.address_selection.anchor,
                head: offset,
            },
            2 => {
                let (anchor, head) = edit::word_at(address, offset.min(address.len()));
                Selection { anchor, head }
            }
            3.. => Selection::all(address),
            _ => Selection::at(offset),
        };
        self.address_drag = (clicks < 2).then_some((at, Some(self.address_selection.anchor)));
    }

    /// Gives the mouse pointer its shape.
    fn show_pointer(&mut self, (x, y): (f32, f32), on_page: bool) {
        // At the edges the system shows that the window can be resized.
        const EDGE: f32 = 5.0;
        let (width, height) = (self.size.0 as f32, self.size.1 as f32);
        if x < EDGE || y < EDGE || x > width - EDGE || y > height - EDGE {
            return;
        }
        let pointer = match self.hover {
            _ if on_page || self.pressed_page => self.pointer,
            _ if self.find_hover == Some(find::Action::Field) => Pointer::Text,
            _ if self.find_hover.is_some() => Pointer::Arrow,
            _ if self.prompt_hover.is_some() || self.list_hover.is_some() => Pointer::Arrow,
            Some(Action::Address) => Pointer::Text,
            Some(_) => Pointer::Arrow,
            None if self.address_drag.is_some() => Pointer::Text,
            None => Pointer::Arrow,
        };
        pointer::show(&mut self.window, pointer);
    }

    fn act(&mut self, action: Action) {
        match action {
            Action::Tab(index) => self.switch_tab(index),
            Action::Close(index) => self.close_tab(index),
            Action::NewTab => self.new_tab(),
            Action::Back => self.go_back(),
            Action::Forward => self.go_forward(),
            Action::Reload => self.reload(),
            Action::Address => self.focus_address(),
            Action::History => self.navigate(HISTORY_URL, true),
            Action::Star => self.toggle_bookmark(),
            Action::Marks => self.navigate(BOOKMARKS_URL, true),
            Action::Atlas => self.toggle_atlas(),
            Action::Mark(index) => {
                let kept = self.bookmarks.list().get(index);
                if let Some(target) = kept.map(|kept| kept.url.clone()) {
                    match held::modifiers(&self.window).3 {
                        true => self.open_tab(&target, None),
                        false => self.navigate(&target, true),
                    }
                }
            }
        }
    }

    /// The mouse button was let go of after it was pressed on the page.
    fn release_page(&mut self, x: f32, y: f32, clicks: u32) {
        let new_tab = held::modifiers(&self.window).3;
        self.dirty = true;
        let outcome = self.tab_mut().view.release(x, y, clicks);
        self.carry_out(outcome, new_tab);
    }

    fn carry_out(&mut self, outcome: Outcome, new_tab: bool) {
        match outcome {
            Outcome::Handled => {}
            Outcome::Link(target) if new_tab => {
                if self.is_command(&target) {
                    return;
                }
                let from = self.web_address();
                if from.is_none() || !target.starts_with("file:") {
                    self.open_tab(&target, from.as_deref());
                }
            }
            Outcome::Window(target) => {
                let from = self.web_address();
                if !self.is_command(&target) && (from.is_none() || !target.starts_with("file:")) {
                    self.open_tab(&target, from.as_deref());
                }
            }
            Outcome::Link(target) => self.follow(Request::get(&target)),
            Outcome::Form(request) => self.follow(request),
        }
    }

    /// What the interface above the page shows now.
    fn toolbar_state(&mut self) -> toolbar::State {
        let (hover, pressed) = (self.hover, self.mouse_was_down);
        let (editing, selection) = (self.editing_address, self.address_selection);
        let ending = self.offer.ending.as_ref().map(|e| e.rest.clone());
        let shown = self.tab().view.page().url().unwrap_or_default().to_owned();
        let atlas = (self.atlas.open, self.atlas.count(&shown));
        let tab = self.tab_mut();
        let can_go_back = tab.history.can_go_back() || tab.view.can_travel(-1);
        let can_go_forward = tab.history.can_go_forward() || tab.view.can_travel(1);
        let mut address = tab.address.clone();
        let mut selection = selection;
        if let Some(ending) = ending.filter(|_| editing) {
            // The cursor stays where typing goes on.
            let head = address.len();
            address.push_str(&ending);
            selection = Selection {
                anchor: address.len(),
                head,
            };
        }
        let star = {
            let page = tab.view.page();
            let own = page.url().filter(|url| bookmarks::can_keep(url));
            own.filter(|_| tab.signal != Signal::Lost)
                .map(str::to_owned)
        };
        let star = star.map(|page| self.bookmarks.has(&page));
        let marks = self.bookmarks.shows_bar().then(|| {
            let kept = self.bookmarks.list().iter();
            kept.map(|kept| toolbar::Mark {
                title: match kept.title.as_str() {
                    "" => pages::shown(&kept.url).to_owned(),
                    title => title.to_owned(),
                },
                signal: pages::signal_of(kept),
            })
            .collect()
        });
        let (tabs, icons) = (&self.tabs, &mut self.icons);
        toolbar::State {
            width: self.size.0 as u32,
            tabs: tabs
                .iter()
                .map(|tab| toolbar::Tab {
                    title: tab.title.clone(),
                    signal: tab.signal,
                    icon: tab
                        .icon
                        .as_ref()
                        .and_then(|(_, url)| icons.get(url.as_deref()?)),
                })
                .collect(),
            active: self.active,
            address,
            editing,
            selection: if editing {
                selection
            } else {
                Selection::default()
            },
            can_go_back,
            can_go_forward,
            star,
            marks,
            atlas,
            hover,
            pressed,
        }
    }

    /// Brings the frame buffer up to date. Returns whether it changed.
    fn redraw(&mut self) -> Result<bool> {
        let state = self.toolbar_state();
        let now = self.opened.elapsed().as_secs_f64() * 1000.0;
        let toolbar_changed = self.toolbar.show(state)? | self.toolbar.animate(now);
        self.turn_find();
        let finding = self.find_state();
        if self.find_bar.show(finding)? | self.find_bar.animate(now) {
            self.dirty = true;
        }
        if let Some(when) = self.scrolled
            && when.elapsed() > SCROLLBAR_TIME
        {
            self.scrolled = None;
            self.dirty = true;
        }
        let card = match self.tab().view.listening() {
            (Some(site), _) => Some(Card::Ask(site)),
            (None, Some(site)) => Some(Card::Listening(site)),
            (None, None) => self.asks_to_paste().map(Card::Paste).or_else(|| {
                let saved = self.saved.as_ref();
                let fresh = saved.filter(|(_, _, when)| when.elapsed() < SAVED_TIME);
                fresh.map(|(name, _, _)| Card::Saved(name.clone()))
            }),
        };
        if self.prompt.show(card, self.prompt_hover)? {
            self.dirty = true;
        }
        // Letters over a page that has changed, or moved, are over the wrong things.
        let stale = self
            .hints
            .as_ref()
            .is_some_and(|(.., key)| *key != self.hint_key());
        if stale || (self.editing_address && self.hints.is_some()) {
            self.hints = None;
            self.dirty = true;
        }
        let listed = self.offered();
        if self.list.show(listed)? || (toolbar_changed && self.list.size().is_some()) {
            self.dirty = true;
        }
        if self.menu.show(self.menu_at.map(|_| self.menu_hover))? {
            self.dirty = true;
        }
        let scale = self.scale as usize;
        let (width, height) = (self.size.0 * scale, self.size.1 * scale);
        if self.frame.len() != width * height {
            self.frame = vec![0; width * height];
            self.dirty = true;
        }
        let changed = toolbar_changed || self.dirty;
        if changed {
            let image = self.toolbar.image(self.scale);
            copy_into(&mut self.frame, width, image, (0, 0));
        }
        if self.dirty {
            self.draw_sheet(width, height);
            self.draw_found(width);
            self.draw_picked(width);
            self.draw_hints(width);
            if self.find.is_some() {
                let (left, top) = self.find_place();
                let place = (left as usize * scale, top as usize * scale);
                let radius = find::RADIUS * scale as f32;
                let bar = self.find_bar.image(self.scale);
                lay_over(&mut self.frame, width, bar, place, radius);
            }
            if self.prompt.is_shown() {
                let (left, top) = self.prompt_place();
                let place = (left as usize * scale, top as usize * scale);
                let card = self.prompt.image(self.scale);
                copy_into(&mut self.frame, width, card, place);
            }
            if self.list.size().is_some() {
                let (left, top) = self.list_place().0;
                let place = (left as usize * scale, top as usize * scale);
                let radius = suggest::RADIUS * scale as f32;
                let list = self.list.image(self.scale);
                lay_over(&mut self.frame, width, list, place, radius);
            }
            if let Some(((left, top), _)) = self.menu_at.filter(|_| self.menu.is_shown()) {
                let place = (left as usize * scale, top as usize * scale);
                let radius = inspect::MENU_RADIUS * scale as f32;
                let menu = self.menu.image(self.scale);
                lay_over(&mut self.frame, width, menu, place, radius);
            }
            self.dirty = false;
        }
        Ok(changed)
    }

    /// Draws the letters over what can be pressed on the page, each at the top left of its
    /// thing, as far as they are still meant by what was typed.
    fn draw_hints(&mut self, width: usize) {
        let Some((hints, chips, _)) = &self.hints else {
            return;
        };
        let (scale, viewport) = (self.scale as usize, self.viewport());
        let origin = (toolbar::INSET as usize * scale, self.top() as usize * scale);
        let room = (
            viewport.width as usize * scale,
            viewport.height as usize * scale,
        );
        for (target, &(left, top, wide, high)) in hints.targets.iter().zip(&chips.places) {
            if !target.name.starts_with(hints.typed.as_str()) {
                continue;
            }
            let x = (target.place.0.max(0.0) * scale as f32).round() as usize;
            let y = (target.place.1.max(0.0) * scale as f32).round() as usize;
            // Kept inside the page, where the thing is at its edge.
            let x = x.min(room.0.saturating_sub(wide));
            let y = y.min(room.1.saturating_sub(high));
            for row in 0..high.min(room.1.saturating_sub(y)) {
                let to = (origin.1 + y + row) * width + origin.0 + x;
                let Some(to) = self.frame.get_mut(to..to + wide.min(room.0)) else {
                    break;
                };
                for (column, pixel) in to.iter_mut().enumerate() {
                    let from = chips
                        .image
                        .pixel((left + column) as u32, (top + row) as u32);
                    if let Some([r, g, b, _]) = from {
                        *pixel = pack([r, g, b]);
                    }
                }
            }
        }
    }

    /// Draws the page on its sheet, with the frame around it.
    fn draw_sheet(&mut self, width: usize, height: usize) {
        let (scale, viewport) = (self.scale, self.viewport());
        let tab = &self.tabs[self.active];
        let (scroll, content) = (tab.view.scroll(), tab.view.page().content_height());
        let bar = self.scrolled.is_some() && content > viewport.height as f32;
        // A page that looks as it did is not painted again: what changed is around it, as
        // with every letter typed into the address.
        let key = {
            let page = tab.view.page();
            let size = (viewport.width, viewport.height, scale);
            let page_at = std::ptr::from_ref::<Page>(&page) as usize;
            (page_at, page.appearance(), scroll.to_bits(), size, bar)
        };
        if self.sheet_key != Some(key) {
            self.sheet = self.page_picture(scroll, scale, viewport);
            if bar {
                self.draw_scrollbar(scroll, content, viewport);
            }
            // A page that moves by itself says so each time, and is painted each time.
            self.sheet_key = (!self.moving).then_some(key);
        }
        let (ground, edge) = self.toolbar.frame_colors();
        let top = (self.top() * scale) as usize;
        let left = (toolbar::INSET * scale) as usize;
        if let Some(below) = self.frame.get_mut(top * width..) {
            below.fill(pack(ground));
        }
        copy_into(&mut self.frame, width, &self.sheet, (left, top));

        let size = (self.sheet.width() as usize, self.sheet.height() as usize);
        round_off(
            &mut self.frame,
            (width, height),
            (left, top),
            size,
            scale,
            (ground, edge),
        );
        // Atlas, on a sheet of its own beside the page.
        if let Some(panel) = &self.panel {
            let page = panel.page();
            let key = (
                page.appearance(),
                panel.scroll().to_bits(),
                scale,
                page.viewport().width,
            );
            let fresh = self
                .panel_picture
                .as_ref()
                .is_none_or(|(own, _)| *own != key);
            if fresh {
                let image = page.render_scaled(panel.scroll(), scale);
                self.panel_picture = Some((key, image));
            }
            drop(page);
            let Some((_, image)) = &self.panel_picture else {
                return;
            };
            let beside = left + ((viewport.width + toolbar::INSET) * scale) as usize;
            copy_into(&mut self.frame, width, image, (beside, top));
            let size = (image.width() as usize, image.height() as usize);
            round_off(
                &mut self.frame,
                (width, height),
                (beside, top),
                size,
                scale,
                (ground, edge),
            );
        }
    }

    /// The page as it shows in the window, scrolled down by `scroll`. A page that scrolls
    /// rigidly is put together from bands painted before, so that scrolling paints only what
    /// comes into view, and in idle moments the band after that.
    fn page_picture(&mut self, scroll: f32, scale: u32, viewport: Viewport) -> Image {
        /// Painted around each band and cut away, so that blurs and shadows meet at the seams.
        const MARGIN: u32 = 48;
        let page = self.tabs[self.active].view.page();
        if !page.scrolls_rigidly() || scroll.fract() != 0.0 || scroll < 0.0 {
            self.tiles = None;
            return page.render_scaled(scroll, scale);
        }
        let band = (viewport.height / 2).max(100);
        let key = (
            std::ptr::from_ref::<Page>(&page) as usize,
            page.appearance(),
            (viewport.width, viewport.height, scale),
        );
        let tiles = self.tiles.get_or_insert_with(|| Tiles {
            key,
            painted: HashMap::new(),
        });
        if tiles.key != key {
            *tiles = Tiles {
                key,
                painted: HashMap::new(),
            };
        }
        let paint = |index: i64| {
            let top = index as f32 * band as f32 - MARGIN as f32;
            let whole = page.render_band(top, band + 2 * MARGIN, scale);
            let mut cut = Image::new(whole.width(), band * scale, [255, 255, 255, 255]);
            let rows = (band * scale) as usize;
            cut.copy_rows(&whole, (MARGIN * scale) as usize, 0, rows);
            cut
        };
        let (first, last) = (
            i64::from(scroll as u32 / band),
            i64::from((scroll as u32 + viewport.height.max(1) - 1) / band),
        );
        let mut fresh = false;
        for index in first..=last {
            if let std::collections::hash_map::Entry::Vacant(entry) = tiles.painted.entry(index) {
                entry.insert(paint(index));
                fresh = true;
            }
        }
        if !fresh {
            let end = page.content_height();
            let ahead = [last + 1, first - 1].into_iter().find(|&index| {
                index >= 0
                    && (index as f32) * (band as f32) < end
                    && !tiles.painted.contains_key(&index)
            });
            if let Some(index) = ahead {
                tiles.painted.insert(index, paint(index));
            }
        }
        tiles
            .painted
            .retain(|&index, _| (first - 2..=last + 2).contains(&index));
        let (width, height) = (viewport.width * scale, viewport.height * scale);
        let mut sheet = std::mem::replace(&mut self.sheet, Image::new(1, 1, [0; 4]));
        if (sheet.width(), sheet.height()) != (width, height) {
            sheet = Image::new(width, height, [255, 255, 255, 255]);
        }
        for index in first..=last {
            let Some(tile) = tiles.painted.get(&index) else {
                continue;
            };
            // Where the band starts, in rows of the sheet, and how much of it is above the top.
            let start = (index * i64::from(band) - scroll as i64) * i64::from(scale);
            let skip = (-start).max(0) as usize;
            let to = start.max(0) as usize;
            sheet.copy_rows(tile, skip, to, (band * scale) as usize - skip);
        }
        sheet
    }

    /// Draws the scroll bar over the right edge of the sheet.
    fn draw_scrollbar(&mut self, scroll: f32, content: f32, viewport: Viewport) {
        const WIDTH: f32 = 6.0;
        const MARGIN: f32 = 3.0;
        const SHORTEST: f32 = 32.0;
        let units = self.scale as f32;
        let room = viewport.height as f32 - 2.0 * MARGIN;
        let length = (room * viewport.height as f32 / content).max(SHORTEST.min(room));
        let travel = (content - viewport.height as f32).max(1.0);
        let top = MARGIN + (room - length) * (scroll / travel).clamp(0.0, 1.0);
        let right = viewport.width as f32 - MARGIN;
        let rect = [right - WIDTH, top, right, top + length].map(|value| value * units);
        let rect = (rect[0], rect[1], rect[2], rect[3]);
        let radii = [(WIDTH / 2.0 * units, WIDTH / 2.0 * units); 4];
        for y in rect.1.floor() as i64..rect.3.ceil() as i64 {
            for x in rect.0.floor() as i64..rect.2.ceil() as i64 {
                let coverage = rounded_rect_coverage(x as f32 + 0.5, y as f32 + 0.5, rect, &radii);
                // A middle grey shows on light pages and dark ones alike.
                let color = [125, 130, 138, 200];
                self.sheet.blend(x, y, color, (coverage * 255.0) as u8);
            }
        }
    }

    fn present(&mut self) -> std::result::Result<(), minifb::Error> {
        let scale = self.scale as usize;
        let (width, height) = (self.size.0 * scale, self.size.1 * scale);
        self.window.update_with_buffer(&self.frame, width, height)
    }

    fn save_frame(&self, path: &std::path::Path) -> Result<()> {
        let width = self.size.0 * self.scale as usize;
        let bytes: Vec<u8> = self
            .frame
            .iter()
            .flat_map(|pixel| {
                let [_, r, g, b] = pixel.to_be_bytes();
                [r, g, b, 255]
            })
            .collect();
        let height = self.frame.len() / width.max(1);
        let mut image = Image::new(width as u32, height as u32, [0, 0, 0, 255]);
        image.copy_rgba(&bytes);
        image.save(path)
    }
}

/// The pixels at the edge of a sheet that its round corners and thin edge touch: where each is
/// in the frame, how much of it the sheet covers and how much the edge does.
type Edge = std::rc::Rc<Vec<(usize, f32, f32)>>;

/// What an edge is worked out for: the frame's size, the sheet's place and size, and the scale.
type EdgeKey = (usize, usize, usize, usize, usize, usize, u32);

/// Rounds off the corners of a sheet drawn in the frame, and draws a thin edge around it. What
/// that touches is worked out once for each place and size, since it is the same every frame.
fn round_off(
    frame: &mut [u32],
    size: (usize, usize),
    place: (usize, usize),
    sheet: (usize, usize),
    scale: u32,
    (ground, edge): ([u8; 3], [u8; 3]),
) {
    thread_local! {
        static KNOWN: std::cell::RefCell<Vec<(EdgeKey, Edge)>> = const { std::cell::RefCell::new(Vec::new()) };
    }
    let key = (size.0, size.1, place.0, place.1, sheet.0, sheet.1, scale);
    let cells = KNOWN.with(|known| {
        let mut known = known.borrow_mut();
        if let Some((_, cells)) = known.iter().find(|(own, _)| *own == key) {
            return std::rc::Rc::clone(cells);
        }
        let cells = std::rc::Rc::new(edge_cells(size, place, sheet, scale));
        // A sheet for the page and one for the panel, in a window or two sizes.
        if known.len() >= 8 {
            known.remove(0);
        }
        known.push((key, std::rc::Rc::clone(&cells)));
        cells
    });
    for &(index, inside, around) in cells.iter() {
        let Some(pixel) = frame.get_mut(index) else {
            continue;
        };
        let [_, r, g, b] = pixel.to_be_bytes();
        let border = mix(ground, edge, around);
        *pixel = pack(mix(border, [r, g, b], inside));
    }
}

/// The pixels a sheet's round corners and thin edge touch.
fn edge_cells(
    (width, height): (usize, usize),
    (left, top): (usize, usize),
    (wide, high): (usize, usize),
    scale: u32,
) -> Vec<(usize, f32, f32)> {
    let units = scale as f32;
    let sheet = (
        left as f32,
        top as f32,
        (left + wide) as f32,
        (top + high) as f32,
    );
    let outside = (
        sheet.0 - units,
        sheet.1 - units,
        sheet.2 + units,
        sheet.3 + units,
    );
    let radii = [(toolbar::RADIUS * units, toolbar::RADIUS * units); 4];
    let outer_radii = radii.map(|(h, v)| (h + units, v + units));
    let reach = (toolbar::RADIUS * units) as usize + 2;
    let (x0, y0) = (
        left.saturating_sub(scale as usize),
        top.saturating_sub(scale as usize),
    );
    let (x1, y1) = (
        (outside.2 as usize).min(width),
        (outside.3 as usize).min(height),
    );
    let mut cells = Vec::new();
    let mut look = |x: usize, y: usize| {
        let (cx, cy) = (x as f32 + 0.5, y as f32 + 0.5);
        let inside = rounded_rect_coverage(cx, cy, sheet, &radii);
        if inside < 1.0 {
            let around = rounded_rect_coverage(cx, cy, outside, &outer_radii);
            cells.push((y * width + x, inside, around));
        }
    };
    for y in y0..y1 {
        let whole_row = y < y0 + reach || y + reach >= y1;
        if whole_row {
            (x0..x1).for_each(|x| look(x, y));
        } else {
            // Away from the corners only the sides are touched.
            (x0..(x0 + reach).min(x1)).for_each(|x| look(x, y));
            (x1.saturating_sub(reach).max(x0 + reach)..x1).for_each(|x| look(x, y));
        }
    }
    cells
}

/// The name this computer goes by, for Atlas to show among the devices signed in.
fn device_name() -> String {
    let output = std::process::Command::new("/usr/sbin/scutil")
        .args(["--get", "ComputerName"])
        .output();
    let name = output
        .ok()
        .and_then(|output| String::from_utf8(output.stdout).ok());
    let name = name
        .map(|name| name.trim().to_owned())
        .filter(|name| !name.is_empty());
    let name = format!("Wavelength on {}", name.as_deref().unwrap_or("a Mac"));
    name.chars().take(60).collect()
}

/// What a key does to text. `system` is the Command key on a Mac.
fn edit_of(key: Key, shift: bool, control: bool, alt: bool, system: bool) -> Option<Edit> {
    let mac = cfg!(target_os = "macos");
    let step = match (mac, control, alt, system) {
        (true, _, _, true) => Step::Line,
        (true, _, true, _) | (false, true, _, _) => Step::Word,
        _ => Step::Character,
    };
    let whole = if mac { system } else { control };
    Some(match key {
        Key::Left => Edit::Move(step, false, shift),
        Key::Right => Edit::Move(step, true, shift),
        Key::Home | Key::End if !mac && control => Edit::Move(Step::Text, key == Key::End, shift),
        Key::Home => Edit::Move(Step::Line, false, shift),
        Key::End => Edit::Move(Step::Line, true, shift),
        Key::Up if whole => Edit::Move(Step::Text, false, shift),
        Key::Down if whole => Edit::Move(Step::Text, true, shift),
        Key::Up => Edit::MoveLine(false, shift),
        Key::Down => Edit::MoveLine(true, shift),
        Key::Backspace => Edit::Delete(step, false),
        Key::Delete => Edit::Delete(step, true),
        Key::A if whole => Edit::SelectAll,
        Key::Z if whole && shift => Edit::Redo,
        Key::Y if !mac && control => Edit::Redo,
        Key::Z if whole => Edit::Undo,
        _ => return None,
    })
}

/// The keys that change what others do.
mod held {
    use minifb::Window;

    /// Whether Shift, Control, Alt and the system's key are held: Command, on a Mac.
    ///
    /// `minifb` does not hear of keys that are let go of after switching to another app, so the
    /// system is asked.
    #[cfg(target_os = "macos")]
    pub fn modifiers(_: &Window) -> (bool, bool, bool, bool) {
        use objc2_app_kit::{NSEvent, NSEventModifierFlags as Flags};
        let flags = NSEvent::modifierFlags_class();
        (
            flags.contains(Flags::Shift),
            flags.contains(Flags::Control),
            flags.contains(Flags::Option),
            flags.contains(Flags::Command),
        )
    }

    /// Whether Shift, Control, Alt and the system's key are held.
    #[cfg(not(target_os = "macos"))]
    pub fn modifiers(window: &Window) -> (bool, bool, bool, bool) {
        use minifb::Key;
        let down = |left, right| window.is_key_down(left) || window.is_key_down(right);
        (
            down(Key::LeftShift, Key::RightShift),
            down(Key::LeftCtrl, Key::RightCtrl),
            down(Key::LeftAlt, Key::RightAlt),
            down(Key::LeftSuper, Key::RightSuper),
        )
    }
}

/// Where the mouse is over the window.
mod cursor {
    use minifb::{MouseMode, Window};

    /// Where the mouse is, in the window's points from its top left corner. With `Discard`,
    /// nowhere when it is outside.
    pub fn position(window: &Window, mode: MouseMode, size: (usize, usize)) -> Option<(f32, f32)> {
        let (x, y) = asked(size).or_else(|| window.get_mouse_pos(MouseMode::Pass))?;
        let outside = x < 0.0 || y < 0.0 || x >= size.0 as f32 || y >= size.1 as f32;
        match mode {
            MouseMode::Discard if outside => None,
            MouseMode::Clamp => Some((
                x.clamp(0.0, size.0.saturating_sub(1) as f32),
                y.clamp(0.0, size.1.saturating_sub(1) as f32),
            )),
            _ => Some((x, y)),
        }
    }

    /// `minifb` measures the mouse from below a title bar even in full screen, where there is
    /// none, so that every click lands above the pointer. The system is asked instead.
    #[cfg(target_os = "macos")]
    fn asked((width, height): (usize, usize)) -> Option<(f32, f32)> {
        use objc2::MainThreadMarker;
        use objc2_app_kit::NSApplication;
        let marker = MainThreadMarker::new()?;
        let windows = NSApplication::sharedApplication(marker).windows();
        for index in 0..windows.count() {
            let window = windows.objectAtIndex(index);
            // What the page is drawn in: below the title bar, or all of the screen in full screen.
            let content = window.contentLayoutRect();
            let (wide, high) = (content.size.width, content.size.height);
            // The window the page is drawn in, rather than a dialog over it.
            if !window.isVisible() || (wide - width as f64).abs() > 1.0 || high < 1.0 {
                continue;
            }
            let point = window.mouseLocationOutsideOfEventStream();
            let down = (content.origin.y + high - point.y) * height as f64 / high;
            return Some(((point.x - content.origin.x) as f32, down as f32));
        }
        None
    }

    #[cfg(not(target_os = "macos"))]
    fn asked(_: (usize, usize)) -> Option<(f32, f32)> {
        None
    }

    /// Tells pages what screen the window is on, where the window is and how large, as the
    /// system has it.
    #[cfg(all(target_os = "macos", feature = "js"))]
    pub fn publish_display((width, _): (usize, usize), scale: u32) {
        use objc2::MainThreadMarker;
        use objc2_app_kit::NSApplication;
        let Some(marker) = MainThreadMarker::new() else {
            return;
        };
        let windows = NSApplication::sharedApplication(marker).windows();
        for index in 0..windows.count() {
            let window = windows.objectAtIndex(index);
            let content = window.contentLayoutRect();
            if !window.isVisible() || (content.size.width - width as f64).abs() > 1.0 {
                continue;
            }
            let Some(screen) = window.screen() else {
                return;
            };
            let (whole, usable, frame) = (screen.frame(), screen.visibleFrame(), window.frame());
            // The system counts up from the bottom of the screen, and pages down from its top.
            let top = |rect: objc2_foundation::NSRect| {
                (whole.origin.y + whole.size.height - (rect.origin.y + rect.size.height)).round()
                    as i32
            };
            let display = crate::script::Display {
                screen: (
                    whole.size.width.round() as u32,
                    whole.size.height.round() as u32,
                ),
                available: (
                    (usable.origin.x - whole.origin.x).round() as i32,
                    top(usable),
                    usable.size.width.round() as u32,
                    usable.size.height.round() as u32,
                ),
                window: (
                    (frame.origin.x - whole.origin.x).round() as i32,
                    top(frame),
                    frame.size.width.round() as u32,
                    frame.size.height.round() as u32,
                ),
                scale,
            };
            if crate::script::display() != Some(display) {
                crate::script::set_display(display);
            }
            return;
        }
    }

    #[cfg(all(not(target_os = "macos"), feature = "js"))]
    pub fn publish_display(_: (usize, usize), _: u32) {}

    /// Where the window goes to fill the screen, but for the menu bar and the Dock: the size of
    /// what it shows, and where that starts from the screen's top left, in points.
    #[cfg(target_os = "macos")]
    pub fn filling() -> Option<((usize, usize), (isize, isize))> {
        use objc2::MainThreadMarker;
        use objc2_app_kit::{NSScreen, NSWindow, NSWindowStyleMask};
        let marker = MainThreadMarker::new()?;
        let screen = NSScreen::mainScreen(marker)?;
        let (whole, usable) = (screen.frame(), screen.visibleFrame());
        let style = NSWindowStyleMask::Titled
            | NSWindowStyleMask::Closable
            | NSWindowStyleMask::Miniaturizable
            | NSWindowStyleMask::Resizable;
        let content = NSWindow::contentRectForFrameRect_styleMask(usable, style, marker);
        // The system counts up from the bottom of the screen; windows are placed from its top.
        let top = whole.origin.y + whole.size.height - (content.origin.y + content.size.height);
        let size = (content.size.width as usize, content.size.height as usize);
        let at = ((content.origin.x - whole.origin.x) as isize, top as isize);
        (size.0 > 0 && size.1 > 0).then_some((size, at))
    }

    #[cfg(not(target_os = "macos"))]
    pub fn filling() -> Option<((usize, usize), (isize, isize))> {
        None
    }
}

/// The shape of the mouse pointer.
mod pointer {
    use crate::engine::style::Pointer;
    use minifb::Window;

    /// Shows a shape. The system forgets it whenever the mouse crosses something of its own,
    /// so it is shown again every time.
    #[cfg(target_os = "macos")]
    #[allow(
        deprecated,
        reason = "what replaces the arrows is not on older systems"
    )]
    pub fn show(window: &mut Window, pointer: Pointer) {
        use objc2_app_kit::NSCursor;
        // Nothing happens while another app is in front. Whether one is cannot be asked of
        // `minifb`, which answers the other way round here.
        let _ = window;
        let cursor = match pointer {
            Pointer::Hand => NSCursor::pointingHandCursor(),
            Pointer::Text => NSCursor::IBeamCursor(),
            Pointer::Cross => NSCursor::crosshairCursor(),
            Pointer::Grab => NSCursor::openHandCursor(),
            Pointer::Grabbing | Pointer::All => NSCursor::closedHandCursor(),
            Pointer::Sideways => NSCursor::resizeLeftRightCursor(),
            Pointer::Upright => NSCursor::resizeUpDownCursor(),
            Pointer::Auto | Pointer::Arrow | Pointer::Hidden => NSCursor::arrowCursor(),
        };
        cursor.set();
    }

    /// Shows a shape.
    #[cfg(not(target_os = "macos"))]
    pub fn show(window: &mut Window, pointer: Pointer) {
        use minifb::CursorStyle;
        window.set_cursor_style(match pointer {
            Pointer::Hand | Pointer::Grab => CursorStyle::OpenHand,
            Pointer::Text => CursorStyle::Ibeam,
            Pointer::Cross => CursorStyle::Crosshair,
            Pointer::Grabbing => CursorStyle::ClosedHand,
            Pointer::Sideways => CursorStyle::ResizeLeftRight,
            Pointer::Upright => CursorStyle::ResizeUpDown,
            Pointer::All => CursorStyle::ResizeAll,
            Pointer::Auto | Pointer::Arrow | Pointer::Hidden => CursorStyle::Arrow,
        });
    }
}

/// The system's clipboard, through the programs that come with it.
mod clipboard {
    use std::io::Write;
    use std::process::{Command, Stdio};

    #[cfg(target_os = "macos")]
    const PROGRAMS: [&[&str]; 2] = [&["pbcopy"], &["pbpaste"]];
    #[cfg(not(target_os = "macos"))]
    const PROGRAMS: [&[&str]; 2] = [
        &["xclip", "-selection", "clipboard"],
        &["xclip", "-selection", "clipboard", "-o"],
    ];

    fn program(words: &[&str]) -> Command {
        let mut command = Command::new(words[0]);
        // Apps are started without a locale, and text would be read as something else.
        command.args(&words[1..]).env("LC_CTYPE", "UTF-8");
        command
    }

    /// Puts text on the clipboard.
    pub fn write(text: &str) {
        let child = program(PROGRAMS[0]).stdin(Stdio::piped()).spawn();
        if let Ok(mut child) = child {
            if let Some(mut input) = child.stdin.take() {
                let _ = input.write_all(text.as_bytes());
            }
            let _ = child.wait();
        }
    }

    /// The text on the clipboard.
    pub fn read() -> Option<String> {
        let output = program(PROGRAMS[1]).stderr(Stdio::null()).output().ok()?;
        let text = String::from_utf8_lossy(&output.stdout).into_owned();
        (output.status.success() && !text.is_empty()).then_some(text)
    }
}

fn pack([r, g, b]: [u8; 3]) -> u32 {
    u32::from_be_bytes([0, r, g, b])
}

fn mix(below: [u8; 3], above: [u8; 3], amount: f32) -> [u8; 3] {
    std::array::from_fn(|index| {
        let (from, to) = (f32::from(below[index]), f32::from(above[index]));
        (from + (to - from) * amount).round() as u8
    })
}

/// Copies a picture into a frame buffer, leaving out what does not fit.
fn copy_into(frame: &mut [u32], width: usize, image: &Image, (left, top): (usize, usize)) {
    let columns = (image.width() as usize).min(width.saturating_sub(left));
    let rows = image.data().chunks_exact(image.width().max(1) as usize * 4);
    for (row, pixels) in rows.enumerate() {
        let start = (top + row) * width + left;
        let Some(target) = frame.get_mut(start..start + columns) else {
            return;
        };
        for (to, from) in target.iter_mut().zip(pixels.chunks_exact(4)) {
            *to = pack([from[0], from[1], from[2]]);
        }
    }
}

/// Copies a picture with round corners over what is in a frame buffer.
fn lay_over(
    frame: &mut [u32],
    width: usize,
    image: &Image,
    (left, top): (usize, usize),
    radius: f32,
) {
    let size = (image.width() as f32, image.height() as f32);
    let rect = (0.0, 0.0, size.0, size.1);
    let radii = [(radius, radius); 4];
    let columns = (image.width() as usize).min(width.saturating_sub(left));
    let rows = image.data().chunks_exact(image.width().max(1) as usize * 4);
    for (row, pixels) in rows.enumerate() {
        let start = (top + row) * width + left;
        let Some(target) = frame.get_mut(start..start + columns) else {
            return;
        };
        // Only the corners are round: everywhere else the picture goes down as it is.
        let near = radius.ceil() as usize + 1;
        let cornered = row < near || row + near >= image.height() as usize;
        for (column, (to, from)) in target.iter_mut().zip(pixels.chunks_exact(4)).enumerate() {
            let above = [from[0], from[1], from[2]];
            if !cornered || (column >= near && column + near < image.width() as usize) {
                *to = pack(above);
                continue;
            }
            let (x, y) = (column as f32 + 0.5, row as f32 + 0.5);
            let inside = rounded_rect_coverage(x, y, rect, &radii);
            let [_, r, g, b] = to.to_be_bytes();
            *to = pack(mix([r, g, b], above, inside));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_picture_laid_over_is_round_only_at_its_corners() {
        let (width, height) = (64_usize, 48_usize);
        let mut image = Image::new(40, 30, [0, 0, 0, 255]);
        for y in 0..30 {
            for x in 0..40 {
                image.blend(x, y, [(x * 6) as u8, (y * 8) as u8, 99, 255], 255);
            }
        }
        let (place, radius) = ((5, 7), 9.5);
        let mut frame = vec![0x0012_3456; width * height];
        lay_over(&mut frame, width, &image, place, radius);
        // Every pixel as it is when the roundness is worked out for each of them.
        let rect = (0.0, 0.0, 40.0, 30.0);
        let radii = [(radius, radius); 4];
        let mut corners = 0;
        for y in 0..30_usize {
            for x in 0..40_usize {
                let inside = rounded_rect_coverage(x as f32 + 0.5, y as f32 + 0.5, rect, &radii);
                let Some([r, g, b, _]) = image.pixel(x as u32, y as u32) else {
                    continue;
                };
                let wanted = pack(mix([0x12, 0x34, 0x56], [r, g, b], inside));
                assert_eq!(
                    frame[(place.1 + y) * width + place.0 + x],
                    wanted,
                    "{x} {y}"
                );
                corners += usize::from(inside < 1.0);
            }
        }
        assert!(corners > 0);
        assert_eq!(frame[0], 0x0012_3456);
    }
}
