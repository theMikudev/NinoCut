//! Host abstraction for the minimal document/scene surface exposed to scripts.
//!
//! The runtime owns a snapshot of the host document and keeps a JavaScript-side
//! mirror so that synchronous script reads stay deterministic. Mutations are
//! collected as ordered operations and applied to the host after the script or
//! callback finishes. The host remains the source of truth for rendering.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt;

use serde::{Deserialize, Serialize};

use crate::error::{HostError, HostErrorCode};

/// Maximum accepted node identifier length in bytes.
pub const MAX_NODE_ID_BYTES: usize = 256;

/// Stable element identifier shared by the host and the JavaScript mirror.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(transparent)]
pub struct NodeId(String);

impl NodeId {
    /// Validate and construct an element identifier.
    pub fn new(value: impl Into<String>) -> Result<Self, HostError> {
        let value = value.into();
        if value.is_empty() {
            return Err(HostError::new(
                HostErrorCode::InvalidValue,
                "element id must not be empty",
            ));
        }
        if value.len() > MAX_NODE_ID_BYTES {
            return Err(HostError::new(
                HostErrorCode::InvalidValue,
                format!("element id is longer than {MAX_NODE_ID_BYTES} bytes"),
            ));
        }
        if value.chars().any(char::is_control) {
            return Err(HostError::new(
                HostErrorCode::InvalidValue,
                "element id must not contain control characters",
            ));
        }
        Ok(Self(value))
    }

    /// Borrow the identifier as a string slice.
    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }

    /// Consume the identifier and return its string.
    #[must_use]
    pub fn into_string(self) -> String {
        self.0
    }
}

impl fmt::Display for NodeId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl AsRef<str> for NodeId {
    fn as_ref(&self) -> &str {
        self.as_str()
    }
}

/// One element in a host snapshot, in document order.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HostNode {
    /// Stable element identifier.
    pub id: NodeId,
    /// Lower-case tag name, for example `div`.
    pub tag: String,
    /// Initial `textContent`.
    pub text: String,
    /// Initial attributes keyed by lower-case name.
    pub attributes: BTreeMap<String, String>,
    /// Initial inline styles keyed by lower-case property name.
    pub styles: BTreeMap<String, String>,
    /// Initial class tokens in author order.
    pub classes: Vec<String>,
    /// Parent element, if any.
    pub parent: Option<NodeId>,
}

impl HostNode {
    /// Create an element with an empty body and no parent.
    pub fn new(id: impl Into<String>, tag: impl Into<String>) -> Result<Self, HostError> {
        Ok(Self {
            id: NodeId::new(id)?,
            tag: tag.into(),
            text: String::new(),
            attributes: BTreeMap::new(),
            styles: BTreeMap::new(),
            classes: Vec::new(),
            parent: None,
        })
    }

    /// Set the initial text.
    #[must_use]
    pub fn with_text(mut self, text: impl Into<String>) -> Self {
        self.text = text.into();
        self
    }

    /// Set an initial attribute.
    #[must_use]
    pub fn with_attribute(mut self, name: impl Into<String>, value: impl Into<String>) -> Self {
        self.attributes.insert(name.into(), value.into());
        self
    }

    /// Set an initial inline style.
    #[must_use]
    pub fn with_style(mut self, property: impl Into<String>, value: impl Into<String>) -> Self {
        self.styles.insert(property.into(), value.into());
        self
    }

    /// Add an initial class token.
    #[must_use]
    pub fn with_class(mut self, class: impl Into<String>) -> Self {
        self.classes.push(class.into());
        self
    }

    /// Set the parent element.
    #[must_use]
    pub fn with_parent(mut self, parent: NodeId) -> Self {
        self.parent = Some(parent);
        self
    }
}

/// Snapshot of the host document used to seed the JavaScript mirror.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct HostSnapshot {
    /// Elements in document order.
    pub nodes: Vec<HostNode>,
}

impl HostSnapshot {
    /// Construct a snapshot from elements in document order.
    #[must_use]
    pub fn new(nodes: Vec<HostNode>) -> Self {
        Self { nodes }
    }

    /// Structural validation that does not depend on runtime limits.
    pub fn validate_structure(&self) -> Result<(), HostError> {
        let mut seen = BTreeSet::new();
        for node in &self.nodes {
            let identifier = node.id.as_str();
            if identifier.is_empty()
                || identifier.len() > MAX_NODE_ID_BYTES
                || identifier.chars().any(char::is_control)
            {
                return Err(HostError::invalid_snapshot(
                    "element id is empty, too long, or contains control characters",
                ));
            }
            if node.tag.trim().is_empty() {
                return Err(HostError::invalid_snapshot(format!(
                    "element `{}` has an empty tag",
                    node.id
                )));
            }
            if !seen.insert(node.id.clone()) {
                return Err(HostError::invalid_snapshot(format!(
                    "duplicate element id `{}`",
                    node.id
                )));
            }
        }

        let by_id: BTreeMap<&NodeId, &HostNode> =
            self.nodes.iter().map(|node| (&node.id, node)).collect();

        for node in &self.nodes {
            if let Some(parent) = &node.parent {
                if parent == &node.id {
                    return Err(HostError::invalid_snapshot(format!(
                        "element `{}` is its own parent",
                        node.id
                    )));
                }
                if !by_id.contains_key(parent) {
                    return Err(HostError::invalid_snapshot(format!(
                        "element `{}` references missing parent `{parent}`",
                        node.id
                    )));
                }
            }

            let mut cursor = node.parent.as_ref();
            let mut hops = 0_usize;
            while let Some(parent) = cursor {
                hops += 1;
                if hops > self.nodes.len() {
                    return Err(HostError::invalid_snapshot(format!(
                        "parent cycle involving element `{}`",
                        node.id
                    )));
                }
                cursor = by_id.get(parent).and_then(|entry| entry.parent.as_ref());
            }
        }

        Ok(())
    }
}

/// Event forwarded from the runtime to the host.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct HostEvent {
    /// Event type, for example `click` or `pointerenter`.
    pub kind: String,
    /// Virtual timestamp in milliseconds.
    pub timestamp_ms: u64,
}

impl HostEvent {
    /// Construct an event record.
    #[must_use]
    pub fn new(kind: impl Into<String>, timestamp_ms: u64) -> Self {
        Self {
            kind: kind.into(),
            timestamp_ms,
        }
    }
}

/// Minimal document and scene operations required by the JavaScript runtime.
///
/// Reads are used for snapshots and by host-side consumers. Writes are applied
/// by [`crate::JsRuntime`] in operation order after a script or callback. The
/// implementation decides how a mutation maps onto scene objects.
pub trait JsHost {
    /// Return the initial document in deterministic document order.
    fn snapshot(&self) -> HostSnapshot;

    /// Current text of an element.
    fn get_text(&self, id: &NodeId) -> Option<String>;

    /// Current attribute value of an element.
    fn get_attribute(&self, id: &NodeId, name: &str) -> Option<String>;

    /// Current inline style value of an element.
    fn get_style(&self, id: &NodeId, property: &str) -> Option<String>;

    /// Current class tokens of an element, in author order.
    fn get_classes(&self, id: &NodeId) -> Vec<String>;

    /// Query the host document with the supported selector subset.
    fn query_selector(&self, selector: &str) -> Vec<NodeId>;

    /// Replace the text content of an element.
    fn set_text(&mut self, id: &NodeId, text: &str) -> Result<(), HostError>;

    /// Set or remove an attribute. `None` removes it.
    fn set_attribute(
        &mut self,
        id: &NodeId,
        name: &str,
        value: Option<&str>,
    ) -> Result<(), HostError>;

    /// Set or remove an inline style. `None` removes it.
    fn set_style(
        &mut self,
        id: &NodeId,
        property: &str,
        value: Option<&str>,
    ) -> Result<(), HostError>;

    /// Add a class token if it is not already present.
    fn add_class(&mut self, id: &NodeId, class: &str) -> Result<(), HostError>;

    /// Remove a class token if present.
    fn remove_class(&mut self, id: &NodeId, class: &str) -> Result<(), HostError>;

    /// Record a dispatched event.
    fn dispatch_event(&mut self, id: &NodeId, event: &HostEvent) -> Result<(), HostError>;

    /// Mark the host as needing a redraw or cache invalidation.
    fn request_redraw(&mut self) -> Result<(), HostError>;
}

/// Element stored by [`MemoryHost`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MemoryNode {
    /// Stable identifier.
    pub id: NodeId,
    /// Lower-case tag name.
    pub tag: String,
    /// Current text.
    pub text: String,
    /// Current attributes.
    pub attributes: BTreeMap<String, String>,
    /// Current inline styles.
    pub styles: BTreeMap<String, String>,
    /// Current classes.
    pub classes: Vec<String>,
    /// Parent element.
    pub parent: Option<NodeId>,
}

impl MemoryNode {
    fn from_host(node: &HostNode) -> Self {
        let mut attributes: BTreeMap<String, String> = node
            .attributes
            .iter()
            .map(|(key, value)| (key.to_ascii_lowercase(), value.clone()))
            .collect();
        let mut classes = node.classes.clone();
        if classes.is_empty() {
            if let Some(class_attribute) = attributes.get("class") {
                classes = class_attribute
                    .split_whitespace()
                    .map(str::to_owned)
                    .collect();
            }
        } else if !attributes.contains_key("class") {
            attributes.insert("class".to_owned(), classes.join(" "));
        }
        Self {
            id: node.id.clone(),
            tag: node.tag.clone(),
            text: node.text.clone(),
            attributes,
            styles: node
                .styles
                .iter()
                .map(|(key, value)| (key.to_ascii_lowercase(), value.clone()))
                .collect(),
            classes,
            parent: node.parent.clone(),
        }
    }
}

/// In-memory host used by tests and by integrations that do not yet have a
/// scene adapter. State is stored in deterministic maps and vectors.
#[derive(Debug, Clone, Default)]
pub struct MemoryHost {
    nodes: BTreeMap<NodeId, MemoryNode>,
    order: Vec<NodeId>,
    redraws: u64,
    revision: u64,
    events: Vec<HostEvent>,
}

impl MemoryHost {
    /// Build a host from a snapshot.
    pub fn new(snapshot: HostSnapshot) -> Result<Self, HostError> {
        snapshot.validate_structure()?;
        let mut nodes = BTreeMap::new();
        let mut order = Vec::with_capacity(snapshot.nodes.len());
        for node in &snapshot.nodes {
            order.push(node.id.clone());
            nodes.insert(node.id.clone(), MemoryNode::from_host(node));
        }
        Ok(Self {
            nodes,
            order,
            redraws: 0,
            revision: 0,
            events: Vec::new(),
        })
    }

    /// Build a host from a list of elements in document order.
    pub fn from_nodes(nodes: Vec<HostNode>) -> Result<Self, HostError> {
        Self::new(HostSnapshot::new(nodes))
    }

    /// Borrow one element.
    #[must_use]
    pub fn node(&self, id: &NodeId) -> Option<&MemoryNode> {
        self.nodes.get(id)
    }

    /// Borrow every element in document order.
    #[must_use]
    pub fn nodes(&self) -> Vec<&MemoryNode> {
        self.order
            .iter()
            .filter_map(|id| self.nodes.get(id))
            .collect()
    }

    /// Number of redraw requests received from the runtime.
    #[must_use]
    pub const fn redraw_count(&self) -> u64 {
        self.redraws
    }

    /// Monotonic host revision incremented by mutations and redraw requests.
    #[must_use]
    pub const fn revision(&self) -> u64 {
        self.revision
    }

    /// Events recorded through [`JsHost::dispatch_event`].
    #[must_use]
    pub fn events(&self) -> &[HostEvent] {
        &self.events
    }

    /// Take the recorded events, leaving the host event log empty.
    pub fn take_events(&mut self) -> Vec<HostEvent> {
        std::mem::take(&mut self.events)
    }

    fn node_mut(&mut self, id: &NodeId) -> Result<&mut MemoryNode, HostError> {
        self.nodes.get_mut(id).ok_or_else(|| HostError::invalid_node(id))
    }

    fn touch(&mut self) {
        self.revision = self.revision.saturating_add(1);
    }
}

impl JsHost for MemoryHost {
    fn snapshot(&self) -> HostSnapshot {
        HostSnapshot {
            nodes: self
                .order
                .iter()
                .filter_map(|id| self.nodes.get(id))
                .map(|node| HostNode {
                    id: node.id.clone(),
                    tag: node.tag.clone(),
                    text: node.text.clone(),
                    attributes: node.attributes.clone(),
                    styles: node.styles.clone(),
                    classes: node.classes.clone(),
                    parent: node.parent.clone(),
                })
                .collect(),
        }
    }

    fn get_text(&self, id: &NodeId) -> Option<String> {
        self.nodes.get(id).map(|node| node.text.clone())
    }

    fn get_attribute(&self, id: &NodeId, name: &str) -> Option<String> {
        self.nodes
            .get(id)
            .and_then(|node| node.attributes.get(&name.to_ascii_lowercase()).cloned())
    }

    fn get_style(&self, id: &NodeId, property: &str) -> Option<String> {
        self.nodes
            .get(id)
            .and_then(|node| node.styles.get(&property.to_ascii_lowercase()).cloned())
    }

    fn get_classes(&self, id: &NodeId) -> Vec<String> {
        self.nodes
            .get(id)
            .map(|node| node.classes.clone())
            .unwrap_or_default()
    }

    fn query_selector(&self, selector: &str) -> Vec<NodeId> {
        let mut out = Vec::new();
        for part in selector.split(',') {
            let part = part.trim();
            if part.is_empty() || part.contains(char::is_whitespace) || part.contains('[') {
                continue;
            }
            for id in &self.order {
                let Some(node) = self.nodes.get(id) else {
                    continue;
                };
                if matches_compound(node, part) && !out.contains(id) {
                    out.push(id.clone());
                }
            }
        }
        out
    }

    fn set_text(&mut self, id: &NodeId, text: &str) -> Result<(), HostError> {
        self.node_mut(id)?.text = text.to_owned();
        self.touch();
        Ok(())
    }

    fn set_attribute(
        &mut self,
        id: &NodeId,
        name: &str,
        value: Option<&str>,
    ) -> Result<(), HostError> {
        let name = name.to_ascii_lowercase();
        let node = self.node_mut(id)?;
        match value {
            Some(value) => {
                node.attributes.insert(name.clone(), value.to_owned());
                if name == "class" {
                    node.classes = value.split_whitespace().map(str::to_owned).collect();
                }
            }
            None => {
                node.attributes.remove(&name);
                if name == "class" {
                    node.classes.clear();
                }
            }
        }
        self.touch();
        Ok(())
    }

    fn set_style(
        &mut self,
        id: &NodeId,
        property: &str,
        value: Option<&str>,
    ) -> Result<(), HostError> {
        let property = property.to_ascii_lowercase();
        let node = self.node_mut(id)?;
        match value {
            Some(value) => {
                node.styles.insert(property, value.to_owned());
            }
            None => {
                node.styles.remove(&property);
            }
        }
        self.touch();
        Ok(())
    }

    fn add_class(&mut self, id: &NodeId, class: &str) -> Result<(), HostError> {
        let node = self.node_mut(id)?;
        if !node.classes.iter().any(|existing| existing == class) {
            node.classes.push(class.to_owned());
            node.attributes
                .insert("class".to_owned(), node.classes.join(" "));
        }
        self.touch();
        Ok(())
    }

    fn remove_class(&mut self, id: &NodeId, class: &str) -> Result<(), HostError> {
        let node = self.node_mut(id)?;
        node.classes.retain(|existing| existing != class);
        node.attributes
            .insert("class".to_owned(), node.classes.join(" "));
        self.touch();
        Ok(())
    }

    fn dispatch_event(&mut self, id: &NodeId, event: &HostEvent) -> Result<(), HostError> {
        if !self.nodes.contains_key(id) {
            return Err(HostError::invalid_node(id));
        }
        self.events.push(event.clone());
        Ok(())
    }

    fn request_redraw(&mut self) -> Result<(), HostError> {
        self.redraws = self.redraws.saturating_add(1);
        self.touch();
        Ok(())
    }
}

fn matches_compound(node: &MemoryNode, compound: &str) -> bool {
    if compound == "*" {
        return true;
    }

    let mut rest = compound;
    let mut tag = None;
    if let Some(index) = rest.find(['#', '.']) {
        if index > 0 {
            tag = Some(&rest[..index]);
        }
        rest = &rest[index..];
    } else {
        tag = Some(rest);
        rest = "";
    }

    if let Some(tag) = tag {
        if !tag.is_empty() && !node.tag.eq_ignore_ascii_case(tag) {
            return false;
        }
    }

    let mut cursor = rest;
    while !cursor.is_empty() {
        let (kind, tail) = cursor.split_at(1);
        let end = tail.find(['#', '.']).unwrap_or(tail.len());
        let value = &tail[..end];
        if value.is_empty() {
            return false;
        }
        match kind {
            "#" => {
                let id = node
                    .attributes
                    .get("id")
                    .map_or_else(|| node.id.as_str(), String::as_str);
                if id != value {
                    return false;
                }
            }
            "." => {
                if !node.classes.iter().any(|class| class == value) {
                    return false;
                }
            }
            _ => return false,
        }
        cursor = &tail[end..];
    }

    true
}