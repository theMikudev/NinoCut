//! Reusable precomposition definitions, time remapping, and scoped node ids.

use std::cmp::Ordering;
use std::collections::BTreeMap;

use ninocut_anim::{AnimationClip, AnimationSample};
use ninocut_core::{Color, NodeId, PrecompId, Rect, Time};
use serde::{Deserialize, Serialize};

use crate::graph;
use crate::{validate, Node, SceneError};

/// Maximum nesting depth of precomposition instances (definition -> nested
/// definition). Keeps validation and rendering bounded on untrusted input.
pub const MAX_PRECOMP_DEPTH: usize = 32;
/// Maximum number of keyframes in a precomposition time remap.
pub const MAX_TIME_REMAP_KEYFRAMES: usize = 1024;

const MAX_SCOPED_ID_LEN: usize = 128;

/// One piecewise-linear time remap keyframe in seconds.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TimeRemapKeyframe {
    /// Input local time at which this key applies.
    pub at: Time,
    /// Output local time returned for this input time.
    pub value: Time,
}

/// Piecewise-linear mapping from pre-scale local time to definition time.
///
/// Inputs before the first key clamp to the first value, inputs after the
/// last key clamp to the last value, and inputs between keys interpolate
/// linearly using exact rational arithmetic. A single key holds a constant
/// local time (freeze frame).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TimeRemap {
    pub keyframes: Vec<TimeRemapKeyframe>,
}

fn gcd_u128(mut left: u128, mut right: u128) -> u128 {
    while right != 0 {
        let remainder = left % right;
        left = right;
        right = remainder;
    }
    left.max(1)
}

fn rational_time(numerator: i128, denominator: i128) -> Option<Time> {
    if denominator == 0 {
        return None;
    }
    let (numerator, denominator) = if denominator < 0 {
        (numerator.checked_neg()?, -denominator)
    } else {
        (numerator, denominator)
    };
    if numerator == 0 {
        return Some(Time::ZERO);
    }
    let divisor = i128::try_from(gcd_u128(
        numerator.unsigned_abs(),
        denominator.unsigned_abs(),
    ))
    .ok()?;
    let numerator = i64::try_from(numerator.checked_div(divisor)?).ok()?;
    let denominator = i64::try_from(denominator.checked_div(divisor)?).ok()?;
    Time::new(numerator, denominator).ok()
}

fn compare_time(left: Time, right: Time) -> Option<Ordering> {
    if left.denominator <= 0 || right.denominator <= 0 {
        return None;
    }
    let left_cross = i128::from(left.numerator).checked_mul(i128::from(right.denominator))?;
    let right_cross = i128::from(right.numerator).checked_mul(i128::from(left.denominator))?;
    Some(left_cross.cmp(&right_cross))
}

fn time_difference(left: Time, right: Time) -> Option<(i128, i128)> {
    if left.denominator <= 0 || right.denominator <= 0 {
        return None;
    }
    let numerator = i128::from(left.numerator)
        .checked_mul(i128::from(right.denominator))?
        .checked_sub(
            i128::from(right.numerator).checked_mul(i128::from(left.denominator))?,
        )?;
    let denominator = i128::from(left.denominator).checked_mul(i128::from(right.denominator))?;
    Some((numerator, denominator))
}

impl TimeRemap {
    /// Validate keyframe times, strictly increasing input times, and bounds.
    pub fn validate(&self) -> Result<(), String> {
        if self.keyframes.is_empty() {
            return Err("time_remap requires at least one keyframe".to_owned());
        }
        if self.keyframes.len() > MAX_TIME_REMAP_KEYFRAMES {
            return Err(format!(
                "time_remap has {} keyframes; the maximum is {MAX_TIME_REMAP_KEYFRAMES}",
                self.keyframes.len()
            ));
        }
        for (index, keyframe) in self.keyframes.iter().enumerate() {
            if keyframe.at.denominator <= 0 || keyframe.value.denominator <= 0 {
                return Err(format!(
                    "time_remap keyframe {index} must have positive denominators"
                ));
            }
            if index > 0 {
                let previous = &self.keyframes[index - 1];
                match compare_time(previous.at, keyframe.at) {
                    Some(Ordering::Less) => {}
                    _ => {
                        return Err(
                            "time_remap keyframes must be ordered by strictly increasing at time"
                                .to_owned(),
                        );
                    }
                }
            }
        }
        Ok(())
    }

    /// Apply this remap to an input time using exact rational linear
    /// interpolation. Returns None for malformed or overflowing values.
    #[must_use]
    pub fn apply(&self, input: Time) -> Option<Time> {
        let first = self.keyframes.first()?;
        if compare_time(input, first.at)? != Ordering::Greater {
            return Some(first.value);
        }
        let last = self.keyframes.last()?;
        if compare_time(input, last.at)? != Ordering::Less {
            return Some(last.value);
        }
        for pair in self.keyframes.windows(2) {
            let start = &pair[0];
            let end = &pair[1];
            if compare_time(input, end.at)? == Ordering::Greater {
                continue;
            }
            let (delta_time_n, delta_time_d) = time_difference(input, start.at)?;
            let (delta_value_n, delta_value_d) = time_difference(end.value, start.value)?;
            let (span_n, span_d) = time_difference(end.at, start.at)?;
            if span_n == 0 {
                return Some(start.value);
            }
            let fraction_n = delta_time_n
                .checked_mul(delta_value_n)?
                .checked_mul(span_d)?;
            let fraction_d = delta_time_d
                .checked_mul(delta_value_d)?
                .checked_mul(span_n)?;
            if fraction_d == 0 {
                return None;
            }
            let (fraction_n, fraction_d) = if fraction_d < 0 {
                (fraction_n.checked_neg()?, fraction_d.checked_neg()?)
            } else {
                (fraction_n, fraction_d)
            };
            let total_n = i128::from(start.value.numerator)
                .checked_mul(fraction_d)?
                .checked_add(
                    fraction_n.checked_mul(i128::from(start.value.denominator))?,
                )?;
            let total_d = i128::from(start.value.denominator).checked_mul(fraction_d)?;
            return rational_time(total_n, total_d);
        }
        Some(last.value)
    }
}

/// Map a parent-scope time to a precomposition instance's local time.
///
/// Exact rational semantics: `local = remap((parent - time_offset) * time_scale)`
/// where `time_scale` is a rational factor (`Time { numerator, denominator }`)
/// and `remap` is the optional piecewise-linear time remap. Returns None for
/// malformed denominators or values that overflow exact rational storage.
#[must_use]
pub fn precomp_local_time(
    parent: Time,
    time_offset: Time,
    time_scale: Time,
    remap: Option<&TimeRemap>,
) -> Option<Time> {
    if parent.denominator <= 0 || time_offset.denominator <= 0 || time_scale.denominator <= 0 {
        return None;
    }
    let (difference_n, difference_d) = time_difference(parent, time_offset)?;
    let scaled_n = difference_n.checked_mul(i128::from(time_scale.numerator))?;
    let scaled_d = difference_d.checked_mul(i128::from(time_scale.denominator))?;
    let local = rational_time(scaled_n, scaled_d)?;
    match remap {
        Some(remap) => remap.apply(local),
        None => Some(local),
    }
}

fn fnv1a64(bytes: &[u8]) -> u64 {
    let mut hash = 1_469_598_103_934_665_603u64;
    for byte in bytes {
        hash ^= u64::from(*byte);
        hash = hash.wrapping_mul(1_099_511_628_211u64);
    }
    hash
}

/// Derive a deterministic scoped display id for a node rendered inside a
/// precomposition instance.
///
/// The id is `scope:child` when it fits in 128 bytes. Longer paths keep a
/// prefix and append a stable FNV-1a 64-bit hash suffix. The result depends
/// only on the instance path and child id, never on sibling order, timing, or
/// map iteration order.
#[must_use]
pub fn scope_node_id(scope: &NodeId, child: &NodeId) -> NodeId {
    let mut full = String::with_capacity(scope.as_str().len() + 1 + child.as_str().len());
    full.push_str(scope.as_str());
    full.push(':');
    full.push_str(child.as_str());
    let candidate = if full.len() <= MAX_SCOPED_ID_LEN {
        full
    } else {
        let suffix = format!("-{:016x}", fnv1a64(full.as_bytes()));
        let keep = MAX_SCOPED_ID_LEN.saturating_sub(suffix.len());
        let prefix: String = full.chars().take(keep).collect();
        format!("{prefix}{suffix}")
    };
    NodeId::new(candidate).unwrap_or_else(|_| child.clone())
}

/// A reusable precomposition definition: its own nodes, roots, and animation
/// clips, keyed in the scene by a stable `PrecompId`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PrecompDefinition {
    #[serde(default)]
    pub name: String,
    pub width: f32,
    pub height: f32,
    pub background: Color,
    #[serde(default, with = "crate::unique_map")]
    pub nodes: BTreeMap<NodeId, Node>,
    #[serde(default)]
    pub roots: Vec<NodeId>,
    #[serde(default, with = "crate::unique_map")]
    pub animations: BTreeMap<NodeId, Vec<AnimationClip>>,
}

impl PrecompDefinition {
    /// Create an empty definition with validated dimensions and background.
    pub fn new(width: f32, height: f32, background: Color) -> Result<Self, SceneError> {
        validate::dimension(width, "precomp width")?;
        validate::dimension(height, "precomp height")?;
        validate::color(background, "precomp background")?;
        Ok(Self {
            name: String::new(),
            width,
            height,
            background,
            nodes: BTreeMap::new(),
            roots: Vec::new(),
            animations: BTreeMap::new(),
        })
    }

    /// Validate dimensions, background, node hierarchy, and animation clips.
    ///
    /// Nested precomposition references and cycles are validated by
    /// [`Scene::validate`](crate::Scene::validate), which owns the definition
    /// map.
    pub fn validate(&self) -> Result<(), SceneError> {
        validate::dimension(self.width, "precomp width")?;
        validate::dimension(self.height, "precomp height")?;
        validate::color(self.background, "precomp background")?;
        graph::validate_graph(&self.nodes, &self.roots, &self.animations)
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
            if !self.nodes.contains_key(parent) {
                return Err(SceneError::MissingParent {
                    id: id.clone(),
                    parent: parent.clone(),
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

    /// Deterministic pre-order traversal of every root.
    #[must_use]
    pub fn preorder(&self) -> Vec<NodeId> {
        graph::preorder(&self.nodes, &self.roots)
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

    /// Merge every clip attached to the node that is active at `time`.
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
    pub fn evaluate_animations(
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

    pub fn to_json(&self) -> Result<String, SceneError> {
        self.validate()?;
        serde_json::to_string(self).map_err(|error| SceneError::Serialization {
            message: error.to_string(),
        })
    }

    pub fn from_json(json: &str) -> Result<Self, SceneError> {
        let definition: Self =
            serde_json::from_str(json).map_err(|error| SceneError::Serialization {
                message: error.to_string(),
            })?;
        definition.validate()?;
        Ok(definition)
    }

    /// Definition-local bounds of the definition canvas.
    #[must_use]
    pub fn bounds(&self) -> Rect {
        Rect::new(0.0, 0.0, self.width, self.height)
    }

    /// True when a node in this definition is an instance of `id`.
    #[must_use]
    pub(crate) fn references_precomp(&self, id: &PrecompId) -> bool {
        self.nodes.values().any(|node| {
            matches!(&node.kind, crate::NodeKind::Precomp { precomp, .. } if precomp == id)
        })
    }
}

#[cfg(test)]
mod tests {
    use ninocut_anim::{AnimationChannel, AnimationClip, ClipId, Keyframe, PropertyPath, AnimValue};
    use ninocut_core::{Color, NodeId, PrecompId, Time, Vec2, Vec3};

    use super::{
        precomp_local_time, scope_node_id, PrecompDefinition, TimeRemap, TimeRemapKeyframe,
        MAX_PRECOMP_DEPTH,
    };
    use crate::{Node, NodeKind, Scene, SceneError};

    fn id(value: &str) -> NodeId {
        NodeId::new(value).expect("node id")
    }

    fn pid(value: &str) -> PrecompId {
        PrecompId::new(value).expect("precomp id")
    }

    fn time(numerator: i64, denominator: i64) -> Time {
        Time::new(numerator, denominator).expect("time")
    }

    fn red() -> Color {
        Color::from_srgba8(255, 0, 0, 255)
    }

    fn rect(id_value: &str, size: Vec2, fill: Color) -> Node {
        let mut node = Node::rect(id(id_value), size);
        node.material.fill = Some(fill);
        node
    }

    fn opacity_clip(name: &str, duration: Time) -> AnimationClip {
        let channel = AnimationChannel::new(
            PropertyPath::Opacity,
            vec![
                Keyframe::new(Time::ZERO, AnimValue::scalar(0.0)),
                Keyframe::new(duration, AnimValue::scalar(1.0)),
            ],
        )
        .expect("channel");
        let mut clip = AnimationClip::new(ClipId::new(name).expect("clip id"), name, duration)
            .expect("clip");
        clip.add_channel(channel).expect("channel");
        clip
    }

    fn definition_with_rect(width: f32, height: f32) -> PrecompDefinition {
        let mut definition = PrecompDefinition::new(width, height, Color::TRANSPARENT)
            .expect("definition");
        definition
            .add_node(rect("tile", Vec2::new(width, height), red()))
            .expect("tile");
        definition
    }

    #[test]
    fn time_mapping_is_exact_rational_with_offset_scale_and_remap() {
        let offset = time(1, 2);
        let scale = time(1, 2);
        // (3/2 - 1/2) * 1/2 = 1/2
        assert_eq!(
            precomp_local_time(time(3, 2), offset, scale, None),
            Some(time(1, 2))
        );
        let remap = TimeRemap {
            keyframes: vec![
                TimeRemapKeyframe {
                    at: Time::ZERO,
                    value: time(1, 4),
                },
                TimeRemapKeyframe {
                    at: time(1, 1),
                    value: time(3, 4),
                },
            ],
        };
        assert_eq!(
            precomp_local_time(time(3, 2), offset, scale, Some(&remap)),
            Some(time(1, 2))
        );
        // Inputs clamp before the first key and after the last key.
        assert_eq!(remap.apply(time(-1, 1)), Some(time(1, 4)));
        assert_eq!(remap.apply(time(4, 1)), Some(time(3, 4)));
        // Malformed denominators and zero scale denominators return None.
        assert_eq!(
            precomp_local_time(
                Time { numerator: 1, denominator: 0 },
                Time::ZERO,
                time(1, 1),
                None
            ),
            None
        );
        assert_eq!(
            precomp_local_time(
                Time::ZERO,
                Time::ZERO,
                Time { numerator: 1, denominator: 0 },
                None
            ),
            None
        );
    }

    #[test]
    fn time_remap_validation_requires_increasing_keys() {
        let empty = TimeRemap { keyframes: Vec::new() };
        assert!(empty.validate().is_err());
        let bad = TimeRemap {
            keyframes: vec![
                TimeRemapKeyframe {
                    at: time(1, 1),
                    value: Time::ZERO,
                },
                TimeRemapKeyframe {
                    at: time(1, 1),
                    value: time(1, 1),
                },
            ],
        };
        assert!(bad.validate().is_err());
        let malformed = TimeRemap {
            keyframes: vec![TimeRemapKeyframe {
                at: Time { numerator: 1, denominator: 0 },
                value: Time::ZERO,
            }],
        };
        assert!(malformed.validate().is_err());
    }

    #[test]
    fn scoped_ids_are_stable_deterministic_and_bounded() {
        let scope = id("hero");
        let child = id("title");
        assert_eq!(scope_node_id(&scope, &child).as_str(), "hero:title");
        assert_eq!(scope_node_id(&scope, &child), scope_node_id(&scope, &child));
        assert_ne!(scope_node_id(&scope, &child), scope_node_id(&id("other"), &child));
        let long_scope = id(&"s".repeat(120));
        let long_child = id(&"c".repeat(120));
        let scoped = scope_node_id(&long_scope, &long_child);
        assert!(scoped.as_str().len() <= 128);
        assert_eq!(scoped, scope_node_id(&long_scope, &long_child));
        assert_ne!(scoped, scope_node_id(&long_scope, &id(&format!("{}d", "c".repeat(119)))));
    }

    #[test]
    fn scene_validates_nested_precomps_bounds_and_serialization() {
        let mut inner = PrecompDefinition::new(8.0, 8.0, Color::TRANSPARENT).expect("inner");
        inner.name = "Inner".to_owned();
        inner
            .add_node(rect("dot", Vec2::new(8.0, 8.0), red()))
            .expect("dot");
        inner
            .attach_animation(&id("dot"), opacity_clip("fade", time(1, 1)))
            .expect("animation");
        let mut outer = PrecompDefinition::new(16.0, 16.0, Color::TRANSPARENT).expect("outer");
        outer.name = "Outer".to_owned();
        let mut instance = Node::new(id("nested"), NodeKind::precomp(pid("inner")));
        instance.transform.position = Vec3::new(2.0, 2.0, 0.0);
        outer.add_node(instance).expect("nested");

        let mut scene = Scene::new(64.0, 64.0, Color::BLACK).expect("scene");
        scene.add_precomp(pid("inner"), inner).expect("inner def");
        scene.add_precomp(pid("outer"), outer).expect("outer def");
        let mut hero = Node::new(id("hero"), NodeKind::precomp(pid("outer")));
        hero.transform.position = Vec3::new(10.0, 20.0, 0.0);
        scene.add_node(hero).expect("hero");

        scene.validate().expect("valid scene");
        assert_eq!(scene.precomp_count(), 2);
        assert_eq!(scene.node(&id("hero")).unwrap().kind.kind_name(), "precomp");
        let local_bounds = scene.node_local_bounds(scene.node(&id("hero")).unwrap());
        assert_eq!(local_bounds.width, 16.0);
        assert_eq!(local_bounds.height, 16.0);
        let world = scene.world_bounds(&id("hero")).expect("bounds").expect("some");
        assert_eq!(world.x, 10.0);
        assert_eq!(world.y, 20.0);
        assert_eq!(world.width, 16.0);
        assert_eq!(world.height, 16.0);

        // Definition animations sample at the mapped local time.
        let outer_def = scene.precomp(&pid("outer")).expect("outer");
        assert!(outer_def.animations.is_empty());
        let inner_def = scene.precomp(&pid("inner")).expect("inner");
        let sample = inner_def
            .evaluate_node_animations(&id("dot"), time(1, 2))
            .expect("sample");
        assert!(sample.get(&PropertyPath::Opacity).is_some());

        // Round-trip through JSON preserves definitions and content hash.
        let json = scene.to_json().expect("json");
        let parsed = Scene::from_json(&json).expect("roundtrip");
        assert_eq!(parsed, scene);
        assert_eq!(
            parsed.content_hash_hex().expect("hash"),
            scene.content_hash_hex().expect("hash")
        );

        // Scene JSON and snapshots include the definitions; minimal scenes stay compact.
        let value: serde_json::Value = serde_json::from_str(&json).expect("value");
        assert_eq!(value["nodes"]["hero"]["kind"], "precomp");
        assert_eq!(value["precomps"]["outer"]["nodes"]["nested"]["kind"], "precomp");
        let snapshot = scene.snapshot().expect("snapshot");
        let snapshot_json = serde_json::to_string(&snapshot).expect("snapshot json");
        assert!(snapshot_json.contains("\"precomps\""));
        let minimal = Scene::default().to_json().expect("minimal");
        assert!(!minimal.contains("precomps"));

        // Removing a referenced definition is rejected; deleting the instance allows removal.
        assert!(matches!(
            scene.remove_precomp(&pid("inner")),
            Err(SceneError::PrecompInUse { .. })
        ));
        scene.remove_subtree(&id("hero")).expect("remove instance");
        // Outer still references inner, so inner stays in use until outer is removed.
        assert!(matches!(
            scene.remove_precomp(&pid("inner")),
            Err(SceneError::PrecompInUse { .. })
        ));
        scene.remove_precomp(&pid("outer")).expect("remove outer");
        scene.remove_precomp(&pid("inner")).expect("remove inner");
        assert_eq!(scene.precomp_count(), 0);
    }

    #[test]
    fn missing_references_and_cycles_are_rejected() {
        let mut ignored_definition = PrecompDefinition::new(8.0, 8.0, Color::TRANSPARENT)
            .expect("definition");
        let mut with_instance = Node::new(id("hero"), NodeKind::precomp(pid("missing")));
        with_instance.parent = None;
        ignored_definition.add_node(with_instance).expect("instance");
        let scene_json = format!(
            r#"{{"schema":"ninocut.scene/v1","width":64,"height":64,"background":{{"r":0,"g":0,"b":0,"a":1}},"nodes":{{"hero":{{"id":"hero","name":"hero","children":[],"transform":{{"position":{{"x":0,"y":0,"z":0}},"rotation":{{"x":0,"y":0,"z":0}},"scale":{{"x":1,"y":1,"z":1}},"anchor":{{"x":0,"y":0}}}},"visible":true,"opacity":1,"blend_mode":"normal","material":{{}},"effects":[],"kind":"precomp","precomp":"missing","time_offset":{{"numerator":0,"denominator":1}},"time_scale":{{"numerator":1,"denominator":1}}}}}},"roots":["hero"],"animations":{{}}}}"#
        );
        assert!(matches!(
            Scene::from_json(&scene_json),
            Err(SceneError::MissingPrecomp { .. })
        ));

        // Self-reference is a cycle, including when constructed in JSON directly.
        let cycle_json = r#"{"schema":"ninocut.scene/v1","width":64,"height":64,"background":{"r":0,"g":0,"b":0,"a":1},"nodes":{},"roots":[],"animations":{},"precomps":{"a":{"name":"A","width":8,"height":8,"background":{"r":0,"g":0,"b":0,"a":0},"nodes":{"loop":{"id":"loop","name":"loop","children":[],"transform":{"position":{"x":0,"y":0,"z":0},"rotation":{"x":0,"y":0,"z":0},"scale":{"x":1,"y":1,"z":1},"anchor":{"x":0,"y":0}},"visible":true,"opacity":1,"blend_mode":"normal","material":{},"effects":[],"kind":"precomp","precomp":"a","time_offset":{"numerator":0,"denominator":1},"time_scale":{"numerator":1,"denominator":1}}},"roots":["loop"],"animations":{}}}}"#;
        assert!(matches!(
            Scene::from_json(cycle_json),
            Err(SceneError::PrecompCycle { .. })
        ));

        // Missing nested reference rolls back add_precomp transactionally.
        let mut scene = Scene::new(64.0, 64.0, Color::BLACK).expect("scene");
        let mut broken = PrecompDefinition::new(8.0, 8.0, Color::TRANSPARENT).expect("def");
        broken
            .add_node(Node::new(id("bad"), NodeKind::precomp(pid("nope"))))
            .expect("bad");
        assert!(matches!(
            scene.add_precomp(pid("broken"), broken),
            Err(SceneError::MissingPrecomp { .. })
        ));
        assert_eq!(scene.precomp_count(), 0);
    }

    #[test]
    fn nesting_depth_is_bounded() {
        let mut scene = Scene::new(64.0, 64.0, Color::BLACK).expect("scene");
        for index in 0..=MAX_PRECOMP_DEPTH {
            let name = format!("p{index}");
            let mut definition =
                PrecompDefinition::new(8.0, 8.0, Color::TRANSPARENT).expect("definition");
            if index > 0 {
                definition
                    .add_node(Node::new(
                        id("nested"),
                        NodeKind::precomp(pid(&format!("p{}", index - 1))),
                    ))
                    .expect("nested instance");
            }
            let result = scene.add_precomp(pid(&name), definition);
            if index < MAX_PRECOMP_DEPTH {
                result.expect("within depth limit");
            } else {
                assert!(matches!(result, Err(SceneError::PrecompDepthExceeded { .. })));
            }
        }
    }

    #[test]
    fn scene_time_field_validation_rejects_bad_precomp_timing() {
        let mut scene = Scene::new(64.0, 64.0, Color::BLACK).expect("scene");
        scene
            .add_precomp(pid("badge"), definition_with_rect(8.0, 8.0))
            .expect("badge");
        let mut node = Node::new(id("hero"), NodeKind::precomp(pid("badge")));
        if let NodeKind::Precomp { time_scale, .. } = &mut node.kind {
            *time_scale = Time { numerator: 1, denominator: 0 };
        }
        assert!(matches!(
            scene.add_node(node),
            Err(SceneError::InvalidNode { .. })
        ));
    }
}
