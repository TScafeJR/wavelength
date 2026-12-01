//! A CSS parser for style rules, media queries and selectors, with selector matching.
//!
//! Selectors cover type, universal, class, id and attribute selectors, the
//! four combinators, and the structural pseudo-classes. Pseudo-classes that
//! depend on what the engine does not keep track of, such as `:visited`, parse but
//! never match, so the rest of a rule that mentions them still applies.

use crate::dom::{Document, Element, Entered, NodeData, NodeId, State};

/// Selector specificity as (ids, classes, type names). Tuples compare in that order.
pub type Specificity = (u32, u32, u32);

thread_local! {
    /// Whether what is drawn on this thread is for someone who prefers dark colours.
    static PREFERS_DARK: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// Does `work` with what is drawn told whether dark colours are preferred. Pages are drawn
/// light; the browser's own pictures, such as sites' icons, follow its theme.
pub fn preferring_dark<T>(dark: bool, work: impl FnOnce() -> T) -> T {
    let before = PREFERS_DARK.replace(dark);
    let done = work();
    PREFERS_DARK.set(before);
    done
}

/// The device a stylesheet is being read for, which decides its media queries.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Media {
    /// The viewport width in CSS pixels.
    pub width: f32,
    /// The viewport height in CSS pixels.
    pub height: f32,
}

/// A parsed stylesheet, or several parsed into one so that their layers share an order.
#[derive(Debug, Clone, Default)]
pub struct Stylesheet {
    /// Style rules in source order, including those inside media queries that apply.
    pub rules: Vec<Rule>,
    /// Cascade layer names in the order they were first declared.
    pub layers: Vec<String>,
    /// Custom properties registered with `@property`.
    pub properties: Vec<RegisteredProperty>,
    /// The declaration block of each `@font-face` rule.
    pub font_faces: Vec<Vec<Declaration>>,
    /// `@keyframes` rules by name: each keyframe's offset from 0 to 1 and its declarations.
    pub keyframes: Vec<(String, Vec<Keyframe>)>,
}

/// A keyframe: its offset from 0 to 1 and its declarations.
pub type Keyframe = (f32, Vec<Declaration>);

/// A custom property registered with `@property`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RegisteredProperty {
    /// The property name, including the leading dashes.
    pub name: String,
    /// Whether the property inherits.
    pub inherits: bool,
    /// The initial value, if one was given.
    pub initial: Option<String>,
}

/// One `@container` condition a rule sits inside.
#[derive(Debug, Clone, PartialEq)]
pub struct ContainerQuery {
    /// The container name the query asks for, if any.
    pub name: Option<String>,
    /// The condition, such as `(width>=28rem)`, lowercased.
    pub condition: String,
}

/// One style rule: a selector list and its declaration block.
#[derive(Debug, Clone)]
pub struct Rule {
    /// The rule applies to an element if any of these match.
    pub selectors: Vec<Selector>,
    /// Declarations in source order.
    pub declarations: Vec<Declaration>,
    /// The index into [`Stylesheet::layers`] of the layer the rule is in, if any.
    pub layer: Option<usize>,
    /// The container queries around the rule, all of which must hold.
    pub containers: Vec<ContainerQuery>,
}

/// A `name: value` pair. The value is kept as written and interpreted by the style pass.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Declaration {
    /// The property name, lowercased unless it is a custom property.
    pub name: String,
    /// The value, trimmed, without any `!important` marker.
    pub value: String,
    /// Whether the declaration was marked `!important`.
    pub important: bool,
}

/// A complex selector: compounds joined by combinators.
#[derive(Debug, Clone, PartialEq)]
pub struct Selector {
    /// Leftmost compound first, subject last. Never empty.
    compounds: Vec<Compound>,
    /// `combinators[i]` joins `compounds[i]` to `compounds[i + 1]`.
    combinators: Vec<Combinator>,
    /// The pseudo-element the selector styles, if it ends in one.
    pseudo_element: Option<PseudoElement>,
    /// What `::slotted()` was given.
    slotted: Vec<Selector>,
    /// What `::part()` was given.
    parts: Vec<String>,
}

/// Part of a selector that depends on more than an element and its ancestors.
#[derive(Debug, Clone, PartialEq)]
pub struct Unstable {
    /// The part, ending in the compound that depends on it.
    pub selector: Selector,
    /// Whether it depends on the siblings of its subject.
    pub on_siblings: bool,
    /// Whether it depends on the children of its subject.
    pub on_children: bool,
}

/// A pseudo-element a selector can target.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum PseudoElement {
    /// `::before`.
    Before,
    /// `::after`.
    After,
    /// `::placeholder`.
    Placeholder,
    /// `::marker`.
    Marker,
    /// `::slotted()`: what is shown in a slot.
    Slotted,
    /// `::part()`: an element of a shadow tree that is open to styling from outside.
    Part,
    /// Any pseudo-element the engine does not render.
    Other,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Combinator {
    Descendant,
    Child,
    NextSibling,
    LaterSibling,
}

#[derive(Debug, Clone, Default, PartialEq)]
struct Compound {
    tag: Option<String>,
    id: Option<String>,
    classes: Vec<String>,
    attributes: Vec<AttributeTest>,
    pseudos: Vec<Pseudo>,
}

#[derive(Debug, Clone, PartialEq)]
struct AttributeTest {
    name: String,
    operator: AttributeOperator,
    value: String,
    ignore_case: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum AttributeOperator {
    Exists,
    Equals,
    Includes,
    DashMatch,
    Prefix,
    Suffix,
    Substring,
}

#[derive(Debug, Clone, PartialEq)]
enum Pseudo {
    Root,
    /// `:host` and `:host()`: the element whose shadow tree the stylesheet is in.
    Host(Option<Vec<Selector>>),
    /// `:host-context()`.
    HostContext(Vec<Selector>),
    /// `:defined`.
    Defined,
    Empty,
    Link,
    Checked,
    Disabled,
    Enabled,
    /// `:read-only`, or `:read-write` if it is not set.
    ReadOnly(bool),
    /// `:required`, or `:optional` if it is not set.
    Required(bool),
    /// `:has()`: what is to be found from the element on, and how.
    Has(Vec<(Combinator, Selector)>),
    /// `:placeholder-shown`.
    PlaceholderShown,
    /// `:open`.
    Open,
    /// `:nth-child(an + b)` and its relatives: the position is counted from
    /// the end when `from_end` is set, and among same-named siblings when `of_type` is.
    Nth {
        step: i32,
        offset: i32,
        from_end: bool,
        of_type: bool,
    },
    /// `:only-child` and `:only-of-type`.
    Only {
        of_type: bool,
    },
    /// `:not()`.
    Not(Vec<Selector>),
    /// `:is()` and `:where()`. The flag says whether it counts towards specificity.
    Is(Vec<Selector>, bool),
    /// What people are doing with the element, such as `:hover`.
    State(State),
    /// Something real browsers understand that never matches here, such as `:visited`.
    Never,
    /// A pseudo-element, which is recorded on the selector and does not restrict the element.
    Always,
}

/// Makes the addresses in a stylesheet absolute.
pub fn absolute_urls(css: &str, base: &str) -> String {
    let mut out = String::with_capacity(css.len());
    let mut rest = css;
    while let Some(at) = rest
        .as_bytes()
        .windows(4)
        .position(|window| window.eq_ignore_ascii_case(b"url("))
    {
        let (before, after) = rest.split_at(at + 4);
        out.push_str(before);
        let inner = after.trim_start();
        let quote = inner.chars().next().filter(|c| matches!(c, '"' | '\''));
        let body = &inner[quote.map_or(0, char::len_utf8)..];
        let Some(end) = body.find(quote.unwrap_or(')')) else {
            rest = after;
            break;
        };
        let address = body[..end].trim();
        let absolute = match address.is_empty() || address.starts_with('#') {
            true => None,
            false => crate::url::resolve(base, address),
        };
        let next = &body[end + quote.map_or(0, char::len_utf8)..];
        // In quotes, nothing in an address can end it early.
        match absolute.filter(|text| !text.contains(['"', '\\', '\n'])) {
            Some(absolute) => out.push_str(&format!("\"{absolute}\"")),
            None => out.push_str(&after[..after.len() - next.len()]),
        }
        rest = next;
    }
    out.push_str(rest);
    absolute_imports(&out, base)
}

/// Makes the addresses of imports that are plain strings absolute.
fn absolute_imports(css: &str, base: &str) -> String {
    let mut out = String::with_capacity(css.len());
    let mut rest = css;
    while let Some(at) = rest.find("@import") {
        let (before, after) = rest.split_at(at + 7);
        out.push_str(before);
        let inner = after.trim_start();
        rest = after;
        let Some(quote) = inner.chars().next().filter(|c| matches!(c, '"' | '\'')) else {
            continue;
        };
        let Some(end) = inner[1..].find(quote) else {
            continue;
        };
        if let Some(absolute) = crate::url::resolve(base, &inner[1..=end]) {
            out.push_str(&format!(" \"{absolute}\""));
            rest = &inner[end + 2..];
        }
    }
    out.push_str(rest);
    out
}

/// Sheets that others import, by address.
pub type Imports = std::collections::HashMap<String, String>;

/// Imports nested deeper than this are left out.
const MAX_IMPORTS: u32 = 8;

/// Puts imported stylesheets in the place of the `@import` rules that name them. Addresses of
/// those that have not arrived are added to `missing`. Returns `None` if there is nothing to do.
pub fn expand_imports(
    source: &str,
    base: Option<&str>,
    imports: &Imports,
    missing: &mut Vec<String>,
) -> Option<String> {
    if !source.contains("@import") && !source.contains("@IMPORT") {
        return None;
    }
    let mut out = String::new();
    expand_into(&mut out, source, base, imports, missing, 0);
    Some(out)
}

fn expand_into(
    out: &mut String,
    source: &str,
    base: Option<&str>,
    imports: &Imports,
    missing: &mut Vec<String>,
    depth: u32,
) {
    let source = strip_comments(source);
    let mut rest = source.trim_start();
    // Imports come first, after nothing but statements about encoding and layers.
    while let Some(end) =
        find_top_level(rest, &['{', ';']).filter(|&at| rest[at..].starts_with(';'))
    {
        let statement = rest[..end].trim();
        let Some(name) = statement.get(..7) else {
            break;
        };
        if name.eq_ignore_ascii_case("@import") {
            if let Some(import) = parse_import(&statement[7..]) {
                let address = match base {
                    Some(base) => crate::url::resolve(base, &import.address),
                    None => Some(import.address.clone()),
                };
                let found = address.as_ref().and_then(|address| imports.get(address));
                match (found, address) {
                    (Some(text), Some(address)) if depth < MAX_IMPORTS => {
                        out.push_str(&import.open);
                        expand_into(out, text, Some(&address), imports, missing, depth + 1);
                        out.push_str(&"}".repeat(import.open.matches('{').count()));
                    }
                    (None, Some(address)) if !missing.contains(&address) => missing.push(address),
                    _ => {}
                }
            }
        } else if statement.starts_with("@layer") {
            out.push_str(&rest[..=end]);
        } else if !statement.starts_with("@charset") {
            break;
        }
        rest = rest[end + 1..].trim_start();
    }
    out.push_str(rest);
}

struct Import {
    address: String,
    /// The rules to wrap it in.
    open: String,
}

fn parse_import(text: &str) -> Option<Import> {
    let text = text.trim();
    let quoted = |text: &str| -> Option<(String, usize)> {
        let quote = text.chars().next().filter(|c| matches!(c, '"' | '\''))?;
        let end = text[1..].find(quote)? + 1;
        Some((text[1..end].to_owned(), end + 1))
    };
    let (address, mut rest) = match text
        .get(..4)
        .filter(|head| head.eq_ignore_ascii_case("url("))
    {
        Some(_) => {
            let inner = text[4..].trim_start();
            let skipped = text.len() - inner.len();
            match quoted(inner) {
                Some((address, end)) => {
                    let close = text[skipped + end..].find(')')?;
                    (address, &text[skipped + end + close + 1..])
                }
                None => {
                    let close = text.find(')')?;
                    (text[skipped..close].trim().to_owned(), &text[close + 1..])
                }
            }
        }
        None => {
            let (address, end) = quoted(text)?;
            (address, &text[end..])
        }
    };
    let mut open = String::new();
    loop {
        rest = rest.trim_start();
        let lower = rest.to_ascii_lowercase();
        let argument = |head: usize| {
            let close = find_top_level(&rest[head..], &[')'])? + head;
            Some((&rest[head..close], &rest[close + 1..]))
        };
        if lower.starts_with("layer(") {
            let (name, after) = argument(6)?;
            open.push_str(&format!("@layer {name}{{"));
            rest = after;
        } else if lower == "layer" || lower.starts_with("layer ") {
            open.push_str("@layer{");
            rest = &rest[5..];
        } else if lower.starts_with("supports(") {
            let (condition, after) = argument(9)?;
            let condition = condition.trim();
            let wrap = condition.starts_with('(') || condition.starts_with("not");
            open.push_str(&match wrap {
                true => format!("@supports {condition}{{"),
                false => format!("@supports ({condition}){{"),
            });
            rest = after;
        } else {
            break;
        }
    }
    if !rest.is_empty() {
        open.push_str(&format!("@media {rest}{{"));
    }
    Some(Import { address, open })
}

/// Parses a stylesheet. Rules that cannot be understood are skipped.
pub fn parse(source: &str, media: Media) -> Stylesheet {
    let mut sheet = Stylesheet::default();
    parse_into(&mut sheet, source, media);
    sheet
}

/// Parses a stylesheet and appends it to `sheet`, sharing its layer order.
pub fn parse_into(sheet: &mut Stylesheet, source: &str, media: Media) {
    let scope = Scope {
        media,
        layer: None,
        containers: Vec::new(),
    };
    parse_rules(&strip_comments(source), &scope, sheet);
}

#[derive(Clone)]
struct Scope {
    media: Media,
    layer: Option<usize>,
    containers: Vec<ContainerQuery>,
}

fn layer_index(sheet: &mut Stylesheet, name: &str) -> usize {
    match sheet.layers.iter().position(|layer| layer == name) {
        Some(index) => index,
        None => {
            sheet.layers.push(name.to_owned());
            sheet.layers.len() - 1
        }
    }
}

fn parse_rules(source: &str, scope: &Scope, sheet: &mut Stylesheet) {
    let mut rest = source;
    while let Some(stop) = find_top_level(rest, &['{', ';']) {
        if rest.as_bytes()[stop] == b';' {
            // A statement at-rule such as `@import`, or stray text.
            let statement = rest[..stop].trim();
            if let Some(names) = statement.strip_prefix("@layer") {
                for name in names.split(',') {
                    let full = qualified_layer(sheet, scope.layer, name.trim());
                    layer_index(sheet, &full);
                }
            }
            rest = &rest[stop + 1..];
            continue;
        }
        let prelude = rest[..stop].trim();
        let block_end = matching_brace(&rest[stop..]).map_or(rest.len(), |end| stop + end);
        let block = &rest[stop + 1..block_end];
        rest = rest.get(block_end + 1..).unwrap_or_default();

        if let Some(at_rule) = prelude.strip_prefix('@') {
            let split = at_rule
                .find(|c: char| c.is_whitespace() || c == '(')
                .unwrap_or(at_rule.len());
            let (name, condition) = (&at_rule[..split], at_rule[split..].trim());
            let name = name.to_ascii_lowercase();
            match name.as_str() {
                "media" | "supports" | "layer" | "container" => {
                    if let Some(inner) = inner_scope(&name, condition, scope, sheet) {
                        parse_rules(block, &inner, sheet);
                    }
                }
                "property" => {
                    let declarations = parse_declarations(block);
                    let find = |name: &str| {
                        declarations
                            .iter()
                            .find(|declaration| declaration.name == name)
                            .map(|declaration| declaration.value.as_str())
                    };
                    sheet.properties.push(RegisteredProperty {
                        name: condition.to_owned(),
                        inherits: find("inherits") != Some("false"),
                        initial: find("initial-value").map(str::to_owned),
                    });
                }
                "font-face" => sheet.font_faces.push(parse_declarations(block)),
                "keyframes" | "-webkit-keyframes" => {
                    sheet
                        .keyframes
                        .push((condition.to_ascii_lowercase(), parse_keyframes(block)));
                }
                _ => {}
            }
        } else {
            parse_style_rule(prelude, block, scope, sheet);
        }
    }
}

/// What an at-rule that holds others makes of what is in it, unless it does not apply.
fn inner_scope(
    name: &str,
    condition: &str,
    scope: &Scope,
    sheet: &mut Stylesheet,
) -> Option<Scope> {
    let mut inner = scope.clone();
    match name {
        "media" => scope.media.matches(condition).then_some(inner),
        "supports" => supports(&condition.to_ascii_lowercase()).then_some(inner),
        "layer" => {
            let name = if condition.is_empty() {
                format!("<anonymous {}>", sheet.layers.len())
            } else {
                condition.to_owned()
            };
            let full = qualified_layer(sheet, scope.layer, &name);
            inner.layer = Some(layer_index(sheet, &full));
            Some(inner)
        }
        "container" => {
            let condition = condition.to_ascii_lowercase();
            let open = condition.find('(').unwrap_or(condition.len());
            let name = condition[..open].trim();
            inner.containers.push(ContainerQuery {
                name: (!name.is_empty()).then(|| name.replace('\\', "")),
                condition: condition[open..].trim().to_owned(),
            });
            Some(inner)
        }
        _ => None,
    }
}

/// Reads a rule, with the rules nested in it.
fn parse_style_rule(prelude: &str, block: &str, scope: &Scope, sheet: &mut Stylesheet) {
    let Some(selectors) = parse_selector_list(prelude) else {
        return;
    };
    let push = |declarations: &str, sheet: &mut Stylesheet| {
        let declarations = parse_declarations(declarations);
        if !declarations.is_empty() {
            sheet.rules.push(Rule {
                selectors: selectors.clone(),
                declarations,
                layer: scope.layer,
                containers: scope.containers.clone(),
            });
        }
    };
    if !block.contains('{') {
        push(block, sheet);
        return;
    }
    let mut own = String::new();
    let mut rest = block;
    while let Some(stop) = find_top_level(rest, &['{', ';']) {
        if rest.as_bytes()[stop] == b';' {
            own.push_str(&rest[..=stop]);
            rest = &rest[stop + 1..];
            continue;
        }
        let inner_prelude = rest[..stop].trim();
        let end = matching_brace(&rest[stop..]).map_or(rest.len(), |end| stop + end);
        let inner = &rest[(stop + 1).min(end)..end];
        let after = rest.get(end + 1..).unwrap_or_default();
        // A custom property may hold braces.
        if inner_prelude.starts_with("--") && !inner_prelude.contains(char::is_whitespace) {
            let end = find_top_level(rest, &[';']).unwrap_or(rest.len());
            own.push_str(&rest[..end]);
            own.push(';');
            rest = rest.get(end + 1..).unwrap_or_default();
            continue;
        }
        // What comes before is overridden by what is nested, and what comes after is not.
        push(&std::mem::take(&mut own), sheet);
        rest = after;
        match inner_prelude.strip_prefix('@') {
            Some(at_rule) => {
                let split = at_rule
                    .find(|c: char| c.is_whitespace() || c == '(')
                    .unwrap_or(at_rule.len());
                let (name, condition) = (&at_rule[..split], at_rule[split..].trim());
                let name = name.to_ascii_lowercase();
                if let Some(inner_scope) = inner_scope(&name, condition, scope, sheet) {
                    parse_style_rule(prelude, inner, &inner_scope, sheet);
                }
            }
            None => {
                let nested = nested_selectors(prelude, inner_prelude);
                parse_style_rule(&nested, inner, scope, sheet);
            }
        }
    }
    own.push_str(rest);
    push(&own, sheet);
}

/// The selectors of a rule nested in one with other selectors.
fn nested_selectors(parents: &str, nested: &str) -> String {
    const MOST: usize = 16;
    let parents: Vec<&str> = split_top_level(parents, ',');
    let mut out = Vec::new();
    for one in split_top_level(nested, ',') {
        let one = one.trim();
        // Where the parent stands, outside of strings and escapes.
        let mut places = Vec::new();
        let mut escaped = false;
        for (at, c) in one.char_indices() {
            match c {
                _ if escaped => escaped = false,
                '\\' => escaped = true,
                '&' => places.push(at),
                _ => {}
            }
        }
        let joined = |place: usize| {
            let before = one[..place].chars().next_back();
            before.is_some_and(|c| !c.is_whitespace() && !matches!(c, '>' | '+' | '~' | '(' | ','))
        };
        let plain = parents.len() <= MOST && !places.iter().any(|&place| joined(place));
        let wrapped = format!(":is({})", parents.join(","));
        let heads: Vec<&str> = match plain {
            true => parents.iter().map(|parent| parent.trim()).collect(),
            false => vec![&wrapped],
        };
        for head in heads {
            if places.is_empty() {
                out.push(format!("{head} {one}"));
                continue;
            }
            let mut text = String::new();
            let mut start = 0;
            for &place in &places {
                text.push_str(&one[start..place]);
                text.push_str(head);
                start = place + 1;
            }
            text.push_str(&one[start..]);
            out.push(text);
        }
    }
    out.join(",")
}

fn qualified_layer(sheet: &Stylesheet, parent: Option<usize>, name: &str) -> String {
    match parent {
        Some(parent) => format!("{}.{name}", sheet.layers[parent]),
        None => name.to_owned(),
    }
}

fn parse_keyframes(block: &str) -> Vec<(f32, Vec<Declaration>)> {
    let mut frames = Vec::new();
    let mut rest = block;
    while let Some(open) = find_top_level(rest, &['{']) {
        let end = matching_brace(&rest[open..]).map_or(rest.len(), |end| open + end);
        let declarations = parse_declarations(&rest[open + 1..end]);
        for selector in rest[..open].split(',') {
            let offset = match selector.trim().to_ascii_lowercase().as_str() {
                "from" => Some(0.0),
                "to" => Some(1.0),
                other => other
                    .strip_suffix('%')
                    .and_then(|percent| percent.parse::<f32>().ok())
                    .map(|percent| percent / 100.0),
            };
            if let Some(offset) = offset {
                frames.push((offset, declarations.clone()));
            }
        }
        rest = rest.get(end + 1..).unwrap_or_default();
    }
    frames.sort_by(|a, b| a.0.total_cmp(&b.0));
    frames
}

/// Whether an `@supports` condition holds, answering as Chrome would.
fn supports(condition: &str) -> bool {
    let condition = condition.trim();
    if let Some(rest) = condition.strip_prefix("not") {
        let rest = rest.trim();
        if rest.starts_with('(') {
            return !supports(rest);
        }
    }
    // Split on top-level `and` / `or`.
    let mut parts = Vec::new();
    let mut operators = Vec::new();
    let (mut depth, mut start) = (0usize, 0usize);
    let bytes = condition.as_bytes();
    let mut index = 0;
    while index < bytes.len() {
        match bytes[index] {
            b'(' => depth += 1,
            b')' => depth = depth.saturating_sub(1),
            b' ' if depth == 0 => {
                for (word, operator) in [(" and ", true), (" or ", false)] {
                    if condition[index..].starts_with(word) {
                        parts.push(&condition[start..index]);
                        operators.push(operator);
                        start = index + word.len();
                        index = start - 1;
                    }
                }
            }
            _ => {}
        }
        index += 1;
    }
    parts.push(&condition[start..]);
    if parts.len() > 1 {
        let mut result = supports(parts[0]);
        for (part, is_and) in parts[1..].iter().zip(operators) {
            let value = supports(part);
            result = if is_and {
                result && value
            } else {
                result || value
            };
        }
        return result;
    }
    let Some(inner) = condition
        .strip_prefix('(')
        .and_then(|inner| inner.strip_suffix(')'))
    else {
        return false;
    };
    let inner = inner.trim();
    if inner.starts_with('(') || inner.starts_with("not") {
        return supports(inner);
    }
    let (name, value) = inner.split_once(':').unwrap_or((inner, ""));
    let (name, value) = (name.trim(), value.trim());
    const UNSUPPORTED: &[&str] = &["margin-trim", "-webkit-hyphens"];
    !(name.starts_with("-moz-")
        || UNSUPPORTED.contains(&name)
        || value.contains("-apple-")
        || value.is_empty())
}

/// Parses a comma-separated selector list. Returns `None` if any selector in it is invalid.
pub fn parse_selector_list(text: &str) -> Option<Vec<Selector>> {
    split_top_level(text, ',')
        .into_iter()
        .map(Selector::parse)
        .collect()
}

/// Parses the selectors in `:has()`, which may begin with a combinator.
fn parse_relative_list(text: &str) -> Option<Vec<(Combinator, Selector)>> {
    let one = |part: &str| {
        let part = part.trim();
        let (combinator, rest) = match part.chars().next()? {
            '>' => (Combinator::Child, &part[1..]),
            '+' => (Combinator::NextSibling, &part[1..]),
            '~' => (Combinator::LaterSibling, &part[1..]),
            _ => (Combinator::Descendant, part),
        };
        Some((combinator, Selector::parse(rest.trim())?))
    };
    split_top_level(text, ',').into_iter().map(one).collect()
}

/// Whether an element is a form control that is disabled, by itself or by what it is in.
pub(crate) fn is_disabled(doc: &Document, node: NodeId) -> bool {
    let Some(element) = doc.element(node) else {
        return false;
    };
    let off = |id: NodeId, name: &str| {
        doc.element(id)
            .is_some_and(|e| e.name == name && e.attribute("disabled").is_some())
    };
    match element.name.as_str() {
        "option" | "optgroup" => {
            let parent = doc.node(node).parent;
            element.attribute("disabled").is_some()
                || parent.is_some_and(|parent| off(parent, "optgroup"))
        }
        "input" | "button" | "select" | "textarea" | "fieldset" => {
            if element.attribute("disabled").is_some() {
                return true;
            }
            // What is in the first legend of a fieldset is left alone.
            let mut inside = node;
            while let Some(around) = doc.node(inside).parent {
                let named = |id: NodeId| doc.element(id).is_some_and(|e| e.name == "legend");
                let mut children = doc.node(around).children.iter().copied();
                let legend = children.find(|&id| named(id));
                if off(around, "fieldset") && legend != Some(inside) {
                    return true;
                }
                inside = around;
            }
            false
        }
        _ => false,
    }
}

/// Whether text can be put into an element.
fn is_editable(doc: &Document, node: NodeId, element: &Element) -> bool {
    const FIXED: &[&str] = &[
        "checkbox", "radio", "range", "color", "file", "hidden", "submit", "image", "reset",
        "button",
    ];
    match element.name.as_str() {
        "input" | "textarea" => {
            let kind = element.attribute("type").unwrap_or_default();
            let fixed = FIXED.iter().any(|fixed| kind.eq_ignore_ascii_case(fixed));
            element.attribute("readonly").is_none()
                && !(element.name == "input" && fixed)
                && !is_disabled(doc, node)
        }
        _ => element
            .attribute("contenteditable")
            .is_some_and(|value| !value.eq_ignore_ascii_case("false")),
    }
}

/// Parses the inside of a declaration block, or a `style` attribute.
pub fn parse_declarations(block: &str) -> Vec<Declaration> {
    split_top_level(block, ';')
        .into_iter()
        .filter_map(|declaration| {
            let colon = find_top_level(declaration, &[':'])?;
            let (name, value) = (declaration[..colon].trim(), declaration[colon + 1..].trim());
            let (value, important) = match value.rsplit_once('!') {
                Some((rest, flag)) if flag.trim().eq_ignore_ascii_case("important") => {
                    (rest.trim_end(), true)
                }
                _ => (value, false),
            };
            let valid_name =
                !name.is_empty() && !name.contains(|c: char| c.is_whitespace() || c == '{');
            (valid_name && !value.is_empty()).then(|| Declaration {
                name: if name.starts_with("--") {
                    name.to_owned()
                } else {
                    name.to_ascii_lowercase()
                },
                value: value.to_owned(),
                important,
            })
        })
        .collect()
}

fn strip_comments(source: &str) -> String {
    let mut out = String::with_capacity(source.len());
    let mut rest = source;
    while let Some(start) = rest.find("/*") {
        out.push_str(&rest[..start]);
        out.push(' ');
        rest = rest[start + 2..]
            .find("*/")
            .map_or("", |end| &rest[start + 2 + end + 2..]);
    }
    out.push_str(rest);
    out
}

/// Walks `text`, calling `visit` with each character that is not inside a
/// string, and the bracket depth at that point. Stops when `visit` returns true.
fn scan(text: &str, mut visit: impl FnMut(usize, char, usize) -> bool) {
    let (mut depth, mut quote, mut escaped) = (0usize, None, false);
    for (index, character) in text.char_indices() {
        if escaped {
            escaped = false;
            continue;
        }
        match (quote, character) {
            (_, '\\') => escaped = true,
            (Some(open), _) => {
                if character == open {
                    quote = None;
                }
            }
            (None, '"' | '\'') => quote = Some(character),
            (None, _) => {
                if matches!(character, ')' | ']' | '}') {
                    depth = depth.saturating_sub(1);
                }
                if visit(index, character, depth) {
                    return;
                }
                if matches!(character, '(' | '[' | '{') {
                    depth += 1;
                }
            }
        }
    }
}

/// The first position of any of `targets` that is outside strings and brackets.
pub(crate) fn find_top_level(text: &str, targets: &[char]) -> Option<usize> {
    let mut found = None;
    scan(text, |index, character, depth| {
        if depth == 0 && targets.contains(&character) {
            found = Some(index);
        }
        found.is_some()
    });
    found
}

/// Splits on a delimiter wherever it appears outside strings and brackets.
pub(crate) fn split_top_level(text: &str, delimiter: char) -> Vec<&str> {
    let mut parts = Vec::new();
    let mut start = 0;
    scan(text, |index, character, depth| {
        if depth == 0 && character == delimiter {
            parts.push(&text[start..index]);
            start = index + character.len_utf8();
        }
        false
    });
    parts.push(&text[start..]);
    parts
}

/// Given the text after an opening bracket, returns the index of the bracket
/// that closes it, skipping over nested pairs and strings.
pub(crate) fn closing_bracket(text: &str, open: char, close: char) -> Option<usize> {
    let (mut depth, mut quote, mut escaped) = (0usize, None, false);
    for (index, character) in text.char_indices() {
        if escaped {
            escaped = false;
        } else if character == '\\' {
            escaped = true;
        } else if let Some(opened) = quote {
            if character == opened {
                quote = None;
            }
        } else if matches!(character, '"' | '\'') {
            quote = Some(character);
        } else if character == open {
            depth += 1;
        } else if character == close {
            if depth == 0 {
                return Some(index);
            }
            depth -= 1;
        }
    }
    None
}

/// Given text that starts with `{`, returns the index of the `}` that closes it.
fn matching_brace(text: &str) -> Option<usize> {
    let mut found = None;
    scan(text, |index, character, depth| {
        if character == '}' && depth == 0 {
            found = Some(index);
        }
        found.is_some()
    });
    found
}

impl Media {
    /// Whether a media query list applies. Unknown features count as not matching.
    pub fn matches(&self, query_list: &str) -> bool {
        let query_list = query_list.to_ascii_lowercase();
        split_top_level(&query_list, ',')
            .into_iter()
            .any(|query| self.matches_query(query.trim()))
    }

    fn matches_query(&self, query: &str) -> bool {
        let (negated, query) = match query.strip_prefix("not ") {
            Some(rest) => (true, rest.trim()),
            None => (false, query.strip_prefix("only ").unwrap_or(query).trim()),
        };
        let all = query.split(" and ").all(|part| {
            let part = part.trim();
            match part
                .strip_prefix('(')
                .and_then(|inner| inner.strip_suffix(')'))
            {
                Some(feature) => self.matches_feature(feature.trim()),
                None => matches!(part, "all" | "screen" | ""),
            }
        });
        all != negated
    }

    fn matches_feature(&self, feature: &str) -> bool {
        let pixels = |value: &str| {
            let value = value.trim();
            let scaled = |suffix: &str, factor: f32| {
                Some(value.strip_suffix(suffix)?.trim().parse::<f32>().ok()? * factor)
            };
            scaled("px", 1.0)
                .or_else(|| scaled("rem", 16.0))
                .or_else(|| scaled("em", 16.0))
        };
        // A range with two ends, such as `400px <= width < 600px`.
        let signs = |c: char| matches!(c, '<' | '>');
        if let (Some(first), Some(last)) = (feature.find(signs), feature.rfind(signs))
            && first != last
        {
            let start = first + 1 + usize::from(feature[first + 1..].starts_with('='));
            let name = feature[start..last].trim();
            let flipped: String = feature[first..start]
                .chars()
                .map(|c| match c {
                    '<' => '>',
                    '>' => '<',
                    other => other,
                })
                .collect();
            let low = format!("{name} {flipped} {}", feature[..first].trim());
            return self.matches_feature(&low)
                && self.matches_feature(&format!("{name} {}", &feature[last..]));
        }
        // Range syntax, such as `width >= 600px`.
        type Comparison = fn(f32, f32) -> bool;
        let comparisons: [(&str, Comparison); 4] = [
            (">=", |a, b| a >= b),
            ("<=", |a, b| a <= b),
            (">", |a, b| a > b),
            ("<", |a, b| a < b),
        ];
        for (operator, compare) in comparisons {
            if let Some((name, value)) = feature.split_once(operator) {
                let actual = match name.trim() {
                    "width" => self.width,
                    "height" => self.height,
                    _ => return false,
                };
                return pixels(value).is_some_and(|limit| compare(actual, limit));
            }
        }
        let (name, value) = feature.split_once(':').unwrap_or((feature, ""));
        let (name, value) = (name.trim(), value.trim());
        match name {
            "min-width" => pixels(value).is_some_and(|limit| self.width >= limit),
            "max-width" => pixels(value).is_some_and(|limit| self.width <= limit),
            "min-height" => pixels(value).is_some_and(|limit| self.height >= limit),
            "max-height" => pixels(value).is_some_and(|limit| self.height <= limit),
            "orientation" => (value == "landscape") == (self.width >= self.height),
            "prefers-color-scheme" => value == if PREFERS_DARK.get() { "dark" } else { "light" },
            "prefers-reduced-motion" | "prefers-contrast" => value == "no-preference",
            "hover" | "any-hover" => value == "hover",
            "pointer" | "any-pointer" => value == "fine",
            "color" | "width" | "height" => value.is_empty(),
            _ => false,
        }
    }
}

fn is_identifier_character(character: char) -> bool {
    character.is_alphanumeric() || matches!(character, '-' | '_') || !character.is_ascii()
}

/// A cursor over selector text.
struct SelectorParser<'a> {
    text: &'a str,
    position: usize,
    pseudo_element: Option<PseudoElement>,
    slotted: Vec<Selector>,
    parts: Vec<String>,
}

impl<'a> SelectorParser<'a> {
    fn peek(&self) -> Option<char> {
        self.text[self.position..].chars().next()
    }

    fn bump(&mut self) {
        self.position += self.peek().map_or(0, char::len_utf8);
    }

    /// Skips whitespace and reports whether there was any.
    fn skip_whitespace(&mut self) -> bool {
        let start = self.position;
        while self.peek().is_some_and(char::is_whitespace) {
            self.bump();
        }
        self.position > start
    }

    /// Reads an identifier, resolving backslash escapes such as the one in `.md\:flex`.
    fn identifier(&mut self) -> Option<String> {
        let mut name = String::new();
        while let Some(character) = self.peek() {
            if character == '\\' {
                self.bump();
                let first = self.peek()?;
                if first.is_ascii_hexdigit() {
                    // Up to six hex digits name a character, and one space may end them.
                    let mut code = 0u32;
                    let mut digits = 0;
                    while digits < 6
                        && let Some(digit) = self.peek().and_then(|c| c.to_digit(16))
                    {
                        code = code * 16 + digit;
                        self.bump();
                        digits += 1;
                    }
                    if self.peek().is_some_and(|c| matches!(c, ' ' | '\t' | '\n')) {
                        self.bump();
                    }
                    name.push(
                        char::from_u32(code)
                            .filter(|_| code != 0)
                            .unwrap_or('\u{fffd}'),
                    );
                    continue;
                }
                name.push(first);
            } else if is_identifier_character(character) {
                name.push(character);
            } else {
                break;
            }
            self.bump();
        }
        (!name.is_empty()).then_some(name)
    }

    /// Reads the text inside the bracket that was just opened, up to its matching close.
    fn bracketed(&mut self, close: char) -> Option<&'a str> {
        let rest = &self.text[self.position..];
        let open = if close == ')' { '(' } else { '[' };
        let end = closing_bracket(rest, open, close)?;
        self.position += end + close.len_utf8();
        Some(&rest[..end])
    }

    fn complex(&mut self) -> Option<Selector> {
        let (mut compounds, mut combinators) = (Vec::new(), Vec::new());
        self.skip_whitespace();
        loop {
            compounds.push(self.compound()?);
            let spaced = self.skip_whitespace();
            let combinator = match self.peek() {
                None => break,
                Some('>') => Combinator::Child,
                Some('+') => Combinator::NextSibling,
                Some('~') => Combinator::LaterSibling,
                Some(_) if spaced => {
                    combinators.push(Combinator::Descendant);
                    continue;
                }
                Some(_) => return None,
            };
            self.bump();
            self.skip_whitespace();
            combinators.push(combinator);
        }
        Some(Selector {
            compounds,
            combinators,
            pseudo_element: self.pseudo_element,
            slotted: std::mem::take(&mut self.slotted),
            parts: std::mem::take(&mut self.parts),
        })
    }

    fn compound(&mut self) -> Option<Compound> {
        let mut compound = Compound::default();
        let start = self.position;
        loop {
            match self.peek() {
                Some('*') if self.position == start => self.bump(),
                Some('#') => {
                    self.bump();
                    let id = self.identifier()?;
                    if compound.id.as_ref().is_some_and(|existing| *existing != id) {
                        compound.pseudos.push(Pseudo::Never); // Two ids can never match one element.
                    }
                    compound.id = Some(id);
                }
                Some('.') => {
                    self.bump();
                    compound.classes.push(self.identifier()?);
                }
                Some('[') => {
                    self.bump();
                    compound
                        .attributes
                        .push(parse_attribute(self.bracketed(']')?)?);
                }
                Some(':') => {
                    self.bump();
                    compound.pseudos.push(self.pseudo()?);
                }
                Some(character) if self.position == start && is_identifier_character(character) => {
                    compound.tag = Some(self.identifier()?.to_ascii_lowercase());
                }
                _ => break,
            }
        }
        (self.position > start).then_some(compound)
    }

    fn pseudo(&mut self) -> Option<Pseudo> {
        let is_element = self.peek() == Some(':');
        if is_element {
            self.bump();
        }
        let name = self.identifier()?.to_ascii_lowercase();
        let argument = if self.peek() == Some('(') {
            self.bump();
            Some(self.bracketed(')')?)
        } else {
            None
        };
        let legacy_element = matches!(
            name.as_str(),
            "before" | "after" | "first-line" | "first-letter"
        );
        if is_element || legacy_element {
            self.pseudo_element = Some(match name.as_str() {
                "before" => PseudoElement::Before,
                "after" => PseudoElement::After,
                "placeholder" => PseudoElement::Placeholder,
                "marker" => PseudoElement::Marker,
                "slotted" => {
                    self.slotted = parse_selector_list(argument?)?;
                    PseudoElement::Slotted
                }
                "part" => {
                    self.parts = argument?.split_whitespace().map(str::to_owned).collect();
                    PseudoElement::Part
                }
                _ => PseudoElement::Other,
            });
            return Some(Pseudo::Always);
        }
        let nth = |from_end, of_type| {
            let (step, offset) = parse_nth(argument?)?;
            Some(Pseudo::Nth {
                step,
                offset,
                from_end,
                of_type,
            })
        };
        let edge = |from_end, of_type| Pseudo::Nth {
            step: 0,
            offset: 1,
            from_end,
            of_type,
        };
        Some(match name.as_str() {
            "root" => Pseudo::Root,
            "host" => Pseudo::Host(match argument {
                Some(argument) => Some(parse_selector_list(argument)?),
                None => None,
            }),
            "host-context" => Pseudo::HostContext(parse_selector_list(argument?)?),
            "defined" => Pseudo::Defined,
            "empty" => Pseudo::Empty,
            "link" | "any-link" => Pseudo::Link,
            "checked" => Pseudo::Checked,
            "disabled" => Pseudo::Disabled,
            "enabled" => Pseudo::Enabled,
            "read-only" => Pseudo::ReadOnly(true),
            "read-write" => Pseudo::ReadOnly(false),
            "required" => Pseudo::Required(true),
            "optional" => Pseudo::Required(false),
            "has" => Pseudo::Has(parse_relative_list(argument?)?),
            "placeholder-shown" => Pseudo::PlaceholderShown,
            "hover" => Pseudo::State(State::Hover),
            "active" => Pseudo::State(State::Active),
            "focus" => Pseudo::State(State::Focus),
            "focus-visible" => Pseudo::State(State::FocusVisible),
            "focus-within" => Pseudo::State(State::FocusWithin),
            "open" => Pseudo::Open,
            "first-child" => edge(false, false),
            "last-child" => edge(true, false),
            "first-of-type" => edge(false, true),
            "last-of-type" => edge(true, true),
            "only-child" => Pseudo::Only { of_type: false },
            "only-of-type" => Pseudo::Only { of_type: true },
            "nth-child" => nth(false, false)?,
            "nth-last-child" => nth(true, false)?,
            "nth-of-type" => nth(false, true)?,
            "nth-last-of-type" => nth(true, true)?,
            "not" => Pseudo::Not(parse_selector_list(argument?)?),
            "is" | "matches" | "-webkit-any" => Pseudo::Is(parse_selector_list(argument?)?, true),
            "where" => Pseudo::Is(parse_selector_list(argument?)?, false),
            // A vendor pseudo-class Chrome does not know makes the whole rule invalid there too.
            name if name.starts_with('-') && !name.starts_with("-webkit-") => return None,
            _ => Pseudo::Never,
        })
    }
}

/// Parses the inside of an attribute selector, such as `type="text" i`.
fn parse_attribute(inner: &str) -> Option<AttributeTest> {
    let inner = inner.trim();
    let name_end = inner
        .find(|c: char| !is_identifier_character(c))
        .unwrap_or(inner.len());
    let (name, rest) = (
        inner[..name_end].to_ascii_lowercase(),
        inner[name_end..].trim_start(),
    );
    if name.is_empty() {
        return None;
    }
    if rest.is_empty() {
        return Some(AttributeTest {
            name,
            operator: AttributeOperator::Exists,
            value: String::new(),
            ignore_case: false,
        });
    }
    let (operator, rest) = [
        ("~=", AttributeOperator::Includes),
        ("|=", AttributeOperator::DashMatch),
        ("^=", AttributeOperator::Prefix),
        ("$=", AttributeOperator::Suffix),
        ("*=", AttributeOperator::Substring),
        ("=", AttributeOperator::Equals),
    ]
    .into_iter()
    .find_map(|(symbol, operator)| Some((operator, rest.strip_prefix(symbol)?.trim_start())))?;

    let (value, flags) = match rest.chars().next()? {
        quote @ ('"' | '\'') => {
            let close = rest[1..].find(quote)? + 1;
            (&rest[1..close], rest[close + 1..].trim())
        }
        _ => rest.split_once(char::is_whitespace).unwrap_or((rest, "")),
    };
    Some(AttributeTest {
        name,
        operator,
        value: value.to_owned(),
        ignore_case: flags.trim().eq_ignore_ascii_case("i"),
    })
}

/// Parses the `an + b` argument of `:nth-child()` into (step, offset).
fn parse_nth(argument: &str) -> Option<(i32, i32)> {
    let text: String = argument.to_ascii_lowercase().split_whitespace().collect();
    match text.as_str() {
        "odd" => return Some((2, 1)),
        "even" => return Some((2, 0)),
        _ => {}
    }
    let Some((step, offset)) = text.split_once('n') else {
        return Some((0, text.parse().ok()?));
    };
    let step = match step {
        "" | "+" => 1,
        "-" => -1,
        _ => step.parse().ok()?,
    };
    let offset = if offset.is_empty() {
        0
    } else {
        offset.parse().ok()?
    };
    Some((step, offset))
}

/// The element children of a node's parent, which are the node's siblings including itself.
fn element_siblings(doc: &Document, node: NodeId) -> impl Iterator<Item = NodeId> + '_ {
    let parent = doc.node(node).parent;
    let children = parent.map_or(&[][..], |parent| &doc.node(parent).children[..]);
    children
        .iter()
        .copied()
        .filter(|&child| doc.element(child).is_some())
}

impl Selector {
    /// Parses one complex selector. Returns `None` if it is not valid.
    pub fn parse(text: &str) -> Option<Self> {
        let text = text.trim();
        let mut parser = SelectorParser {
            text,
            position: 0,
            pseudo_element: None,
            slotted: Vec::new(),
            parts: Vec::new(),
        };
        let selector = parser.complex()?;
        (parser.position == text.len()).then_some(selector)
    }

    /// The selector's specificity.
    pub fn specificity(&self) -> Specificity {
        let add = |(a, b, c): Specificity, (x, y, z): Specificity| (a + x, b + y, c + z);
        self.compounds
            .iter()
            .map(Compound::specificity)
            .fold((0, 0, 0), add)
    }

    /// Whether the selector matches the given node itself, not one of its pseudo-elements.
    pub fn matches(&self, doc: &Document, node: NodeId) -> bool {
        self.matches_in(doc, node, None)
    }

    /// Like [`Selector::matches`], for a selector in the shadow tree of `host`.
    fn matches_in(&self, doc: &Document, node: NodeId, host: Option<NodeId>) -> bool {
        self.pseudo_element.is_none() && self.matches_origin(doc, node, host)
    }

    /// Whether the selector matches the node, ignoring any pseudo-element it targets. `host` is
    /// the element in whose shadow tree the stylesheet is, if it is in one.
    pub fn matches_origin(&self, doc: &Document, node: NodeId, host: Option<NodeId>) -> bool {
        self.matches_from(doc, node, self.compounds.len() - 1, host)
    }

    /// Whether the selector ends in `:host`, so that it is about the host of its tree.
    pub fn is_about_host(&self) -> bool {
        self.compounds[self.compounds.len() - 1].is_about_host()
    }

    /// Whether a node shown in a slot this selector matches is one it styles.
    pub fn allows_slotted(&self, doc: &Document, node: NodeId) -> bool {
        self.slotted
            .iter()
            .any(|selector| selector.matches(doc, node))
    }

    /// Whether an element with these parts is one a `::part()` selector styles.
    pub fn allows_parts(&self, part: &str) -> bool {
        self.parts
            .iter()
            .all(|wanted| part.split_ascii_whitespace().any(|part| part == wanted))
    }

    /// The pseudo-element the selector targets, if any.
    pub fn pseudo_element(&self) -> Option<PseudoElement> {
        self.pseudo_element
    }

    /// The id, class and tag the subject compound requires, used to index rules.
    pub fn subject_keys(&self) -> (Option<&str>, Option<&str>, Option<&str>) {
        let subject = &self.compounds[self.compounds.len() - 1];
        (
            subject.id.as_deref(),
            subject.classes.first().map(String::as_str),
            subject.tag.as_deref(),
        )
    }

    /// The parts of the selector whose subject can match differently when its siblings change,
    /// or when its own children do. Returns `None` if that cannot be narrowed down.
    pub fn unstable_parts(&self) -> Option<Vec<Unstable>> {
        let mut parts = Vec::new();
        for (index, compound) in self.compounds.iter().enumerate() {
            let on_siblings = compound.stability()?;
            let joined = index > 0
                && matches!(
                    self.combinators[index - 1],
                    Combinator::NextSibling | Combinator::LaterSibling
                );
            let on_children = compound.counts_children();
            if on_siblings || joined || on_children {
                parts.push(Unstable {
                    selector: Self {
                        compounds: self.compounds[..=index].to_vec(),
                        combinators: self.combinators[..index].to_vec(),
                        pseudo_element: None,
                        slotted: Vec::new(),
                        parts: Vec::new(),
                    },
                    on_siblings: on_siblings || joined,
                    on_children,
                });
            }
        }
        Some(parts)
    }

    /// Whether the selector asks what is inside or behind an element.
    pub fn looks_ahead(&self) -> bool {
        self.compounds.iter().any(Compound::looks_ahead)
    }

    /// The selectors inside its `:has()`, at any depth, which say what the element has.
    pub fn has_arguments(&self, out: &mut Vec<Self>) {
        for compound in &self.compounds {
            for pseudo in &compound.pseudos {
                match pseudo {
                    Pseudo::Has(list) => {
                        for (_, selector) in list {
                            out.push(selector.clone());
                            selector.has_arguments(out);
                        }
                    }
                    Pseudo::Is(list, _)
                    | Pseudo::Not(list)
                    | Pseudo::HostContext(list)
                    | Pseudo::Host(Some(list)) => {
                        list.iter().for_each(|selector| selector.has_arguments(out));
                    }
                    _ => {}
                }
            }
        }
    }

    /// Collects every attribute the selector looks at, at any depth.
    pub fn attributes_into(&self, out: &mut std::collections::HashSet<String>) {
        for compound in &self.compounds {
            out.extend(compound.own_attributes().map(str::to_ascii_lowercase));
            compound
                .inner_selectors()
                .for_each(|inner| inner.attributes_into(out));
        }
    }

    /// Collects the attributes that decide whether elements other than the one the selector
    /// is about match it: those its compounds before the last look at, and any looked at
    /// inside a pseudo-class.
    pub fn context_attributes_into(&self, out: &mut std::collections::HashSet<String>) {
        let last = self.compounds.len().saturating_sub(1);
        for (index, compound) in self.compounds.iter().enumerate() {
            if index < last {
                out.extend(compound.own_attributes().map(str::to_ascii_lowercase));
            }
            compound
                .inner_selectors()
                .for_each(|inner| inner.attributes_into(out));
        }
    }

    /// Collects the classes that decide whether elements other than the one the selector is
    /// about match it: those of its compounds before the last, and any inside a pseudo-class.
    pub fn context_classes_into(&self, out: &mut std::collections::HashSet<String>) {
        let last = self.compounds.len().saturating_sub(1);
        let mut ids = std::collections::HashSet::new();
        for (index, compound) in self.compounds.iter().enumerate() {
            if index < last {
                out.extend(compound.classes.iter().cloned());
            }
            for pseudo in &compound.pseudos {
                match pseudo {
                    Pseudo::Has(list) => list
                        .iter()
                        .for_each(|(_, selector)| selector.names_into(out, &mut ids)),
                    Pseudo::Is(list, _)
                    | Pseudo::Not(list)
                    | Pseudo::HostContext(list)
                    | Pseudo::Host(Some(list)) => {
                        list.iter()
                            .for_each(|selector| selector.names_into(out, &mut ids));
                    }
                    _ => {}
                }
            }
        }
    }

    /// Collects the classes and ids the selector names, at any depth.
    pub fn names_into(
        &self,
        classes: &mut std::collections::HashSet<String>,
        ids: &mut std::collections::HashSet<String>,
    ) {
        for compound in &self.compounds {
            classes.extend(compound.classes.iter().cloned());
            ids.extend(compound.id.iter().cloned());
            for pseudo in &compound.pseudos {
                match pseudo {
                    Pseudo::Has(list) => list
                        .iter()
                        .for_each(|(_, selector)| selector.names_into(classes, ids)),
                    Pseudo::Is(list, _)
                    | Pseudo::Not(list)
                    | Pseudo::HostContext(list)
                    | Pseudo::Host(Some(list)) => {
                        list.iter()
                            .for_each(|selector| selector.names_into(classes, ids));
                    }
                    _ => {}
                }
            }
        }
    }

    /// Whether a node may be what the selector's last compound is about, ignoring the rest.
    pub fn ends_may_match(&self, doc: &Document, node: NodeId) -> bool {
        self.compounds
            .last()
            .is_none_or(|compound| compound.may_match(doc, node))
    }

    /// Whether the selector asks about an attribute, anywhere in it.
    pub fn reads_attribute(&self, name: &str) -> bool {
        self.compounds
            .iter()
            .any(|compound| compound.reads_attribute(name))
    }

    /// The elements whose hovering, pressing or focus the selector asks about, with which.
    pub fn stateful_parts(&self) -> Vec<(State, Self)> {
        let mut parts = Vec::new();
        for compound in &self.compounds {
            let mut states = Vec::new();
            compound.asked_states(&mut states);
            for state in states {
                let bare = Self {
                    compounds: vec![Compound {
                        pseudos: Vec::new(),
                        ..compound.clone()
                    }],
                    combinators: Vec::new(),
                    pseudo_element: None,
                    slotted: Vec::new(),
                    parts: Vec::new(),
                };
                parts.push((state, bare));
            }
        }
        parts
    }

    fn is_unstable(&self) -> bool {
        self.unstable_parts().is_none_or(|parts| !parts.is_empty())
    }

    /// Whether the selector could match the node if it had other siblings or children.
    pub fn may_match(&self, doc: &Document, node: NodeId) -> bool {
        self.may_match_from(doc, node, self.compounds.len() - 1)
    }

    fn may_match_from(&self, doc: &Document, node: NodeId, index: usize) -> bool {
        if !self.compounds[index].may_match(doc, node) {
            return false;
        }
        if index == 0 {
            return true;
        }
        let parent = doc.parent_or_host(node);
        match self.combinators[index - 1] {
            // Whether a shadow root is above is not looked into.
            _ if parent.is_some_and(|parent| doc.host(parent).is_some()) => true,
            Combinator::Child => {
                parent.is_some_and(|parent| self.may_match_from(doc, parent, index - 1))
            }
            Combinator::Descendant => std::iter::successors(parent, |&id| doc.parent_or_host(id))
                .any(|id| self.may_match_from(doc, id, index - 1)),
            Combinator::NextSibling | Combinator::LaterSibling => true,
        }
    }

    /// Whether compound `index` matches `node` and everything to its left matches around it.
    fn matches_from(
        &self,
        doc: &Document,
        node: NodeId,
        index: usize,
        host: Option<NodeId>,
    ) -> bool {
        if !self.compounds[index].matches(doc, node, host) {
            return false;
        }
        if index == 0 {
            return true;
        }
        // Above a shadow tree there is only its host, and nothing above that.
        let up = |node: NodeId| {
            if Some(node) == host {
                return None;
            }
            let parent = doc.node(node).parent?;
            match doc.host(parent) {
                Some(above) => (Some(above) == host).then_some(above),
                None => Some(parent),
            }
        };
        match self.combinators[index - 1] {
            Combinator::Child => {
                up(node).is_some_and(|parent| self.matches_from(doc, parent, index - 1, host))
            }
            Combinator::Descendant => std::iter::successors(up(node), |&id| up(id))
                .any(|id| self.matches_from(doc, id, index - 1, host)),
            Combinator::NextSibling => {
                let previous = element_siblings(doc, node)
                    .take_while(|&sibling| sibling != node)
                    .last();
                previous.is_some_and(|previous| self.matches_from(doc, previous, index - 1, host))
            }
            Combinator::LaterSibling => element_siblings(doc, node)
                .take_while(|&sibling| sibling != node)
                .any(|sibling| self.matches_from(doc, sibling, index - 1, host)),
        }
    }
}

impl Compound {
    fn specificity(&self) -> Specificity {
        let mut specificity = (
            u32::from(self.id.is_some()),
            (self.classes.len() + self.attributes.len()) as u32,
            u32::from(self.tag.is_some()),
        );
        for pseudo in &self.pseudos {
            match pseudo {
                Pseudo::Not(list) | Pseudo::Is(list, true) => {
                    let (a, b, c) = list
                        .iter()
                        .map(Selector::specificity)
                        .max()
                        .unwrap_or_default();
                    specificity = (specificity.0 + a, specificity.1 + b, specificity.2 + c);
                }
                Pseudo::Has(list) => {
                    let inner = list.iter().map(|(_, selector)| selector.specificity());
                    let (a, b, c) = inner.max().unwrap_or_default();
                    specificity = (specificity.0 + a, specificity.1 + b, specificity.2 + c);
                }
                Pseudo::Host(list) => {
                    let inner = list.iter().flatten().map(Selector::specificity).max();
                    let (a, b, c) = inner.unwrap_or_default();
                    specificity = (specificity.0 + a, specificity.1 + b + 1, specificity.2 + c);
                }
                Pseudo::Is(_, false) => {}
                Pseudo::Always => specificity.2 += 1,
                _ => specificity.1 += 1,
            }
        }
        specificity
    }

    /// Whether the compound is about the host of its shadow tree.
    fn is_about_host(&self) -> bool {
        self.pseudos
            .iter()
            .any(|pseudo| matches!(pseudo, Pseudo::Host(_) | Pseudo::HostContext(_)))
    }

    fn matches(&self, doc: &Document, node: NodeId, host: Option<NodeId>) -> bool {
        // From inside its shadow tree, a host is only seen through `:host`.
        if Some(node) == host && !self.is_about_host() {
            return false;
        }
        self.matches_itself(doc, node)
            && self
                .pseudos
                .iter()
                .all(|pseudo| pseudo.matches(doc, node, host))
    }

    fn may_match(&self, doc: &Document, node: NodeId) -> bool {
        self.matches_itself(doc, node)
            && self.pseudos.iter().all(|pseudo| match pseudo {
                Pseudo::Nth { .. }
                | Pseudo::Only { .. }
                | Pseudo::Empty
                | Pseudo::PlaceholderShown
                | Pseudo::State(_) => true,
                Pseudo::Is(list, _) => list.iter().any(|selector| selector.may_match(doc, node)),
                Pseudo::Not(list) => {
                    list.iter().any(Selector::is_unstable) || pseudo.matches(doc, node, None)
                }
                Pseudo::Host(_) | Pseudo::HostContext(_) | Pseudo::Has(_) => true,
                _ => pseudo.matches(doc, node, None),
            })
    }

    /// Whether the compound depends on its subject's siblings, or `None` if it looks at
    /// the siblings of some other element.
    fn stability(&self) -> Option<bool> {
        let mut unstable = false;
        for pseudo in &self.pseudos {
            match pseudo {
                Pseudo::Nth { .. } | Pseudo::Only { .. } => unstable = true,
                Pseudo::Is(list, _) | Pseudo::Not(list) => {
                    for selector in list {
                        let last = selector.compounds.len() - 1;
                        for part in selector.unstable_parts()? {
                            if part.selector.compounds.len() - 1 != last {
                                return None;
                            }
                            unstable |= part.on_siblings;
                        }
                    }
                }
                _ => {}
            }
        }
        Some(unstable)
    }

    fn asked_states(&self, states: &mut Vec<State>) {
        for pseudo in &self.pseudos {
            match pseudo {
                Pseudo::State(state) if !states.contains(state) => states.push(*state),
                Pseudo::Is(list, _)
                | Pseudo::Not(list)
                | Pseudo::HostContext(list)
                | Pseudo::Host(Some(list)) => list
                    .iter()
                    .flat_map(|selector| &selector.compounds)
                    .for_each(|compound| compound.asked_states(states)),
                _ => {}
            }
        }
    }

    /// The attributes the compound itself looks at: those its attribute selectors name, and
    /// those its pseudo-classes about forms and links look at.
    fn own_attributes(&self) -> impl Iterator<Item = &str> {
        let looked_at = self.pseudos.iter().flat_map(|pseudo| match pseudo {
            Pseudo::Link => &["href"][..],
            Pseudo::Checked => &["checked", "selected", "type"],
            Pseudo::Disabled | Pseudo::Enabled => &["disabled", "type"],
            Pseudo::ReadOnly(_) => &["readonly", "disabled", "contenteditable", "type"],
            Pseudo::Required(_) => &["required", "type"],
            Pseudo::PlaceholderShown => &["placeholder", "value", "type"],
            Pseudo::Open => &["open"],
            _ => &[],
        });
        let named = self.attributes.iter().map(|test| test.name.as_str());
        named.chain(looked_at.copied())
    }

    /// The selector lists inside the compound's pseudo-classes.
    fn inner_selectors(&self) -> impl Iterator<Item = &Selector> {
        self.pseudos
            .iter()
            .flat_map(|pseudo| -> Box<dyn Iterator<Item = &Selector> + '_> {
                match pseudo {
                    Pseudo::Has(list) => Box::new(list.iter().map(|(_, selector)| selector)),
                    Pseudo::Is(list, _)
                    | Pseudo::Not(list)
                    | Pseudo::HostContext(list)
                    | Pseudo::Host(Some(list)) => Box::new(list.iter()),
                    _ => Box::new(std::iter::empty()),
                }
            })
    }

    fn reads_attribute(&self, name: &str) -> bool {
        self.own_attributes()
            .any(|attribute| attribute.eq_ignore_ascii_case(name))
            || self.pseudos.iter().any(|pseudo| match pseudo {
                Pseudo::Has(list) => list.iter().any(|(_, s)| s.reads_attribute(name)),
                Pseudo::Is(list, _)
                | Pseudo::Not(list)
                | Pseudo::HostContext(list)
                | Pseudo::Host(Some(list)) => list.iter().any(|s| s.reads_attribute(name)),
                _ => false,
            })
    }

    fn looks_ahead(&self) -> bool {
        self.pseudos.iter().any(|pseudo| match pseudo {
            Pseudo::Has(_) => true,
            Pseudo::Is(list, _)
            | Pseudo::Not(list)
            | Pseudo::HostContext(list)
            | Pseudo::Host(Some(list)) => list.iter().any(Selector::looks_ahead),
            _ => false,
        })
    }

    fn counts_children(&self) -> bool {
        self.pseudos.iter().any(|pseudo| match pseudo {
            Pseudo::Empty | Pseudo::PlaceholderShown => true,
            Pseudo::Is(list, _) | Pseudo::Not(list) => list
                .iter()
                .any(|selector| selector.compounds.iter().any(Self::counts_children)),
            _ => false,
        })
    }

    /// Whether everything but the pseudo-classes matches.
    fn matches_itself(&self, doc: &Document, node: NodeId) -> bool {
        let Some(element) = doc.element(node) else {
            return false;
        };
        self.tag.as_ref().is_none_or(|tag| *tag == element.name)
            && self
                .id
                .as_ref()
                .is_none_or(|id| element.attribute("id") == Some(id))
            && self
                .classes
                .iter()
                .all(|class| element.classes().any(|c| c == class))
            && self
                .attributes
                .iter()
                .all(|test| test.matches(element.attribute(&test.name)))
    }
}

impl AttributeTest {
    fn matches(&self, actual: Option<&str>) -> bool {
        let Some(actual) = actual else {
            return false;
        };
        let (actual, expected) = if self.ignore_case {
            (actual.to_ascii_lowercase(), self.value.to_ascii_lowercase())
        } else {
            (actual.to_owned(), self.value.clone())
        };
        let expected = expected.as_str();
        match self.operator {
            AttributeOperator::Exists => true,
            AttributeOperator::Equals => actual == expected,
            AttributeOperator::Includes => {
                actual.split_ascii_whitespace().any(|word| word == expected)
            }
            AttributeOperator::DashMatch => {
                actual == expected
                    || actual
                        .strip_prefix(expected)
                        .is_some_and(|rest| rest.starts_with('-'))
            }
            AttributeOperator::Prefix => !expected.is_empty() && actual.starts_with(expected),
            AttributeOperator::Suffix => !expected.is_empty() && actual.ends_with(expected),
            AttributeOperator::Substring => !expected.is_empty() && actual.contains(expected),
        }
    }
}

impl Pseudo {
    fn matches(&self, doc: &Document, node: NodeId, host: Option<NodeId>) -> bool {
        let Some(element) = doc.element(node) else {
            return false;
        };
        let same_type = |sibling: NodeId| {
            doc.element(sibling)
                .is_some_and(|other| other.name == element.name)
        };
        match self {
            Self::Never => false,
            Self::State(state) => doc.states().holds(*state, node),
            Self::Host(list) => {
                Some(node) == host
                    && list
                        .as_ref()
                        .is_none_or(|list| list.iter().any(|selector| selector.matches(doc, node)))
            }
            Self::HostContext(list) => {
                Some(node) == host
                    && std::iter::successors(Some(node), |&id| doc.parent_or_host(id))
                        .any(|id| list.iter().any(|selector| selector.matches(doc, id)))
            }
            Self::Defined => doc.is_defined(node),
            Self::Always => true,
            Self::PlaceholderShown => {
                matches!(element.name.as_str(), "input" | "textarea")
                    && element.attribute("placeholder").is_some()
                    && match doc.entered(node) {
                        Some(Entered::Text(filled)) => !filled,
                        _ => {
                            element.attribute("value").is_none_or(str::is_empty)
                                && (element.name == "input" || doc.text_content(node).is_empty())
                        }
                    }
            }
            Self::Open => element.attribute("open").is_some(),
            Self::Root => doc.node(node).parent == Some(doc.root()),
            Self::Empty => doc
                .node(node)
                .children
                .iter()
                .all(|&child| matches!(doc.node(child).data, NodeData::Comment(_))),
            Self::Link => {
                matches!(element.name.as_str(), "a" | "area") && element.attribute("href").is_some()
            }
            Self::Checked => match doc.entered(node) {
                Some(Entered::Check(on)) => on,
                _ => {
                    element.attribute("checked").is_some()
                        || element.attribute("selected").is_some()
                }
            },
            Self::Disabled => is_disabled(doc, node),
            Self::ReadOnly(wanted) => is_editable(doc, node, element) != *wanted,
            Self::Required(wanted) => {
                matches!(element.name.as_str(), "input" | "select" | "textarea")
                    && element.attribute("required").is_some() == *wanted
            }
            Self::Has(list) => list.iter().any(|(combinator, selector)| {
                let fits = |id: NodeId| id != node && selector.matches_in(doc, id, host);
                let mut later = element_siblings(doc, node)
                    .skip_while(|&id| id != node)
                    .skip(1);
                match combinator {
                    Combinator::Child if selector.compounds.len() == 1 => {
                        doc.node(node).children.iter().any(|&id| fits(id))
                    }
                    Combinator::NextSibling => later.next().is_some_and(fits),
                    Combinator::LaterSibling => later.any(fits),
                    _ => doc.subtree(node).into_iter().any(fits),
                }
            }),
            Self::Enabled => {
                matches!(
                    element.name.as_str(),
                    "input" | "button" | "select" | "textarea" | "option" | "optgroup" | "fieldset"
                ) && !is_disabled(doc, node)
            }
            Self::Only { of_type } => {
                let alike =
                    element_siblings(doc, node).filter(|&sibling| !of_type || same_type(sibling));
                alike.count() == 1
            }
            Self::Nth {
                step,
                offset,
                from_end,
                of_type,
            } => {
                let siblings: Vec<NodeId> = element_siblings(doc, node)
                    .filter(|&sibling| !of_type || same_type(sibling))
                    .collect();
                let Some(index) = siblings.iter().position(|&sibling| sibling == node) else {
                    return false;
                };
                let position = if *from_end {
                    siblings.len() - index
                } else {
                    index + 1
                } as i32;
                // The position must equal step * n + offset for some n >= 0.
                let distance = position - offset;
                if *step == 0 {
                    distance == 0
                } else {
                    distance % step == 0 && distance / step >= 0
                }
            }
            Self::Not(list) => !list
                .iter()
                .any(|selector| selector.matches_in(doc, node, host)),
            Self::Is(list, _) => list
                .iter()
                .any(|selector| selector.matches_in(doc, node, host)),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::html;

    const DESKTOP: Media = Media {
        width: 1000.0,
        height: 700.0,
    };

    fn declaration(name: &str, value: &str, important: bool) -> Declaration {
        Declaration {
            name: name.to_owned(),
            value: value.to_owned(),
            important,
        }
    }

    #[test]
    fn rules_and_declarations_are_parsed() {
        let css = "/* note */ div, .a { Color: RED; margin : 0 auto ;; } p{width:1px ! important}";
        let sheet = parse(css, DESKTOP);
        assert_eq!(sheet.rules.len(), 2);
        assert_eq!(sheet.rules[0].selectors.len(), 2);
        assert_eq!(
            sheet.rules[0].declarations,
            [
                declaration("color", "RED", false),
                declaration("margin", "0 auto", false)
            ]
        );
        assert_eq!(
            sheet.rules[1].declarations,
            [declaration("width", "1px", true)]
        );
    }

    #[test]
    fn values_may_hold_delimiters_inside_strings_and_functions() {
        let declarations = parse_declarations(
            "background: url(data:image/png;base64,AA==) no-repeat; content: \"a;b}\"; \
             --Main-Color: #FFF; color: var(--Main-Color)",
        );
        assert_eq!(
            declarations,
            [
                declaration(
                    "background",
                    "url(data:image/png;base64,AA==) no-repeat",
                    false
                ),
                declaration("content", "\"a;b}\"", false),
                declaration("--Main-Color", "#FFF", false),
                declaration("color", "var(--Main-Color)", false),
            ]
        );
        let sheet = parse(
            "a::after { content: \"}\"; color: red } b { color: blue }",
            DESKTOP,
        );
        assert_eq!(sheet.rules.len(), 2);
    }

    #[test]
    fn addresses_in_stylesheets_become_absolute() {
        let css = "a { background: url(x.png) } b { background: URL( '../y z.png' ) no-repeat; c: url(#d) } @font-face { src: url(data:a) } e { f: url(";
        assert_eq!(
            absolute_urls(css, "https://h.test/css/s.css"),
            "a { background: url(\"https://h.test/css/x.png\") } b { background: URL(\"https://h.test/y z.png\" ) no-repeat; c: url(#d) } @font-face { src: url(\"data:a\") } e { f: url("
        );
    }

    #[test]
    fn media_queries_include_or_skip_their_rules() {
        let css = "@import 'x.css'; @media (min-width: 600px) { a { width: 1px } } \
                   @media screen and (max-width: 500px) { a { width: 2px } } \
                   @media print { a { width: 3px } } @media not print { a { width: 4px } } \
                   @media (prefers-color-scheme: dark) { a { width: 5px } } \
                   @media (width >= 900px) and (orientation: landscape) { a { width: 6px } } \
                   @font-face { font-family: x } @layer base { a { width: 7px } } a { width: 8px }";
        let widths = |media| -> Vec<String> {
            let rules = parse(css, media).rules;
            rules
                .iter()
                .map(|rule| rule.declarations[0].value.clone())
                .collect()
        };
        assert_eq!(widths(DESKTOP), ["1px", "4px", "6px", "7px", "8px"]);
        let sheet = parse(css, DESKTOP);
        assert_eq!(sheet.font_faces.len(), 1);
        assert_eq!(sheet.rules[3].layer, Some(0));
        let phone = Media {
            width: 400.0,
            height: 800.0,
        };
        assert_eq!(widths(phone), ["2px", "4px", "7px", "8px"]);
    }

    #[test]
    fn invalid_selectors_drop_the_rule_and_an_unclosed_block_runs_to_the_end() {
        let css = "a > > b { width: 1px } a:-moz-thing, b { width: 2px } div..x { width: 3px } div { width: 4px";
        let sheet = parse(css, DESKTOP);
        assert_eq!(sheet.rules.len(), 1);
        assert_eq!(sheet.rules[0].declarations[0].value, "4px");
    }

    #[test]
    fn specificity_counts_ids_classes_and_types() {
        let specificity = |text| Selector::parse(text).map(|s| s.specificity());
        assert_eq!(specificity("*"), Some((0, 0, 0)));
        assert_eq!(specificity("div"), Some((0, 0, 1)));
        assert_eq!(specificity("div.a.b"), Some((0, 2, 1)));
        assert_eq!(specificity("#x .a > div + p"), Some((1, 1, 2)));
        assert_eq!(specificity("a[href]:hover::before"), Some((0, 2, 2)));
        assert_eq!(specificity("li:not(.a, #b):first-child"), Some((1, 1, 1)));
        assert_eq!(specificity(":where(#a) :is(.b, p)"), Some((0, 1, 0)));
        assert_eq!(specificity(""), None);
        assert_eq!(parse_selector_list("a,"), None);
    }

    fn matcher(markup: &str) -> impl Fn(&str, &str) -> bool {
        let doc = html::parse(markup);
        move |selector: &str, id: &str| {
            let has_id = |n: &NodeId| {
                doc.element(*n)
                    .is_some_and(|e| e.attribute("id") == Some(id))
            };
            let node = doc.ids().find(has_id);
            Selector::parse(selector)
                .zip(node)
                .is_some_and(|(selector, node)| selector.matches(&doc, node))
        }
    }

    #[test]
    fn combinators_relate_elements() {
        let matches = matcher(
            "<div class='outer'><section id='s'><div id='target' class='inner box'></div></section>\
             <p id='p1'></p><p id='p2'></p><span id='sp'></span></div>",
        );
        assert!(matches("div", "target"));
        assert!(matches("#target.box.inner", "target"));
        assert!(matches(".outer div", "target"));
        assert!(matches("body .outer section .box", "target"));
        assert!(matches("section > .box", "target"));
        assert!(!matches(".outer > .box", "target"));
        assert!(matches(".outer > section > div", "target"));
        assert!(!matches(".inner .box", "target"));
        assert!(matches("section + p", "p1"));
        assert!(!matches("section + p", "p2"));
        assert!(matches("section ~ p", "p2"));
        assert!(matches("p + p + span", "sp"));
        assert!(matches("  div   div  ", "target"));
    }

    #[test]
    fn attribute_selectors_compare_values() {
        let matches = matcher(
            "<a id='a' href='https://example.com/x.PDF' lang='en-GB' class='btn big' data-x></a>",
        );
        assert!(matches("[data-x]", "a"));
        assert!(matches("a[href^='https://']", "a"));
        assert!(matches("a[href$='.pdf' i]", "a"));
        assert!(!matches("a[href$='.pdf']", "a"));
        assert!(matches("[href*=example]", "a"));
        assert!(matches("[class~=big]", "a"));
        assert!(!matches("[class=big]", "a"));
        assert!(matches("[lang|=en]", "a"));
        assert!(!matches("[title]", "a"));
    }

    #[test]
    fn structural_pseudo_classes_count_siblings() {
        let matches = matcher(
            "<ul><li id='one'></li><li id='two' class='x'></li><li id='three'></li><p id='p'></p></ul>\
             <a id='link' href='#'></a><a id='plain'></a><input id='off' disabled>",
        );
        assert!(matches("li:first-child", "one"));
        assert!(!matches("li:first-child", "two"));
        assert!(matches("li:last-of-type", "three"));
        assert!(!matches("li:last-child", "three"));
        assert!(matches("li:nth-child(2)", "two"));
        assert!(matches("li:nth-child(odd)", "three"));
        assert!(matches("li:nth-child(2n+1)", "one"));
        assert!(matches("li:nth-child(-n+2)", "two"));
        assert!(!matches("li:nth-child(-n+2)", "three"));
        assert!(matches("li:nth-last-child(2)", "three"));
        assert!(matches("p:only-of-type", "p"));
        assert!(matches("li:not(.x)", "one"));
        assert!(!matches("li:not(.x)", "two"));
        assert!(matches(":is(li, p).x", "two"));
        assert!(matches("a:link", "link"));
        assert!(!matches("a:link", "plain"));
        assert!(matches("input:disabled", "off"));
        assert!(matches("li:empty", "one"));
        assert!(matches("html:root li", "one"));
        assert!(matches("li:not(:nth-child(2)):not(.y)", "one"));
        assert!(!matches("li:not(:nth-child(2))", "two"));
    }

    #[test]
    fn interactive_and_pseudo_element_selectors_parse_but_never_match() {
        let matches = matcher("<a id='a' href='#'></a>");
        for selector in [
            "a:hover",
            "a::before",
            "a:focus-visible",
            "a:has(b)",
            "a::-webkit-scrollbar",
        ] {
            assert!(Selector::parse(selector).is_some(), "{selector}");
            assert!(!matches(selector, "a"), "{selector}");
        }
        // The rest of a selector list still applies.
        let list = parse_selector_list("a:hover, a").map(|list| list.len());
        assert_eq!(list, Some(2));
    }

    #[test]
    fn escaped_class_names_are_understood() {
        let matches = matcher("<div id='d' class='md:flex w-1/2'></div>");
        assert!(matches(".md\\:flex", "d"));
        assert!(matches(".w-1\\/2", "d"));
        // Characters by their number, as `.\31 0` is the class `10`.
        let matches = matcher("<div id='d' class='10 é'></div>");
        assert!(matches(".\\31 0", "d"));
        assert!(matches(".\\e9", "d"));
    }

    #[test]
    fn rules_can_be_nested() {
        let css = ".a { color: red; &:hover { color: blue } .b & { x: y } > p, & + i { left: 0 }
            @media (width >= 40rem) { top: 1px; &::before { top: 2px } } @media (width >= 900rem) { top: 3px }
            --held: { a: b }; @layer u { right: 0 } bottom: 4px } b, i { &.c { y: z } .q-\\& { w: v } em& { u: t } }";
        let sheet = parse(css, DESKTOP);
        let rules: Vec<String> = sheet
            .rules
            .iter()
            .map(|rule| {
                let names: Vec<&str> = rule.declarations.iter().map(|d| d.name.as_str()).collect();
                format!("{} {}", rule.selectors.len(), names.join("+"))
            })
            .collect();
        assert_eq!(
            rules,
            [
                "1 color", "1 color", "1 x", "2 left", "1 top", "1 top", "1 --held", "1 right",
                "1 bottom", "2 y", "2 w", "1 u"
            ]
        );
        assert_eq!(
            nested_selectors(".a, b", "&:hover, i"),
            ".a:hover,b:hover,.a i,b i"
        );
        assert_eq!(nested_selectors(".a, b", "em&"), "em:is(.a, b)");
        assert_eq!(
            nested_selectors(".a\\,b", "& .x\\& > &"),
            ".a\\,b .x\\& > .a\\,b"
        );
        assert!(DESKTOP.matches("(400px <= width < 1001px)"));
        assert!(!DESKTOP.matches("(400px < width < 1000px)"));
    }
}
