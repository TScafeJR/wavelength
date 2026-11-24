//! The cascade: matches rules to elements and computes a style for every node.
//!
//! Declarations are ordered by importance, origin, cascade layer, specificity
//! and source order. Custom properties are resolved first so `var()` can be
//! substituted into everything else.

use std::borrow::Cow;
use std::collections::{HashMap, HashSet};
use std::rc::Rc;

use super::style::{ComputedStyle, Cx, Display, LineHeight, Position, expand_shorthand};
use crate::css::{self, Declaration, Media, PseudoElement, Specificity, Stylesheet};
use crate::dom::{Document, Element, NodeId};
use crate::values::{Token, Units, tokenize};

/// The built-in stylesheet, modelled on Chrome's.
const USER_AGENT_CSS: &str = "
html, body, div, section, article, header, footer, main, nav, aside, p, h1, h2, h3, h4, h5, h6,
ul, ol, dl, dt, dd, form, center, blockquote, pre, hr, address, figure, figcaption, fieldset,
details, summary, hgroup, search, menu, legend, optgroup, dir, listing, xmp, plaintext { display: block }
li { display: list-item }
head, base, link, meta, script, style, title, template, datalist, option, area, param,
source, track, dialog:not([open]), iframe, video, audio, canvas, object, embed, noscript, [hidden] { display: none }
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
th { text-align: center }
caption { display: table-caption; text-align: center }
img { display: inline-block }
svg { display: inline-block; overflow: hidden }
input, textarea, select, button { display: inline-block; font-size: 13.333px; font-weight: normal;
  font-style: normal; color: #000; line-height: normal; text-align: start; text-indent: 0;
  text-transform: none; letter-spacing: normal; word-spacing: normal; font-family: system-ui }
input, select { white-space: nowrap }
input, textarea, select { background-color: #fff; border: 1px solid #767676; padding: 1px 2px }
textarea { white-space: pre-wrap; overflow-wrap: break-word; font-family: monospace; padding: 2px;
  overflow: auto }
button, input[type=submit i], input[type=button i], input[type=reset i] {
  background-color: #efefef; border: 1px solid #767676; padding: 1px 6px; text-align: center;
  box-sizing: border-box }
input[type=hidden i] { display: none }
summary { display: list-item; list-style-type: none }
::placeholder { color: #757575 }
";

/// A declaration matched to an element, with what decides its place in the cascade.
struct Matched<'a> {
    important: bool,
    /// 0 for the user agent, 1 for the author.
    origin: u8,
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
}

impl RuleIndex {
    fn build(sheet: &Stylesheet) -> Self {
        let mut index = Self::default();
        for (rule_index, rule) in sheet.rules.iter().enumerate() {
            for (selector_index, selector) in rule.selectors.iter().enumerate() {
                let entry = (rule_index, selector_index);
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
}

/// Parsed stylesheets for one document and viewport, ready to compute styles.
pub struct StyleEngine {
    sheets: [Stylesheet; 2],
    indexes: [RuleIndex; 2],
    registered: HashMap<String, (bool, Option<String>)>,
    viewport: (f32, f32),
}

type Variables = HashMap<String, Rc<str>>;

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
        for id in doc.ids() {
            if let Some(text) = linked.get(&id) {
                css::parse_into(&mut author, text, media);
            } else if let Some(element) = doc.element(id).filter(|e| e.name == "style")
                && element
                    .attribute("media")
                    .is_none_or(|query| media.matches(query))
            {
                css::parse_into(&mut author, &doc.text_content(id), media);
            }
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
        Self {
            sheets: [user_agent, author],
            indexes,
            registered,
            viewport,
        }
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
        let initial = ComputedStyle::initial();
        let root_parent = Rc::new(initial.clone());
        let empty: Rc<Variables> = Rc::new(HashMap::new());
        let mut styles: Vec<Rc<ComputedStyle>> = Vec::with_capacity(doc.len());
        let mut inherited_variables: Vec<Rc<Variables>> = Vec::with_capacity(doc.len());
        let mut placeholders = HashMap::new();
        let mut root_font_size = 16.0;

        for id in doc.ids() {
            let parent_id = doc.node(id).parent;
            let parent =
                parent_id.map_or_else(|| Rc::clone(&root_parent), |p| Rc::clone(&styles[p.0]));
            let mut variables = parent_id.map_or_else(
                || Rc::clone(&empty),
                |p| Rc::clone(&inherited_variables[p.0]),
            );
            let Some(element) = doc.element(id) else {
                // Text nodes and the document share one inherited style with their siblings.
                styles.push(Rc::new(ComputedStyle::inherit(&parent)));
                inherited_variables.push(variables);
                continue;
            };

            let matched = self.matched(doc, id, element, None, &styles, containers);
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
            }

            // Flex and grid items, floats and positioned boxes are blockified.
            let parent_display = parent_id
                .and_then(|p| doc.element(p).map(|_| styles[p.0].display))
                .unwrap_or(Display::Block);
            let item_of_flex_or_grid = matches!(
                parent_display,
                Display::Flex | Display::InlineFlex | Display::Grid | Display::InlineGrid
            );
            if is_root || item_of_flex_or_grid || style.is_out_of_flow() || style.float {
                style.display = style.display.blockified();
            }
            if style.position == Position::Static {
                style.z_index = style.z_index.filter(|_| item_of_flex_or_grid);
            }

            let style = Rc::new(style);
            if element.attribute("placeholder").is_some()
                && matches!(element.name.as_str(), "input" | "textarea")
            {
                let matched = self.matched(
                    doc,
                    id,
                    element,
                    Some(PseudoElement::Placeholder),
                    &styles,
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
                placeholders.insert(id, Rc::new(pseudo));
            }
            styles.push(style);
            inherited_variables.push(variables);
        }
        StyleTree {
            styles,
            placeholders,
        }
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
        for (origin, (sheet, index)) in self.sheets.iter().zip(&self.indexes).enumerate() {
            let layer_count = sheet.layers.len();
            let mut current: Option<(usize, Specificity)> = None;
            let mut flush = |entry: Option<(usize, Specificity)>,
                             matched: &mut Vec<Matched<'a>>| {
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
                        origin: origin as u8,
                        layer,
                        specificity,
                        order: rule_index,
                        name: Cow::Borrowed(&declaration.name),
                        value: Cow::Borrowed(&declaration.value),
                    });
                }
            };
            for (rule_index, selector_index) in index.candidates(element) {
                let selector = &sheet.rules[rule_index].selectors[selector_index];
                if selector.pseudo_element() != pseudo || !selector.matches_origin(doc, id) {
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
        }
        if pseudo.is_none() {
            for (name, value) in presentational_hints(doc, id, element) {
                matched.push(Matched {
                    important: false,
                    origin: 1,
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
        matched.sort_by_key(|m| (m.important, m.origin, m.layer, m.specificity, m.order));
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
        let mut ancestor = doc.node(id).parent;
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
            ancestor = doc.node(candidate).parent;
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
        let Some((_, frames)) = self.sheets[1]
            .keyframes
            .iter()
            .rev()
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
    Some(format!("{}{replacement}{rest}", &value[..start]))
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
    if matches!(
        name,
        "img" | "table" | "td" | "th" | "hr" | "svg" | "canvas" | "video"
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
    if matches!(name, "td" | "th") {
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
    ];
    if is_svg_element(name) {
        for &attribute in SVG_ATTRIBUTES {
            if let Some(value) = element.attribute(attribute) {
                hints.push((attribute, value.to_owned()));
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
