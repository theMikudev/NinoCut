//! M40 HTML white-space fidelity across appended rendering, materialized
//! text content/metrics, forced states, and HTML frame semantic export.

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

#[test]
fn appended_html_supports_white_space_without_unsupported_warnings() {
    let markup = "<style>body{margin:0;font-family:'Noto Sans';font-size:16px;line-height:20px}\
        #normal{width:1px;white-space:normal}#nowrap{width:1px;white-space:nowrap}\
        #pre{white-space:pre}#prewrap{width:1px;white-space:pre-wrap}#preline{white-space:pre-line}\
        </style>\
        <div id=\"normal\">aa   bb</div><div id=\"nowrap\">cc   dd</div>\
        <div id=\"pre\">ee  ff\ngg\thh</div><div id=\"prewrap\">ii   jj</div>\
        <div id=\"preline\">kk   ll\nmm\tnn</div>";
    let (scene, _) = scene_with_html("white-space-render", markup, Vec2::new(160.0, 140.0));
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
    assert!(
        rendered.warnings.iter().all(|warning| {
            !(warning.code == "html_unsupported_property"
                && warning.message.contains("white-space"))
        }),
        "supported white-space emitted unsupported-property warning: {:?}",
        rendered.warnings
    );
    assert!(
        rendered.warnings.iter().all(|warning| {
            !(warning.code == "html_unsupported_value"
                && warning.message.contains("white-space"))
        }),
        "supported white-space emitted unsupported-value warning: {:?}",
        rendered.warnings
    );
}

#[test]
fn materialized_html_preserves_white_space_text_and_line_metrics() {
    let markup = "<style>body{margin:0;font-family:'Noto Sans';font-size:20px;line-height:24px}\
        #normal{width:1px;white-space:normal}#nowrap{width:1px;white-space:nowrap}\
        #pre{width:1px;white-space:pre}#prewrap{width:1px;white-space:pre-wrap}\
        </style>\
        <div id=\"normal\">aa   bb</div><div id=\"nowrap\">cc   dd</div>\
        <div id=\"pre\">ee  ff\ngg\thh</div><div id=\"prewrap\">ii   jj</div>";
    let (mut scene, host) = scene_with_html("white-space-materialize", markup, Vec2::new(180.0, 140.0));
    let text = Mutex::new(TextRenderer::new(font_book()));
    let (created, warnings) =
        materialize_html_report(&mut scene, &host, &text).expect("materialize HTML");
    assert!(warnings.is_empty(), "unexpected materialize warnings: {warnings:?}");
    assert!(!created.is_empty());

    assert_eq!(text_content(&scene, "html:normal:text-0"), "aa");
    assert_eq!(text_content(&scene, "html:normal:text-1"), "bb");
    assert!(scene.node(&id("html:normal:text-2")).is_none());

    assert_eq!(text_content(&scene, "html:nowrap:text-0"), "cc dd");
    assert!(scene.node(&id("html:nowrap:text-1")).is_none());

    assert_eq!(text_content(&scene, "html:pre:text-0"), "ee  ff");
    let pre_second = text_content(&scene, "html:pre:text-1");
    assert!(pre_second.starts_with("gg"), "{pre_second:?}");
    assert!(pre_second.ends_with("hh"), "{pre_second:?}");
    assert!(!pre_second.contains('\t'), "tabs must expand deterministically: {pre_second:?}");
    let pre_middle = &pre_second[2..pre_second.len() - 2];
    assert!(
        !pre_middle.is_empty() && pre_middle.chars().all(|character| character == ' '),
        "tab must expand to spaces: {pre_second:?}"
    );
    let first = scene.node(&id("html:pre:text-0")).expect("first pre line");
    let second = scene.node(&id("html:pre:text-1")).expect("second pre line");
    assert!(
        (second.transform.position.y - first.transform.position.y - 24.0).abs() < 0.05,
        "pre lines must advance by line-height: {} vs {}",
        first.transform.position.y,
        second.transform.position.y
    );

    assert_eq!(text_content(&scene, "html:prewrap:text-0"), "ii   ");
    assert_eq!(text_content(&scene, "html:prewrap:text-1"), "jj");
}

#[test]
fn html_frame_semantic_export_reports_white_space_and_forced_override() {
    let markup = "<style>body{margin:0;font-family:'Noto Sans';font-size:16px;line-height:20px}\
        #pre{white-space:pre}#nowrap{width:1px;white-space:nowrap}#nowrap:hover{white-space:pre}\
        </style><div id=\"pre\">aa  bb\ncc\tdd</div><div id=\"nowrap\">ee   ff</div>";
    let (scene, host) = scene_with_html("white-space-export", markup, Vec2::new(180.0, 120.0));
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
    assert!(
        default.html.contains("\"mode\":\"semantic\""),
        "HTML frame metadata must select semantic mode: {}",
        &default.html[..default.html.len().min(600)]
    );
    assert!(default.html.contains("data-ninocut-id=\"html:pre\""));
    assert!(default.html.contains("white-space:pre;"));
    assert!(default.html.contains(">aa  bb</div>"));
    assert!(default.html.contains("white-space:nowrap;"));
    assert!(default.html.contains(">ee ff</div>"));
    assert!(!default.html.contains(">ee   ff</div>"));

    let mut forced = ForcedStates::new();
    forced.insert_state("nowrap", InteractionState::Hover);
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
    assert!(hovered.html.contains(">ee   ff</div>"));
    assert!(!hovered.html.contains(">ee ff</div>"));
}
