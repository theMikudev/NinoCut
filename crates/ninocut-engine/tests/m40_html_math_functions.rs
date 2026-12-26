//! M40 HTML min()/max()/clamp() math-function fidelity across appended
//! rendering, materialized box/text/radius metrics, forced states, semantic
//! export, and deferred canonical CSS.

use std::sync::Mutex;

use ninocut_core::{Color, FrameRate, NodeId, Vec2};
use ninocut_engine::{
    materialize_html_report, AssetMap, ForcedStates, HtmlFrameExportOptions, HtmlStates,
    InteractionState, RenderOptions, SceneRenderer,
};
use ninocut_render::Backend;
use ninocut_scene::{Node, NodeKind, Scene};
use ninocut_text::{FontBook, TextRenderer};

const CARD_STYLE: &str = r#"html,body{margin:0;font-family:'Noto Sans'} #card{width:min(40%, 70px);padding:clamp(4px, 5%, 12px);font-size:min(150%, 24px);line-height:clamp(18px, 125%, 30px);border-radius:min(50%, 10px);background-color:#ff0000;transform:translate(max(5px, 2%), 0px)} #card:hover{width:max(50%, 80px)}"#;
const BG_STYLE: &str = r#"#bg{position:absolute;left:0;top:0;width:200px;height:100px;background-image:linear-gradient(90deg,#ff0000,#0000ff);background-position:min(50%, 120px) max(25%, 40px);background-size:min(50%, 80px) max(20%, 30px);background-repeat:no-repeat}"#;
const CARD_HTML: &str = r#"<div id="card">one two three four five six seven</div>"#;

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

fn card_markup() -> String {
    format!("<style>{}</style>{}", CARD_STYLE, CARD_HTML)
}

fn export_markup() -> String {
    format!(
        "<style>{} {}</style>{}<div id=\"bg\"></div>",
        CARD_STYLE, BG_STYLE, CARD_HTML
    )
}

#[test]
fn appended_html_supports_math_functions_without_compile_or_unsupported_warnings() {
    let markup = export_markup();
    let (scene, _) = scene_with_html("math-render", &markup, Vec2::new(200.0, 120.0));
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
                "supported math function emitted {}: {}",
                warning.code,
                warning.message
            );
        }
    }
}

#[test]
fn materialized_html_preserves_math_box_font_line_and_radius_metrics() {
    let markup = card_markup();
    let (mut scene, host) =
        scene_with_html("math-materialize", &markup, Vec2::new(200.0, 120.0));
    let text = Mutex::new(TextRenderer::new(font_book()));
    let (created, warnings) =
        materialize_html_report(&mut scene, &host, &text).expect("materialize HTML");
    assert!(
        warnings.is_empty(),
        "unexpected materialize warnings: {warnings:?}"
    );
    assert!(!created.is_empty());

    // width min(40% of 200, 70) = 70 content + 20 horizontal padding = 90 box.
    let background = scene.node(&id("html:card:bg")).expect("card background");
    let NodeKind::Rect { size, corner_radii } = &background.kind else {
        panic!("expected materialized background rect");
    };
    approx(size.x, 90.0);
    approx(corner_radii.top_left, 10.0);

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
        "min() width should wrap the card text: {lines:?}"
    );
    approx(lines[0].2, 24.0);
    approx(lines[0].3, 30.0 / 24.0);
    for pair in lines.windows(2) {
        approx(pair[1].0.y - pair[0].0.y, 30.0);
    }
}

#[test]
fn html_frame_semantic_export_emits_math_values_canonical_css_and_hover_override() {
    let markup = export_markup();
    let (scene, host) = scene_with_html("math-export", &markup, Vec2::new(200.0, 120.0));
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
    assert!(default.html.contains("width:90px;"));
    assert!(default.html.contains("font-size:24px;"));
    assert!(default.html.contains("line-height:30px;"));
    assert!(default.html.contains("border-radius:10px;"));
    assert!(default.html.contains("matrix(1,0,0,1,5,0)"));
    assert!(default.html.contains(
        "background-position:min(50%, 120px) max(25%, 40px);"
    ));
    assert!(default.html.contains(
        "background-size:min(50%, 80px) max(20%, 30px);"
    ));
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
    assert!(!hovered.html.contains("width:90px;"));
    assert!(hovered.html.contains("font-size:24px;"));
    assert!(hovered.html.contains("line-height:30px;"));
    assert!(hovered.html.contains("border-radius:10px;"));
    assert!(hovered.html.contains("matrix(1,0,0,1,5,0)"));
}
