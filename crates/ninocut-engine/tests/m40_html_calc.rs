//! M40 HTML calc() v1 fidelity across appended rendering, materialized
//! text/metrics/radius, forced states, and HTML frame semantic export.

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

fn approx(actual: f32, expected: f32) {
    assert!(
        (actual - expected).abs() <= 0.05,
        "expected {expected}, got {actual}"
    );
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

fn calc_markup() -> &'static str {
    "<style>html,body{margin:0;font-family:'Noto Sans'}     #card{width:calc(20% + 10px);padding:calc(10px / 2);font-size:calc(1rem + 4px);     line-height:calc(1em + 10px);border-radius:calc(4px + 4px);background-color:#ff0000;     transform:translate(calc(10px + 5px),0px)}     #card:hover{width:calc(50% + 10px)}     </style><div id=\"card\">one two three four five six seven</div>"
}

#[test]
fn appended_html_supports_calc_without_compile_or_unsupported_warnings() {
    let (scene, _) = scene_with_html("calc-render", calc_markup(), Vec2::new(200.0, 120.0));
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
    for warning in &rendered.warnings {
        if warning.code == "html_invalid_value" || warning.code == "html_unsupported_value" {
            assert!(
                !warning.message.contains("calc()"),
                "supported calc() emitted {}: {}",
                warning.code,
                warning.message
            );
        }
    }
}

#[test]
fn materialized_html_preserves_calc_box_font_line_and_radius_metrics() {
    let (mut scene, host) =
        scene_with_html("calc-materialize", calc_markup(), Vec2::new(200.0, 120.0));
    let text = Mutex::new(TextRenderer::new(font_book()));
    let (created, warnings) =
        materialize_html_report(&mut scene, &host, &text).expect("materialize HTML");
    assert!(
        warnings.is_empty(),
        "unexpected materialize warnings: {warnings:?}"
    );
    assert!(!created.is_empty());

    // width 20% of 200 + 10 = 50 content + 10 horizontal padding = 60 border box.
    let background = scene.node(&id("html:card:bg")).expect("card background");
    let NodeKind::Rect { size, corner_radii } = &background.kind else {
        panic!("expected materialized background rect");
    };
    approx(size.x, 60.0);
    approx(corner_radii.top_left, 8.0);

    let mut lines = Vec::new();
    for index in 0..16 {
        let text_id = format!("html:card:text-{index}");
        let Some(node) = scene.node(&id(&text_id)) else {
            break;
        };
        let NodeKind::Text { style, box_size, .. } = &node.kind else {
            panic!("expected materialized text node {text_id}");
        };
        let box_size = match box_size {
            Some(ninocut_scene::TextBoxSize::Fixed(size)) => *size,
            other => panic!("expected fixed text box size, got {other:?}"),
        };
        lines.push((
            Vec2::new(node.transform.position.x, node.transform.position.y),
            box_size,
            style.font_size,
            style.line_height,
        ));
    }
    assert!(
        lines.len() >= 2,
        "calc width should wrap the card text: {lines:?}"
    );
    approx(lines[0].2, 20.0);
    approx(lines[0].3, 30.0 / 20.0);
    for pair in lines.windows(2) {
        approx(pair[1].0.y - pair[0].0.y, 30.0);
    }
}

#[test]
fn html_frame_semantic_export_emits_resolved_calc_values_and_hover_override() {
    let (scene, host) = scene_with_html("calc-export", calc_markup(), Vec2::new(200.0, 120.0));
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
    assert!(default.html.contains("data-ninocut-id=\"html:card\""));
    assert!(default.html.contains("width:60px;"));
    assert!(default.html.contains("font-size:20px;"));
    assert!(default.html.contains("line-height:30px;"));
    assert!(default.html.contains("border-radius:8px;"));
    assert!(default.html.contains("matrix(1,0,0,1,15,0)"));
    assert!(!default.html.contains("width:120px;"));

    let mut forced = ForcedStates::new();
    forced.insert_state("card", InteractionState::Hover);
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
    assert!(hovered.html.contains("width:120px;"));
    assert!(!hovered.html.contains("width:60px;"));
    assert!(hovered.html.contains("font-size:20px;"));
    assert!(hovered.html.contains("line-height:30px;"));
    assert!(hovered.html.contains("border-radius:8px;"));
    assert!(hovered.html.contains("matrix(1,0,0,1,15,0)"));
}
