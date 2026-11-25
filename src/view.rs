//! What a tab of the browser window shows: a page, with its scripts running when
//! the build includes a JavaScript engine.

use std::cell::{Ref, RefCell};
use std::sync::Arc;

use crate::dom::NodeId;
use crate::net::Request;
use crate::page::{Page, Viewport};
use crate::profile::{Profile, TabStorage};
#[cfg(feature = "js")]
use crate::script::{Context, LivePage};

/// What a click on a page asks the browser to do.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Outcome {
    /// Nothing more.
    Handled,
    /// Follow a link.
    Link(String),
    /// Send a form.
    Form(Request),
}

/// A page in a tab.
pub struct View {
    kind: Kind,
    scroll: f32,
}

enum Kind {
    Still(Box<RefCell<Page>>),
    #[cfg(feature = "js")]
    Live(Box<LivePage>),
}

impl View {
    /// Shows a page without running its scripts.
    pub fn still(page: Page) -> Self {
        Self {
            kind: Kind::Still(Box::new(RefCell::new(page))),
            scroll: 0.0,
        }
    }

    /// Shows a page and starts its scripts, if the build can run them.
    #[cfg(feature = "js")]
    pub fn live(
        page: Page,
        profile: &Arc<Profile>,
        tab: &Arc<TabStorage>,
    ) -> crate::error::Result<Self> {
        let context = Context::in_tab(Arc::clone(profile), Arc::clone(tab));
        Ok(Self {
            kind: Kind::Live(Box::new(LivePage::start(page, context)?)),
            scroll: 0.0,
        })
    }

    /// Shows a page and starts its scripts, if the build can run them.
    #[cfg(not(feature = "js"))]
    pub fn live(
        page: Page,
        profile: &Arc<Profile>,
        tab: &Arc<TabStorage>,
    ) -> crate::error::Result<Self> {
        let _ = (profile, tab);
        Ok(Self::still(page))
    }

    /// The page as it is now.
    pub fn page(&self) -> Ref<'_, Page> {
        match &self.kind {
            Kind::Still(page) => page.borrow(),
            #[cfg(feature = "js")]
            Kind::Live(live) => live.page(),
        }
    }

    /// How far the page is scrolled down.
    pub fn scroll(&self) -> f32 {
        match &self.kind {
            Kind::Still(_) => self.scroll,
            #[cfg(feature = "js")]
            Kind::Live(live) => live.scroll(),
        }
    }

    /// Scrolls the page.
    pub fn set_scroll(&mut self, y: f32) {
        match &mut self.kind {
            Kind::Still(_) => self.scroll = y,
            #[cfg(feature = "js")]
            Kind::Live(live) => live.set_scroll(y),
        }
    }

    /// Lays the page out for a new viewport.
    pub fn resize(&mut self, viewport: Viewport) {
        match &mut self.kind {
            Kind::Still(page) => page.get_mut().resize(viewport),
            #[cfg(feature = "js")]
            Kind::Live(live) => live.resize(viewport),
        }
    }

    /// Runs whatever the page's scripts have waiting.
    pub fn turn(&mut self) {
        match &mut self.kind {
            Kind::Still(_) => {}
            #[cfg(feature = "js")]
            Kind::Live(live) => {
                live.turn();
            }
        }
    }

    /// Lets the page's scripts run until it stops changing, or `limit` has passed.
    pub fn settle(&mut self, limit: std::time::Duration) {
        match &mut self.kind {
            Kind::Still(_) => {
                let _ = limit;
            }
            #[cfg(feature = "js")]
            Kind::Live(live) => live.settle(limit),
        }
    }

    /// Where a script or a form asked to go, if anywhere, once.
    pub fn take_navigation(&mut self) -> Option<Request> {
        match &mut self.kind {
            Kind::Still(_) => None,
            #[cfg(feature = "js")]
            Kind::Live(live) => live.take_navigation(),
        }
    }

    /// Moves through the history entries the page added itself. Returns whether there was one.
    pub fn travel(&mut self, delta: i32) -> bool {
        match &mut self.kind {
            Kind::Still(_) => {
                let _ = delta;
                false
            }
            #[cfg(feature = "js")]
            Kind::Live(live) => live.travel(delta),
        }
    }

    /// Whether the page added a history entry in that direction itself.
    pub fn can_travel(&mut self, delta: i32) -> bool {
        match &mut self.kind {
            Kind::Still(_) => {
                let _ = delta;
                false
            }
            #[cfg(feature = "js")]
            Kind::Live(live) => live.can_travel(delta),
        }
    }

    /// Takes keyboard focus away from the page.
    pub fn blur(&mut self) {
        match &mut self.kind {
            Kind::Still(page) => page.get_mut().focus(None),
            #[cfg(feature = "js")]
            Kind::Live(live) => live.blur(),
        }
    }

    /// Clicks at a point in the viewport.
    pub fn click(&mut self, x: f32, y: f32) -> Outcome {
        match &mut self.kind {
            Kind::Still(page) => {
                let page = page.get_mut();
                let y = y + self.scroll;
                let control = page.control_at(x, y);
                page.focus(control.filter(|&control| page.is_text_field(control)));
                if control.is_some_and(|control| page.press(control)) {
                    return Outcome::Handled;
                }
                let form = control
                    .filter(|&control| !page.is_text_field(control))
                    .map(|control| page.submission(control));
                match form {
                    Some(target) => target.map_or(Outcome::Handled, Outcome::Form),
                    None if control.is_some() => Outcome::Handled,
                    None => page.link_at(x, y).map_or(Outcome::Handled, Outcome::Link),
                }
            }
            #[cfg(feature = "js")]
            Kind::Live(live) => {
                // The link is looked up first: handlers may take it away.
                let link = live.page().link_at(x, y + live.scroll());
                let proceed = live.click(x, y);
                link.filter(|_| proceed)
                    .map_or(Outcome::Handled, Outcome::Link)
            }
        }
    }

    /// Presses a key. Returns whether the browser should still act on it.
    pub fn key(&mut self, key: &str) -> bool {
        match &mut self.kind {
            Kind::Still(_) => {
                let _ = key;
                true
            }
            #[cfg(feature = "js")]
            Kind::Live(live) => live.key(key),
        }
    }

    /// Changes the text of the focused field, if there is one, as typing does.
    pub fn edit(&mut self, edit: impl FnOnce(&mut String)) {
        let Some((field, mut text)) = self.focused_text() else {
            return;
        };
        edit(&mut text);
        match &mut self.kind {
            Kind::Still(page) => page.get_mut().set_value(field, text),
            #[cfg(feature = "js")]
            Kind::Live(live) => live.type_text(field, &text),
        }
    }

    fn focused_text(&self) -> Option<(NodeId, String)> {
        let page = self.page();
        let field = page.focused().filter(|&field| page.is_text_field(field))?;
        Some((field, page.value(field)))
    }

    /// The text field that has focus, if one does.
    pub fn is_typing(&self) -> bool {
        self.focused_text().is_some()
    }

    /// What pressing Enter in the focused field sends, where scripts do not decide that.
    pub fn submit(&self) -> Option<Request> {
        match &self.kind {
            Kind::Still(page) => {
                let page = page.borrow();
                page.focused().and_then(|field| page.submission(field))
            }
            #[cfg(feature = "js")]
            Kind::Live(_) => None,
        }
    }

    /// Whether the focused field holds more than one line.
    pub fn is_multiline(&self) -> bool {
        let page = self.page();
        page.focused()
            .and_then(|field| page.document().element(field))
            .is_some_and(|element| element.name == "textarea")
    }
}
