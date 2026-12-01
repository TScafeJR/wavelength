//! The public entry point: load a page, then render it, query it or interact with it.
//!
//! This is the surface an agent integration is meant to build on. Everything
//! an agent needs to perceive a page goes through [`Page`]: a screenshot from
//! [`Page::render`], element lookup from [`Page::select`], on-screen geometry
//! from [`Page::bounds`] and readable content from [`Page::text`]. Acting on a
//! page goes through it too: [`Page::link_at`], [`Page::set_value`] and
//! [`Page::submission`].

use std::collections::HashMap;
use std::rc::Rc;

use crate::dom::{Document, Entered, NodeData, NodeId, States};
use crate::edit::{self, Edit, Selection, Step, UndoStack};
use crate::engine::canvas::{Bitmap, Picture};
use crate::engine::cascade::{StyleEngine, StyleTree};
use crate::engine::field::{self, Field, is_text_field, shown_value};
use crate::engine::layout::replaced::{chosen_option, menu_options};
use crate::engine::layout::{self, BoxFragment, Layout, Rect};
use crate::engine::marking::{self, TextPoint};
use crate::engine::media::Media;
use crate::engine::paint;
use crate::engine::raster::Path;
use crate::engine::style::Pointer;
use crate::engine::style::{self, ComputedStyle};
use crate::engine::text::{
    FontContext, FontFace, FontFiles, FontMetrics, FontSource, parse_font_face, read_font,
};
use crate::error::{Error, Result};
use crate::image::Image;
use crate::profile::Profile;
use crate::sfnt::PathCommand;
use crate::units::Lu;
use crate::{css, html, net, url};

/// The size of the window a page is laid out for, in CSS pixels.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Viewport {
    /// The width.
    pub width: u32,
    /// The height.
    pub height: u32,
}

impl Default for Viewport {
    fn default() -> Self {
        Self {
            width: 800,
            height: 600,
        }
    }
}

/// A parsed, styled and laid-out document.
#[derive(Debug, Clone)]
pub struct Page {
    document: Document,
    viewport: Viewport,
    /// The URL relative references resolve against, when the page has one.
    base_url: Option<String>,
    images: HashMap<NodeId, Rc<Media>>,
    /// Pictures stylesheets name, by the address as it is written there. Ones that failed are `None`.
    pictures: HashMap<Rc<str>, Option<Rc<Media>>>,
    /// The text of each linked stylesheet, kept so styles can be recomputed when the viewport changes.
    stylesheets: HashMap<NodeId, String>,
    /// Text typed into form fields.
    values: HashMap<NodeId, String>,
    focused: Option<NodeId>,
    /// What is selected of the page's text: where that started, and where it goes to.
    marked: Option<(TextPoint, TextPoint)>,
    /// What `iframe` elements show.
    frames: HashMap<NodeId, Rc<dyn paint::Framed>>,
    /// What was typed into fields, to take back.
    histories: HashMap<NodeId, UndoStack>,
    /// The cursor and the scroll position of fields.
    fields: HashMap<NodeId, Field>,
    /// Whether the cursor of a focused field is on or off, if there is to be one.
    caret: Option<bool>,
    /// How many times the page has come to look different without changing: pictures moving
    /// on and the cursor blinking.
    shown: u64,
    /// Whether a video has had a new frame since the page was last animated.
    framed: bool,
    /// Whether the page draws the same wherever it is scrolled to, as of a revision.
    still_scroll: std::cell::Cell<Option<(u64, bool)>>,
    /// Whether people last used the keyboard rather than the mouse.
    by_keyboard: bool,
    /// When the cursor last moved, or `None` if that is now.
    caret_moved: Option<f64>,
    fonts: Rc<FontContext>,
    /// The web fonts stylesheets and scripts name, and the files of those that have arrived.
    faces: Vec<FontFace>,
    script_faces: Vec<(u32, FontFace)>,
    font_files: FontFiles,
    /// The parsed stylesheets, kept until one of them or the viewport changes.
    engine: Rc<StyleEngine>,
    /// The size of each query container in the last layout.
    containers: HashMap<NodeId, (f32, f32)>,
    tree: StyleTree,
    /// The fragment tree before relative, sticky and fixed offsets are applied.
    flow: Option<BoxFragment>,
    /// The fragment tree as it rests with the page scrolled to the top.
    fragments: Option<BoxFragment>,
    /// How far each box that scrolls by itself is scrolled down.
    scrolls: HashMap<NodeId, f32>,
    /// Whether styles have changed in ways that move boxes, and the page has not been laid
    /// out again since.
    layout_pending: bool,
    revision: u64,
    canvases: HashMap<NodeId, Bitmap>,
    paint_cache: Rc<paint::Cache>,
}

impl Page {
    /// Parses `html` and lays it out for `viewport`, without loading any resources.
    pub fn load(html: &str, viewport: Viewport) -> Self {
        Self::build(
            html::parse(html),
            None,
            viewport,
            HashMap::new(),
            HashMap::new(),
        )
    }

    /// Like [`Page::load`], but also loads the stylesheets, fonts and images the page refers to.
    ///
    /// `base_url` is the address of the page, and `loader` is asked for the
    /// bytes behind each absolute URL. Resources it cannot provide are skipped.
    pub fn open(
        html: &str,
        base_url: &str,
        viewport: Viewport,
        loader: &mut dyn FnMut(&str) -> Option<Vec<u8>>,
    ) -> Self {
        let document = html::parse(html);
        let mut stylesheets = HashMap::new();
        let mut pictures = Vec::new();
        for (id, is_stylesheet, resource) in resource_references(&document, base_url, viewport) {
            let Some(bytes) = url::data(&resource).or_else(|| loader(&resource)) else {
                continue;
            };
            if is_stylesheet {
                let text = String::from_utf8_lossy(&bytes).into_owned();
                stylesheets.insert(id, css::absolute_urls(&text, &resource));
            } else {
                pictures.push((id, bytes));
            }
        }
        let images = decode_all(pictures);
        let mut page = Self::build(
            document,
            Some(base_url.to_owned()),
            viewport,
            stylesheets,
            images,
        );
        page.take_imports(loader);
        page.take_fonts(loader);
        page.take_pictures(loader);
        page
    }

    /// The pictures the page's styles ask for that it has not been given: the address as
    /// written, and the absolute one.
    pub fn wanted_pictures(&self) -> Vec<(Rc<str>, String)> {
        fn visit(frag: &layout::BoxFragment, out: &mut Vec<Rc<str>>) {
            let style = &frag.style;
            for image in style.background_image.iter().chain(style.mask_image.iter()) {
                if let style::Image::Url(address) = image
                    && !out.contains(address)
                {
                    out.push(Rc::clone(address));
                }
            }
            for child in &frag.children {
                if let layout::Fragment::Box(child) = child {
                    visit(child, out);
                }
            }
        }
        let mut found = Vec::new();
        if let Some(root) = &self.fragments {
            visit(root, &mut found);
        }
        found
            .into_iter()
            .filter(|address| !self.pictures.contains_key(address))
            .filter_map(|address| {
                let absolute = match &self.base() {
                    Some(base) => url::resolve(base, &address)?,
                    None => address.to_string(),
                };
                Some((address, absolute))
            })
            .collect()
    }

    /// Forgets a picture the page's styles asked for, so that it is asked for again when it is
    /// next wanted, and does not move while it is not.
    #[cfg(feature = "window")]
    pub(crate) fn forget_picture(&mut self, address: &str) {
        self.pictures.remove(address);
    }

    /// Gives the page a picture its styles asked for, or says that there is none.
    pub fn add_picture(&mut self, address: &str, bytes: Option<&[u8]>) {
        let picture = bytes.and_then(Media::decode).map(Rc::new);
        // A mask that arrives uncovers what it hid.
        self.revision += u64::from(picture.is_some());
        self.pictures.insert(Rc::from(address), picture);
    }

    /// Gives the page the pictures its styles ask for, as far as `loader` has them.
    pub(crate) fn take_pictures(&mut self, loader: &mut dyn FnMut(&str) -> Option<Vec<u8>>) {
        for (address, absolute) in self.wanted_pictures() {
            if let Some(bytes) = url::data(&absolute).or_else(|| loader(&absolute)) {
                self.add_picture(&address, Some(&bytes));
            }
        }
    }

    /// Fetches the pictures the page's styles ask for.
    pub fn fetch_pictures(
        &mut self,
        fetched: &mut HashMap<String, Option<Vec<u8>>>,
        profile: Option<&Profile>,
    ) {
        let missing: Vec<String> = self
            .wanted_pictures()
            .into_iter()
            .map(|(_, absolute)| absolute)
            .filter(|absolute| !absolute.starts_with("data:") && !fetched.contains_key(absolute))
            .collect();
        let found = net::fetch_all_for(&missing, profile, self.base_url.as_deref());
        fetched.extend(found);
        self.take_pictures(&mut |absolute| fetched.get(absolute).cloned().flatten());
        for (address, _) in self.wanted_pictures() {
            self.add_picture(&address, None);
        }
    }

    /// Fetches the page at `target` and everything it refers to.
    ///
    /// `target` is an `http`, `https` or `file` URL. Resources are fetched in parallel.
    pub fn fetch(target: &str, viewport: Viewport) -> Result<Self> {
        let response = net::fetch(target)?;
        Self::from_response(&response, viewport, None)
    }

    /// Opens a document that has been loaded, fetching what it needs.
    pub fn from_response(
        response: &net::Response,
        viewport: Viewport,
        profile: Option<&Profile>,
    ) -> Result<Self> {
        let html = response.document().ok_or_else(|| {
            let kind = &response.content_type;
            let kind = if kind.is_empty() { "a file" } else { kind };
            Error::Network(format!("{}: {kind} cannot be shown", response.url))
        })?;
        let mut fetched = HashMap::new();
        Self::fetch_resources(&html, &response.url, viewport, &mut fetched, profile);
        let mut loader = |resource: &str| fetched.get(resource).cloned().flatten();
        let mut page = Self::open(&html, &response.url, viewport, &mut loader);
        page.fetch_fonts(&mut fetched, profile);
        page.fetch_pictures(&mut fetched, profile);
        Ok(page)
    }

    /// Fetches everything a page needs that `fetched` does not hold yet, with the cookies of
    /// the page's site if there is a profile to take them from.
    pub fn fetch_resources(
        html: &str,
        base_url: &str,
        viewport: Viewport,
        fetched: &mut HashMap<String, Option<Vec<u8>>>,
        profile: Option<&Profile>,
    ) {
        let fetch_missing = |urls: &[String], fetched: &mut HashMap<String, Option<Vec<u8>>>| {
            let missing: Vec<String> = urls
                .iter()
                .filter(|url| !fetched.contains_key(*url) && !url.starts_with("data:"))
                .cloned()
                .collect();
            fetched.extend(net::fetch_all_for(&missing, profile, Some(base_url)));
        };
        let resources = Self::resource_urls(html, base_url, viewport);
        fetch_missing(&resources, fetched);
    }

    /// What relative addresses resolve against, if there is anything.
    pub fn base(&self) -> Option<String> {
        let address = self.base_url.as_deref()?;
        Some(document_base(&self.document, address))
    }

    /// Sets the address relative references resolve against, as `history.pushState` does.
    pub fn set_url(&mut self, url: &str) {
        self.base_url = Some(url.to_owned());
        self.document.set_address(Some(url.to_owned()));
    }

    /// The text a `style` or `link` element's stylesheet came with.
    pub fn sheet_text(&self, node: NodeId) -> Option<String> {
        match self.stylesheets.get(&node) {
            Some(text) => Some(text.clone()),
            None => {
                let style = self.document.element(node)?.name == "style";
                style.then(|| self.document.text_content(node))
            }
        }
    }

    /// Gives a `link` element its stylesheet. `base` is the stylesheet's address.
    pub fn add_stylesheet(&mut self, link: NodeId, css: &str, base: &str) {
        self.stylesheets.insert(link, css::absolute_urls(css, base));
        self.document.take_changes();
        self.restyle();
        self.revision += 1;
    }

    /// Gives an `img` element its picture. Formats that cannot be decoded are ignored.
    pub fn add_image(&mut self, node: NodeId, bytes: &[u8]) -> bool {
        match Media::decode(bytes) {
            Some(picture) => {
                self.update_styles();
                self.images.insert(node, Rc::new(picture));
                // Pictures often arrive many at once, so the page is laid out again once, when
                // it is next looked at.
                self.layout_pending = true;
                self.revision += 1;
                true
            }
            None => false,
        }
    }

    /// Puts a picture into an `img` element, or takes it out.
    pub fn set_picture(&mut self, node: NodeId, picture: Option<Image>) {
        self.update();
        match picture {
            Some(picture) => self.images.insert(node, Rc::new(Media::raster(picture))),
            None => self.images.remove(&node),
        };
        self.relayout();
        self.revision += 1;
    }

    /// Draws on the bitmap of a `canvas` element, which is made when it is first needed.
    /// Returns `None` if the node is not a canvas or would be too large.
    pub fn draw_on<T>(&mut self, node: NodeId, draw: impl FnOnce(&mut Bitmap) -> T) -> Option<T> {
        let element = self.document.element(node)?;
        if element.name != "canvas" {
            return None;
        }
        let bitmap = match self.canvases.entry(node) {
            std::collections::hash_map::Entry::Occupied(entry) => entry.into_mut(),
            std::collections::hash_map::Entry::Vacant(entry) => {
                let (width, height) = layout::replaced::canvas_size(element);
                entry.insert(Bitmap::new(width, height)?)
            }
        };
        let result = draw(bitmap);
        self.revision += 1;
        Some(result)
    }

    /// The bitmap of a `canvas` element, if anything was drawn on it.
    pub fn bitmap(&self, node: NodeId) -> Option<&Bitmap> {
        self.canvases.get(&node)
    }

    /// Forgets what was drawn on a `canvas` element, as setting its size does.
    pub fn clear_canvas(&mut self, node: NodeId) {
        if self.canvases.remove(&node).is_some() {
            self.revision += 1;
        }
    }

    /// The pixels of an `img` or `canvas` element.
    pub fn picture(&self, node: NodeId) -> Option<Picture> {
        match self.images.get(&node) {
            Some(media) => Some(Picture::from_image(&media.image())),
            None => self.canvases.get(&node).map(Bitmap::picture),
        }
    }

    /// The picture of an image or canvas, as it is.
    pub fn image(&self, node: NodeId) -> Option<Rc<Image>> {
        match self.images.get(&node) {
            Some(media) => Some(media.image()),
            None => Some(Rc::new(self.canvases.get(&node)?.image())),
        }
    }

    /// The outline of a run of text in the given style, from the left end of its baseline, with
    /// its width and the metrics of its font.
    pub fn text_outline(&self, style: &str, text: &str) -> (Path, f32, FontMetrics) {
        let style = self.engine.style_for(style);
        let shaped = self.fonts.shape(&style, text);
        let mut path = Path::new();
        for glyph in &shaped.glyphs {
            // Kept smooth: canvas text is not fitted to the pixel grid.
            for command in self.fonts.outline_at(glyph.font, glyph.id, shaped.size) {
                let (x, y) = (glyph.x, -glyph.y);
                match command {
                    PathCommand::MoveTo(px, py) => path.move_to(x + px, y - py),
                    PathCommand::LineTo(px, py) => path.line_to(x + px, y - py),
                    PathCommand::QuadTo(cx, cy, px, py) => {
                        path.quad_to(x + cx, y - cy, x + px, y - py);
                    }
                    PathCommand::Close => path.close(),
                }
            }
        }
        (path, shaped.width, self.fonts.metrics(&style))
    }

    /// The address an `img` element's picture is at, as it is written there.
    pub fn image_source(&self, node: NodeId) -> Option<String> {
        image_source(&self.document, node, self.viewport).filter(|address| !address.is_empty())
    }

    /// Turns what is meant for browsers without scripts into mere text.
    pub fn drop_noscript(&mut self) {
        let found: Vec<NodeId> = self
            .document
            .ids()
            .filter(|&id| {
                self.document
                    .element(id)
                    .is_some_and(|element| element.name == "noscript")
            })
            .collect();
        for id in found {
            let text = self.document.inner_html(id);
            self.document.remove_children(id);
            if !text.is_empty() {
                self.document.append(id, NodeData::Text(text));
            }
        }
        self.update();
    }

    /// Moves pictures on to what is to be seen at a time, in milliseconds. Returns whether the
    /// page looks different then.
    pub fn animate(&mut self, now: f64) -> bool {
        const BLINK: f64 = 530.0;
        let pictures = self.pictures.values().flatten().chain(self.images.values());
        let moved = pictures.fold(false, |changed, media| media.animate(now) | changed);
        let typing = self.focused.is_some_and(|field| self.is_text_field(field));
        let since = *self.caret_moved.get_or_insert(now);
        let on = (((now - since) / BLINK) as u64).is_multiple_of(2);
        let blinked = self.caret.is_some_and(|before| before != on) && typing;
        if self.caret.is_some() {
            self.caret = Some(on);
        }
        let framed = std::mem::take(&mut self.framed);
        self.shown += u64::from(moved | blinked | framed);
        moved | blinked | framed
    }

    /// Shows a video's latest frame, which is smaller than the video it is a frame of where
    /// the video is shown smaller.
    pub fn show_frame(&mut self, node: NodeId, image: Image, size: (u32, u32)) {
        let frame = Media::frame(image, size);
        let same_size = self
            .images
            .get(&node)
            .is_some_and(|before| before.natural() == frame.natural());
        self.images.insert(node, Rc::new(frame));
        // A frame of a new size, or the first, moves what is around the video.
        if !same_size {
            self.layout_pending = true;
            self.revision += 1;
        }
        self.framed = true;
    }

    /// What the page looks like as of now: when it is the same, it draws the same.
    pub fn appearance(&self) -> (u64, u64) {
        (self.revision, self.shown)
    }

    /// Whether every box moves with the page as it scrolls, with none fixed to the window or
    /// stuck to an edge, so that a part of it, once drawn, can be shown again further along.
    pub fn scrolls_rigidly(&self) -> bool {
        if let Some((revision, rigid)) = self.still_scroll.get()
            && revision == self.revision
        {
            return rigid;
        }
        fn rigid(frag: &BoxFragment) -> bool {
            use crate::engine::style::Position;
            !matches!(frag.style.position, Position::Fixed | Position::Sticky)
                && frag.children.iter().all(|child| match child {
                    layout::Fragment::Box(child) => rigid(child),
                    layout::Fragment::Text(_) => true,
                })
        }
        let answer = self.flow.as_ref().is_some_and(rigid);
        self.still_scroll.set(Some((self.revision, answer)));
        answer
    }

    /// Paints a band of the page from `top` down, `height` tall, `scale` times as large. Only
    /// pages that scroll rigidly look the same in bands as they do whole.
    pub fn render_band(&self, top: f32, height: u32, scale: u32) -> Image {
        self.paint(height, top, scale)
    }

    /// Shows a cursor in the field that has focus.
    pub fn show_caret(&mut self) {
        self.caret = Some(true);
    }

    /// The natural size of a loaded picture.
    pub fn image_size(&self, node: NodeId) -> Option<(u32, u32)> {
        let (width, height) = self.images.get(&node)?.size();
        Some((width.round() as u32, height.round() as u32))
    }

    /// The absolute URLs of the stylesheets and images a page refers to, without duplicates.
    ///
    /// Fetching these ahead of [`Page::open`] lets a caller load them in parallel.
    /// Fonts are named inside stylesheets, so they are not part of this list.
    pub fn resource_urls(html: &str, base_url: &str, viewport: Viewport) -> Vec<String> {
        let mut urls: Vec<String> = Vec::new();
        for (_, _, resource) in resource_references(&html::parse(html), base_url, viewport) {
            if !urls.contains(&resource) {
                urls.push(resource);
            }
        }
        urls
    }

    fn build(
        document: Document,
        base_url: Option<String>,
        viewport: Viewport,
        stylesheets: HashMap<NodeId, String>,
        images: HashMap<NodeId, Rc<Media>>,
    ) -> Self {
        let size = (viewport.width as f32, viewport.height as f32);
        let mut document = document;
        document.set_address(base_url.clone());
        let engine = Rc::new(StyleEngine::new(&document, &stylesheets, size));
        let mut page = Self {
            engine,
            containers: HashMap::new(),
            document,
            viewport,
            base_url,
            images,
            pictures: HashMap::new(),
            stylesheets,
            values: HashMap::new(),
            focused: None,
            marked: None,
            frames: HashMap::new(),
            histories: HashMap::new(),
            fields: HashMap::new(),
            caret: None,
            shown: 0,
            framed: false,
            still_scroll: std::cell::Cell::new(None),
            by_keyboard: true,
            caret_moved: None,
            fonts: Rc::new(FontContext::new(&[], &FontFiles::new())),
            faces: Vec::new(),
            script_faces: Vec::new(),
            font_files: FontFiles::new(),
            tree: StyleTree::default(),
            flow: None,
            fragments: None,
            scrolls: HashMap::new(),
            layout_pending: false,
            revision: 0,
            canvases: HashMap::new(),
            paint_cache: Rc::default(),
        };
        page.read_faces();
        page.restyle_all();
        page
    }

    /// Reads the stylesheets again and computes every style, leaving layout for later. Query
    /// containers keep the sizes they had until then.
    fn restyle_later(&mut self) {
        let size = (self.viewport.width as f32, self.viewport.height as f32);
        self.engine = Rc::new(StyleEngine::new(&self.document, &self.stylesheets, size));
        self.read_faces();
        self.tree = self.engine.compute(&self.document, &self.containers);
        self.layout_pending = true;
    }

    /// Reads the stylesheets again, then computes every style and lays the page out.
    fn restyle(&mut self) {
        let size = (self.viewport.width as f32, self.viewport.height as f32);
        self.engine = Rc::new(StyleEngine::new(&self.document, &self.stylesheets, size));
        self.containers.clear();
        self.read_faces();
        self.restyle_all();
    }

    /// Takes the web fonts stylesheets and scripts name. Returns whether they are others than
    /// before.
    fn read_faces(&mut self) -> bool {
        let base = self.base();
        let absolute = |place: &mut FontSource| {
            if let (FontSource::Url(address), Some(base)) = (place, &base)
                && let Some(resolved) = url::resolve(base, address)
            {
                *address = resolved;
            }
        };
        let rules = self.engine.font_faces().iter();
        let mut faces: Vec<FontFace> = rules.filter_map(|rule| parse_font_face(rule)).collect();
        faces
            .iter_mut()
            .flat_map(|face| &mut face.sources)
            .for_each(absolute);
        faces.extend(self.script_faces.iter().map(|(_, face)| face.clone()));
        if faces == self.faces {
            return false;
        }
        self.faces = faces;
        self.use_fonts();
        true
    }

    fn use_fonts(&mut self) {
        self.fonts = Rc::new(FontContext::new(&self.faces, &self.font_files));
        self.paint_cache = Rc::default();
    }

    /// The addresses of the fonts the page's text asks for that it has not been given.
    pub fn wanted_fonts(&self) -> Vec<String> {
        self.fonts.wanted()
    }

    /// Gives the page fonts its text asked for, or says that there are none.
    pub fn add_fonts(&mut self, fonts: Vec<(String, Option<Vec<u8>>)>) {
        if fonts.is_empty() {
            return;
        }
        for (address, data) in fonts {
            let file = data.and_then(|data| read_font(&data));
            self.font_files.insert(address, file);
        }
        self.use_fonts();
        self.restyle_all();
        self.revision += 1;
    }

    /// Gives the page the fonts its text asks for, as far as `loader` has them.
    fn take_fonts(&mut self, loader: &mut dyn FnMut(&str) -> Option<Vec<u8>>) {
        // One that cannot be read makes way for the next, which then has to be asked for.
        const ROUNDS: usize = 6;
        for _ in 0..ROUNDS {
            let found: Vec<_> = self
                .wanted_fonts()
                .into_iter()
                .filter_map(|address| {
                    let data = url::data(&address).or_else(|| loader(&address))?;
                    Some((address, Some(data)))
                })
                .collect();
            if found.is_empty() {
                return;
            }
            self.add_fonts(found);
        }
    }

    /// The addresses of the stylesheets others import that the page has not been given.
    pub fn wanted_imports(&self) -> Vec<String> {
        self.engine.wanted_imports().to_vec()
    }

    /// Gives the page a stylesheet that others import. An empty one stands for none.
    pub fn add_import(&mut self, address: &str, css: &str, base: &str) {
        self.document
            .add_import(address, css::absolute_urls(css, base));
        self.update();
    }

    fn take_imports(&mut self, loader: &mut dyn FnMut(&str) -> Option<Vec<u8>>) {
        const ROUNDS: usize = 8;
        for _ in 0..ROUNDS {
            let mut arrived = false;
            for address in self.wanted_imports() {
                if let Some(bytes) = url::data(&address).or_else(|| loader(&address)) {
                    let css = css::absolute_urls(&String::from_utf8_lossy(&bytes), &address);
                    self.document.add_import(&address, css);
                    arrived = true;
                }
            }
            if !arrived {
                return;
            }
            self.update();
        }
    }

    /// Fetches the stylesheets that others import, and the fonts the page's text asks for.
    pub fn fetch_fonts(
        &mut self,
        fetched: &mut HashMap<String, Option<Vec<u8>>>,
        profile: Option<&Profile>,
    ) {
        const ROUNDS: usize = 8;
        let mut fetch = |page: &Self, wanted: &[String]| {
            let missing: Vec<String> = wanted
                .iter()
                .filter(|address| !address.starts_with("data:"))
                .filter(|address| !fetched.contains_key(*address))
                .cloned()
                .collect();
            fetched.extend(net::fetch_all_for(
                &missing,
                profile,
                page.base_url.as_deref(),
            ));
            let get = |address: &String| {
                url::data(address).or_else(|| fetched.get(address).cloned().flatten())
            };
            wanted
                .iter()
                .map(|address| (address.clone(), get(address)))
                .collect::<Vec<_>>()
        };
        for _ in 0..ROUNDS {
            let wanted = self.wanted_imports();
            if wanted.is_empty() {
                break;
            }
            for (address, data) in fetch(self, &wanted) {
                let css = String::from_utf8_lossy(&data.unwrap_or_default()).into_owned();
                let css = css::absolute_urls(&css, &address);
                self.document.add_import(&address, css);
            }
            self.update();
        }
        for _ in 0..ROUNDS {
            let wanted = self.wanted_fonts();
            if wanted.is_empty() {
                break;
            }
            let found = fetch(self, &wanted);
            self.add_fonts(found);
        }
    }

    /// Adds a font a script made, with its bytes. Returns whether they can be read.
    pub fn add_script_font(&mut self, id: u32, declarations: &str, data: &[u8]) -> bool {
        let address = format!("wavelength:font-{id}");
        let css = format!("{declarations};src:url({address})");
        let face = parse_font_face(&css::parse_declarations(&css));
        let file = read_font(data);
        let known = file.is_some();
        if let Some(face) = face.filter(|_| known) {
            self.font_files.insert(address, file);
            self.script_faces.retain(|(other, _)| *other != id);
            self.script_faces.push((id, face));
            self.faces_changed();
        }
        known
    }

    /// Takes away a font a script added.
    pub fn remove_script_font(&mut self, id: u32) {
        self.script_faces.retain(|(other, _)| *other != id);
        self.faces_changed();
    }

    fn faces_changed(&mut self) {
        self.update();
        if self.read_faces() {
            self.restyle_all();
            self.revision += 1;
        }
    }

    /// The web fonts stylesheets name, with whether each has arrived.
    pub fn faces(&self) -> impl Iterator<Item = (&FontFace, bool)> {
        let own = self.faces.len() - self.script_faces.len();
        self.faces[..own].iter().map(|face| {
            let arrived = face.sources.iter().any(|place| match place {
                FontSource::Local(_) => false,
                FontSource::Url(address) => matches!(self.font_files.get(address), Some(Some(_))),
            });
            (face, arrived)
        })
    }

    /// Asks for the fonts text in a style would be set in. Returns whether they are all here.
    pub fn want_fonts(&self, style: &str, text: &str) -> bool {
        let style = self.engine.style_for(style);
        self.fonts.want(&style, text);
        self.fonts.has(&style, text)
    }

    /// Computes every style and lays the page out. Container queries need sizes from
    /// a previous pass, so this repeats until those sizes settle.
    fn restyle_all(&mut self) {
        // Each pass settles one more level of nested containers.
        const MAX_PASSES: usize = 16;
        for _ in 0..MAX_PASSES {
            self.tree = self.engine.compute(&self.document, &self.containers);
            let measured = self.relayout();
            if measured == self.containers {
                break;
            }
            self.containers = measured;
        }
    }

    /// Changes the document and brings the page up to date with it.
    pub fn mutate<T>(&mut self, change: impl FnOnce(&mut Document) -> T) -> T {
        let result = change(&mut self.document);
        self.update();
        result
    }

    /// The document, to make several changes before one call to [`Page::update`].
    pub fn document_mut(&mut self) -> &mut Document {
        &mut self.document
    }

    /// Whether the document has changed since the last [`Page::update`].
    pub fn has_changes(&self) -> bool {
        self.layout_pending || self.document.has_changes()
    }

    /// A number that goes up whenever the page may look different.
    pub fn revision(&self) -> u64 {
        self.revision
    }

    /// Brings styles and layout up to date with the document, doing no more work
    /// than the changes since the last call need.
    ///
    /// Stylesheets that a new `link` element refers to are not loaded by this.
    pub fn update(&mut self) {
        self.refresh(true);
    }

    /// Brings styles up to date with the document, and leaves laying the page out until
    /// something asks where its boxes are. Scripts that read styles between changes then do
    /// not lay the whole page out for each read.
    pub fn update_styles(&mut self) {
        self.refresh(false);
    }

    fn refresh(&mut self, lay_out: bool) {
        let changes = self.document.take_changes();
        if changes.is_empty() {
            if lay_out && self.layout_pending {
                self.revision += 1;
                self.lay_out_again();
            }
            return;
        }
        self.revision += 1;
        if changes.stylesheets {
            match lay_out {
                true => self.restyle(),
                false => self.restyle_later(),
            }
            return;
        }
        if !changes.scopes.is_empty() {
            let Some(engine) = Rc::get_mut(&mut self.engine) else {
                self.restyle();
                return;
            };
            engine.read_scopes(&self.document, &self.stylesheets, &changes.scopes);
        }
        let mut affected = self.engine.affected(&self.document, &changes);
        let hosts = changes.scopes.iter();
        affected.extend(hosts.filter_map(|&root| self.document.host(root)));
        let mut alone = self.engine.reattributed(&self.document, &changes, false);
        alone.extend(&changes.declared);
        let restyled = self.engine.update(
            &self.document,
            &mut self.tree,
            &affected,
            &alone,
            &self.containers,
        );
        if changes.layout || restyled.layout || self.layout_pending {
            match lay_out {
                true => self.lay_out_again(),
                false => self.layout_pending = true,
            }
            return;
        }
        if restyled.repainted.is_empty() {
            return;
        }
        let replaced = restyled
            .repainted
            .iter()
            .map(|(old, new)| (Rc::as_ptr(old), Rc::clone(new)))
            .collect();
        for root in [&mut self.flow, &mut self.fragments].into_iter().flatten() {
            root.repaint(&replaced);
        }
    }

    /// Puts the text the styles say in the boxes made before and after elements' content,
    /// makes those that are new and gives each its style.
    fn sync_generated(&mut self) {
        for (owner, after) in self.document.generating() {
            if !self.tree.generated.contains_key(&(owner, after)) {
                self.document.set_generated(owner, after, None);
            }
        }
        let wanted: Vec<((NodeId, bool), Rc<ComputedStyle>)> = self
            .tree
            .generated
            .iter()
            .map(|(&key, style)| (key, Rc::clone(style)))
            .collect();
        for ((owner, after), style) in wanted {
            let element = self.document.element(owner);
            let mut text = String::new();
            for piece in style.content.iter().flat_map(|pieces| pieces.iter()) {
                match piece {
                    style::ContentPiece::Text(own) => text.push_str(own),
                    style::ContentPiece::Attr(name) => {
                        text.push_str(element.and_then(|e| e.attribute(name)).unwrap_or_default());
                    }
                    style::ContentPiece::Quote(open) => {
                        text.push(if *open { '\u{201c}' } else { '\u{201d}' })
                    }
                }
            }
            let Some((made, inner)) = self.document.set_generated(owner, after, Some(&text)) else {
                continue;
            };
            let initial = Rc::new(ComputedStyle::initial());
            let length = self.tree.styles.len().max(inner.0 + 1);
            self.tree.styles.resize_with(length, || Rc::clone(&initial));
            self.tree.styles[inner.0] = Rc::new(ComputedStyle::inherit(&style));
            self.tree.styles[made.0] = style;
        }
    }

    /// Lays the page out again, and computes styles again if query containers changed size.
    fn lay_out_again(&mut self) {
        let measured = self.relayout();
        if measured != self.containers {
            self.containers = measured;
            self.restyle_all();
        }
    }

    /// Lays the page out with the styles it has, returning the size of each query container.
    fn relayout(&mut self) -> HashMap<NodeId, (f32, f32)> {
        self.layout_pending = false;
        self.sync_generated();
        let image_sizes = self
            .images
            .iter()
            .map(|(&node, picture)| (node, picture.natural()))
            .collect();
        let layout = Layout::new(
            &self.document,
            &self.tree,
            &self.fonts,
            (self.viewport.width, self.viewport.height),
            &image_sizes,
            &self.values,
        );
        self.flow = layout.run();
        // Boxes that hold less than before cannot stay scrolled past their end.
        if let Some(flow) = &self.flow {
            self.scrolls
                .retain(|&node, top| match layout::scroll_room(flow, node) {
                    Some((client, total)) => {
                        *top = top.min((total - client).max(0.0));
                        true
                    }
                    None => false,
                });
        }
        self.fragments = self
            .flow
            .as_ref()
            .map(|flow| layout::place(flow, self.viewport.height, 0.0, &self.scrolls));
        layout.containers.take()
    }

    /// Sets an attribute, and shows what that changes.
    pub(crate) fn set_attribute(&mut self, node: NodeId, name: &str, value: &str) {
        self.document.set_attribute(node, name, value);
        self.update();
    }

    /// The document tree.
    pub fn document(&self) -> &Document {
        &self.document
    }

    /// The viewport the page was laid out for.
    pub fn viewport(&self) -> Viewport {
        self.viewport
    }

    /// Lays the page out again for a new viewport.
    pub fn resize(&mut self, viewport: Viewport) {
        if viewport != self.viewport {
            self.document.take_changes();
            self.revision += 1;
            self.viewport = viewport;
            // Media queries and viewport units depend on the size, so styles are computed again.
            self.restyle();
        }
    }

    /// The address of the page, if it was loaded from one.
    pub fn url(&self) -> Option<&str> {
        self.base_url.as_deref()
    }

    /// The contents of the `title` element, if there is one with any text.
    pub fn title(&self) -> Option<String> {
        let title = self.document.find_element("title")?;
        let text = self.document.text_content(title).trim().to_owned();
        (!text.is_empty()).then_some(text)
    }

    /// What an element shows as text, as `innerText` gives it: what is hidden left out, lines
    /// broken where blocks, paragraphs and `br` break them, cells apart by tabs, and white
    /// space and letters as they are shown. Nothing where the element itself is not shown.
    pub fn rendered_text(&self, node: NodeId) -> Option<String> {
        use style::Display;
        if !self.document.is_connected(node) {
            return None;
        }
        let mut at = Some(node);
        while let Some(id) = at {
            if self.document.element(id).is_some() && self.style(id).display == Display::None {
                return None;
            }
            at = self.document.node(id).parent;
        }
        let mut pieces = Vec::new();
        self.rendered_pieces(node, &mut pieces);
        Some(join_rendered(pieces))
    }

    fn rendered_pieces(&self, node: NodeId, out: &mut Vec<Rendered>) {
        use style::Display;
        let children = self.document.node(node).children.clone();
        for (index, &child) in children.iter().enumerate() {
            let style = self.style(child);
            match &self.document.node(child).data {
                NodeData::Text(text) => {
                    if !style.visible {
                        continue;
                    }
                    let text = crate::engine::layout::inline::transformed(text, style);
                    let space = style.white_space();
                    match (space.collapse, space.preserve_newlines) {
                        (true, false) => out.push(Rendered::Collapsible(text)),
                        // Lines kept, spaces in each collapsed, as `pre-line` shows them.
                        (true, true) => {
                            for (at, line) in text.split('\n').enumerate() {
                                if at > 0 {
                                    out.push(Rendered::Kept("\n".to_owned()));
                                }
                                out.push(Rendered::Collapsible(line.to_owned()));
                            }
                        }
                        (false, _) => out.push(Rendered::Kept(text)),
                    }
                }
                NodeData::Element(element) => {
                    let breaks = match style.display {
                        Display::None => continue,
                        Display::Contents => 0,
                        _ if element.name == "br" => {
                            out.push(Rendered::Kept("\n".to_owned()));
                            continue;
                        }
                        _ if element.name == "p" => 2,
                        Display::Block
                        | Display::FlowRoot
                        | Display::Flex
                        | Display::Grid
                        | Display::ListItem
                        | Display::Table
                        | Display::TableCaption
                        | Display::TableRow => 1,
                        _ => 0,
                    };
                    // Cells in a row are apart by a tab.
                    let cell = style.display == Display::TableCell;
                    let earlier_cell = children[..index].iter().any(|&before| {
                        self.document.element(before).is_some()
                            && self.style(before).display == Display::TableCell
                    });
                    if cell && earlier_cell {
                        out.push(Rendered::Kept("\t".to_owned()));
                    }
                    out.push(Rendered::Break(breaks));
                    self.rendered_pieces(child, out);
                    out.push(Rendered::Break(breaks));
                }
                _ => {}
            }
        }
    }

    /// The computed style of a node.
    pub fn style(&self, node: NodeId) -> &ComputedStyle {
        &self.tree.styles[node.index()]
    }

    /// The root of the fragment tree with the page scrolled to the top, or
    /// `None` if the page generates no boxes.
    pub fn fragments(&self) -> Option<&BoxFragment> {
        self.fragments.as_ref()
    }

    /// The height of the whole page, which may be more or less than the viewport's.
    pub fn content_height(&self) -> f32 {
        self.fragments
            .as_ref()
            .map_or(0.0, |root| layout::page_bottom(root).to_f32())
    }

    /// Paints the top of the page, as much as fits in the viewport.
    pub fn render(&self) -> Image {
        self.render_at(0.0)
    }

    /// Paints the viewport after scrolling down by `scroll_y` pixels.
    pub fn render_at(&self, scroll_y: f32) -> Image {
        self.paint(self.viewport.height, scroll_y, 1)
    }

    /// Paints the viewport like [`Page::render_at`], with `scale` device pixels to a CSS pixel each way.
    pub fn render_scaled(&self, scroll_y: f32, scale: u32) -> Image {
        self.paint(self.viewport.height, scroll_y, scale)
    }

    /// Paints the whole page from top to bottom in one image, the way a
    /// full-page screenshot does: boxes fixed to the viewport appear once, where
    /// they rest before any scrolling. Everything is drawn `scale` times as large.
    pub fn render_full(&self, scale: u32) -> Image {
        let content = self
            .fragments
            .as_ref()
            .map_or(0, |root| layout::page_bottom(root).round());
        self.paint(content.max(self.viewport.height as i32) as u32, 0.0, scale)
    }

    /// The page as it is shown inside another, on a clear ground.
    #[cfg(feature = "js")]
    pub(crate) fn render_within(&self, scroll_y: f32, scale: u32) -> Image {
        self.paint_on(self.viewport.height, scroll_y, scale, true)
    }

    /// The page on a clear ground, as a drawing that is part of another page.
    pub(crate) fn render_clear(&self) -> Image {
        self.paint_on(self.viewport.height, 0.0, 1, true)
    }

    fn paint(&self, height: u32, scroll_y: f32, scale: u32) -> Image {
        self.paint_on(height, scroll_y, scale, false)
    }

    fn paint_on(&self, height: u32, scroll_y: f32, scale: u32, clear: bool) -> Image {
        // Sticky and fixed boxes move with the scroll position, so they are placed for it.
        let placed = match (&self.flow, scroll_y != 0.0) {
            (Some(flow), true) => Some(layout::place(
                flow,
                self.viewport.height,
                scroll_y,
                &self.scrolls,
            )),
            _ => None,
        };
        let scene = paint::Scene {
            doc: &self.document,
            tree: &self.tree,
            fonts: &self.fonts,
            images: &self.images,
            values: &self.values,
            fields: &self.fields,
            frames: &self.frames,
            marked: self.marked_ranges(),
            typing: self.caret.and_then(|on| Some((self.focused?, on))),
            pictures: &self.pictures,
            canvases: &self.canvases,
            root: placed.as_ref().or(self.fragments.as_ref()),
            cache: &self.paint_cache,
        };
        paint::paint(&scene, self.viewport.width, height, scroll_y, scale, clear)
    }

    /// The elements matching a selector list, in document order.
    pub fn select(&self, selector: &str) -> Result<Vec<NodeId>> {
        let selectors = css::parse_selector_list(selector)
            .ok_or_else(|| Error::Selector(selector.to_owned()))?;
        Ok(self
            .document
            .ids()
            .filter(|&id| selectors.iter().any(|s| s.matches(&self.document, id)))
            .collect())
    }

    /// The border box of a node in page coordinates, or `None` if it is not rendered.
    pub fn bounds(&self, node: NodeId) -> Option<Rect> {
        self.fragments.as_ref()?.bounds(node)
    }

    /// Like [`Page::bounds`], with the page scrolled down by `scroll_y`, which moves sticky and fixed boxes.
    pub fn bounds_at(&self, node: NodeId, scroll_y: f32) -> Option<Rect> {
        if scroll_y == 0.0 {
            return self.bounds(node);
        }
        layout::place(
            self.flow.as_ref()?,
            self.viewport.height,
            scroll_y,
            &self.scrolls,
        )
        .bounds(node)
    }

    /// The content box of an element in page coordinates, with the page scrolled down by
    /// `scroll_y`.
    pub fn content_box(&self, node: NodeId, scroll_y: f32) -> Option<Rect> {
        if scroll_y == 0.0 {
            return self.fragments.as_ref()?.content_box(node);
        }
        layout::place(
            self.flow.as_ref()?,
            self.viewport.height,
            scroll_y,
            &self.scrolls,
        )
        .content_box(node)
    }

    /// Sets what an `iframe` element shows.
    pub fn set_frame(&mut self, node: NodeId, shown: Option<Rc<dyn paint::Framed>>) {
        match shown {
            Some(shown) => self.frames.insert(node, shown),
            None => self.frames.remove(&node),
        };
        self.revision += 1;
    }

    /// Notes that something in the page that is drawn looks different.
    pub fn touch(&mut self) {
        self.revision += 1;
    }

    /// Whether cursors are shown in fields.
    pub fn shows_caret(&self) -> bool {
        self.caret.is_some()
    }

    /// The text of the document body.
    pub fn text(&self) -> String {
        self.document
            .find_element("body")
            .map(|body| self.document.text_content(body))
            .unwrap_or_default()
    }

    /// How far a box is scrolled down, how tall it shows and how tall what is in it is, if it
    /// clips what is in it.
    pub fn element_scroll(&mut self, node: NodeId) -> Option<(f32, f32, f32)> {
        self.update();
        let (client, total) = layout::scroll_room(self.flow.as_ref()?, node)?;
        let top = self.scrolls.get(&node).copied().unwrap_or(0.0);
        Some((top, client, total))
    }

    /// Scrolls a box down to `top`, as far as it goes. Returns where it is.
    pub fn scroll_element(&mut self, node: NodeId, top: f32) -> f32 {
        let Some((now, client, total)) = self.element_scroll(node) else {
            return 0.0;
        };
        let top = top.clamp(0.0, (total - client).max(0.0)).round();
        if top != now {
            match top == 0.0 {
                true => self.scrolls.remove(&node),
                false => self.scrolls.insert(node, top),
            };
            let flow = self.flow.as_ref();
            let height = self.viewport.height;
            self.fragments = flow.map(|flow| layout::place(flow, height, 0.0, &self.scrolls));
            self.revision += 1;
        }
        top
    }

    /// Scrolls the innermost box at a point of the viewport that scrolls by itself and still can
    /// go that way, as a mouse wheel does. Returns that box.
    pub fn scroll_inside(&mut self, x: f32, y: f32, scroll_y: f32, delta: f32) -> Option<NodeId> {
        self.update();
        let mut node = self.hit_test_at(x, y, scroll_y)?;
        loop {
            let named = self.document.element(node).map(|e| e.name.as_str());
            let scrolls = matches!(
                self.style(node).overflow_y,
                style::Overflow::Auto | style::Overflow::Scroll
            );
            // Those of the root and body scroll the page itself.
            if scrolls
                && !matches!(named, None | Some("html" | "body"))
                && let Some((now, _, _)) = self.element_scroll(node)
                && self.scroll_element(node, now + delta) != now
            {
                return Some(node);
            }
            node = self.document.parent_or_host(node)?;
        }
    }

    /// The node drawn at a point in page coordinates.
    pub fn hit_test(&self, x: f32, y: f32) -> Option<NodeId> {
        let found = self.fragments.as_ref()?.hit_test(x, y)?;
        Some(self.document.real(found))
    }

    /// The node drawn at a point in the viewport, with the page scrolled down by `scroll_y`.
    pub fn hit_test_at(&self, x: f32, y: f32, scroll_y: f32) -> Option<NodeId> {
        let placed = layout::place(
            self.flow.as_ref()?,
            self.viewport.height,
            scroll_y,
            &self.scrolls,
        );
        Some(self.document.real(placed.hit_test(x, y + scroll_y)?))
    }

    /// The nearest ancestor of `node`, or the node itself, that is an element named one of `names`.
    fn enclosing(&self, node: NodeId, names: &[&str]) -> Option<NodeId> {
        let mut current = Some(node);
        while let Some(id) = current {
            if self
                .document
                .element(id)
                .is_some_and(|element| names.contains(&element.name.as_str()))
            {
                return Some(id);
            }
            current = self.document.parent_or_host(id);
        }
        None
    }

    /// Where the link at a point leads, as an absolute URL when the page has an address.
    pub fn link_at(&self, x: f32, y: f32) -> Option<String> {
        self.link_of(self.hit_test(x, y)?)
    }

    /// Where the link around a node leads.
    pub fn link_of(&self, node: NodeId) -> Option<String> {
        let link = self.enclosing(node, &["a"])?;
        let reference = self.document.element(link)?.attribute("href")?;
        match &self.base() {
            Some(base) => url::resolve(base, reference),
            None => Some(reference.to_owned()),
        }
    }

    /// The frame the link around a node is to be opened in, in lower case.
    pub fn link_target(&self, node: NodeId) -> Option<String> {
        let link = self.enclosing(node, &["a"])?;
        let target = self.document.element(link)?.attribute("target")?;
        Some(target.to_ascii_lowercase())
    }

    /// The form control at a point, if there is one.
    pub fn control_at(&self, x: f32, y: f32) -> Option<NodeId> {
        self.control_of(self.hit_test(x, y)?)
    }

    /// The form control at a point in the viewport, with the page scrolled down by `scroll_y`.
    pub fn control_at_point(&self, x: f32, y: f32, scroll_y: f32) -> Option<NodeId> {
        self.control_of(self.hit_test_at(x, y, scroll_y)?)
    }

    /// The form control around a node.
    pub fn control_of(&self, node: NodeId) -> Option<NodeId> {
        self.enclosing(node, &["input", "textarea", "button", "select"])
    }

    /// Whether a node is in another, or is it.
    pub fn contains(&self, outer: NodeId, inner: NodeId) -> bool {
        std::iter::successors(Some(inner), |&id| self.document.parent_or_host(id))
            .any(|id| id == outer)
    }

    /// Whether a field's text is not to be shown.
    pub fn is_secret(&self, field: NodeId) -> bool {
        field::is_secret(&self.document, field)
    }

    /// Whether the control accepts typed text, as opposed to being a button or a checkbox.
    pub fn is_text_field(&self, control: NodeId) -> bool {
        self.document.element(control).is_some_and(is_text_field)
    }

    /// The form field that has keyboard focus.
    pub fn focused(&self) -> Option<NodeId> {
        self.focused
    }

    /// Moves keyboard focus to a form field, or away from all of them.
    pub fn focus(&mut self, field: Option<NodeId>) {
        if self.focused == field {
            return;
        }
        self.focused = field;
        self.caret_moved = None;
        let mut states = self.document.states().clone();
        states.focus = field.map_or_else(Vec::new, |field| self.chain(field));
        states.focus_visible =
            field.is_some_and(|field| self.by_keyboard || self.is_text_field(field));
        self.set_states(states);
        self.revision += 1;
    }

    /// Says whether people now use the keyboard, which makes focus show.
    pub fn set_by_keyboard(&mut self, keyboard: bool) {
        self.by_keyboard = keyboard;
    }

    /// The elements Tab goes through, in order.
    pub fn tab_stops(&self) -> Vec<NodeId> {
        let attribute = |id: NodeId, name: &str| self.document.element(id)?.attribute(name);
        let mut stops: Vec<(i32, NodeId)> = Vec::new();
        for id in self.document.flat_subtree(self.document.root()) {
            let Some(element) = self.document.element(id) else {
                continue;
            };
            let kind = element.attribute("type").unwrap_or_default();
            let own = match element.name.as_str() {
                "a" | "area" => element.attribute("href").is_some(),
                "input" => !kind.eq_ignore_ascii_case("hidden"),
                "button" | "select" | "textarea" | "summary" => true,
                "iframe" => self.frames.contains_key(&id),
                _ => element
                    .attribute("contenteditable")
                    .is_some_and(|value| value != "false"),
            };
            let index = element.attribute("tabindex");
            let index = index.and_then(|index| index.trim().parse::<i32>().ok());
            let index = match index {
                Some(index) => index,
                None if own => 0,
                None => continue,
            };
            let within = |names: &[&str], flag: &str| {
                std::iter::successors(Some(id), |&id| self.document.parent_or_host(id)).any(|id| {
                    let named = self
                        .document
                        .element(id)
                        .is_some_and(|e| names.is_empty() || names.contains(&e.name.as_str()));
                    named && attribute(id, flag).is_some()
                })
            };
            let control = matches!(
                element.name.as_str(),
                "button" | "input" | "select" | "textarea"
            );
            let off = control && crate::css::is_disabled(&self.document, id);
            // Of radio buttons with a name, only one is stopped at.
            let passed = kind.eq_ignore_ascii_case("radio")
                && element.name == "input"
                && element.attribute("name").is_some()
                && !self.is_checked(id)
                && self.document.ids().any(|other| {
                    let same = attribute(other, "name") == element.attribute("name")
                        && attribute(other, "type")
                            .is_some_and(|t| t.eq_ignore_ascii_case("radio"))
                        && self.form_of(other) == self.form_of(id);
                    other != id && same && (self.is_checked(other) || other < id)
                });
            let shown = self.bounds(id).is_some() && self.style(id).visible;
            if index >= 0 && shown && !off && !passed && !within(&[], "inert") {
                stops.push((index, id));
            }
        }
        // Those with a number come first, by number.
        stops.sort_by_key(|&(index, _)| if index == 0 { i32::MAX } else { index });
        stops.into_iter().map(|(_, id)| id).collect()
    }

    /// What Tab, or Shift and Tab, moves focus to, or `None` past the last element.
    pub fn next_stop(&self, backwards: bool) -> Option<NodeId> {
        let stops = self.tab_stops();
        let Some(from) = self.focused else {
            return if backwards {
                stops.last()
            } else {
                stops.first()
            }
            .copied();
        };
        match (stops.iter().position(|&stop| stop == from), backwards) {
            (Some(at), false) => stops.get(at + 1).copied(),
            (Some(at), true) => stops.get(at.checked_sub(1)?).copied(),
            // From something that is no stop, to the nearest one.
            (None, false) => stops.into_iter().find(|&stop| stop > from),
            (None, true) => stops.into_iter().rfind(|&stop| stop < from),
        }
    }

    /// Says what the mouse pointer is over. Returns whether anything looks different.
    pub fn hover(&mut self, node: Option<NodeId>) -> bool {
        let mut states = self.document.states().clone();
        states.hover = node.map_or_else(Vec::new, |node| self.chain(node));
        self.set_states(states)
    }

    /// Says what is being pressed. Returns whether anything looks different.
    pub fn activate(&mut self, node: Option<NodeId>) -> bool {
        let mut states = self.document.states().clone();
        states.active = node.map_or_else(Vec::new, |node| self.chain(node));
        self.set_states(states)
    }

    /// An element and everything around it.
    fn chain(&self, node: NodeId) -> Vec<NodeId> {
        std::iter::successors(Some(node), |&id| self.document.parent_or_host(id))
            .filter(|&id| self.document.element(id).is_some())
            .collect()
    }

    fn set_states(&mut self, states: States) -> bool {
        if *self.document.states() == states {
            return false;
        }
        self.update();
        let engine = Rc::clone(&self.engine);
        self.document.set_states(states, |doc, state, node| {
            engine.asks_state(doc, state, node)
        });
        drop(engine);
        let before = self.revision;
        self.update();
        self.revision != before
    }

    /// Selects text of the page, or nothing.
    pub fn mark(&mut self, range: Option<(TextPoint, TextPoint)>) {
        if self.marked != range {
            self.marked = range;
            self.revision += 1;
        }
    }

    /// What is selected of the page's text: where that started, and where it goes to.
    pub fn marked(&self) -> Option<(TextPoint, TextPoint)> {
        let there = |point: &TextPoint| {
            let text = match &self.document.node(point.node).data {
                NodeData::Text(text) => text,
                _ => return false,
            };
            self.document.is_connected(point.node) && text.is_char_boundary(point.offset)
        };
        self.marked.filter(|(from, to)| there(from) && there(to))
    }

    fn marked_ranges(&self) -> HashMap<NodeId, (usize, usize)> {
        match self.marked() {
            Some((from, to)) => marking::ranges(&self.document, from, to),
            None => HashMap::new(),
        }
    }

    /// Whether any text of the page is selected.
    pub fn has_marked(&self) -> bool {
        self.marked().is_some_and(|(from, to)| from != to)
    }

    /// The place in the page's text nearest to a point in the viewport.
    pub fn text_point_at(&self, x: f32, y: f32, scroll_y: f32) -> Option<TextPoint> {
        let placed = layout::place(
            self.flow.as_ref()?,
            self.viewport.height,
            scroll_y,
            &self.scrolls,
        );
        let over = placed.hit_test(x, y + scroll_y);
        let within = over.map(|over| {
            std::iter::successors(Some(over), |&id| self.document.parent_or_host(id))
                .filter(|&id| self.document.element(id).is_some())
                .filter(|&id| !self.tree.styles[id.index()].display.is_inline_level())
                .collect::<Vec<_>>()
        });
        marking::nearest(
            &self.document,
            &placed,
            &within.unwrap_or_default(),
            (x, y + scroll_y),
        )
    }

    /// Widens a selection to whole words, or to whole blocks of text.
    pub fn widen(&self, point: TextPoint, block: bool) -> (TextPoint, TextPoint) {
        let NodeData::Text(text) = &self.document.node(point.node).data else {
            return (point, point);
        };
        if !block {
            let (start, end) = edit::word_at(text, point.offset.min(text.len()));
            let at = |offset| TextPoint { offset, ..point };
            return (at(start), at(end));
        }
        let holder =
            std::iter::successors(Some(point.node), |&id| self.document.parent_or_host(id)).find(
                |&id| {
                    self.document.element(id).is_some()
                        && !self.tree.styles[id.index()].display.is_inline_level()
                },
            );
        let texts = holder
            .map(|holder| self.texts_in(holder))
            .unwrap_or_default();
        match (texts.first(), texts.last()) {
            (Some(&first), Some(&last)) => (
                TextPoint {
                    node: first,
                    offset: 0,
                },
                self.end_of(last),
            ),
            _ => (point, point),
        }
    }

    fn end_of(&self, node: NodeId) -> TextPoint {
        let offset = match &self.document.node(node).data {
            NodeData::Text(text) => text.len(),
            _ => 0,
        };
        TextPoint { node, offset }
    }

    /// The text in a node that can be selected, in order.
    fn texts_in(&self, node: NodeId) -> Vec<NodeId> {
        self.document
            .flat_subtree(node)
            .into_iter()
            .filter(|&id| {
                let style = &self.tree.styles[id.index()];
                matches!(&self.document.node(id).data, NodeData::Text(text) if !text.trim().is_empty())
                    && style.selectable
                    && self.is_shown(id)
            })
            .collect()
    }

    fn is_shown(&self, node: NodeId) -> bool {
        std::iter::successors(Some(node), |&id| self.document.parent_or_host(id))
            .filter(|&id| self.document.element(id).is_some())
            .all(|id| self.tree.styles[id.index()].display != style::Display::None)
    }

    /// Selects all of the page's text.
    pub fn mark_all(&mut self) {
        let root = self.document.find_element("body");
        let texts = root.map(|root| self.texts_in(root)).unwrap_or_default();
        if let (Some(&first), Some(&last)) = (texts.first(), texts.last()) {
            let start = TextPoint {
                node: first,
                offset: 0,
            };
            self.mark(Some((start, self.end_of(last))));
        }
    }

    /// The selected text of the page as it looks, with its lines and paragraphs.
    pub fn marked_text(&self) -> String {
        let ranges = self.marked_ranges();
        match &self.fragments {
            Some(root) if !ranges.is_empty() => {
                marking::text(&self.document, &self.tree.styles, root, &ranges)
            }
            _ => String::new(),
        }
    }

    /// The shape of the mouse pointer over a node.
    pub fn pointer(&self, node: NodeId) -> Pointer {
        let style = &self.tree.styles[node.index()];
        match style.cursor {
            Pointer::Auto => {
                let field = self.enclosing(node, &["input", "textarea"]);
                let text = matches!(self.document.node(node).data, NodeData::Text(_));
                let typed = field.is_some_and(|field| self.is_text_field(field));
                match typed || text && style.selectable && field.is_none() {
                    true => Pointer::Text,
                    false => Pointer::Arrow,
                }
            }
            other => other,
        }
    }

    /// The current text of a form field: what was typed, or else its `value` attribute.
    pub fn value(&self, field: NodeId) -> String {
        shown_value(&self.document, &self.values, field)
    }

    /// Replaces the text of a form field.
    pub fn set_value(&mut self, field: NodeId, value: String) {
        if self.values.get(&field) != Some(&value) {
            self.update();
            // A cursor goes to the end of text that was put there for it.
            let end = Selection::at(value.len());
            let checkable = self.document.element(field).is_some_and(|element| {
                let kind = element.attribute("type").unwrap_or_default();
                element.name == "input"
                    && (kind.eq_ignore_ascii_case("checkbox") || kind.eq_ignore_ascii_case("radio"))
            });
            let entered = match checkable {
                true => Entered::Check(value == "1"),
                false => Entered::Text(!value.is_empty()),
            };
            self.values.insert(field, value);
            self.document.enter(field, entered);
            self.update();
            self.relayout();
            self.revision += 1;
            if self.is_text_field(field) {
                self.select_text(field, end);
            }
        }
    }

    /// What is selected in a field.
    pub fn selection(&self, field: NodeId) -> Selection {
        let kept = self.fields.get(&field).copied().unwrap_or_default();
        kept.selection.within(&self.value(field))
    }

    /// Selects text in a field, and scrolls it to where the cursor is.
    pub fn select_text(&mut self, field: NodeId, selection: Selection) {
        self.move_cursor(field, selection, None);
    }

    /// Like [`Page::select_text`], after an edit that may keep to a column.
    pub fn move_cursor(&mut self, field: NodeId, selection: Selection, goal: Option<f32>) {
        let value = self.value(field);
        let selection = selection.within(&value);
        let before = self.fields.get(&field).copied().unwrap_or_default();
        let mut kept = before;
        kept.selection = selection;
        kept.goal = goal;
        let frag = self.fragments.as_ref();
        if let Some(frag) = frag.and_then(|root| field::find(root, field)) {
            let empty = field::empty_line(&self.document, &self.fonts, frag);
            let offset = field::shown_offset(&self.document, field, &value, selection.head);
            let (x, y, h) = field::caret(frag, !value.is_empty(), offset, empty);
            let content = field::content(frag);
            let reveal = |scroll: f32, from: f32, to: f32, start: Lu, room: Lu, end: f32| {
                let (start, room) = (start.to_f32(), room.to_f32());
                let most = (end - start - room).max(0.0);
                let low = to - start - room;
                scroll
                    .max(low)
                    .min(from - start)
                    .clamp(0.0, most.max(low).max(0.0))
            };
            let lines = field::lines(frag);
            let right = lines.iter().map(|line| (line.x + line.width).to_f32());
            let right = right.fold(0.0, f32::max) + 1.0;
            let bottom = lines
                .last()
                .map_or(0.0, |line| (line.baseline + line.descent).to_f32());
            kept.scroll = match value.is_empty() {
                true => (0.0, 0.0),
                false => (
                    reveal(kept.scroll.0, x, x + 1.0, content.x, content.w, right),
                    reveal(kept.scroll.1, y, y + h, content.y, content.h, bottom),
                ),
            };
            let single = self
                .document
                .element(field)
                .is_some_and(|e| e.name == "input");
            if single {
                kept.scroll.1 = 0.0;
            } else {
                kept.scroll.0 = 0.0;
            }
        }
        if kept != before {
            self.fields.insert(field, kept);
            self.revision += 1;
        }
        self.caret_moved = None;
        if self.caret.is_some() {
            self.caret = Some(true);
        }
    }

    /// How far the text of a field is scrolled.
    pub fn field_scroll(&self, field: NodeId) -> (f32, f32) {
        self.fields
            .get(&field)
            .map_or((0.0, 0.0), |kept| kept.scroll)
    }

    /// Scrolls the text of a field, until the cursor has to be shown again.
    pub fn set_field_scroll(&mut self, field: NodeId, scroll: (f32, f32)) {
        self.fields.entry(field).or_default().scroll = scroll;
    }

    /// The place in a field's text nearest to a point in the viewport.
    pub fn text_offset_at(&self, field: NodeId, x: f32, y: f32, scroll_y: f32) -> usize {
        let value = self.value(field);
        let Some(flow) = self.flow.as_ref().filter(|_| !value.is_empty()) else {
            return 0;
        };
        let placed = layout::place(flow, self.viewport.height, scroll_y, &self.scrolls);
        let Some(frag) = field::find(&placed, field) else {
            return 0;
        };
        let (dx, dy) = self.field_scroll(field);
        let shown = field::offset_at(frag, (x + dx, y + scroll_y + dy));
        field::value_offset(&self.document, field, &value, shown)
    }

    /// Remembers an edit that is about to be made in a field, to take it back.
    pub fn remember(&mut self, field: NodeId, edit: &Edit, text: &str, after: Selection) {
        let before = (self.value(field), self.selection(field));
        let history = self.histories.entry(field).or_default();
        history.note(before, edit, (text, after));
    }

    /// Does an edit in a field, returning its new text, what is then selected, and the column
    /// that going up and down keeps to, without keeping any of it.
    pub fn edited(&self, field: NodeId, edit: &Edit) -> (String, Selection, Option<f32>) {
        let mut text = self.value(field);
        let before = self.selection(field);
        if let Edit::Undo | Edit::Redo = edit {
            let history = self.histories.get(&field);
            let (text, after) = history
                .and_then(|history| history.peek(&text, edit))
                .unwrap_or((text, before));
            return (text, after, None);
        }
        let single = self
            .document
            .element(field)
            .is_some_and(|e| e.name == "input");
        let frag = self
            .fragments
            .as_ref()
            .and_then(|root| field::find(root, field));
        let frag = frag.filter(|_| !text.is_empty() && !single);
        // Lines wrap, so where they end is up to the layout.
        let line = |offset: usize, end: bool| {
            frag.and_then(|frag| field::line_edge(frag, offset, end))
                .unwrap_or(if end { text.len() } else { 0 })
        };
        let to_edge = |end: bool| Selection {
            anchor: before.anchor,
            head: line(before.head, end),
        };
        match *edit {
            Edit::Move(Step::Line, end, extend) => {
                let moved = to_edge(end);
                let anchor = if extend { moved.anchor } else { moved.head };
                return (text, Selection { anchor, ..moved }, None);
            }
            Edit::Delete(Step::Line, end) if before.is_empty() => {
                let moved = to_edge(end);
                let after =
                    edit::apply(&mut text, moved, &Edit::Delete(Step::Line, end), |_, _| {
                        None
                    });
                return (text, after, None);
            }
            _ => {}
        }
        let kept = self.fields.get(&field).copied().unwrap_or_default();
        let x = kept
            .goal
            .or_else(|| Some(field::caret(frag?, true, before.head, (0.0, 0.0)).0));
        let beside = |offset: usize, down: bool| field::beside(frag?, offset, down, x?);
        let after = edit::apply(&mut text, before, edit, beside);
        let goal = x.filter(|_| matches!(edit, Edit::MoveLine(..)));
        (text, after, goal)
    }

    /// Whether a checkbox or radio button is on.
    pub fn is_checked(&self, control: NodeId) -> bool {
        layout::replaced::is_checked(&self.document, &self.values, control)
    }

    /// Does what a click on a checkbox, radio button or menu does. Returns whether it was one.
    pub fn press(&mut self, control: NodeId) -> bool {
        let Some(element) = self.document.element(control) else {
            return false;
        };
        let kind = element
            .attribute("type")
            .unwrap_or_default()
            .to_ascii_lowercase();
        let state = |on: bool| if on { "1" } else { "0" }.to_owned();
        match (element.name.as_str(), kind.as_str()) {
            _ if crate::css::is_disabled(&self.document, control) => false,
            ("input", "checkbox") => {
                let on = self.is_checked(control);
                self.set_value(control, state(!on));
                true
            }
            ("input", "radio") => {
                let name = element.attribute("name").map(str::to_owned);
                let form = self.form_of(control);
                let others: Vec<NodeId> = self
                    .document
                    .ids()
                    .filter(|&id| {
                        id != control
                            && name.is_some()
                            && self.document.element(id).is_some_and(|other| {
                                other.name == "input"
                                    && other
                                        .attribute("type")
                                        .is_some_and(|kind| kind.eq_ignore_ascii_case("radio"))
                                    && other.attribute("name") == name.as_deref()
                            })
                            && self.form_of(id) == form
                    })
                    .collect();
                for other in others {
                    self.set_value(other, state(false));
                }
                self.set_value(control, state(true));
                true
            }
            ("select", _) if element.attribute("multiple").is_none() => {
                let options = menu_options(&self.document, control);
                let current = chosen_option(&self.document, &self.values, control);
                let usable = |index: usize| {
                    let option = self.document.element(options[index].0);
                    option.is_some_and(|option| option.attribute("disabled").is_none())
                };
                let count = options.len();
                let start = current.map_or(0, |index| index + 1);
                let next = (start..start + count)
                    .map(|index| index % count.max(1))
                    .find(|&index| usable(index));
                if let Some(next) = next {
                    self.set_value(control, next.to_string());
                }
                true
            }
            _ => false,
        }
    }

    /// The entries of a menu, each with whether it can be chosen, and the one that is.
    pub fn menu(&self, control: NodeId) -> (Vec<(String, bool)>, Option<usize>) {
        let options = menu_options(&self.document, control);
        let entries = options
            .iter()
            .map(|(id, label)| (label.clone(), !crate::css::is_disabled(&self.document, *id)))
            .collect();
        let current = chosen_option(&self.document, &self.values, control);
        (entries, current)
    }

    /// What was typed in the named text fields, by name.
    pub fn drafts(&self) -> Vec<(String, String)> {
        let mut drafts = Vec::new();
        for id in self.document.ids() {
            let Some(element) = self.document.element(id) else {
                continue;
            };
            let kind = element.attribute("type").unwrap_or("text");
            let text = match element.name.as_str() {
                "textarea" => true,
                "input" => matches!(kind, "text" | "search" | "url" | "email"),
                _ => false,
            };
            if let Some(name) = element.attribute("name").filter(|_| text) {
                drafts.push((name.to_owned(), self.value(id)));
            }
        }
        drafts
    }

    /// The request that submitting a form makes.
    ///
    /// `control` is the field that had focus or the button that was pressed.
    pub fn submission(&self, control: NodeId) -> Option<net::Request> {
        let form = self.form_of(control)?;
        let attribute = |id: NodeId, name: &str| {
            let element = self.document.element(id)?;
            element.attribute(name).map(str::to_owned)
        };
        let kind = |id: NodeId| {
            attribute(id, "type")
                .unwrap_or_default()
                .to_ascii_lowercase()
        };
        let name = |id: NodeId| self.document.element(id).map_or("", |e| e.name.as_str());
        let sends = |id: NodeId| match name(id) {
            "button" => !matches!(kind(id).as_str(), "button" | "reset"),
            "input" => matches!(kind(id).as_str(), "submit" | "image"),
            _ => false,
        };
        let disabled = |id: NodeId| {
            attribute(id, "disabled").is_some()
                || self
                    .enclosing(id, &["fieldset"])
                    .is_some_and(|set| attribute(set, "disabled").is_some())
        };
        let members: Vec<NodeId> = self
            .document
            .ids()
            .filter(|&id| {
                matches!(name(id), "input" | "select" | "textarea" | "button")
                    && self.form_of(id) == Some(form)
            })
            .collect();
        // Without a button being pressed, the first one counts.
        let button = match name(control) {
            "button" => Some(control),
            "input" if !self.is_text_field(control) => Some(control),
            _ => members.iter().copied().find(|&id| sends(id)),
        };
        if button.is_some_and(|button| !sends(button) || disabled(button)) {
            return None;
        }
        let mut fields = Vec::new();
        for id in members {
            let own = attribute(id, "name").unwrap_or_default();
            let pressed = button == Some(id);
            if disabled(id) || (own.is_empty() && !(pressed && kind(id) == "image")) {
                continue;
            }
            match (name(id), kind(id).as_str()) {
                ("input", "image") if pressed => {
                    let prefix = match own.as_str() {
                        "" => String::new(),
                        own => format!("{own}."),
                    };
                    fields.push((format!("{prefix}x"), "0".to_owned()));
                    fields.push((format!("{prefix}y"), "0".to_owned()));
                }
                ("button", _) | ("input", "submit") => {
                    if pressed && sends(id) {
                        fields.push((own, attribute(id, "value").unwrap_or_default()));
                    }
                }
                ("input", "button" | "reset" | "image" | "file") => {}
                ("input", "checkbox" | "radio") => {
                    if self.is_checked(id) {
                        let value = attribute(id, "value");
                        fields.push((own, value.unwrap_or_else(|| "on".to_owned())));
                    }
                }
                ("select", _) => {
                    let options: Vec<NodeId> = menu_options(&self.document, id)
                        .into_iter()
                        .map(|(option, _)| option)
                        .collect();
                    let chosen: Vec<NodeId> = match attribute(id, "multiple") {
                        Some(_) => options
                            .into_iter()
                            .filter(|&option| attribute(option, "selected").is_some())
                            .collect(),
                        None => chosen_option(&self.document, &self.values, id)
                            .and_then(|index| options.get(index).copied())
                            .into_iter()
                            .collect(),
                    };
                    for option in chosen {
                        let value = attribute(option, "value").unwrap_or_else(|| {
                            let text = self.document.text_content(option);
                            text.split_whitespace().collect::<Vec<_>>().join(" ")
                        });
                        fields.push((own.clone(), value));
                    }
                }
                _ => fields.push((own, self.value(id))),
            }
        }

        let choice = |on_button: &str, on_form: &str| {
            button
                .and_then(|button| attribute(button, on_button))
                .or_else(|| attribute(form, on_form))
                .unwrap_or_default()
        };
        let action = choice("formaction", "action");
        let target = match &self.base() {
            Some(base) => url::resolve(base, &action)?,
            None => action,
        };
        if choice("formmethod", "method").eq_ignore_ascii_case("post") {
            let from = self.base_url.as_deref().unwrap_or_default();
            let encoding = choice("formenctype", "enctype").to_ascii_lowercase();
            let (content_type, body) = url::encode_body(&encoding, &fields);
            return Some(net::Request::post(&target, &content_type, body, from));
        }
        let target = target.split(['?', '#']).next().unwrap_or_default();
        Some(net::Request::get(&format!(
            "{target}?{}",
            url::encode_form(&fields)
        )))
    }

    /// The form a control belongs to.
    fn form_of(&self, control: NodeId) -> Option<NodeId> {
        let named = self.document.element(control)?.attribute("form");
        match named {
            Some(id) => self.document.ids().find(|&node| {
                self.document
                    .element(node)
                    .is_some_and(|e| e.name == "form" && e.attribute("id") == Some(id))
            }),
            None => self.enclosing(control, &["form"]),
        }
    }
}

/// The stylesheets and images a document refers to: the element, whether it
/// is a stylesheet, and the absolute URL.
fn resource_references(
    document: &Document,
    base_url: &str,
    viewport: Viewport,
) -> Vec<(NodeId, bool, String)> {
    let mut references = Vec::new();
    let base_url = &document_base(document, base_url);
    for id in document.ids() {
        let Some(element) = document.element(id) else {
            continue;
        };
        let (attribute, is_stylesheet) = match element.name.as_str() {
            "link" => {
                let relation = element.attribute("rel").unwrap_or_default();
                let is_stylesheet = relation
                    .split_ascii_whitespace()
                    .any(|token| token.eq_ignore_ascii_case("stylesheet"));
                if !is_stylesheet {
                    continue;
                }
                ("href", true)
            }
            "img" => ("src", false),
            // A video shows its poster until it has a picture of its own.
            "video" => ("poster", false),
            _ => continue,
        };
        let reference = match (is_stylesheet, element.name.as_str()) {
            (_, "video") => element.attribute(attribute).map(str::to_owned),
            (true, _) => element.attribute(attribute).map(str::to_owned),
            (false, _) => image_source(document, id, viewport),
        };
        let reference = reference.filter(|value| !value.is_empty());
        if let Some(resource) = reference.and_then(|reference| url::resolve(base_url, &reference)) {
            references.push((id, is_stylesheet, resource));
        }
    }
    references
}

/// What relative addresses in a document resolve against.
pub(crate) fn document_base(document: &Document, address: &str) -> String {
    document
        .find_element("base")
        .and_then(|node| document.element(node)?.attribute("href"))
        .and_then(|href| url::resolve(address, href))
        .filter(|base| base.starts_with("http"))
        .unwrap_or_else(|| address.to_owned())
}

/// The address of the picture an `img` element shows, of those it offers.
pub(crate) fn image_source(
    document: &Document,
    node: NodeId,
    viewport: Viewport,
) -> Option<String> {
    let media = css::Media {
        width: viewport.width as f32,
        height: viewport.height as f32,
    };
    // An image that is not in the page yet is loaded all the same.
    if let Some(parent) = document.node(node).parent
        && document
            .element(parent)
            .is_some_and(|e| e.name == "picture")
    {
        for &child in &document.node(parent).children {
            if child == node {
                break;
            }
            let Some(source) = document.element(child).filter(|e| e.name == "source") else {
                continue;
            };
            let kind = source.attribute("type").unwrap_or_default().trim();
            let known = kind.is_empty()
                || ["png", "jpeg", "jpg", "webp", "gif", "svg+xml"]
                    .iter()
                    .any(|name| kind.eq_ignore_ascii_case(&format!("image/{name}")));
            let applies = source
                .attribute("media")
                .is_none_or(|text| media.matches(text));
            if known
                && applies
                && let Some(srcset) = source.attribute("srcset")
                && let Some(chosen) = best_source(srcset, source.attribute("sizes"), media)
            {
                return Some(chosen);
            }
        }
    }
    let element = document.element(node)?;
    element
        .attribute("srcset")
        .and_then(|srcset| best_source(srcset, element.attribute("sizes"), media))
        .or_else(|| element.attribute("src").map(str::to_owned))
}

/// How wide a picture is going to be, as far as the page says.
fn source_width(sizes: Option<&str>, media: css::Media) -> f32 {
    let units = crate::values::Units {
        em: 16.0,
        rem: 16.0,
        vw: media.width,
        vh: media.height,
        ch: 8.0,
        lh: 19.2,
    };
    for part in sizes.unwrap_or_default().split(',') {
        let part = part.trim();
        let (condition, length) = match part.rfind(") ") {
            Some(end) if part.starts_with('(') => part.split_at(end + 1),
            _ => ("", part),
        };
        let tokens = crate::values::tokenize(length.trim());
        if let [token] = &tokens[..]
            && let Some(length) = units.length(token)
            && (condition.is_empty() || media.matches(condition))
        {
            return length.max(1.0);
        }
    }
    media.width
}

fn best_source(srcset: &str, sizes: Option<&str>, media: css::Media) -> Option<String> {
    let gap = [' ', '\t', '\n', '\r', ','];
    let mut found: Vec<(f32, &str)> = Vec::new();
    let mut rest = srcset.trim_start_matches(gap);
    while !rest.is_empty() {
        let end = rest.find(char::is_whitespace).unwrap_or(rest.len());
        let (mut address, after) = rest.split_at(end);
        let mut descriptor = "";
        if let Some(bare) = address.strip_suffix(',') {
            address = bare;
            rest = after;
        } else {
            let stop = after.find(',').unwrap_or(after.len());
            descriptor = after[..stop].trim();
            rest = after.get(stop + 1..).unwrap_or("");
        }
        rest = rest.trim_start_matches(gap);
        let number = |unit: char| descriptor.strip_suffix(unit)?.trim().parse::<f32>().ok();
        let density = match (number('x'), number('w')) {
            (Some(density), _) => density,
            (_, Some(pixels)) => pixels / source_width(sizes, media),
            _ => 1.0,
        };
        found.push((density, address));
    }
    found.sort_by(|a, b| a.0.total_cmp(&b.0));
    let enough = found.iter().find(|(density, _)| *density >= 1.0);
    enough
        .or(found.last())
        .map(|(_, address)| (*address).to_owned())
}

/// Decodes pictures on as many threads as there are cores to spare, since a page may have
/// dozens and some formats are slow to decode.
fn decode_all(pictures: Vec<(NodeId, Vec<u8>)>) -> HashMap<NodeId, Rc<Media>> {
    use std::sync::atomic::{AtomicUsize, Ordering};
    const MOST_THREADS: usize = 8;
    let threads = std::thread::available_parallelism()
        .map_or(1, std::num::NonZero::get)
        .clamp(1, MOST_THREADS)
        .min(pictures.len());
    let next = AtomicUsize::new(0);
    let decode = || {
        let mut done = Vec::new();
        loop {
            let at = next.fetch_add(1, Ordering::Relaxed);
            let Some((_, bytes)) = pictures.get(at) else {
                break;
            };
            done.push((at, crate::image::Image::decode(bytes).ok()));
        }
        done
    };
    let mut still: Vec<Option<crate::image::Image>> = Vec::new();
    still.resize_with(pictures.len(), || None);
    if threads > 1 {
        std::thread::scope(|scope| {
            let workers: Vec<_> = (0..threads).map(|_| scope.spawn(decode)).collect();
            for worker in workers {
                for (at, image) in worker.join().unwrap_or_default() {
                    still[at] = image;
                }
            }
        });
    } else {
        for (at, image) in decode() {
            still[at] = image;
        }
    }
    // What moves, and drawings, are read here, where the page that draws them lives.
    pictures
        .iter()
        .zip(still)
        .filter_map(|((id, bytes), image)| Some((*id, Rc::new(Media::decoded(bytes, image)?))))
        .collect()
}

/// A part of what an element shows as text.
enum Rendered {
    /// Text whose runs of white space show as one space.
    Collapsible(String),
    /// Text shown as it is.
    Kept(String),
    /// At least this many line breaks, where text comes on both sides.
    Break(u8),
}

/// Puts what an element shows as text together, as the standard's rendered text does.
fn join_rendered(pieces: Vec<Rendered>) -> String {
    let mut out = String::new();
    // Whether the space the text ends in may go, at the end of a line.
    let mut loose = false;
    let mut breaks = 0u8;
    for piece in pieces {
        let (text, collapsible) = match piece {
            Rendered::Break(count) => {
                breaks = breaks.max(count);
                continue;
            }
            Rendered::Collapsible(text) => {
                let mut collapsed = String::with_capacity(text.len());
                for c in text.chars() {
                    match c {
                        ' ' | '\t' | '\n' | '\r' | '\u{c}' if collapsed.ends_with(' ') => {}
                        ' ' | '\t' | '\n' | '\r' | '\u{c}' => collapsed.push(' '),
                        other => collapsed.push(other),
                    }
                }
                (collapsed, true)
            }
            Rendered::Kept(text) => (text, false),
        };
        if text.is_empty() {
            continue;
        }
        if breaks > 0 && !out.is_empty() {
            if loose && out.ends_with(' ') {
                out.pop();
            }
            out.extend(std::iter::repeat_n('\n', usize::from(breaks)));
        }
        breaks = 0;
        let at_line_start = out.is_empty() || out.ends_with('\n') || (loose && out.ends_with(' '));
        let text = match collapsible && at_line_start {
            true => text.trim_start_matches(' ').to_owned(),
            false => text,
        };
        if text.is_empty() {
            continue;
        }
        out.push_str(&text);
        loose = collapsible;
    }
    if loose && out.ends_with(' ') {
        out.pop();
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    const HTML: &str = "<title> Shown in the tab </title>\
        <div class='card' style='height: 10px'>one</div>\
        <div class='card wide' style='height: 20px'>two</div><span class='card'>three</span>";

    #[test]
    fn select_returns_matches_in_document_order() -> Result<()> {
        let page = Page::load(HTML, Viewport::default());
        let cards = page.select(".card")?;
        assert_eq!(cards.len(), 3);
        assert_eq!(page.select("div.wide, span")?, cards[1..]);
        assert_eq!(page.select("body > span")?, cards[2..]);
        assert!(matches!(
            page.select("div >> span"),
            Err(Error::Selector(_))
        ));
        Ok(())
    }

    #[test]
    fn bounds_report_where_an_element_is_drawn() -> Result<()> {
        let page = Page::load(HTML, Viewport::default());
        let cards = page.select(".card")?;
        let second = page.bounds(cards[1]);
        assert_eq!(
            second.map(|r| (r.x, r.y, r.width, r.height)),
            Some((8.0, 18.0, 784.0, 20.0))
        );
        // An inline element is bounded by its box on the line; one that is not rendered has no bounds.
        assert_eq!(page.bounds(cards[2]).map(|r| (r.x, r.y)), Some((8.0, 38.0)));
        let title = page.document().find_element("title");
        assert_eq!(title.and_then(|title| page.bounds(title)), None);
        assert_eq!(
            page.hit_test(20.0, 20.0)
                .map(|node| page.enclosing(node, &["div"])),
            Some(Some(cards[1]))
        );
        Ok(())
    }

    #[test]
    fn text_and_title_come_from_the_document() {
        let page = Page::load(HTML, Viewport::default());
        assert_eq!(page.text(), "onetwothree");
        assert_eq!(page.title().as_deref(), Some("Shown in the tab"));
    }

    #[test]
    fn render_matches_the_viewport() {
        let viewport = Viewport {
            width: 40,
            height: 30,
        };
        let image = Page::load(HTML, viewport).render();
        assert_eq!((image.width(), image.height()), (40, 30));
    }

    #[test]
    fn resources_are_requested_by_absolute_url() {
        let html = "<link rel='stylesheet' href='/site.css'><link rel=icon href=i.ico>\
                    <img src='pics/logo.png'><div></div>";
        let mut requested = Vec::new();
        let mut loader = |resource: &str| {
            requested.push(resource.to_owned());
            resource
                .ends_with(".css")
                .then(|| b"div { height: 33px }".to_vec())
        };
        let page = Page::open(
            html,
            "https://example.com/a/index.html",
            Viewport::default(),
            &mut loader,
        );
        assert_eq!(
            requested,
            [
                "https://example.com/site.css",
                "https://example.com/a/pics/logo.png"
            ]
        );
        let div = page
            .document()
            .find_element("div")
            .and_then(|div| page.bounds(div));
        assert_eq!(div.map(|rect| rect.height), Some(33.0));
    }

    const SEEDS: u64 = 25;

    /// A small deterministic random number generator.
    struct Random(u64);

    impl Random {
        fn below(&mut self, limit: usize) -> usize {
            self.0 ^= self.0 << 13;
            self.0 ^= self.0 >> 7;
            self.0 ^= self.0 << 17;
            (self.0 % limit.max(1) as u64) as usize
        }
    }

    const REACTIVE: &str = "<style>\
        :root { --gap: 4px; --ink: #123 } .dark { --ink: #edc; --gap: 9px }\
        body { color: var(--ink); margin: 0 }\
        .a { padding: var(--gap); background: #eee } .b { display: flex; gap: var(--gap) }\
        .c { opacity: .5 } .d { display: none } .e { font-size: 1.5em } .f { transform: scale(2) }\
        .a > :first-child { color: red } .a > :not(:last-child) { margin-bottom: 3px }\
        .b + .a { border: 2px solid blue } .c ~ p { font-weight: bold } p:empty { height: 7px }\
        .dark .a p { background: green } li:nth-child(2n) { padding-left: 11px }\
        :where(.b > :not(:last-child)) { margin-left: 2px } p:empty + p { letter-spacing: 1px }\
        .c:only-child span, li:nth-last-of-type(2) { color: #070 } :is(.e:last-child, .f) > p { width: 60% }\
        .i:first-child ~ div p { text-align: right } div:not(:empty) { outline: 1px solid red }\
        .g { container-type: inline-size } @container (width >= 200px) { .h { width: 33px; height: 5px } }\
        [data-x='1'] { width: 50% } .i { position: absolute; top: 3px } .j { color: rgb(9 9 9) }\
        </style><div id=r class='a'><p>one</p><div class='g'><p class='h'>two</p></div>\
        <ul><li>x</li><li>y</li></ul><input placeholder='type' class='a'></div><p>tail</p>";

    /// Makes one random change below `body`.
    fn shake(doc: &mut Document, random: &mut Random, detached: &mut Vec<NodeId>, shadows: bool) {
        let Some(body) = doc.find_element("body") else {
            return;
        };
        let nodes = doc.subtree(body);
        let node = nodes[random.below(nodes.len())];
        let other = nodes[random.below(nodes.len())];
        match random.below(13) {
            0..=2 => {
                let names: Vec<&str> = (0..random.below(4))
                    .map(|_| "abcdefghij".split_at(random.below(10)).1.split_at(1).0)
                    .collect();
                doc.set_attribute(node, "class", &names.join(" "));
            }
            3 => doc.set_attribute(node, "data-x", ["0", "1"][random.below(2)]),
            4 => doc.remove_attribute(node, "class"),
            5 if node != body => {
                doc.remove(node);
                detached.push(node);
            }
            6 => {
                let name = ["p", "div", "li", "span", "input"][random.below(5)];
                let created = doc.create_element(name);
                doc.set_attribute(created, "placeholder", "hint");
                doc.set_text_content(created, ["", "some words here"][random.below(2)]);
                let _ = doc.insert_before(node, created, doc.node(node).children.first().copied());
            }
            7 => {
                let moved = detached.pop().unwrap_or(node);
                let reference = doc.node(other).children.last().copied();
                // Moving a node into itself is refused, which is fine here.
                if doc.insert_before(other, moved, reference).is_err() && moved != node {
                    detached.push(moved);
                }
            }
            8 if doc.text(node).is_some() => doc.set_text_content(node, "changed text"),
            9 => {
                let dark = random.below(2) == 0;
                doc.set_attribute(body, "class", if dark { "dark" } else { "" });
            }
            10 | 11 if shadows => {
                if let Some(root) = doc.attach_shadow(node, false) {
                    let inner = [
                        "<style>:host { margin-top: 5px } :host(.a) p { color: teal } slot { color: navy } ::slotted(.b) { padding: 2px } p:first-of-type { width: 70% }</style><p>in</p><slot></slot><slot name=n><i>none</i></slot>",
                        "<style>:host(.dark) { color: pink } div ::slotted(*) { opacity: .7 } [part] { height: 9px }</style><div><slot name=n></slot></div><b part=x>b</b>",
                        "<p class='a'><slot></slot></p>",
                    ][random.below(3)];
                    doc.set_inner_html(root, inner);
                }
            }
            12 if shadows => match random.below(4) {
                0 => doc.set_attribute(node, "slot", ["n", ""][random.below(2)]),
                1 => {
                    let roots = doc.shadow_roots();
                    if let Some(&root) = roots.get(random.below(roots.len())) {
                        let inside = doc.subtree(root);
                        let target = inside[random.below(inside.len())];
                        match random.below(4) {
                            0 => doc.set_attribute(target, "class", "a"),
                            1 => doc.set_attribute(target, "name", ["n", "m"][random.below(2)]),
                            2 if target != root => doc.remove(target),
                            _ => doc.adopt_stylesheets(
                                root,
                                vec![
                                    ["p { margin: 1px }", ":host { width: 60% }"][random.below(2)]
                                        .to_owned(),
                                ],
                            ),
                        }
                    }
                }
                _ => doc.set_attribute(node, "part", "x"),
            },
            _ => {
                let copy = doc.clone_node(node, true);
                if random.below(2) == 0 {
                    let _ = doc.append_child(body, copy);
                }
            }
        }
    }

    /// The fragment tree as text, without font slots, which are numbered in order of first use.
    fn dump(page: &Page) -> String {
        format!("{:?}", page.fragments)
            .split("font: ")
            .map(|part| part.trim_start_matches(|c: char| c.is_ascii_digit()))
            .collect()
    }

    #[test]
    fn incremental_updates_match_a_fresh_page() {
        check_updates(REACTIVE, false);
    }

    #[test]
    fn incremental_updates_match_with_shadow_trees() {
        check_updates(
            &format!(
                "<style>::part(x) {{ background: lime }} div::part(x) {{ width: 11px }}</style>{REACTIVE}"
            ),
            true,
        );
    }

    #[test]
    fn incremental_updates_match_with_selectors_that_cannot_be_narrowed_down() {
        check_updates(
            &format!("<style>:is(.a:first-child .c) {{ height: 9px }}</style>{REACTIVE}"),
            true,
        );
    }

    fn check_updates(html: &str, shadows: bool) {
        let viewport = Viewport {
            width: 240,
            height: 160,
        };
        for seed in 1..=SEEDS {
            let mut random = Random(seed.wrapping_mul(0x9E37_79B9_7F4A_7C15));
            let mut page = Page::load(html, viewport);
            let mut detached = Vec::new();
            for step in 0..25 {
                page.mutate(|doc| {
                    for _ in 0..=random.below(3) {
                        shake(doc, &mut random, &mut detached, shadows);
                    }
                });
                // Keep the tree from growing without bound.
                if page.document.ids().count() > 150 {
                    break;
                }
                let fresh = Page::build(
                    page.document.clone(),
                    None,
                    viewport,
                    HashMap::new(),
                    HashMap::new(),
                );
                for id in page.document.flat_subtree(page.document.root()) {
                    assert_eq!(
                        page.style(id),
                        fresh.style(id),
                        "seed {seed} step {step} {id:?}"
                    );
                }
                // Not `assert_eq!`: the dumps are far too long to print.
                let same = dump(&page) == dump(&fresh);
                assert!(same, "layout differs at seed {seed} step {step}");
                assert_eq!(page.render(), fresh.render(), "seed {seed} step {step}");
            }
        }
    }

    #[test]
    fn paint_only_changes_keep_the_layout() -> Result<()> {
        let mut page = Page::load(
            "<style>.on { background: red }</style><div style='height: 20px'></div>",
            Viewport::default(),
        );
        let div = page.select("div")?[0];
        let before = page.bounds(div);
        page.mutate(|doc| doc.set_attribute(div, "class", "on"));
        assert_eq!(page.bounds(div), before);
        assert_eq!(page.render().pixel(20, 15), Some([255, 0, 0, 255]));
        page.mutate(|doc| doc.remove(div));
        assert_eq!(page.bounds(div), None);
        assert_eq!(page.select("div")?, []);
        Ok(())
    }

    #[test]
    fn a_style_element_added_later_applies() -> Result<()> {
        let mut page = Page::load("<p>hi</p>", Viewport::default());
        let paragraph = page.select("p")?[0];
        page.mutate(|doc| {
            let head = doc.find_element("head").unwrap_or(doc.root());
            let style = doc.create_element("style");
            doc.set_text_content(style, "p { height: 77px }");
            doc.append_child(head, style)
        })
        .map_err(|error| Error::Usage(error.to_string()))?;
        assert_eq!(page.bounds(paragraph).map(|r| r.height), Some(77.0));
        Ok(())
    }

    #[test]
    fn links_and_forms_produce_absolute_urls() -> Result<()> {
        let html = "<a href='/about' style='display: block; height: 20px'></a>\
            <form action='/search?old=1'>\
            <input type=hidden name=hl value=en><input name=q size=10>\
            <input type=submit name=go value=Search><input type=submit name=lucky value=Lucky>\
            <input type=checkbox name=safe><input name='' value=skipped></form>";
        let mut page = Page::open(
            html,
            "https://example.com/",
            Viewport::default(),
            &mut |_| None,
        );
        assert_eq!(
            page.link_at(20.0, 15.0).as_deref(),
            Some("https://example.com/about")
        );
        assert_eq!(page.link_at(20.0, 500.0), None);

        let inputs = page.select("input")?;
        let (query, go) = (inputs[1], inputs[2]);
        assert!(page.is_text_field(query) && !page.is_text_field(go));
        page.focus(Some(query));
        page.set_value(query, "rust lang".to_owned());
        assert_eq!(page.value(query), "rust lang");
        assert_eq!(
            page.submission(query),
            Some(net::Request::get(
                "https://example.com/search?hl=en&q=rust+lang&go=Search"
            ))
        );
        assert_eq!(
            page.submission(inputs[3]).map(|request| request.url),
            Some("https://example.com/search?hl=en&q=rust+lang&lucky=Lucky".to_owned())
        );
        assert_eq!(
            page.submission(go).map(|request| request.method),
            Some("GET".to_owned())
        );
        Ok(())
    }

    #[test]
    fn forms_are_posted_in_every_encoding() -> Result<()> {
        let html = "<form id=f method=POST action=/login><input name=user value='a b'>\
            <textarea name=note>one\ntwo</textarea><select name=s><option>x<option selected value=2>y</select>\
            <input type=checkbox name=keep checked><input type=radio name=r value=1>\
            <fieldset disabled><input name=off value=1></fieldset><input type=file name=up>\
            <button name=b value=go>Go</button>\
            <button formaction=/other formmethod=get name=c value=1>Get</button><button type=button>No</button>\
            <button formenctype=multipart/form-data>M</button><button formenctype=text/plain>T</button></form>\
            <input form=f name=far value=1>";
        let page = Page::open(
            html,
            "https://example.com/x",
            Viewport::default(),
            &mut |_| None,
        );
        let buttons = page.select("button")?;
        let sent = |control| {
            let request = page.submission(control).unwrap_or_default();
            let body = String::from_utf8(request.body.unwrap_or_default()).unwrap_or_default();
            (request.method, request.url, request.headers, body)
        };
        let origin = ("Origin".to_owned(), "https://example.com".to_owned());
        let kind = |text: &str| ("Content-Type".to_owned(), text.to_owned());
        assert_eq!(
            sent(page.select("input")?[0]),
            (
                "POST".to_owned(),
                "https://example.com/login".to_owned(),
                vec![kind("application/x-www-form-urlencoded"), origin],
                "user=a+b&note=one%0D%0Atwo&s=2&keep=on&b=go&far=1".to_owned()
            )
        );
        let (method, url, _, _) = sent(buttons[1]);
        assert_eq!(method, "GET");
        assert_eq!(
            url,
            "https://example.com/other?user=a+b&note=one%0D%0Atwo&s=2&keep=on&c=1&far=1"
        );
        assert_eq!(page.submission(buttons[2]), None);
        let (_, _, headers, body) = sent(buttons[3]);
        assert_eq!(
            headers[0],
            kind("multipart/form-data; boundary=----wavelength")
        );
        assert!(body.starts_with(
            "------wavelength\r\nContent-Disposition: form-data; name=\"user\"\r\n\r\na b\r\n"
        ));
        assert!(body.ends_with("\r\n\r\n1\r\n------wavelength--\r\n"));
        let (_, _, headers, body) = sent(buttons[4]);
        assert_eq!(headers[0], kind("text/plain"));
        assert!(body.starts_with("user=a b\r\nnote=one\r\ntwo\r\n"));
        Ok(())
    }

    fn place(html: &str, selector: &str) -> Vec<(f32, f32, f32, f32)> {
        let viewport = Viewport {
            width: 300,
            height: 200,
        };
        let page = Page::load(
            &format!(
                "<!doctype html><style>body{{margin:0;font:10px/10px monospace}}</style>{html}"
            ),
            viewport,
        );
        let found = page.select(selector).unwrap_or_default();
        found
            .into_iter()
            .filter_map(|node| page.bounds(node))
            .map(|r| (r.x, r.y, r.width, r.height))
            .collect()
    }

    #[test]
    fn floats_stack_clear_and_stay_in_their_box() {
        let html = "<style>i{float:left;width:100px;height:20px}</style><i></i><i></i><i style='float:right'></i>\
            <i></i><p style='clear:both;margin:5px 0;height:10px'></p>\
            <div style='overflow:hidden'><i style='height:30px'></i></div><div><i></i></div>\
            <section style='overflow:hidden;height:10px'></section>";
        assert_eq!(
            place(html, "i"),
            [
                (0.0, 0.0, 100.0, 20.0),
                (100.0, 0.0, 100.0, 20.0),
                (200.0, 0.0, 100.0, 20.0),
                (0.0, 20.0, 100.0, 20.0),
                (0.0, 55.0, 100.0, 30.0),
                (0.0, 85.0, 100.0, 20.0),
            ]
        );
        assert_eq!(place(html, "p"), [(0.0, 40.0, 300.0, 10.0)]);
        // What keeps floats out moves over beside them.
        assert_eq!(place(html, "section"), [(100.0, 85.0, 200.0, 10.0)]);
    }

    #[test]
    fn grid_areas_and_names_place_items() {
        let html = "<style>div{display:grid;width:300px;grid-template:'h h' 10px 'n m' 20px / [start] 100px 1fr [stop]}</style>\
            <div><b style='grid-area:m'></b><b style='grid-area:h'></b><b></b><b style='grid-column:start/stop;height:5px'></b></div>";
        assert_eq!(
            place(html, "b"),
            [
                (100.0, 10.0, 200.0, 20.0),
                (0.0, 0.0, 300.0, 10.0),
                (0.0, 10.0, 100.0, 20.0),
                (0.0, 30.0, 300.0, 5.0),
            ]
        );
    }

    #[test]
    fn passwords_are_never_shown() {
        let html =
            "<!doctype html><style>input{width:200px}</style><input type=password value=hunter2>";
        let shown = |html: &str| Page::load(html, Viewport::default()).render();
        let secret = shown(html);
        assert!(secret == shown(&html.replace("hunter2", "letmein")));
        assert!(secret != shown(&html.replace("hunter2", "longer than that")));
    }

    #[test]
    fn boxes_and_menus_keep_what_is_pressed() -> Result<()> {
        let html = "<form action=/s><input type=checkbox name=c><input type=radio name=r value=1 checked>\
            <input type=radio name=r value=2><select name=m><option>a<option disabled>b<option>c</select><button>Go</button></form>";
        let mut page = Page::open(html, "https://a.test/", Viewport::default(), &mut |_| None);
        let controls = page.select("input, select, button")?;
        let sent = |page: &Page| page.submission(controls[4]).map(|request| request.url);
        assert_eq!(sent(&page).as_deref(), Some("https://a.test/s?r=1&m=a"));
        for control in [controls[0], controls[2], controls[3]] {
            assert!(page.press(control));
        }
        assert!(!page.press(controls[4]));
        assert_eq!(
            sent(&page).as_deref(),
            Some("https://a.test/s?c=on&r=2&m=c")
        );
        Ok(())
    }

    #[test]
    fn styles_bring_pictures_from_where_they_are() {
        let svg = b"<svg xmlns='http://www.w3.org/2000/svg' width='10' height='10'><rect width='10' height='10' fill='#0f0'/></svg>";
        let mut asked = Vec::new();
        let mut loader = |url: &str| {
            asked.push(url.to_owned());
            match url {
                "https://a.test/css/s.css" => Some(
                    b"p{width:20px;height:10px;margin:0;background:url(i.svg) no-repeat}".to_vec(),
                ),
                "https://a.test/css/i.svg" => Some(svg.to_vec()),
                _ => None,
            }
        };
        let html = "<!doctype html><link rel=stylesheet href=/css/s.css><style>body{margin:0} q{display:none;background:url(never.png)}</style><p></p><q></q>\
            <img src=x.png srcset='small.png 100w, large.png 900w' sizes=50px style='display:block'>";
        let page = Page::open(
            html,
            "https://a.test/page",
            Viewport::default(),
            &mut loader,
        );
        let image = page.render();
        assert_eq!(image.pixel(5, 5), Some([0, 255, 0, 255]));
        assert_eq!(image.pixel(15, 5), Some([255, 255, 255, 255]));
        assert_eq!(
            asked,
            [
                "https://a.test/css/s.css",
                "https://a.test/small.png",
                "https://a.test/css/i.svg"
            ]
        );
    }

    #[test]
    fn bases_fonts_and_clamped_lines() {
        let html = "<base href='https://cdn.test/x/'><style>#k{font-kerning:none;font-optical-sizing:none}
            #k b{font:16px Arial} #c{display:-webkit-box;-webkit-line-clamp:2;-webkit-box-orient:vertical;
            overflow:hidden;width:60px;font:16px/20px Arial}</style><a href=y>link</a>
            <p id=k>a<b>b</b></p><div id=c>one two three four five six seven</div>";
        let mut loader = |_: &str| None;
        let page = Page::open(html, "https://a.test/", Viewport::default(), &mut loader);
        assert_eq!(page.base().as_deref(), Some("https://cdn.test/x/"));
        let node = |selector: &str| page.select(selector).unwrap_or_default()[0];
        assert_eq!(
            page.link_of(node("a")).as_deref(),
            Some("https://cdn.test/x/y")
        );
        assert!(!page.style(node("#k")).kerning && page.style(node("#k b")).kerning);
        let height = page.bounds(node("#c")).map(|rect| rect.height);
        assert_eq!(height, Some(40.0));
    }

    #[test]
    fn noscript_is_text_once_scripts_run() {
        let html = "<noscript><style>p{color:red}</style><p>no</p></noscript><p id=p>yes</p>";
        let mut page = Page::load(html, Viewport::default());
        let red = |page: &Page| page.style(page.select("#p").unwrap_or_default()[0]).color.r;
        assert_eq!(red(&page), 1.0);
        page.drop_noscript();
        assert_eq!(red(&page), 0.0);
    }

    #[test]
    fn hits_go_by_what_is_on_top() {
        let html = "<style>body{margin:0}div{position:absolute;width:50px;height:50px;left:0;top:0}</style>
            <div id=a style='z-index:2'></div><div id=b style='z-index:1'></div>
            <div id=c style='z-index:3;pointer-events:none'></div>
            <div id=d style='transform:translateX(100px)'></div>";
        let page = Page::load(html, Viewport::default());
        let id = |x: f32| {
            let node = page.hit_test(x, 10.0)?;
            page.document()
                .element(node)?
                .attribute("id")
                .map(str::to_owned)
        };
        assert_eq!(id(10.0).as_deref(), Some("a"));
        assert_eq!(id(110.0).as_deref(), Some("d"));
        assert_eq!(id(70.0), None);
    }

    #[test]
    fn text_in_inline_boxes_is_cut_like_any_other() {
        let cut = |inner: &str, how: &str| {
            let html = format!(
                "<div style='width: 100px; overflow: hidden; white-space: nowrap; \
                 text-overflow: {how}'>{inner}</div>"
            );
            let viewport = Viewport {
                width: 200,
                height: 60,
            };
            Page::load(&html, viewport).render()
        };
        let draw = |inner: &str| cut(inner, "ellipsis");
        let plain = draw("One and two and three and four");
        assert_eq!(draw("<span>One and two and three and four</span>"), plain);
        let nested = "One <span>and <b>two and three</b></span> and four";
        assert_ne!(draw(nested), cut(nested, "clip"));
        // What fits stays as it is.
        let short = "One <span>and <b>two</b></span>";
        assert_eq!(draw(short), cut(short, "clip"));
    }

    /// The shape of Atlas's chat: a shell as tall as the window, with a transcript in it that
    /// scrolls by itself under a header.
    const SHELL: &str = "<style>body { margin: 0 } .shell { height: 100dvh; display: flex; flex-direction: column; overflow: hidden }
        .main { flex: 1 1 0; display: flex; flex-direction: column; min-height: 0; overflow: hidden }
        .row { display: flex; min-height: 0; overflow: hidden; height: 100% } .side { width: 100px; flex: none }
        .content { flex: 1 1 0; overflow: auto; min-height: 0; display: flex; flex-direction: column; min-width: 0 }
        .window { display: flex; height: 100%; min-height: 0 } .column { display: flex; min-width: 0; flex: 1; flex-direction: column }
        header { height: 50px; flex: none } .wrap { flex: 1; min-height: 0; display: flex; flex-direction: column }
        .scroller { min-height: 0; flex: 1; overflow-y: auto; padding: 20px } .scroller p { height: 100px; margin: 0 }</style>
        <div class=shell><div class=main><div class=row><div class=side></div><main class=content><div class=window><div class=column>
        <header>Title</header><div class=wrap><div class=scroller id=s><p>one</p><p>two</p><p>three</p><p>four</p><p>five</p><p id=last>six</p></div></div>
        </div></div></main></div></div></div>";

    #[test]
    fn boxes_that_scroll_by_themselves_take_the_wheel() {
        let mut page = Page::load(
            SHELL,
            Viewport {
                width: 400,
                height: 300,
            },
        );
        let scroller = page
            .document()
            .ids()
            .find(|&id| page.document().element(id).and_then(|e| e.attribute("id")) == Some("s"));
        let Some(scroller) = scroller else {
            panic!("no scroller")
        };
        // 250 tall, holding 600 of paragraphs and 40 of padding.
        assert_eq!(page.element_scroll(scroller), Some((0.0, 250.0, 640.0)));
        assert_eq!(
            page.content_height(),
            300.0,
            "the page itself does not scroll"
        );
        let before = page.hit_test_at(200.0, 100.0, 0.0);
        assert_eq!(page.scroll_inside(200.0, 100.0, 0.0, 120.0), Some(scroller));
        assert_eq!(page.element_scroll(scroller).map(|s| s.0), Some(120.0));
        assert_ne!(
            page.hit_test_at(200.0, 100.0, 0.0),
            before,
            "what is under the mouse moved"
        );
        // At the end it goes no further, and the wheel is left for the page.
        assert_eq!(
            page.scroll_inside(200.0, 100.0, 0.0, 1000.0),
            Some(scroller)
        );
        assert_eq!(page.element_scroll(scroller).map(|s| s.0), Some(390.0));
        assert_eq!(page.scroll_inside(200.0, 100.0, 0.0, 10.0), None);
        // Over the header, nothing scrolls by itself.
        assert_eq!(page.scroll_inside(200.0, 20.0, 0.0, -10.0), None);
        assert_eq!(page.scroll_element(scroller, -5.0), 0.0);
    }

    #[test]
    fn full_rounding_as_tailwind_writes_it() {
        // Tailwind's `rounded-full`, and a radius from its theme under `:root, :host`.
        let html = "<style>@layer theme { :root, :host { --radius-lg: 0.5rem } } body { margin: 0 }
            div { width: 100px; height: 40px; background: #000 } .full { border-radius: calc(infinity * 1px) }
            .lg { border-radius: var(--radius-lg) }</style><div class=full></div><div class=lg></div>";
        let image = Page::load(
            html,
            Viewport {
                width: 200,
                height: 100,
            },
        )
        .render();
        let dark = |x, y| image.pixel(x, y).is_some_and(|[r, ..]| r < 128);
        assert!(
            !dark(1, 1) && !dark(1, 38) && !dark(98, 1),
            "the corners are cut off"
        );
        assert!(
            dark(50, 20) && dark(20, 1),
            "the middle and the straight edge stay"
        );
        assert!(!dark(0, 40) && dark(4, 44), "a corner of 8 pixels");
    }

    #[test]
    fn bands_put_together_draw_what_the_whole_page_does() {
        let html = "<body style='margin:0;font:16px sans-serif'><div style='height:120px;background:linear-gradient(red,blue)'></div>
            <p style='margin:7px 13px;box-shadow:0 0 12px #000;border-radius:9px;padding:10px'>Some text that runs across the seam between two bands</p>
            <div style='height:900px;background:#eee;border:3px dashed #333'></div>";
        let page = Page::load(
            html,
            Viewport {
                width: 300,
                height: 200,
            },
        );
        assert!(page.scrolls_rigidly());
        let (band, scroll, scale) = (100u32, 70u32, 2u32);
        let whole = page.render_scaled(scroll as f32, scale);
        // The bands that cover the view, each painted with room around it, cut and laid down.
        let mut built = Image::new(whole.width(), whole.height(), [0; 4]);
        for index in scroll / band..=(scroll + 199) / band {
            let margin = 48;
            let painted = page.render_band(
                (index * band) as f32 - margin as f32,
                band + 2 * margin,
                scale,
            );
            let start = (i64::from(index * band) - i64::from(scroll)) * i64::from(scale);
            let skip = (-start).max(0) as usize;
            let rows = (band * scale) as usize - skip;
            built.copy_rows(
                &painted,
                (margin * scale) as usize + skip,
                start.max(0) as usize,
                rows,
            );
        }
        // Gradients round a little differently from another starting point, by one level at most.
        let worst = built
            .data()
            .iter()
            .zip(whole.data())
            .map(|(a, b)| a.abs_diff(*b))
            .max();
        assert!(
            worst <= Some(1),
            "the bands differ from the page drawn whole by {worst:?}"
        );
        let sticky =
            "<div style='position:sticky;top:0'>head</div><div style='height:900px'></div>";
        assert!(
            !Page::load(
                sticky,
                Viewport {
                    width: 300,
                    height: 200
                }
            )
            .scrolls_rigidly()
        );
    }

    #[test]
    fn gaps_go_by_their_old_grid_names_too() {
        let html = "<style>body{margin:0}.f{display:flex;grid-column-gap:10px}.c{display:flex;flex-direction:column;grid-row-gap:24px}
            i{display:block;width:20px;height:20px}</style><div class=f><i></i><i></i></div><div class=c><i></i><i></i></div>";
        assert_eq!(
            place(html, "i"),
            [
                (0.0, 0.0, 20.0, 20.0),
                (30.0, 0.0, 20.0, 20.0),
                (0.0, 20.0, 20.0, 20.0),
                (0.0, 64.0, 20.0, 20.0)
            ]
        );
    }

    #[test]
    fn variables_side_by_side_stay_apart() {
        let html =
            "<style>i{display:block;height:10px;background:var(--image,none)var(--color)}</style>
            <i style='--color: rgb(3, 93, 68)'></i>";
        let page = Page::load(
            html,
            Viewport {
                width: 100,
                height: 40,
            },
        );
        assert_eq!(page.render().pixel(50, 13), Some([3, 93, 68, 255]));
    }

    #[test]
    fn pictures_sized_by_a_share_ask_for_no_width_at_their_narrowest() {
        // A picture wider than its grid, at `width: 100%`, takes the grid's width.
        let picture = "<svg xmlns='http://www.w3.org/2000/svg' width='900' height='90'/>";
        let html = format!(
            "<div style='display:grid;grid-template-columns:1fr;width:200px'><img style='width:100%' src=\"data:image/svg+xml,{picture}\"></div>"
        );
        let viewport = Viewport {
            width: 300,
            height: 200,
        };
        let page = Page::open(&html, "about:blank", viewport, &mut |_| None);
        let img = page.select("img").unwrap_or_default();
        let bounds = img.first().and_then(|&node| page.bounds(node));
        let size = bounds.map(|rect| (rect.width, rect.height));
        assert_eq!(size, Some((200.0, 20.0)), "loaded, and as wide as the grid");
    }

    #[test]
    fn grid_items_flow_down_columns_when_asked() {
        // As Chrome places them: around those placed by hand, then down before across.
        let html = "<style>.g{display:grid;width:400px;grid-template-columns:auto auto;grid-auto-flow:column}
            i{display:block;width:40px;height:20px} .c3{grid-area:1/3/2/4} .c2{grid-area:1/2/2/3}</style>
            <div class=g><i></i><i></i><i class=c3></i><i class=c2></i></div>
            <div class=g style='grid-template-rows:auto auto'><i></i><i></i><i></i></div>";
        let at: Vec<(f32, f32)> = place(html, "i")
            .into_iter()
            .map(|(x, y, _, _)| (x, y))
            .collect();
        assert_eq!(
            at,
            [
                (0.0, 0.0),
                (300.0, 0.0),
                (200.0, 0.0),
                (100.0, 0.0),
                (0.0, 20.0),
                (0.0, 40.0),
                (200.0, 20.0)
            ]
        );
    }

    #[test]
    fn negative_margins_pull_up_the_end_of_what_holds_them() {
        // A box that keeps its children's margins ends at the last one's margin, however far up;
        // one that passes it on does not.
        let html =
            "<div style='overflow:hidden'><p style='margin:0 0 -30px;height:100px'></p></div>
            <div style='display:flow-root'><p style='margin:0 0 -130px;height:100px'></p></div>
            <div><p style='margin:0 0 -30px;height:100px'></p></div>";
        let heights: Vec<f32> = place(html, "body > div")
            .into_iter()
            .map(|(_, _, _, h)| h)
            .collect();
        assert_eq!(heights, [70.0, 0.0, 100.0]);
    }

    #[test]
    fn clipped_flex_items_of_a_set_width_keep_it_when_squeezed() {
        // Overlapping badges beside a long text: the badges are not squeezed below their width.
        let html = "<style>.c{display:flex;width:300px} .t{display:flex} .l{width:40px;height:10px;margin-right:-10px;flex:none;overflow:hidden}</style>
            <div class=c><div class=t><div class=l></div><div class=l></div><div class=l></div></div>
            <p style='margin:0'>words words words words words words words words words words words words</p></div>";
        let widths: Vec<f32> = place(html, ".t")
            .into_iter()
            .map(|(_, _, w, _)| w)
            .collect();
        assert_eq!(widths, [90.0]);
    }

    #[test]
    fn grid_items_placed_both_ways_go_first_and_dense_packing_fills_gaps() {
        // As Chrome places them: the item set in both directions takes its cell before the one
        // set in one, and dense packing goes back for the holes.
        let html = "<style>.g{display:grid;grid-template-rows:20px 20px 20px;grid-auto-columns:40px;grid-auto-flow:column dense}
            i{display:block} .big{grid-area:1/2/3/4} .col3{grid-column:3}</style>
            <div class=g><i class=col3></i><i class=big></i><i></i><i></i><i></i><i></i></div>
            <div class=g style='grid-auto-flow:row dense;grid-template-columns:40px 40px 40px;grid-template-rows:none;grid-auto-rows:20px'>
            <i style='grid-column:span 2'></i><i style='grid-column:span 2'></i><i></i><i></i></div>";
        let at: Vec<(f32, f32)> = place(html, "i")
            .into_iter()
            .map(|(x, y, _, _)| (x, y))
            .collect();
        assert_eq!(
            at,
            [
                (80.0, 40.0),
                (40.0, 0.0),
                (0.0, 0.0),
                (0.0, 20.0),
                (0.0, 40.0),
                (40.0, 40.0),
                (0.0, 60.0),
                (0.0, 80.0),
                (80.0, 60.0),
                (80.0, 80.0)
            ]
        );
    }

    #[test]
    fn items_across_tracks_grow_the_tracks_that_have_room() {
        // As Chrome sizes them: a spanning item fills each track up to what its own items want
        // first, and gives what is left to tracks nothing has sized yet.
        let html = "<style>.g{display:grid;grid-template-columns:auto auto auto;gap:12px;width:max-content} i{display:block;height:20px}
            .a{width:140px} .b{width:96px} .c{grid-column:1/3;width:248px} .d{width:30px} .e{grid-column:2/4;width:300px}</style>
            <div class=g><i class=a></i><i class=b></i><i class=d></i><i class=c></i><i class=e></i></div>
            <div class=g style='width:800px'><i class=a style='width:auto'></i><i style='grid-column:1/3;min-width:0'><b style='display:block;width:400px'></b></i></div>";
        let lefts: Vec<(f32, f32)> = place(html, "i")
            .into_iter()
            .map(|(x, _, w, _)| (x, w.round()))
            .collect();
        assert_eq!(
            lefts,
            [
                (0.0, 140.0),
                (152.0, 96.0),
                (341.0, 30.0),
                (0.0, 248.0),
                (152.0, 300.0),
                (0.0, 129.0),
                (0.0, 659.0)
            ]
        );
    }

    #[test]
    fn flexible_rows_leave_the_gaps_an_item_crosses_out_of_what_it_needs() {
        // As Chrome sizes them: an item across a 1fr row, a gap and a 279px row needs 216px of
        // the 1fr row, not 232.
        let html = "<style>.g{display:grid;grid-template-rows:1fr auto 1fr;grid-template-columns:100px 100px;gap:16px} i{display:block}
            .a{grid-area:1/1/3/2;height:511px} .b{grid-area:1/2/2/3;height:100px} .c{grid-area:2/2/3/3;height:279px} .d{grid-area:3/1/4/3;height:50px}</style>
            <div class=g><i class=a></i><i class=b></i><i class=c></i><i class=d></i></div>";
        let tops: Vec<f32> = place(html, "i").into_iter().map(|(_, y, _, _)| y).collect();
        assert_eq!(tops, [0.0, 0.0, 232.0, 527.0]);
    }

    #[test]
    fn items_with_an_aspect_ratio_take_their_width_from_a_definite_height() {
        // As Chrome lays them out: stretched to a container of definite height, a square is as
        // wide as it is tall; in a container whose height comes from its content, it is not.
        let html = "<style>.q{aspect-ratio:1;flex:none} .q p{margin:0;padding-top:80%}</style>
            <div style='display:flex;height:200px;width:500px'><div class=q><p></p></div><div style='flex:1'>text</div></div>
            <div style='display:flex;width:500px'><div class=q><p></p></div><div style='flex:1;height:120px'>text</div></div>";
        let squares: Vec<(f32, f32)> = place(html, ".q")
            .into_iter()
            .map(|(_, _, w, h)| (w, h))
            .collect();
        assert_eq!(squares, [(200.0, 200.0), (0.0, 120.0)]);
    }

    #[test]
    fn styles_can_be_brought_up_to_date_without_laying_the_page_out() {
        let viewport = Viewport {
            width: 300,
            height: 200,
        };
        let mut page = Page::load("<div style='width:50px;height:10px'></div>", viewport);
        let div = page.select("div").unwrap_or_default()[0];
        let width = |page: &Page| page.bounds(div).map(|rect| rect.width);
        page.document_mut()
            .set_attribute(div, "style", "width:120px;height:10px;color:red");
        page.update_styles();
        // The style is new, the boxes are as they were, and the page knows it is behind.
        assert_eq!(
            page.style(div).color,
            crate::values::Rgba::from_u8(255, 0, 0, 255)
        );
        assert_eq!(width(&page), Some(50.0));
        assert!(page.has_changes());
        page.update();
        assert_eq!(width(&page), Some(120.0));
        assert!(!page.has_changes());
    }

    #[test]
    fn has_selectors_see_classes_change_but_not_style_attributes() {
        // A change to what an element declares itself cannot change what `:has()` matches,
        // so it restyles only that element; a class can, so it restyles the document.
        let viewport = Viewport {
            width: 300,
            height: 200,
        };
        let html = "<style>.a:has(.x) { color: rgb(255, 0, 0) } p { color: rgb(0, 0, 255) }
            .y { color: rgb(0, 255, 0) }</style>\
            <div class=a><p>one</p></div><div class=b>two</div>";
        let mut page = Page::load(html, viewport);
        let (a, p, b) = match page.select(".a, p, .b").unwrap_or_default()[..] {
            [a, p, b] => (a, p, b),
            _ => panic!("three elements"),
        };
        let red = crate::values::Rgba::from_u8(255, 0, 0, 255);
        let element = |name: &str, class: &str| crate::dom::Element {
            name: name.to_owned(),
            attributes: vec![("class".to_owned(), class.to_owned())],
        };
        page.document_mut()
            .set_attribute(b, "style", "color: rgb(0, 128, 0)");
        page.update_styles();
        assert_eq!(
            page.style(b).color,
            crate::values::Rgba::from_u8(0, 128, 0, 255)
        );
        assert_ne!(page.style(a).color, red);
        // A class no `:has()` names still restyles its element.
        page.document_mut().set_attribute(p, "class", "y");
        page.update_styles();
        assert_eq!(
            page.style(p).color,
            crate::values::Rgba::from_u8(0, 255, 0, 255)
        );
        assert_ne!(page.style(a).color, red);
        page.document_mut().set_attribute(p, "class", "x");
        page.update_styles();
        assert_eq!(page.style(a).color, red);
        page.document_mut().set_attribute(p, "class", "");
        page.update_styles();
        assert_ne!(page.style(a).color, red);
        // Elements coming and going: one no `:has()` is about, then one it is.
        let other = page
            .document_mut()
            .append(b, NodeData::Element(element("i", "")));
        page.update_styles();
        assert_ne!(page.style(a).color, red);
        let had = page
            .document_mut()
            .append(a, NodeData::Element(element("span", "x")));
        page.update_styles();
        assert_eq!(page.style(a).color, red);
        page.document_mut().remove(had);
        page.update_styles();
        assert_ne!(page.style(a).color, red);
        assert!(page.document().is_connected(other));
    }

    #[test]
    fn what_children_see_of_a_changed_style_attribute_reaches_them() {
        // A `style` attribute change restyles below it only what can see it; everything that
        // can must still come out as a full restyle would have it.
        let viewport = Viewport {
            width: 300,
            height: 200,
        };
        let html = "<style>.open .item { color: rgb(0, 0, 255) } .lean { transform: inherit }
            .warm { color: rgb(1, 1, 1) } [data-lit] { color: rgb(2, 2, 2) }
            [data-near] .item { color: rgb(3, 3, 3) }
            .rem { padding-left: 1rem }</style>
            <div id=p><span class=item>a</span><span class=lean>b</span><span class=rem>c</span>
            <span id=v style='color: var(--c, rgb(1, 2, 3))'>d</span></div>";
        let mut page = Page::load(html, viewport);
        let one = |page: &Page, selector: &str| page.select(selector).unwrap_or_default()[0];
        let (p, item, lean, rem, v) = (
            one(&page, "#p"),
            one(&page, ".item"),
            one(&page, ".lean"),
            one(&page, ".rem"),
            one(&page, "#v"),
        );
        let html_element = one(&page, "html");
        let rgb = |r, g, b| crate::values::Rgba::from_u8(r, g, b, 255);
        let change = |page: &mut Page, node, name: &str, value: &str| {
            page.document_mut().set_attribute(node, name, value);
            page.update();
        };
        change(
            &mut page,
            p,
            "style",
            "color: rgb(255, 0, 0); transform: scale(2)",
        );
        assert_eq!(page.style(item).color, rgb(255, 0, 0), "inherited");
        assert_ne!(
            page.style(lean).transform,
            page.style(rem).transform,
            "leaning on it"
        );
        change(&mut page, p, "style", "--c: rgb(9, 9, 9)");
        assert_eq!(page.style(v).color, rgb(9, 9, 9), "custom property");
        change(&mut page, p, "data-lit", "");
        assert_eq!(
            page.style(item).color,
            rgb(2, 2, 2),
            "an attribute only its element sees"
        );
        change(&mut page, p, "data-near", "");
        assert_eq!(
            page.style(item).color,
            rgb(3, 3, 3),
            "an attribute others see"
        );
        page.document_mut().remove_attribute(p, "data-near");
        page.document_mut().remove_attribute(p, "data-lit");
        page.update();
        change(&mut page, p, "class", "warm");
        assert_eq!(
            page.style(item).color,
            rgb(1, 1, 1),
            "a class only its element sees"
        );
        change(&mut page, p, "class", "open");
        assert_eq!(page.style(item).color, rgb(0, 0, 255), "selector");
        change(&mut page, p, "style", "display: flex");
        assert_eq!(
            page.style(item).display,
            style::Display::Block,
            "blockified"
        );
        let before = page.style(rem).padding_left;
        change(&mut page, html_element, "style", "font-size: 32px");
        assert_ne!(page.style(rem).padding_left, before, "rem");
    }

    #[test]
    fn later_siblings_see_classes_and_attributes_through_combinators() {
        let viewport = Viewport {
            width: 300,
            height: 200,
        };
        let html = "<style>.on + i { color: rgb(1, 2, 3) } [data-x] ~ u { color: rgb(4, 5, 6) }</style>\
            <b></b><i></i><u></u>";
        let mut page = Page::load(html, viewport);
        let one = |page: &Page, selector: &str| page.select(selector).unwrap_or_default()[0];
        let (b, i, u) = (one(&page, "b"), one(&page, "i"), one(&page, "u"));
        let rgb = |r, g, b| crate::values::Rgba::from_u8(r, g, b, 255);
        page.document_mut().set_attribute(b, "class", "on");
        page.document_mut().set_attribute(b, "data-x", "");
        page.update();
        assert_eq!(page.style(i).color, rgb(1, 2, 3));
        assert_eq!(page.style(u).color, rgb(4, 5, 6));
        // What only `b` itself shows does not reach them.
        page.document_mut().set_attribute(b, "style", "color: red");
        page.update();
        assert_eq!(page.style(i).color, rgb(1, 2, 3));
    }

    #[test]
    fn videos_take_the_size_of_their_frames_or_poster_or_the_size_every_browser_gives_them() {
        let viewport = Viewport {
            width: 800,
            height: 400,
        };
        let poster = |width: u32, height: u32| {
            let bytes = Image::new(width, height, [0, 0, 200, 255])
                .encode()
                .unwrap_or_default();
            let encoded: String = bytes.iter().map(|byte| format!("%{byte:02X}")).collect();
            format!("data:image/png,{encoded}")
        };
        let html = format!(
            "<video></video><video poster='{}'></video><video width=100 poster='{}'></video>",
            poster(64, 32),
            poster(40, 20)
        );
        let mut page = Page::open(&html, "about:blank", viewport, &mut |_| None);
        let sizes = |page: &Page| -> Vec<(f32, f32)> {
            let videos = page.select("video").unwrap_or_default();
            let bounds = videos.into_iter().filter_map(|node| page.bounds(node));
            bounds.map(|rect| (rect.width, rect.height)).collect()
        };
        assert_eq!(sizes(&page), [(300.0, 150.0), (64.0, 32.0), (100.0, 50.0)]);
        // Once it plays, its frames say how large it is, however small they come.
        let first = page.select("video").unwrap_or_default()[0];
        page.show_frame(first, Image::new(16, 9, [9, 9, 9, 255]), (640, 360));
        page.update();
        assert_eq!(sizes(&page)[0], (640.0, 360.0));
        assert!(page.animate(0.0), "a new frame is something to draw");
        assert!(!page.animate(1.0));
    }

    #[test]
    fn pictures_decoded_together_all_arrive() {
        let png = |color: [u8; 4], side: u32| {
            let bytes = Image::new(side, side, color).encode().unwrap_or_default();
            let encoded: String = bytes.iter().map(|byte| format!("%{byte:02X}")).collect();
            format!("data:image/png,{encoded}")
        };
        let html = format!(
            "<img src='{}'><img src='{}'><img src='{}'><img src='not a picture'>",
            png([255, 0, 0, 255], 3),
            png([0, 255, 0, 255], 5),
            png([0, 0, 255, 255], 7)
        );
        let viewport = Viewport {
            width: 300,
            height: 200,
        };
        let page = Page::open(&html, "about:blank", viewport, &mut |_| None);
        let widths: Vec<f32> = page
            .select("img")
            .unwrap_or_default()
            .into_iter()
            .filter_map(|node| page.bounds(node).map(|rect| rect.width))
            .collect();
        assert_eq!(widths[..3], [3.0, 5.0, 7.0]);
    }

    #[test]
    fn gradients_are_painted_on_boxes_moved_off_whole_pixels() {
        // Carousels centre their slides by percentages, which leaves them between pixels.
        // The colours are Chrome's, to within its dithering.
        let html = "<style>body{margin:0;background:#fff} div{position:absolute;width:140px;height:100px;transform:translate(0.5px,0)}</style>
            <div style='left:20px;top:20px;background-image:linear-gradient(#c2410c,#1d2026)'></div>
            <div style='left:200px;top:20px;background-image:linear-gradient(90deg,#035d44 0 30%,#e9c46a 30% 60%,#3bd3fd 60%)'></div>";
        let viewport = Viewport {
            width: 400,
            height: 140,
        };
        let image = Page::load(html, viewport).render();
        let near = |at: (u32, u32), chrome: [u8; 3]| {
            let pixel = image.pixel(at.0, at.1).unwrap_or_default();
            let close = (0..3).all(|i| pixel[i].abs_diff(chrome[i]) <= 2);
            assert!(close, "{at:?}: {pixel:?} where Chrome has {chrome:?}");
        };
        near((60, 20), [193, 64, 12]);
        near((60, 60), [127, 51, 22]);
        near((60, 110), [44, 35, 35]);
        // Half of the first column is covered, and a pixel on a hard stop takes the later colour.
        near((20, 60), [191, 153, 139]);
        near((242, 60), [233, 196, 106]);
        near((241, 60), [3, 93, 68]);
    }

    #[test]
    fn pages_scroll_as_far_as_what_overflows_the_root() {
        // Sites often make the root as tall as the window; what goes past it still scrolls.
        let viewport = Viewport {
            width: 300,
            height: 200,
        };
        let tall = "<style>html{height:100%} body{margin:0;height:100%}</style><div style='height:1500px'></div>
            <div style='position:fixed;top:0;height:5000px'></div>";
        assert_eq!(Page::load(tall, viewport).content_height(), 1500.0);
        let clipped =
            "<style>html{height:100%;overflow:hidden}</style><div style='height:1500px'></div>";
        assert_eq!(Page::load(clipped, viewport).content_height(), 200.0);
    }
}
