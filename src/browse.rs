//! The browser window: its interface on top of a page, both rendered by the engine.
//!
//! This is deliberately small. Loading is synchronous, so the window does not
//! respond while a page and its scripts are being fetched, and there are no bookmarks or text
//! selection yet. History lasts as long as the window is open.

use std::collections::HashMap;
use std::sync::Arc;
use std::sync::mpsc::{self, Receiver, Sender};
use std::time::{Duration, Instant, SystemTime};

use minifb::{CursorStyle, Key, KeyRepeat, MouseButton, MouseMode, Window, WindowOptions};

use crate::engine::raster::rounded_rect_coverage;
use crate::error::{Error, Result};
use crate::image::Image;
use crate::net::{self, Request};
use crate::page::{Page, Viewport};
use crate::pages::{self, Signal};
use crate::profile::{Profile, TabStorage};
use crate::session::{History, Visit};
use crate::toolbar::{self, Action, Toolbar};
use crate::url;
use crate::view::{Outcome, View};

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
const SCROLLBAR_TIME: Duration = Duration::from_millis(900);
const START_URL: &str = "wavelength://start";
const HISTORY_URL: &str = "wavelength://history";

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
}

struct Browser {
    window: Window,
    typed: Receiver<char>,
    size: (usize, usize),
    /// Never empty while the window is open: closing the last tab ends the loop.
    tabs: Vec<Tab>,
    active: usize,
    /// The cookies and storage of this session.
    profile: Arc<Profile>,
    /// Every page loaded in this session, oldest first, shown on the history page.
    visits: Vec<Visit>,
    editing_address: bool,
    /// Whether the next typed character replaces the whole address, as after selecting it all.
    replace_address: bool,
    /// Bytes already fetched, so resizing or going back does not fetch them again.
    cache: HashMap<String, Option<Vec<u8>>>,
    mouse_was_down: bool,
    toolbar: Toolbar,
    dark: bool,
    /// Device pixels to a CSS pixel.
    scale: u32,
    hover: Option<Action>,
    /// When the page last scrolled, while its scroll bar is showing.
    scrolled: Option<Instant>,
    /// The page as it was last drawn.
    sheet: Image,
    frame: Vec<u32>,
    /// Whether the page has to be drawn again.
    dirty: bool,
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
    let size = (1100, 760);
    let options = WindowOptions {
        resize: true,
        ..WindowOptions::default()
    };
    let mut window = Window::new("Wavelength", size.0, size.1, options).map_err(window_error)?;
    window.set_target_fps(60);
    let scale = display_scale();
    let dark = dark_theme();
    let (sender, typed) = mpsc::channel();
    window.set_input_callback(Box::new(Typed(sender)));

    let mut browser = Browser {
        window,
        typed,
        size,
        tabs: Vec::new(),
        active: 0,
        profile: Arc::default(),
        visits: Vec::new(),
        editing_address: false,
        replace_address: false,
        cache: HashMap::from([(pages::FONT_URL.to_owned(), Some(pages::FONT.to_vec()))]),
        mouse_was_down: false,
        toolbar: Toolbar::new(dark),
        dark,
        scale,
        hover: None,
        scrolled: None,
        sheet: Image::new(1, 1, [255, 255, 255, 255]),
        frame: Vec::new(),
        dirty: true,
    };
    if addresses.is_empty() {
        browser.open_tab(START_URL, None);
    }
    for address in addresses {
        browser.open_tab(&url::from_input(address), None);
    }

    let snapshot = std::env::var_os(SNAPSHOT_ENV);
    while browser.window.is_open() && !browser.tabs.is_empty() {
        browser.handle_resize();
        browser.handle_keyboard();
        browser.handle_mouse();
        if browser.tabs.is_empty() {
            break;
        }
        if snapshot.is_some() {
            let patience = std::time::Duration::from_secs(15);
            browser.tab_mut().view.settle(patience);
        }
        browser.run_scripts();
        if browser.tabs.is_empty() {
            break;
        }
        if browser.redraw()? {
            browser.present().map_err(window_error)?;
        } else {
            browser.window.update();
        }
        if let Some(path) = &snapshot {
            return browser.save_frame(std::path::Path::new(path));
        }
    }
    Ok(())
}

fn page_viewport(size: (usize, usize)) -> Viewport {
    Viewport {
        width: (size.0 as u32).saturating_sub(2 * toolbar::INSET).max(1),
        height: (size.1 as u32)
            .saturating_sub(toolbar::HEIGHT + toolbar::INSET)
            .max(1),
    }
}

impl Browser {
    fn tab(&self) -> &Tab {
        &self.tabs[self.active]
    }

    fn tab_mut(&mut self) -> &mut Tab {
        &mut self.tabs[self.active]
    }

    /// Opens a new tab at the end of the strip, switches to it and loads `target`.
    fn open_tab(&mut self, target: &str, initiator: Option<&str>) {
        self.tabs.push(Tab {
            view: View::still(Page::load("", page_viewport(self.size))),
            drawn: 0,
            address: String::new(),
            title: String::new(),
            history: History::default(),
            signal: Signal::Own,
            storage: Arc::default(),
        });
        self.active = self.tabs.len() - 1;
        self.go(Request::get(target), true, initiator);
    }

    /// Closes a tab. Closing the last one leaves no tabs, which ends the session.
    fn close_tab(&mut self, index: usize) {
        if index >= self.tabs.len() {
            return;
        }
        self.tabs.remove(index);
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
        self.active = index;
        self.editing_address = false;
        // The window may have been resized while this tab was in the background.
        let viewport = page_viewport(self.size);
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
    fn load(&mut self, request: Request, initiator: Option<&str>) -> (View, String, Signal) {
        let target = &request.url.clone();
        let viewport = page_viewport(self.size);
        // Work out what to show first: the markup, the address it resolves links against,
        // and the address to display.
        let started = Instant::now();
        let now = SystemTime::now();
        let mut visited = false;
        let mut lost = false;
        let (html, base, shown) = match target.as_str() {
            START_URL => (
                pages::start(&self.visits, now, self.dark),
                START_URL.to_owned(),
                String::new(),
            ),
            HISTORY_URL => (
                pages::history(&self.visits, now, self.dark),
                HISTORY_URL.to_owned(),
                HISTORY_URL.to_owned(),
            ),
            _ => match net::load(request, Some(&self.profile), initiator) {
                Ok(response) => {
                    visited = true;
                    (response.text(), response.url.clone(), response.url)
                }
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
            page.fetch_pictures(&mut self.cache, Some(&profile));
            page
        };
        let page = open();
        let title = page.title().unwrap_or_default();
        let view = if visited {
            // Without working scripts, the page itself is still worth showing.
            let start = View::live(page, &profile, &storage);
            start.unwrap_or_else(|_| View::still(open()))
        } else {
            View::still(page)
        };
        let signal = match (visited, lost) {
            (true, _) => Signal::Took(started.elapsed()),
            (false, true) => Signal::Lost,
            (false, false) => Signal::Own,
        };
        if let Signal::Took(took) = signal {
            self.visits.push(Visit {
                url: shown.clone(),
                title,
                took,
                at: now,
            });
        }
        (view, shown, signal)
    }

    /// Loads `target` in the current tab. `record` adds it to the tab's back and forward list.
    fn navigate(&mut self, target: &str, record: bool) {
        self.go(Request::get(target), record, None);
    }

    /// Loads what the page being shown asked for.
    fn follow(&mut self, request: Request) {
        let from = self.web_address();
        // Pages from the web have no business with files on this computer.
        if from.is_none() || !request.url.starts_with("file:") {
            self.go(request, true, from.as_deref());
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
        let tab = self.tab_mut();
        tab.address = if request.url == START_URL {
            String::new()
        } else {
            request.url.clone()
        };
        tab.signal = Signal::Loading;
        self.editing_address = false;
        // Loading holds the window up, so it says so first.
        if self.redraw().is_ok() {
            let _ = self.present();
        }

        let sends = request.method == "POST";
        let target = request.url.clone();
        let (view, shown_url, signal) = self.load(request, initiator);
        let tab = self.tab_mut();
        if record {
            // Going back to what a form led to only asks for it: nothing is sent twice.
            tab.history.visit(if sends { &shown_url } else { &target });
        }
        tab.title = view.page().title().unwrap_or_else(|| shown_url.clone());
        tab.view = view;
        tab.signal = signal;
        tab.address = shown_url;
        self.update_title();
        self.dirty = true;
    }

    /// Runs what the scripts of every open page have waiting, and shows what they changed.
    fn run_scripts(&mut self) {
        for tab in &mut self.tabs {
            tab.view.turn();
        }
        let (editing, size) = (self.editing_address, self.size);
        let tab = self.tab_mut();
        let (revision, title, address) = {
            let page = tab.view.page();
            let address = page.url().filter(|url| url.starts_with("http"));
            (page.revision(), page.title(), address.map(str::to_owned))
        };
        if revision != tab.drawn {
            tab.drawn = revision;
            let room = tab.view.page().content_height() - page_viewport(size).height as f32;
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
            self.tab_mut().view.resize(page_viewport(size));
            self.scroll_by(0.0);
            self.dirty = true;
        }
    }

    fn scroll_by(&mut self, delta: f32) {
        let view_height = page_viewport(self.size).height as f32;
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
    fn edit_text(&mut self, edit: impl FnOnce(&mut String)) {
        let (editing, replace) = (self.editing_address, self.replace_address);
        let tab = self.tab_mut();
        if editing {
            if replace {
                tab.address.clear();
            }
            edit(&mut tab.address);
            self.replace_address = false;
            self.dirty = true;
        } else {
            tab.view.edit(edit);
            self.dirty = true;
        }
    }

    fn focus_address(&mut self) {
        self.tab_mut().view.blur();
        self.editing_address = true;
        self.replace_address = true;
        self.dirty = true;
    }

    fn handle_keyboard(&mut self) {
        let command = [
            Key::LeftSuper,
            Key::RightSuper,
            Key::LeftCtrl,
            Key::RightCtrl,
        ]
        .into_iter()
        .any(|key| self.window.is_key_down(key));
        let typed: Vec<char> = self.typed.try_iter().collect();
        if !command {
            for character in typed {
                if self.press(character.encode_utf8(&mut [0; 4])) {
                    self.edit_text(|text| text.push(character));
                }
            }
        }

        let page_height = page_viewport(self.size).height as f32;
        for key in self.window.get_keys_pressed(KeyRepeat::Yes) {
            if self.tabs.is_empty() {
                return;
            }
            let typing = self.editing_address || self.tab().view.is_typing();
            let name = match key {
                Key::Backspace => "Backspace",
                Key::Enter | Key::NumPadEnter => "Enter",
                Key::Escape => "Escape",
                Key::Tab => "Tab",
                Key::Down => "ArrowDown",
                Key::Up => "ArrowUp",
                Key::Left => "ArrowLeft",
                Key::Right => "ArrowRight",
                _ => "",
            };
            if !command && !name.is_empty() && !self.press(name) {
                self.dirty = true;
                continue;
            }
            match key {
                Key::T if command => {
                    self.open_tab(START_URL, None);
                    self.focus_address();
                }
                Key::W if command => self.close_tab(self.active),
                Key::Tab if command => self.switch_tab((self.active + 1) % self.tabs.len()),
                Key::L if command => self.focus_address(),
                Key::R if command => self.reload(),
                Key::Y if command => self.navigate(HISTORY_URL, true),
                Key::LeftBracket if command => self.go_back(),
                Key::RightBracket if command => self.go_forward(),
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
                Key::Backspace => self.edit_text(|text| {
                    text.pop();
                }),
                Key::Enter | Key::NumPadEnter => self.submit(),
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
                Key::Down => self.scroll_by(LINE_SCROLL),
                Key::Up => self.scroll_by(-LINE_SCROLL),
                Key::PageDown => self.scroll_by(page_height * 0.9),
                Key::PageUp => self.scroll_by(-page_height * 0.9),
                Key::Space if !typing => self.scroll_by(page_height * 0.9),
                Key::Home if !typing => self.scroll_by(f32::NEG_INFINITY),
                Key::End if !typing => self.scroll_by(f32::INFINITY),
                _ => {}
            }
        }
    }

    /// Offers a key to the page, unless it is meant for the address bar.
    /// Returns whether the browser should still act on it.
    fn press(&mut self, key: &str) -> bool {
        self.editing_address || self.tab_mut().view.key(key)
    }

    /// Enter was pressed: load the typed address, or submit the form around the focused field.
    fn submit(&mut self) {
        if self.editing_address {
            let target = url::from_input(&self.tab().address);
            self.navigate(&target, true);
        } else {
            if self.tab().view.is_multiline() {
                self.edit_text(|text| text.push('\n'));
            } else if let Some(target) = self.tab().view.submit() {
                self.follow(target);
            }
        }
    }

    fn handle_mouse(&mut self) {
        if let Some((_, vertical)) = self.window.get_scroll_wheel() {
            self.scroll_by(-vertical * WHEEL_SCROLL);
        }
        let down = self.window.get_mouse_down(MouseButton::Left);
        let pressed = down && !self.mouse_was_down;
        self.mouse_was_down = down;
        let position = self.window.get_mouse_pos(MouseMode::Discard);
        let top = toolbar::HEIGHT as f32;
        let on_page = position
            .map(|(x, y)| (x - toolbar::INSET as f32, y - top))
            .filter(|&(x, y)| {
                let viewport = page_viewport(self.size);
                x >= 0.0 && y >= 0.0 && x < viewport.width as f32 && y < viewport.height as f32
            });
        self.hover = position
            .filter(|&(_, y)| y < top)
            .and_then(|(x, y)| self.toolbar.action_at(x, y));
        self.window
            .set_cursor_style(if self.hover == Some(Action::Address) {
                CursorStyle::Ibeam
            } else {
                CursorStyle::Arrow
            });
        if !pressed {
            return;
        }
        if let Some((x, y)) = on_page {
            self.click_page(x, y);
        } else if let Some(action) = self.hover {
            self.act(action);
        } else {
            self.editing_address = false;
        }
    }

    fn act(&mut self, action: Action) {
        match action {
            Action::Tab(index) => self.switch_tab(index),
            Action::Close(index) => self.close_tab(index),
            Action::NewTab => {
                self.open_tab(START_URL, None);
                self.focus_address();
            }
            Action::Back => self.go_back(),
            Action::Forward => self.go_forward(),
            Action::Reload => self.reload(),
            // A second click on an address being edited keeps what was typed.
            Action::Address if self.editing_address => self.replace_address = false,
            Action::Address => self.focus_address(),
            Action::History => self.navigate(HISTORY_URL, true),
        }
    }

    /// A click on the page, in viewport coordinates.
    fn click_page(&mut self, x: f32, y: f32) {
        let new_tab =
            self.window.is_key_down(Key::LeftSuper) || self.window.is_key_down(Key::RightSuper);
        self.editing_address = false;
        self.dirty = true;
        match self.tab_mut().view.click(x, y) {
            Outcome::Handled => {}
            Outcome::Link(target) if new_tab => {
                let from = self.web_address();
                if from.is_none() || !target.starts_with("file:") {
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
        let (editing, selected) = (self.editing_address, self.replace_address);
        let tab = self.tab_mut();
        let can_go_back = tab.history.can_go_back() || tab.view.can_travel(-1);
        let can_go_forward = tab.history.can_go_forward() || tab.view.can_travel(1);
        let address = tab.address.clone();
        toolbar::State {
            width: self.size.0 as u32,
            tabs: self
                .tabs
                .iter()
                .map(|tab| toolbar::Tab {
                    title: tab.title.clone(),
                    signal: tab.signal,
                })
                .collect(),
            active: self.active,
            address,
            editing,
            selected: editing && selected,
            can_go_back,
            can_go_forward,
            hover,
            pressed,
        }
    }

    /// Brings the frame buffer up to date. Returns whether it changed.
    fn redraw(&mut self) -> Result<bool> {
        let state = self.toolbar_state();
        let toolbar_changed = self.toolbar.show(state)?;
        if let Some(when) = self.scrolled
            && when.elapsed() > SCROLLBAR_TIME
        {
            self.scrolled = None;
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
            self.dirty = false;
        }
        Ok(changed)
    }

    /// Draws the page on its sheet, with the frame around it.
    fn draw_sheet(&mut self, width: usize, height: usize) {
        let (scale, viewport) = (self.scale, page_viewport(self.size));
        let tab = &self.tabs[self.active];
        let (scroll, content) = (tab.view.scroll(), tab.view.page().content_height());
        self.sheet = tab.view.page().render_scaled(scroll, scale);
        if self.scrolled.is_some() && content > viewport.height as f32 {
            self.draw_scrollbar(scroll, content, viewport);
        }
        let (ground, edge) = self.toolbar.frame_colors();
        let top = (toolbar::HEIGHT * scale) as usize;
        let left = (toolbar::INSET * scale) as usize;
        if let Some(below) = self.frame.get_mut(top * width..) {
            below.fill(pack(ground));
        }
        copy_into(&mut self.frame, width, &self.sheet, (left, top));

        // The corners are rounded off and a thin edge drawn around the outside.
        let units = scale as f32;
        let sheet = (
            left as f32,
            top as f32,
            left as f32 + self.sheet.width() as f32,
            top as f32 + self.sheet.height() as f32,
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
        let (x0, y0) = (left - scale as usize, top - scale as usize);
        let (x1, y1) = (
            (outside.2 as usize).min(width),
            (outside.3 as usize).min(height),
        );
        for y in y0..y1 {
            let whole_row = y < y0 + reach || y + reach >= y1;
            for x in x0..x1 {
                let near = x < x0 + reach || x + reach >= x1;
                if !near && !whole_row {
                    continue;
                }
                let (cx, cy) = (x as f32 + 0.5, y as f32 + 0.5);
                let inside = rounded_rect_coverage(cx, cy, sheet, &radii);
                if inside >= 1.0 {
                    continue;
                }
                let around = rounded_rect_coverage(cx, cy, outside, &outer_radii);
                let pixel = &mut self.frame[y * width + x];
                let [_, r, g, b] = pixel.to_be_bytes();
                let border = mix(ground, edge, around);
                *pixel = pack(mix(border, [r, g, b], inside));
            }
        }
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
