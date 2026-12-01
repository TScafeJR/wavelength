//! The settings as a window of the system's own, where there is one: a pane for each kind of
//! setting under a row of icons, as other programs on the computer have it.
//!
//! Nothing here is told when a control changes. The window is asked what its controls show each
//! time the browser turns, and what differs from before is what people changed.

use crate::settings::{Search, Settings, Step, Theme};

/// The number of the menu's entry that opens the settings.
pub const MENU: usize = 1;

/// What the settings window shows.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Chosen {
    /// Which of [`Theme::ALL`] is chosen.
    pub theme: usize,
    /// Which of [`Search::ALL`] is chosen.
    pub search: usize,
    /// The address new tabs open on, or an empty string for the start page.
    pub home: String,
    /// The folder downloads go to, as people write it.
    pub downloads: String,
    /// Whether the bookmarks bar is shown when there is something on it.
    pub bar: bool,
    /// Whether pages may run scripts.
    pub scripts: bool,
    /// Whether the pages that were visited are remembered.
    pub history: bool,
    /// Whether letters move through pages as they do in Vim.
    pub vim: bool,
    /// Which of [`Step::ALL`] is chosen.
    pub scroll: usize,
    /// The letters put over links, or an empty string for the usual ones.
    pub hints: String,
}

impl Chosen {
    /// What is chosen now.
    pub fn of(settings: &Settings, bar: bool) -> Self {
        let usual = crate::disk::downloads().map(|folder| crate::disk::shown(&folder));
        let chosen = settings.downloads_folder();
        let chosen = chosen.map(|folder| crate::disk::shown(&folder));
        Self {
            theme: Theme::ALL
                .iter()
                .position(|(theme, ..)| *theme == settings.theme)
                .unwrap_or_default(),
            search: Search::ALL
                .iter()
                .position(|(search, ..)| *search == settings.search)
                .unwrap_or_default(),
            home: settings.home.clone(),
            downloads: chosen.or(usual).unwrap_or_default(),
            bar,
            scripts: !settings.no_scripts,
            history: !settings.no_history,
            vim: settings.vim,
            scroll: Step::ALL
                .iter()
                .position(|(step, ..)| *step == settings.scroll)
                .unwrap_or_default(),
            hints: settings.hints.clone(),
        }
    }
}

/// Something people did in the settings window.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Asked {
    /// Changed a setting, by the name and value it is kept with.
    Set(&'static str, String),
    /// Showed or hid the bookmarks bar.
    Bar(bool),
    /// Asked to forget all pages that were visited, and said they were sure.
    Forget,
    /// Asked to remove the cookies and storage of all sites, and said they were sure.
    SignOut,
}

/// What changed between what the window showed and what it shows now.
fn changes(before: &Chosen, now: &Chosen) -> Vec<Asked> {
    let on = |on: bool| if on { "on" } else { "off" }.to_owned();
    let mut asked = Vec::new();
    if now.theme != before.theme
        && let Some((_, kept, _)) = Theme::ALL.get(now.theme)
    {
        asked.push(Asked::Set("theme", (*kept).to_owned()));
    }
    if now.search != before.search
        && let Some((_, kept, _)) = Search::ALL.get(now.search)
    {
        asked.push(Asked::Set("search", (*kept).to_owned()));
    }
    if now.home != before.home {
        asked.push(Asked::Set("home", now.home.clone()));
    }
    if now.downloads != before.downloads {
        asked.push(Asked::Set("downloads", now.downloads.clone()));
    }
    if now.bar != before.bar {
        asked.push(Asked::Bar(now.bar));
    }
    if now.scripts != before.scripts {
        asked.push(Asked::Set("scripts", on(now.scripts)));
    }
    if now.history != before.history {
        asked.push(Asked::Set("history", on(now.history)));
    }
    if now.vim != before.vim {
        asked.push(Asked::Set("vim", on(now.vim)));
    }
    if now.scroll != before.scroll
        && let Some((_, kept, _)) = Step::ALL.get(now.scroll)
    {
        asked.push(Asked::Set("scroll", (*kept).to_owned()));
    }
    if now.hints != before.hints {
        asked.push(Asked::Set("hints", now.hints.clone()));
    }
    asked
}

/// The settings window, once it has been asked for.
#[derive(Default)]
pub struct Preferences {
    window: Option<system::Window>,
    /// What the window showed when it was last looked at.
    shown: Chosen,
}

impl Preferences {
    /// Puts an entry that opens the settings in the program's menu, if it has one.
    pub fn add_menu(window: &mut minifb::Window) {
        system::add_menu(window);
    }

    /// Shows the window, in front. Returns whether there is such a window on this system.
    pub fn show(&mut self, now: &Chosen) -> bool {
        if self.window.is_none() {
            self.window = system::Window::new(cfg!(feature = "js"));
        }
        let Some(window) = &self.window else {
            return false;
        };
        window.set(now);
        self.shown = now.clone();
        window.show();
        true
    }

    /// Looks at the window: takes what people changed in it, and shows in it what changed
    /// elsewhere. `now` is what is chosen at the moment, which is only asked for while the
    /// window is open.
    pub fn turn(&mut self, now: impl FnOnce() -> Chosen) -> Vec<Asked> {
        let Some(window) = self.window.as_ref().filter(|window| window.is_open()) else {
            return Vec::new();
        };
        let now = &now();
        window.close_on_keys();
        let mut asked = window.pressed();
        let read = window.read(&self.shown);
        asked.extend(changes(&self.shown, &read));
        if asked.is_empty() && *now != self.shown {
            // Changed elsewhere: by a key, another window, or the page of settings.
            window.set(now);
            self.shown = now.clone();
        } else {
            self.shown = read;
        }
        asked
    }
}

#[cfg(target_os = "macos")]
mod system {
    use std::cell::{Cell, RefCell};
    use std::time::{Duration, Instant};

    use objc2::MainThreadMarker;
    use objc2::rc::Retained;
    use objc2_app_kit::{
        NSAlert, NSAlertFirstButtonReturn, NSApplication, NSBezelStyle, NSButton, NSButtonType,
        NSColor, NSControlStateValueOff, NSControlStateValueOn, NSEventModifierFlags, NSEventType,
        NSFont, NSGridCellPlacement, NSGridRowAlignment, NSGridView, NSImage, NSMenuItem,
        NSModalResponseOK, NSOpenPanel, NSPopUpButton, NSStackView, NSStackViewGravity,
        NSTabViewController, NSTabViewControllerTabStyle, NSTabViewItem, NSTextField,
        NSUserInterfaceLayoutOrientation, NSView, NSViewController, NSWindow, NSWindowStyleMask,
    };
    use objc2_foundation::{NSArray, NSEdgeInsets, NSSize, NSString};

    use super::{Asked, Chosen, MENU};
    use crate::settings::{Search, Step, Theme};

    /// How long after the last key what was typed is taken.
    const TYPING: Duration = Duration::from_millis(900);
    /// The size of every pane, so that the window keeps its size between them.
    const PANE: NSSize = NSSize {
        width: 560.0,
        height: 250.0,
    };
    /// The width of the controls.
    const CONTROLS: f64 = 280.0;
    /// The codes of the keys that close the window: W with Command, and Escape.
    const KEY_W: u16 = 13;
    const KEY_ESCAPE: u16 = 53;

    fn text(text: &str) -> Retained<NSString> {
        NSString::from_str(text)
    }

    fn symbol(name: &str, about: &str) -> Option<Retained<NSImage>> {
        NSImage::imageWithSystemSymbolName_accessibilityDescription(&text(name), Some(&text(about)))
    }

    /// Puts "Settings…" where programs have it: in the menu with the program's name. The
    /// window toolkit makes the entry, which it then tells of, and it is moved from the menu
    /// the toolkit put it in.
    pub fn add_menu(window: &mut minifb::Window) {
        let Some(mtm) = MainThreadMarker::new() else {
            return;
        };
        let Ok(mut menu) = minifb::Menu::new("Settings") else {
            return;
        };
        menu.add_item("Settings…", MENU)
            .shortcut(minifb::Key::Comma, minifb::MENU_KEY_CTRL)
            .build();
        let bar = NSApplication::sharedApplication(mtm).mainMenu();
        let before = bar.as_ref().map_or(0, |bar| bar.numberOfItems());
        window.add_menu(&menu);
        let Some(bar) = bar.filter(|bar| bar.numberOfItems() == before + 1 && before > 0) else {
            return;
        };
        let (Some(added), Some(first)) = (bar.itemAtIndex(before), bar.itemAtIndex(0)) else {
            return;
        };
        let (Some(from), Some(to)) = (added.submenu(), first.submenu()) else {
            return;
        };
        let Some(entry) = from.itemAtIndex(0) else {
            return;
        };
        from.removeItem(&entry);
        entry.setImage(symbol("gearshape", "Settings").as_deref());
        // After "About" and the line under it.
        let at = to.numberOfItems().min(2);
        // Enabled whichever window is in front, as the others in this menu are anyway.
        to.setAutoenablesItems(false);
        to.insertItem_atIndex(&entry, at);
        to.insertItem_atIndex(&NSMenuItem::separatorItem(mtm), at + 1);
        bar.removeItem(&added);
    }

    /// The settings window and the controls in it.
    pub struct Window {
        window: Retained<NSWindow>,
        theme: Retained<NSPopUpButton>,
        search: Retained<NSPopUpButton>,
        home: Retained<NSTextField>,
        downloads: Retained<NSPopUpButton>,
        bar: Retained<NSButton>,
        scripts: Option<Retained<NSButton>>,
        history: Retained<NSButton>,
        forget: Retained<NSButton>,
        sign_out: Retained<NSButton>,
        vim: Retained<NSButton>,
        scroll: Retained<NSPopUpButton>,
        hints: Retained<NSTextField>,
        /// What is being typed for the home page and for the letters, and when it last changed.
        typing: RefCell<Option<(String, Instant)>>,
        typing_hints: RefCell<Option<(String, Instant)>>,
        /// The folder that was chosen since the controls were last read.
        folder: RefCell<Option<String>>,
        /// When the key that last closed the window was pressed.
        closed_by: Cell<f64>,
    }

    fn label(what: &str, mtm: MainThreadMarker) -> Retained<NSView> {
        let label = NSTextField::labelWithString(&text(what), mtm);
        Retained::into_super(Retained::into_super(label))
    }

    fn view_of_button(button: &Retained<NSButton>) -> Retained<NSView> {
        Retained::into_super(Retained::into_super(Retained::clone(button)))
    }

    fn view_of_menu(menu: &Retained<NSPopUpButton>) -> Retained<NSView> {
        view_of_button(&Retained::into_super(Retained::clone(menu)))
    }

    fn checkbox(title: &str, mtm: MainThreadMarker) -> Retained<NSButton> {
        let button = NSButton::new(mtm);
        button.setButtonType(NSButtonType::Switch);
        button.setTitle(&text(title));
        button
    }

    /// A button that stays pressed until it is looked at, which is how it is known of.
    fn button(title: &str, mtm: MainThreadMarker) -> Retained<NSButton> {
        let button = NSButton::new(mtm);
        button.setButtonType(NSButtonType::PushOnPushOff);
        button.setBezelStyle(NSBezelStyle::Push);
        button.setTitle(&text(title));
        button
    }

    fn choices(labels: &[&str], mtm: MainThreadMarker) -> Retained<NSPopUpButton> {
        let menu = NSPopUpButton::new(mtm);
        for label in labels {
            menu.addItemWithTitle(&text(label));
        }
        menu
    }

    /// Whether a button that stays pressed was, which lets it go.
    fn take(button: &NSButton) -> bool {
        let pressed = button.state() == NSControlStateValueOn;
        if pressed {
            button.setState(NSControlStateValueOff);
        }
        pressed
    }

    /// Asks whether people are sure. Returns whether they are.
    fn sure(title: &str, about: &str, yes: &str, mtm: MainThreadMarker) -> bool {
        let alert = NSAlert::new(mtm);
        alert.setMessageText(&text(title));
        alert.setInformativeText(&text(about));
        alert.addButtonWithTitle(&text(yes));
        alert.addButtonWithTitle(&text("Cancel"));
        alert.runModal() == NSAlertFirstButtonReturn
    }

    /// One pane: rows of what a control is for and the control, under an icon of the window.
    /// A control either fills its column or takes the room it needs.
    fn pane(
        name: &str,
        icon: &str,
        rows: &[(&str, Retained<NSView>, bool)],
        mtm: MainThreadMarker,
    ) -> Retained<NSTabViewItem> {
        let views: Vec<Retained<NSArray<NSView>>> = rows
            .iter()
            .map(|(what, control, _)| {
                NSArray::from_retained_slice(&[label(what, mtm), Retained::clone(control)])
            })
            .collect();
        let grid = NSGridView::gridViewWithViews(&NSArray::from_retained_slice(&views), mtm);
        for (_, control, fills) in rows {
            if let Some(cell) = grid.cellForView(control).filter(|_| *fills) {
                cell.setXPlacement(NSGridCellPlacement::Fill);
            }
        }
        grid.setRowSpacing(12.0);
        grid.setColumnSpacing(10.0);
        grid.setRowAlignment(NSGridRowAlignment::FirstBaseline);
        grid.columnAtIndex(0)
            .setXPlacement(NSGridCellPlacement::Trailing);
        let controls = grid.columnAtIndex(1);
        controls.setXPlacement(NSGridCellPlacement::Leading);
        controls.setWidth(CONTROLS);
        let stack = NSStackView::new(mtm);
        stack.setOrientation(NSUserInterfaceLayoutOrientation::Vertical);
        stack.setEdgeInsets(NSEdgeInsets {
            top: 24.0,
            left: 24.0,
            bottom: 24.0,
            right: 24.0,
        });
        stack.addView_inGravity(&grid, NSStackViewGravity::Top);
        let controller = NSViewController::new(mtm);
        controller.setView(&stack);
        controller.setTitle(Some(&text(name)));
        controller.setPreferredContentSize(PANE);
        let item = NSTabViewItem::tabViewItemWithViewController(&controller);
        item.setLabel(&text(name));
        item.setImage(symbol(icon, name).as_deref());
        item
    }

    impl Window {
        /// Makes the window, without showing it. `scripts` is whether pages can run any.
        pub fn new(scripts: bool) -> Option<Self> {
            let mtm = MainThreadMarker::new()?;
            let theme = choices(&Theme::ALL.map(|(.., label)| label), mtm);
            let search = choices(&Search::ALL.map(|(.., label)| label), mtm);
            let home = NSTextField::new(mtm);
            home.setPlaceholderString(Some(&text("Start page")));
            let downloads = choices(&["", "Other…"], mtm);
            let bar = checkbox("Show the bookmarks bar", mtm);
            let history = checkbox("Remember the pages I visit", mtm);
            let scripts = scripts.then(|| checkbox("Let pages run JavaScript", mtm));
            let forget = button("Forget History…", mtm);
            let sign_out = button("Sign Out Everywhere…", mtm);

            let scroll = choices(&Step::ALL.map(|(.., label)| label), mtm);
            let field: Retained<NSView> =
                Retained::into_super(Retained::into_super(Retained::clone(&home)));
            let general = pane(
                "General",
                "gearshape",
                &[
                    ("New tabs open:", field, true),
                    ("Search with:", view_of_menu(&search), false),
                    ("Save files in:", view_of_menu(&downloads), true),
                    ("Scroll step:", view_of_menu(&scroll), false),
                ],
                mtm,
            );
            let appearance = pane(
                "Appearance",
                "paintbrush",
                &[
                    ("Theme:", view_of_menu(&theme), false),
                    ("Bookmarks:", view_of_button(&bar), false),
                ],
                mtm,
            );
            let mut rows = vec![("History:", view_of_button(&history), false)];
            rows.push(("", view_of_button(&forget), false));
            if let Some(scripts) = &scripts {
                rows.push(("Pages:", view_of_button(scripts), false));
            }
            rows.push(("Site data:", view_of_button(&sign_out), false));
            let privacy = pane("Privacy", "hand.raised", &rows, mtm);

            let vim = checkbox("Move through pages with Vim keys", mtm);
            let hints = NSTextField::new(mtm);
            hints.setPlaceholderString(Some(&text(crate::vim::LETTERS)));
            let help = NSTextField::wrappingLabelWithString(&text(crate::vim::BRIEF), mtm);
            help.setTextColor(Some(&NSColor::secondaryLabelColor()));
            help.setFont(Some(&NSFont::systemFontOfSize(11.0)));
            let letters: Retained<NSView> =
                Retained::into_super(Retained::into_super(Retained::clone(&hints)));
            let note = NSTextField::wrappingLabelWithString(
                &text("Still being tried out. These may change or go away."),
                mtm,
            );
            note.setTextColor(Some(&NSColor::secondaryLabelColor()));
            let experimental = pane(
                "Experimental",
                "flask",
                &[
                    ("", Retained::into_super(Retained::into_super(note)), true),
                    ("Vim:", view_of_button(&vim), false),
                    ("Link letters:", letters, true),
                    (
                        "Keys:",
                        Retained::into_super(Retained::into_super(help)),
                        true,
                    ),
                ],
                mtm,
            );

            let tabs = NSTabViewController::new(mtm);
            tabs.setTabStyle(NSTabViewControllerTabStyle::Toolbar);
            for item in [general, appearance, privacy, experimental] {
                tabs.addTabViewItem(&item);
            }
            let window = NSWindow::windowWithContentViewController(&tabs);
            window.setStyleMask(NSWindowStyleMask::Titled | NSWindowStyleMask::Closable);
            window.setTitle(&text("Settings"));
            window.center();
            Some(Self {
                window,
                theme,
                search,
                home,
                downloads,
                bar,
                scripts,
                history,
                forget,
                sign_out,
                vim,
                scroll,
                hints,
                typing_hints: RefCell::new(None),
                typing: RefCell::new(None),
                folder: RefCell::new(None),
                closed_by: Cell::new(0.0),
            })
        }

        /// Shows the window in front of the others.
        pub fn show(&self) {
            if let Some(mtm) = MainThreadMarker::new() {
                NSApplication::sharedApplication(mtm).activate();
            }
            self.window.makeKeyAndOrderFront(None);
        }

        /// Whether the window is there to be seen.
        pub fn is_open(&self) -> bool {
            self.window.isVisible()
        }

        /// Closes the window when the keys that close windows are pressed in it.
        pub fn close_on_keys(&self) {
            let Some(mtm) = MainThreadMarker::new().filter(|_| self.window.isKeyWindow()) else {
                return;
            };
            let Some(event) = NSApplication::sharedApplication(mtm).currentEvent() else {
                return;
            };
            if event.r#type() != NSEventType::KeyDown || event.timestamp() == self.closed_by.get() {
                return;
            }
            let command = event
                .modifierFlags()
                .contains(NSEventModifierFlags::Command);
            if (event.keyCode() == KEY_W && command) || event.keyCode() == KEY_ESCAPE {
                self.closed_by.set(event.timestamp());
                self.window.close();
            }
        }

        /// Puts what is chosen in the controls.
        pub fn set(&self, now: &Chosen) {
            let state = |on: bool| match on {
                true => NSControlStateValueOn,
                false => NSControlStateValueOff,
            };
            self.theme.selectItemAtIndex(now.theme as isize);
            self.search.selectItemAtIndex(now.search as isize);
            self.home.setStringValue(&text(&now.home));
            *self.typing.borrow_mut() = None;
            if let Some(item) = self.downloads.itemAtIndex(0) {
                item.setTitle(&text(&now.downloads));
                item.setImage(symbol("folder", "Folder").as_deref());
            }
            self.downloads.selectItemAtIndex(0);
            self.vim.setState(state(now.vim));
            self.scroll.selectItemAtIndex(now.scroll as isize);
            self.hints.setStringValue(&text(&now.hints));
            *self.typing_hints.borrow_mut() = None;
            self.bar.setState(state(now.bar));
            self.history.setState(state(now.history));
            if let Some(scripts) = &self.scripts {
                scripts.setState(state(now.scripts));
            }
        }

        /// What the controls show, given what they showed before. What is typed is only taken
        /// once it has been left alone for a moment, or the window is no longer typed in.
        pub fn read(&self, before: &Chosen) -> Chosen {
            let on = |button: &NSButton| button.state() == NSControlStateValueOn;
            let index = |menu: &NSPopUpButton| usize::try_from(menu.indexOfSelectedItem()).ok();
            let home = self.typed(&self.home, &self.typing, &before.home);
            let hints = self.typed(&self.hints, &self.typing_hints, &before.hints);
            if self.downloads.indexOfSelectedItem() != 0 {
                self.downloads.selectItemAtIndex(0);
                *self.folder.borrow_mut() = self.choose_folder();
            }
            let downloads = self.folder.borrow_mut().take();
            Chosen {
                theme: index(&self.theme).unwrap_or(before.theme),
                search: index(&self.search).unwrap_or(before.search),
                home,
                downloads: downloads.unwrap_or_else(|| before.downloads.clone()),
                bar: on(&self.bar),
                scripts: self.scripts.as_deref().map_or(before.scripts, on),
                history: on(&self.history),
                vim: on(&self.vim),
                scroll: index(&self.scroll).unwrap_or(before.scroll),
                hints,
            }
        }

        /// What a field holds, given what it held before. What is typed is only taken once it
        /// has been left alone for a moment, or the window is no longer typed in.
        fn typed(
            &self,
            field: &NSTextField,
            typing: &RefCell<Option<(String, Instant)>>,
            before: &str,
        ) -> String {
            let typed = field.stringValue().to_string();
            let mut typing = typing.borrow_mut();
            match typing.as_ref() {
                _ if typed == before => {
                    *typing = None;
                    typed
                }
                Some((last, since))
                    if *last == typed
                        && (since.elapsed() >= TYPING || !self.window.isKeyWindow()) =>
                {
                    *typing = None;
                    typed
                }
                Some((last, _)) if *last == typed => before.to_owned(),
                _ => {
                    *typing = Some((typed, Instant::now()));
                    before.to_owned()
                }
            }
        }

        /// Asks for a folder. Returns it as people write it, if one was chosen.
        fn choose_folder(&self) -> Option<String> {
            let mtm = MainThreadMarker::new()?;
            let panel = NSOpenPanel::openPanel(mtm);
            panel.setCanChooseFiles(false);
            panel.setCanChooseDirectories(true);
            panel.setCanCreateDirectories(true);
            panel.setAllowsMultipleSelection(false);
            panel.setPrompt(Some(&text("Choose")));
            if panel.runModal() != NSModalResponseOK {
                return None;
            }
            let path = panel.URLs().firstObject()?.path()?.to_string();
            Some(crate::disk::shown(std::path::Path::new(&path)))
        }

        /// What was asked for with the buttons, once people said they were sure.
        pub fn pressed(&self) -> Vec<Asked> {
            let mut asked = Vec::new();
            let Some(mtm) = MainThreadMarker::new() else {
                return asked;
            };
            if take(&self.forget)
                && sure(
                    "Forget all history?",
                    "The pages you visited will no longer be offered while you type an address. \
                     Bookmarks are kept.",
                    "Forget",
                    mtm,
                )
            {
                asked.push(Asked::Forget);
            }
            if take(&self.sign_out)
                && sure(
                    "Sign out everywhere?",
                    "The cookies and storage of every site are removed from this computer.",
                    "Sign Out",
                    mtm,
                )
            {
                asked.push(Asked::SignOut);
            }
            asked
        }
    }
}

#[cfg(not(target_os = "macos"))]
mod system {
    use super::{Asked, Chosen};

    pub fn add_menu(_: &mut minifb::Window) {}

    /// There is no such window here: the settings are a page.
    pub struct Window;

    impl Window {
        pub fn new(_: bool) -> Option<Self> {
            None
        }

        pub fn show(&self) {}

        pub fn is_open(&self) -> bool {
            false
        }

        pub fn close_on_keys(&self) {}

        pub fn set(&self, _: &Chosen) {}

        pub fn read(&self, before: &Chosen) -> Chosen {
            before.clone()
        }

        pub fn pressed(&self) -> Vec<Asked> {
            Vec::new()
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_differs_is_what_was_changed() {
        let settings = Settings::at(None);
        let before = Chosen::of(&settings, true);
        assert_eq!((before.theme, before.search), (0, 0));
        assert!(before.scripts && before.history && before.home.is_empty());
        assert_eq!(changes(&before, &before), []);
        let now = Chosen {
            theme: 2,
            search: 3,
            home: "example.com".to_owned(),
            bar: false,
            history: false,
            ..before.clone()
        };
        assert_eq!(
            changes(&before, &now),
            [
                Asked::Set("theme", "dark".to_owned()),
                Asked::Set("search", "off".to_owned()),
                Asked::Set("home", "example.com".to_owned()),
                Asked::Bar(false),
                Asked::Set("history", "off".to_owned()),
            ]
        );
        // What the window cannot show changes nothing.
        let odd = Chosen {
            theme: 9,
            ..before.clone()
        };
        assert_eq!(changes(&before, &odd), []);
    }
}
