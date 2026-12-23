//! M40 HTML long-word, word-break, break-spaces, and <pre> text-flow
//! fidelity across appended rendering, materialized text/metrics, forced
//! states, and HTML frame semantic export.

use std::sync::Mutex;

use ninocut_core::{Color, FrameRate, NodeId, Vec2};
use ninocut_engine::{
    materialize_html_report, AssetMap, ForcedStates, HtmlFrameExportOptions, HtmlStates,
    InteractionState, RenderOptions, SceneRenderer,
};
use ninocut_render::Backend;
use ninocut_scene::{Node, NodeKind, Scene};
use ninocut_text::{FontBook, TextRenderer};

fn id(value: &str) -> NodeId {
    NodeId::new(value).expect("node id")
}

fn rate() -> FrameRate {
    FrameRate::new(30, 1).expect("rate")
}

fn font_book() -> FontBook {
    let mut fonts = FontBook::empty();
    fonts
        .load_bytes(
            "NotoSans-Regular.ttf",
            include_bytes!("../../../assets/fonts/NotoSans-Regular.ttf").to_vec(),
        )
        .expect("bundled font loads");
    fonts
}

fn renderer() -> SceneRenderer {
    SceneRenderer::with_font_book(Backend::Cpu, font_book()).expect("CPU renderer")
}

fn scene_with_html(name: &str, markup: &str, size: Vec2) -> (Scene, NodeId) {
    let mut scene = Scene::new(size.x, size.y, Color::BLACK).expect("scene");
    let host = id(name);
    scene
        .add_node(Node::new(host.clone(), NodeKind::html(markup, size)))
        .expect("html node");
    (scene, host)
}

fn text_content(scene: &Scene, node_id: &str) -> String {
    match scene.node(&id(node_id)).map(|node| &node.kind) {
        Some(NodeKind::Text { content, .. }) => content.clone(),
        other => panic!("expected text node {node_id}, got {other:?}"),
    }
}

fn materialized_text_nodes(scene: &Scene, prefix: &str) -> Vec<(String, Vec2, Vec2)> {
    let mut nodes = Vec::new();
    for index in 0..64 {
        let node_id = format!("{prefix}:text-{index}");
        let Some(node) = scene.node(&id(&node_id)) else {
            break;
        };
        match &node.kind {
            NodeKind::Text {
                content, box_size, ..
            } => {
                let size = match box_size {
                    Some(ninocut_scene::TextBoxSize::Fixed(size)) => *size,
                    other => panic!("expected fixed text box size, got {other:?}"),
                };
                nodes.push((
                    content.clone(),
                    Vec2::new(node.transform.position.x, node.transform.position.y),
                    size,
                ));
            }
            other => panic!("expected text node {node_id}, got {other:?}"),
        }
    }
    nodes
}

#[test]
fn appended_html_supports_text_flow_properties_without_unsupported_warnings() {
    let markup = "<style>body{margin:0;font-family:'Noto Sans';font-size:16px;line-height:20px}\
        #wrap{width:60px;overflow-wrap:break-word}\
        #legacy{width:60px;word-wrap:break-word}\
        #any{width:60px;overflow-wrap:anywhere}\
        #all{width:60px;word-break:break-all}\
        #keep{width:60px;word-break:keep-all}\
        #bs{width:60px;white-space:break-spaces}\
        </style>\
        <div id=\"wrap\">supercalifragilisticexpialidocious</div>\
        <div id=\"legacy\">supercalifragilisticexpialidocious</div>\
        <div id=\"any\">supercalifragilisticexpialidocious</div>\
        <div id=\"all\">supercalifragilisticexpialidocious</div>\
        <div id=\"keep\">keep whole words</div>\
        <div id=\"bs\">aa   bb</div>";
    let (scene, _) = scene_with_html("text-flow-render", markup, Vec2::new(180.0, 180.0));
    let rendered = renderer()
        .render(
            &scene,
            &AssetMap::new(),
            0,
            rate(),
            RenderOptions::default(),
        )
        .expect("render");
    assert!(
        !rendered
            .warnings
            .iter()
            .any(|warning| warning.code == "html_compile_error"),
        "HTML compilation failed: {:?}",
        rendered.warnings
    );
    for property in ["overflow-wrap", "word-wrap", "word-break", "white-space"] {
        assert!(
            rendered.warnings.iter().all(|warning| {
                !(warning.code == "html_unsupported_property"
                    && warning.message.contains(property))
            }),
            "supported {property} emitted unsupported-property warning: {:?}",
            rendered.warnings
        );
        assert!(
            rendered.warnings.iter().all(|warning| {
                !(warning.code == "html_unsupported_value"
                    && warning.message.contains(property))
            }),
            "supported {property} emitted unsupported-value warning: {:?}",
            rendered.warnings
        );
    }
}

#[test]
fn materialized_html_breaks_long_words_and_preserves_pre_text() {
    let markup = "<style>body{margin:0;font-family:'Noto Sans';font-size:20px;line-height:24px}\
        #normal{width:60px}\
        #breakword{width:60px;overflow-wrap:break-word}\
        #anywhere{width:60px;overflow-wrap:anywhere}\
        #breakall{width:60px;word-break:break-all}\
        </style>\
        <div id=\"normal\">abcdefghijklmnop</div>\
        <div id=\"breakword\">abcdefghijklmnop</div>\
        <div id=\"anywhere\">abcdefghijklmnop</div>\
        <div id=\"breakall\">abcdefghijklmnop</div>\
        <pre id=\"pre\">aa  bb\ncc\tdd</pre>";
    let (mut scene, host) =
        scene_with_html("text-flow-materialize", markup, Vec2::new(200.0, 300.0));
    let text = Mutex::new(TextRenderer::new(font_book()));
    let (created, warnings) =
        materialize_html_report(&mut scene, &host, &text).expect("materialize HTML");
    assert!(
        warnings.is_empty(),
        "unexpected materialize warnings: {warnings:?}"
    );
    assert!(!created.is_empty());

    let normal = materialized_text_nodes(&scene, "html:normal");
    assert_eq!(normal.len(), 1);
    assert_eq!(normal[0].0, "abcdefghijklmnop");

    for element in ["breakword", "anywhere", "breakall"] {
        let nodes = materialized_text_nodes(&scene, &format!("html:{element}"));
        assert!(
            nodes.len() > 1,
            "{element} should split the long word: {nodes:?}"
        );
        let joined: String = nodes.iter().map(|(content, _, _)| content.as_str()).collect();
        assert_eq!(joined, "abcdefghijklmnop");
        for pair in nodes.windows(2) {
            assert!(
                pair[1].1.y > pair[0].1.y,
                "{element} lines must advance vertically: {nodes:?}"
            );
            assert!(
                (pair[1].1.y - pair[0].1.y - 24.0).abs() < 0.05,
                "{element} lines must advance by line-height: {nodes:?}"
            );
        }
        let first = &nodes[0];
        assert!(
            first.2.x <= 61.0,
            "{element} first line width must fit the 60px box: {nodes:?}"
        );
    }

    let pre = materialized_text_nodes(&scene, "html:pre");
    assert_eq!(pre.len(), 2);
    assert_eq!(pre[0].0, "aa  bb");
    assert!(pre[1].0.starts_with("cc"), "{:?}", pre[1].0);
    assert!(pre[1].0.ends_with("dd"), "{:?}", pre[1].0);
    assert!(!pre[1].0.contains('\t'), "tabs expand to spaces: {:?}", pre[1].0);
    assert!(
        (pre[1].1.y - pre[0].1.y - 24.0).abs() < 0.05,
        "pre lines must advance by line-height: {pre:?}"
    );
}

#[test]
fn html_frame_semantic_export_reflects_text_flow_and_forced_override() {
    let markup = "<style>body{margin:0;font-family:'Noto Sans';font-size:16px;line-height:20px}\
        #flow{width:60px;overflow-wrap:normal;word-break:normal}\
        #flow:hover{overflow-wrap:anywhere;word-break:break-all}\
        #static{width:60px;overflow-wrap:break-word;word-break:keep-all}\
        </style>\
        <div id=\"flow\">supercalifragilisticexpialidocious</div>\
        <div id=\"static\">supercalifragilisticexpialidocious</div>\
        <pre id=\"code\">aa   bb</pre>";
    let (scene, host) = scene_with_html("text-flow-export", markup, Vec2::new(200.0, 240.0));
    let renderer = renderer();

    let default = renderer
        .export_html_frame(
            &scene,
            &AssetMap::new(),
            &HtmlStates::new(),
            &[],
            HtmlFrameExportOptions::new(0, rate()),
        )
        .expect("default export");
    assert!(!default.html.contains("<script"));
    assert!(default.html.contains("\"mode\":\"semantic\""));
    assert!(
        default.html.contains("overflow-wrap:break-word;"),
        "static break-word CSS missing"
    );
    assert!(
        default.html.contains("word-break:keep-all;"),
        "static keep-all CSS missing"
    );
    assert!(default.html.contains(">supercalifragilisticexpialidocious</div>"));
    assert!(!default.html.contains("overflow-wrap:anywhere;"));
    assert!(default.html.contains("white-space:pre;"));
    assert!(default.html.contains(">aa   bb</div>"));
    let default_text_nodes = default.html.matches("data-part=\"html-text\"").count();

    let mut forced = ForcedStates::new();
    forced.insert_state("flow", InteractionState::Hover);
    let mut states = HtmlStates::new();
    states.insert(host, forced);
    let hovered = renderer
        .export_html_frame(
            &scene,
            &AssetMap::new(),
            &states,
            &[],
            HtmlFrameExportOptions::new(0, rate()),
        )
        .expect("hovered export");
    assert!(
        hovered.html.contains("overflow-wrap:anywhere;"),
        "forced overflow-wrap CSS missing"
    );
    assert!(
        hovered.html.contains("word-break:break-all;"),
        "forced word-break CSS missing"
    );
    assert!(!hovered.html.contains(">supercalifragilisticexpialidocious</div>"));
    let hovered_text_nodes = hovered.html.matches("data-part=\"html-text\"").count();
    assert!(
        hovered_text_nodes > default_text_nodes,
        "forced long-word breaking must add text lines: {default_text_nodes} -> {hovered_text_nodes}"
    );
    assert!(hovered.html.contains(">aa   bb</div>"));
}
