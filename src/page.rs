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

use crate::dom::{Document, NodeId};
use crate::engine::canvas::{Bitmap, Picture};
use crate::engine::cascade::{StyleEngine, StyleTree};
use crate::engine::layout::replaced::{chosen_option, menu_options};
use crate::engine::layout::{self, BoxFragment, Layout, Rect};
use crate::engine::media::Media;
use crate::engine::paint;
use crate::engine::raster::Path;
use crate::engine::style::{self, ComputedStyle};
use crate::engine::text::{FontContext, FontFace, FontMetrics, WebFont, parse_font_face};
use crate::error::{Error, Result};
use crate::image::Image;
use crate::profile::Profile;
use crate::sfnt::PathCommand;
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
    fonts: Rc<FontContext>,
    /// The web fonts loaded so far, kept so that more can be added.
    web_fonts: Vec<WebFont>,
    /// The parsed stylesheets, kept until one of them or the viewport changes.
    engine: Rc<StyleEngine>,
    /// The size of each query container in the last layout.
    containers: HashMap<NodeId, (f32, f32)>,
    tree: StyleTree,
    /// The fragment tree before relative, sticky and fixed offsets are applied.
    flow: Option<BoxFragment>,
    /// The fragment tree as it rests with the page scrolled to the top.
    fragments: Option<BoxFragment>,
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
            &[],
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
        let mut images = HashMap::new();
        let mut web_fonts = Vec::new();
        let mut load_fonts =
            |css: &str, base: &str, loader: &mut dyn FnMut(&str) -> Option<Vec<u8>>| {
                for face in font_faces(css, base) {
                    if let Some(data) = loader(&face.url) {
                        web_fonts.push(face.loaded(data));
                    }
                }
            };
        for id in document.ids() {
            if document
                .element(id)
                .is_some_and(|element| element.name == "style")
            {
                load_fonts(&document.text_content(id), base_url, loader);
            }
        }
        for (id, is_stylesheet, resource) in resource_references(&document, base_url, viewport) {
            let Some(bytes) = url::data(&resource).or_else(|| loader(&resource)) else {
                continue;
            };
            if is_stylesheet {
                let text = String::from_utf8_lossy(&bytes).into_owned();
                load_fonts(&text, &resource, loader);
                stylesheets.insert(id, css::absolute_urls(&text, &resource));
            } else if let Some(picture) = Media::decode(&bytes) {
                images.insert(id, Rc::new(picture));
            }
        }
        let mut page = Self::build(
            document,
            Some(base_url.to_owned()),
            viewport,
            stylesheets,
            images,
            &web_fonts,
        );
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
                let absolute = match &self.base_url {
                    Some(base) => url::resolve(base, &address)?,
                    None => address.to_string(),
                };
                Some((address, absolute))
            })
            .collect()
    }

    /// Gives the page a picture its styles asked for, or says that there is none.
    pub fn add_picture(&mut self, address: &str, bytes: Option<&[u8]>) {
        let picture = bytes.and_then(Media::decode).map(Rc::new);
        // A mask that arrives uncovers what it hid.
        self.revision += u64::from(picture.is_some());
        self.pictures.insert(Rc::from(address), picture);
    }

    /// Gives the page the pictures its styles ask for, as far as `loader` has them.
    fn take_pictures(&mut self, loader: &mut dyn FnMut(&str) -> Option<Vec<u8>>) {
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
        Ok(Self::from_response(&response, viewport, None))
    }

    /// Opens a document that has been loaded, fetching what it needs.
    pub fn from_response(
        response: &net::Response,
        viewport: Viewport,
        profile: Option<&Profile>,
    ) -> Self {
        let html = response.text();
        let mut fetched = HashMap::new();
        Self::fetch_resources(&html, &response.url, viewport, &mut fetched, profile);
        let mut loader = |resource: &str| fetched.get(resource).cloned().flatten();
        let mut page = Self::open(&html, &response.url, viewport, &mut loader);
        page.fetch_pictures(&mut fetched, profile);
        page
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

        // Fonts are only known once the stylesheets that name them have arrived.
        let mut fonts: Vec<String> = Vec::new();
        for url in &resources {
            if let Some(Some(body)) = fetched.get(url)
                && !body.contains(&0)
            {
                fonts.extend(Self::font_urls(&String::from_utf8_lossy(body), url));
            }
        }
        let document = html::parse(html);
        for id in document.ids() {
            if document.element(id).is_some_and(|e| e.name == "style") {
                fonts.extend(Self::font_urls(&document.text_content(id), base_url));
            }
        }
        fonts.sort();
        fonts.dedup();
        fetch_missing(&fonts, fetched);
    }

    /// Sets the address relative references resolve against, as `history.pushState` does.
    pub fn set_url(&mut self, url: &str) {
        self.base_url = Some(url.to_owned());
    }

    /// The fonts a stylesheet asks for, as absolute URLs.
    pub fn font_urls(css: &str, base: &str) -> Vec<String> {
        font_faces(css, base)
            .into_iter()
            .map(|face| face.url)
            .collect()
    }

    /// Gives a `link` element its stylesheet, with any fonts it uses. `base` is the stylesheet's address.
    pub fn add_stylesheet(
        &mut self,
        link: NodeId,
        css: &str,
        base: &str,
        loader: &mut dyn FnMut(&str) -> Option<Vec<u8>>,
    ) {
        for face in font_faces(css, base) {
            if let Some(data) = loader(&face.url) {
                self.web_fonts.push(face.loaded(data));
            }
        }
        self.fonts = Rc::new(FontContext::new(&self.web_fonts));
        self.paint_cache = Rc::default();
        self.stylesheets.insert(link, css::absolute_urls(css, base));
        self.document.take_changes();
        self.restyle();
        self.revision += 1;
    }

    /// Gives an `img` element its picture. Formats that cannot be decoded are ignored.
    pub fn add_image(&mut self, node: NodeId, bytes: &[u8]) -> bool {
        match Media::decode(bytes) {
            Some(picture) => {
                self.update();
                self.images.insert(node, Rc::new(picture));
                self.relayout();
                self.revision += 1;
                true
            }
            None => false,
        }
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
        web_fonts: &[WebFont],
    ) -> Self {
        let size = (viewport.width as f32, viewport.height as f32);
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
            fonts: Rc::new(FontContext::new(web_fonts)),
            web_fonts: web_fonts.to_vec(),
            tree: StyleTree::default(),
            flow: None,
            fragments: None,
            revision: 0,
            canvases: HashMap::new(),
            paint_cache: Rc::default(),
        };
        page.restyle_all();
        page
    }

    /// Reads the stylesheets again, then computes every style and lays the page out.
    fn restyle(&mut self) {
        let size = (self.viewport.width as f32, self.viewport.height as f32);
        self.engine = Rc::new(StyleEngine::new(&self.document, &self.stylesheets, size));
        self.containers.clear();
        self.restyle_all();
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
        self.document.has_changes()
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
        let changes = self.document.take_changes();
        if changes.is_empty() {
            return;
        }
        self.revision += 1;
        if changes.stylesheets {
            self.restyle();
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
        let restyled =
            self.engine
                .update(&self.document, &mut self.tree, &affected, &self.containers);
        if changes.layout || restyled.layout {
            let measured = self.relayout();
            if measured != self.containers {
                self.containers = measured;
                self.restyle_all();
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

    /// Lays the page out with the styles it has, returning the size of each query container.
    fn relayout(&mut self) -> HashMap<NodeId, (f32, f32)> {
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
        self.fragments = self
            .flow
            .as_ref()
            .map(|flow| layout::place(flow, self.viewport.height, 0.0));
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
            .map_or(0.0, |root| root.rect.bottom().to_f32())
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
            .map_or(0, |root| root.rect.bottom().round());
        self.paint(content.max(self.viewport.height as i32) as u32, 0.0, scale)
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
            (Some(flow), true) => Some(layout::place(flow, self.viewport.height, scroll_y)),
            _ => None,
        };
        let scene = paint::Scene {
            doc: &self.document,
            tree: &self.tree,
            fonts: &self.fonts,
            images: &self.images,
            values: &self.values,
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
        layout::place(self.flow.as_ref()?, self.viewport.height, scroll_y).bounds(node)
    }

    /// The text of the document body.
    pub fn text(&self) -> String {
        self.document
            .find_element("body")
            .map(|body| self.document.text_content(body))
            .unwrap_or_default()
    }

    /// The node drawn at a point in page coordinates.
    pub fn hit_test(&self, x: f32, y: f32) -> Option<NodeId> {
        self.fragments.as_ref()?.hit_test(x, y)
    }

    /// The node drawn at a point in the viewport, with the page scrolled down by `scroll_y`.
    pub fn hit_test_at(&self, x: f32, y: f32, scroll_y: f32) -> Option<NodeId> {
        layout::place(self.flow.as_ref()?, self.viewport.height, scroll_y).hit_test(x, y + scroll_y)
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
        let link = self.enclosing(self.hit_test(x, y)?, &["a"])?;
        let reference = self.document.element(link)?.attribute("href")?;
        match &self.base_url {
            Some(base) => url::resolve(base, reference),
            None => Some(reference.to_owned()),
        }
    }

    /// The form control at a point, if there is one.
    pub fn control_at(&self, x: f32, y: f32) -> Option<NodeId> {
        self.enclosing(
            self.hit_test(x, y)?,
            &["input", "textarea", "button", "select"],
        )
    }

    /// Whether the control accepts typed text, as opposed to being a button or a checkbox.
    pub fn is_text_field(&self, control: NodeId) -> bool {
        self.document.element(control).is_some_and(|element| {
            let kind = element
                .attribute("type")
                .unwrap_or("text")
                .to_ascii_lowercase();
            element.name == "textarea"
                || element.name == "input"
                    && !matches!(
                        kind.as_str(),
                        "submit"
                            | "button"
                            | "reset"
                            | "checkbox"
                            | "radio"
                            | "hidden"
                            | "image"
                            | "file"
                    )
        })
    }

    /// The form field that has keyboard focus.
    pub fn focused(&self) -> Option<NodeId> {
        self.focused
    }

    /// Moves keyboard focus to a form field, or away from all of them.
    pub fn focus(&mut self, field: Option<NodeId>) {
        self.focused = field;
    }

    /// The current text of a form field: what was typed, or else its `value` attribute.
    pub fn value(&self, field: NodeId) -> String {
        match (self.values.get(&field), self.document.element(field)) {
            (Some(typed), _) => typed.clone(),
            (None, Some(element)) if element.name == "textarea" => {
                let text = self.document.text_content(field);
                text.strip_prefix('\n').unwrap_or(&text).to_owned()
            }
            (None, element) => element
                .and_then(|element| element.attribute("value"))
                .unwrap_or_default()
                .to_owned(),
        }
    }

    /// Replaces the text of a form field.
    pub fn set_value(&mut self, field: NodeId, value: String) {
        if self.values.get(&field) != Some(&value) {
            self.update();
            self.values.insert(field, value);
            self.relayout();
            self.revision += 1;
        }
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
            _ if element.attribute("disabled").is_some() => false,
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
        let target = match &self.base_url {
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
            _ => continue,
        };
        let reference = match is_stylesheet {
            true => element.attribute(attribute).map(str::to_owned),
            false => image_source(document, id, viewport),
        };
        let reference = reference.filter(|value| !value.is_empty());
        if let Some(resource) = reference.and_then(|reference| url::resolve(base_url, &reference)) {
            references.push((id, is_stylesheet, resource));
        }
    }
    references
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

/// The `@font-face` rules of a stylesheet, with their URLs made absolute.
fn font_faces(css_text: &str, base: &str) -> Vec<FontFace> {
    if !css_text.contains("@font-face") {
        return Vec::new();
    }
    let media = css::Media {
        width: 1024.0,
        height: 768.0,
    };
    css::parse(css_text, media)
        .font_faces
        .iter()
        .filter_map(|declarations| {
            let face = parse_font_face(declarations)?;
            let url = url::resolve(base, &face.url)?;
            Some(FontFace { url, ..face })
        })
        .collect()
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
                    &[],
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
}
