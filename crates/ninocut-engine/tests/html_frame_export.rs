//! Integration tests for current-frame HTML export (ADR 0014).

use ninocut_anim::{
    AnimValue, AnimationChannel, AnimationClip, ClipId, Easing, Keyframe, PropertyPath,
    TransitionKind,
};
use ninocut_core::{AssetId, Color, FrameRate, NodeId, Time, Vec2, Vec3};
use ninocut_engine::{
    AssetMap, HtmlFrameExportOptions, HtmlStates, SceneRenderer, TimelineOverlay,
    TimelineOverlayTransition, HTML_FRAME_SCHEMA, HTML_NODE_SCHEMA,
};
use ninocut_html::{ForcedStates, InteractionState};
use ninocut_render::{Backend, Frame};
use ninocut_scene::{Effect, Node, NodeKind, Scene};
use ninocut_text::FontBook;
use serde_json::Value;

fn node_id(value: &str) -> NodeId {
    NodeId::new(value).expect("node id")
}

fn asset_id(value: &str) -> AssetId {
    AssetId::new(value).expect("asset id")
}

fn rate() -> FrameRate {
    FrameRate::new(30, 1).expect("frame rate")
}

fn renderer() -> SceneRenderer {
    let mut fonts = FontBook::empty();
    fonts
        .load_bytes(
            "NotoSans-Regular.ttf",
            include_bytes!("../../../assets/fonts/NotoSans-Regular.ttf").to_vec(),
        )
        .expect("bundled font loads");
    SceneRenderer::with_font_book(Backend::Cpu, fonts).expect("renderer")
}

fn red() -> Color {
    Color::from_srgba8(255, 0, 0, 255)
}

fn parse_ninocut_comments(html: &str) -> (Value, Vec<Value>) {
    const MARKER: &str = "<!-- ninocut:";
    let mut frame = None;
    let mut nodes = Vec::new();
    let mut rest = html;
    while let Some(start) = rest.find(MARKER) {
        let after = &rest[start + MARKER.len()..];
        let end = after.find("-->").expect("comment closes");
        let payload = after[..end].trim();
        assert!(
            !payload.contains("--"),
            "comment payload must escape double hyphens: {payload}"
        );
        let (kind, json) = payload.split_once(' ').expect("typed comment payload");
        let value: Value = serde_json::from_str(json)
            .unwrap_or_else(|error| panic!("comment JSON must parse: {error}\n{json}"));
        match kind {
            "frame" => frame = Some(value),
            "node" => nodes.push(value),
            other => panic!("unexpected metadata comment kind {other}"),
        }
        rest = &after[end + 3..];
    }
    (frame.expect("frame comment"), nodes)
}

fn node_meta<'a>(nodes: &'a [Value], id: &str) -> &'a Value {
    nodes
        .iter()
        .find(|node| node["id"] == id)
        .unwrap_or_else(|| panic!("missing node metadata for {id}"))
}

fn tile_dims(html: &str, node_ref: &str) -> Option<(u32, u32)> {
    let marker = format!("data-node-ref=\"{node_ref}\"");
    let start = html.find(&marker)?;
    let rest = &html[start..];
    let width_marker = "data-tile-width=\"";
    let width_start = rest.find(width_marker)? + width_marker.len();
    let width_end = rest[width_start..].find('"')?;
    let width = rest[width_start..width_start + width_end].parse().ok()?;
    let height_marker = "data-tile-height=\"";
    let height_start = rest.find(height_marker)? + height_marker.len();
    let height_end = rest[height_start..].find('"')?;
    let height = rest[height_start..height_start + height_end].parse().ok()?;
    Some((width, height))
}

fn decode_base64(input: &str) -> Vec<u8> {
    let value = |byte: u8| -> u8 {
        match byte {
            b'A'..=b'Z' => byte - b'A',
            b'a'..=b'z' => byte - b'a' + 26,
            b'0'..=b'9' => byte - b'0' + 52,
            b'+' => 62,
            b'/' => 63,
            _ => 0,
        }
    };
    let bytes = input.as_bytes();
    let mut out = Vec::new();
    let mut index = 0;
    while index + 3 < bytes.len() {
        let a = value(bytes[index]);
        let b = value(bytes[index + 1]);
        let c = bytes[index + 2];
        let d = bytes[index + 3];
        out.push((a << 2) | (b >> 4));
        if c != b'=' {
            out.push((b << 4) | (value(c) >> 2));
        }
        if d != b'=' {
            out.push((value(c) << 6) | value(d));
        }
        index += 4;
    }
    out
}

fn data_uri_frame(html: &str, marker: &str) -> Frame {
    let start = html
        .find(marker)
        .unwrap_or_else(|| panic!("missing marker {marker}"));
    let rest = &html[start..];
    let prefix = "src=\"data:image/png;base64,";
    let data_start = rest.find(prefix).expect("data URI") + prefix.len();
    let data_end = rest[data_start..].find('"').expect("data URI end");
    let bytes = decode_base64(&rest[data_start..data_start + data_end]);
    Frame::from_png_bytes(&bytes).expect("embedded PNG decodes")
}

fn feature_parity<'a>(meta: &'a Value, feature: &str) -> &'a str {
    meta["parity"]["features"]
        .as_array()
        .expect("features array")
        .iter()
        .find(|entry| entry["feature"] == feature)
        .and_then(|entry| entry["parity"].as_str())
        .unwrap_or_else(|| panic!("missing feature parity {feature} in {meta}"))
}

#[test]
fn exports_current_frame_with_metadata_and_per_node_fallbacks() {
    let mut scene = Scene::new(200.0, 100.0, Color::BLACK).expect("scene");
    let plain_id = node_id("plain");
    let mut plain = Node::rect(plain_id.clone(), Vec2::new(20.0, 20.0));
    plain.transform.position = Vec3::new(10.0, 10.0, 0.0);
    plain.material.fill = Some(red());
    scene.add_node(plain).expect("plain rect");

    let text_id = node_id("label");
    let mut text = Node::new(
        text_id.clone(),
        NodeKind::Text {
            content: "Hi".to_owned(),
            style: ninocut_scene::TextStyle::default(),
            box_size: Some(Vec2::new(80.0, 40.0)),
        },
    );
    text.transform.position = Vec3::new(40.0, 10.0, 0.0);
    scene.add_node(text).expect("text node");

    let shadow_id = node_id("glow");
    let mut glow = Node::rect(shadow_id.clone(), Vec2::new(20.0, 20.0));
    glow.transform.position = Vec3::new(130.0, 10.0, 0.0);
    glow.material.fill = Some(Color::from_srgba8(0, 0, 255, 255));
    glow.effects = vec![Effect::Shadow {
        color: Color::from_srgba8(0, 0, 0, 255),
        offset: Vec2::new(2.0, 2.0),
        blur: 4.0,
    }];
    scene.add_node(glow).expect("glow rect");

    let renderer = renderer();
    let options = HtmlFrameExportOptions::new(0, rate());
    let first = renderer
        .export_html_frame(&scene, &ninocut_engine::AssetMap::new(), &HtmlStates::new(), &[], options)
        .expect("export");
    let second = renderer
        .export_html_frame(&scene, &ninocut_engine::AssetMap::new(), &HtmlStates::new(), &[], options)
        .expect("second export");
    assert_eq!(first.html, second.html, "export must be deterministic");
    let html = &first.html;

    assert!(html.starts_with("<!DOCTYPE html>\n"));
    assert!(!html.contains("<script"), "HTML export must be inert");
    assert!(!html.contains("http://") && !html.contains("https://"));
    assert!(html.contains("id=\"ninocut-scene\""));
    assert!(html.contains("data-node-id=\"plain\""));
    assert!(html.contains("data-part=\"raster\" data-raster-source=\"ninocut\" data-node-ref=\"label\""));
    assert!(html.contains("data-node-ref=\"glow\""));
    assert!(html.contains("data-part=\"semantic-text\" hidden>Hi</span>"));

    let (frame, nodes) = parse_ninocut_comments(html);
    assert_eq!(frame["schema"], HTML_FRAME_SCHEMA);
    assert_eq!(frame["frame"], 0);
    assert_eq!(frame["fps"]["numerator"], 30);
    assert_eq!(frame["fps"]["denominator"], 1);
    assert_eq!(frame["time"]["numerator"], 0);
    assert_eq!(frame["time"]["denominator"], 1);
    assert_eq!(frame["width"], 200);
    assert_eq!(frame["height"], 100);
    assert_eq!(frame["backend"], "cpu");
    assert_eq!(frame["scene_hash"], scene.content_hash_hex().expect("hash"));
    assert_eq!(nodes.len(), 3);

    let plain_meta = node_meta(&nodes, "plain");
    assert_eq!(plain_meta["schema"], HTML_NODE_SCHEMA);
    assert_eq!(plain_meta["kind"], "rect");
    assert_eq!(plain_meta["representation"], "semantic");
    assert_eq!(plain_meta["parity"]["level"], "exact");
    assert_eq!(feature_parity(plain_meta, "fill"), "exact");
    assert_eq!(plain_meta["animation"]["animated"], false);
    assert_eq!(plain_meta["opacity"]["effective"], 1.0);

    let text_meta = node_meta(&nodes, "label");
    assert_eq!(text_meta["representation"], "raster_fallback");
    assert_eq!(text_meta["parity"]["level"], "raster_fallback");
    assert_eq!(feature_parity(text_meta, "text"), "raster_fallback");
    assert_eq!(text_meta["text"]["content"], "Hi");

    let glow_meta = node_meta(&nodes, "glow");
    assert_eq!(glow_meta["representation"], "raster_fallback");
    assert_eq!(glow_meta["parity"]["level"], "raster_fallback");
    assert_eq!(feature_parity(glow_meta, "effects"), "raster_fallback");

    let text_tile = tile_dims(html, "label").expect("text tile");
    let glow_tile = tile_dims(html, "glow").expect("effect tile");
    assert!(
        text_tile != (200, 100) && glow_tile != (200, 100),
        "fallback tiles must be cropped to the node, not the whole frame"
    );
    assert!(tile_dims(html, "plain").is_none(), "semantic rect must not embed a tile");
    let text_png = data_uri_frame(html, "data-node-ref=\"label\"");
    assert_eq!((text_png.width(), text_png.height()), text_tile);
    let glow_png = data_uri_frame(html, "data-node-ref=\"glow\"");
    assert_eq!((glow_png.width(), glow_png.height()), glow_tile);

    assert_eq!(first.report.frame, 0);
    assert_eq!(first.report.width, 200);
    assert_eq!(first.report.nodes, 3);
    assert_eq!(first.report.parity.exact, 1);
    assert_eq!(first.report.parity.raster_fallback, 2);
    assert_eq!(
        first.report.parity.exact
            + first.report.parity.approximate
            + first.report.parity.raster_fallback
            + first.report.parity.unsupported,
        3
    );
}

#[test]
fn images_use_png_data_uris_and_video_and_mesh3d_report_fallbacks_or_missing_assets() {
    let mut scene = Scene::new(120.0, 60.0, Color::BLACK).expect("scene");
    let mut assets = AssetMap::new();
    let logo = asset_id("logo");
    let _ = assets.insert_image(
        logo.clone(),
        Frame::filled(20, 20, Color::from_srgba8(0, 255, 0, 255)).expect("logo frame"),
    );
    let small = asset_id("small");
    let _ = assets.insert_image(
        small.clone(),
        Frame::filled(10, 10, Color::from_srgba8(255, 128, 0, 255)).expect("small frame"),
    );
    let clip = asset_id("clip");
    let _ = assets.insert_video_frame(
        clip.clone(),
        Frame::filled(20, 10, Color::from_srgba8(0, 0, 255, 255)).expect("video frame"),
    );

    let mut image = Node::new(
        node_id("image-exact"),
        NodeKind::Image {
            asset: logo,
            size: Vec2::new(20.0, 20.0),
            fit: ninocut_scene::ImageFit::Fill,
        },
    );
    image.transform.position = Vec3::new(5.0, 5.0, 0.0);
    scene.add_node(image).expect("image node");

    let mut scaled = Node::new(
        node_id("image-scaled"),
        NodeKind::Image {
            asset: small,
            size: Vec2::new(40.0, 40.0),
            fit: ninocut_scene::ImageFit::Fill,
        },
    );
    scaled.transform.position = Vec3::new(30.0, 5.0, 0.0);
    scene.add_node(scaled).expect("scaled image node");

    let mut video = Node::new(
        node_id("video-clip"),
        NodeKind::video(clip, Vec2::new(40.0, 20.0)),
    );
    video.transform.position = Vec3::new(5.0, 30.0, 0.0);
    scene.add_node(video).expect("video node");

    let mut mesh = Node::new(node_id("model"), NodeKind::mesh(asset_id("model")));
    mesh.transform.position = Vec3::new(60.0, 30.0, 0.0);
    scene.add_node(mesh).expect("mesh node");

    let export = renderer()
        .export_html_frame(
            &scene,
            &assets,
            &HtmlStates::new(),
            &[],
            HtmlFrameExportOptions::new(0, rate()),
        )
        .expect("export");
    let (frame, nodes) = parse_ninocut_comments(&export.html);
    let exact = node_meta(&nodes, "image-exact");
    assert_eq!(exact["representation"], "semantic");
    assert_eq!(feature_parity(exact, "image"), "exact");
    assert_eq!(exact["image"]["intrinsic"], serde_json::json!([20, 20]));
    assert!(export.html.contains("src=\"data:image/png;base64,"));
    assert!(export.html.contains("data-part=\"image\" data-asset-id=\"logo\""));
    assert!(tile_dims(&export.html, "image-exact").is_none());
    let embedded_image = data_uri_frame(&export.html, "data-asset-id=\"logo\"");
    assert_eq!((embedded_image.width(), embedded_image.height()), (20, 20));
    assert_eq!(embedded_image.pixel(0, 0), Some([0, 255, 0, 255]));

    let scaled_meta = node_meta(&nodes, "image-scaled");
    assert_eq!(scaled_meta["representation"], "semantic");
    assert_eq!(feature_parity(scaled_meta, "image"), "approximate");
    assert_eq!(scaled_meta["parity"]["level"], "approximate");

    let video_meta = node_meta(&nodes, "video-clip");
    assert_eq!(video_meta["representation"], "raster_fallback");
    assert_eq!(video_meta["parity"]["level"], "raster_fallback");
    assert_eq!(video_meta["video"]["decoded_frame"], serde_json::json!({"width": 20, "height": 10}));
    assert_eq!(video_meta["video_frame_hash"].as_str().expect("hash").len(), 64);
    assert_eq!(tile_dims(&export.html, "video-clip"), Some((40, 20)));

    let mesh_meta = node_meta(&nodes, "model");
    assert_eq!(mesh_meta["representation"], "unsupported");
    assert_eq!(mesh_meta["parity"]["level"], "unsupported");
    assert_eq!(feature_parity(mesh_meta, "mesh3d"), "unsupported");
    assert!(frame["warnings"]
        .as_array()
        .expect("warnings")
        .iter()
        .any(|warning| warning["code"] == "missing_3d_asset"));
    assert!(!export.html.contains("http://") && !export.html.contains("https://"));
}

#[test]
fn animation_metadata_samples_and_predicts_from_scene_clips() {
    let mut scene = Scene::new(100.0, 100.0, Color::BLACK).expect("scene");
    let id = node_id("fade");
    let mut node = Node::rect(id.clone(), Vec2::new(100.0, 100.0));
    node.material.fill = Some(red());
    scene.add_node(node).expect("node");

    let mut clip = AnimationClip::new(
        ClipId::new("intro").expect("clip id"),
        "Intro",
        Time::new(2, 1).expect("duration"),
    )
    .expect("clip");
    clip.add_channel(
        AnimationChannel::new(
            PropertyPath::Opacity,
            vec![
                Keyframe::with_easing(
                    Time::ZERO,
                    AnimValue::scalar(0.2),
                    Easing::cubic_bezier(0.42, 0.0, 0.58, 1.0).expect("curve"),
                ),
                Keyframe::new(Time::new(2, 1).expect("time"), AnimValue::scalar(1.0)),
            ],
        )
        .expect("opacity channel"),
    )
    .expect("channel");
    clip.add_channel(
        AnimationChannel::new(
            PropertyPath::Position,
            vec![
                Keyframe::new(Time::ZERO, AnimValue::vec3(Vec3::new(0.0, 0.0, 0.0))),
                Keyframe::new(
                    Time::new(2, 1).expect("time"),
                    AnimValue::vec3(Vec3::new(20.0, 10.0, 0.0)),
                ),
            ],
        )
        .expect("position channel"),
    )
    .expect("channel");
    scene.attach_animation(&id, clip).expect("animation");

    let renderer = renderer();
    let frame_index = 30u64;
    let options = HtmlFrameExportOptions::new(frame_index, rate());
    let export = renderer
        .export_html_frame(&scene, &ninocut_engine::AssetMap::new(), &HtmlStates::new(), &[], options)
        .expect("export");
    let (frame, nodes) = parse_ninocut_comments(&export.html);
    let time = Time::from_frames(frame_index, rate());
    assert_eq!(frame["time"]["numerator"], time.numerator);
    assert_eq!(frame["time"]["denominator"], time.denominator);
    let meta = node_meta(&nodes, "fade");
    let animation = &meta["animation"];
    assert_eq!(animation["animated"], true);
    let clip = &animation["clips"][0];
    assert_eq!(clip["id"], "intro");
    assert_eq!(clip["name"], "Intro");
    assert_eq!(clip["start"], serde_json::json!({"numerator": 0, "denominator": 1}));
    assert_eq!(clip["duration"], serde_json::json!({"numerator": 2, "denominator": 1}));
    assert_eq!(clip["end"], serde_json::json!({"numerator": 2, "denominator": 1}));
    assert_eq!(clip["local_time"], serde_json::json!({"numerator": 1, "denominator": 1}));
    assert_eq!(clip["active"], true);

    let channels = clip["channels"].as_array().expect("channels");
    let opacity = channels
        .iter()
        .find(|channel| channel["property"] == "opacity")
        .expect("opacity channel");
    assert_eq!(opacity["active"], true);
    assert_eq!(opacity["effective"], true);
    let sampled = scene.evaluate_node_animations(&id, time).expect("sample");
    let expected_opacity = serde_json::to_value(
        sampled
            .get(&PropertyPath::Opacity)
            .expect("opacity sample"),
    )
    .expect("serialize");
    let expected_position = serde_json::to_value(
        sampled
            .get(&PropertyPath::Position)
            .expect("position sample"),
    )
    .expect("serialize");
    assert_eq!(opacity["current"], expected_opacity);
    assert_eq!(opacity["segment"]["state"], "in_segment");
    assert_eq!(opacity["segment"]["from_index"], 0);
    assert_eq!(opacity["segment"]["to_index"], 1);
    assert_eq!(opacity["segment"]["easing"]["type"], "cubic_bezier");
    let control = |key: &str| opacity["segment"]["easing"][key].as_f64().expect("easing control point");
    assert!((control("x1") - 0.42).abs() < 1.0e-5);
    assert!((control("y1") - 0.0).abs() < 1.0e-5);
    assert!((control("x2") - 0.58).abs() < 1.0e-5);
    assert!((control("y2") - 1.0).abs() < 1.0e-5);
    assert_eq!(opacity["segment"]["linear_progress"], 0.5);
    assert!((opacity["segment"]["eased_progress"].as_f64().expect("eased") - 0.5).abs() < 1.0e-5);
    assert_eq!(opacity["keyframes"].as_array().expect("keyframes").len(), 2);
    assert_eq!(opacity["keyframes"][0]["frame"], 0);
    assert_eq!(opacity["keyframes"][0]["time"], serde_json::json!({"numerator": 0, "denominator": 1}));
    assert!((opacity["keyframes"][0]["value"]["value"].as_f64().expect("keyframe value") - 0.2).abs() < 1.0e-5);
    assert_eq!(opacity["keyframes"][0]["easing_to_next"]["type"], "cubic_bezier");
    assert_eq!(opacity["keyframes"][1]["frame"], 60);
    assert_eq!(opacity["keyframes"][1]["value"]["value"], 1.0);
    assert_eq!(opacity["keyframes"][1]["has_next"], false);
    assert_eq!(opacity["keyframes"][1]["easing_to_next"], Value::Null);

    let position = channels
        .iter()
        .find(|channel| channel["property"] == "transform.position")
        .expect("position channel");
    assert_eq!(position["current"], expected_position);
    assert_eq!(position["segment"]["easing"]["type"], "linear");
    assert_eq!(position["segment"]["linear_progress"], 0.5);
    assert_eq!(position["segment"]["eased_progress"], 0.5);

    let merged = animation["sampled"].as_array().expect("sampled");
    assert_eq!(merged.len(), 2);
    assert!(merged.iter().any(|entry| entry["property"] == "opacity" && entry["value"] == expected_opacity));
    assert!(merged.iter().any(|entry| entry["property"] == "transform.position" && entry["value"] == expected_position));

    let at_start = renderer
        .export_html_frame(
            &scene,
            &ninocut_engine::AssetMap::new(),
            &HtmlStates::new(),
            &[],
            HtmlFrameExportOptions::new(0, rate()),
        )
        .expect("frame 0 export");
    let (_, start_nodes) = parse_ninocut_comments(&at_start.html);
    let start_opacity = node_meta(&start_nodes, "fade")["animation"]["clips"][0]["channels"]
        .as_array()
        .expect("channels")
        .iter()
        .find(|channel| channel["property"] == "opacity")
        .expect("opacity");
    assert_eq!(start_opacity["segment"]["state"], "at_keyframe");
    assert_eq!(start_opacity["segment"]["at_keyframe"], 0);
    assert_eq!(start_opacity["segment"]["linear_progress"], 0.0);
}

#[test]
fn html_nodes_reconstruct_inert_dom_and_apply_forced_states() {
    let mut scene = Scene::new(160.0, 80.0, Color::from_srgba8(8, 8, 8, 255)).expect("scene");
    let host_id = node_id("host");
    let markup = "<style>#card{background-color:#ff0000;width:80px;height:40px;border-radius:6px}#card:hover{background-color:#00ff00}</style><div id=\"card\"><span id=\"label\">Hello</span></div>";
    let mut host = Node::new(host_id.clone(), NodeKind::html(markup, Vec2::new(160.0, 80.0)));
    host.transform.position = Vec3::new(10.0, 10.0, 0.0);
    scene.add_node(host).expect("html node");

    let mut states = HtmlStates::new();
    let mut forced = ForcedStates::new();
    forced.insert_state("card", InteractionState::Hover);
    states.insert(host_id.clone(), forced);

    let renderer = renderer();
    let export = renderer
        .export_html_frame(
            &scene,
            &ninocut_engine::AssetMap::new(),
            &states,
            &[],
            HtmlFrameExportOptions::new(0, rate()),
        )
        .expect("export");
    let (_, nodes) = parse_ninocut_comments(&export.html);
    let meta = node_meta(&nodes, "host");
    assert_eq!(meta["representation"], "html_semantic");
    assert_eq!(meta["html"]["mode"], "semantic");
    assert_eq!(meta["parity"]["level"], "approximate");
    assert!(meta["html"]["forced_states"].is_object());
    assert!(export.html.contains("data-part=\"html-element\""));
    assert!(export.html.contains("data-ninocut-id=\"html:card\""));
    assert!(export.html.contains("data-ninocut-id=\"html:label\""));
    assert!(export.html.contains("data-source-tag=\"span\""));
    assert!(export.html.contains("data-part=\"html-text\""));
    assert!(export.html.contains(">Hello</div>"));
    assert!(export.html.contains("rgba(0, 255, 0, 1)"));
    assert!(!export.html.contains("rgba(255, 0, 0, 1)"));
    assert!(!export.html.contains("<script"));
    assert!(!export.html.contains(" onmouseover="));
}

#[test]
fn text_and_metadata_escape_markup_comments_and_remote_urls() {
    let mut scene = Scene::new(120.0, 60.0, Color::BLACK).expect("scene");
    let malicious_name = "evil --> <script>alert(1)</script> -- & \"quoted\"";
    let content = "</span><script>alert(2)</script> & <!-- x -->";
    let id = node_id("text-evil");
    let mut text = Node::new(
        id.clone(),
        NodeKind::Text {
            content: content.to_owned(),
            style: ninocut_scene::TextStyle::default(),
            box_size: Some(Vec2::new(120.0, 60.0)),
        },
    );
    text.name = malicious_name.to_owned();
    scene.add_node(text).expect("text node");

    let renderer = renderer();
    let export = renderer
        .export_html_frame(
            &scene,
            &ninocut_engine::AssetMap::new(),
            &HtmlStates::new(),
            &[],
            HtmlFrameExportOptions::new(0, rate()),
        )
        .expect("export");
    let html = &export.html;
    assert!(!html.contains("<script"), "raw script markup must never survive");
    assert!(!html.contains("https://") && !html.contains("http://"));
    assert!(!html.contains("<!-- x -->"), "comment text must be escaped in HTML text");
    let (_, nodes) = parse_ninocut_comments(html);
    let meta = node_meta(&nodes, "text-evil");
    assert_eq!(meta["name"], malicious_name);
    assert_eq!(meta["text"]["content"], content);
    assert!(html.contains("&lt;script&gt;alert(2)&lt;/script&gt;"));
}

#[test]
fn timeline_overlays_and_missing_assets_are_reported_honestly() {
    let mut scene = Scene::new(80.0, 40.0, Color::BLACK).expect("scene");
    let missing_id = node_id("missing-image");
    let mut missing = Node::new(
        missing_id.clone(),
        NodeKind::image(asset_id("does-not-exist"), Vec2::new(20.0, 20.0)),
    );
    missing.transform.position = Vec3::new(2.0, 2.0, 0.0);
    scene.add_node(missing).expect("missing image node");

    let overlay = TimelineOverlay {
        id: node_id("timeline:clip-one"),
        frame: std::sync::Arc::new(Frame::filled(40, 20, Color::from_srgba8(0, 0, 255, 255)).expect("frame")),
        opacity: 0.75,
        transition: Some(TimelineOverlayTransition {
            kind: TransitionKind::Wipe,
            visible: 0.5,
        }),
    };

    let renderer = renderer();
    let export = renderer
        .export_html_frame(
            &scene,
            &ninocut_engine::AssetMap::new(),
            &HtmlStates::new(),
            &[overlay],
            HtmlFrameExportOptions::new(0, rate()),
        )
        .expect("export");
    let (frame, nodes) = parse_ninocut_comments(&export.html);
    assert_eq!(frame["overlays"], 1);
    assert_eq!(export.report.overlays, 1);
    let missing_meta = node_meta(&nodes, "missing-image");
    assert_eq!(missing_meta["representation"], "unsupported");
    assert_eq!(missing_meta["parity"]["level"], "unsupported");
    assert_eq!(feature_parity(missing_meta, "image"), "unsupported");
    assert!(frame["warnings"]
        .as_array()
        .expect("warnings")
        .iter()
        .any(|warning| warning["code"] == "missing_asset"));
    let overlay_meta = node_meta(&nodes, "timeline:clip-one");
    assert_eq!(overlay_meta["kind"], "timeline-overlay");
    assert_eq!(overlay_meta["representation"], "raster_fallback");
    assert_eq!(overlay_meta["transition"]["kind"], "wipe");
    assert_eq!(overlay_meta["transition"]["visible"], 0.5);
    assert!(export.html.contains("data-timeline-clip=\"clip-one\""));
    let overlay_tile = tile_dims(&export.html, "timeline:clip-one").expect("overlay tile");
    assert_eq!(overlay_tile, (40, 40), "wipe clip crops the overlay tile");
    let overlay_png = data_uri_frame(&export.html, "data-node-ref=\"timeline:clip-one\"");
    assert_eq!((overlay_png.width(), overlay_png.height()), overlay_tile);
    assert!(overlay_png.pixel(0, 0).expect("overlay pixel")[3] > 0);
    assert!(export.report.parity.unsupported >= 1);
    assert!(export.report.parity.raster_fallback >= 1);
}
