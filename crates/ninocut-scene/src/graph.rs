//! Shared hierarchy validation and traversal for scenes and precompositions.

use std::collections::{BTreeMap, BTreeSet};

use ninocut_anim::AnimationClip;
use ninocut_core::NodeId;

use crate::{Node, SceneError};

pub(crate) fn validate_graph(
    nodes: &BTreeMap<NodeId, Node>,
    roots: &[NodeId],
    animations: &BTreeMap<NodeId, Vec<AnimationClip>>,
) -> Result<(), SceneError> {
    for (key, node) in nodes {
        if key != &node.id {
            return Err(SceneError::NodeIdMismatch {
                key: key.clone(),
                node: node.id.clone(),
            });
        }
        NodeId::new(key.as_str()).map_err(|error| SceneError::InvalidNode {
            id: key.clone(),
            reason: error.to_string(),
        })?;
        node.validate()?;
    }

    let mut root_set = BTreeSet::new();
    for root in roots {
        if !root_set.insert(root.clone()) {
            return Err(SceneError::DuplicateRoot { id: root.clone() });
        }
        let node = nodes
            .get(root)
            .ok_or_else(|| SceneError::MissingNode { id: root.clone() })?;
        if let Some(parent) = &node.parent {
            return Err(SceneError::RootHasParent {
                id: root.clone(),
                parent: parent.clone(),
            });
        }
    }

    let mut child_set = BTreeSet::new();
    for (id, node) in nodes {
        for child in &node.children {
            let child_node = nodes
                .get(child)
                .ok_or_else(|| SceneError::MissingNode { id: child.clone() })?;
            if !child_set.insert(child.clone()) {
                return Err(SceneError::DuplicateChild {
                    parent: id.clone(),
                    id: child.clone(),
                });
            }
            if child_node.parent.as_ref() != Some(id) {
                return Err(SceneError::ParentMismatch {
                    id: child.clone(),
                    expected: Some(id.clone()),
                    found: child_node.parent.clone(),
                });
            }
        }
    }

    for (id, node) in nodes {
        match &node.parent {
            Some(parent) => {
                if !nodes.contains_key(parent) {
                    return Err(SceneError::MissingParent {
                        id: id.clone(),
                        parent: parent.clone(),
                    });
                }
                if !child_set.contains(id) {
                    return Err(SceneError::UnlistedChild {
                        parent: parent.clone(),
                        id: id.clone(),
                    });
                }
            }
            None => {
                if !root_set.contains(id) {
                    return Err(SceneError::NodeNotRoot { id: id.clone() });
                }
            }
        }
    }

    let visited: BTreeSet<NodeId> = preorder(nodes, roots).into_iter().collect();
    if visited.len() != nodes.len() {
        for id in nodes.keys() {
            if !visited.contains(id) {
                return Err(SceneError::Cycle { id: id.clone() });
            }
        }
    }

    for (id, node) in nodes {
        let Some(track_matte) = &node.track_matte else {
            continue;
        };
        if &track_matte.layer == id {
            return Err(SceneError::TrackMatteSelf { id: id.clone() });
        }
        let Some(matte_node) = nodes.get(&track_matte.layer) else {
            return Err(SceneError::TrackMatteMissing {
                id: id.clone(),
                layer: track_matte.layer.clone(),
            });
        };
        if matte_node.parent != node.parent {
            return Err(SceneError::TrackMatteNotSibling {
                id: id.clone(),
                layer: track_matte.layer.clone(),
            });
        }
    }
    for start in nodes.keys() {
        let mut visited = BTreeSet::new();
        let mut current = Some(start.clone());
        while let Some(candidate) = current {
            if !visited.insert(candidate.clone()) {
                return Err(SceneError::TrackMatteCycle { id: candidate });
            }
            current = nodes
                .get(&candidate)
                .and_then(|node| node.track_matte.as_ref())
                .map(|track_matte| track_matte.layer.clone());
        }
    }

    for (node_id, clips) in animations {
        if !nodes.contains_key(node_id) {
            return Err(SceneError::MissingNode {
                id: node_id.clone(),
            });
        }
        let mut clip_ids = BTreeSet::new();
        for clip in clips {
            clip.validate()?;
            if !clip_ids.insert(clip.id.clone()) {
                return Err(SceneError::DuplicateAnimation {
                    node: node_id.clone(),
                    clip: clip.id.clone(),
                });
            }
        }
    }
    Ok(())
}

pub(crate) fn preorder(
    nodes: &BTreeMap<NodeId, Node>,
    roots: &[NodeId],
) -> Vec<NodeId> {
    let mut result = Vec::with_capacity(nodes.len());
    let mut visited = BTreeSet::new();
    let mut stack: Vec<NodeId> = roots.iter().rev().cloned().collect();
    while let Some(id) = stack.pop() {
        if !visited.insert(id.clone()) {
            continue;
        }
        result.push(id.clone());
        if let Some(node) = nodes.get(&id) {
            for child in node.children.iter().rev() {
                stack.push(child.clone());
            }
        }
    }
    result
}
