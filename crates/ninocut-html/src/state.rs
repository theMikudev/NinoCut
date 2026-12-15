//! Deterministic CSS interaction states.
//!
//! Browsers derive `:hover`, `:focus`, and `:active` from a pointer and focus
//! system. NinoCut is headless, so interaction states are supplied explicitly:
//! [`ForcedStates`] names DOM elements whose interaction pseudo-classes are
//! treated as true during selector matching. Unforced states never match, so a
//! default compilation is unchanged.
//!
//! Keys are resolved against both the DOM `id` attribute (case-sensitive, like
//! CSS `#id` selectors) and the stable `html:` scene id. A key that matches no
//! element is rejected with [`CompileError::UnknownElementId`]. If duplicate
//! `id` attributes match several elements, the states are forced on all of
//! them, mirroring how `#id` selectors match.
//!
//! Forced states only affect the named element. Descendant selectors such as
//! `#panel:hover .label` match because the ancestor is forced, but forcing a
//! state on a child never leaks to its ancestors or siblings.
//!
//! # Determinism
//!
//! Maps and sets are ordered (`BTreeMap`, `BTreeSet`), resolution walks the DOM
//! in document order, and no clock, randomness, or environment is read.

use std::collections::{BTreeMap, BTreeSet};

use serde::{Deserialize, Serialize};

use crate::dom::{Dom, NodeId};
use crate::error::CompileError;

/// One CSS interaction pseudo-class.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum InteractionState {
    /// `:hover`
    Hover,
    /// `:focus`
    Focus,
    /// `:active`
    Active,
}

impl InteractionState {
    /// Stable lowercase name used by the CLI, JSON, and render cache keys.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Hover => "hover",
            Self::Focus => "focus",
            Self::Active => "active",
        }
    }

    /// Parse the exact lowercase name. Unknown names return `None`.
    #[must_use]
    pub fn parse(value: &str) -> Option<Self> {
        match value {
            "hover" => Some(Self::Hover),
            "focus" => Some(Self::Focus),
            "active" => Some(Self::Active),
            _ => None,
        }
    }
}

/// A set of interaction states forced on one element.
///
/// The set is sorted and deduplicated, so iteration and serialization are
/// deterministic.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct StateSet {
    states: BTreeSet<InteractionState>,
}

impl StateSet {
    /// Empty set.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// A set with exactly one state.
    #[must_use]
    pub fn single(state: InteractionState) -> Self {
        let mut set = Self::new();
        set.insert(state);
        set
    }

    /// Add a state; returns whether it was absent before.
    pub fn insert(&mut self, state: InteractionState) -> bool {
        self.states.insert(state)
    }

    /// Remove a state; returns whether it was present.
    pub fn remove(&mut self, state: InteractionState) -> bool {
        self.states.remove(&state)
    }

    /// Whether the state is forced.
    #[must_use]
    pub fn contains(&self, state: InteractionState) -> bool {
        self.states.contains(&state)
    }

    /// Whether no state is forced.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.states.is_empty()
    }

    /// Number of forced states.
    #[must_use]
    pub fn len(&self) -> usize {
        self.states.len()
    }

    /// Iterate the forced states in enum order (hover, focus, active).
    pub fn iter(&self) -> impl Iterator<Item = InteractionState> + '_ {
        self.states.iter().copied()
    }
}

impl FromIterator<InteractionState> for StateSet {
    fn from_iter<I: IntoIterator<Item = InteractionState>>(iter: I) -> Self {
        Self {
            states: iter.into_iter().collect(),
        }
    }
}

/// Forced interaction states keyed by element id.
///
/// At most one [`StateSet`] exists per element id. Element ids are the DOM
/// `id` attribute or the `html:` scene id; see the module documentation.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct ForcedStates {
    entries: BTreeMap<String, StateSet>,
}

impl ForcedStates {
    /// Empty map.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Replace the states forced on an element.
    pub fn insert(&mut self, element: impl Into<String>, states: StateSet) {
        self.entries.insert(element.into(), states);
    }

    /// Add one forced state to an element; returns whether it was absent.
    pub fn insert_state(
        &mut self,
        element: impl Into<String>,
        state: InteractionState,
    ) -> bool {
        self.entries.entry(element.into()).or_default().insert(state)
    }

    /// Remove one forced state; returns whether it was present.
    pub fn remove_state(&mut self, element: &str, state: InteractionState) -> bool {
        let Some(states) = self.entries.get_mut(element) else {
            return false;
        };
        let removed = states.remove(state);
        if states.is_empty() {
            self.entries.remove(element);
        }
        removed
    }

    /// States forced on one element.
    #[must_use]
    pub fn get(&self, element: &str) -> Option<&StateSet> {
        self.entries.get(element)
    }

    /// Remove every state forced on one element.
    pub fn remove(&mut self, element: &str) -> Option<StateSet> {
        self.entries.remove(element)
    }

    /// Whether nothing is forced.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    /// Number of elements with forced states.
    #[must_use]
    pub fn len(&self) -> usize {
        self.entries.len()
    }

    /// Iterate `(element id, states)` in element-id order.
    pub fn iter(&self) -> impl Iterator<Item = (&str, &StateSet)> + '_ {
        self.entries.iter().map(|(element, states)| (element.as_str(), states))
    }

    /// Drop every forced state.
    pub fn clear(&mut self) {
        self.entries.clear();
    }

    /// Resolve element keys to DOM nodes for selector matching.
    ///
    /// Returns [`CompileError::UnknownElementId`] for a key that names no
    /// element in `dom`.
    pub fn resolve(&self, dom: &Dom) -> Result<ResolvedStates, CompileError> {
        let mut per_node = vec![StateSet::default(); dom.len()];
        for (element, states) in &self.entries {
            let nodes = dom.elements_by_state_key(element);
            if nodes.is_empty() {
                return Err(CompileError::UnknownElementId {
                    element: element.clone(),
                });
            }
            for node in nodes {
                if let Some(slot) = per_node.get_mut(node.index()) {
                    for state in states.iter() {
                        slot.insert(state);
                    }
                }
            }
        }
        Ok(ResolvedStates { per_node })
    }
}

/// Interaction states resolved to concrete DOM nodes.
///
/// The set is indexed by DOM arena position. A state never leaks from one
/// element to another; selectors only see the states of the element they
/// inspect.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ResolvedStates {
    per_node: Vec<StateSet>,
}

impl ResolvedStates {
    /// States forced on one node, when any.
    #[must_use]
    pub fn for_node(&self, node: NodeId) -> Option<&StateSet> {
        self.per_node
            .get(node.index())
            .filter(|states| !states.is_empty())
    }

    /// Whether one state is forced on a node.
    #[must_use]
    pub fn contains(&self, node: NodeId, state: InteractionState) -> bool {
        self.per_node
            .get(node.index())
            .is_some_and(|states| states.contains(state))
    }

    /// Whether no node has a forced state.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.per_node.iter().all(StateSet::is_empty)
    }
}

#[cfg(test)]
mod tests {
    use super::{ForcedStates, InteractionState, StateSet};

    #[test]
    fn state_names_round_trip() {
        for state in [
            InteractionState::Hover,
            InteractionState::Focus,
            InteractionState::Active,
        ] {
            assert_eq!(InteractionState::parse(state.as_str()), Some(state));
        }
        assert_eq!(InteractionState::parse("Hover"), None);
        assert_eq!(InteractionState::parse("visited"), None);
    }

    #[test]
    fn state_sets_are_sorted_and_deduplicated() {
        let mut set = StateSet::new();
        assert!(set.insert(InteractionState::Active));
        assert!(set.insert(InteractionState::Hover));
        assert!(!set.insert(InteractionState::Hover));
        assert_eq!(
            set.iter().collect::<Vec<_>>(),
            vec![InteractionState::Hover, InteractionState::Active]
        );
        assert!(set.remove(InteractionState::Active));
        assert!(!set.is_empty());
        assert_eq!(set.len(), 1);
    }

    #[test]
    fn forced_states_drop_empty_entries() {
        let mut forced = ForcedStates::default();
        assert!(forced.insert_state("card", InteractionState::Hover));
        assert_eq!(forced.len(), 1);
        assert!(forced.remove_state("card", InteractionState::Hover));
        assert!(forced.is_empty());
        assert!(!forced.remove_state("card", InteractionState::Hover));
    }
}
