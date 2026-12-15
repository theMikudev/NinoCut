//! Arena-backed DOM with deterministic paths and stable scene ids.
//!
//! The tree mirrors the HTML parser result in source order. Nodes live in a
//! `Vec`, so a [`NodeId`] is a plain arena index and no reference counting or
//! interior mutability leaks into the public API.

use std::fmt;

use serde::{Deserialize, Serialize};

use crate::diagnostics::{Diagnostic, DiagnosticCode, Diagnostics, Severity};

/// Index of a node in [`Dom::nodes`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(transparent)]
pub struct NodeId(usize);

impl NodeId {
    pub(crate) const fn new(index: usize) -> Self {
        Self(index)
    }

    /// Arena index of this node.
    #[must_use]
    pub const fn index(self) -> usize {
        self.0
    }
}

impl fmt::Display for NodeId {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(formatter, "#{}", self.0)
    }
}

/// Deterministic, human-readable position inside the document.
///
/// Segments use the node name and its zero-based index among siblings of the
/// same category, e.g. `#document/html[0]/body[0]/div[2]`.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(transparent)]
pub struct DomPath(String);

impl DomPath {
    pub(crate) fn new(path: impl Into<String>) -> Self {
        Self(path.into())
    }

    /// The path as a string.
    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl fmt::Display for DomPath {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(&self.0)
    }
}

/// Stable identifier for an element in the scene graph.
///
/// Explicit `data-ninocut-id` or `id` attributes become `html:<sanitized-id>`.
/// Elements without an explicit id receive `html:dom:<element-index-path>`.
/// See the crate documentation for the sanitization rules.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(transparent)]
pub struct SceneId(String);

impl SceneId {
    pub(crate) fn new(value: impl Into<String>) -> Self {
        Self(value.into())
    }

    /// The identifier as a string.
    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl fmt::Display for SceneId {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(&self.0)
    }
}

/// One HTML attribute.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Attribute {
    /// Lowercased local name for HTML elements.
    pub name: String,
    /// Decoded attribute value.
    pub value: String,
}

/// Kind of a DOM node.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum NodeKind {
    /// The document root.
    Document,
    /// A `DOCTYPE` declaration.
    Doctype {
        /// Doctype name.
        name: String,
    },
    /// An element.
    Element {
        /// Lowercased local name, e.g. `div`.
        local_name: String,
        /// Namespace URI; `http://www.w3.org/1999/xhtml` for HTML.
        namespace: String,
        /// Attributes in source order.
        attributes: Vec<Attribute>,
    },
    /// A text node with entities already decoded.
    Text {
        /// Text contents.
        contents: String,
    },
    /// A comment.
    Comment {
        /// Comment contents without the delimiters.
        contents: String,
    },
    /// A processing instruction.
    ProcessingInstruction {
        /// Instruction target.
        target: String,
        /// Instruction data.
        data: String,
    },
}

/// One DOM node.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DomNode {
    /// Parent node; `None` only for the document root.
    pub parent: Option<NodeId>,
    /// Child nodes in source order.
    pub children: Vec<NodeId>,
    /// Node payload.
    pub kind: NodeKind,
    /// Deterministic path from the document root.
    pub path: DomPath,
    /// Stable scene id; present for every element, absent for non-elements.
    pub scene_id: Option<SceneId>,
    /// Zero-based position in the preorder traversal.
    pub source_order: usize,
}

impl DomNode {
    /// Local element name, when this node is an element.
    #[must_use]
    pub fn local_name(&self) -> Option<&str> {
        match &self.kind {
            NodeKind::Element { local_name, .. } => Some(local_name),
            _ => None,
        }
    }

    /// Whether this node is an element.
    #[must_use]
    pub fn is_element(&self) -> bool {
        matches!(self.kind, NodeKind::Element { .. })
    }

    /// Whether this node is a text node.
    #[must_use]
    pub fn is_text(&self) -> bool {
        matches!(self.kind, NodeKind::Text { .. })
    }

    /// Attributes in source order, when this node is an element.
    #[must_use]
    pub fn attributes(&self) -> &[Attribute] {
        match &self.kind {
            NodeKind::Element { attributes, .. } => attributes,
            _ => &[],
        }
    }

    /// Attribute value by lowercased name.
    #[must_use]
    pub fn attribute(&self, name: &str) -> Option<&str> {
        self.attributes()
            .iter()
            .find(|attribute| attribute.name == name)
            .map(|attribute| attribute.value.as_str())
    }

    /// Text contents, when this node is a text node.
    #[must_use]
    pub fn text(&self) -> Option<&str> {
        match &self.kind {
            NodeKind::Text { contents } => Some(contents),
            _ => None,
        }
    }
}

/// An arena-backed document.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Dom {
    nodes: Vec<DomNode>,
    root: NodeId,
}

impl Dom {
    pub(crate) fn new(nodes: Vec<DomNode>, root: NodeId) -> Self {
        Self { nodes, root }
    }

    /// All nodes in preorder.
    #[must_use]
    pub fn nodes(&self) -> &[DomNode] {
        &self.nodes
    }

    /// The document root.
    #[must_use]
    pub const fn root(&self) -> NodeId {
        self.root
    }

    /// Node by id.
    #[must_use]
    pub fn node(&self, id: NodeId) -> Option<&DomNode> {
        self.nodes.get(id.index())
    }

    /// Number of nodes.
    #[must_use]
    pub fn len(&self) -> usize {
        self.nodes.len()
    }

    /// Whether the document has no nodes.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.nodes.is_empty()
    }

    /// Children of a node.
    #[must_use]
    pub fn children(&self, id: NodeId) -> &[NodeId] {
        self.node(id).map_or(&[], |node| node.children.as_slice())
    }

    /// Parent of a node.
    #[must_use]
    pub fn parent(&self, id: NodeId) -> Option<NodeId> {
        self.node(id).and_then(|node| node.parent)
    }

    /// Ancestors from parent to document root.
    pub fn ancestors(&self, id: NodeId) -> impl Iterator<Item = NodeId> + '_ {
        let mut current = self.parent(id);
        std::iter::from_fn(move || {
            let node = current?;
            current = self.parent(node);
            Some(node)
        })
    }

    /// Stable scene id for a node, when it is an element.
    #[must_use]
    pub fn scene_id(&self, id: NodeId) -> Option<&SceneId> {
        self.node(id).and_then(|node| node.scene_id.as_ref())
    }

    /// DOM path for a node.
    #[must_use]
    pub fn path(&self, id: NodeId) -> Option<&DomPath> {
        self.node(id).map(|node| &node.path)
    }

    /// First element child of a node.
    #[must_use]
    pub fn first_child_element(&self, id: NodeId) -> Option<NodeId> {
        self.children(id)
            .iter()
            .copied()
            .find(|child| self.is_element(*child))
    }

    /// Whether a node is an element.
    #[must_use]
    pub fn is_element(&self, id: NodeId) -> bool {
        self.node(id).is_some_and(DomNode::is_element)
    }

    /// All elements in preorder.
    pub fn elements(&self) -> impl Iterator<Item = NodeId> + '_ {
        self.nodes
            .iter()
            .enumerate()
            .filter(|(_, node)| node.is_element())
            .map(|(index, _)| NodeId::new(index))
    }

    /// Element with the given scene id.
    #[must_use]
    pub fn element_by_scene_id(&self, scene_id: &str) -> Option<NodeId> {
        self.elements()
            .find(|id| self.scene_id(*id).is_some_and(|id| id.as_str() == scene_id))
    }

    /// Elements selected by a forced interaction-state key, in document order.
    ///
    /// A key matches an element when it equals the element's `id` attribute
    /// (the same comparison `#id` selectors use) or its stable `html:` scene
    /// id. Duplicate `id` attributes therefore select every matching element.
    #[must_use]
    pub fn elements_by_state_key(&self, key: &str) -> Vec<NodeId> {
        self.elements()
            .filter(|id| {
                self.node(*id)
                    .and_then(|node| node.attribute("id"))
                    .is_some_and(|value| value == key)
                    || self
                        .scene_id(*id)
                        .is_some_and(|scene_id| scene_id.as_str() == key)
            })
            .collect()
    }

    /// Concatenated text of a subtree, in source order, without added spacing.
    #[must_use]
    pub fn text_content(&self, id: NodeId) -> String {
        let mut out = String::new();
        let mut stack = vec![id];
        while let Some(current) = stack.pop() {
            let Some(node) = self.node(current) else {
                continue;
            };
            if let NodeKind::Text { contents } = &node.kind {
                out.push_str(contents);
                continue;
            }
            for child in node.children.iter().rev() {
                stack.push(*child);
            }
        }
        out
    }

    /// Previous element sibling, ignoring text and comment nodes.
    #[must_use]
    pub fn previous_element_sibling(&self, id: NodeId) -> Option<NodeId> {
        let parent = self.parent(id)?;
        let siblings = self.children(parent);
        let mut previous = None;
        for sibling in siblings {
            if *sibling == id {
                return previous;
            }
            if self.is_element(*sibling) {
                previous = Some(*sibling);
            }
        }
        None
    }

    /// Next element sibling, ignoring text and comment nodes.
    #[must_use]
    pub fn next_element_sibling(&self, id: NodeId) -> Option<NodeId> {
        let mut seen = false;
        let parent = self.parent(id)?;
        for sibling in self.children(parent) {
            if seen && self.is_element(*sibling) {
                return Some(*sibling);
            }
            if *sibling == id {
                seen = true;
            }
        }
        None
    }

    /// Zero-based element index among the element siblings of this node.
    #[must_use]
    pub fn element_index(&self, id: NodeId) -> Option<usize> {
        let parent = self.parent(id)?;
        let mut index = 0;
        for sibling in self.children(parent) {
            if *sibling == id {
                return Some(index);
            }
            if self.is_element(*sibling) {
                index += 1;
            }
        }
        None
    }

}

/// Sanitize an explicit HTML id into the scene-id character set.
///
/// Rules:
/// - ASCII letters, digits, `.`, `_`, `:`, and `-` are kept.
/// - Every other character becomes `-`.
/// - Consecutive `-` and `.` characters are collapsed.
/// - Leading and trailing separators are trimmed.
/// - The result is limited to 96 characters.
///
/// The caller adds the `html:` prefix and falls back to a DOM path when the
/// sanitized value is empty.
pub(crate) fn sanitize_explicit_id(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len().min(96));
    let mut written = 0usize;
    for character in raw.chars() {
        let mapped = if character.is_ascii_alphanumeric()
            || matches!(character, '.' | '_' | ':' | '-')
        {
            character
        } else {
            '-'
        };
        if (mapped == '-' || mapped == '.') && out.ends_with(mapped) {
            continue;
        }
        out.push(mapped);
        written += 1;
        if written >= 96 {
            break;
        }
    }
    out.trim_matches(|character| matches!(character, '-' | '.' | '_' | ':')).to_owned()
}

/// Element-index path used as scene-id fallback, e.g. `0.1.2`.
pub(crate) fn element_index_path(dom: &Dom, node: NodeId) -> String {
    let mut chain = Vec::new();
    let mut current = Some(node);
    while let Some(id) = current {
        if dom.is_element(id) {
            if let Some(index) = dom.element_index(id) {
                chain.push(index);
            }
        }
        current = dom.parent(id);
    }
    chain.reverse();
    chain
        .iter()
        .map(usize::to_string)
        .collect::<Vec<_>>()
        .join(".")
}

/// Assign scene ids to every element in document order.
pub(crate) fn assign_scene_ids(dom: &mut Dom, diagnostics: &mut Diagnostics) {
    let mut used: std::collections::BTreeSet<String> = std::collections::BTreeSet::new();
    let mut next_suffix: std::collections::BTreeMap<String, u32> =
        std::collections::BTreeMap::new();
    let mut updates = Vec::new();
    let elements: Vec<(NodeId, Option<String>, String, usize)> = dom
        .elements()
        .filter(|id| dom.node(*id).is_some_and(|node| node.scene_id.is_none()))
        .filter_map(|id| {
            let node = dom.node(id)?;
            let explicit = node
                .attribute("data-ninocut-id")
                .or_else(|| node.attribute("id"))
                .filter(|value| !value.trim().is_empty())
                .map(str::to_owned);
            Some((
                id,
                explicit,
                node.path.as_str().to_owned(),
                node.source_order,
            ))
        })
        .collect();

    for (id, explicit, path, source_order) in elements {
        let mut candidate = match explicit {
            Some(raw) => {
                let sanitized = sanitize_explicit_id(&raw);
                if sanitized.is_empty() {
                    format!("html:dom:{}", element_index_path(dom, id))
                } else {
                    if sanitized != raw {
                        diagnostics.push(
                            Diagnostic::new(
                                Severity::Info,
                                DiagnosticCode::SanitizedId,
                                format!(
                                    "id \"{raw}\" was sanitized to \"{sanitized}\" for the scene id"
                                ),
                            )
                            .with_element(path.clone()),
                        );
                    }
                    format!("html:{sanitized}")
                }
            }
            None => {
                let index_path = element_index_path(dom, id);
                let candidate = format!("html:dom:{index_path}");
                if candidate.len() <= 128 {
                    candidate
                } else {
                    format!("html:dom:{source_order}")
                }
            }
        };
        if candidate.len() > 128 {
            candidate.truncate(120);
        }
        if used.contains(&candidate) {
            let base = candidate.clone();
            let mut suffix = next_suffix.get(&base).copied().unwrap_or(2);
            loop {
                let mut with_suffix = format!("{base}-{suffix}");
                if with_suffix.len() > 128 {
                    let keep = 128usize.saturating_sub(1 + suffix.to_string().len());
                    let truncated: String = base.chars().take(keep).collect();
                    with_suffix = format!("{truncated}-{suffix}");
                }
                if !used.contains(&with_suffix) {
                    next_suffix.insert(base.clone(), suffix.saturating_add(1));
                    diagnostics.push(
                        Diagnostic::new(
                            Severity::Warning,
                            DiagnosticCode::DuplicateId,
                            format!(
                                "duplicate scene id \"{base}\"; using \"{with_suffix}\" instead"
                            ),
                        )
                        .with_element(path.clone()),
                    );
                    candidate = with_suffix;
                    break;
                }
                suffix = suffix.saturating_add(1);
            }
        }
        used.insert(candidate.clone());
        updates.push((id, SceneId::new(candidate)));
    }
    for (id, scene_id) in updates {
        if let Some(node) = dom.nodes.get_mut(id.index()) {
            node.scene_id = Some(scene_id);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::sanitize_explicit_id;

    #[test]
    fn sanitizes_to_allowed_character_set() {
        assert_eq!(sanitize_explicit_id("hero title"), "hero-title");
        assert_eq!(sanitize_explicit_id("a/b\\c"), "a-b-c");
        assert_eq!(sanitize_explicit_id("--already--"), "already");
        assert_eq!(sanitize_explicit_id("cart.one"), "cart.one");
        assert_eq!(sanitize_explicit_id("   "), "");
        assert_eq!(sanitize_explicit_id("a..b"), "a.b");
    }

    #[test]
    fn truncates_long_ids() {
        let raw = "a".repeat(200);
        assert_eq!(sanitize_explicit_id(&raw).chars().count(), 96);
    }
}
