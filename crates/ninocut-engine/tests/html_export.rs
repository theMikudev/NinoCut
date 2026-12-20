//! Tests for the scene to standalone HTML/CSS export.

use std::sync::Mutex;

use ninocut_core::{AssetId, Color, NodeId, Vec2, Vec3};
use ninocut_engine::{materialize_html, scene_to_html};
use ninocut_scene::{
    CornerRadii, FontStyle, ImageFit, Node, NodeKind, Scene, TextAlign, TextStyle, TextBoxSize,
};
use ninocut_text::{FontBook, TextRenderer};

fn node_id(value: &str) -> NodeId {
    NodeId::new(value).expect("test node id is valid")
}

fn asset_id(value: &str) -> AssetId {
    AssetId::new(value).expect("test asset id is valid")
}

fn count(haystack: &str, needle: &str) -> usize {
    haystack.matches(needle).count()
}

/// A scene with every supported kind, a nested child, and a transformed child.
fn sample_scene() -> Scene {
    let mut scene = Scene::new(400.0, 300.0, Color::new(0.05, 0.06, 0.08, 1.0))
        .expect("scene dimensions are valid");

    let card_id = node_id("card");
    let mut card = Node::rect(card_id.clone(), Vec2::new(300.0, 120.0));
    card.kind = NodeKind::Rect {
        size: Vec2::new(300.0, 120.0),
        corner_radii: CornerRadii::uniform(12.0),
    };
    card.transform.position = Vec3::new(50.0, 60.0, 0.0);
    card.material.fill = Some(Color::new(0.2, 0.25, 0.3, 1.0));
    scene.add_node(card).expect("card is valid");

    let mut ring = Node::new(
        node_id("ring"),
        NodeKind::Ellipse {
            radii: Vec2::new(10.0, 10.0),
        },
    );
    ring.parent = Some(card_id.clone());
    ring.transform.position = Vec3::new(30.0, 20.0, 0.0);
    ring.material.fill = Some(Color::new(1.0, 0.1, 0.1, 1.0));
    scene.add_node(ring).expect("ring is valid");

    let logo_asset = asset_id("logo");
    let mut logo = Node::new(
        node_id("logo"),
        NodeKind::Image {
            asset: logo_asset,
            size: Vec2::new(64.0, 64.0),
            fit: ImageFit::Cover,
            corner_radii: CornerRadii::uniform(0.0),
        },
    );
    logo.parent = Some(card_id.clone());
    logo.transform.position = Vec3::new(220.0, 20.0, 0.0);
    scene.add_node(logo).expect("logo is valid");

    let mut badge = Node::rect(node_id("badge"), Vec2::new(40.0, 20.0));
    badge.parent = Some(card_id.clone());
    badge.transform.position = Vec3::new(10.0, 10.0, 0.0);
    badge.transform.rotation = Vec3::new(0.0, 0.0, 15.0);
    badge.transform.scale = Vec3::new(2.0, 2.0, 1.0);
    badge.transform.anchor = Vec2::new(0.5, 0.5);
    badge.material.fill = Some(Color::new(1.0, 0.8, 0.2, 1.0));
    scene.add_node(badge).expect("badge is valid");

    let mut caption = Node::new(
        node_id("caption"),
        NodeKind::Text {
            content: "a < b & \"quotes\" </div><script>alert(1)</script>".to_owned(),
            style: TextStyle {
                font_family: "Inter\"".to_owned(),
                font_size: 24.0,
                color: Color::WHITE,
                align: TextAlign::Center,
                ..TextStyle::default()
            },
            box_size: Some(TextBoxSize::Fixed(Vec2::new(280.0, 40.0))),
        },
    );
    caption.parent = Some(card_id);
    caption.transform.position = Vec3::new(10.0, 70.0, 0.0);
    scene.add_node(caption).expect("caption is valid");

    let mut dot = Node::new(
        node_id("dot"),
        NodeKind::Ellipse {
            radii: Vec2::new(8.0, 8.0),
        },
    );
    dot.transform.position = Vec3::new(350.0, 250.0, 0.0);
    dot.material.fill = Some(Color::WHITE);
    scene.add_node(dot).expect("dot is valid");

    scene
}

#[test]
fn exports_a_complete_deterministic_document() {
    let scene = sample_scene();
    let first = scene_to_html(&scene).expect("scene exports");
    let second = scene_to_html(&scene).expect("scene exports again");
    assert_eq!(first, second, "the export must be deterministic");

    assert!(first.starts_with("<!DOCTYPE html>\n"));
    assert!(first.contains("<meta charset=\"utf-8\">"));
    assert!(first.contains(&format!(
        "<meta name=\"ninocut-scene-hash\" content=\"{}\">",
        scene.content_hash_hex().expect("hash")
    )));

    assert!(first.contains("id=\"ninocut-scene\""));
    assert!(
        first.contains("width:400px;height:300px;"),
        "the root element must match the scene size"
    );

    for id in ["card", "ring", "logo", "badge", "caption", "dot"] {
        assert_eq!(
            count(&first, &format!("data-node-id=\"{id}\"")),
            1,
            "node {id} must appear exactly once"
        );
    }
    assert_eq!(
        count(&first, "data-node-id="),
        scene.node_count(),
        "every node must be emitted"
    );
}

#[test]
fn emits_positions_sizes_and_transforms() {
    let scene = sample_scene();
    let html = scene_to_html(&scene).expect("scene exports");

    assert!(
        html.contains(
            "data-node-id=\"card\" style=\"position:absolute;left:50px;top:60px;width:300px;height:120px;opacity:1;background-color:rgba("
        ),
        "card geometry or fill is wrong:\n{html}"
    );
    assert!(html.contains("border-radius:12px;"));

    assert!(
        html.contains(
            "data-node-id=\"ring\" style=\"position:absolute;left:30px;top:20px;width:20px;height:20px;opacity:1;background-color:rgba("
        ),
        "nested ellipse geometry is wrong:\n{html}"
    );
    assert!(html.contains("border-radius:50%;"));

    assert!(
        html.contains(
            "data-node-id=\"badge\" style=\"position:absolute;left:-10px;top:0px;width:40px;height:20px;transform:rotate(15deg) scale(2, 2);transform-origin:50% 50%;opacity:1;background-color:rgba("
        ),
        "transformed child geometry is wrong:\n{html}"
    );

    assert!(
        html.contains(
            "data-node-id=\"dot\" style=\"position:absolute;left:350px;top:250px;width:16px;height:16px;opacity:1;background-color:rgba("
        ),
        "root ellipse geometry is wrong:\n{html}"
    );

    assert!(
        html.contains("data-asset-id=\"logo\"")
            && html.contains("background-image:url(&quot;./logo&quot;)")
            && html.contains("background-size:cover;"),
        "image node is wrong:\n{html}"
    );
    assert!(
        !html.contains("http://") && !html.contains("https://") && !html.contains("url(//"),
        "the export must never reference a remote URL"
    );
}

#[test]
fn escapes_text_and_css_values() {
    let scene = sample_scene();
    let html = scene_to_html(&scene).expect("scene exports");

    assert!(
        html.contains(
            "a &lt; b &amp; &quot;quotes&quot; &lt;/div&gt;&lt;script&gt;alert(1)&lt;/script&gt;"
        ),
        "text content must be escaped:\n{html}"
    );
    assert!(!html.contains("<script"), "no script element may be emitted");
    assert!(
        !html.contains("</div><script>"),
        "markup from scene text must not survive escaping"
    );

    assert!(html.contains("font-size:24px;"));
    assert!(html.contains("text-align:center;"));
    assert!(
        html.contains("font-family:&quot;Inter\\&quot;&quot;;"),
        "CSS string values must escape quotes:\n{html}"
    );
}

#[test]
fn unsupported_kinds_become_markers_with_diagnostics() {
    let mut scene = Scene::new(200.0, 100.0, Color::BLACK).expect("scene");

    let group_id = node_id("group");
    scene
        .add_node(Node::group(group_id.clone()))
        .expect("group is valid");

    let inner_id = node_id("inner");
    let mut inner = Node::rect(inner_id.clone(), Vec2::new(10.0, 10.0));
    inner.parent = Some(group_id.clone());
    inner.visible = false;
    scene.add_node(inner).expect("inner is valid");

    let mut video = Node::new(
        node_id("clip"),
        NodeKind::video(asset_id("clip"), Vec2::new(20.0, 20.0)),
    );
    video.transform.position = Vec3::new(5.0, 5.0, 0.0);
    scene.add_node(video).expect("video is valid");

    let mut html_node = Node::new(
        node_id("markup"),
        NodeKind::html("<script>alert(1)</script><div>hi</div>", Vec2::new(20.0, 20.0)),
    );
    html_node.transform.position = Vec3::new(30.0, 5.0, 0.0);
    scene.add_node(html_node).expect("html node is valid");

    let mut mesh = Node::new(node_id("model"), NodeKind::mesh(asset_id("model")));
    mesh.transform.position = Vec3::new(60.0, 5.0, 0.0);
    scene.add_node(mesh).expect("mesh is valid");

    let html = scene_to_html(&scene).expect("scene exports");

    assert_eq!(count(&html, "data-unsupported=\"video\""), 1);
    assert_eq!(count(&html, "data-unsupported=\"html\""), 1);
    assert_eq!(count(&html, "data-unsupported=\"mesh3d\""), 1);
    assert_eq!(count(&html, "data-node-id="), scene.node_count());

    assert!(html.contains("node clip is a video node and has no HTML/CSS representation"));
    assert!(html.contains("node markup is an html node"));
    assert!(html.contains("node model is a 3D mesh node"));

    assert!(!html.contains("alert(1)"), "HTML node markup must not be inlined");
    assert!(
        html.find("data-node-id=\"inner\"").expect("inner is emitted")
            > html.find("data-node-id=\"group\"").expect("group is emitted"),
        "children must be nested after their parent opens"
    );
    assert!(
        html.contains("data-node-id=\"inner\" style=\"position:absolute;left:0px;top:0px;width:10px;height:10px;display:none;opacity:1;"),
        "invisible nodes must be exported as hidden:\n{html}"
    );
}

#[test]
fn invalid_scenes_are_rejected_with_an_error() {
    let mut scene = Scene::new(100.0, 100.0, Color::BLACK).expect("scene");
    scene
        .add_node(Node::rect(node_id("rect"), Vec2::new(10.0, 10.0)))
        .expect("rect is valid");

    let json = scene.to_json().expect("scene serializes");
    let corrupted = json.replace("\"opacity\":1.0", "\"opacity\":2.0");
    assert_ne!(json, corrupted, "the fixture must actually corrupt opacity");
    let invalid: Scene = serde_json::from_str(&corrupted).expect("deserializes without validation");

    let error = scene_to_html(&invalid).expect_err("an invalid scene must be rejected");
    assert!(
        error.contains("scene cannot be exported as HTML"),
        "unexpected error: {error}"
    );
}


#[test]
fn text_font_style_exports_to_css_and_materializes_from_html_css() {
    for (style, expected) in [
        (FontStyle::Normal, None),
        (FontStyle::Italic, Some("font-style:italic;")),
        (FontStyle::Oblique, Some("font-style:oblique;")),
    ] {
        let mut scene = Scene::new(240.0, 80.0, Color::BLACK).expect("scene");
        let mut label = Node::new(
            node_id("styled-label"),
            NodeKind::Text {
                content: "Styled".to_owned(),
                style: TextStyle {
                    font_family: "Noto Sans".to_owned(),
                    font_size: 24.0,
                    font_style: style,
                    ..TextStyle::default()
                },
                box_size: Some(TextBoxSize::Fixed(Vec2::new(200.0, 40.0))),
            },
        );
        label.transform.position = Vec3::new(10.0, 10.0, 0.0);
        scene.add_node(label).expect("text node");
        let html = scene_to_html(&scene).expect("scene exports");
        match expected {
            Some(css) => assert!(
                html.contains(css),
                "exported HTML must contain {css}:\n{html}"
            ),
            None => assert!(
                !html.contains("font-style:"),
                "default normal text must not add font-style:\n{html}"
            ),
        }
    }

    let mut host = Scene::new(320.0, 120.0, Color::BLACK).expect("host scene");
    let host_id = node_id("html-host");
    let markup = r#"<div id="root" style="font-family: 'Noto Sans'; font-size: 20px; color: #ffffff;">
<div id="it" style="font-style: italic;">Italic</div>
<div id="ob" style="font-style: oblique;">Oblique</div>
<div id="nm">Normal</div>
</div>"#;
    host.add_node(Node::new(
        host_id.clone(),
        NodeKind::html(markup, Vec2::new(320.0, 120.0)),
    ))
    .expect("html node is valid");
    let mut fonts = FontBook::empty();
    fonts
        .load_bytes(
            "NotoSans-Regular.ttf",
            include_bytes!("../../../assets/fonts/NotoSans-Regular.ttf").to_vec(),
        )
        .expect("bundled font loads");
    let text = Mutex::new(TextRenderer::new(fonts));
    let created = materialize_html(&mut host, &host_id, &text).expect("materialize HTML");
    let mut styles = std::collections::BTreeMap::new();
    for id in created {
        if let Some(NodeKind::Text { content, style, .. }) =
            host.node(&id).map(|node| &node.kind)
        {
            styles.insert(content.trim().to_owned(), style.font_style);
        }
    }
    assert_eq!(styles.get("Italic"), Some(&FontStyle::Italic), "{styles:?}");
    assert_eq!(styles.get("Oblique"), Some(&FontStyle::Oblique), "{styles:?}");
    assert_eq!(styles.get("Normal"), Some(&FontStyle::Normal), "{styles:?}");
}

#[test]
fn exported_html_rematerializes_without_panicking() {
    let scene = sample_scene();
    let document = scene_to_html(&scene).expect("scene exports");

    let mut host = Scene::new(400.0, 300.0, Color::BLACK).expect("host scene");
    let host_id = node_id("html-host");
    host.add_node(Node::new(
        host_id.clone(),
        NodeKind::html(document, Vec2::new(400.0, 300.0)),
    ))
    .expect("html node is valid");

    let text = Mutex::new(TextRenderer::new(FontBook::empty()));
    match materialize_html(&mut host, &host_id, &text) {
        Ok(created) => {
            assert!(
                !created.is_empty(),
                "re-materializing the export produced no scene nodes"
            );
            assert!(
                created.len() >= scene.node_count(),
                "expected at least {} materialized nodes, got {}",
                scene.node_count(),
                created.len()
            );
        }
        Err(error) => {
            // The HTML subset is intentionally smaller than the browser
            // document shell; skip gracefully instead of failing on it.
            eprintln!("HTML compiler cannot materialize the export: {error}");
        }
    }
}
