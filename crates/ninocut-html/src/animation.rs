//! Extraction of transitions, animations, and keyframes into intermediate specs.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use crate::css::{Keyframe, Keyframes, Stylesheet};
use crate::dom::{Dom, NodeId, SceneId};
use crate::style::{AnimationSpec, ComputedStyle, TransitionSpec};

/// Transitions and animations bound to one element.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ElementAnimations {
    /// DOM element.
    pub dom: NodeId,
    /// Stable scene id of the element.
    pub scene_id: SceneId,
    /// Extracted transitions.
    pub transitions: Vec<TransitionSpec>,
    /// Extracted animations.
    pub animations: Vec<AnimationSpec>,
}

/// All animation data produced by a compilation.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct AnimationSet {
    /// Keyframe definitions by name; later definitions override earlier ones.
    pub keyframes: BTreeMap<String, Keyframes>,
    /// Elements with at least one transition or animation, in document order.
    pub elements: Vec<ElementAnimations>,
}

impl AnimationSet {
    /// Animation data for an element.
    #[must_use]
    pub fn for_element(&self, node: NodeId) -> Option<&ElementAnimations> {
        self.elements.iter().find(|entry| entry.dom == node)
    }

    /// Keyframes by name.
    #[must_use]
    pub fn keyframes_for(&self, name: &str) -> Option<&Keyframes> {
        self.keyframes.get(name)
    }
}

/// Build the animation set from computed styles and parsed stylesheets.
pub(crate) fn extract(
    dom: &Dom,
    styles: &[Option<ComputedStyle>],
    stylesheets: &[Stylesheet],
) -> AnimationSet {
    let mut keyframes = BTreeMap::new();
    for stylesheet in stylesheets {
        for definition in &stylesheet.keyframes {
            keyframes.insert(definition.name.clone(), clone_keyframes(definition));
        }
    }
    let mut elements = Vec::new();
    for element in dom.elements() {
        let Some(style) = styles.get(element.index()).and_then(Option::as_ref) else {
            continue;
        };
        if style.transitions.is_empty() && style.animations.is_empty() {
            continue;
        }
        let Some(scene_id) = dom.scene_id(element) else {
            continue;
        };
        elements.push(ElementAnimations {
            dom: element,
            scene_id: scene_id.clone(),
            transitions: style.transitions.clone(),
            animations: style.animations.clone(),
        });
    }
    AnimationSet {
        keyframes,
        elements,
    }
}

fn clone_keyframes(definition: &Keyframes) -> Keyframes {
    Keyframes {
        name: definition.name.clone(),
        source_order: definition.source_order,
        frames: definition
            .frames
            .iter()
            .map(|frame| Keyframe {
                offsets: frame.offsets.clone(),
                easing: frame.easing,
                declarations: frame.declarations.clone(),
            })
            .collect(),
        location: definition.location,
    }
}
