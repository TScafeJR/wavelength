//! The document tree.
//!
//! Nodes live in one arena and refer to each other by [`NodeId`]. An id stays
//! valid for the life of the document and is never reused, even after its
//! node is taken out of the tree, so scripts can hold on to detached nodes.
//! Order in the tree comes only from [`Node::children`]: ids say nothing about it.
//!
//! Every change is recorded as it happens, and [`Document::take_changes`]
//! hands the record to whoever keeps styles and layout up to date.

use std::collections::{HashMap, HashSet};
use std::fmt;

/// A handle to a node in a [`Document`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct NodeId(pub(crate) usize);

impl NodeId {
    /// The node's position in the document's arena, for indexing per-node data.
    pub fn index(self) -> usize {
        self.0
    }
}

/// An element's tag name and attributes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Element {
    /// The tag name, lowercased.
    pub name: String,
    /// Attributes in source order, with lowercased names.
    pub attributes: Vec<(String, String)>,
}

impl Element {
    /// The value of the named attribute, if present.
    pub fn attribute(&self, name: &str) -> Option<&str> {
        self.attributes
            .iter()
            .find(|(key, _)| key == name)
            .map(|(_, value)| value.as_str())
    }

    /// The whitespace-separated entries of the `class` attribute.
    pub fn classes(&self) -> impl Iterator<Item = &str> {
        self.attribute("class")
            .unwrap_or_default()
            .split_ascii_whitespace()
    }
}

/// What a node holds.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum NodeData {
    /// The root of the tree.
    Document,
    /// A parentless list of nodes that is inserted as its children.
    Fragment,
    /// An element.
    Element(Element),
    /// A run of text.
    Text(String),
    /// A comment, which is never rendered.
    Comment(String),
}

/// One node of the tree.
#[derive(Debug, Clone)]
pub struct Node {
    /// The parent, absent for the document root, fragments and detached nodes.
    pub parent: Option<NodeId>,
    /// Children in document order.
    pub children: Vec<NodeId>,
    /// The node's content.
    pub data: NodeData,
}

/// Why a change to the tree was refused.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MutationError {
    /// The node cannot go there: it would contain itself, or the parent takes no children.
    Hierarchy,
    /// The reference node is not a child of the parent.
    NotFound,
}

impl fmt::Display for MutationError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Hierarchy => "the node cannot be inserted there",
            Self::NotFound => "the reference node is not a child of the parent",
        })
    }
}

impl std::error::Error for MutationError {}

/// What has changed in a document since it was last asked.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Changes {
    /// Nodes whose style, and whose descendants' styles, may no longer hold.
    pub restyle: Vec<NodeId>,
    /// Elements whose `style` attribute changed. Their descendants' styles hold unless what
    /// they inherit from them changes.
    pub declared: Vec<NodeId>,
    /// Nodes put in or taken out, with what they hold.
    pub moved: Vec<NodeId>,
    /// Attributes other than `style` that changed: the element, the name and what it was.
    pub attributes: Vec<(NodeId, String, String)>,
    /// Elements whose list of children changed, which selectors may count.
    pub regrouped: Vec<NodeId>,
    /// Elements whose later siblings may match differently through `+` and `~`.
    pub followed: Vec<NodeId>,
    /// Whether boxes may have appeared, disappeared or changed size.
    pub layout: bool,
    /// Whether the set of stylesheets, or the text of one, changed.
    pub stylesheets: bool,
    /// Shadow roots whose stylesheets have to be read again.
    pub scopes: Vec<NodeId>,
    /// Whether anything selectors can see changed. Changing an element's `style` attribute
    /// changes only what it declares itself, unless a selector asks about that attribute.
    pub seen: bool,
}

impl Changes {
    /// Whether nothing changed.
    pub fn is_empty(&self) -> bool {
        // The other lists only ever grow together with these.
        self.restyle.is_empty()
            && self.declared.is_empty()
            && self.attributes.is_empty()
            && !self.layout
            && !self.stylesheets
            && self.scopes.is_empty()
    }
}

/// A way people use an element that selectors ask about.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum State {
    /// The pointer is over it.
    Hover,
    /// It is being pressed.
    Active,
    /// It has keyboard focus.
    Focus,
    /// It has keyboard focus, and that should be seen.
    FocusVisible,
    /// It or something in it has keyboard focus.
    FocusWithin,
}

/// How people are using a document.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct States {
    /// What the pointer is over, with everything around it.
    pub hover: Vec<NodeId>,
    /// What is being pressed, with everything around it.
    pub active: Vec<NodeId>,
    /// What has keyboard focus, with everything around it.
    pub focus: Vec<NodeId>,
    /// Whether focus should be seen.
    pub focus_visible: bool,
}

/// What people have done with a form control.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Entered {
    /// It has text, or none.
    Text(bool),
    /// It is checked, or not.
    Check(bool),
}

impl States {
    /// Whether a state holds for an element.
    pub fn holds(&self, state: State, node: NodeId) -> bool {
        let focused = self.focus.first() == Some(&node);
        match state {
            State::Hover => self.hover.contains(&node),
            State::Active => self.active.contains(&node),
            State::Focus => focused,
            State::FocusVisible => focused && self.focus_visible,
            State::FocusWithin => self.focus.contains(&node),
        }
    }
}

/// A parsed document.
#[derive(Debug, Clone)]
pub struct Document {
    nodes: Vec<Node>,
    quirky: bool,
    changes: Changes,
    /// The shadow root of each element that has one.
    shadows: HashMap<NodeId, NodeId>,
    /// The element each shadow root belongs to.
    hosts: HashMap<NodeId, NodeId>,
    /// Shadow roots that are kept from scripts outside them.
    closed: HashSet<NodeId>,
    /// Where the content of each `template` element is.
    templates: HashMap<NodeId, NodeId>,
    /// Stylesheets scripts gave to the document or to a shadow root.
    adopted: HashMap<NodeId, Vec<String>>,
    /// Elements whose custom definition has been applied.
    defined: HashSet<NodeId>,
    states: States,
    entered: HashMap<NodeId, Entered>,
    /// The text of stylesheets scripts changed the rules of.
    sheets: HashMap<NodeId, String>,
    /// The address of the page, and the stylesheets that others import.
    address: Option<String>,
    imports: crate::css::Imports,
    /// The boxes made before and after what is in elements, for `::before` and `::after`: an
    /// element of their own with their text in it, by the element and whether it is the one
    /// after. They have the element as their parent but are not among its children, so that
    /// nothing that walks the tree finds them.
    generated: HashMap<(NodeId, bool), NodeId>,
}

impl Default for Document {
    fn default() -> Self {
        Self::new()
    }
}

impl Document {
    /// Creates a document that holds only its root.
    pub fn new() -> Self {
        Self {
            nodes: vec![Node {
                parent: None,
                children: Vec::new(),
                data: NodeData::Document,
            }],
            quirky: false,
            changes: Changes::default(),
            shadows: HashMap::new(),
            hosts: HashMap::new(),
            closed: HashSet::new(),
            templates: HashMap::new(),
            adopted: HashMap::new(),
            defined: HashSet::new(),
            states: States::default(),
            entered: HashMap::new(),
            sheets: HashMap::new(),
            address: None,
            imports: crate::css::Imports::new(),
            generated: HashMap::new(),
        }
    }

    /// The document root.
    pub fn root(&self) -> NodeId {
        NodeId(0)
    }

    /// The element made before, or after, what is in an element, if it has one.
    pub fn generated(&self, owner: NodeId, after: bool) -> Option<NodeId> {
        self.generated.get(&(owner, after)).copied()
    }

    /// The elements that have boxes made before or after what is in them.
    pub fn generating(&self) -> Vec<(NodeId, bool)> {
        self.generated.keys().copied().collect()
    }

    /// Makes the box before or after what is in an element hold `text`, or takes it away.
    /// Returns the element made for it and the text in it.
    pub fn set_generated(
        &mut self,
        owner: NodeId,
        after: bool,
        text: Option<&str>,
    ) -> Option<(NodeId, NodeId)> {
        let Some(text) = text else {
            self.generated.remove(&(owner, after));
            return None;
        };
        if let Some(&made) = self.generated.get(&(owner, after)) {
            let inner = *self.nodes[made.0].children.first()?;
            if let NodeData::Text(own) = &mut self.nodes[inner.0].data
                && own != text
            {
                text.clone_into(own);
            }
            return Some((made, inner));
        }
        let (made, inner) = (NodeId(self.nodes.len()), NodeId(self.nodes.len() + 1));
        let name = if after { "::after" } else { "::before" };
        self.nodes.push(Node {
            parent: Some(owner),
            children: vec![inner],
            data: NodeData::Element(Element {
                name: name.to_owned(),
                attributes: Vec::new(),
            }),
        });
        self.nodes.push(Node {
            parent: Some(made),
            children: Vec::new(),
            data: NodeData::Text(text.to_owned()),
        });
        self.generated.insert((owner, after), made);
        Some((made, inner))
    }

    /// The node of the tree a node stands for: itself, or for a box made before or after what
    /// is in an element, that element.
    pub fn real(&self, id: NodeId) -> NodeId {
        let mut id = id;
        while let Some(parent) = self.node(id).parent {
            let made = self
                .element(id)
                .is_some_and(|element| element.name.starts_with("::"))
                || self
                    .element(parent)
                    .is_some_and(|element| element.name.starts_with("::"));
            if !made {
                break;
            }
            id = parent;
        }
        id
    }

    /// The number of nodes ever created, which is also one past the largest [`NodeId`].
    pub fn len(&self) -> usize {
        self.nodes.len()
    }

    /// Whether the document holds nothing but its root.
    pub fn is_empty(&self) -> bool {
        self.nodes[0].children.is_empty()
    }

    /// The node behind a handle.
    pub fn node(&self, id: NodeId) -> &Node {
        &self.nodes[id.0]
    }

    /// The element behind a handle, or `None` for any other kind of node.
    pub fn element(&self, id: NodeId) -> Option<&Element> {
        match &self.node(id).data {
            NodeData::Element(element) => Some(element),
            _ => None,
        }
    }

    /// The content of a text node.
    pub fn text(&self, id: NodeId) -> Option<&str> {
        match &self.node(id).data {
            NodeData::Text(text) => Some(text),
            _ => None,
        }
    }

    /// Every node in the tree in document order, the root included. Detached nodes are left out.
    pub fn ids(&self) -> impl Iterator<Item = NodeId> + use<> {
        self.subtree(self.root()).into_iter()
    }

    /// A node and all its descendants, in document order.
    pub fn subtree(&self, id: NodeId) -> Vec<NodeId> {
        let mut out = Vec::new();
        let mut stack = vec![id];
        while let Some(id) = stack.pop() {
            out.push(id);
            stack.extend(self.node(id).children.iter().rev());
        }
        out
    }

    /// The first element with the given tag name, in document order.
    pub fn find_element(&self, name: &str) -> Option<NodeId> {
        self.ids()
            .find(|&id| self.element(id).is_some_and(|element| element.name == name))
    }

    /// The concatenated text of a node and its descendants.
    pub fn text_content(&self, id: NodeId) -> String {
        self.subtree(id)
            .into_iter()
            .filter_map(|id| self.text(id))
            .collect()
    }

    /// Whether `node` is `ancestor` or lies inside it.
    pub fn contains(&self, ancestor: NodeId, node: NodeId) -> bool {
        let mut current = Some(node);
        while let Some(id) = current {
            if id == ancestor {
                return true;
            }
            current = self.node(id).parent;
        }
        false
    }

    /// Whether the node is part of the tree, as opposed to detached from it.
    /// What is in the shadow tree of such a node is part of it too.
    pub fn is_connected(&self, id: NodeId) -> bool {
        let mut top = self.top(id);
        while let Some(&host) = self.hosts.get(&top) {
            top = self.top(host);
        }
        top == self.root()
    }

    /// The outermost node of the tree a node is in: the document, a shadow root, or the
    /// top of something detached.
    pub fn top(&self, id: NodeId) -> NodeId {
        let mut top = id;
        while let Some(parent) = self.node(top).parent {
            top = parent;
        }
        top
    }

    /// Gives an element a shadow root. Returns `None` if it has one or cannot have one.
    pub fn attach_shadow(&mut self, host: NodeId, closed: bool) -> Option<NodeId> {
        const ALLOWED: &[&str] = &[
            "article",
            "aside",
            "blockquote",
            "body",
            "div",
            "footer",
            "h1",
            "h2",
            "h3",
            "h4",
            "h5",
            "h6",
            "header",
            "main",
            "nav",
            "p",
            "section",
            "span",
        ];
        let name = &self.element(host)?.name;
        if self.shadows.contains_key(&host)
            || !(name.contains('-') || ALLOWED.contains(&name.as_str()))
        {
            return None;
        }
        let root = self.create(NodeData::Fragment);
        self.shadows.insert(host, root);
        self.hosts.insert(root, host);
        if closed {
            self.closed.insert(root);
        }
        if self.is_connected(host) {
            self.changes.layout = true;
            self.note_restyle(host);
        }
        Some(root)
    }

    /// Whether any element has a shadow root.
    pub fn has_shadows(&self) -> bool {
        !self.hosts.is_empty()
    }

    /// The shadow root of an element.
    pub fn shadow(&self, host: NodeId) -> Option<NodeId> {
        self.shadows.get(&host).copied()
    }

    /// The element a shadow root belongs to.
    pub fn host(&self, root: NodeId) -> Option<NodeId> {
        self.hosts.get(&root).copied()
    }

    /// Whether a shadow root is kept from scripts outside it.
    pub fn is_closed(&self, root: NodeId) -> bool {
        self.closed.contains(&root)
    }

    /// Every shadow root in the tree.
    pub fn shadow_roots(&self) -> Vec<NodeId> {
        let mut roots: Vec<NodeId> = self
            .hosts
            .iter()
            .filter(|&(_, &host)| self.is_connected(host))
            .map(|(&root, _)| root)
            .collect();
        roots.sort_by_key(|root| root.0);
        roots
    }

    /// Whether a node would be shown in some slot, and which one, if its parent has a shadow root.
    pub fn assigned_slot(&self, id: NodeId) -> Option<NodeId> {
        let root = self.shadow(self.node(id).parent?)?;
        let name = match &self.node(id).data {
            NodeData::Element(element) => element.attribute("slot").unwrap_or_default(),
            NodeData::Text(_) => "",
            _ => return None,
        };
        self.subtree(root).into_iter().find(|&candidate| {
            self.element(candidate).is_some_and(|element| {
                element.name == "slot" && element.attribute("name").unwrap_or_default() == name
            })
        })
    }

    /// The nodes shown in a slot instead of its own content.
    pub fn assigned_nodes(&self, slot: NodeId) -> Vec<NodeId> {
        if self.hosts.is_empty() || self.element(slot).is_none_or(|e| e.name != "slot") {
            return Vec::new();
        }
        let Some(host) = self.host(self.top(slot)) else {
            return Vec::new();
        };
        self.node(host)
            .children
            .iter()
            .copied()
            .filter(|&child| self.assigned_slot(child) == Some(slot))
            .collect()
    }

    /// The children a node is drawn with: those of its shadow root, or those a slot was given.
    pub fn flat_children(&self, id: NodeId) -> Vec<NodeId> {
        if !self.hosts.is_empty() {
            if let Some(root) = self.shadow(id) {
                return self.node(root).children.clone();
            }
            let assigned = self.assigned_nodes(id);
            if !assigned.is_empty() {
                return assigned;
            }
        }
        self.node(id).children.clone()
    }

    /// The node a node takes its inherited style from.
    pub fn flat_parent(&self, id: NodeId) -> Option<NodeId> {
        let parent = self.node(id).parent?;
        if self.hosts.is_empty() {
            return Some(parent);
        }
        if let Some(host) = self.host(parent) {
            return Some(host);
        }
        Some(self.assigned_slot(id).unwrap_or(parent))
    }

    /// A node and everything that inherits from it, each after what it inherits from.
    pub fn flat_subtree(&self, id: NodeId) -> Vec<NodeId> {
        if self.hosts.is_empty() {
            return self.subtree(id);
        }
        let mut out = Vec::new();
        let mut stack = vec![id];
        while let Some(id) = stack.pop() {
            out.push(id);
            let own = &self.node(id).children;
            match self.shadow(id) {
                Some(root) => {
                    // Children in no slot are not drawn, but they have a style all the same.
                    let left = own
                        .iter()
                        .rev()
                        .filter(|&&child| self.assigned_slot(child).is_none());
                    stack.extend(left);
                    stack.extend(self.node(root).children.iter().rev());
                }
                None => {
                    stack.extend(own.iter().rev());
                    stack.extend(self.assigned_nodes(id).iter().rev());
                }
            }
        }
        out
    }

    /// The parent of a node, or the host of a shadow root.
    pub fn parent_or_host(&self, id: NodeId) -> Option<NodeId> {
        self.node(id).parent.or_else(|| self.host(id))
    }

    /// Every node in a subtree and in the shadow trees inside it.
    pub fn deep_subtree(&self, id: NodeId) -> Vec<NodeId> {
        if self.hosts.is_empty() {
            return self.subtree(id);
        }
        let mut out = Vec::new();
        let mut stack = vec![id];
        while let Some(id) = stack.pop() {
            out.push(id);
            stack.extend(self.node(id).children.iter().rev());
            stack.extend(self.shadow(id));
        }
        out
    }

    /// The fragment that holds the content of a `template` element.
    pub fn template_content(&mut self, template: NodeId) -> Option<NodeId> {
        if self.element(template)?.name != "template" {
            return None;
        }
        if let Some(&content) = self.templates.get(&template) {
            return Some(content);
        }
        let content = self.create(NodeData::Fragment);
        self.templates.insert(template, content);
        Some(content)
    }

    /// Moves what was parsed inside `template` elements out of the tree, where it belongs,
    /// and turns the ones that say so into shadow roots.
    pub(crate) fn settle_templates(&mut self, within: NodeId, shadow_roots: bool) {
        let templates: Vec<NodeId> = self
            .subtree(within)
            .into_iter()
            .filter(|&id| self.element(id).is_some_and(|e| e.name == "template"))
            .collect();
        // Inner templates first, so that each is settled before it is moved.
        for template in templates.into_iter().rev() {
            let mode = self
                .element(template)
                .and_then(|element| element.attribute("shadowrootmode"))
                .map(str::to_ascii_lowercase);
            let shadow = match (mode.as_deref(), self.node(template).parent) {
                (Some(mode @ ("open" | "closed")), Some(host)) if shadow_roots => {
                    self.attach_shadow(host, mode == "closed")
                }
                _ => None,
            };
            let Some(target) = shadow.or_else(|| self.template_content(template)) else {
                continue;
            };
            let children = std::mem::take(&mut self.nodes[template.0].children);
            for &child in &children {
                self.nodes[child.0].parent = Some(target);
            }
            self.nodes[target.0].children.extend(children);
            if shadow.is_some() {
                self.remove(template);
            }
        }
    }

    /// Whether the page was made for browsers of old, as it does not say what it is.
    pub fn is_quirky(&self) -> bool {
        self.quirky
    }

    /// Says whether the page was made for browsers of old.
    pub fn set_quirky(&mut self, quirky: bool) {
        self.quirky = quirky;
    }

    /// Replaces the stylesheets scripts gave to the document or to a shadow root.
    pub fn adopt_stylesheets(&mut self, root: NodeId, sheets: Vec<String>) {
        let unchanged = match self.adopted.get(&root) {
            Some(current) => *current == sheets,
            None => sheets.is_empty(),
        };
        if unchanged {
            return;
        }
        self.adopted.insert(root, sheets);
        if root == self.root() {
            self.changes.stylesheets = true;
        } else if self.is_connected(root) {
            self.changes.scopes.push(root);
        }
    }

    /// The stylesheets scripts gave to the document or to a shadow root.
    pub fn adopted_stylesheets(&self, root: NodeId) -> &[String] {
        self.adopted.get(&root).map_or(&[], Vec::as_slice)
    }

    /// Marks a custom element as defined.
    pub fn set_defined(&mut self, id: NodeId) {
        if self.defined.insert(id) && self.is_connected(id) {
            self.note_restyle(id);
        }
    }

    /// Whether an element is an ordinary one, or a custom one that has been defined.
    pub fn is_defined(&self, id: NodeId) -> bool {
        self.element(id)
            .is_some_and(|element| !element.name.contains('-') || self.defined.contains(&id))
    }

    /// The node that follows this one under the same parent.
    pub fn next_sibling(&self, id: NodeId) -> Option<NodeId> {
        let siblings = &self.node(self.node(id).parent?).children;
        let index = siblings.iter().position(|&sibling| sibling == id)?;
        siblings.get(index + 1).copied()
    }

    /// The node that precedes this one under the same parent.
    pub fn previous_sibling(&self, id: NodeId) -> Option<NodeId> {
        let siblings = &self.node(self.node(id).parent?).children;
        let index = siblings.iter().position(|&sibling| sibling == id)?;
        siblings.get(index.checked_sub(1)?).copied()
    }

    /// Creates a node that is not in the tree yet.
    pub fn create(&mut self, data: NodeData) -> NodeId {
        let id = NodeId(self.nodes.len());
        self.nodes.push(Node {
            parent: None,
            children: Vec::new(),
            data,
        });
        id
    }

    /// Creates an element that is not in the tree yet.
    pub fn create_element(&mut self, name: &str) -> NodeId {
        self.create(NodeData::Element(Element {
            name: name.to_ascii_lowercase(),
            attributes: Vec::new(),
        }))
    }

    /// Creates a text node that is not in the tree yet.
    pub fn create_text(&mut self, text: &str) -> NodeId {
        self.create(NodeData::Text(text.to_owned()))
    }

    /// Creates a node and adds it as the last child of `parent`.
    pub fn append(&mut self, parent: NodeId, data: NodeData) -> NodeId {
        let id = self.create(data);
        self.nodes[id.0].parent = Some(parent);
        self.nodes[parent.0].children.push(id);
        self.children_changed(parent, &[id]);
        id
    }

    /// Moves a node to the end of `parent`'s children.
    pub fn append_child(&mut self, parent: NodeId, child: NodeId) -> Result<(), MutationError> {
        self.insert_before(parent, child, None)
    }

    /// Moves a node to just before `reference` among `parent`'s children, or to the end without one.
    ///
    /// The node is first taken out of wherever it is. A fragment is emptied
    /// into the parent and stays detached itself.
    pub fn insert_before(
        &mut self,
        parent: NodeId,
        child: NodeId,
        reference: Option<NodeId>,
    ) -> Result<(), MutationError> {
        let takes_children = matches!(
            self.node(parent).data,
            NodeData::Document | NodeData::Fragment | NodeData::Element(_)
        );
        // A node cannot go into itself, nor into its own shadow tree or template content.
        let mut around = Some(parent);
        while let Some(id) = around {
            if id == child {
                return Err(MutationError::Hierarchy);
            }
            around = self.parent_or_host(id);
        }
        if !takes_children || child == self.root() || self.hosts.contains_key(&child) {
            return Err(MutationError::Hierarchy);
        }
        if reference.is_some_and(|reference| self.node(reference).parent != Some(parent)) {
            return Err(MutationError::NotFound);
        }
        // Inserting a node before itself leaves it where it is.
        let reference = match reference {
            Some(reference) if reference == child => self.next_sibling(child),
            other => other,
        };
        let moved = if self.node(child).data == NodeData::Fragment {
            let moved = std::mem::take(&mut self.nodes[child.0].children);
            for &node in &moved {
                self.nodes[node.0].parent = None;
            }
            moved
        } else {
            self.remove(child);
            vec![child]
        };
        let siblings = &self.nodes[parent.0].children;
        let at = match reference {
            Some(reference) => siblings
                .iter()
                .position(|&sibling| sibling == reference)
                .ok_or(MutationError::NotFound)?,
            None => siblings.len(),
        };
        for &node in &moved {
            self.nodes[node.0].parent = Some(parent);
        }
        self.nodes[parent.0]
            .children
            .splice(at..at, moved.iter().copied());
        self.children_changed(parent, &moved);
        Ok(())
    }

    /// Takes a node, with everything in it, out of the tree. The node can be inserted again later.
    pub fn remove(&mut self, id: NodeId) {
        if let Some(parent) = self.nodes[id.0].parent.take() {
            self.nodes[parent.0].children.retain(|&child| child != id);
            self.children_changed(parent, &[id]);
        }
    }

    /// Takes every child out of a node.
    pub fn remove_children(&mut self, id: NodeId) {
        let children = std::mem::take(&mut self.nodes[id.0].children);
        for child in &children {
            self.nodes[child.0].parent = None;
        }
        if !children.is_empty() {
            self.children_changed(id, &children);
        }
    }

    /// Replaces a node's children with one run of text, or sets the text of a text or comment node.
    pub fn set_text_content(&mut self, id: NodeId, text: &str) {
        match &mut self.nodes[id.0].data {
            NodeData::Text(existing) => {
                if existing == text {
                    return;
                }
                text.clone_into(existing);
                if let Some(parent) = self.node(id).parent {
                    self.text_changed(parent);
                }
            }
            NodeData::Comment(existing) => text.clone_into(existing),
            NodeData::Document => {}
            NodeData::Element(_) | NodeData::Fragment => {
                self.remove_children(id);
                if !text.is_empty() {
                    self.append(id, NodeData::Text(text.to_owned()));
                }
            }
        }
    }

    /// Sets an attribute of an element. Other nodes are left alone.
    pub fn set_attribute(&mut self, id: NodeId, name: &str, value: &str) {
        let NodeData::Element(element) = &mut self.nodes[id.0].data else {
            return;
        };
        let existing = element.attributes.iter_mut().find(|(key, _)| key == name);
        let before = match existing {
            Some((_, current)) if current == value => return,
            Some((_, current)) => Some(std::mem::replace(current, value.to_owned())),
            None => {
                element.attributes.push((name.to_owned(), value.to_owned()));
                None
            }
        };
        self.attribute_changed(id, name, before);
    }

    /// Removes an attribute of an element, if it has it.
    pub fn remove_attribute(&mut self, id: NodeId, name: &str) {
        let NodeData::Element(element) = &mut self.nodes[id.0].data else {
            return;
        };
        let at = element.attributes.iter().position(|(key, _)| key == name);
        if let Some(at) = at {
            let (_, before) = element.attributes.remove(at);
            self.attribute_changed(id, name, Some(before));
        }
    }

    /// Copies a node, with its descendants if `deep`. The copy is not in the tree.
    pub fn clone_node(&mut self, id: NodeId, deep: bool) -> NodeId {
        let copy = self.create(self.node(id).data.clone());
        if deep {
            let mut work = vec![(id, copy)];
            while let Some((from, to)) = work.pop() {
                if let Some(&content) = self.templates.get(&from) {
                    let content_copy = self.create(NodeData::Fragment);
                    self.templates.insert(to, content_copy);
                    work.push((content, content_copy));
                }
                for child in self.node(from).children.clone() {
                    let child_copy = self.create(self.node(child).data.clone());
                    self.nodes[child_copy.0].parent = Some(to);
                    self.nodes[to.0].children.push(child_copy);
                    work.push((child, child_copy));
                }
            }
        }
        copy
    }

    /// Copies a node and its descendants from another document. The copy is not in the tree.
    pub fn import(&mut self, other: &Document, id: NodeId) -> NodeId {
        let copy = self.create(other.node(id).data.clone());
        let mut work = vec![(id, copy)];
        while let Some((from, to)) = work.pop() {
            if let Some(&content) = other.templates.get(&from) {
                let content_copy = self.create(NodeData::Fragment);
                self.templates.insert(to, content_copy);
                work.push((content, content_copy));
            }
            for &child in &other.node(from).children {
                let child_copy = self.create(other.node(child).data.clone());
                self.nodes[child_copy.0].parent = Some(to);
                self.nodes[to.0].children.push(child_copy);
                work.push((child, child_copy));
            }
        }
        copy
    }

    /// Replaces a node's children with parsed markup.
    pub fn set_inner_html(&mut self, id: NodeId, markup: &str) {
        let id = self.template_content(id).unwrap_or(id);
        self.remove_children(id);
        let parsed = crate::html::parse_fragment(markup);
        let fragment = self.create(NodeData::Fragment);
        for part in ["head", "body"] {
            let Some(part) = parsed.find_element(part) else {
                continue;
            };
            for &child in &parsed.node(part).children {
                let copy = self.import(&parsed, child);
                self.nodes[copy.0].parent = Some(fragment);
                self.nodes[fragment.0].children.push(copy);
            }
        }
        // The fragment is new, so it cannot contain the node it goes into.
        let _ = self.insert_before(id, fragment, None);
    }

    /// The markup of a node's contents.
    pub fn inner_html(&self, id: NodeId) -> String {
        let id = self.templates.get(&id).copied().unwrap_or(id);
        self.serialize(self.node(id).children.iter().copied())
    }

    /// The markup of a node, itself included.
    pub fn outer_html(&self, id: NodeId) -> String {
        self.serialize([id].into_iter())
    }

    fn serialize(&self, nodes: impl DoubleEndedIterator<Item = NodeId>) -> String {
        enum Part {
            Node(NodeId),
            End(NodeId),
        }
        const VOID: &[&str] = &[
            "area", "base", "br", "col", "embed", "hr", "img", "input", "link", "meta", "source",
            "track", "wbr",
        ];
        let escape = |text: &str| {
            text.replace('&', "&amp;")
                .replace('\u{a0}', "&nbsp;")
                .replace('<', "&lt;")
                .replace('>', "&gt;")
        };
        let mut out = String::new();
        // What is left to write, last first: scripts can nest more deeply than the stack goes.
        let mut left: Vec<Part> = nodes.rev().map(Part::Node).collect();
        while let Some(part) = left.pop() {
            let id = match part {
                Part::Node(id) => id,
                Part::End(id) => {
                    let name = self.element(id).map_or("", |element| &element.name);
                    out.push_str(&format!("</{name}>"));
                    continue;
                }
            };
            let node = self.node(id);
            match &node.data {
                NodeData::Text(text) => {
                    let raw = node
                        .parent
                        .and_then(|parent| self.element(parent))
                        .is_some_and(|parent| matches!(parent.name.as_str(), "script" | "style"));
                    out.push_str(&if raw { text.clone() } else { escape(text) });
                    continue;
                }
                NodeData::Comment(text) => {
                    out.push_str(&format!("<!--{text}-->"));
                    continue;
                }
                NodeData::Element(element) => {
                    out.push('<');
                    out.push_str(&element.name);
                    for (name, value) in &element.attributes {
                        let value = value
                            .replace('&', "&amp;")
                            .replace('\u{a0}', "&nbsp;")
                            .replace('"', "&quot;");
                        out.push_str(&format!(" {name}=\"{value}\""));
                    }
                    out.push('>');
                    if VOID.contains(&element.name.as_str()) {
                        continue;
                    }
                    left.push(Part::End(id));
                }
                NodeData::Document | NodeData::Fragment => {}
            }
            let inside = self.templates.get(&id).copied().unwrap_or(id);
            let children = self.node(inside).children.iter().rev();
            left.extend(children.copied().map(Part::Node));
        }
        out
    }

    /// Whether anything changed since [`Document::take_changes`] was last called.
    pub fn has_changes(&self) -> bool {
        !self.changes.is_empty()
    }

    /// Takes the record of everything that changed since the last call.
    pub fn take_changes(&mut self) -> Changes {
        let mut changes = std::mem::take(&mut self.changes);
        for list in [
            &mut changes.restyle,
            &mut changes.declared,
            &mut changes.moved,
            &mut changes.regrouped,
            &mut changes.followed,
            &mut changes.scopes,
        ] {
            list.sort_by_key(|id| id.0);
            list.dedup();
        }
        changes
    }

    /// Notes that the stylesheets of the tree a node is in have to be read again.
    fn stylesheets_changed(&mut self, id: NodeId) {
        let top = self.top(id);
        if self.hosts.contains_key(&top) {
            self.changes.scopes.push(top);
        } else {
            self.changes.stylesheets = true;
        }
    }

    /// Notes that what is shown in the slots of the shadow tree a node is in may be different.
    fn slots_changed(&mut self, id: NodeId) {
        if let Some(host) = self.host(self.top(id)) {
            self.changes.layout = true;
            self.note_restyle(host);
        }
    }

    fn is_stylesheet(&self, id: NodeId) -> bool {
        self.element(id)
            .is_some_and(|element| matches!(element.name.as_str(), "style" | "link"))
    }

    fn children_changed(&mut self, parent: NodeId, moved: &[NodeId]) {
        self.sheets.remove(&parent);
        if !self.is_connected(parent) {
            return;
        }
        self.changes.layout = true;
        // What `:has()` makes of nodes coming and going is worked out from the nodes.
        for &id in moved {
            if self.changes.restyle.last() != Some(&id) {
                self.changes.restyle.push(id);
            }
            self.changes.moved.push(id);
        }
        if self.changes.regrouped.last() != Some(&parent) {
            self.changes.regrouped.push(parent);
        }
        let brings = |doc: &Self, test: &dyn Fn(NodeId) -> bool| {
            moved
                .iter()
                .any(|&id| doc.subtree(id).into_iter().any(test))
        };
        if brings(self, &|id| self.is_stylesheet(id)) || self.is_stylesheet(parent) {
            self.stylesheets_changed(parent);
        }
        if !self.hosts.is_empty() {
            let brought: Vec<NodeId> = moved
                .iter()
                .flat_map(|&id| self.deep_subtree(id))
                .filter_map(|id| self.shadow(id))
                .collect();
            self.changes.scopes.extend(brought);
            if brings(self, &|id| {
                self.element(id).is_some_and(|e| e.name == "slot")
            }) {
                self.slots_changed(parent);
            }
        }
    }

    fn text_changed(&mut self, parent: NodeId) {
        if self.is_connected(parent) {
            self.changes.layout = true;
            if self.is_stylesheet(parent) {
                self.stylesheets_changed(parent);
            }
        }
    }

    fn attribute_changed(&mut self, id: NodeId, name: &str, before: Option<String>) {
        if !self.is_connected(id) {
            return;
        }
        if self.is_stylesheet(id) {
            self.stylesheets_changed(id);
        }
        if !self.hosts.is_empty() {
            if name == "name" && self.element(id).is_some_and(|e| e.name == "slot") {
                self.slots_changed(id);
            }
            if name == "slot"
                && let Some(parent) = self.node(id).parent
                && self.shadows.contains_key(&parent)
            {
                self.changes.layout = true;
                self.note_restyle(parent);
            }
        }
        // Whether selectors see the change is worked out by those that know them, from what
        // the attribute was.
        // Whether any other attribute reaches past its element depends on the selectors.
        if name == "style" {
            self.note_declared(id);
        } else {
            self.changes
                .attributes
                .push((id, name.to_owned(), before.unwrap_or_default()));
        }
        // These shape boxes without going through a style.
        const SIZING: &[&str] = &[
            "value",
            "placeholder",
            "rows",
            "cols",
            "size",
            "type",
            "src",
            "open",
            "viewbox",
            "width",
            "height",
            "colspan",
            "rowspan",
            "start",
        ];
        self.changes.layout |= SIZING.contains(&name);
    }

    /// The text of a stylesheet a script changed the rules of.
    pub fn changed_sheet(&self, id: NodeId) -> Option<&str> {
        self.sheets.get(&id).map(String::as_str)
    }

    /// Replaces the text of a stylesheet, until what is in its element changes.
    pub fn change_sheet(&mut self, id: NodeId, text: String) {
        self.sheets.insert(id, text);
        self.stylesheets_changed(id);
    }

    /// Adds a rule to the end of a stylesheet, whose text is `own` unless it was changed before.
    pub fn append_to_sheet(&mut self, id: NodeId, own: &str, rule: &str) {
        let sheet = self.sheets.entry(id).or_insert_with(|| own.to_owned());
        sheet.push('\n');
        sheet.push_str(rule);
        self.stylesheets_changed(id);
    }

    /// Sets the address of the page.
    pub fn set_address(&mut self, address: Option<String>) {
        self.address = address;
    }

    /// The address of the page.
    pub fn address(&self) -> Option<&str> {
        self.address.as_deref()
    }

    /// Adds a stylesheet that others import.
    pub fn add_import(&mut self, address: &str, css: String) {
        self.imports.insert(address.to_owned(), css);
        self.changes.stylesheets = true;
    }

    /// The stylesheets that others import, by address.
    pub fn imports(&self) -> &crate::css::Imports {
        &self.imports
    }

    /// How people are using the document.
    pub fn states(&self) -> &States {
        &self.states
    }

    /// Changes how people are using the document. `matters` says whether a selector asks about
    /// a state of an element.
    pub fn set_states(&mut self, states: States, matters: impl Fn(&Self, State, NodeId) -> bool) {
        let before = std::mem::replace(&mut self.states, states);
        let all = [
            State::Hover,
            State::Active,
            State::Focus,
            State::FocusVisible,
            State::FocusWithin,
        ];
        let mut changed = Vec::new();
        for state in all {
            let list = |states: &States| match state {
                State::Hover => states.hover.clone(),
                State::Active => states.active.clone(),
                _ => states.focus.clone(),
            };
            for id in list(&before).into_iter().chain(list(&self.states)) {
                if before.holds(state, id) != self.states.holds(state, id)
                    && !changed.contains(&id)
                    && self.is_connected(id)
                    && matters(self, state, id)
                {
                    changed.push(id);
                }
            }
        }
        for id in changed {
            self.note_restyle(id);
            self.changes.followed.push(id);
        }
    }

    /// What people have entered in a form control, where that is not what it came with.
    pub fn entered(&self, id: NodeId) -> Option<Entered> {
        self.entered.get(&id).copied()
    }

    /// Notes what has been entered in a form control.
    pub fn enter(&mut self, id: NodeId, entered: Entered) {
        if self.entered.insert(id, entered) != Some(entered) && self.is_connected(id) {
            self.note_restyle(id);
            self.changes.followed.push(id);
        }
    }

    fn note_restyle(&mut self, id: NodeId) {
        self.changes.seen = true;
        if self.changes.restyle.last() != Some(&id) {
            self.changes.restyle.push(id);
        }
    }

    /// Notes that what an element declares in its own `style` attribute changed.
    fn note_declared(&mut self, id: NodeId) {
        if self.changes.declared.last() != Some(&id) {
            self.changes.declared.push(id);
        }
    }

    /// Adds attributes to an element without overriding the ones it has.
    pub(crate) fn merge_attributes(&mut self, id: NodeId, attributes: Vec<(String, String)>) {
        for (name, value) in attributes {
            if self
                .element(id)
                .is_some_and(|element| element.attribute(&name).is_none())
            {
                self.set_attribute(id, &name, &value);
            }
        }
    }

    /// Adds to the end of a text node. Used while parsing, when nothing is laid out yet.
    pub(crate) fn extend_text(&mut self, id: NodeId, more: &str) -> bool {
        match &mut self.nodes[id.0].data {
            NodeData::Text(text) => {
                text.push_str(more);
                true
            }
            _ => false,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tree() -> (Document, [NodeId; 4]) {
        let mut doc = Document::new();
        let a = doc.create_element("a");
        let (b, c) = (doc.create_element("b"), doc.create_element("c"));
        let text = doc.create_text("t");
        assert_eq!(doc.append_child(doc.root(), a), Ok(()));
        assert_eq!(doc.append_child(a, b), Ok(()));
        assert_eq!(doc.append_child(a, c), Ok(()));
        assert_eq!(doc.append_child(b, text), Ok(()));
        (doc, [a, b, c, text])
    }

    #[test]
    fn nodes_move_and_keep_their_ids() {
        let (mut doc, [a, b, c, text]) = tree();
        assert_eq!(doc.insert_before(a, c, Some(b)), Ok(()));
        assert_eq!(doc.node(a).children, [c, b]);
        assert_eq!(doc.subtree(a), [a, c, b, text]);
        assert_eq!(
            (doc.next_sibling(c), doc.previous_sibling(b)),
            (Some(b), Some(c))
        );
        // Before itself, a node stays put.
        assert_eq!(doc.insert_before(a, c, Some(c)), Ok(()));
        assert_eq!(doc.node(a).children, [c, b]);
        doc.remove(b);
        assert!(!doc.is_connected(text) && doc.contains(b, text));
        assert_eq!(doc.ids().count(), 3);
        assert_eq!(doc.append_child(c, b), Ok(()));
        assert_eq!(doc.text_content(a), "t");
    }

    #[test]
    fn impossible_moves_are_refused() {
        let (mut doc, [a, b, c, text]) = tree();
        assert_eq!(doc.append_child(b, a), Err(MutationError::Hierarchy));
        assert_eq!(doc.append_child(b, b), Err(MutationError::Hierarchy));
        assert_eq!(doc.append_child(text, c), Err(MutationError::Hierarchy));
        assert_eq!(
            doc.insert_before(a, c, Some(text)),
            Err(MutationError::NotFound)
        );
        assert_eq!(doc.node(a).children, [b, c]);
    }

    #[test]
    fn fragments_empty_into_their_parent() {
        let (mut doc, [a, b, c, _]) = tree();
        let fragment = doc.create(NodeData::Fragment);
        let (x, y) = (doc.create_element("x"), doc.create_text("y"));
        assert_eq!(doc.append_child(fragment, x), Ok(()));
        assert_eq!(doc.append_child(fragment, y), Ok(()));
        assert_eq!(doc.insert_before(a, fragment, Some(c)), Ok(()));
        assert_eq!(doc.node(a).children, [b, x, y, c]);
        assert!(doc.node(fragment).children.is_empty());
    }

    #[test]
    fn markup_and_copies_can_be_inserted() {
        let (mut doc, [a, b, ..]) = tree();
        doc.set_inner_html(b, "<i>one</i> two<!--m-->");
        assert_eq!(doc.text_content(b), "one two");
        assert_eq!(doc.node(b).children.len(), 3);
        let copy = doc.clone_node(b, true);
        assert_eq!(doc.node(copy).parent, None);
        assert_eq!(doc.text_content(copy), "one two");
        doc.set_text_content(a, "flat");
        assert_eq!(doc.text_content(a), "flat");
        assert!(!doc.is_connected(b));
    }

    #[test]
    fn changes_are_recorded_only_for_connected_nodes() {
        let (mut doc, [a, b, c, text]) = tree();
        doc.take_changes();
        assert!(doc.take_changes().is_empty());
        let loose = doc.create_element("p");
        doc.set_attribute(loose, "class", "x");
        doc.set_text_content(loose, "hi");
        assert!(doc.take_changes().is_empty());

        doc.set_attribute(b, "class", "x");
        let changes = doc.take_changes();
        // Who a class change reaches is worked out from what it was.
        assert_eq!((changes.restyle, changes.layout), (vec![], false));
        assert_eq!(changes.attributes, [(b, "class".to_owned(), String::new())]);
        assert!(changes.followed.is_empty());
        doc.set_attribute(b, "class", "x");
        assert!(doc.take_changes().is_empty());

        doc.set_text_content(text, "other");
        let changes = doc.take_changes();
        assert!(changes.layout && changes.restyle.is_empty());

        doc.remove(b);
        let changes = doc.take_changes();
        assert_eq!((changes.regrouped, changes.layout), (vec![a], true));
        let _ = c;
    }
}
