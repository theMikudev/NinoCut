//! Versioned scene container, hierarchy editing, traversal, bounds, and caching.

use std::collections::{BTreeMap, BTreeSet};

use ninocut_anim::{AnimationClip, AnimationSample, ClipId};
use ninocut_core::{AssetId, Color, NodeId, PrecompId, Rect, Time};
use serde::{Deserialize, Serialize};

use crate::geometry::Affine2;
use crate::graph;
use crate::precomp::MAX_PRECOMP_DEPTH;
use crate::snapshot::SceneSnapshot;
use crate::validate;
use crate::{
    AssetReference, ContentHash, MotionBlurSettings, Node, NodeKind, PrecompDefinition, SceneError,
};

struct ReparentSnapshot {
    old_parent: Option<NodeId>,
    old_roots: Option<Vec<NodeId>>,
    old_parent_children: Option<(NodeId, Vec<NodeId>)>,
    new_parent_children: Option<(NodeId, Vec<NodeId>)>,
}

/// Stable schema identifier written into every scene document.
pub const SCENE_SCHEMA: &str = "ninocut.scene/v1";

/// Free-form, agent-readable scene metadata.
pub type Metadata = BTreeMap<String, serde_json::Value>;

/// A complete scene: canvas settings, a flat node map, roots, and animations.
///
/// Child vectors define z-order: earlier children paint underneath later
/// siblings, and traversal is pre-order. Node identity is the [`NodeId`] and
/// never depends on sibling position.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Scene {
    schema: String,
    width: f32,
    height: f32,
    background: Color,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    metadata: Option<Metadata>,
    #[serde(default, with = "crate::unique_map")]
    nodes: BTreeMap<NodeId, Node>,
    #[serde(default)]
    roots: Vec<NodeId>,
    #[serde(default, with = "crate::unique_map")]
    animations: BTreeMap<NodeId, Vec<AnimationClip>>,
    /// Reusable precomposition definitions keyed by stable ID; omitted when empty.
    #[serde(default, with = "crate::unique_map", skip_serializing_if = "BTreeMap::is_empty")]
    precomps: BTreeMap<PrecompId, PrecompDefinition>,
    /// Optional native temporal motion blur settings; omitted when absent.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    motion_blur: Option<MotionBlurSettings>,
}

impl Default for Scene {
    fn default() -> Self {
        Self {
            schema: SCENE_SCHEMA.to_owned(),
            width: 1920.0,
            height: 1080.0,
            background: Color::BLACK,
            metadata: None,
            nodes: BTreeMap::new(),
            roots: Vec::new(),
            animations: BTreeMap::new(),
            precomps: BTreeMap::new(),
            motion_blur: None,
        }
    }
}

impl Scene {
    pub fn new(width: f32, height: f32, background: Color) -> Result<Self, SceneError> {
        validate::dimension(width, "scene width")?;
        validate::dimension(height, "scene height")?;
        validate::color(background, "scene background")?;
        Ok(Self {
            schema: SCENE_SCHEMA.to_owned(),
            width,
            height,
            background,
            ..Self::default()
        })
    }

    #[must_use]
    pub fn schema(&self) -> &str {
        &self.schema
    }

    #[must_use]
    pub fn width(&self) -> f32 {
        self.width
    }

    #[must_use]
    pub fn height(&self) -> f32 {
        self.height
    }

    #[must_use]
    pub fn background(&self) -> Color {
        self.background
    }

    #[must_use]
    pub fn metadata(&self) -> Option<&Metadata> {
        self.metadata.as_ref()
    }

    pub fn set_dimensions(&mut self, width: f32, height: f32) -> Result<(), SceneError> {
        validate::dimension(width, "scene width")?;
        validate::dimension(height, "scene height")?;
        self.width = width;
        self.height = height;
        Ok(())
    }

    pub fn set_background(&mut self, background: Color) -> Result<(), SceneError> {
        validate::color(background, "scene background")?;
        self.background = background;
        Ok(())
    }

    pub fn set_metadata(&mut self, metadata: Option<Metadata>) {
        self.metadata = metadata;
    }

    #[must_use]
    pub fn precomp(&self, id: &PrecompId) -> Option<&PrecompDefinition> {
        self.precomps.get(id)
    }

    pub fn precomps(&self) -> impl Iterator<Item = (&PrecompId, &PrecompDefinition)> {
        self.precomps.iter()
    }

    #[must_use]
    pub fn precomp_count(&self) -> usize {
        self.precomps.len()
    }

    /// Explicit scene motion blur settings, if set; omitted scenes return `None`.
    #[must_use]
    pub fn motion_blur(&self) -> Option<MotionBlurSettings> {
        self.motion_blur
    }

    /// Effective scene motion blur settings (default disabled/180/8 when absent).
    #[must_use]
    pub fn effective_motion_blur(&self) -> MotionBlurSettings {
        self.motion_blur.unwrap_or_default()
    }

    /// Transactionally set or clear scene motion blur settings. Invalid bounds
    /// are rejected and leave the scene unchanged.
    pub fn set_motion_blur(
        &mut self,
        settings: Option<MotionBlurSettings>,
    ) -> Result<(), SceneError> {
        if let Some(settings) = settings {
            settings.validate()?;
        }
        self.motion_blur = settings;
        Ok(())
    }

    /// Add a reusable precomposition definition transactionally.
    pub fn add_precomp(
        &mut self,
        id: PrecompId,
        definition: PrecompDefinition,
    ) -> Result<(), SceneError> {
        PrecompId::new(id.as_str()).map_err(|error| SceneError::InvalidPrecomp {
            id: id.clone(),
            reason: error.to_string(),
        })?;
        if self.precomps.contains_key(&id) {
            return Err(SceneError::DuplicatePrecomp { id });
        }
        let backup = self.precomps.clone();
        self.precomps.insert(id, definition);
        if let Err(error) = self.validate() {
            self.precomps = backup;
            return Err(error);
        }
        Ok(())
    }

    /// Transactionally update a precomposition definition. On failure the
    /// scene is restored unchanged.
    pub fn update_precomp<F>(&mut self, id: &PrecompId, update: F) -> Result<(), SceneError>
    where
        F: FnOnce(&mut PrecompDefinition) -> Result<(), SceneError>,
    {
        let current = self
            .precomps
            .get(id)
            .cloned()
            .ok_or_else(|| SceneError::MissingPrecomp { id: id.clone() })?;
        let mut updated = current;
        update(&mut updated)?;
        let previous = self.precomps.insert(id.clone(), updated);
        if let Err(error) = self.validate() {
            match previous {
                Some(previous) => {
                    self.precomps.insert(id.clone(), previous);
                }
                None => {
                    self.precomps.remove(id);
                }
            }
            return Err(error);
        }
        Ok(())
    }

    /// Remove a precomposition definition that is no longer referenced.
    pub fn remove_precomp(&mut self, id: &PrecompId) -> Result<PrecompDefinition, SceneError> {
        if !self.precomps.contains_key(id) {
            return Err(SceneError::MissingPrecomp { id: id.clone() });
        }
        let used_by_node = self.nodes.values().any(|node| {
            matches!(&node.kind, NodeKind::Precomp { precomp, .. } if precomp == id)
        });
        let used_by_definition = self.precomps.iter().any(|(other, definition)| {
            other != id && definition.references_precomp(id)
        });
        if used_by_node || used_by_definition {
            return Err(SceneError::PrecompInUse { id: id.clone() });
        }
        match self.precomps.remove(id) {
            Some(definition) => Ok(definition),
            None => Err(SceneError::MissingPrecomp { id: id.clone() }),
        }
    }

    /// Replace the complete precomposition map transactionally; used by
    /// import/tile helpers to copy definitions between scenes.
    pub fn set_precomps(
        &mut self,
        precomps: BTreeMap<PrecompId, PrecompDefinition>,
    ) -> Result<(), SceneError> {
        let backup = std::mem::replace(&mut self.precomps, precomps);
        if let Err(error) = self.validate() {
            self.precomps = backup;
            return Err(error);
        }
        Ok(())
    }

    /// Scene-aware local bounds of a node. Precomposition instances resolve
    /// their canvas extent from the referenced definition.
    #[must_use]
    pub fn node_local_bounds(&self, node: &Node) -> Rect {
        match &node.kind {
            NodeKind::Precomp { precomp, .. } => {
                let intrinsic = match self.precomps.get(precomp) {
                    Some(definition) => Rect::new(
                        0.0,
                        0.0,
                        definition.width.max(0.0),
                        definition.height.max(0.0),
                    ),
                    None => Rect::new(0.0, 0.0, 0.0, 0.0),
                };
                node.local_bounds_for_intrinsic(intrinsic)
            }
            _ => node.local_bounds(),
        }
    }

    #[must_use]
    pub fn node(&self, id: &NodeId) -> Option<&Node> {
        self.nodes.get(id)
    }

    pub fn nodes(&self) -> impl Iterator<Item = &Node> {
        self.nodes.values()
    }

    #[must_use]
    pub fn node_count(&self) -> usize {
        self.nodes.len()
    }

    #[must_use]
    pub fn roots(&self) -> &[NodeId] {
        &self.roots
    }

    #[must_use]
    pub fn children(&self, id: &NodeId) -> Option<&[NodeId]> {
        self.nodes.get(id).map(|node| node.children.as_slice())
    }

    /// Validate the complete document.
    pub fn validate(&self) -> Result<(), SceneError> {
        if self.schema != SCENE_SCHEMA {
            return Err(SceneError::InvalidSchema {
                found: self.schema.clone(),
                expected: SCENE_SCHEMA,
            });
        }
        validate::dimension(self.width, "scene width")?;
        validate::dimension(self.height, "scene height")?;
        validate::color(self.background, "scene background")?;
        if let Some(motion_blur) = &self.motion_blur {
            motion_blur.validate()?;
        }

        graph::validate_graph(&self.nodes, &self.roots, &self.animations)?;
        for (key, definition) in &self.precomps {
            PrecompId::new(key.as_str()).map_err(|error| SceneError::InvalidPrecomp {
                id: key.clone(),
                reason: error.to_string(),
            })?;
            definition.validate()?;
        }
        self.validate_precomp_references()?;
        Ok(())
    }

    fn validate_precomp_references(&self) -> Result<(), SceneError> {
        for node in self.nodes.values() {
            if let NodeKind::Precomp { precomp, .. } = &node.kind {
                if !self.precomps.contains_key(precomp) {
                    return Err(SceneError::MissingPrecomp { id: precomp.clone() });
                }
            }
        }
        for definition in self.precomps.values() {
            for node in definition.nodes.values() {
                if let NodeKind::Precomp { precomp, .. } = &node.kind {
                    if !self.precomps.contains_key(precomp) {
                        return Err(SceneError::MissingPrecomp { id: precomp.clone() });
                    }
                }
            }
        }
        let mut state: BTreeMap<PrecompId, u8> = BTreeMap::new();
        let mut heights: BTreeMap<PrecompId, usize> = BTreeMap::new();
        let ids: Vec<PrecompId> = self.precomps.keys().cloned().collect();
        for id in &ids {
            self.validate_precomp_tree(id, &mut state, &mut heights)?;

        }
        Ok(())
    }

    fn validate_precomp_tree(
        &self,
        id: &PrecompId,
        state: &mut BTreeMap<PrecompId, u8>,
        heights: &mut BTreeMap<PrecompId, usize>,
    ) -> Result<usize, SceneError> {
        match state.get(id).copied().unwrap_or(0) {
            1 => return Err(SceneError::PrecompCycle { id: id.clone() }),
            2 => return Ok(heights.get(id).copied().unwrap_or(1)),
            _ => {}
        }
        state.insert(id.clone(), 1);
        let Some(definition) = self.precomps.get(id) else {
            return Err(SceneError::MissingPrecomp { id: id.clone() });
        };
        let mut child_height = 0usize;
        for node in definition.nodes.values() {
            if let NodeKind::Precomp { precomp, .. } = &node.kind {
                let height = self.validate_precomp_tree(precomp, state, heights)?;
                child_height = child_height.max(height);
            }
        }
        let height = child_height.saturating_add(1);
        if height > MAX_PRECOMP_DEPTH {
            return Err(SceneError::PrecompDepthExceeded {
                id: id.clone(),
                limit: MAX_PRECOMP_DEPTH,
            });
        }
        state.insert(id.clone(), 2);
        heights.insert(id.clone(), height);
        Ok(height)
    }

    /// Add a single leaf node. Parents are attached by naming an existing node.
    pub fn add_node(&mut self, node: Node) -> Result<NodeId, SceneError> {
        node.validate()?;
        if !node.children.is_empty() {
            return Err(SceneError::NodeHasChildren { id: node.id.clone() });
        }
        let id = node.id.clone();
        if self.nodes.contains_key(&id) {
            return Err(SceneError::NodeAlreadyExists { id });
        }
        let parent = node.parent.clone();
        if let Some(parent) = &parent {
            let Some(parent_node) = self.nodes.get(parent) else {
                return Err(SceneError::MissingParent {
                    id: id.clone(),
                    parent: parent.clone(),
                });
            };
            if parent_node.adjustment {
                return Err(SceneError::InvalidNode {
                    id: parent.clone(),
                    reason: "adjustment layers may not have children".to_owned(),
                });
            }
        }
        if let Some(parent) = &parent {
            let parent_node = self
                .nodes
                .get_mut(parent)
                .ok_or_else(|| SceneError::MissingParent {
                    id: id.clone(),
                    parent: parent.clone(),
                })?;
            parent_node.children.push(id.clone());
        } else {
            self.roots.push(id.clone());
        }
        self.nodes.insert(id.clone(), node);
        Ok(id)
    }

    /// Remove a node and every descendant. Returned nodes are in pre-order.
    pub fn remove_subtree(&mut self, id: &NodeId) -> Result<Vec<Node>, SceneError> {
        let parent = match self.nodes.get(id) {
            Some(node) => node.parent.clone(),
            None => return Err(SceneError::MissingNode { id: id.clone() }),
        };
        match &parent {
            Some(parent) => {
                if let Some(parent_node) = self.nodes.get_mut(parent) {
                    parent_node.children.retain(|child| child != id);
                }
            }
            None => self.roots.retain(|root| root != id),
        }
        let order = self.subtree_preorder(id);
        let mut removed = Vec::with_capacity(order.len());
        for node_id in order {
            if let Some(node) = self.nodes.remove(&node_id) {
                self.animations.remove(&node_id);
                removed.push(node);
            }
        }
        Ok(removed)
    }

    /// Move a node under a new parent (or to the root list). `index` is the
    /// final position among the target siblings.
    pub fn reparent(
        &mut self,
        id: &NodeId,
        new_parent: Option<&NodeId>,
        index: Option<usize>,
    ) -> Result<(), SceneError> {
        if !self.nodes.contains_key(id) {
            return Err(SceneError::MissingNode { id: id.clone() });
        }
        if let Some(parent) = new_parent {
            if !self.nodes.contains_key(parent) {
                return Err(SceneError::MissingParent {
                    id: id.clone(),
                    parent: parent.clone(),
                });
            }
            if self.is_descendant(parent, id) {
                return Err(SceneError::Cycle { id: parent.clone() });
            }
        }

        let old_parent = self.nodes.get(id).and_then(|node| node.parent.clone());
        let snapshot = ReparentSnapshot {
            old_roots: if old_parent.is_none() || new_parent.is_none() {
                Some(self.roots.clone())
            } else {
                None
            },
            old_parent_children: old_parent.as_ref().and_then(|parent| {
                self.nodes
                    .get(parent)
                    .map(|node| (parent.clone(), node.children.clone()))
            }),
            new_parent_children: new_parent
                .filter(|parent| Some(*parent) != old_parent.as_ref())
                .and_then(|parent| {
                    self.nodes
                        .get(parent)
                        .map(|node| (parent.clone(), node.children.clone()))
                }),
            old_parent: old_parent.clone(),
        };
        let target_length_before = match new_parent {
            Some(parent) => self
                .nodes
                .get(parent)
                .map(|node| node.children.len())
                .unwrap_or(0),
            None => self.roots.len(),
        };
        match &old_parent {
            Some(parent) => {
                if let Some(parent_node) = self.nodes.get_mut(parent) {
                    parent_node.children.retain(|child| child != id);
                }
            }
            None => self.roots.retain(|root| root != id),
        }

        let length = match new_parent {
            Some(parent) => self
                .nodes
                .get(parent)
                .map(|node| node.children.len())
                .unwrap_or(0),
            None => self.roots.len(),
        };
        // Index == target sibling count appends. When the node is already a
        // child of the target parent, its pre-move sibling count is also
        // accepted as append and clamped to the post-removal length.
        let position = match index {
            Some(requested) => {
                if requested > target_length_before {
                    self.restore_reparent_state(id, &snapshot);
                    return Err(SceneError::InvalidIndex {
                        index: requested,
                        length: target_length_before,
                    });
                }
                requested.min(length)
            }
            None => length,
        };
        match new_parent {
            Some(parent) => {
                let parent_node =
                    self.nodes
                        .get_mut(parent)
                        .ok_or_else(|| SceneError::MissingParent {
                            id: id.clone(),
                            parent: parent.clone(),
                        })?;
                parent_node.children.insert(position, id.clone());
            }
            None => self.roots.insert(position, id.clone()),
        }
        if let Some(node) = self.nodes.get_mut(id) {
            node.parent = new_parent.cloned();
        }
        if let Err(error) = self.validate() {
            self.restore_reparent_state(id, &snapshot);
            return Err(error);
        }
        Ok(())
    }

    fn restore_reparent_state(&mut self, id: &NodeId, snapshot: &ReparentSnapshot) {
        if let Some(roots) = &snapshot.old_roots {
            self.roots = roots.clone();
        }
        if let Some((parent, children)) = &snapshot.old_parent_children {
            if let Some(node) = self.nodes.get_mut(parent) {
                node.children = children.clone();
            }
        }
        if let Some((parent, children)) = &snapshot.new_parent_children {
            if let Some(node) = self.nodes.get_mut(parent) {
                node.children = children.clone();
            }
        }
        if let Some(node) = self.nodes.get_mut(id) {
            node.parent = snapshot.old_parent.clone();
        }
    }

    /// Reorder a node within its current sibling list.
    pub fn reorder_sibling(&mut self, id: &NodeId, index: usize) -> Result<(), SceneError> {
        let parent = self.nodes.get(id).and_then(|node| node.parent.clone());
        self.reparent(id, parent.as_ref(), Some(index))
    }

    /// Transactionally update a node's non-structural fields.
    ///
    /// The closure may not change `id`, `parent`, or `children`; hierarchy
    /// changes go through [`Scene::reparent`]. On failure nothing is changed.
    pub fn update_node<F>(&mut self, id: &NodeId, update: F) -> Result<(), SceneError>
    where
        F: FnOnce(&mut Node) -> Result<(), SceneError>,
    {
        let current = self
            .nodes
            .get(id)
            .cloned()
            .ok_or_else(|| SceneError::MissingNode { id: id.clone() })?;
        let mut updated = current.clone();
        update(&mut updated)?;
        if updated.id != current.id
            || updated.parent != current.parent
            || updated.children != current.children
        {
            return Err(SceneError::StructuralUpdate { id: id.clone() });
        }
        updated.validate()?;
        let target = self
            .nodes
            .get_mut(id)
            .ok_or_else(|| SceneError::MissingNode { id: id.clone() })?;
        *target = updated;
        Ok(())
    }

    fn is_descendant(&self, node: &NodeId, ancestor: &NodeId) -> bool {
        let mut current = Some(node.clone());
        let mut visited = BTreeSet::new();
        while let Some(candidate) = current {
            if &candidate == ancestor {
                return true;
            }
            if !visited.insert(candidate.clone()) {
                return false;
            }
            current = self
                .nodes
                .get(&candidate)
                .and_then(|node| node.parent.clone());
        }
        false
    }

    /// Deterministic pre-order traversal of every root.
    #[must_use]
    pub fn preorder(&self) -> Vec<NodeId> {
        let mut result = Vec::with_capacity(self.nodes.len());
        let mut visited = BTreeSet::new();
        let mut stack: Vec<NodeId> = self.roots.iter().rev().cloned().collect();
        while let Some(id) = stack.pop() {
            if !visited.insert(id.clone()) {
                continue;
            }
            result.push(id.clone());
            if let Some(node) = self.nodes.get(&id) {
                for child in node.children.iter().rev() {
                    stack.push(child.clone());
                }
            }
        }
        result
    }

    /// Deterministic pre-order traversal of one subtree.
    #[must_use]
    pub fn subtree_preorder(&self, root: &NodeId) -> Vec<NodeId> {
        let mut result = Vec::new();
        let mut visited = BTreeSet::new();
        let mut stack = vec![root.clone()];
        while let Some(id) = stack.pop() {
            if !visited.insert(id.clone()) {
                continue;
            }
            result.push(id.clone());
            if let Some(node) = self.nodes.get(&id) {
                for child in node.children.iter().rev() {
                    stack.push(child.clone());
                }
            }
        }
        result
    }

    fn world_transforms(&self) -> BTreeMap<NodeId, Affine2> {
        let mut transforms = BTreeMap::new();
        for id in self.preorder() {
            if let Some(node) = self.nodes.get(&id) {
                let local = Affine2::from_transform(&node.transform);
                let world = match &node.parent {
                    Some(parent) => transforms
                        .get(parent)
                        .copied()
                        .unwrap_or(Affine2::IDENTITY)
                        .compose(local),
                    None => local,
                };
                transforms.insert(id, world);
            }
        }
        transforms
    }

    /// Axis-aligned world bounds of the node's subtree, ignoring visibility.
    pub fn world_bounds(&self, id: &NodeId) -> Result<Option<Rect>, SceneError> {
        if !self.nodes.contains_key(id) {
            return Err(SceneError::MissingNode { id: id.clone() });
        }
        let transforms = self.world_transforms();
        let order = self.subtree_preorder(id);
        let mut bounds: BTreeMap<NodeId, Option<Rect>> = BTreeMap::new();
        for node_id in order.iter().rev() {
            let node = match self.nodes.get(node_id) {
                Some(node) => node,
                None => continue,
            };
            let world = transforms
                .get(node_id)
                .copied()
                .unwrap_or(Affine2::IDENTITY);
            let local = self.node_local_bounds(node);
            let mut current = if local.is_empty() {
                None
            } else {
                Some(world.transform_rect(local))
            };
            for child in &node.children {
                if let Some(Some(child_bounds)) = bounds.get(child) {
                    current = Some(match current {
                        Some(existing) => existing.union(*child_bounds),
                        None => *child_bounds,
                    });
                }
            }
            bounds.insert(node_id.clone(), current);
        }
        Ok(bounds.get(id).copied().flatten())
    }

    fn effective_visibility(&self) -> BTreeMap<NodeId, bool> {
        let mut visibility = BTreeMap::new();
        for id in self.preorder() {
            if let Some(node) = self.nodes.get(&id) {
                let parent_visible = node
                    .parent
                    .as_ref()
                    .map(|parent| visibility.get(parent).copied().unwrap_or(false))
                    .unwrap_or(true);
                let visible = parent_visible && node.visible && node.opacity > 0.0;
                visibility.insert(id, visible);
            }
        }
        visibility
    }

    /// World bounds of the visible part of a subtree.
    pub fn visible_world_bounds(&self, id: &NodeId) -> Result<Option<Rect>, SceneError> {
        if !self.nodes.contains_key(id) {
            return Err(SceneError::MissingNode { id: id.clone() });
        }
        let transforms = self.world_transforms();
        let visibility = self.effective_visibility();
        let order = self.subtree_preorder(id);
        let mut bounds: BTreeMap<NodeId, Option<Rect>> = BTreeMap::new();
        for node_id in order.iter().rev() {
            let node = match self.nodes.get(node_id) {
                Some(node) => node,
                None => continue,
            };
            let world = transforms
                .get(node_id)
                .copied()
                .unwrap_or(Affine2::IDENTITY);
            let visible = visibility.get(node_id).copied().unwrap_or(false);
            let local = self.node_local_bounds(node);
            let mut current = if visible && !local.is_empty() {
                Some(world.transform_rect(local))
            } else {
                None
            };
            for child in &node.children {
                if let Some(Some(child_bounds)) = bounds.get(child) {
                    current = Some(match current {
                        Some(existing) => existing.union(*child_bounds),
                        None => *child_bounds,
                    });
                }
            }
            bounds.insert(node_id.clone(), current);
        }
        Ok(bounds.get(id).copied().flatten())
    }

    /// Union of every root's world bounds.
    pub fn scene_bounds(&self) -> Result<Option<Rect>, SceneError> {
        let mut total: Option<Rect> = None;
        for root in &self.roots {
            if let Some(bounds) = self.world_bounds(root)? {
                total = Some(match total {
                    Some(existing) => existing.union(bounds),
                    None => bounds,
                });
            }
        }
        Ok(total)
    }

    /// True when the node, every ancestor, and the node's own opacity allow it
    /// to be painted.
    pub fn is_effectively_visible(&self, id: &NodeId) -> Result<bool, SceneError> {
        if !self.nodes.contains_key(id) {
            return Err(SceneError::MissingNode { id: id.clone() });
        }
        let mut current = Some(id.clone());
        let mut visited = BTreeSet::new();
        while let Some(candidate) = current {
            if !visited.insert(candidate.clone()) {
                return Err(SceneError::Cycle { id: candidate });
            }
            let node = self
                .nodes
                .get(&candidate)
                .ok_or_else(|| SceneError::MissingNode {
                    id: candidate.clone(),
                })?;
            if !node.visible || node.opacity <= 0.0 {
                return Ok(false);
            }
            current = node.parent.clone();
        }
        Ok(true)
    }

    #[must_use]
    pub fn asset_references(&self) -> Vec<AssetReference> {
        let mut references = Vec::new();
        for id in self.preorder() {
            let node = match self.nodes.get(&id) {
                Some(node) => node,
                None => continue,
            };
            if let (Some(asset), Some(usage)) = (node.kind.asset(), node.kind.asset_usage()) {
                references.push(AssetReference {
                    node: id,
                    asset: asset.clone(),
                    usage,
                    precomp: None,
                });
            }
        }
        for (precomp_id, definition) in &self.precomps {
            for id in definition.preorder() {
                let Some(node) = definition.node(&id) else {
                    continue;
                };
                if let (Some(asset), Some(usage)) = (node.kind.asset(), node.kind.asset_usage()) {
                    references.push(AssetReference {
                        node: id,
                        asset: asset.clone(),
                        usage,
                        precomp: Some(precomp_id.clone()),
                    });
                }
            }
        }
        references
    }

    #[must_use]
    pub fn asset_ids(&self) -> BTreeSet<AssetId> {
        self.asset_references()
            .into_iter()
            .map(|reference| reference.asset)
            .collect()
    }

    #[must_use]
    pub fn animations_for(&self, node: &NodeId) -> &[AnimationClip] {
        match self.animations.get(node) {
            Some(clips) => clips.as_slice(),
            None => &[],
        }
    }

    pub fn attach_animation(
        &mut self,
        node: &NodeId,
        clip: AnimationClip,
    ) -> Result<(), SceneError> {
        if !self.nodes.contains_key(node) {
            return Err(SceneError::MissingNode { id: node.clone() });
        }
        clip.validate()?;
        let clips = self.animations.entry(node.clone()).or_default();
        if clips.iter().any(|existing| existing.id == clip.id) {
            return Err(SceneError::DuplicateAnimation {
                node: node.clone(),
                clip: clip.id.clone(),
            });
        }
        clips.push(clip);
        Ok(())
    }

    pub fn detach_animation(
        &mut self,
        node: &NodeId,
        clip: &ClipId,
    ) -> Result<AnimationClip, SceneError> {
        let clips = self
            .animations
            .get_mut(node)
            .ok_or_else(|| SceneError::UnknownAnimation {
                node: node.clone(),
                clip: clip.clone(),
            })?;
        let position = clips
            .iter()
            .position(|existing| &existing.id == clip)
            .ok_or_else(|| SceneError::UnknownAnimation {
                node: node.clone(),
                clip: clip.clone(),
            })?;
        let removed = clips.remove(position);
        let empty = clips.is_empty();
        if empty {
            self.animations.remove(node);
        }
        Ok(removed)
    }

    pub fn clear_animations(&mut self, node: &NodeId) -> Result<Vec<AnimationClip>, SceneError> {
        if !self.nodes.contains_key(node) {
            return Err(SceneError::MissingNode { id: node.clone() });
        }
        Ok(self.animations.remove(node).unwrap_or_default())
    }

    /// Merge every clip attached to the node that is active at `time`.
    /// Later clips override earlier ones for the same property path.
    pub fn evaluate_node_animations(
        &self,
        node: &NodeId,
        time: Time,
    ) -> Result<AnimationSample, SceneError> {
        if !self.nodes.contains_key(node) {
            return Err(SceneError::MissingNode { id: node.clone() });
        }
        let mut sample = AnimationSample::default();
        for clip in self.animations_for(node) {
            if let Some(active) = clip.evaluate_at_time(time)? {
                sample.merge(active);
            }
        }
        Ok(sample)
    }

    /// Evaluate every node that has an active animation at `time`.
    pub fn evaluate_scene_animations(
        &self,
        time: Time,
    ) -> Result<BTreeMap<NodeId, AnimationSample>, SceneError> {
        let mut samples = BTreeMap::new();
        for (node, clips) in &self.animations {
            if !self.nodes.contains_key(node) {
                return Err(SceneError::MissingNode { id: node.clone() });
            }
            let mut sample = AnimationSample::default();
            for clip in clips {
                if let Some(active) = clip.evaluate_at_time(time)? {
                    sample.merge(active);
                }
            }
            if !sample.is_empty() {
                samples.insert(node.clone(), sample);
            }
        }
        Ok(samples)
    }

    /// BLAKE3 hash over the canonical scene JSON. This is the cache key input;
    /// it covers nodes, hierarchy, materials, metadata, and animations.
    pub fn content_hash(&self) -> Result<ContentHash, SceneError> {
        self.validate()?;
        let bytes = serde_json::to_vec(self).map_err(|error| SceneError::Serialization {
            message: error.to_string(),
        })?;
        Ok(ContentHash::of(&bytes))
    }

    pub fn content_hash_hex(&self) -> Result<String, SceneError> {
        Ok(self.content_hash()?.to_hex())
    }

    pub fn to_json(&self) -> Result<String, SceneError> {
        self.validate()?;
        serde_json::to_string(self).map_err(|error| SceneError::Serialization {
            message: error.to_string(),
        })
    }

    pub fn to_json_pretty(&self) -> Result<String, SceneError> {
        self.validate()?;
        serde_json::to_string_pretty(self).map_err(|error| SceneError::Serialization {
            message: error.to_string(),
        })
    }

    pub fn from_json(json: &str) -> Result<Self, SceneError> {
        let scene: Self =
            serde_json::from_str(json).map_err(|error| SceneError::Serialization {
                message: error.to_string(),
            })?;
        scene.validate()?;
        Ok(scene)
    }

    pub fn snapshot(&self) -> Result<SceneSnapshot, SceneError> {
        let hash = self.content_hash()?;
        Ok(SceneSnapshot::new(self.clone(), hash))
    }

    pub fn restore_snapshot(&mut self, snapshot: &SceneSnapshot) -> Result<(), SceneError> {
        let restored = snapshot.restore()?;
        *self = restored;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;

    use ninocut_anim::{
        AnimError, AnimationChannel, AnimationClip, ClipId, Keyframe, PropertyPath, AnimValue,
    };
    use ninocut_core::{AssetId, Color, FrameRate, NodeId, Rect, Time, Transform, Vec2, Vec3};
    use serde_json::json;

    use super::{Scene, SCENE_SCHEMA};
    use crate::{AnchorMode, AssetUsage, Node, NodeKind, SceneError, TrackMatte, TrackMatteMode};

    fn id(value: &str) -> NodeId {
        NodeId::new(value).unwrap()
    }

    fn time(numerator: i64, denominator: i64) -> Time {
        Time::new(numerator, denominator).unwrap()
    }

    fn base_scene() -> Scene {
        Scene::new(800.0, 600.0, Color::BLACK).unwrap()
    }

    fn tree_scene() -> Scene {
        let mut scene = base_scene();
        let mut root = Node::group(id("root"));
        root.transform.position = Vec3::new(100.0, 50.0, 0.0);
        scene.add_node(root).unwrap();

        let mut rect = Node::rect(id("rect"), Vec2::new(100.0, 50.0));
        rect.parent = Some(id("root"));
        rect.transform.position = Vec3::new(10.0, 20.0, 0.0);
        scene.add_node(rect).unwrap();

        let mut child = Node::rect(id("child"), Vec2::new(10.0, 10.0));
        child.parent = Some(id("rect"));
        scene.add_node(child).unwrap();
        scene
    }

    fn opacity_clip(name: &str, start: Time, duration: Time) -> AnimationClip {
        let channel = AnimationChannel::new(
            PropertyPath::Opacity,
            vec![
                Keyframe::new(Time::ZERO, AnimValue::scalar(0.0)),
                Keyframe::new(duration, AnimValue::scalar(1.0)),
            ],
        )
        .unwrap();
        let mut clip = AnimationClip::new(ClipId::new(name).unwrap(), name, duration).unwrap();
        clip.start = start;
        clip.add_channel(channel).unwrap();
        clip
    }

    #[test]
    fn new_scenes_use_the_v1_schema_and_validate() {
        let scene = base_scene();
        assert_eq!(scene.schema(), SCENE_SCHEMA);
        assert_eq!(scene.width(), 800.0);
        assert!(scene.validate().is_ok());
        assert!(Scene::new(0.0, 100.0, Color::BLACK).is_err());
        assert!(Scene::new(100.0, 100.0, Color::new(0.0, 0.0, 0.0, 2.0)).is_err());
    }

    #[test]
    fn add_lookup_and_remove_work() {
        let mut scene = tree_scene();
        assert_eq!(scene.node_count(), 3);
        assert_eq!(scene.node(&id("rect")).unwrap().name, "rect");
        assert_eq!(scene.roots(), &[id("root")]);
        assert_eq!(scene.children(&id("root")).unwrap(), &[id("rect")]);

        let removed = scene.remove_subtree(&id("rect")).unwrap();
        assert_eq!(
            removed.iter().map(|node| node.id.clone()).collect::<Vec<_>>(),
            vec![id("rect"), id("child")]
        );
        assert!(scene.node(&id("rect")).is_none());
        assert!(scene.node(&id("root")).unwrap().children.is_empty());
        assert!(scene.validate().is_ok());
    }

    #[test]
    fn duplicate_ids_and_missing_parents_are_rejected() {
        let mut scene = base_scene();
        scene.add_node(Node::group(id("a"))).unwrap();
        let error = scene.add_node(Node::group(id("a"))).unwrap_err();
        assert!(matches!(error, SceneError::NodeAlreadyExists { .. }));

        let mut orphan = Node::group(id("orphan"));
        orphan.parent = Some(id("missing"));
        let error = scene.add_node(orphan).unwrap_err();
        assert!(matches!(error, SceneError::MissingParent { .. }));
    }

    #[test]
    fn add_node_rejects_nodes_with_children() {
        let mut scene = base_scene();
        let mut node = Node::group(id("a"));
        node.children.push(id("b"));
        assert!(matches!(
            scene.add_node(node),
            Err(SceneError::NodeHasChildren { .. })
        ));
    }

    #[test]
    fn reparenting_moves_children_and_prevents_cycles() {
        let mut scene = tree_scene();
        scene
            .reparent(&id("child"), Some(&id("root")), Some(0))
            .unwrap();
        assert_eq!(scene.children(&id("root")).unwrap(), &[id("child"), id("rect")]);
        assert_eq!(scene.node(&id("child")).unwrap().parent, Some(id("root")));
        assert!(scene.validate().is_ok());

        let error = scene
            .reparent(&id("root"), Some(&id("child")), None)
            .unwrap_err();
        assert!(matches!(error, SceneError::Cycle { .. }));
        assert!(scene.validate().is_ok());

        scene.reparent(&id("child"), None, None).unwrap();
        assert_eq!(scene.roots(), &[id("root"), id("child")]);
        assert_eq!(scene.node(&id("child")).unwrap().parent, None);
        assert!(scene.validate().is_ok());
    }

    #[test]
    fn reparent_index_is_validated_and_structural_update_is_guarded() {
        let mut scene = tree_scene();
        assert!(matches!(
            scene.reparent(&id("child"), Some(&id("root")), Some(99)),
            Err(SceneError::InvalidIndex { .. })
        ));
        assert!(scene.validate().is_ok());
        assert_eq!(scene.node(&id("child")).unwrap().parent, Some(id("rect")));
        assert_eq!(scene.children(&id("rect")).unwrap(), &[id("child")]);
        // Same-parent index == pre-move sibling count appends (clamped).
        let children_before = scene.children(&id("rect")).unwrap().to_vec();
        scene
            .reparent(&id("child"), Some(&id("rect")), Some(children_before.len()))
            .unwrap();
        assert_eq!(scene.children(&id("rect")).unwrap(), children_before.as_slice());
        assert!(matches!(
            scene.update_node(&id("rect"), |node| {
                node.id = id("renamed");
                Ok(())
            }),
            Err(SceneError::StructuralUpdate { .. })
        ));
        scene
            .update_node(&id("rect"), |node| {
                node.opacity = 0.5;
                node.name = "Updated".to_owned();
                Ok(())
            })
            .unwrap();
        assert_eq!(scene.node(&id("rect")).unwrap().opacity, 0.5);
    }

    #[test]
    fn traversal_is_deterministic_preorder() {
        let mut scene = tree_scene();
        let mut second = Node::rect(id("second"), Vec2::new(10.0, 10.0));
        second.parent = Some(id("root"));
        scene.add_node(second).unwrap();

        let expected = vec![id("root"), id("rect"), id("child"), id("second")];
        assert_eq!(scene.preorder(), expected);
        assert_eq!(scene.preorder(), expected);
    }

    #[test]
    fn reordering_siblings_keeps_stable_ids() {
        let mut scene = tree_scene();
        let before: Vec<NodeId> = scene.nodes().map(|node| node.id.clone()).collect();
        scene.reorder_sibling(&id("rect"), 0).unwrap();
        let after: Vec<NodeId> = scene.nodes().map(|node| node.id.clone()).collect();
        assert_eq!(before, after);
        assert_eq!(scene.node(&id("rect")).unwrap().id, id("rect"));
        assert_eq!(
            scene.preorder(),
            vec![id("root"), id("rect"), id("child")]
        );
    }

    #[test]
    fn world_bounds_compose_parent_transforms() {
        let scene = tree_scene();
        let bounds = scene.world_bounds(&id("child")).unwrap().unwrap();
        assert_eq!(bounds, Rect::new(110.0, 70.0, 10.0, 10.0));
        let rect_bounds = scene.world_bounds(&id("rect")).unwrap().unwrap();
        assert_eq!(rect_bounds, Rect::new(110.0, 70.0, 100.0, 50.0));
        assert_eq!(scene.scene_bounds().unwrap().unwrap(), rect_bounds);
    }

    #[test]
    fn bounds_include_rotation_and_visibility() {
        let mut scene = tree_scene();
        scene
            .update_node(&id("child"), |node| {
                node.transform = Transform {
                    rotation: Vec3::new(0.0, 0.0, 45.0),
                    ..Transform::identity()
                };
                Ok(())
            })
            .unwrap();
        let bounds = scene.world_bounds(&id("child")).unwrap().unwrap();
        let diagonal = 10.0_f32 * 2.0_f32.sqrt();
        assert!((bounds.width - diagonal).abs() < 1.0e-4);

        scene
            .update_node(&id("root"), |node| {
                node.visible = false;
                Ok(())
            })
            .unwrap();
        assert!(!scene.is_effectively_visible(&id("child")).unwrap());
        assert!(scene.visible_world_bounds(&id("root")).unwrap().is_none());
        assert!(scene.world_bounds(&id("root")).unwrap().is_some());
    }

    #[test]
    fn asset_references_are_collected_in_preorder() {
        let mut scene = base_scene();
        let mut image = Node::new(
            id("image"),
            NodeKind::image(AssetId::new("photo.png").unwrap(), Vec2::new(10.0, 10.0)),
        );
        image.parent = None;
        scene.add_node(image).unwrap();

        let mut video = Node::new(
            id("video"),
            NodeKind::video(AssetId::new("clip.mp4").unwrap(), Vec2::new(10.0, 10.0)),
        );
        video.parent = Some(id("image"));
        scene.add_node(video).unwrap();

        let references = scene.asset_references();
        assert_eq!(references.len(), 2);
        assert_eq!(references[0].asset, AssetId::new("photo.png").unwrap());
        assert_eq!(references[0].usage, AssetUsage::Image);
        assert_eq!(references[1].usage, AssetUsage::Video);
        assert_eq!(scene.asset_ids().len(), 2);
    }

    #[test]
    fn animation_clips_attach_and_evaluate() {
        let mut scene = tree_scene();
        scene
            .attach_animation(&id("rect"), opacity_clip("fade", Time::ZERO, time(1, 1)))
            .unwrap();
        assert_eq!(scene.animations_for(&id("rect")).len(), 1);

        let sample = scene
            .evaluate_node_animations(&id("rect"), time(1, 2))
            .unwrap();
        assert_eq!(
            sample.get(&PropertyPath::Opacity),
            Some(&AnimValue::scalar(0.5))
        );
        let all = scene.evaluate_scene_animations(time(1, 2)).unwrap();
        assert_eq!(all.len(), 1);
        assert!(all.contains_key(&id("rect")));

        assert!(matches!(
            scene.attach_animation(&id("rect"), opacity_clip("fade", Time::ZERO, time(1, 1))),
            Err(SceneError::DuplicateAnimation { .. })
        ));
        let detached = scene
            .detach_animation(&id("rect"), &ClipId::new("fade").unwrap())
            .unwrap();
        assert_eq!(detached.name, "fade");
        assert!(scene.animations_for(&id("rect")).is_empty());
    }

    #[test]
    fn animation_on_missing_node_is_rejected() {
        let mut scene = base_scene();
        assert!(matches!(
            scene.attach_animation(&id("missing"), opacity_clip("fade", Time::ZERO, time(1, 1))),
            Err(SceneError::MissingNode { .. })
        ));
    }

    #[test]
    fn scene_json_round_trips_losslessly() {
        let mut scene = tree_scene();
        scene
            .update_node(&id("rect"), |node| {
                node.material.fill = Some(Color::new(1.0, 0.0, 0.0, 1.0));
                node.blend_mode = ninocut_core::BlendMode::Screen;
                node.effects.push(crate::Effect::Blur { radius: 4.0 });
                Ok(())
            })
            .unwrap();
        let mut text = Node::new(
            id("text"),
            NodeKind::Text {
                content: "Hello".to_owned(),
                style: crate::TextStyle::default(),
                box_size: Some(crate::TextBoxSize::Fixed(Vec2::new(200.0, 60.0))),
            },
        );
        text.parent = Some(id("root"));
        scene.add_node(text).unwrap();
        scene
            .attach_animation(&id("rect"), opacity_clip("fade", Time::ZERO, time(1, 1)))
            .unwrap();
        let mut metadata = BTreeMap::new();
        metadata.insert("title".to_owned(), json!("Round trip"));
        scene.set_metadata(Some(metadata));

        let json = scene.to_json().unwrap();
        assert!(json.contains("ninocut.scene/v1"));
        let back = Scene::from_json(&json).unwrap();
        assert_eq!(back, scene);
        assert_eq!(back.content_hash().unwrap(), scene.content_hash().unwrap());
    }

    #[test]
    fn content_hash_changes_with_content_and_is_stable() {
        let scene = tree_scene();
        let clone = scene.clone();
        assert_eq!(scene.content_hash().unwrap(), clone.content_hash().unwrap());

        let mut changed = scene.clone();
        changed
            .update_node(&id("rect"), |node| {
                node.transform.position.x += 1.0;
                Ok(())
            })
            .unwrap();
        assert_ne!(scene.content_hash().unwrap(), changed.content_hash().unwrap());
        assert_eq!(scene.content_hash_hex().unwrap().len(), 64);
    }

    #[test]
    fn schema_and_invalid_hierarchy_are_rejected() {
        let scene = base_scene();
        let json = scene.to_json().unwrap();
        let v2 = json.replace("ninocut.scene/v1", "ninocut.scene/v2");
        assert!(matches!(
            Scene::from_json(&v2),
            Err(SceneError::InvalidSchema { .. })
        ));

        let missing_parent = json!({
            "schema": "ninocut.scene/v1",
            "width": 100.0,
            "height": 100.0,
            "background": {"r": 0.0, "g": 0.0, "b": 0.0, "a": 1.0},
            "nodes": {
                "a": {"id": "a", "parent": "missing", "kind": "group"}
            },
            "roots": []
        });
        assert!(Scene::from_json(&missing_parent.to_string()).is_err());

        let duplicate_child = json!({
            "schema": "ninocut.scene/v1",
            "width": 100.0,
            "height": 100.0,
            "background": {"r": 0.0, "g": 0.0, "b": 0.0, "a": 1.0},
            "nodes": {
                "a": {"id": "a", "children": ["c"], "kind": "group"},
                "b": {"id": "b", "children": ["c"], "kind": "group"},
                "c": {"id": "c", "parent": "a", "kind": "group"}
            },
            "roots": ["a", "b"]
        });
        assert!(matches!(
            Scene::from_json(&duplicate_child.to_string()),
            Err(SceneError::DuplicateChild { .. })
        ));
    }

    #[test]
    fn cycles_are_rejected() {
        let cyclic = json!({
            "schema": "ninocut.scene/v1",
            "width": 100.0,
            "height": 100.0,
            "background": {"r": 0.0, "g": 0.0, "b": 0.0, "a": 1.0},
            "nodes": {
                "a": {"id": "a", "parent": "b", "children": ["b"], "kind": "group"},
                "b": {"id": "b", "parent": "a", "children": ["a"], "kind": "group"}
            },
            "roots": []
        });
        assert!(matches!(
            Scene::from_json(&cyclic.to_string()),
            Err(SceneError::Cycle { .. })
        ));
    }

    #[test]
    fn duplicate_json_node_keys_are_rejected() {
        let duplicate = r#"{
            "schema": "ninocut.scene/v1",
            "width": 100.0,
            "height": 100.0,
            "background": {"r": 0.0, "g": 0.0, "b": 0.0, "a": 1.0},
            "nodes": {
                "a": {"id": "a", "kind": "group"},
                "a": {"id": "a", "kind": "group"}
            },
            "roots": ["a"]
        }"#;
        let error = Scene::from_json(duplicate).unwrap_err();
        assert!(matches!(error, SceneError::Serialization { .. }));
        assert!(error.to_string().contains("duplicate"));
    }

    #[test]
    fn snapshots_restore_exact_state_and_verify_hashes() {
        let mut scene = tree_scene();
        scene
            .attach_animation(&id("rect"), opacity_clip("fade", Time::ZERO, time(1, 1)))
            .unwrap();
        let snapshot = scene.snapshot().unwrap();
        let original_hash = scene.content_hash().unwrap();

        scene.remove_subtree(&id("rect")).unwrap();
        assert_ne!(scene.content_hash().unwrap(), original_hash);

        scene.restore_snapshot(&snapshot).unwrap();
        assert_eq!(scene, *snapshot.scene());
        assert_eq!(scene.content_hash().unwrap(), original_hash);
        assert_eq!(snapshot.hash(), &original_hash);

        let json = serde_json::to_string(&snapshot).unwrap();
        let back: crate::SceneSnapshot = serde_json::from_str(&json).unwrap();
        assert_eq!(back.restore().unwrap(), scene);
    }

    #[test]
    fn snapshot_hash_mismatch_is_detected() {
        let scene = tree_scene();
        let snapshot = scene.snapshot().unwrap();
        let json = serde_json::to_string(&snapshot).unwrap();
        let tampered = json.replace("\"name\":\"rect\"", "\"name\":\"tampered\"");
        let back: crate::SceneSnapshot = serde_json::from_str(&tampered).unwrap();
        assert!(matches!(
            back.restore(),
            Err(SceneError::SnapshotHashMismatch { .. })
        ));
    }

    #[test]
    fn node_kinds_cover_all_supported_content() {
        let mut scene = base_scene();
        let kinds = vec![
            Node::group(id("group")),
            Node::rect(id("rect"), Vec2::new(10.0, 10.0)),
            Node::new(
                id("ellipse"),
                NodeKind::Ellipse {
                    radii: Vec2::new(5.0, 5.0),
                },
            ),
            Node::new(
                id("image"),
                NodeKind::image(AssetId::new("a.png").unwrap(), Vec2::new(10.0, 10.0)),
            ),
            Node::new(id("text"), NodeKind::text("hi")),
            Node::new(
                id("video"),
                NodeKind::video(AssetId::new("v.mp4").unwrap(), Vec2::new(10.0, 10.0)),
            ),
            Node::new(id("html"), NodeKind::html("<p>hi</p>", Vec2::new(10.0, 10.0))),
            Node::new(
                id("mesh"),
                NodeKind::mesh(AssetId::new("model.glb").unwrap()),
            ),
            Node::new(
                id("path"),
                NodeKind::path(vec![
                    crate::PathCommand::MoveTo {
                        to: Vec2::new(0.0, 0.0),
                    },
                    crate::PathCommand::LineTo {
                        to: Vec2::new(10.0, 10.0),
                    },
                ]),
            ),
        ];
        for node in kinds {
            scene.add_node(node).unwrap();
        }
        assert_eq!(scene.node_count(), 9);
        assert!(scene.validate().is_ok());
        let back = Scene::from_json(&scene.to_json().unwrap()).unwrap();
        assert_eq!(back, scene);
    }

    #[test]
    fn invalid_animation_clips_are_rejected() {
        let mut scene = tree_scene();
        let bad = AnimationClip {
            id: ClipId::new("bad").unwrap(),
            name: "Bad".to_owned(),
            start: Time::ZERO,
            duration: time(1, 1),
            channels: vec![AnimationChannel {
                path: PropertyPath::Opacity,
                keyframes: vec![],
                modifiers: vec![],
            }],
        };
        let error = scene.attach_animation(&id("rect"), bad).unwrap_err();
        assert!(matches!(
            error,
            SceneError::Animation(AnimError::EmptyKeyframes { .. })
        ));
        assert!(scene.animations_for(&id("rect")).is_empty());
    }

    #[test]
    fn metadata_is_optional_and_preserved() {
        let mut scene = base_scene();
        assert!(scene.metadata().is_none());
        let mut metadata = BTreeMap::new();
        metadata.insert("author".to_owned(), json!("agent"));
        scene.set_metadata(Some(metadata.clone()));
        assert_eq!(scene.metadata(), Some(&metadata));
        let back = Scene::from_json(&scene.to_json().unwrap()).unwrap();
        assert_eq!(back.metadata(), Some(&metadata));
    }

    #[test]
    fn frame_rate_type_is_available_for_animation_sampling() {
        let rate = FrameRate::new(30, 1).unwrap();
        assert_eq!(rate.frames_in(time(2, 1)), 60);
    }

    #[test]
    fn scene_bounds_union_multiple_roots() {
        let mut scene = base_scene();
        let mut first = Node::rect(id("first"), Vec2::new(10.0, 10.0));
        first.transform.position = Vec3::new(0.0, 0.0, 0.0);
        scene.add_node(first).unwrap();
        let mut second = Node::rect(id("second"), Vec2::new(10.0, 10.0));
        second.transform.position = Vec3::new(20.0, 30.0, 0.0);
        scene.add_node(second).unwrap();
        assert_eq!(
            scene.scene_bounds().unwrap().unwrap(),
            Rect::new(0.0, 0.0, 30.0, 40.0)
        );
    }

    #[test]
    fn legacy_scene_json_deserializes_and_reserializes_without_new_fields() {
        let legacy = json!({
            "schema": "ninocut.scene/v1",
            "width": 100.0,
            "height": 50.0,
            "background": {"r": 0.0, "g": 0.0, "b": 0.0, "a": 1.0},
            "nodes": {
                "rect": {
                    "id": "rect",
                    "name": "rect",
                    "children": [],
                    "transform": {"position": {"x": 0.0, "y": 0.0, "z": 0.0}, "rotation": {"x": 0.0, "y": 0.0, "z": 0.0}, "scale": {"x": 1.0, "y": 1.0, "z": 1.0}, "anchor": {"x": 0.0, "y": 0.0}},
                    "visible": true,
                    "opacity": 1.0,
                    "blend_mode": "normal",
                    "material": {"fill": {"r": 1.0, "g": 0.0, "b": 0.0, "a": 1.0}, "stroke": {"color": {"r": 1.0, "g": 1.0, "b": 1.0, "a": 1.0}, "width": 2.0}},
                    "effects": [{"type": "blur", "radius": 3.0}],
                    "kind": "rect",
                    "size": {"x": 10.0, "y": 10.0},
                    "corner_radii": {"top_left": 0.0, "top_right": 0.0, "bottom_right": 0.0, "bottom_left": 0.0}
                }
            },
            "roots": ["rect"],
            "animations": {}
        });
        let scene = Scene::from_json(&legacy.to_string()).unwrap();
        let serialized = scene.to_json().unwrap();
        assert!(!serialized.contains("masks"));
        assert!(!serialized.contains("fill_gradient"));
        assert!(!serialized.contains("stroke_gradient"));
        assert!(!serialized.contains("anchor_mode"));
        assert!(!serialized.contains("\"tags\""));
        assert!(!serialized.contains("future"));
        let back = Scene::from_json(&serialized).unwrap();
        assert_eq!(back, scene);
        assert_eq!(
            scene.content_hash().unwrap(),
            back.content_hash().unwrap()
        );

        let mut with_unknown = legacy.clone();
        with_unknown["future_top_level"] = json!({"kept_in_source_only": true});
        let loaded = Scene::from_json(&with_unknown.to_string()).unwrap();
        assert_eq!(loaded, scene);
    }

    #[test]
    fn semantic_tags_round_trip_deterministically_and_reject_invalid_load() {
        let untagged = tree_scene();
        let untagged_json = untagged.to_json().unwrap();
        assert!(!untagged_json.contains("\"tags\""));
        let untagged_hash = untagged.content_hash_hex().unwrap();
        let untagged_round_trip = Scene::from_json(&untagged_json).unwrap();
        assert_eq!(untagged_round_trip.content_hash_hex().unwrap(), untagged_hash);

        let mut tagged = untagged.clone();
        tagged
            .update_node(&id("rect"), |node| {
                node.tags = vec![
                    "hero".to_owned(),
                    "camera.primary".to_owned(),
                    "audio.voiceover".to_owned(),
                ];
                Ok(())
            })
            .unwrap();
        let tagged_json = tagged.to_json().unwrap();
        let document: serde_json::Value = serde_json::from_str(&tagged_json).unwrap();
        assert_eq!(
            document["nodes"]["rect"]["tags"],
            json!(["hero", "camera.primary", "audio.voiceover"])
        );
        assert!(document["nodes"]["root"].get("tags").is_none());
        let tagged_round_trip = Scene::from_json(&tagged_json).unwrap();
        assert_eq!(tagged_round_trip, tagged);
        assert_eq!(tagged_round_trip.to_json().unwrap(), tagged_json);
        assert_ne!(tagged.content_hash_hex().unwrap(), untagged_hash);

        let mut bad = document.clone();
        bad["nodes"]["rect"]["tags"] = json!(["Hero"]);
        let error = Scene::from_json(&bad.to_string()).unwrap_err();
        assert!(matches!(error, SceneError::InvalidNode { .. }));
        assert!(error.to_string().contains("tags[0]"));

        let mut duplicate = document;
        duplicate["nodes"]["rect"]["tags"] = json!(["hero", "hero"]);
        let error = Scene::from_json(&duplicate.to_string()).unwrap_err();
        assert!(error.to_string().contains("tags[1]: duplicate tag"));
    }

    #[test]
    fn pivot_world_bounds_cover_rect_text_path_and_group() {
        let mut scene = base_scene();
        let mut rect = Node::rect(id("rect"), Vec2::new(100.0, 50.0));
        rect.anchor_mode = AnchorMode::Pivot;
        rect.transform.anchor = Vec2::new(0.5, 0.5);
        rect.transform.position = Vec3::new(200.0, 100.0, 0.0);
        scene.add_node(rect).unwrap();
        assert_eq!(
            scene.world_bounds(&id("rect")).unwrap().unwrap(),
            Rect::new(150.0, 75.0, 100.0, 50.0)
        );

        let mut rotated = Node::rect(id("rotated"), Vec2::new(100.0, 50.0));
        rotated.anchor_mode = AnchorMode::Pivot;
        rotated.transform.anchor = Vec2::new(0.5, 0.5);
        rotated.transform.position = Vec3::new(200.0, 100.0, 0.0);
        rotated.transform.rotation = Vec3::new(0.0, 0.0, 90.0);
        scene.add_node(rotated).unwrap();
        let bounds = scene.world_bounds(&id("rotated")).unwrap().unwrap();
        assert!((bounds.x - 175.0).abs() < 1.0e-4, "x {}", bounds.x);
        assert!((bounds.y - 50.0).abs() < 1.0e-4, "y {}", bounds.y);
        assert!((bounds.width - 50.0).abs() < 1.0e-4);
        assert!((bounds.height - 100.0).abs() < 1.0e-4);

        let mut scaled = Node::rect(id("scaled"), Vec2::new(100.0, 50.0));
        scaled.anchor_mode = AnchorMode::Pivot;
        scaled.transform.anchor = Vec2::new(0.5, 0.5);
        scaled.transform.scale = Vec3::new(2.0, 0.5, 1.0);
        scene.add_node(scaled).unwrap();
        assert_eq!(
            scene.world_bounds(&id("scaled")).unwrap().unwrap(),
            Rect::new(-100.0, -12.5, 200.0, 25.0)
        );

        let mut text = Node::new(
            id("text"),
            NodeKind::Text {
                content: "hello".to_owned(),
                style: crate::TextStyle::default(),
                box_size: Some(crate::TextBoxSize::Fixed(Vec2::new(200.0, 40.0))),
            },
        );
        text.anchor_mode = AnchorMode::Pivot;
        text.transform.anchor = Vec2::new(0.5, 1.0);
        text.transform.position = Vec3::new(100.0, 100.0, 0.0);
        scene.add_node(text).unwrap();
        assert_eq!(
            scene.world_bounds(&id("text")).unwrap().unwrap(),
            Rect::new(0.0, 60.0, 200.0, 40.0)
        );

        let mut path = Node::new(
            id("path"),
            NodeKind::path(vec![
                crate::PathCommand::MoveTo {
                    to: Vec2::new(-10.0, 5.0),
                },
                crate::PathCommand::LineTo {
                    to: Vec2::new(10.0, 15.0),
                },
            ]),
        );
        path.anchor_mode = AnchorMode::Pivot;
        path.transform.anchor = Vec2::new(0.5, 0.5);
        path.transform.position = Vec3::new(100.0, 100.0, 0.0);
        scene.add_node(path).unwrap();
        assert_eq!(
            scene.world_bounds(&id("path")).unwrap().unwrap(),
            Rect::new(90.0, 95.0, 20.0, 10.0)
        );

        let mut group = Node::group(id("group"));
        group.anchor_mode = AnchorMode::Pivot;
        group.transform.anchor = Vec2::new(0.5, 0.5);
        group.transform.position = Vec3::new(300.0, 200.0, 0.0);
        group.transform.rotation = Vec3::new(0.0, 0.0, 90.0);
        group.transform.scale = Vec3::new(2.0, 1.0, 1.0);
        scene.add_node(group).unwrap();
        let mut child = Node::rect(id("child"), Vec2::new(20.0, 10.0));
        child.anchor_mode = AnchorMode::Pivot;
        child.parent = Some(id("group"));
        child.transform.anchor = Vec2::new(0.5, 0.5);
        child.transform.position = Vec3::new(10.0, 0.0, 0.0);
        scene.add_node(child).unwrap();
        let child_bounds = scene.world_bounds(&id("child")).unwrap().unwrap();
        assert!((child_bounds.x - 295.0).abs() < 1.0e-4, "x {}", child_bounds.x);
        assert!((child_bounds.y - 200.0).abs() < 1.0e-4, "y {}", child_bounds.y);
        assert!((child_bounds.width - 10.0).abs() < 1.0e-4);
        assert!((child_bounds.height - 40.0).abs() < 1.0e-4);
    }

    #[test]
    fn adjustment_layers_round_trip_change_hash_and_reject_children() {
        let mut scene = base_scene();
        let rect_id = id("rect");
        scene
            .add_node(Node::rect(rect_id.clone(), Vec2::new(10.0, 10.0)))
            .unwrap();
        let plain_hash = scene.content_hash().unwrap();

        let grade_id = id("grade");
        scene
            .add_node(Node::adjustment_group(grade_id.clone()))
            .unwrap();
        let adjusted_hash = scene.content_hash().unwrap();
        assert_ne!(plain_hash, adjusted_hash);
        let json = scene.to_json().unwrap();
        let document: serde_json::Value = serde_json::from_str(&json).unwrap();
        assert_eq!(
            document["nodes"]["grade"]["adjustment"],
            serde_json::json!(true)
        );
        assert!(document["nodes"]["rect"].get("adjustment").is_none());
        let back = Scene::from_json(&json).unwrap();
        assert_eq!(back, scene);
        assert!(back.node(&grade_id).unwrap().adjustment);
        assert_eq!(back.content_hash().unwrap(), adjusted_hash);

        let mut child = Node::rect(id("child"), Vec2::new(4.0, 4.0));
        child.parent = Some(grade_id.clone());
        let error = scene.add_node(child).unwrap_err();
        assert!(matches!(error, SceneError::InvalidNode { .. }));
        assert!(scene.node(&id("child")).is_none());

        let error = scene
            .reparent(&rect_id, Some(&grade_id), None)
            .unwrap_err();
        assert!(matches!(error, SceneError::InvalidNode { .. }));
        assert!(scene.roots().contains(&rect_id));
        assert!(scene.children(&grade_id).unwrap().is_empty());

        let mut bad_rect = Node::rect(id("bad"), Vec2::new(4.0, 4.0));
        bad_rect.adjustment = true;
        let mut bad_scene = base_scene();
        bad_scene.nodes.insert(id("bad"), bad_rect.clone());
        bad_scene.roots.push(id("bad"));
        let bad_json = serde_json::to_string(&bad_scene).unwrap();
        assert!(matches!(
            Scene::from_json(&bad_json),
            Err(SceneError::InvalidNode { .. })
        ));
    }

    #[test]
    fn masks_and_paths_change_content_hash_and_round_trip() {
        let mut scene = tree_scene();
        let base_hash = scene.content_hash().unwrap();
        scene
            .update_node(&id("rect"), |node| {
                node.masks.push(crate::Mask::new(
                    crate::MaskId::new("focus").unwrap(),
                    crate::MaskShape::Ellipse {
                        center: Vec2::new(50.0, 25.0),
                        radii: Vec2::new(20.0, 10.0),
                    },
                ));
                Ok(())
            })
            .unwrap();
        assert_ne!(scene.content_hash().unwrap(), base_hash);
        let json = scene.to_json().unwrap();
        assert!(json.contains("\"masks\""));
        let back = Scene::from_json(&json).unwrap();
        assert_eq!(back, scene);

        let mut gradient = scene.clone();
        gradient
            .update_node(&id("rect"), |node| {
                node.material.fill = None;
                node.material.fill_gradient = Some(crate::Gradient::linear(
                    90.0,
                    vec![
                        crate::GradientStop {
                            color: Color::new(1.0, 0.0, 0.0, 1.0),
                            position: Some(0.0),
                        },
                        crate::GradientStop {
                            color: Color::new(0.0, 0.0, 1.0, 1.0),
                            position: Some(1.0),
                        },
                    ],
                ));
                Ok(())
            })
            .unwrap();
        let json = gradient.to_json().unwrap();
        assert!(json.contains("\"fill_gradient\""));
        assert_eq!(Scene::from_json(&json).unwrap(), gradient);
    }

    #[test]
    fn track_mattes_round_trip_and_change_content_hash() {
        let mut scene = tree_scene();
        let base_json = scene.to_json().unwrap();
        assert!(!base_json.contains("track_matte"));
        let base_hash = scene.content_hash().unwrap();

        let mut matte = Node::rect(id("matte"), Vec2::new(12.0, 12.0));
        matte.parent = Some(id("root"));
        scene.add_node(matte).unwrap();
        scene
            .update_node(&id("rect"), |node| {
                node.track_matte = Some(TrackMatte::with_mode(
                    id("matte"),
                    TrackMatteMode::LumaInverted,
                ));
                Ok(())
            })
            .unwrap();
        scene.validate().unwrap();
        assert_ne!(scene.content_hash().unwrap(), base_hash);

        let json = scene.to_json().unwrap();
        assert!(json.contains("\"track_matte\""));
        let value: serde_json::Value = serde_json::from_str(&json).unwrap();
        assert_eq!(
            value["nodes"]["rect"]["track_matte"],
            json!({ "layer": "matte", "mode": "luma_inverted" })
        );
        let back = Scene::from_json(&json).unwrap();
        assert_eq!(back, scene);
        assert_eq!(back.content_hash().unwrap(), scene.content_hash().unwrap());

        let mut alpha = scene.clone();
        alpha
            .update_node(&id("rect"), |node| {
                node.track_matte = Some(TrackMatte::new(id("matte")));
                Ok(())
            })
            .unwrap();
        assert_ne!(alpha.content_hash().unwrap(), scene.content_hash().unwrap());
        let value: serde_json::Value = serde_json::from_str(&alpha.to_json().unwrap()).unwrap();
        assert_eq!(value["nodes"]["rect"]["track_matte"]["mode"], "alpha");
    }

    #[test]
    fn track_matte_references_reject_missing_self_non_sibling_and_cycles() {
        let mut scene = tree_scene();
        scene
            .update_node(&id("rect"), |node| {
                node.track_matte = Some(TrackMatte::new(id("missing")));
                Ok(())
            })
            .unwrap();
        assert!(matches!(
            scene.validate(),
            Err(SceneError::TrackMatteMissing { .. })
        ));

        let self_error = scene
            .update_node(&id("rect"), |node| {
                node.track_matte = Some(TrackMatte::new(id("rect")));
                Ok(())
            })
            .unwrap_err();
        assert!(matches!(self_error, SceneError::TrackMatteSelf { .. }));

        // child is not a sibling of rect (child.parent == rect).
        scene
            .update_node(&id("rect"), |node| {
                node.track_matte = Some(TrackMatte::new(id("child")));
                Ok(())
            })
            .unwrap();
        assert!(matches!(
            scene.validate(),
            Err(SceneError::TrackMatteNotSibling { .. })
        ));

        let mut nested = tree_scene();
        let mut target = Node::rect(id("target"), Vec2::new(10.0, 10.0));
        target.parent = Some(id("root"));
        let mut matte = Node::rect(id("matte"), Vec2::new(10.0, 10.0));
        matte.parent = Some(id("root"));
        nested.add_node(target).unwrap();
        nested.add_node(matte).unwrap();
        nested
            .update_node(&id("target"), |node| {
                node.track_matte = Some(TrackMatte::with_mode(
                    id("matte"),
                    TrackMatteMode::Luma,
                ));
                Ok(())
            })
            .unwrap();
        nested.validate().unwrap();

        let mut chain = nested.clone();
        chain
            .update_node(&id("matte"), |node| {
                node.track_matte = Some(TrackMatte::new(id("rect")));
                Ok(())
            })
            .unwrap();
        chain.validate().unwrap();

        chain
            .update_node(&id("rect"), |node| {
                node.track_matte = Some(TrackMatte::new(id("target")));
                Ok(())
            })
            .unwrap();
        assert!(matches!(
            chain.validate(),
            Err(SceneError::TrackMatteCycle { .. })
        ));
    }
}
#[cfg(test)]
mod motion_blur_tests {
    use super::*;
    use ninocut_core::{Color, NodeId, Vec2};
    use serde_json::{json, Value};

    fn scene_with_rect() -> Scene {
        let mut scene = Scene::new(16.0, 16.0, Color::BLACK).unwrap();
        let mut node = Node::rect(NodeId::new("mover").unwrap(), Vec2::new(4.0, 4.0));
        node.material.fill = Some(Color::from_srgba8(255, 0, 0, 255));
        scene.add_node(node).unwrap();
        scene
    }

    #[test]
    fn motion_blur_is_omitted_by_default_and_keeps_legacy_hash() {
        let scene = scene_with_rect();
        assert_eq!(scene.motion_blur(), None);
        assert_eq!(
            scene.effective_motion_blur(),
            MotionBlurSettings::default()
        );
        let serialized = scene.to_json().unwrap();
        assert!(!serialized.contains("motion_blur"));
        let round_trip = Scene::from_json(&serialized).unwrap();
        assert_eq!(
            round_trip.content_hash_hex().unwrap(),
            scene.content_hash_hex().unwrap()
        );
    }

    #[test]
    fn scene_motion_blur_round_trips_and_changes_content_hash() {
        let mut scene = scene_with_rect();
        let base_hash = scene.content_hash_hex().unwrap();
        let settings = MotionBlurSettings {
            enabled: true,
            shutter_angle_degrees: 90.0,
            samples: 4,
        };
        scene.set_motion_blur(Some(settings)).unwrap();
        assert_eq!(scene.motion_blur(), Some(settings));
        assert_eq!(scene.effective_motion_blur(), settings);
        assert_ne!(scene.content_hash_hex().unwrap(), base_hash);

        let document: Value = serde_json::from_str(&scene.to_json().unwrap()).unwrap();
        assert_eq!(document["motion_blur"]["enabled"], json!(true));
        assert_eq!(
            document["motion_blur"]["shutter_angle_degrees"].as_f64(),
            Some(90.0)
        );
        assert_eq!(document["motion_blur"]["samples"], json!(4));
        let round_trip = Scene::from_json(&scene.to_json().unwrap()).unwrap();
        assert_eq!(round_trip, scene);
        assert_eq!(
            round_trip.content_hash_hex().unwrap(),
            scene.content_hash_hex().unwrap()
        );

        scene.set_motion_blur(None).unwrap();
        assert_eq!(scene.content_hash_hex().unwrap(), base_hash);
        assert!(!scene.to_json().unwrap().contains("motion_blur"));
    }

    #[test]
    fn node_motion_blur_is_optional_and_serialized_only_when_set() {
        let mut scene = scene_with_rect();
        let serialized: Value = serde_json::from_str(&scene.to_json().unwrap()).unwrap();
        assert!(serialized["nodes"]["mover"].get("motion_blur").is_none());

        scene
            .update_node(&NodeId::new("mover").unwrap(), |node| {
                node.motion_blur = Some(false);
                Ok(())
            })
            .unwrap();
        let serialized: Value = serde_json::from_str(&scene.to_json().unwrap()).unwrap();
        assert_eq!(serialized["nodes"]["mover"]["motion_blur"], json!(false));
        let round_trip = Scene::from_json(&scene.to_json().unwrap()).unwrap();
        assert_eq!(
            round_trip.node(&NodeId::new("mover").unwrap()).unwrap().motion_blur,
            Some(false)
        );
    }

    #[test]
    fn invalid_motion_blur_settings_are_rejected_and_defaults_fill_missing_fields() {
        let mut scene = Scene::new(16.0, 16.0, Color::BLACK).unwrap();
        let invalid = [
            MotionBlurSettings {
                enabled: true,
                shutter_angle_degrees: -1.0,
                samples: 4,
            },
            MotionBlurSettings {
                enabled: true,
                shutter_angle_degrees: 360.5,
                samples: 4,
            },
            MotionBlurSettings {
                enabled: true,
                shutter_angle_degrees: f32::NAN,
                samples: 4,
            },
            MotionBlurSettings {
                enabled: true,
                shutter_angle_degrees: 180.0,
                samples: 0,
            },
            MotionBlurSettings {
                enabled: true,
                shutter_angle_degrees: 180.0,
                samples: 33,
            },
        ];
        for settings in invalid {
            assert!(matches!(
                scene.set_motion_blur(Some(settings)),
                Err(SceneError::InvalidMotionBlur { .. })
            ));
            assert_eq!(scene.motion_blur(), None);
        }

        let mut document: Value = serde_json::from_str(&scene.to_json().unwrap()).unwrap();
        document["motion_blur"] = json!({
            "enabled": true,
            "shutter_angle_degrees": 361.0,
            "samples": 4
        });
        let error = Scene::from_json(&document.to_string()).unwrap_err();
        assert!(matches!(error, SceneError::InvalidMotionBlur { .. }));
        assert!(error.to_string().contains("shutter_angle_degrees"));

        document["motion_blur"] = json!({
            "enabled": true,
            "shutter_angle_degrees": 180.0,
            "samples": 0
        });
        let error = Scene::from_json(&document.to_string()).unwrap_err();
        assert!(matches!(error, SceneError::InvalidMotionBlur { .. }));
        assert!(error.to_string().contains("samples"));

        document["motion_blur"] = json!({"enabled": true});
        let loaded = Scene::from_json(&document.to_string()).unwrap();
        assert_eq!(
            loaded.motion_blur(),
            Some(MotionBlurSettings {
                enabled: true,
                shutter_angle_degrees: 180.0,
                samples: 8,
            })
        );
    }
}
