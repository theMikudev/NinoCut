//! HTML parsing into the arena DOM.
//!
//! `html5ever` implements the WHATWG tree-construction rules, so void
//! elements, entities, implied `html`/`head`/`body`, and malformed markup are
//! handled by a conforming parser. Parsing itself is infallible for in-memory
//! UTF-8; tree-construction errors are surfaced as diagnostics.

use html5ever::tendril::TendrilSink;
use html5ever::tree_builder::TreeBuilderOpts;
use html5ever::{parse_document, ParseOpts};
use markup5ever_rcdom::{Handle, NodeData, RcDom};

use crate::diagnostics::{Diagnostic, DiagnosticCode, Diagnostics, Severity};
use crate::dom::{assign_scene_ids, Attribute, Dom, DomNode, DomPath, NodeId, NodeKind};
use crate::error::CompileError;

/// Elements with defined parsing, styling, and layout behavior.
///
/// Elements outside this set still parse and appear in the DOM; layout treats
/// them as inline and emits an `unsupported_element` diagnostic.
pub const SUPPORTED_ELEMENTS: &[&str] = &[
    "a", "address", "article", "aside", "b", "base", "big", "blockquote", "body", "br",
    "button", "code", "dd", "div", "dl", "dt", "em", "figcaption", "figure", "footer",
    "form", "h1", "h2", "h3", "h4", "h5", "h6", "head", "header", "hr", "html", "i",
    "img", "input", "label", "li", "link", "main", "meta", "nav", "noscript", "ol", "p",
    "pre", "script", "section", "small", "span", "strong", "style", "title", "u", "ul",
];

/// Whether an element name belongs to the supported set.
#[must_use]
pub fn is_supported_element(local_name: &str) -> bool {
    let lower = local_name.to_ascii_lowercase();
    SUPPORTED_ELEMENTS.contains(&lower.as_str())
}

struct Counter {
    elements: usize,
    texts: usize,
    comments: usize,
    doctypes: usize,
}

impl Default for Counter {
    fn default() -> Self {
        Self {
            elements: 0,
            texts: 0,
            comments: 0,
            doctypes: 0,
        }
    }
}

fn next_index(counter: &mut Counter, kind: &NodeKind) -> (usize, String) {
    match kind {
        NodeKind::Element { local_name, .. } => {
            let index = counter.elements;
            counter.elements = counter.elements.saturating_add(1);
            (index, local_name.clone())
        }
        NodeKind::Text { .. } => {
            let index = counter.texts;
            counter.texts = counter.texts.saturating_add(1);
            (index, "text".to_owned())
        }
        NodeKind::Comment { .. } => {
            let index = counter.comments;
            counter.comments = counter.comments.saturating_add(1);
            (index, "comment".to_owned())
        }
        NodeKind::Doctype { .. } => {
            let index = counter.doctypes;
            counter.doctypes = counter.doctypes.saturating_add(1);
            (index, "doctype".to_owned())
        }
        NodeKind::ProcessingInstruction { .. } => {
            let index = counter.comments;
            counter.comments = counter.comments.saturating_add(1);
            (index, "pi".to_owned())
        }
        NodeKind::Document => (0, "document".to_owned()),
    }
}

fn convert_kind(data: &NodeData) -> Option<NodeKind> {
    match data {
        NodeData::Document => Some(NodeKind::Document),
        NodeData::Doctype { name, .. } => Some(NodeKind::Doctype {
            name: name.to_string(),
        }),
        NodeData::Text { contents } => Some(NodeKind::Text {
            contents: contents.borrow().to_string(),
        }),
        NodeData::Comment { contents } => Some(NodeKind::Comment {
            contents: contents.to_string(),
        }),
        NodeData::Element { name, attrs, .. } => Some(NodeKind::Element {
            local_name: name.local.to_string(),
            namespace: name.ns.to_string(),
            attributes: attrs
                .borrow()
                .iter()
                .map(|attribute| Attribute {
                    name: attribute.name.local.to_string(),
                    value: attribute.value.to_string(),
                })
                .collect(),
        }),
        NodeData::ProcessingInstruction { target, contents } => {
            Some(NodeKind::ProcessingInstruction {
                target: target.to_string(),
                data: contents.to_string(),
            })
        }
    }
}

/// Parse an HTML document into the arena representation.
///
/// `max_elements` bounds the number of arena nodes; exceeding it returns
/// [`CompileError::ResourceLimit`] instead of exhausting memory.
pub(crate) fn parse_html(
    source: &str,
    max_elements: usize,
    diagnostics: &mut Diagnostics,
) -> Result<Dom, CompileError> {
    // Node markup is authored as document fragments, not standalone files.
    // `iframe_srcdoc` parsing keeps no-quirks defaults and suppresses the
    // HTML5 parser's missing-doctype error for otherwise valid fragments such
    // as `<div style="..."></div>` while still reporting real tree errors.
    // `exact_errors` adds the offending token and insertion mode to messages.
    let options = ParseOpts {
        tree_builder: TreeBuilderOpts {
            iframe_srcdoc: true,
            exact_errors: true,
            ..TreeBuilderOpts::default()
        },
        ..ParseOpts::default()
    };
    let rc: RcDom = parse_document(RcDom::default(), options).one(source);

    for error in rc.errors.borrow().iter() {
        // html5ever's RcDom sink exposes parse-error strings without source
        // line/column/offset spans; exact_errors adds the offending token and
        // insertion mode when the tree builder knows them.
        diagnostics.push(Diagnostic::new(
            Severity::Warning,
            DiagnosticCode::MalformedHtml,
            format!("HTML tree-construction error: {error}"),
        ));
    }

    let mut nodes = Vec::new();
    let mut counters: Vec<Counter> = Vec::new();
    let doc_id = NodeId::new(0);
    nodes.push(DomNode {
        parent: None,
        children: Vec::new(),
        kind: NodeKind::Document,
        path: DomPath::new("#document"),
        scene_id: None,
        source_order: 0,
    });
    counters.push(Counter::default());

    let mut stack: Vec<(Handle, NodeId)> = Vec::new();
    let mut cleanup: Vec<Handle> = Vec::new();
    let document_children: Vec<Handle> = rc.document.children.borrow().iter().cloned().collect();
    rc.document.children.borrow_mut().clear();
    for child in document_children.into_iter().rev() {
        stack.push((child, doc_id));
    }
    // Drop the parser DOM's document handle only after its children were moved.
    drop(rc);

    while let Some((handle, parent)) = stack.pop() {
        let Some(kind) = convert_kind(&handle.data) else {
            continue;
        };
        if nodes.len() >= max_elements {
            // Iteratively tear down the current handle and every unprocessed
            // parser subtree so a deep malicious document cannot overflow the
            // stack while dropping. The current handle still owns its children
            // because it has not been converted into the arena yet, so it must
            // join the iterative cleanup before returning.
            cleanup.extend(stack.drain(..).map(|(handle, _)| handle));
            cleanup.push(handle);
            while let Some(handle) = cleanup.pop() {
                let children: Vec<Handle> = handle.children.borrow().iter().cloned().collect();
                handle.children.borrow_mut().clear();
                if let NodeData::Element {
                    template_contents, ..
                } = &handle.data
                {
                    if let Some(template) = template_contents.borrow_mut().take() {
                        cleanup.push(template);
                    }
                }
                cleanup.extend(children);
            }
            return Err(CompileError::ResourceLimit {
                resource: "elements",
                limit: max_elements,
                actual: nodes.len().saturating_add(1),
            });
        }
        let parent_path = nodes
            .get(parent.index())
            .map(|node| node.path.as_str().to_owned())
            .unwrap_or_default();
        let counter = counters
            .get_mut(parent.index())
            .ok_or(CompileError::HtmlParse {
                message: "internal arena parent is missing".to_owned(),
            })?;
        let (index, segment) = next_index(counter, &kind);
        let id = NodeId::new(nodes.len());
        let path = DomPath::new(format!("{parent_path}/{segment}[{index}]"));
        let source_order = nodes.len();
        nodes.push(DomNode {
            parent: Some(parent),
            children: Vec::new(),
            kind,
            path,
            scene_id: None,
            source_order,
        });
        counters.push(Counter::default());
        if let Some(parent_node) = nodes.get_mut(parent.index()) {
            parent_node.children.push(id);
        }

        let children: Vec<Handle> = handle.children.borrow().iter().cloned().collect();
        // Empty the parser node so dropping a deep tree is iterative, not recursive.
        handle.children.borrow_mut().clear();
        if let NodeData::Element {
            template_contents, ..
        } = &handle.data
        {
            if let Some(template) = template_contents.borrow_mut().take() {
                // Template contents are not rendered; discard them iteratively.
                cleanup.push(template);
            }
        }
        for child in children.into_iter().rev() {
            stack.push((child, id));
        }
    }

    while let Some(handle) = cleanup.pop() {
        let children: Vec<Handle> = handle.children.borrow().iter().cloned().collect();
        handle.children.borrow_mut().clear();
        if let NodeData::Element {
            template_contents, ..
        } = &handle.data
        {
            if let Some(template) = template_contents.borrow_mut().take() {
                cleanup.push(template);
            }
        }
        for child in children {
            cleanup.push(child);
        }
    }

    let mut dom = Dom::new(nodes, doc_id);
    assign_scene_ids(&mut dom, diagnostics);

    for id in dom.elements() {
        if let Some(name) = dom.node(id).and_then(DomNode::local_name) {
            if !is_supported_element(name) {
                let path = dom
                    .node(id)
                    .map(|node| node.path.as_str().to_owned())
                    .unwrap_or_default();
                diagnostics.push(
                    Diagnostic::new(
                        Severity::Warning,
                        DiagnosticCode::UnsupportedElement,
                        format!(
                            "element <{name}> is outside the supported HTML subset; it is laid out as inline"
                        ),
                    )
                    .with_element(path),
                );
            }
        }
    }

    Ok(dom)
}

/// Text of every `<style>` element, in document order.
pub(crate) fn embedded_styles(dom: &Dom) -> Vec<String> {
    dom.elements()
        .filter_map(|id| {
            let node = dom.node(id)?;
            if node.local_name()? .eq_ignore_ascii_case("style") {
                Some(dom.text_content(id))
            } else {
                None
            }
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use crate::diagnostics::Diagnostics;

    use super::parse_html;

    #[test]
    fn parses_void_elements_and_entities() {
        let mut diagnostics = Diagnostics::default();
        let dom = parse_html(
            "<!doctype html><p>a &amp; b<br>c<img src=x></p>",
            1000,
            &mut diagnostics,
        )
        .expect("parse");
        let p = dom
            .elements()
            .find(|id| dom.node(*id).and_then(|n| n.local_name()) == Some("p"))
            .expect("p element");
        let names: Vec<&str> = dom
            .children(p)
            .iter()
            .filter_map(|id| dom.node(*id).and_then(|n| n.local_name()))
            .collect();
        assert_eq!(names, vec!["br", "img"]);
        let text = dom.text_content(p);
        assert!(text.contains("a & b"));
    }

    #[test]
    fn fragments_without_doctype_do_not_emit_parser_errors() {
        for source in [
            r#"<div style="width:100px;height:100px;border:10px solid #ffffff;border-radius:50%"></div>"#,
            r#"<div style="width:400px;height:200px;background:radial-gradient(circle at 0% 42%, rgba(185,200,235,0.55) 0%, rgba(0,0,0,0) 62%), #050608"></div>"#,
        ] {
            let mut diagnostics = Diagnostics::default();
            let dom = parse_html(source, 1000, &mut diagnostics).expect("parse");
            assert!(dom
                .elements()
                .any(|id| dom.node(id).and_then(|n| n.local_name()) == Some("div")));
            assert!(
                diagnostics.is_empty(),
                "fragment should parse without diagnostics: {diagnostics:?}"
            );
        }
    }

    #[test]
    fn resource_limit_tears_down_deep_unprocessed_subtree_iteratively() {
        use crate::error::CompileError;

        // The limit is reached while the popped handle still owns a deep
        // unprocessed tail. Returning must drain that subtree iteratively
        // instead of letting RcDom's recursive drop overflow the stack.
        let depth = 80_000;
        let mut source = String::with_capacity(depth * 11);
        for _ in 0..depth {
            source.push_str("<div>");
        }
        for _ in 0..depth {
            source.push_str("</div>");
        }
        let mut diagnostics = Diagnostics::default();
        let error = parse_html(&source, 4, &mut diagnostics).expect_err("element limit");
        assert!(matches!(
            error,
            CompileError::ResourceLimit {
                resource: "elements",
                limit: 4,
                actual: 5
            }
        ));
    }

    #[test]
    fn recovers_from_malformed_markup() {
        let mut diagnostics = Diagnostics::default();
        let dom = parse_html(
            "<div><p>one<div>two</div></div></div>",
            1000,
            &mut diagnostics,
        )
        .expect("parse");
        let divs = dom
            .elements()
            .filter(|id| dom.node(*id).and_then(|n| n.local_name()) == Some("div"))
            .count();
        assert_eq!(divs, 2);
        assert!(!diagnostics.is_empty());
    }
}
