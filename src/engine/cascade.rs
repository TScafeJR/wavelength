//! The cascade: matches rules to elements and computes a style for every node.
//!
//! Declarations are ordered by importance, origin, cascade layer, specificity
//! and source order. Custom properties are resolved first so `var()` can be
//! substituted into everything else.

use std::borrow::Cow;
use std::collections::{HashMap, HashSet};
use std::rc::Rc;

use super::style::{
    ComputedStyle, Cx, Display, Float, LineHeight, Overflow, Position, expand_shorthand,
};
use crate::css::{self, Declaration, Media, PseudoElement, Specificity, Stylesheet};
use crate::dom::{Changes, Document, Element, NodeId, State};
use crate::values::{Token, Units, tokenize};

/// The built-in stylesheet, modelled on Chrome's.
const USER_AGENT_CSS: &str = "
html, body, div, section, article, header, footer, main, nav, aside, p, h1, h2, h3, h4, h5, h6,
ul, ol, dl, dt, dd, form, center, blockquote, pre, hr, address, figure, figcaption, fieldset,
details, summary, hgroup, search, menu, legend, optgroup, dir, listing, xmp, plaintext { display: block }
li { display: list-item }
head, base, link, meta, script, style, title, template, datalist, option, area, param,
source, track, dialog:not([open]), audio, object, embed, noscript, [hidden] { display: none }
video { object-fit: contain }
body { margin: 8px }
p, dl, ul, ol, menu, pre, figure, dir, listing, xmp { margin: 1em 0 }
blockquote, figure { margin: 1em 40px }
ul, ol, menu, dir { padding-left: 40px }
ol { list-style-type: decimal }
ul ul, ol ul { list-style-type: circle }
ul ul, ul ol, ol ul, ol ol { margin: 0 }
dd { margin-left: 40px }
h1 { font-size: 2em; margin: 0.67em 0; font-weight: bold }
h2 { font-size: 1.5em; margin: 0.83em 0; font-weight: bold }
h3 { font-size: 1.17em; margin: 1em 0; font-weight: bold }
h4 { margin: 1.33em 0; font-weight: bold }
h5 { font-size: 0.83em; margin: 1.67em 0; font-weight: bold }
h6 { font-size: 0.67em; margin: 2.33em 0; font-weight: bold }
b, strong, th { font-weight: bold }
i, em, cite, var, dfn, address { font-style: italic }
small { font-size: smaller }
big { font-size: larger }
sub { vertical-align: sub; font-size: smaller }
sup { vertical-align: super; font-size: smaller }
code, kbd, samp, tt, pre, listing, xmp, plaintext { font-family: monospace }
mark { background-color: #ff0; color: #000 }
a:link { color: #0000ee; text-decoration: underline; cursor: pointer }
u, ins { text-decoration: underline }
s, strike, del { text-decoration: line-through }
center { text-align: -webkit-center }
pre, listing, xmp, plaintext { white-space: pre }
nobr { white-space: nowrap }
hr { border: 1px inset #808080; margin: 8px auto; overflow: hidden; color: gray }
table { display: table; border-spacing: 2px; border-color: gray; box-sizing: border-box; text-indent: 0 }
thead, tbody, tfoot { display: table-row-group; vertical-align: middle }
tr { display: table-row }
td, th { display: table-cell; padding: 1px; vertical-align: middle }
th { text-align: -wavelength-heading }
caption { display: table-caption; text-align: center }
img, canvas, iframe { display: inline-block }
iframe { border: 2px inset; border-color: #9a9a9a #eee #eee #9a9a9a }
iframe[frameborder='0'] { border: 0 }
svg { display: inline-block; overflow: hidden }
slot { display: contents }
input, textarea, select, button { display: inline-block; font-size: 13.333px; font-weight: normal;
  font-style: normal; color: #000; line-height: normal; text-align: start; text-indent: 0;
  text-transform: none; letter-spacing: normal; word-spacing: normal; font-family: Arial, system-ui }
input, select { white-space: nowrap }
a[href], area[href] { cursor: pointer }
select, button, label, summary { cursor: default }
input, textarea { cursor: text }
input[type=checkbox i], input[type=radio i], input[type=range i], input[type=file i], input[type=image i],
input[type=submit i], input[type=button i], input[type=reset i], input[type=color i] { cursor: default }
input, textarea, select { background-color: #fff; border: 2px -wavelength-control #767676; padding: 1px 2px }
select { border-width: 1px; padding: 0 }
textarea { border-width: 1px }
input[type=checkbox i], input[type=radio i], input[type=range i], input[type=file i], input[type=image i] {
  background-color: transparent; border: 0; padding: 0 }
input[type=checkbox i] { margin: 3px 3px 3px 4px; box-sizing: border-box }
input[type=radio i] { margin: 3px 3px 0 5px; box-sizing: border-box }
input[type=range i] { margin: 2px }
progress, meter { display: inline-block; box-sizing: border-box; vertical-align: -0.2em }
textarea { white-space: pre-wrap; overflow-wrap: break-word; font-family: monospace; padding: 2px;
  overflow: auto }
button, input[type=submit i], input[type=button i], input[type=reset i] {
  background-color: #efefef; border: 2px -wavelength-control #767676; padding: 1px 6px; text-align: center;
  box-sizing: border-box }
fieldset { margin: 0 2px; padding: 0.35em 0.75em 0.625em; border: 2px groove #c0c0c0; min-width: min-content }
legend { padding: 0 2px; width: fit-content }
input[type=date i], input[type=time i], input[type=datetime-local i], input[type=month i], input[type=week i] {
  font-family: monospace; cursor: default }
input[type=file i] { background-color: transparent; border: 0; padding: 0; cursor: default }
input[type=color i] { width: 50px; height: 27px; padding: 1px 2px; border: 1px solid #767676; border-radius: 0;
  background-color: #efefef; box-sizing: border-box; cursor: default }
:focus-visible { outline: auto 1px rgb(0, 95, 204) }
a:any-link:focus-visible { outline-offset: 1px }
input[type=checkbox i]:focus-visible, input[type=radio i]:focus-visible { outline-offset: 2px }
input[type=hidden i] { display: none }
summary { display: list-item; list-style-type: none }
input:disabled, textarea:disabled { color: #545454; background-color: rgba(239, 239, 239, 0.3);
  border-color: rgba(118, 118, 118, 0.3); cursor: default }
select:disabled { color: gray; border-color: rgba(118, 118, 118, 0.3); opacity: 0.7 }
button:disabled, input[type=submit i]:disabled, input[type=button i]:disabled, input[type=reset i]:disabled {
  color: rgba(16, 16, 16, 0.3); background-color: rgba(239, 239, 239, 0.3); border-color: rgba(118, 118, 118, 0.3) }
input[type=checkbox i]:disabled, input[type=radio i]:disabled, input[type=range i]:disabled,
input[type=file i]:disabled, input[type=image i]:disabled { background-color: transparent }
::placeholder { color: #757575 }
";

/// A declaration matched to an element, with what decides its place in the cascade.
struct Matched<'a> {
    important: bool,
    /// 0 for the user agent, 1 for the author.
    origin: u8,
    /// How far out the tree is that it comes from.
    tree: i8,
    /// Layer rank among declarations of the same importance; higher wins.
    layer: usize,
    specificity: Specificity,
    order: usize,
    name: Cow<'a, str>,
    value: Cow<'a, str>,
}

/// Rules indexed by what their subject compound requires, as (rule, selector) pairs.
#[derive(Default)]
struct RuleIndex {
    by_id: HashMap<String, Vec<(usize, usize)>>,
    by_class: HashMap<String, Vec<(usize, usize)>>,
    by_tag: HashMap<String, Vec<(usize, usize)>>,
    universal: Vec<(usize, usize)>,
    host: Vec<(usize, usize)>,
    slotted: Vec<(usize, usize)>,
    parts: Vec<(usize, usize)>,
    /// What the elements `::before` and `::after` rules are about carry.
    generating: Keys,
}

/// The ids, classes and names that some rules' elements carry, or any element at all.
#[derive(Debug, Clone, Default)]
struct Keys {
    any: bool,
    ids: HashSet<String>,
    classes: HashSet<String>,
    tags: HashSet<String>,
}

impl Keys {
    fn add(&mut self, selector: &css::Selector) {
        match selector.subject_keys() {
            (Some(id), _, _) => drop(self.ids.insert(id.to_owned())),
            (None, Some(class), _) => drop(self.classes.insert(class.to_owned())),
            (None, None, Some(tag)) => drop(self.tags.insert(tag.to_owned())),
            (None, None, None) => self.any = true,
        }
    }

    fn may_match(&self, element: &Element) -> bool {
        self.any
            || element
                .attribute("id")
                .is_some_and(|id| self.ids.contains(id))
            || element.classes().any(|class| self.classes.contains(class))
            || self.tags.contains(&element.name)
    }

    fn is_empty(&self) -> bool {
        !self.any && self.ids.is_empty() && self.classes.is_empty() && self.tags.is_empty()
    }
}

impl RuleIndex {
    fn build(sheet: &Stylesheet) -> Self {
        let mut index = Self::default();
        for (rule_index, rule) in sheet.rules.iter().enumerate() {
            for (selector_index, selector) in rule.selectors.iter().enumerate() {
                let entry = (rule_index, selector_index);
                // These reach from one tree into another, and are looked for there.
                let across = match selector.pseudo_element() {
                    Some(PseudoElement::Slotted) => Some(&mut index.slotted),
                    Some(PseudoElement::Part) => Some(&mut index.parts),
                    _ if selector.is_about_host() => Some(&mut index.host),
                    _ => None,
                };
                if let Some(list) = across {
                    list.push(entry);
                    continue;
                }
                if matches!(
                    selector.pseudo_element(),
                    Some(PseudoElement::Before | PseudoElement::After)
                ) {
                    index.generating.add(selector);
                }
                match selector.subject_keys() {
                    (Some(id), _, _) => index.by_id.entry(id.to_owned()).or_default().push(entry),
                    (None, Some(class), _) => {
                        index
                            .by_class
                            .entry(class.to_owned())
                            .or_default()
                            .push(entry);
                    }
                    (None, None, Some(tag)) => {
                        index.by_tag.entry(tag.to_owned()).or_default().push(entry);
                    }
                    (None, None, None) => index.universal.push(entry),
                }
            }
        }
        index
    }

    fn candidates(&self, element: &Element) -> Vec<(usize, usize)> {
        let mut found = self.universal.clone();
        if let Some(list) = element.attribute("id").and_then(|id| self.by_id.get(id)) {
            found.extend(list);
        }
        for class in element.classes() {
            if let Some(list) = self.by_class.get(class) {
                found.extend(list);
            }
        }
        if let Some(list) = self.by_tag.get(&element.name) {
            found.extend(list);
        }
        found.sort_unstable();
        found.dedup();
        found
    }
}

/// The styles of a document.
#[derive(Debug, Clone, Default)]
pub struct StyleTree {
    /// One style per node, indexed by node id. Text nodes carry what they inherit.
    pub styles: Vec<Rc<ComputedStyle>>,
    /// The `::placeholder` style of form fields that have a placeholder.
    pub placeholders: HashMap<NodeId, Rc<ComputedStyle>>,
    /// The `::before` and `::after` styles of elements that have boxes made for them, by the
    /// element and whether it is the one after.
    pub generated: HashMap<(NodeId, bool), Rc<ComputedStyle>>,
    /// The custom properties each node passes on to its children.
    variables: Vec<Rc<Variables>>,
    /// How many nodes each one is inside.
    depths: Vec<u32>,
    /// Whether an element's style takes from its parent's more than what is inherited, as
    /// `inherit` on a property that is not does.
    leans: Vec<bool>,
    /// A digest of the custom properties each element declares itself.
    locals: Vec<u64>,
}

/// Elements further inside others have no boxes, because laying boxes out takes stack. Parsed
/// pages are never that deep.
const DEEPEST: u32 = 600;

/// What a style update changed.
#[derive(Debug, Clone, Default)]
pub struct Restyled {
    /// Whether any change can move or resize boxes.
    pub layout: bool,
    /// Styles that were replaced, when all of them only affect how boxes are painted.
    pub repainted: Vec<(Rc<ComputedStyle>, Rc<ComputedStyle>)>,
}

impl Restyled {
    /// Puts a new style in a slot unless it is the same, noting what that means for layout.
    fn replace(&mut self, slot: &mut Rc<ComputedStyle>, style: ComputedStyle, patchable: bool) {
        if patchable && **slot == style {
            return;
        }
        let style = Rc::new(style);
        if patchable && slot.same_layout(&style) {
            self.repainted.push((Rc::clone(slot), Rc::clone(&style)));
        } else {
            self.layout = true;
        }
        *slot = style;
    }
}

/// Parsed stylesheets for one document and viewport, ready to compute styles.
pub struct StyleEngine {
    sheets: [Stylesheet; 2],
    indexes: [RuleIndex; 2],
    registered: HashMap<String, (bool, Option<String>)>,
    viewport: (f32, f32),
    /// What to look at when siblings change, or `None` to look at everything around them.
    unstable: Option<Vec<css::Unstable>>,
    /// The elements whose hovering, pressing or focus selectors ask about.
    stateful: Vec<(State, css::Selector)>,
    /// Whether selectors ask what is inside or behind an element, with `:has()`.
    looks_ahead: bool,
    /// Whether any selector asks about elements' `style` attributes.
    reads_style: bool,
    /// The selectors inside `:has()`, which say what an element has.
    has_arguments: Vec<css::Selector>,
    /// The classes that decide whether elements other than the one that has them match.
    context_classes: HashSet<String>,
    /// The attributes that do.
    context_attributes: HashSet<String>,
    /// The addresses of imported stylesheets that have not arrived.
    missing: Vec<String>,
    /// The styles of each shadow root.
    scopes: HashMap<NodeId, Rc<Scope>>,
}

/// The stylesheets of one shadow tree.
struct Scope {
    /// What they were read from, so that trees with the same styles can share them.
    text: String,
    sheet: Stylesheet,
    index: RuleIndex,
}

/// Whether an element is part of a drawing, where nothing is put before or after elements.
fn in_drawing(doc: &Document, id: NodeId) -> bool {
    let mut above = doc.flat_parent(id);
    while let Some(parent) = above {
        match doc.element(parent).map(|element| element.name.as_str()) {
            Some("svg" | "math") => return true,
            Some("foreignobject") => return false,
            _ => above = doc.flat_parent(parent),
        }
    }
    false
}

/// Adds what has to be looked at when siblings change because of a stylesheet's selectors.
fn add_unstable(unstable: &mut Option<Vec<css::Unstable>>, sheet: &Stylesheet) {
    for rule in &sheet.rules {
        for selector in &rule.selectors {
            let parts = selector.unstable_parts();
            *unstable = unstable.take().zip(parts).map(|(mut all, parts)| {
                for part in parts {
                    if !all.contains(&part) {
                        all.push(part);
                    }
                }
                all
            });
        }
    }
}

/// Adds the elements whose hovering, pressing or focus a stylesheet's selectors ask about.
fn add_stateful(stateful: &mut Vec<(State, css::Selector)>, sheet: &Stylesheet) {
    for selector in sheet.rules.iter().flat_map(|rule| &rule.selectors) {
        for part in selector.stateful_parts() {
            if !stateful.contains(&part) {
                stateful.push(part);
            }
        }
    }
}

/// Collects the classes that decide whether elements other than the one that has them match.
fn add_context_classes(out: &mut HashSet<String>, sheet: &Stylesheet) {
    for selector in sheet.rules.iter().flat_map(|rule| &rule.selectors) {
        selector.context_classes_into(out);
    }
}

/// Collects the attributes that decide whether elements other than the one that has them
/// match.
fn add_context_attributes(out: &mut HashSet<String>, sheet: &Stylesheet) {
    for selector in sheet.rules.iter().flat_map(|rule| &rule.selectors) {
        selector.context_attributes_into(out);
    }
}

/// Collects the selectors inside a stylesheet's `:has()`.
fn add_has_arguments(out: &mut Vec<css::Selector>, sheet: &Stylesheet) {
    for selector in sheet.rules.iter().flat_map(|rule| &rule.selectors) {
        selector.has_arguments(out);
    }
}

/// Whether a stylesheet's selectors ask about elements' `style` attributes.
fn reads_style(sheet: &Stylesheet) -> bool {
    let mut selectors = sheet.rules.iter().flat_map(|rule| &rule.selectors);
    selectors.any(|selector| selector.reads_attribute("style"))
}

/// Whether a stylesheet's selectors ask what is inside or behind an element.
fn looks_ahead(sheet: &Stylesheet) -> bool {
    let mut selectors = sheet.rules.iter().flat_map(|rule| &rule.selectors);
    selectors.any(css::Selector::looks_ahead)
}

/// The text of the `style` and `link` elements in a tree, and of the sheets it adopted, in order.
fn sheet_texts<'a>(
    doc: &'a Document,
    root: NodeId,
    linked: &'a HashMap<NodeId, String>,
    media: Media,
    missing: &mut Vec<String>,
) -> Vec<Cow<'a, str>> {
    let mut expand = |text: Cow<'a, str>, base: Option<&str>| match css::expand_imports(
        &text,
        base,
        doc.imports(),
        missing,
    ) {
        Some(expanded) => Cow::Owned(expanded),
        None => text,
    };
    let mut texts = Vec::new();
    for id in doc.subtree(root) {
        if let Some(text) = linked.get(&id) {
            let text = doc.changed_sheet(id).unwrap_or(text);
            let applies = doc.element(id).is_none_or(|link| {
                let media = link.attribute("media").is_none_or(|m| media.matches(m));
                let alternate = link.attribute("rel").is_some_and(|rel| {
                    rel.split_ascii_whitespace()
                        .any(|word| word.eq_ignore_ascii_case("alternate"))
                });
                media && !alternate && link.attribute("disabled").is_none()
            });
            if applies {
                texts.push(expand(Cow::Borrowed(text), None));
            }
        } else if let Some(element) = doc.element(id).filter(|e| e.name == "style")
            && element
                .attribute("media")
                .is_none_or(|query| media.matches(query))
        {
            let base = doc.address();
            let base = base.map(|address| crate::page::document_base(doc, address));
            let text = match doc.changed_sheet(id) {
                Some(text) => Cow::Borrowed(text),
                None => Cow::Owned(doc.text_content(id)),
            };
            texts.push(expand(text, base.as_deref()));
        }
    }
    let adopted = doc.adopted_stylesheets(root);
    texts.extend(adopted.iter().map(|text| Cow::Borrowed(text.as_str())));
    texts
}

type Variables = HashMap<String, Rc<str>>;

impl std::fmt::Debug for StyleEngine {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "StyleEngine({} rules)", self.sheets[1].rules.len())
    }
}

impl StyleEngine {
    /// Parses the user-agent sheet, the document's `style` elements and `linked`,
    /// which maps a `link` element to the stylesheet text loaded for it.
    pub fn new(doc: &Document, linked: &HashMap<NodeId, String>, viewport: (f32, f32)) -> Self {
        let media = Media {
            width: viewport.0,
            height: viewport.1,
        };
        let user_agent = css::parse(USER_AGENT_CSS, media);
        let mut author = Stylesheet::default();
        let mut missing = Vec::new();
        for text in sheet_texts(doc, doc.root(), linked, media, &mut missing) {
            css::parse_into(&mut author, &text, media);
        }
        let registered = author
            .properties
            .iter()
            .map(|property| {
                (
                    property.name.clone(),
                    (property.inherits, property.initial.clone()),
                )
            })
            .collect();
        let indexes = [RuleIndex::build(&user_agent), RuleIndex::build(&author)];
        let mut unstable = Some(Vec::new());
        add_unstable(&mut unstable, &user_agent);
        add_unstable(&mut unstable, &author);
        let looks_ahead = looks_ahead(&author);
        let reads_style = reads_style(&user_agent) || reads_style(&author);
        let mut has_arguments = Vec::new();
        add_has_arguments(&mut has_arguments, &author);
        let mut context_classes = HashSet::new();
        add_context_classes(&mut context_classes, &user_agent);
        add_context_classes(&mut context_classes, &author);
        let mut context_attributes = HashSet::new();
        add_context_attributes(&mut context_attributes, &user_agent);
        add_context_attributes(&mut context_attributes, &author);
        let mut stateful = Vec::new();
        add_stateful(&mut stateful, &user_agent);
        add_stateful(&mut stateful, &author);
        let mut engine = Self {
            sheets: [user_agent, author],
            indexes,
            registered,
            viewport,
            unstable,
            stateful,
            looks_ahead,
            reads_style,
            has_arguments,
            context_classes,
            context_attributes,
            missing,
            scopes: HashMap::new(),
        };
        engine.read_scopes(doc, linked, &doc.shadow_roots());
        engine
    }

    /// Reads the stylesheets of shadow roots again.
    pub fn read_scopes(
        &mut self,
        doc: &Document,
        linked: &HashMap<NodeId, String>,
        roots: &[NodeId],
    ) {
        let media = Media {
            width: self.viewport.0,
            height: self.viewport.1,
        };
        for &root in roots {
            let text = sheet_texts(doc, root, linked, media, &mut self.missing).join("\n");
            let known = self.scopes.values().find(|scope| scope.text == text);
            let scope = known.map(Rc::clone).unwrap_or_else(|| {
                let sheet = css::parse(&text, media);
                Rc::new(Scope {
                    index: RuleIndex::build(&sheet),
                    sheet,
                    text,
                })
            });
            if !self.scopes.values().any(|known| Rc::ptr_eq(known, &scope)) {
                add_unstable(&mut self.unstable, &scope.sheet);
                add_stateful(&mut self.stateful, &scope.sheet);
                self.looks_ahead |= looks_ahead(&scope.sheet);
                self.reads_style |= reads_style(&scope.sheet);
                add_has_arguments(&mut self.has_arguments, &scope.sheet);
                add_context_classes(&mut self.context_classes, &scope.sheet);
                add_context_attributes(&mut self.context_attributes, &scope.sheet);
            }
            self.scopes.insert(root, scope);
        }
        self.scopes.retain(|&root, _| doc.is_connected(root));
    }

    /// The nodes whose styles, and whose descendants' styles, may no longer hold.
    pub fn affected(&self, doc: &Document, changes: &Changes) -> Vec<NodeId> {
        // What an element has in it can decide about it and everything around.
        // Unless no `:has()` can see what changed: what elements declare in their own
        // `style` attributes, or nodes coming and going that nothing inside a `:has()` is about.
        let could_be_had = |node: NodeId| {
            self.has_arguments
                .iter()
                .any(|selector| selector.ends_may_match(doc, node))
        };
        let has_names = || {
            let (mut classes, mut ids) = (HashSet::new(), HashSet::new());
            for selector in &self.has_arguments {
                selector.names_into(&mut classes, &mut ids);
            }
            (classes, ids)
        };
        // An attribute is seen if a selector inside `:has()` asks about it; a class, if one
        // that came or went is named there.
        let attribute_seen = |(node, name, before): &(NodeId, String, String)| match name.as_str() {
            "class" => {
                let now = doc
                    .element(*node)
                    .and_then(|e| e.attribute("class"))
                    .unwrap_or_default();
                let tokens = |text: &str| -> HashSet<String> {
                    text.split_ascii_whitespace().map(str::to_owned).collect()
                };
                let (was, is) = (tokens(before), tokens(now));
                let (classes, _) = has_names();
                was.symmetric_difference(&is)
                    .any(|class| classes.contains(class))
            }
            "id" => !has_names().1.is_empty(),
            _ => self
                .has_arguments
                .iter()
                .any(|selector| selector.reads_attribute(name)),
        };
        let seen = || {
            changes.seen
                || changes.attributes.iter().any(attribute_seen)
                || changes.stylesheets
                || !changes.scopes.is_empty()
                || (self.reads_style && !changes.declared.is_empty())
                || changes
                    .moved
                    .iter()
                    .any(|&id| doc.subtree(id).into_iter().any(could_be_had))
                || changes.regrouped.iter().any(|&parent| {
                    could_be_had(parent)
                        || doc.node(parent).children.iter().any(|&c| could_be_had(c))
                })
        };
        if self.looks_ahead && !changes.is_empty() && seen() {
            return vec![doc.root()];
        }
        let mut affected = changes.restyle.clone();
        let reaching = self.reattributed(doc, changes, true);
        affected.extend(&reaching);
        // Later siblings can see an element through `+` and `~` only where its change reaches
        // past it.
        let mut followed = changes.followed.clone();
        followed.extend(&reaching);
        if self.reads_style {
            followed.extend(&changes.declared);
        }
        let later = |id: NodeId| {
            doc.node(id)
                .parent
                .into_iter()
                .flat_map(|parent| doc.node(parent).children.iter().copied())
                .skip_while(move |&sibling| sibling != id)
                .skip(1)
        };
        let Some(unstable) = &self.unstable else {
            affected.extend(&changes.regrouped);
            let before = followed.iter().chain(&changes.regrouped);
            affected.extend(before.copied().flat_map(later));
            return affected;
        };
        let sways = |id: NodeId| {
            unstable
                .iter()
                .any(|part| part.on_siblings && part.selector.may_match(doc, id))
        };
        for &id in &followed {
            affected.extend(later(id).filter(|&sibling| sways(sibling)));
        }
        for &parent in &changes.regrouped {
            affected.extend(doc.node(parent).children.iter().filter(|&&id| sways(id)));
            let counts =
                |part: &&css::Unstable| part.on_children && part.selector.may_match(doc, parent);
            if unstable.iter().any(|part| counts(&part)) {
                affected.push(parent);
                affected.extend(later(parent));
            }
        }
        affected.sort_by_key(|id| id.0);
        affected.dedup();
        affected
    }

    /// The addresses of imported stylesheets that have not arrived.
    pub fn wanted_imports(&self) -> &[String] {
        &self.missing
    }

    /// Elements whose attributes changed: those whose change can reach other elements, or
    /// the others, which only their own style and what they pass on can show.
    pub fn reattributed(&self, doc: &Document, changes: &Changes, reaching: bool) -> Vec<NodeId> {
        let reaches = |node: NodeId, name: &str, before: &str| match name {
            "class" => {
                let now = doc
                    .element(node)
                    .and_then(|e| e.attribute("class"))
                    .unwrap_or_default();
                let tokens = |text: &str| -> HashSet<String> {
                    text.split_ascii_whitespace().map(str::to_owned).collect()
                };
                tokens(before)
                    .symmetric_difference(&tokens(now))
                    .any(|class| self.context_classes.contains(class))
            }
            // A fieldset disables what is in it, and languages and directions are inherited.
            "disabled" | "lang" | "dir" | "id" => true,
            _ => self.context_attributes.contains(&name.to_ascii_lowercase()),
        };
        let mut nodes: Vec<NodeId> = changes
            .attributes
            .iter()
            .filter(|(node, name, before)| reaches(*node, name, before) == reaching)
            .map(|(node, _, _)| *node)
            .collect();
        nodes.sort_by_key(|node| node.0);
        nodes.dedup();
        nodes
    }

    /// Whether selectors ask if an element is hovered, pressed or has focus.
    pub fn asks_state(&self, doc: &Document, state: State, node: NodeId) -> bool {
        if self.looks_ahead {
            return true;
        }
        let mut parts = self.stateful.iter().filter(|(asked, _)| *asked == state);
        parts.any(|(_, part)| part.matches(doc, node))
    }

    /// The style a list of declarations makes of the initial one, as for text on a canvas.
    pub fn style_for(&self, declarations: &str) -> ComputedStyle {
        let initial = ComputedStyle::initial();
        let declarations = css::parse_declarations(declarations);
        let matched: Vec<Matched<'_>> = declarations
            .iter()
            .map(|declaration| Matched {
                important: false,
                origin: 1,
                tree: 1,
                layer: 0,
                specificity: (0, 0, 0),
                order: 0,
                name: Cow::Borrowed(&declaration.name),
                value: Cow::Borrowed(&declaration.value),
            })
            .collect();
        let none = HashMap::new();
        let lookup = Lookup {
            engine: self,
            inherited: &none,
            local: &none,
        };
        self.apply(&matched, &initial, &initial, &lookup, 16.0, false)
    }

    /// The viewport the stylesheets were read for.
    pub fn viewport(&self) -> (f32, f32) {
        self.viewport
    }

    /// The `@font-face` rules of the author stylesheets.
    pub fn font_faces(&self) -> &[Vec<Declaration>] {
        &self.sheets[1].font_faces
    }

    /// Computes a style for every node.
    ///
    /// `containers` gives the content-box size of each query container from
    /// the previous layout, which decides `@container` rules.
    pub fn compute(&self, doc: &Document, containers: &HashMap<NodeId, (f32, f32)>) -> StyleTree {
        let mut tree = StyleTree::default();
        self.update(doc, &mut tree, &[doc.root()], &[], containers);
        tree
    }

    /// Computes the styles of the given nodes and their descendants again. Of `declared`,
    /// elements whose own `style` attribute changed, only what that changes is computed again.
    ///
    /// Nodes that have since left the tree are skipped.
    pub fn update(
        &self,
        doc: &Document,
        tree: &mut StyleTree,
        roots: &[NodeId],
        declared: &[NodeId],
        containers: &HashMap<NodeId, (f32, f32)>,
    ) -> Restyled {
        // Where selectors ask about `style` attributes, a change to one is like any other.
        let (roots, declared): (Vec<NodeId>, Vec<NodeId>) = match self.reads_style {
            true => ([roots, declared].concat(), Vec::new()),
            false => (roots.to_vec(), declared.to_vec()),
        };
        let initial = ComputedStyle::initial();
        let root_parent = Rc::new(initial.clone());
        let empty: Rc<Variables> = Rc::new(HashMap::new());
        let StyleTree {
            styles,
            placeholders,
            generated,
            variables: inherited_variables,
            depths,
            leans,
            locals,
        } = tree;
        let generates = self
            .indexes
            .iter()
            .any(|index| !index.generating.is_empty());
        depths.resize(doc.len(), 0);
        leans.resize(doc.len(), true);
        locals.resize(doc.len(), u64::MAX);
        let known = styles.len();
        styles.resize_with(doc.len(), || Rc::clone(&root_parent));
        inherited_variables.resize_with(doc.len(), || Rc::clone(&empty));
        let mut root_font_size = doc
            .node(doc.root())
            .children
            .iter()
            .find(|&&child| child.0 < known && doc.element(child).is_some())
            .map_or(16.0, |&child| styles[child.0].font_size);

        let deep_roots: HashSet<NodeId> = roots.iter().copied().collect();
        let shallow_roots: HashSet<NodeId> = declared.iter().copied().collect();
        let wanted: HashSet<NodeId> = deep_roots.union(&shallow_roots).copied().collect();
        let mut restyled = Restyled::default();
        let mut pending: Vec<NodeId> = Vec::new();
        for &root in roots.iter().chain(&declared) {
            // A node inside another one on the list is reached from there.
            let mut above = doc.flat_parent(root);
            let mut covered = false;
            let mut top = root;
            while let Some(id) = above {
                covered |= wanted.contains(&id);
                top = id;
                above = doc.flat_parent(id);
            }
            if !covered && top == doc.root() {
                pending.extend(doc.flat_subtree(root));
            }
        }

        // Below the nodes asked for, a node is styled again only if its parent changed in a
        // way it can see: what is inherited, `display`, custom properties, or for those that
        // lean on their parent's style, anything. Elements whose `transform` moves every frame
        // then do not restyle everything inside them.
        let mut passes_on = vec![false; doc.len()];
        let mut touched = vec![false; doc.len()];
        let mut deep = vec![false; doc.len()];
        let mut new_variables = vec![false; doc.len()];
        let mut everything = false;
        for id in pending {
            let parent_id = doc.flat_parent(id);
            deep[id.0] = deep_roots.contains(&id) || parent_id.is_some_and(|p| deep[p.0]);
            let asked = deep[id.0] || shallow_roots.contains(&id) || id.0 >= known;
            let reached = parent_id.is_some_and(|p| {
                passes_on[p.0] || (touched[p.0] && leans.get(id.0).copied().unwrap_or(true))
            });
            if !(asked || reached || everything) {
                continue;
            }
            let before = Rc::clone(&styles[id.0]);
            let parent =
                parent_id.map_or_else(|| Rc::clone(&root_parent), |p| Rc::clone(&styles[p.0]));
            let mut variables = parent_id.map_or_else(
                || Rc::clone(&empty),
                |p| Rc::clone(&inherited_variables[p.0]),
            );
            let depth = parent_id.map_or(0, |p| depths[p.0].saturating_add(1));
            depths[id.0] = depth;
            let Some(element) = doc.element(id) else {
                // Text nodes and the document share one inherited style with their siblings.
                let style = ComputedStyle::inherit(&parent);
                restyled.replace(&mut styles[id.0], style, id.0 < known);
                inherited_variables[id.0] = variables;
                continue;
            };

            let matched = self.matched(doc, id, element, None, styles, containers);
            let mut local: Variables = HashMap::new();
            self.collect_variables(
                &matched,
                &mut variables,
                &mut local,
                parent_id.map(|p| &inherited_variables[p.0]),
            );
            let lookup = Lookup {
                engine: self,
                inherited: &variables,
                local: &local,
            };
            let is_root = parent_id == Some(doc.root());
            let mut style = self.apply(
                &matched,
                &parent,
                &initial,
                &lookup,
                root_font_size,
                is_root,
            );
            self.animate(&mut style, &parent, &initial, &lookup, root_font_size);
            if is_root {
                root_font_size = style.font_size;
                // The root's overflow is the viewport's: the page scrolls, and the root's own
                // box, however small, clips nothing.
                if style.overflow_x.clips() || style.overflow_y.clips() {
                    style.viewport_overflow = Some((style.overflow_x, style.overflow_y));
                    style.overflow_x = Overflow::Visible;
                    style.overflow_y = Overflow::Visible;
                }
            }

            // Flex and grid items, floats and positioned boxes are blockified.
            let mut box_parent = parent_id;
            while let Some(p) = box_parent
                && doc.element(p).is_some()
                && styles[p.0].display == Display::Contents
            {
                box_parent = doc.flat_parent(p);
            }
            let parent_display = box_parent
                .and_then(|p| doc.element(p).map(|_| styles[p.0].display))
                .unwrap_or(Display::Block);
            let item_of_flex_or_grid = matches!(
                parent_display,
                Display::Flex | Display::InlineFlex | Display::Grid | Display::InlineGrid
            );
            if is_root
                || item_of_flex_or_grid
                || style.is_out_of_flow()
                || style.float != Float::None
            {
                style.display = style.display.blockified();
            }
            if depth > DEEPEST {
                style.display = Display::None;
            }
            if style.position == Position::Static {
                style.z_index = style.z_index.filter(|_| item_of_flex_or_grid);
            }

            // A marker's box is made from its list item's style, so it has to be laid out again.
            let patchable = id.0 < known && style.display != Display::ListItem;
            restyled.replace(&mut styles[id.0], style, patchable);
            let style = Rc::clone(&styles[id.0]);
            leans[id.0] = matched.iter().any(|declaration| {
                declaration.value.trim().eq_ignore_ascii_case("inherit")
                    && !inherited_by_default(&declaration.name)
            });
            if !Rc::ptr_eq(&before, &style) {
                touched[id.0] = true;
                if is_root && before.font_size != style.font_size {
                    // Lengths in `rem` everywhere follow the root's font size.
                    everything = true;
                }
                passes_on[id.0] = id.0 >= known
                    || !before.inherits_like(&style)
                    || before.display != style.display;
            }
            passes_on[id.0] |= id.0 >= known;
            if element.attribute("placeholder").is_some()
                && matches!(element.name.as_str(), "input" | "textarea")
            {
                let matched = self.matched(
                    doc,
                    id,
                    element,
                    Some(PseudoElement::Placeholder),
                    styles,
                    containers,
                );
                let mut pseudo_variables = Rc::clone(&variables);
                let mut pseudo_local = local.clone();
                self.collect_variables(
                    &matched,
                    &mut pseudo_variables,
                    &mut pseudo_local,
                    Some(&variables),
                );
                let lookup = Lookup {
                    engine: self,
                    inherited: &pseudo_variables,
                    local: &pseudo_local,
                };
                let pseudo = self.apply(&matched, &style, &initial, &lookup, root_font_size, false);
                let slot = placeholders.entry(id).or_insert_with(|| Rc::clone(&style));
                restyled.replace(slot, pseudo, id.0 < known);
            } else if placeholders.remove(&id).is_some() {
                restyled.layout = true;
            }
            // Boxes made before and after what is in the element, for elements that hold
            // things. Pictures, fields and drawings hold nothing of the kind.
            let holds = style.display != Display::None
                && !matches!(
                    element.name.as_str(),
                    "img"
                        | "input"
                        | "select"
                        | "textarea"
                        | "video"
                        | "audio"
                        | "iframe"
                        | "canvas"
                        | "embed"
                        | "object"
                        | "br"
                        | "wbr"
                        | "svg"
                )
                && !in_drawing(doc, id);
            for after in [false, true] {
                let pseudo = if after {
                    PseudoElement::After
                } else {
                    PseudoElement::Before
                };
                let made = (holds
                    && generates
                    && self
                        .indexes
                        .iter()
                        .any(|index| index.generating.may_match(element)))
                .then(|| self.matched(doc, id, element, Some(pseudo), styles, containers))
                .filter(|matched| !matched.is_empty())
                .and_then(|matched| {
                    let mut pseudo_variables = Rc::clone(&variables);
                    let mut pseudo_local = local.clone();
                    self.collect_variables(
                        &matched,
                        &mut pseudo_variables,
                        &mut pseudo_local,
                        Some(&variables),
                    );
                    let lookup = Lookup {
                        engine: self,
                        inherited: &pseudo_variables,
                        local: &pseudo_local,
                    };
                    let made =
                        self.apply(&matched, &style, &initial, &lookup, root_font_size, false);
                    (made.content.is_some() && made.display != Display::None).then_some(made)
                });
                match made {
                    Some(made) => {
                        let slot = generated.entry((id, after)).or_insert_with(|| {
                            restyled.layout = true;
                            Rc::clone(&style)
                        });
                        restyled.replace(slot, made, true);
                    }
                    None => {
                        if generated.remove(&(id, after)).is_some() {
                            restyled.layout = true;
                        }
                    }
                }
            }
            // Custom properties reach the children when the element's own changed, or what it
            // was given did.
            let declares = local_hash(&local);
            let given = parent_id.is_some_and(|p| new_variables[p.0]);
            new_variables[id.0] = given || locals.get(id.0) != Some(&declares);
            passes_on[id.0] |= new_variables[id.0];
            locals[id.0] = declares;
            inherited_variables[id.0] = variables;
        }
        restyled
    }

    /// Every declaration that applies to the element, sorted from lowest to highest priority.
    fn matched<'a>(
        &'a self,
        doc: &'a Document,
        id: NodeId,
        element: &'a Element,
        pseudo: Option<PseudoElement>,
        styles: &[Rc<ComputedStyle>],
        containers: &HashMap<NodeId, (f32, f32)>,
    ) -> Vec<Matched<'a>> {
        let mut matched: Vec<Matched<'a>> = Vec::new();
        let mut collect = |sheet: &'a Stylesheet,
                           (origin, tree): (u8, i8),
                           candidates: &[(usize, usize)],
                           fits: &dyn Fn(&css::Selector) -> bool| {
            let layer_count = sheet.layers.len();
            let mut current: Option<(usize, Specificity)> = None;
            let flush = |entry: Option<(usize, Specificity)>, matched: &mut Vec<Matched<'a>>| {
                let Some((rule_index, specificity)) = entry else {
                    return;
                };
                let rule = &sheet.rules[rule_index];
                if !rule
                    .containers
                    .iter()
                    .all(|query| self.container_matches(doc, id, query, styles, containers))
                {
                    return;
                }
                for declaration in &rule.declarations {
                    // Unlayered rules beat layered ones, and importance turns layer order around.
                    let layer = match (rule.layer, declaration.important) {
                        (None, false) => layer_count + 1,
                        (Some(layer), false) => layer + 1,
                        (None, true) => 0,
                        (Some(layer), true) => layer_count - layer,
                    };
                    matched.push(Matched {
                        important: declaration.important,
                        origin,
                        // It turns around which tree wins as well.
                        tree: if declaration.important { -tree } else { tree },
                        layer,
                        specificity,
                        order: rule_index,
                        name: Cow::Borrowed(&declaration.name),
                        value: Cow::Borrowed(&declaration.value),
                    });
                }
            };
            for &(rule_index, selector_index) in candidates {
                let selector = &sheet.rules[rule_index].selectors[selector_index];
                if !fits(selector) {
                    continue;
                }
                let specificity = selector.specificity();
                match &mut current {
                    Some((rule, best)) if *rule == rule_index => *best = (*best).max(specificity),
                    _ => {
                        flush(current.take(), &mut matched);
                        current = Some((rule_index, specificity));
                    }
                }
            }
            flush(current.take(), &mut matched);
        };
        let ordinary = |host: Option<NodeId>| {
            move |selector: &css::Selector| {
                selector.pseudo_element() == pseudo && selector.matches_origin(doc, id, host)
            }
        };
        let [user_agent, author] = &self.sheets;
        let [agent_index, author_index] = &self.indexes;
        collect(
            user_agent,
            (0, 0),
            &agent_index.candidates(element),
            &ordinary(None),
        );
        // A rule counts for less the further inside the tree it comes from is.
        let top = doc.has_shadows().then(|| doc.top(id));
        let own_host = top.and_then(|top| doc.host(top));
        match (own_host, top.and_then(|top| self.scopes.get(&top))) {
            (Some(host), Some(scope)) => collect(
                &scope.sheet,
                (1, 1),
                &scope.index.candidates(element),
                &ordinary(Some(host)),
            ),
            (Some(_), None) => {}
            (None, _) => collect(
                author,
                (1, 1),
                &author_index.candidates(element),
                &ordinary(None),
            ),
        }
        if top.is_some() && pseudo.is_none() {
            if let Some(scope) = doc.shadow(id).and_then(|root| self.scopes.get(&root)) {
                collect(&scope.sheet, (1, 0), &scope.index.host, &|selector| {
                    selector.pseudo_element().is_none()
                        && selector.matches_origin(doc, id, Some(id))
                });
            }
            let mut shown = id;
            while let Some(slot) = doc.assigned_slot(shown) {
                let root = doc.top(slot);
                if let Some(scope) = self.scopes.get(&root) {
                    let host = doc.host(root);
                    collect(&scope.sheet, (1, 0), &scope.index.slotted, &|selector| {
                        selector.allows_slotted(doc, id) && selector.matches_origin(doc, slot, host)
                    });
                }
                shown = slot;
            }
            if let (Some(host), Some(part)) = (own_host, element.attribute("part")) {
                let outer = doc.top(host);
                let (sheet, index) = match self.scopes.get(&outer) {
                    Some(scope) => (&scope.sheet, &scope.index),
                    None => (author, author_index),
                };
                collect(sheet, (1, 2), &index.parts, &|selector| {
                    selector.allows_parts(part)
                        && selector.matches_origin(doc, host, doc.host(outer))
                });
            }
        }
        if pseudo.is_none() {
            for (name, value) in presentational_hints(doc, id, element) {
                matched.push(Matched {
                    important: false,
                    origin: 1,
                    tree: -1,
                    layer: 0,
                    specificity: (0, 0, 0),
                    order: 0,
                    name: Cow::Borrowed(name),
                    value: Cow::Owned(value),
                });
            }
            let layer_count = self.sheets[1].layers.len();
            for declaration in element
                .attribute("style")
                .map(css::parse_declarations)
                .unwrap_or_default()
            {
                matched.push(Matched {
                    important: declaration.important,
                    origin: 1,
                    tree: if declaration.important { -1 } else { 1 },
                    layer: if declaration.important {
                        usize::MAX
                    } else {
                        layer_count + 2
                    },
                    specificity: (u32::MAX, 0, 0),
                    order: usize::MAX,
                    name: Cow::Owned(declaration.name),
                    value: Cow::Owned(declaration.value),
                });
            }
        }
        matched.sort_by_key(|m| {
            (
                m.important,
                m.origin,
                m.tree,
                m.layer,
                m.specificity,
                m.order,
            )
        });
        matched
    }

    fn container_matches(
        &self,
        doc: &Document,
        id: NodeId,
        query: &css::ContainerQuery,
        styles: &[Rc<ComputedStyle>],
        containers: &HashMap<NodeId, (f32, f32)>,
    ) -> bool {
        let mut ancestor = doc.flat_parent(id);
        while let Some(candidate) = ancestor {
            let style = &styles[candidate.0];
            let named = query
                .name
                .as_ref()
                .is_none_or(|name| style.container_name.iter().any(|n| n == name));
            if style.container && named && doc.element(candidate).is_some() {
                let Some(&(width, height)) = containers.get(&candidate) else {
                    return false;
                };
                return Media { width, height }.matches(&query.condition);
            }
            ancestor = doc.flat_parent(candidate);
        }
        false
    }

    /// Gathers the custom properties declared on an element into its variable maps.
    fn collect_variables(
        &self,
        matched: &[Matched<'_>],
        inherited: &mut Rc<Variables>,
        local: &mut Variables,
        parent: Option<&Rc<Variables>>,
    ) {
        let mut declared: HashMap<&str, &str> = HashMap::new();
        for entry in matched.iter().filter(|m| m.name.starts_with("--")) {
            declared.insert(&entry.name, &entry.value);
        }
        if declared.is_empty() {
            return;
        }
        // Resolve each declared value against the element's own variables.
        let mut resolved: HashMap<String, Option<Rc<str>>> = HashMap::new();
        let names: Vec<&str> = declared.keys().copied().collect();
        for name in names {
            let mut visiting = HashSet::new();
            self.resolve_variable(
                name,
                &declared,
                &mut resolved,
                inherited,
                parent,
                &mut visiting,
            );
        }
        let mut map = (**inherited).clone();
        for (name, value) in resolved {
            let non_inherited = self
                .registered
                .get(&name)
                .is_some_and(|(inherits, _)| !inherits);
            match (value, non_inherited) {
                (Some(value), true) => {
                    local.insert(name, value);
                }
                (Some(value), false) => {
                    map.insert(name, value);
                }
                (None, true) => {
                    local.remove(&name);
                }
                (None, false) => {
                    map.remove(&name);
                }
            }
        }
        *inherited = Rc::new(map);
    }

    fn resolve_variable(
        &self,
        name: &str,
        declared: &HashMap<&str, &str>,
        resolved: &mut HashMap<String, Option<Rc<str>>>,
        inherited: &Rc<Variables>,
        parent: Option<&Rc<Variables>>,
        visiting: &mut HashSet<String>,
    ) -> Option<Rc<str>> {
        if let Some(done) = resolved.get(name) {
            return done.clone();
        }
        let registered = self.registered.get(name);
        let fallback = || -> Option<Rc<str>> {
            let inherits = registered.is_none_or(|(inherits, _)| *inherits);
            inherits
                .then(|| inherited.get(name).cloned())
                .flatten()
                .or_else(|| registered.and_then(|(_, initial)| initial.as_deref().map(Rc::from)))
        };
        let Some(raw) = declared.get(name) else {
            return fallback();
        };
        if !visiting.insert(name.to_owned()) {
            return None;
        }
        let value = match raw.trim() {
            "initial" => registered.and_then(|(_, initial)| initial.as_deref().map(Rc::from)),
            "inherit" => parent.and_then(|parent| parent.get(name).cloned()),
            "unset" | "revert" | "revert-layer" => fallback(),
            text => substitute(text, 0, &mut |variable| {
                self.resolve_variable(variable, declared, resolved, inherited, parent, visiting)
            })
            .map(Rc::from),
        };
        visiting.remove(name);
        resolved.insert(name.to_owned(), value.clone());
        value
    }

    /// Applies matched declarations on top of what the element inherits.
    fn apply(
        &self,
        matched: &[Matched<'_>],
        parent: &ComputedStyle,
        initial: &ComputedStyle,
        lookup: &Lookup<'_>,
        root_font_size: f32,
        is_root: bool,
    ) -> ComputedStyle {
        let mut style = ComputedStyle::inherit(parent);
        let base_units = Units {
            em: parent.font_size,
            rem: root_font_size,
            vw: self.viewport.0,
            vh: self.viewport.1,
            ch: parent.font_size * 0.5,
            lh: parent.font_size * 1.2,
        };

        // Expand every declaration to longhands, in cascade order.
        let mut longhands: Vec<(String, Vec<Token>)> = Vec::new();
        for entry in matched.iter().filter(|m| !m.name.starts_with("--")) {
            let name: &str = &entry.name;
            let cx = Cx {
                units: base_units,
                parent,
            };
            let tokens = if entry.value.contains("var(") {
                match substitute(&entry.value, 0, &mut |variable| lookup.get(variable)) {
                    Some(text) => tokenize(&text),
                    // Invalid at computed-value time: the property behaves as `unset`.
                    None => vec![Token::Ident("unset".to_owned())],
                }
            } else {
                tokenize(&entry.value)
            };
            match expand_shorthand(name, &tokens, &cx) {
                Some(expanded) => longhands.extend(expanded),
                None => longhands.push((name.to_owned(), tokens)),
            }
        }

        let apply_one = |style: &mut ComputedStyle, name: &str, tokens: &[Token], units: Units| {
            if let [Token::Ident(keyword)] = tokens {
                let inherit = match keyword.as_str() {
                    "inherit" => Some(true),
                    "initial" => Some(false),
                    "unset" | "revert" | "revert-layer" => Some(ComputedStyle::is_inherited(name)),
                    _ => None,
                };
                if let Some(inherit) = inherit {
                    style.copy_longhand(name, if inherit { parent } else { initial });
                    return;
                }
            }
            style.set_longhand(name, tokens, &Cx { units, parent });
        };

        // Font size first, since `em` everywhere else refers to it.
        for (name, tokens) in longhands.iter().filter(|(name, _)| name == "font-size") {
            apply_one(&mut style, name, tokens, base_units);
        }
        let mut units = Units {
            em: style.font_size,
            rem: if is_root {
                style.font_size
            } else {
                root_font_size
            },
            ch: style.font_size * 0.5,
            lh: style.font_size * 1.2,
            ..base_units
        };
        for (name, tokens) in longhands.iter().filter(|(name, _)| name == "line-height") {
            apply_one(&mut style, name, tokens, units);
        }
        units.lh = match style.line_height {
            LineHeight::Normal => style.font_size * 1.2,
            LineHeight::Number(factor) => style.font_size * factor,
            LineHeight::Px(px) => px,
        };
        for (name, tokens) in &longhands {
            if name != "font-size" && name != "line-height" {
                apply_one(&mut style, name, tokens, units);
            }
        }
        if style.text_align == super::style::TextAlign::Heading {
            style.text_align = match parent.text_align {
                super::style::TextAlign::Start => super::style::TextAlign::Center,
                other => other,
            };
        }
        style.clamp_lines();
        style.decorate();
        style
    }

    /// Applies the keyframe an animation rests on: the first frame of an endless
    /// animation, or the last frame of one that has finished and fills forwards.
    fn animate(
        &self,
        style: &mut ComputedStyle,
        parent: &ComputedStyle,
        initial: &ComputedStyle,
        lookup: &Lookup<'_>,
        root_font_size: f32,
    ) {
        let Some(name) = style.animation_name.clone() else {
            return;
        };
        let offset = if style.animation_infinite {
            0.0
        } else if style.animation_fills_forwards {
            1.0
        } else {
            return;
        };
        let scoped = self
            .scopes
            .values()
            .flat_map(|scope| &scope.sheet.keyframes);
        let Some((_, frames)) = self.sheets[1]
            .keyframes
            .iter()
            .rev()
            .chain(scoped)
            .find(|(keyframes, _)| **keyframes == *name)
        else {
            return;
        };
        let units = Units {
            em: style.font_size,
            rem: root_font_size,
            vw: self.viewport.0,
            vh: self.viewport.1,
            ch: style.font_size * 0.5,
            lh: style.font_size * 1.2,
        };
        let cx = Cx { units, parent };
        for (_, declarations) in frames.iter().filter(|(at, _)| *at == offset) {
            for declaration in declarations {
                let Some(text) = substitute(&declaration.value, 0, &mut |v| lookup.get(v)) else {
                    continue;
                };
                let tokens = tokenize(&text);
                let longhands = expand_shorthand(&declaration.name, &tokens, &cx)
                    .unwrap_or_else(|| vec![(declaration.name.clone(), tokens)]);
                for (longhand, tokens) in longhands {
                    style.set_longhand(&longhand, &tokens, &cx);
                }
            }
        }
        let _ = initial;
    }
}

/// Finds the value of a custom property for one element.
struct Lookup<'a> {
    engine: &'a StyleEngine,
    inherited: &'a Variables,
    local: &'a Variables,
}

impl Lookup<'_> {
    fn get(&self, name: &str) -> Option<Rc<str>> {
        if let Some(value) = self.local.get(name) {
            return Some(Rc::clone(value));
        }
        match self.engine.registered.get(name) {
            Some((false, initial)) => initial.as_deref().map(Rc::from),
            Some((true, initial)) => self
                .inherited
                .get(name)
                .cloned()
                .or_else(|| initial.as_deref().map(Rc::from)),
            None => self.inherited.get(name).cloned(),
        }
    }
}

/// Replaces every `var()` in a value. Returns `None` if a variable is missing and has no fallback.
fn substitute(
    value: &str,
    depth: u32,
    lookup: &mut dyn FnMut(&str) -> Option<Rc<str>>,
) -> Option<String> {
    let Some(start) = value.find("var(") else {
        return Some(value.to_owned());
    };
    if depth > 32 {
        return None;
    }
    let after = &value[start + 4..];
    let close = css::closing_bracket(after, '(', ')')?;
    let arguments = &after[..close];
    let (name, fallback) = match css::find_top_level(arguments, &[',']) {
        Some(comma) => (arguments[..comma].trim(), Some(&arguments[comma + 1..])),
        None => (arguments.trim(), None),
    };
    let replacement = match lookup(name) {
        Some(found) => found.to_string(),
        None => substitute(fallback?, depth + 1, lookup)?,
    };
    let rest = substitute(&after[close + 1..], depth, lookup)?;
    // What a variable holds is put in as tokens of its own, which never run together with
    // what is next to them: `var(--a)var(--b)` with `none` and `rgb(…)` is two values, not
    // `nonergb(…)`. Spaces around it say the same in text.
    Some(format!("{} {replacement} {rest}", &value[..start]))
}

/// Styles carried by presentational attributes, as declarations of the lowest author priority.
pub fn presentational_hints(
    doc: &Document,
    id: NodeId,
    element: &Element,
) -> Vec<(&'static str, String)> {
    let mut hints = Vec::new();
    let name = element.name.as_str();
    let dimension = |value: &str| {
        let value = value.trim();
        match value.strip_suffix('%') {
            Some(percent) => percent.parse::<f32>().ok().map(|p| format!("{p}%")),
            None => value.parse::<f32>().ok().map(|px| format!("{px}px")),
        }
    };
    let legacy_color = |value: &str| {
        let value = value.trim().to_ascii_lowercase();
        let bare_hex = matches!(value.len(), 3 | 6) && value.bytes().all(|b| b.is_ascii_hexdigit());
        if bare_hex { format!("#{value}") } else { value }
    };

    if matches!(name, "body" | "table" | "tr" | "td" | "th")
        && let Some(color) = element.attribute("bgcolor")
    {
        hints.push(("background-color", legacy_color(color)));
    }
    if name == "font"
        && let Some(color) = element.attribute("color")
    {
        hints.push(("color", legacy_color(color)));
    }
    // Old pages expect tables to start over.
    if name == "table" && doc.is_quirky() {
        for (property, value) in [
            ("font-size", "medium"),
            ("font-weight", "normal"),
            ("font-style", "normal"),
            ("line-height", "normal"),
            ("white-space", "normal"),
            ("text-align", "start"),
        ] {
            hints.push((property, value.to_owned()));
        }
    }
    if matches!(
        name,
        "img" | "table" | "td" | "th" | "hr" | "svg" | "video" | "iframe"
    ) {
        for property in ["width", "height"] {
            if let Some(value) = element.attribute(property).and_then(dimension) {
                hints.push((property, value));
            }
        }
    }
    if let Some(align) = element.attribute("align") {
        let align = align.to_ascii_lowercase();
        if name == "table" {
            if align == "center" {
                hints.push(("margin-left", "auto".to_owned()));
                hints.push(("margin-right", "auto".to_owned()));
            }
        } else if name != "img" {
            match align.as_str() {
                "center" | "middle" => hints.push(("text-align", "-webkit-center".to_owned())),
                "left" | "right" => hints.push(("text-align", align)),
                _ => {}
            }
        }
    }
    let length = |element: &Element, attribute: &str| {
        let value = element.attribute(attribute)?.trim().parse::<f32>().ok()?;
        (value >= 0.0).then(|| format!("{value}px"))
    };
    if name == "table" {
        hints.extend(length(element, "cellspacing").map(|gap| ("border-spacing", gap)));
        if let Some(width) = length(element, "border").filter(|width| width != "0px") {
            hints.push(("border", format!("{width} solid #808080")));
        }
    }
    if matches!(name, "td" | "th") {
        let mut above = doc.node(id).parent;
        while let Some(node) = above
            && let Some(outer) = doc.element(node)
        {
            if outer.name == "table" {
                hints.extend(length(outer, "cellpadding").map(|gap| ("padding", gap)));
                let lined = length(outer, "border").is_some_and(|width| width != "0px");
                if lined {
                    hints.push(("border", "1px solid #808080".to_owned()));
                }
                break;
            }
            above = doc.node(node).parent;
        }
        if element.attribute("nowrap").is_some() {
            hints.push(("white-space", "nowrap".to_owned()));
        }
        let row = doc.node(id).parent.and_then(|parent| doc.element(parent));
        let valign = element
            .attribute("valign")
            .or_else(|| row.and_then(|row| row.attribute("valign")));
        if let Some(valign) = valign {
            hints.push(("vertical-align", valign.to_ascii_lowercase()));
        }
    }
    // SVG presentation attributes.
    const SVG_ATTRIBUTES: &[&str] = &[
        "fill",
        "stroke",
        "stroke-width",
        "stroke-linecap",
        "stroke-linejoin",
        "stroke-miterlimit",
        "stroke-dasharray",
        "stroke-dashoffset",
        "fill-rule",
        "clip-rule",
        "fill-opacity",
        "stroke-opacity",
        "opacity",
        "color",
        "display",
        "visibility",
        "font-size",
        "font-family",
        "font-weight",
        "font-style",
        "letter-spacing",
        "text-anchor",
        "stop-color",
        "stop-opacity",
    ];
    if is_svg_element(name) {
        for &attribute in SVG_ATTRIBUTES {
            if let Some(value) = element.attribute(attribute) {
                let length = matches!(attribute, "font-size" | "letter-spacing");
                let bare = length && value.trim().parse::<f32>().is_ok();
                let unit = if bare { "px" } else { "" };
                hints.push((attribute, format!("{}{unit}", value.trim())));
            }
        }
    }
    hints
}

/// Whether a tag name belongs to SVG content the engine draws.
pub fn is_svg_element(name: &str) -> bool {
    matches!(
        name,
        "svg"
            | "g"
            | "path"
            | "circle"
            | "ellipse"
            | "rect"
            | "line"
            | "polyline"
            | "polygon"
            | "defs"
            | "use"
            | "text"
            | "tspan"
            | "lineargradient"
            | "radialgradient"
            | "stop"
            | "clippath"
            | "mask"
            | "symbol"
    )
}

/// Whether a property, longhand or shorthand, takes its parent's value where nothing is
/// declared for it.
fn inherited_by_default(name: &str) -> bool {
    name.starts_with("--")
        || ComputedStyle::is_inherited(name)
        || matches!(
            name,
            "font" | "font-variant" | "font-synthesis" | "list-style" | "text-emphasis"
        )
}

/// A digest of a set of custom properties, the same whatever order they are in.
fn local_hash(local: &Variables) -> u64 {
    use std::hash::{Hash, Hasher};
    local.iter().fold(local.len() as u64, |sum, (name, value)| {
        let mut hasher = std::collections::hash_map::DefaultHasher::new();
        (name, value).hash(&mut hasher);
        sum ^ hasher.finish()
    })
}
