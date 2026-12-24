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
            Component::Number(value) => {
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

fn parse_group(group: &[Component]) -> Result<Selector, String> {
    let normalized = syntax::normalize_whitespace(group);
    let trimmed = trim(&normalized);
    if trimmed.is_empty() {
        return Err("empty selector".to_owned());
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
                    return Err("misplaced child combinator".to_owned());
                }
                combinator = Combinator::Child;
                pending_whitespace = false;
                dangling_combinator = true;
                index += 1;
            }
            Some(Component::Delim('+')) => {
                if parts.is_empty() || !matches!(combinator, Combinator::None | Combinator::Descendant) {
                    return Err("misplaced adjacent-sibling combinator".to_owned());
                }
                combinator = Combinator::NextSibling;
                pending_whitespace = false;
                dangling_combinator = true;
                index += 1;
            }
            Some(Component::Delim('~')) => {
                if parts.is_empty() || !matches!(combinator, Combinator::None | Combinator::Descendant) {
                    return Err("misplaced general-sibling combinator".to_owned());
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
                        return Err("compound selectors must be separated by whitespace".to_owned());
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
                    return Err(message);
                }
                if compound.is_empty() {
                    return Err("empty compound selector".to_owned());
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
        return Err("empty selector".to_owned());
    }
    if dangling_combinator {
        return Err("selector ends with a combinator".to_owned());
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
pub(crate) fn parse_selector_list(text: &str) -> (Vec<Selector>, Vec<String>) {
    let parsed = match components(text) {
        Ok(parsed) => parsed,
        Err(error) => return (Vec::new(), vec![error.to_string()]),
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
        errors.push("empty selector list".to_owned());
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

fn nth_matches(a: i32, b: i32, position: i32) -> bool {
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
                let position = dom.element_index(node).map_or(0, |index| index as i32 + 1);
                nth_matches(a, b, position)
            }
        };
        if !matches {
            return false;
        }
    }
    true
}

fn matches_from(
    dom: &Dom,
    node: NodeId,
    parts: &[SelectorPart],
    index: usize,
    states: &ResolvedStates,
) -> bool {
    let Some(part) = parts.get(index) else {
        return true;
    };
    if !matches_compound(dom, node, &part.compound, states) {
        return false;
    }
    if index == 0 {
        return true;
    }
    match part.combinator {
        Combinator::None => index == 0,
        Combinator::Descendant => dom.ancestors(node).any(|ancestor| {
            dom.is_element(ancestor) && matches_from(dom, ancestor, parts, index - 1, states)
        }),
        Combinator::Child => dom
            .parent(node)
            .filter(|parent| dom.is_element(*parent))
            .is_some_and(|parent| matches_from(dom, parent, parts, index - 1, states)),
        Combinator::NextSibling => dom
            .previous_element_sibling(node)
            .is_some_and(|sibling| matches_from(dom, sibling, parts, index - 1, states)),
        Combinator::SubsequentSibling => {
            let mut sibling = dom.previous_element_sibling(node);
            while let Some(current) = sibling {
                if matches_from(dom, current, parts, index - 1, states) {
                    return true;
                }
                sibling = dom.previous_element_sibling(current);
            }
            false
        }
    }
}

/// Match a selector against an element without interaction states.
///
/// `:hover`, `:focus`, and `:active` never match; use
/// [`matches_with_states`] to force them.
#[must_use]
pub fn matches(dom: &Dom, node: NodeId, selector: &Selector) -> bool {
    matches_with_states(dom, node, selector, &ResolvedStates::default())
}

/// Match a selector against an element with forced interaction states.
#[must_use]
pub fn matches_with_states(
    dom: &Dom,
    node: NodeId,
    selector: &Selector,
    states: &ResolvedStates,
) -> bool {
    if !dom.is_element(node) {
        return false;
    }
    matches_from(
        dom,
        node,
        &selector.parts,
        selector.parts.len().saturating_sub(1),
        states,
    )
}

#[cfg(test)]
mod tests {
    use super::{parse_selector_list, Specificity};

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

}
