//! CSS selector parsing, specificity, and matching.
//!
//! Supported: type, universal, class, id, attribute, descendant, child,
//! adjacent-sibling, general-sibling, and the pseudo-classes listed in
//! [`PseudoClass`]. Pseudo-elements, `:not()`, `:has()`, and interaction
//! states are outside this foundation.

use serde::{Deserialize, Serialize};

use crate::css::syntax::{
    self, components, split_commas, trim, Component, BlockKind,
};
use crate::dom::{Dom, NodeId};
use crate::state::{InteractionState, ResolvedStates};

/// Maximum selector prelude length in bytes accepted for one rule.
pub(crate) const MAX_SELECTOR_BYTES: usize = 4096;

/// Maximum number of compound selector parts in one complex selector.
pub(crate) const MAX_SELECTOR_PARTS: usize = 64;

/// Maximum total simple selectors (type, universal, id, class, attribute, and
/// pseudo-class) across all compounds of one complex selector.
pub(crate) const MAX_SELECTOR_SIMPLE_SELECTORS: usize = 128;

/// Deterministic per-element/per-selector matching budget. Every candidate
/// pushed onto the matching worklist is charged one step; exceeding the
/// budget yields [`MatchOutcome::BudgetExceeded`] instead of unbounded
/// backtracking on pathological descendant/sibling selectors.
pub(crate) const MAX_SELECTOR_MATCH_STEPS: usize = 2048;

/// Classification of a selector parse error.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum SelectorErrorKind {
    /// The selector is malformed or outside the supported subset.
    Invalid,
    /// The selector exceeded a deterministic complexity budget.
    Complexity,
}

/// One selector parse failure with its diagnostic classification.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct SelectorError {
    /// Diagnostic classification.
    pub kind: SelectorErrorKind,
    /// Human-readable explanation.
    pub message: String,
}

impl SelectorError {
    fn invalid(message: impl Into<String>) -> Self {
        Self {
            kind: SelectorErrorKind::Invalid,
            message: message.into(),
        }
    }

    fn complexity(message: impl Into<String>) -> Self {
        Self {
            kind: SelectorErrorKind::Complexity,
            message: message.into(),
        }
    }
}

/// Specificity tuple, ordered from most to least significant.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Default, Serialize, Deserialize)]
pub struct Specificity {
    /// Inline-style marker; 1 for `style` attributes, otherwise 0.
    pub inline: u16,
    /// Number of id selectors.
    pub ids: u16,
    /// Number of class, attribute, and pseudo-class selectors.
    pub classes: u16,
    /// Number of type and pseudo-element selectors.
    pub elements: u16,
}

impl Specificity {
    /// Specificity of a `style` attribute declaration.
    pub const INLINE: Self = Self {
        inline: 1,
        ids: 0,
        classes: 0,
        elements: 0,
    };
}

/// Relationship between two compound selectors.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Combinator {
    /// First compound of a selector.
    #[default]
    None,
    /// Whitespace.
    Descendant,
    /// `>`.
    Child,
    /// `+`.
    NextSibling,
    /// `~`.
    SubsequentSibling,
}

/// Attribute comparison operator.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AttributeOperator {
    /// `[attr]`.
    #[default]
    Exists,
    /// `[attr=value]`.
    Equals,
    /// `[attr~=value]`.
    Includes,
    /// `[attr|=value]`.
    DashMatch,
    /// `[attr^=value]`.
    Prefix,
    /// `[attr$=value]`.
    Suffix,
    /// `[attr*=value]`.
    Substring,
}

/// One attribute selector.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AttributeSelector {
    /// Lowercased attribute name.
    pub name: String,
    /// Comparison operator.
    pub operator: AttributeOperator,
    /// Comparison value; absent for `Exists`.
    pub value: Option<String>,
    /// `i` flag: compare ASCII case-insensitively.
    pub case_insensitive: bool,
}

/// Supported pseudo-classes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PseudoClass {
    /// Matches the document element.
    Root,
    /// First element sibling.
    FirstChild,
    /// Last element sibling.
    LastChild,
    /// Only element sibling.
    OnlyChild,
    /// No element or text children.
    Empty,
    /// Interaction state; never matches in this milestone.
    Hover,
    /// Interaction state; never matches in this milestone.
    Focus,
    /// Interaction state; never matches in this milestone.
    Active,
    /// `an+b` position among element siblings.
    NthChild {
        /// Coefficient of `n`.
        a: i32,
        /// Constant offset.
        b: i32,
    },
}

/// One compound selector.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct CompoundSelector {
    /// Type selector, lowercased.
    pub tag: Option<String>,
    /// Whether `*` was present.
    pub universal: bool,
    /// Id selector value.
    pub id: Option<String>,
    /// Class names in source order.
    pub classes: Vec<String>,
    /// Attribute selectors.
    pub attributes: Vec<AttributeSelector>,
    /// Pseudo-classes.
    pub pseudo_classes: Vec<PseudoClass>,
}

impl CompoundSelector {
    /// Whether the compound selects nothing.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.tag.is_none()
            && !self.universal
            && self.id.is_none()
            && self.classes.is_empty()
            && self.attributes.is_empty()
            && self.pseudo_classes.is_empty()
    }
}

/// One compound plus its relation to the previous compound.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SelectorPart {
    /// Relation to the previous part.
    pub combinator: Combinator,
    /// The compound selector.
    pub compound: CompoundSelector,
}

/// A parsed complex selector.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Selector {
    /// Compounds from left to right.
    pub parts: Vec<SelectorPart>,
    /// Computed specificity.
    pub specificity: Specificity,
    /// Normalized selector text.
    pub text: String,
}

fn specificity(parts: &[SelectorPart]) -> Specificity {
    let mut specificity = Specificity::default();
    for part in parts {
        let compound = &part.compound;
        if compound.id.is_some() {
            specificity.ids = specificity.ids.saturating_add(1);
        }
        specificity.classes = specificity
            .classes
            .saturating_add(compound.classes.len() as u16)
            .saturating_add(compound.attributes.len() as u16)
            .saturating_add(compound.pseudo_classes.len() as u16);
        if compound.tag.is_some() {
            specificity.elements = specificity.elements.saturating_add(1);
        }
    }
    specificity
}

fn parse_attribute(inner: &[Component]) -> Result<AttributeSelector, String> {
    let inner = trim(inner);
    let (name, rest) = match inner.split_first() {
        Some((Component::Ident(name), rest)) => (name.to_ascii_lowercase(), rest),
        _ => return Err("attribute selector must start with a name".to_owned()),
    };
    let rest = trim(rest);
    if rest.is_empty() {
        return Ok(AttributeSelector {
            name,
            operator: AttributeOperator::Exists,
            value: None,
            case_insensitive: false,
        });
    }
    let (operator, rest) = match rest.first() {
        Some(Component::Delim('=')) => (AttributeOperator::Equals, &rest[1..]),
        Some(Component::IncludeMatch) => (AttributeOperator::Includes, &rest[1..]),
        Some(Component::DashMatch) => (AttributeOperator::DashMatch, &rest[1..]),
        Some(Component::PrefixMatch) => (AttributeOperator::Prefix, &rest[1..]),
        Some(Component::SuffixMatch) => (AttributeOperator::Suffix, &rest[1..]),
        Some(Component::SubstringMatch) => (AttributeOperator::Substring, &rest[1..]),
        _ => return Err("unsupported attribute operator".to_owned()),
    };
    let rest = trim(rest);
    let (value, rest) = match rest.split_first() {
        Some((Component::Ident(value), rest)) | Some((Component::String(value), rest)) => {
            (value.clone(), trim(rest))
        }
        _ => return Err("attribute selector needs a value".to_owned()),
    };
    let case_insensitive = match rest {
        [] => false,
        [Component::Ident(flag)] if flag.eq_ignore_ascii_case("i") => true,
        _ => return Err("unsupported attribute selector suffix".to_owned()),
    };
    Ok(AttributeSelector {
        name,
        operator,
        value: Some(value),
        case_insensitive,
    })
}

fn nth_argument_text(inner: &[Component]) -> Option<String> {
    let inner = trim(inner);
    if inner.is_empty() {
        return None;
    }
    let mut out = String::new();
    let mut after_n = false;
    for component in inner {
        match component {
            Component::Dimension(value, unit) if unit.eq_ignore_ascii_case("n") => {
                out.push_str(&syntax::format_number(*value));
                out.push('n');
                after_n = true;
            }
            Component::Ident(value) => {
                out.push_str(value);
                after_n = value.ends_with('n') || value.ends_with('N');
            }
            Component::Number(value, _) => {
                if after_n && *value >= 0.0 {
                    out.push('+');
                }
                out.push_str(&syntax::format_number(*value));
                after_n = false;
            }
            Component::Delim(character) => {
                out.push(*character);
                after_n = false;
            }
            Component::Percentage(fraction) => {
                out.push_str(&syntax::format_number(*fraction * 100.0));
                out.push('%');
                after_n = false;
            }
            Component::Whitespace | Component::Comment => {}
            _ => return None,
        }
    }
    Some(out)
}

fn parse_pseudo(component: &Component) -> Result<PseudoClass, String> {
    match component {
        Component::Ident(name) => match name.to_ascii_lowercase().as_str() {
            "root" => Ok(PseudoClass::Root),
            "first-child" => Ok(PseudoClass::FirstChild),
            "last-child" => Ok(PseudoClass::LastChild),
            "only-child" => Ok(PseudoClass::OnlyChild),
            "empty" => Ok(PseudoClass::Empty),
            "hover" => Ok(PseudoClass::Hover),
            "focus" => Ok(PseudoClass::Focus),
            "active" => Ok(PseudoClass::Active),
            other => Err(format!("unsupported pseudo-class :{other}")),
        },
        Component::Function(name, inner) if name.eq_ignore_ascii_case("nth-child") => {
            let text = nth_argument_text(inner).ok_or_else(|| "invalid :nth-child() argument".to_owned())?;
            let mut parser = cssparser::Parser::new(&text);
            match cssparser::parse_nth(&mut parser) {
                Ok((a, b)) => Ok(PseudoClass::NthChild { a, b }),
                Err(_) => Err("invalid :nth-child() argument".to_owned()),
            }
        }
        Component::Function(name, _) => Err(format!("unsupported pseudo-class :{name}()")),
        _ => Err("invalid pseudo-class".to_owned()),
    }
}

fn parse_compound(components: &[Component], error: &mut Option<String>) -> CompoundSelector {
    let mut compound = CompoundSelector::default();
    let mut index = 0usize;
    while index < components.len() {
        match components.get(index) {
            Some(Component::Ident(name)) => {
                if compound.tag.is_some() || compound.universal {
                    *error = Some("unexpected type selector".to_owned());
                    return compound;
                }
                compound.tag = Some(name.to_ascii_lowercase());
                index += 1;
            }
            Some(Component::Delim('*')) => {
                if compound.tag.is_some() || compound.universal {
                    *error = Some("unexpected universal selector".to_owned());
                    return compound;
                }
                compound.universal = true;
                index += 1;
            }
            Some(Component::Delim('.')) => match components.get(index + 1) {
                Some(Component::Ident(name)) => {
                    compound.classes.push(name.clone());
                    index += 2;
                }
                _ => {
                    *error = Some("class selector needs a name".to_owned());
                    return compound;
                }
            },
            Some(Component::Hash(value, _)) => {
                if compound.id.is_some() {
                    *error = Some("duplicate id selector".to_owned());
                    return compound;
                }
                compound.id = Some(value.clone());
                index += 1;
            }
            Some(Component::Block(BlockKind::SquareBracket, inner)) => {
                match parse_attribute(inner) {
                    Ok(attribute) => compound.attributes.push(attribute),
                    Err(message) => {
                        *error = Some(message);
                        return compound;
                    }
                }
                index += 1;
            }
            Some(Component::Colon) => {
                match components.get(index + 1) {
                    Some(Component::Ident(name)) if name.is_empty() => {
                        *error = Some("empty pseudo-class".to_owned());
                        return compound;
                    }
                    Some(Component::Ident(name)) if name.starts_with('-') => {
                        *error = Some(format!("unsupported pseudo-class :{name}"));
                        return compound;
                    }
                    Some(component) => match parse_pseudo(component) {
                        Ok(pseudo) => compound.pseudo_classes.push(pseudo),
                        Err(message) => {
                            *error = Some(message);
                            return compound;
                        }
                    },
                    None => {
                        *error = Some("pseudo-class needs a name".to_owned());
                        return compound;
                    }
                }
                index += 2;
            }
            Some(Component::Delim(':')) => {
                *error = Some("pseudo-elements are not supported".to_owned());
                return compound;
            }
            other => {
                *error = Some(format!(
                    "unexpected selector token {}",
                    other.map_or("end of selector", |_| "component")
                ));
                return compound;
            }
        }
    }
    compound
}

fn parse_group(group: &[Component]) -> Result<Selector, SelectorError> {
    let normalized = syntax::normalize_whitespace(group);
    let trimmed = trim(&normalized);
    if trimmed.is_empty() {
        return Err(SelectorError::invalid("empty selector"));
    }
    let mut parts: Vec<SelectorPart> = Vec::new();
    let mut index = 0usize;
    let mut combinator = Combinator::None;
    let mut pending_whitespace = false;
    let mut dangling_combinator = false;
    while index < trimmed.len() {
        match trimmed.get(index) {
            Some(Component::Whitespace) => {
                pending_whitespace = true;
                index += 1;
            }
            Some(Component::Delim('>')) => {
                if parts.is_empty() || !matches!(combinator, Combinator::None | Combinator::Descendant) {
                    return Err(SelectorError::invalid("misplaced child combinator"));
                }
                combinator = Combinator::Child;
                pending_whitespace = false;
                dangling_combinator = true;
                index += 1;
            }
            Some(Component::Delim('+')) => {
                if parts.is_empty() || !matches!(combinator, Combinator::None | Combinator::Descendant) {
                    return Err(SelectorError::invalid("misplaced adjacent-sibling combinator"));
                }
                combinator = Combinator::NextSibling;
                pending_whitespace = false;
                dangling_combinator = true;
                index += 1;
            }
            Some(Component::Delim('~')) => {
                if parts.is_empty() || !matches!(combinator, Combinator::None | Combinator::Descendant) {
                    return Err(SelectorError::invalid("misplaced general-sibling combinator"));
                }
                combinator = Combinator::SubsequentSibling;
                pending_whitespace = false;
                dangling_combinator = true;
                index += 1;
            }
            _ => {
                if !parts.is_empty() && matches!(combinator, Combinator::None) {
                    if pending_whitespace {
                        combinator = Combinator::Descendant;
                    } else {
                        return Err(SelectorError::invalid(
                            "compound selectors must be separated by whitespace",
                        ));
                    }
                }
                let start = index;
                while index < trimmed.len()
                    && !matches!(
                        trimmed.get(index),
                        Some(Component::Whitespace)
                            | Some(Component::Delim('>'))
                            | Some(Component::Delim('+'))
                            | Some(Component::Delim('~'))
                    )
                {
                    index += 1;
                }
                let end = index;
                let compound_components = trimmed.get(start..end).unwrap_or(&[]);
                let mut error = None;
                let compound = parse_compound(compound_components, &mut error);
                if let Some(message) = error {
                    return Err(SelectorError::invalid(message));
                }
                if compound.is_empty() {
                    return Err(SelectorError::invalid("empty compound selector"));
                }
                parts.push(SelectorPart {
                    combinator,
                    compound,
                });
                combinator = Combinator::None;
                pending_whitespace = false;
                dangling_combinator = false;
            }
        }
        if index >= trimmed.len() {
            break;
        }
    }
    if parts.is_empty() {
        return Err(SelectorError::invalid("empty selector"));
    }
    if dangling_combinator {
        return Err(SelectorError::invalid("selector ends with a combinator"));
    }
    if parts.len() > MAX_SELECTOR_PARTS {
        return Err(SelectorError::complexity(format!(
            "selector has {} parts; limit is {MAX_SELECTOR_PARTS}",
            parts.len()
        )));
    }
    let simple_selectors: usize = parts
        .iter()
        .map(|part| {
            let compound = &part.compound;
            usize::from(compound.tag.is_some())
                .saturating_add(usize::from(compound.universal))
                .saturating_add(usize::from(compound.id.is_some()))
                .saturating_add(compound.classes.len())
                .saturating_add(compound.attributes.len())
                .saturating_add(compound.pseudo_classes.len())
        })
        .fold(0usize, usize::saturating_add);
    if simple_selectors > MAX_SELECTOR_SIMPLE_SELECTORS {
        return Err(SelectorError::complexity(format!(
            "selector has {simple_selectors} simple selectors; limit is {MAX_SELECTOR_SIMPLE_SELECTORS}"
        )));
    }
    let specificity = specificity(&parts);
    let text = syntax::serialize(&parts_to_components(&parts));
    Ok(Selector {
        parts,
        specificity,
        text,
    })
}

/// Reconstruct a selector's components only for normalized display text.
fn parts_to_components(parts: &[SelectorPart]) -> Vec<Component> {
    let mut out = Vec::new();
    for (index, part) in parts.iter().enumerate() {
        if index > 0 {
            match part.combinator {
                Combinator::Descendant => out.push(Component::Whitespace),
                Combinator::Child => {
                    out.push(Component::Whitespace);
                    out.push(Component::Delim('>'));
                    out.push(Component::Whitespace);
                }
                Combinator::NextSibling => {
                    out.push(Component::Whitespace);
                    out.push(Component::Delim('+'));
                    out.push(Component::Whitespace);
                }
                Combinator::SubsequentSibling => {
                    out.push(Component::Whitespace);
                    out.push(Component::Delim('~'));
                    out.push(Component::Whitespace);
                }
                Combinator::None => {}
            }
        }
        if let Some(name) = &part.compound.tag {
            out.push(Component::Ident(name.clone()));
        }
        if part.compound.universal {
            out.push(Component::Delim('*'));
        }
        if let Some(id) = &part.compound.id {
            out.push(Component::Hash(id.clone(), true));
        }
        for class in &part.compound.classes {
            out.push(Component::Delim('.'));
            out.push(Component::Ident(class.clone()));
        }
        for attribute in &part.compound.attributes {
            let mut inner = vec![Component::Ident(attribute.name.clone())];
            if let Some(value) = &attribute.value {
                inner.push(match attribute.operator {
                    AttributeOperator::Exists => Component::Invalid,
                    AttributeOperator::Equals => Component::Delim('='),
                    AttributeOperator::Includes => Component::IncludeMatch,
                    AttributeOperator::DashMatch => Component::DashMatch,
                    AttributeOperator::Prefix => Component::PrefixMatch,
                    AttributeOperator::Suffix => Component::SuffixMatch,
                    AttributeOperator::Substring => Component::SubstringMatch,
                });
                inner.push(Component::String(value.clone()));
                if attribute.case_insensitive {
                    inner.push(Component::Whitespace);
                    inner.push(Component::Ident("i".to_owned()));
                }
            }
            out.push(Component::Block(BlockKind::SquareBracket, inner));
        }
        for pseudo in &part.compound.pseudo_classes {
            out.push(Component::Colon);
            match pseudo {
                PseudoClass::Root => out.push(Component::Ident("root".to_owned())),
                PseudoClass::FirstChild => out.push(Component::Ident("first-child".to_owned())),
                PseudoClass::LastChild => out.push(Component::Ident("last-child".to_owned())),
                PseudoClass::OnlyChild => out.push(Component::Ident("only-child".to_owned())),
                PseudoClass::Empty => out.push(Component::Ident("empty".to_owned())),
                PseudoClass::Hover => out.push(Component::Ident("hover".to_owned())),
                PseudoClass::Focus => out.push(Component::Ident("focus".to_owned())),
                PseudoClass::Active => out.push(Component::Ident("active".to_owned())),
                PseudoClass::NthChild { a, b } => out.push(Component::Function(
                    "nth-child".to_owned(),
                    vec![Component::Ident(format!("{a}n{b:+}"))],
                )),
            }
        }
    }
    out
}

/// Parse a comma-separated selector list.
///
/// Invalid selectors are dropped individually and reported as error strings;
/// an empty result means the whole rule is invalid.
pub(crate) fn parse_selector_list(text: &str) -> (Vec<Selector>, Vec<SelectorError>) {
    if text.len() > MAX_SELECTOR_BYTES {
        return (
            Vec::new(),
            vec![SelectorError::complexity(format!(
                "selector text is {} bytes; limit is {MAX_SELECTOR_BYTES}",
                text.len()
            ))],
        );
    }
    let parsed = match components(text) {
        Ok(parsed) => parsed,
        Err(error) => {
            return (
                Vec::new(),
                vec![SelectorError::complexity(error.to_string())],
            );
        }
    };
    let groups = split_commas(&parsed);
    let mut selectors = Vec::new();
    let mut errors = Vec::new();
    for group in groups {
        if trim(&group).is_empty() {
            continue;
        }
        match parse_group(&group) {
            Ok(selector) => selectors.push(selector),
            Err(message) => errors.push(message),
        }
    }
    if selectors.is_empty() && errors.is_empty() {
        errors.push(SelectorError::invalid("empty selector list"));
    }
    (selectors, errors)
}

fn attribute_matches(dom: &Dom, node: NodeId, selector: &AttributeSelector) -> bool {
    let Some(value) = dom.node(node).and_then(|node| node.attribute(&selector.name)) else {
        return false;
    };
    let wanted = match &selector.value {
        Some(value) => value.as_str(),
        None => return true,
    };
    let (value, wanted) = if selector.case_insensitive {
        (value.to_ascii_lowercase(), wanted.to_ascii_lowercase())
    } else {
        (value.to_owned(), wanted.to_owned())
    };
    match selector.operator {
        AttributeOperator::Exists => true,
        AttributeOperator::Equals => value == wanted,
        AttributeOperator::Includes => value
            .split_ascii_whitespace()
            .any(|part| part == wanted),
        AttributeOperator::DashMatch => value == wanted || value.starts_with(&format!("{wanted}-")),
        AttributeOperator::Prefix => value.starts_with(&wanted),
        AttributeOperator::Suffix => value.ends_with(&wanted),
        AttributeOperator::Substring => value.contains(&wanted),
    }
}

fn nth_matches(a: i32, b: i32, position: i128) -> bool {
    // cssparser can yield i32::MIN for a or b. Widen before subtracting so
    // position - b and the quotient cannot overflow.
    let a = i128::from(a);
    let b = i128::from(b);
    if a == 0 {
        return position == b;
    }
    let difference = position - b;
    difference % a == 0 && difference / a >= 0
}

fn class_list_contains(dom: &Dom, node: NodeId, class: &str) -> bool {
    dom.node(node)
        .and_then(|node| node.attribute("class"))
        .is_some_and(|value| value.split_ascii_whitespace().any(|item| item == class))
}

fn matches_compound(
    dom: &Dom,
    node: NodeId,
    compound: &CompoundSelector,
    states: &ResolvedStates,
) -> bool {
    let Some(dom_node) = dom.node(node) else {
        return false;
    };
    let Some(local_name) = dom_node.local_name() else {
        return false;
    };
    if let Some(tag) = &compound.tag {
        if !local_name.eq_ignore_ascii_case(tag) {
            return false;
        }
    }
    if let Some(id) = &compound.id {
        if dom_node.attribute("id") != Some(id.as_str()) {
            return false;
        }
    }
    for class in &compound.classes {
        if !class_list_contains(dom, node, class) {
            return false;
        }
    }
    for attribute in &compound.attributes {
        if !attribute_matches(dom, node, attribute) {
            return false;
        }
    }
    for pseudo in &compound.pseudo_classes {
        let matches = match *pseudo {
            PseudoClass::Root => dom.parent(node) == Some(dom.root()),
            PseudoClass::FirstChild => dom.previous_element_sibling(node).is_none(),
            PseudoClass::LastChild => dom.next_element_sibling(node).is_none(),
            PseudoClass::OnlyChild => {
                dom.previous_element_sibling(node).is_none()
                    && dom.next_element_sibling(node).is_none()
            }
            PseudoClass::Empty => dom.children(node).iter().all(|child| {
                dom.node(*child).is_some_and(|child| match &child.kind {
                    crate::dom::NodeKind::Comment { .. } => true,
                    crate::dom::NodeKind::Text { contents } => contents.is_empty(),
                    _ => false,
                })
            }),
            PseudoClass::Hover => states.contains(node, InteractionState::Hover),
            PseudoClass::Focus => states.contains(node, InteractionState::Focus),
            PseudoClass::Active => states.contains(node, InteractionState::Active),
            PseudoClass::NthChild { a, b } => {
                let position = dom
                    .element_index(node)
                    .map_or(0, |index| index as i128 + 1);
                nth_matches(a, b, position)
            }
        };
        if !matches {
            return false;
        }
    }
    true
}

/// Outcome of bounded selector matching.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum MatchOutcome {
    /// The selector matched the element.
    Matched,
    /// The selector did not match the element.
    NoMatch,
    /// The deterministic step budget was exhausted before a match or
    /// definitive failure could be determined. Callers must treat the
    /// selector as non-matching for the element and report the limit.
    BudgetExceeded,
}

/// One pending unit of iterative selector matching.
///
/// Candidate work items enumerate ancestors or previous siblings lazily, one
/// candidate at a time, so a matching selector does not pay for unrelated
/// ancestors/siblings and the worklist stays proportional to selector depth.
enum MatchWork {
    /// Match one selector part against a node.
    Match {
        node: NodeId,
        part_index: usize,
        /// Parent and child-slice position when the node came from sibling
        /// enumeration, avoiding repeated linear sibling scans.
        sibling: Option<(NodeId, usize)>,
    },
    /// Try the next element ancestor as the candidate for `part_index`.
    AncestorCandidate {
        candidate: NodeId,
        part_index: usize,
    },
    /// Continue scanning previous element siblings before child index `cursor`.
    SiblingCandidate {
        parent: NodeId,
        cursor: usize,
        part_index: usize,
    },
}

fn next_element_ancestor(dom: &Dom, start: Option<NodeId>) -> Option<NodeId> {
    let mut current = start;
    while let Some(node) = current {
        if dom.is_element(node) {
            return Some(node);
        }
        current = dom.parent(node);
    }
    None
}

fn child_position(
    dom: &Dom,
    parent: NodeId,
    node: NodeId,
    known: Option<(NodeId, usize)>,
) -> Option<usize> {
    if let Some((known_parent, position)) = known {
        if known_parent == parent
            && dom
                .children(parent)
                .get(position)
                .is_some_and(|child| *child == node)
        {
            return Some(position);
        }
    }
    dom.children(parent)
        .iter()
        .position(|child| *child == node)
}

/// Match a selector against an element using an explicit worklist and a
/// deterministic step budget, avoiding recursive descendant backtracking and
/// unbounded stack growth.
pub(crate) fn match_selector_with_states(
    dom: &Dom,
    node: NodeId,
    selector: &Selector,
    states: &ResolvedStates,
) -> MatchOutcome {
    if !dom.is_element(node) {
        return MatchOutcome::NoMatch;
    }
    let parts = &selector.parts;
    let Some(last) = parts.len().checked_sub(1) else {
        return MatchOutcome::NoMatch;
    };
    let mut stack = vec![MatchWork::Match {
        node,
        part_index: last,
        sibling: None,
    }];
    // The initial candidate counts as the first matching step.
    let mut steps: usize = 1;
    while let Some(work) = stack.pop() {
        match work {
            MatchWork::Match {
                node: current,
                part_index,
                sibling,
            } => {
                let Some(part) = parts.get(part_index) else {
                    continue;
                };
                if !matches_compound(dom, current, &part.compound, states) {
                    continue;
                }
                if part_index == 0 {
                    return MatchOutcome::Matched;
                }
                let previous = part_index - 1;
                match part.combinator {
                    Combinator::None => {}
                    Combinator::Descendant => {
                        if let Some(candidate) =
                            next_element_ancestor(dom, dom.parent(current))
                        {
                            stack.push(MatchWork::AncestorCandidate {
                                candidate,
                                part_index: previous,
                            });
                        }
                    }
                    Combinator::Child => {
                        if let Some(parent) = dom
                            .parent(current)
                            .filter(|parent| dom.is_element(*parent))
                        {
                            steps = steps.saturating_add(1);
                            if steps > MAX_SELECTOR_MATCH_STEPS {
                                return MatchOutcome::BudgetExceeded;
                            }
                            stack.push(MatchWork::Match {
                                node: parent,
                                part_index: previous,
                                sibling: None,
                            });
                        }
                    }
                    Combinator::NextSibling => {
                        if let Some(parent) = dom.parent(current) {
                            let position = child_position(dom, parent, current, sibling);
                            if let Some(position) = position {
                                let children = dom.children(parent);
                                let previous_sibling = (0..position)
                                    .rev()
                                    .find(|index| dom.is_element(children[*index]));
                                if let Some(previous_position) = previous_sibling {
                                    steps = steps.saturating_add(1);
                                    if steps > MAX_SELECTOR_MATCH_STEPS {
                                        return MatchOutcome::BudgetExceeded;
                                    }
                                    stack.push(MatchWork::Match {
                                        node: children[previous_position],
                                        part_index: previous,
                                        sibling: Some((parent, previous_position)),
                                    });
                                }
                            }
                        }
                    }
                    Combinator::SubsequentSibling => {
                        if let Some(parent) = dom.parent(current) {
                            if let Some(position) = child_position(dom, parent, current, sibling) {
                                if position > 0 {
                                    stack.push(MatchWork::SiblingCandidate {
                                        parent,
                                        cursor: position,
                                        part_index: previous,
                                    });
                                }
                            }
                        }
                    }
                }
            }
            MatchWork::AncestorCandidate {
                candidate,
                part_index,
            } => {
                steps = steps.saturating_add(1);
                if steps > MAX_SELECTOR_MATCH_STEPS {
                    return MatchOutcome::BudgetExceeded;
                }
                // Schedule farther ancestors below the nearer candidate so
                // depth-first matching stays nearest-first (matching the
                // recursive semantics) while charging only visited candidates.
                if let Some(next) = next_element_ancestor(dom, dom.parent(candidate)) {
                    stack.push(MatchWork::AncestorCandidate {
                        candidate: next,
                        part_index,
                    });
                }
                stack.push(MatchWork::Match {
                    node: candidate,
                    part_index,
                    sibling: None,
                });
            }
            MatchWork::SiblingCandidate {
                parent,
                cursor,
                part_index,
            } => {
                let children = dom.children(parent);
                let mut cursor = cursor.min(children.len());
                while cursor > 0 {
                    cursor -= 1;
                    let candidate = children[cursor];
                    if !dom.is_element(candidate) {
                        continue;
                    }
                    steps = steps.saturating_add(1);
                    if steps > MAX_SELECTOR_MATCH_STEPS {
                        return MatchOutcome::BudgetExceeded;
                    }
                    if cursor > 0 {
                        stack.push(MatchWork::SiblingCandidate {
                            parent,
                            cursor,
                            part_index,
                        });
                    }
                    stack.push(MatchWork::Match {
                        node: candidate,
                        part_index,
                        sibling: Some((parent, cursor)),
                    });
                    break;
                }
            }
        }
    }
    MatchOutcome::NoMatch
}

/// Match a selector against an element without interaction states.
///
/// `:hover`, `:focus`, and `:active` never match; use
/// [`matches_with_states`] to force them. A selector whose matching budget is
/// exhausted is treated as non-matching.
#[must_use]
pub fn matches(dom: &Dom, node: NodeId, selector: &Selector) -> bool {
    matches_with_states(dom, node, selector, &ResolvedStates::default())
}

/// Match a selector against an element with forced interaction states. A
/// selector whose deterministic matching budget is exhausted is treated as
/// non-matching; the cascade reports a typed diagnostic for that case.
#[must_use]
pub fn matches_with_states(
    dom: &Dom,
    node: NodeId,
    selector: &Selector,
    states: &ResolvedStates,
) -> bool {
    matches!(
        match_selector_with_states(dom, node, selector, states),
        MatchOutcome::Matched
    )
}

#[cfg(test)]
mod tests {
    use super::{
        nth_matches, parse_selector_list, SelectorErrorKind, Specificity, MAX_SELECTOR_BYTES,
        MAX_SELECTOR_PARTS, MAX_SELECTOR_SIMPLE_SELECTORS,
    };

    #[test]
    fn computes_specificity_and_combinators() {
        let (selectors, errors) =
            parse_selector_list("#app .card > p[data-role=\"title\"]:first-child, div");
        assert!(errors.is_empty(), "{errors:?}");
        assert_eq!(selectors.len(), 2);
        assert_eq!(
            selectors.first().map(|selector| selector.specificity),
            Some(Specificity {
                inline: 0,
                ids: 1,
                classes: 3,
                elements: 1,
            })
        );
        assert_eq!(selectors.get(1).map(|selector| selector.parts.len()), Some(1));
    }

    #[test]
    fn rejects_pseudo_elements() {
        let (selectors, errors) = parse_selector_list("p::before");
        assert!(selectors.is_empty());
        assert!(!errors.is_empty());
    }

    #[test]
    fn parses_nth_child() {
        let (selectors, errors) = parse_selector_list("li:nth-child(2n+1)");
        assert!(errors.is_empty(), "{errors:?}");
        assert_eq!(selectors.len(), 1);
    }

    #[test]
    fn nth_matches_handles_i32_min_boundaries_without_overflow() {
        assert!(nth_matches(1, i32::MIN, 1));
        assert!(!nth_matches(i32::MIN, i32::MIN, 1));
        assert!(!nth_matches(-1, i32::MIN, 1));
        assert!(!nth_matches(0, i32::MIN, 1));
        assert!(nth_matches(0, i32::MIN, i128::from(i32::MIN)));
        assert!(!nth_matches(i32::MAX, i32::MIN, 1));
        assert!(nth_matches(-1, i32::MAX, 1));
        assert!(nth_matches(-1, i32::MAX, 2));
    }

    #[test]
    fn nth_matches_keeps_normal_an_plus_b_formulas() {
        assert!(nth_matches(2, 1, 1));
        assert!(!nth_matches(2, 1, 2));
        assert!(nth_matches(2, 1, 3));
        assert!(nth_matches(0, 2, 2));
        assert!(!nth_matches(0, 2, 1));
        assert!(nth_matches(-1, 3, 2));
        assert!(nth_matches(-1, 3, 3));
        assert!(!nth_matches(-1, 3, 4));
        assert!(nth_matches(-2, 5, 1));
        assert!(!nth_matches(-2, 5, 2));
        assert!(nth_matches(-2, 5, 5));
        assert!(!nth_matches(-2, 5, 7));
    }

    #[test]
    fn rejects_selectors_over_complexity_caps() {
        let too_long = "a".repeat(MAX_SELECTOR_BYTES + 1);
        let (selectors, errors) = parse_selector_list(&too_long);
        assert!(selectors.is_empty());
        assert!(errors.iter().any(|error| {
            error.kind == SelectorErrorKind::Complexity
                && error.message.contains("bytes")
                && error.message.contains("limit")
        }));

        let mut too_many_parts = String::new();
        for index in 0..=MAX_SELECTOR_PARTS {
            if index > 0 {
                too_many_parts.push(' ');
            }
            too_many_parts.push_str("div");
        }
        let (selectors, errors) = parse_selector_list(&too_many_parts);
        assert!(selectors.is_empty());
        assert!(errors.iter().any(|error| {
            error.kind == SelectorErrorKind::Complexity
                && error.message.contains("parts")
                && error.message.contains("limit")
        }));

        let many_classes = ".a".repeat(MAX_SELECTOR_SIMPLE_SELECTORS + 1);
        let (selectors, errors) = parse_selector_list(&many_classes);
        assert!(selectors.is_empty());
        assert!(errors.iter().any(|error| {
            error.kind == SelectorErrorKind::Complexity
                && error.message.contains("simple selectors")
                && error.message.contains("limit")
        }));
    }
}
