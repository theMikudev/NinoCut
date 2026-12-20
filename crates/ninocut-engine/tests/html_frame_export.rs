//! Integration tests for current-frame HTML export (ADR 0014).

use ninocut_anim::{
    AnimValue, AnimationChannel, AnimationClip, ClipId, ClipKind, Easing, Keyframe, PropertyPath,
    Timeline, TimelineClip, Track, TrackId, TrackKind, Transition, TransitionKind,
};
use ninocut_core::{AssetId, BlendMode, Color, FrameRate, NodeId, Time, Vec2, Vec3};
use ninocut_engine::{
    sample_timeline, sample_timeline_audio, AnimatedImage, AssetMap, HtmlFrameExportOptions,
    HtmlStates, HtmlTimelineMetadata, SceneRenderer, TimelineOverlay, TimelineOverlayTransition,
    HTML_FRAME_SCHEMA, HTML_NODE_SCHEMA,
};
use ninocut_html::{ForcedStates, InteractionState};
use ninocut_render::{Backend, Frame};
use ninocut_scene::{
    Effect, Gradient, GradientStop, Mask, MaskId, MaskMode, MaskShape, Node, NodeKind,
    PathCommand, PathFillRule, RadialShape, Scene, Stroke, StrokeGradient, TextBoxSize,
};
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
            box_size: Some(TextBoxSize::Fixed(Vec2::new(80.0, 40.0))),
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
            corner_radii: ninocut_scene::CornerRadii::uniform(0.0),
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
            corner_radii: ninocut_scene::CornerRadii::uniform(0.0),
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
fn animated_images_use_the_exported_playhead_in_semantic_and_fallback_output() {
    let mut scene = Scene::new(60.0, 30.0, Color::BLACK).expect("scene");
    let asset = asset_id("animated-asset");
    let mut assets = AssetMap::new();
    let _ = assets
        .insert_animated_image(
            asset.clone(),
            AnimatedImage::new(
                vec![
                    Frame::filled(20, 20, Color::from_srgba8(255, 0, 0, 255)).expect("red"),
                    Frame::filled(20, 20, Color::from_srgba8(0, 0, 255, 255)).expect("blue"),
                ],
                vec![100, 100],
                0,
            )
            .expect("animation"),
        )
        .expect("insert animation");

    let mut semantic = Node::new(
        node_id("animated"),
        NodeKind::Image {
            asset: asset.clone(),
            size: Vec2::new(20.0, 20.0),
            fit: ninocut_scene::ImageFit::Fill,
            corner_radii: ninocut_scene::CornerRadii::uniform(0.0),
        },
    );
    semantic.transform.position = Vec3::new(5.0, 5.0, 0.0);
    scene.add_node(semantic).expect("semantic image");

    let mut fallback = Node::new(
        node_id("animated-fallback"),
        NodeKind::Image {
            asset,
            size: Vec2::new(20.0, 20.0),
            fit: ninocut_scene::ImageFit::Fill,
            corner_radii: ninocut_scene::CornerRadii::uniform(0.0),
        },
    );
    fallback.transform.position = Vec3::new(35.0, 5.0, 0.0);
    fallback.effects = vec![Effect::Blur { radius: 1.0 }];
    scene.add_node(fallback).expect("fallback image");

    let renderer = renderer();
    let export = |frame| {
        renderer
            .export_html_frame(
                &scene,
                &assets,
                &HtmlStates::new(),
                &[],
                HtmlFrameExportOptions::new(frame, rate()),
            )
            .expect("export")
    };
    let first = export(0);
    let first_image = data_uri_frame(&first.html, "data-asset-id=\"animated-asset\"");
    assert_eq!(first_image.pixel(0, 0), Some([255, 0, 0, 255]));
    let first_tile = data_uri_frame(&first.html, "data-node-ref=\"animated-fallback\"");
    assert!(first_tile
        .pixels()
        .chunks_exact(4)
        .any(|pixel| pixel[3] > 0 && pixel[0] > pixel[2] + 40));

    let second = export(3);
    let second_image = data_uri_frame(&second.html, "data-asset-id=\"animated-asset\"");
    assert_eq!(second_image.pixel(0, 0), Some([0, 0, 255, 255]));
    let second_tile = data_uri_frame(&second.html, "data-node-ref=\"animated-fallback\"");
    assert!(second_tile
        .pixels()
        .chunks_exact(4)
        .any(|pixel| pixel[3] > 0 && pixel[2] > pixel[0] + 40));

    let wrapped = export(6);
    let wrapped_image = data_uri_frame(&wrapped.html, "data-asset-id=\"animated-asset\"");
    assert_eq!(wrapped_image.pixel(0, 0), Some([255, 0, 0, 255]));
    let (_, first_nodes) = parse_ninocut_comments(&first.html);
    let first_meta = node_meta(&first_nodes, "animated");
    assert_eq!(first_meta["image"]["intrinsic"], serde_json::json!([20, 20]));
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
            box_size: Some(TextBoxSize::Fixed(Vec2::new(120.0, 60.0))),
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

fn stops_red_blue() -> Vec<GradientStop> {
    vec![
        GradientStop {
            color: red(),
            position: Some(0.0),
        },
        GradientStop {
            color: Color::from_srgba8(0, 0, 255, 255),
            position: None,
        },
    ]
}

fn sample_value(meta: &Value, property: &str) -> Value {
    meta["animation"]["sampled"]
        .as_array()
        .expect("sampled array")
        .iter()
        .find(|entry| entry["property"] == property)
        .unwrap_or_else(|| panic!("missing sampled value for {property}"))["value"]
        .clone()
}

fn approx(value: &Value, expected: f64) {
    let actual = value.as_f64().unwrap_or_else(|| panic!("expected number, got {value}"));
    assert!(
        (actual - expected).abs() < 1.0e-5,
        "expected {expected}, got {actual}"
    );
}

fn find_channel<'a>(meta: &'a Value, property: &str) -> &'a Value {
    meta["animation"]["clips"][0]["channels"]
        .as_array()
        .expect("channels")
        .iter()
        .find(|channel| channel["property"] == property)
        .unwrap_or_else(|| panic!("missing channel {property}"))
}

#[test]
fn path_nodes_use_semantic_svg_and_fall_back_for_effects() {
    let mut scene = Scene::new(240.0, 120.0, Color::BLACK).expect("scene");
    let mut tri = Node::new(
        node_id("tri"),
        NodeKind::Path {
            commands: vec![
                PathCommand::MoveTo { to: Vec2::new(10.0, 20.0) },
                PathCommand::LineTo { to: Vec2::new(110.0, 20.0) },
                PathCommand::LineTo { to: Vec2::new(60.0, 80.0) },
                PathCommand::Close,
            ],
            closed: true,
            fill_rule: PathFillRule::NonZero,
        },
    );
    tri.transform.position = Vec3::new(20.0, 10.0, 0.0);
    tri.transform.anchor = Vec2::new(0.5, 0.5);
    tri.material.fill = Some(red());
    tri.material.stroke = Some(Stroke {
        color: Color::WHITE,
        width: 4.0,
    });
    scene.add_node(tri).expect("triangle path");

    let mut gradient_path = Node::new(
        node_id("gradient-path"),
        NodeKind::Path {
            commands: vec![
                PathCommand::MoveTo { to: Vec2::new(0.0, 0.0) },
                PathCommand::LineTo { to: Vec2::new(40.0, 0.0) },
                PathCommand::LineTo { to: Vec2::new(40.0, 30.0) },
                PathCommand::LineTo { to: Vec2::new(0.0, 30.0) },
                PathCommand::Close,
            ],
            closed: true,
            fill_rule: PathFillRule::EvenOdd,
        },
    );
    gradient_path.transform.position = Vec3::new(120.0, 10.0, 0.0);
    gradient_path.material.fill_gradient = Some(Gradient::linear(90.0, stops_red_blue()));
    gradient_path.material.stroke_gradient = Some(StrokeGradient {
        width: 3.0,
        gradient: Gradient::radial(
            RadialShape::Circle,
            Vec2::new(20.0, 15.0),
            stops_red_blue(),
        ),
    });
    scene.add_node(gradient_path).expect("gradient path");

    let mut adjusted = Node::new(
        node_id("adjusted-path"),
        NodeKind::Path {
            commands: vec![
                PathCommand::MoveTo { to: Vec2::new(0.0, 0.0) },
                PathCommand::LineTo { to: Vec2::new(30.0, 0.0) },
                PathCommand::LineTo { to: Vec2::new(15.0, 30.0) },
            ],
            closed: true,
            fill_rule: PathFillRule::NonZero,
        },
    );
    adjusted.transform.position = Vec3::new(180.0, 10.0, 0.0);
    adjusted.material.fill = Some(red());
    adjusted.effects = vec![Effect::ColorAdjust {
        brightness: 1.2,
        contrast: 0.9,
        saturation: 0.5,
    }];
    scene.add_node(adjusted).expect("adjusted path");

    let mut empty = Node::new(
        node_id("empty-path"),
        NodeKind::Path {
            commands: vec![
                PathCommand::MoveTo { to: Vec2::new(0.0, 0.0) },
                PathCommand::LineTo { to: Vec2::new(20.0, 20.0) },
            ],
            closed: false,
            fill_rule: PathFillRule::NonZero,
        },
    );
    empty.transform.position = Vec3::new(10.0, 80.0, 0.0);
    scene.add_node(empty).expect("empty path");

    let export = renderer()
        .export_html_frame(
            &scene,
            &AssetMap::new(),
            &HtmlStates::new(),
            &[],
            HtmlFrameExportOptions::new(0, rate()),
        )
        .expect("export");
    let (_, nodes) = parse_ninocut_comments(&export.html);

    let tri_meta = node_meta(&nodes, "tri");
    assert_eq!(tri_meta["kind"], "path");
    assert_eq!(tri_meta["representation"], "semantic_svg");
    assert_eq!(tri_meta["parity"]["level"], "approximate");
    assert_eq!(feature_parity(tri_meta, "path"), "approximate");
    assert_eq!(feature_parity(tri_meta, "fill"), "approximate");
    assert_eq!(feature_parity(tri_meta, "stroke"), "approximate");
    assert_eq!(tri_meta["path"]["closed"], true);
    assert_eq!(tri_meta["path"]["fill_rule"], "non_zero");
    assert_eq!(tri_meta["path"]["commands"].as_array().expect("commands").len(), 4);
    assert!(export.html.contains("<svg data-part=\"paint\" data-kind=\"path\""));
    assert!(export.html.contains("d=\"M 0 0 L 100 0 L 50 60 Z\""));
    assert!(export.html.contains("fill-rule=\"nonzero\""));
    assert!(export.html.contains("stroke-linecap=\"round\""));
    assert!(tile_dims(&export.html, "tri").is_none());

    let gradient_meta = node_meta(&nodes, "gradient-path");
    assert_eq!(gradient_meta["representation"], "semantic_svg");
    assert_eq!(gradient_meta["parity"]["level"], "approximate");
    assert_eq!(feature_parity(gradient_meta, "gradient"), "approximate");
    assert_eq!(gradient_meta["path"]["fill_rule"], "even_odd");
    assert!(export.html.contains("<linearGradient id=\"ng"));
    assert!(export.html.contains("<radialGradient id=\"ng"));
    assert!(export.html.contains("fill=\"url(#ng"));
    assert!(export.html.contains("stroke=\"url(#ng"));
    assert!(tile_dims(&export.html, "gradient-path").is_none());

    let adjusted_meta = node_meta(&nodes, "adjusted-path");
    assert_eq!(adjusted_meta["representation"], "raster_fallback");
    assert_eq!(adjusted_meta["parity"]["level"], "raster_fallback");
    assert_eq!(feature_parity(adjusted_meta, "path"), "raster_fallback");
    assert_eq!(feature_parity(adjusted_meta, "effect.color_adjust"), "raster_fallback");
    let adjusted_tile = tile_dims(&export.html, "adjusted-path").expect("adjusted tile");
    assert_ne!(adjusted_tile, (240, 120));
    let adjusted_png = data_uri_frame(&export.html, "data-node-ref=\"adjusted-path\"");
    assert_eq!((adjusted_png.width(), adjusted_png.height()), adjusted_tile);

    let empty_meta = node_meta(&nodes, "empty-path");
    assert_eq!(empty_meta["representation"], "empty");
    assert_eq!(empty_meta["parity"]["level"], "exact");
    assert!(tile_dims(&export.html, "empty-path").is_none());
}

#[test]
fn native_gradients_masks_new_effects_and_generic_bool_metadata() {
    let mut scene = Scene::new(260.0, 160.0, Color::BLACK).expect("scene");

    let mut grad = Node::rect(node_id("grad"), Vec2::new(30.0, 20.0));
    grad.transform.position = Vec3::new(10.0, 10.0, 0.0);
    grad.material.fill_gradient = Some(Gradient::linear(90.0, stops_red_blue()));
    scene.add_node(grad).expect("gradient rect");

    let mut stroke_grad = Node::new(
        node_id("stroke-grad"),
        NodeKind::Ellipse { radii: Vec2::new(15.0, 10.0) },
    );
    stroke_grad.transform.position = Vec3::new(50.0, 10.0, 0.0);
    stroke_grad.material.stroke_gradient = Some(StrokeGradient {
        width: 4.0,
        gradient: Gradient::radial(
            RadialShape::Ellipse,
            Vec2::new(15.0, 10.0),
            stops_red_blue(),
        ),
    });
    scene.add_node(stroke_grad).expect("gradient stroke ellipse");

    let toggle_id = node_id("toggle");
    let mut toggle = Node::rect(toggle_id.clone(), Vec2::new(40.0, 40.0));
    toggle.transform.position = Vec3::new(100.0, 10.0, 0.0);
    toggle.material.fill = Some(red());
    let mut focus_mask = Mask::new(
        MaskId::new("focus").expect("mask id"),
        MaskShape::Rect {
            x: 0.0,
            y: 0.0,
            width: 20.0,
            height: 40.0,
            corner_radius: 0.0,
        },
    );
    focus_mask.mode = MaskMode::Add;
    focus_mask.feather = 0.0;
    toggle.masks.push(focus_mask);
    scene.add_node(toggle).expect("masked toggle rect");

    let mut toggle_clip = AnimationClip::new(
        ClipId::new("toggle-mask").expect("clip id"),
        "Toggle Mask",
        Time::new(1, 1).expect("duration"),
    )
    .expect("clip");
    toggle_clip
        .add_channel(
            AnimationChannel::new(
                PropertyPath::GenericBool("mask.focus.enabled".to_owned()),
                vec![
                    Keyframe::with_easing(
                        Time::ZERO,
                        AnimValue::boolean(true),
                        Easing::Step,
                    ),
                    Keyframe::new(Time::new(1, 1).expect("time"), AnimValue::boolean(false)),
                ],
            )
            .expect("enabled channel"),
        )
        .expect("add channel");
    toggle_clip
        .add_channel(
            AnimationChannel::new(
                PropertyPath::GenericBool("mask.focus.invert".to_owned()),
                vec![
                    Keyframe::new(Time::ZERO, AnimValue::boolean(false)),
                    Keyframe::new(Time::new(1, 1).expect("time"), AnimValue::boolean(true)),
                ],
            )
            .expect("invert channel"),
        )
        .expect("add channel");
    scene.attach_animation(&toggle_id, toggle_clip).expect("attach toggle");

    let group_id = node_id("masked-group");
    let child_id = node_id("masked-child");
    let mut group = Node::group(group_id.clone());
    group.transform.position = Vec3::new(160.0, 10.0, 0.0);
    group.masks.push(Mask::new(
        MaskId::new("left-half").expect("mask id"),
        MaskShape::Rect {
            x: 0.0,
            y: 0.0,
            width: 10.0,
            height: 40.0,
            corner_radius: 0.0,
        },
    ));
    scene.add_node(group).expect("masked group");
    let mut child = Node::rect(child_id.clone(), Vec2::new(20.0, 40.0));
    child.material.fill = Some(Color::from_srgba8(0, 0, 255, 255));
    child.parent = Some(group_id.clone());
    scene.add_node(child).expect("masked child");

    let grade_id = node_id("grade");
    let mut grade = Node::rect(grade_id.clone(), Vec2::new(30.0, 20.0));
    grade.transform.position = Vec3::new(10.0, 100.0, 0.0);
    grade.material.fill = Some(Color::WHITE);
    grade.effects = vec![
        Effect::ColorAdjust {
            brightness: 1.2,
            contrast: 0.8,
            saturation: 0.5,
        },
        Effect::Glow {
            color: Color::new(1.0, 0.8, 0.2, 0.8),
            radius: 6.0,
            intensity: 0.8,
        },
    ];
    scene.add_node(grade).expect("grade rect");
    let mut grade_clip = AnimationClip::new(
        ClipId::new("grade-anim").expect("clip id"),
        "Grade Anim",
        Time::new(1, 1).expect("duration"),
    )
    .expect("clip");
    grade_clip
        .add_channel(
            AnimationChannel::new(
                PropertyPath::GenericScalar("effect.1.radius".to_owned()),
                vec![
                    Keyframe::new(Time::ZERO, AnimValue::scalar(2.0)),
                    Keyframe::new(Time::new(1, 1).expect("time"), AnimValue::scalar(6.0)),
                ],
            )
            .expect("radius channel"),
        )
        .expect("add channel");
    scene.attach_animation(&grade_id, grade_clip).expect("attach grade");

    let mut blended = Node::rect(node_id("blended"), Vec2::new(20.0, 20.0));
    blended.transform.position = Vec3::new(50.0, 100.0, 0.0);
    blended.material.fill = Some(Color::WHITE);
    blended.blend_mode = BlendMode::Multiply;
    scene.add_node(blended).expect("blended rect");

    let renderer = renderer();
    let export = renderer
        .export_html_frame(
            &scene,
            &AssetMap::new(),
            &HtmlStates::new(),
            &[],
            HtmlFrameExportOptions::new(0, rate()),
        )
        .expect("export frame 0");
    let (_, nodes) = parse_ninocut_comments(&export.html);

    let grad_meta = node_meta(&nodes, "grad");
    assert_eq!(grad_meta["representation"], "raster_fallback");
    assert_eq!(grad_meta["parity"]["level"], "raster_fallback");
    assert_eq!(feature_parity(grad_meta, "fill_gradient"), "raster_fallback");
    assert_eq!(grad_meta["material"]["fill_gradient"]["kind"]["type"], "linear");
    assert_eq!(grad_meta["material"]["fill_gradient"]["kind"]["angle_deg"], 90.0);
    let resolved = grad_meta["material"]["fill_gradient"]["resolved_stops"]
        .as_array()
        .expect("resolved stops");
    assert_eq!(resolved.len(), 2);
    assert_eq!(resolved[0]["position"], 0.0);
    assert_eq!(resolved[1]["position"], 1.0);
    assert_eq!(tile_dims(&export.html, "grad"), Some((30, 20)));

    let stroke_meta = node_meta(&nodes, "stroke-grad");
    assert_eq!(stroke_meta["representation"], "raster_fallback");
    assert_eq!(feature_parity(stroke_meta, "stroke_gradient"), "raster_fallback");
    assert_eq!(stroke_meta["material"]["stroke_gradient"]["width"], 4.0);
    assert_eq!(tile_dims(&export.html, "stroke-grad"), Some((30, 20)));

    let toggle_meta = node_meta(&nodes, "toggle");
    assert_eq!(toggle_meta["representation"], "raster_fallback");
    assert_eq!(toggle_meta["parity"]["level"], "raster_fallback");
    assert_eq!(feature_parity(toggle_meta, "masks"), "raster_fallback");
    assert_eq!(toggle_meta["enabled_masks"], 1);
    assert_eq!(toggle_meta["masks"][0]["id"], "focus");
    assert_eq!(toggle_meta["masks"][0]["enabled"], true);
    assert_eq!(toggle_meta["masks"][0]["invert"], false);
    assert_eq!(tile_dims(&export.html, "toggle"), Some((20, 40)));
    let enabled_channel = find_channel(toggle_meta, "generic.bool:mask.focus.enabled");
    assert_eq!(enabled_channel["keyframes"].as_array().expect("keyframes").len(), 2);
    assert_eq!(enabled_channel["keyframes"][0]["value"], serde_json::json!({"type": "bool", "value": true}));
    assert_eq!(enabled_channel["keyframes"][1]["value"], serde_json::json!({"type": "bool", "value": false}));
    assert_eq!(enabled_channel["keyframes"][0]["easing_to_next"]["type"], "step");
    assert_eq!(enabled_channel["current"], serde_json::json!({"type": "bool", "value": true}));
    let expected = scene
        .evaluate_node_animations(&toggle_id, Time::ZERO)
        .expect("sample")
        .get(&PropertyPath::GenericBool("mask.focus.enabled".to_owned()))
        .copied()
        .expect("enabled sample");
    assert_eq!(
        sample_value(toggle_meta, "generic.bool:mask.focus.enabled"),
        serde_json::to_value(expected).expect("serialize")
    );

    let group_meta = node_meta(&nodes, "masked-group");
    assert_eq!(group_meta["representation"], "group");
    assert_eq!(group_meta["parity"]["level"], "raster_fallback");
    assert_eq!(feature_parity(group_meta, "masks"), "raster_fallback");
    assert!(tile_dims(&export.html, "masked-group").is_none());
    let child_meta = node_meta(&nodes, "masked-child");
    assert_eq!(child_meta["representation"], "raster_fallback");
    assert_eq!(feature_parity(child_meta, "masks_ancestor"), "raster_fallback");
    assert_eq!(tile_dims(&export.html, "masked-child"), Some((10, 40)));

    let grade_meta = node_meta(&nodes, "grade");
    assert_eq!(grade_meta["representation"], "raster_fallback");
    assert_eq!(grade_meta["parity"]["level"], "raster_fallback");
    assert_eq!(feature_parity(grade_meta, "effects"), "raster_fallback");
    assert_eq!(feature_parity(grade_meta, "effect.color_adjust"), "raster_fallback");
    assert_eq!(feature_parity(grade_meta, "effect.glow"), "raster_fallback");
    assert_eq!(grade_meta["effects"][0]["type"], "color_adjust");
    approx(&grade_meta["effects"][0]["brightness"], 1.2);
    approx(&grade_meta["effects"][0]["contrast"], 0.8);
    approx(&grade_meta["effects"][0]["saturation"], 0.5);
    assert_eq!(grade_meta["effects"][1]["type"], "glow");
    assert_eq!(grade_meta["effects"][1]["radius"], 2.0);
    approx(&grade_meta["effects"][1]["intensity"], 0.8);
    let radius_channel = find_channel(grade_meta, "generic.scalar:effect.1.radius");
    assert_eq!(radius_channel["current"], serde_json::json!({"type": "scalar", "value": 2.0}));
    assert!(tile_dims(&export.html, "grade").is_some());

    let blended_meta = node_meta(&nodes, "blended");
    assert_eq!(blended_meta["representation"], "raster_fallback");
    assert_eq!(feature_parity(blended_meta, "blend_mode"), "approximate");
    assert_eq!(blended_meta["parity"]["level"], "raster_fallback");

    let later = renderer
        .export_html_frame(
            &scene,
            &AssetMap::new(),
            &HtmlStates::new(),
            &[],
            HtmlFrameExportOptions::new(30, rate()),
        )
        .expect("export frame 30");
    let (_, later_nodes) = parse_ninocut_comments(&later.html);
    let toggle_later = node_meta(&later_nodes, "toggle");
    assert_eq!(toggle_later["representation"], "semantic");
    assert_eq!(toggle_later["parity"]["level"], "exact");
    assert_eq!(toggle_later["enabled_masks"], 0);
    assert_eq!(toggle_later["masks"][0]["enabled"], false);
    assert_eq!(toggle_later["masks"][0]["invert"], true);
    assert!(tile_dims(&later.html, "toggle").is_none());
    let expected_later = scene
        .evaluate_node_animations(&toggle_id, Time::from_frames(30, rate()))
        .expect("sample")
        .get(&PropertyPath::GenericBool("mask.focus.enabled".to_owned()))
        .copied()
        .expect("enabled sample");
    assert_eq!(
        sample_value(toggle_later, "generic.bool:mask.focus.enabled"),
        serde_json::to_value(expected_later).expect("serialize")
    );
    let grade_later = node_meta(&later_nodes, "grade");
    assert_eq!(grade_later["effects"][1]["radius"], 6.0);
    assert_eq!(
        sample_value(grade_later, "generic.scalar:effect.1.radius"),
        serde_json::json!({"type": "scalar", "value": 6.0})
    );
}

fn video_timeline(kind: TransitionKind) -> Timeline {
    let rate = rate();
    let mut timeline =
        Timeline::new(rate, Time::new(5, 1).expect("timeline duration")).expect("timeline");
    let v1 = TrackId::new("v1").expect("track id");
    let mut track = Track::new(v1.clone(), "Main Video", TrackKind::Video);
    track.gain = 0.5;
    track.pan = -0.25;
    track.solo = true;
    timeline.add_track(track).expect("add v1");
    let mut clip = TimelineClip::new(
        ClipId::new(if kind == TransitionKind::Slide { "clip-slide" } else { "clip-dip" })
            .expect("clip id"),
        "Transition Clip",
        ClipKind::Image,
        Time::ZERO,
        Time::new(4, 1).expect("clip duration"),
    );
    clip.asset = Some(asset_id("frame"));
    clip.gain = 0.8;
    if kind == TransitionKind::Slide {
        clip.fade_in = Time::new(1, 1).expect("fade");
        clip.fade_out = Time::new(1, 1).expect("fade");
    }
    clip.transition_in = Some(
        Transition::new(kind, Time::new(2, 1).expect("transition duration")).expect("transition"),
    );
    timeline.add_clip(&v1, clip).expect("add video clip");

    let v2 = TrackId::new("v2").expect("track id");
    timeline
        .add_track(Track::new(v2.clone(), "Un-soloed Video", TrackKind::Video))
        .expect("add v2");
    let mut unsoloed = TimelineClip::new(
        ClipId::new("clip-v2").expect("clip id"),
        "Un-soloed Clip",
        ClipKind::Image,
        Time::ZERO,
        Time::new(4, 1).expect("clip duration"),
    );
    unsoloed.asset = Some(asset_id("frame"));
    timeline.add_clip(&v2, unsoloed).expect("add v2 clip");

    let a1 = TrackId::new("a1").expect("track id");
    let mut audio_track = Track::new(a1.clone(), "Dialogue", TrackKind::Audio);
    audio_track.gain = 0.75;
    audio_track.pan = 0.5;
    timeline.add_track(audio_track).expect("add audio track");
    let mut tone = TimelineClip::new(
        ClipId::new("tone").expect("clip id"),
        "Tone",
        ClipKind::Audio,
        Time::ZERO,
        Time::new(4, 1).expect("clip duration"),
    );
    tone.asset = Some(asset_id("tone"));
    tone.gain = 0.6;
    tone.fade_in = Time::new(1, 1).expect("fade");
    tone.fade_out = Time::new(1, 1).expect("fade");
    timeline.add_clip(&a1, tone).expect("add audio clip");
    timeline
}

#[test]
fn timeline_slide_and_dip_transitions_export_metadata_and_sampled_tiles() {
    let renderer = renderer();
    let scene = Scene::new(80.0, 40.0, Color::BLACK).expect("scene");
    let time = Time::from_frames(30, rate());
    let slide_timeline = video_timeline(TransitionKind::Slide);
    let slide_samples = sample_timeline(&slide_timeline, time).expect("video samples");
    assert_eq!(slide_samples.len(), 1, "solo rule excludes v2");
    let slide_sample = &slide_samples[0];
    assert_eq!(slide_sample.clip, "clip-slide");
    assert_eq!(slide_sample.transition, Some(TransitionKind::Slide));
    assert_eq!(slide_sample.transition_progress, Some(0.5));
    assert!((slide_sample.effective_gain - 0.4).abs() < 1.0e-6);
    let slide_metadata = HtmlTimelineMetadata::from_timeline(&slide_timeline, time).expect("metadata");
    assert_eq!(slide_metadata.tracks.len(), 3);
    assert_eq!(slide_metadata.active_video_clips.len(), 1);
    assert_eq!(slide_metadata.active_audio_clips.len(), 1);
    assert!((slide_metadata.active_audio_clips[0].effective_gain - 0.45).abs() < 1.0e-6);
    assert_eq!(slide_metadata.active_audio_clips[0].sampled_opacity, None);
    let audio_samples = sample_timeline_audio(&slide_timeline, time).expect("audio samples");
    assert!((audio_samples[0].effective_gain - 0.45).abs() < 1.0e-6);

    let slide_overlay = TimelineOverlay {
        id: node_id("timeline:clip-slide"),
        frame: std::sync::Arc::new(
            Frame::filled(80, 40, Color::from_srgba8(0, 0, 255, 255)).expect("frame"),
        ),
        opacity: slide_sample.opacity,
        transition: Some(TimelineOverlayTransition {
            kind: TransitionKind::Slide,
            visible: slide_sample.transition_progress.expect("progress"),
        }),
    };
    let slide_export = renderer
        .export_html_frame_with_timeline(
            &scene,
            &AssetMap::new(),
            &HtmlStates::new(),
            &[slide_overlay],
            HtmlFrameExportOptions::new(30, rate()),
            Some(&slide_metadata),
        )
        .expect("slide export");
    let (frame, nodes) = parse_ninocut_comments(&slide_export.html);
    assert_eq!(frame["timeline"]["active_video_clips"][0]["clip"], "clip-slide");
    assert_eq!(frame["timeline"]["active_video_clips"][0]["fade_in"], serde_json::json!({"numerator": 1, "denominator": 1}));
    assert_eq!(frame["timeline"]["active_video_clips"][0]["fade_out"], serde_json::json!({"numerator": 1, "denominator": 1}));
    approx(&frame["timeline"]["active_video_clips"][0]["fade_gain"], 1.0);
    approx(&frame["timeline"]["active_video_clips"][0]["clip_gain"], 0.8);
    approx(&frame["timeline"]["active_video_clips"][0]["track_gain"], 0.5);
    approx(&frame["timeline"]["active_video_clips"][0]["effective_gain"], 0.4);
    assert_eq!(frame["timeline"]["active_video_clips"][0]["transition"], "slide");
    assert_eq!(frame["timeline"]["active_video_clips"][0]["transition_progress"], 0.5);
    assert_eq!(frame["timeline"]["active_video_clips"][0]["transition_in"]["kind"], "slide");
    assert_eq!(frame["timeline"]["active_video_clips"][0]["transition_in"]["active"], true);
    assert_eq!(frame["timeline"]["active_video_clips"][0]["transition_in"]["progress"], 0.5);
    assert_eq!(frame["timeline"]["active_audio_clips"][0]["clip"], "tone");
    assert_eq!(frame["timeline"]["active_audio_clips"][0]["track_gain"], 0.75);
    let tracks = frame["timeline"]["tracks"].as_array().expect("tracks");
    assert_eq!(tracks.len(), 3);
    let v1 = tracks.iter().find(|track| track["id"] == "v1").expect("v1");
    assert_eq!(v1["solo"], true);
    approx(&v1["gain"], 0.5);
    approx(&v1["pan"], -0.25);
    assert_eq!(v1["included_by_mute_and_solo"], true);
    let v2 = tracks.iter().find(|track| track["id"] == "v2").expect("v2");
    assert_eq!(v2["included_by_mute_and_solo"], false);
    let a1 = tracks.iter().find(|track| track["id"] == "a1").expect("a1");
    approx(&a1["gain"], 0.75);
    approx(&a1["pan"], 0.5);

    let overlay_meta = node_meta(&nodes, "timeline:clip-slide");
    assert_eq!(overlay_meta["transition"]["kind"], "slide");
    assert_eq!(overlay_meta["transition"]["visible"], 0.5);
    assert_eq!(overlay_meta["transition"]["progress"], 0.5);
    assert_eq!(overlay_meta["timeline"]["available"], true);
    assert_eq!(overlay_meta["timeline"]["metadata"]["clip"], "clip-slide");
    approx(&overlay_meta["timeline"]["metadata"]["effective_gain"], 0.4);
    assert_eq!(overlay_meta["timeline"]["track"]["id"], "v1");
    assert_eq!(overlay_meta["timeline"]["track"]["solo"], true);
    assert_eq!(tile_dims(&slide_export.html, "timeline:clip-slide"), Some((40, 40)));
    let slide_png = data_uri_frame(&slide_export.html, "data-node-ref=\"timeline:clip-slide\"");
    assert_eq!((slide_png.width(), slide_png.height()), (40, 40));
    assert_eq!(slide_export.report.timeline.as_ref().expect("report timeline").active_video_clips.len(), 1);

    let dip_timeline = video_timeline(TransitionKind::DipToColor);
    let dip_samples = sample_timeline(&dip_timeline, time).expect("dip samples");
    let dip_sample = &dip_samples[0];
    assert_eq!(dip_sample.clip, "clip-dip");
    assert_eq!(dip_sample.transition, Some(TransitionKind::DipToColor));
    assert_eq!(dip_sample.transition_progress, Some(0.5));
    assert_eq!(dip_sample.opacity, 1.0);
    let dip_metadata = HtmlTimelineMetadata::from_timeline(&dip_timeline, time).expect("metadata");
    let dip_overlay = TimelineOverlay {
        id: node_id("timeline:clip-dip"),
        frame: std::sync::Arc::new(
            Frame::filled(80, 40, Color::from_srgba8(0, 0, 255, 255)).expect("frame"),
        ),
        opacity: dip_sample.opacity,
        transition: Some(TimelineOverlayTransition {
            kind: TransitionKind::DipToColor,
            visible: dip_sample.transition_progress.expect("progress"),
        }),
    };
    let dip_export = renderer
        .export_html_frame_with_timeline(
            &scene,
            &AssetMap::new(),
            &HtmlStates::new(),
            &[dip_overlay],
            HtmlFrameExportOptions::new(30, rate()),
            Some(&dip_metadata),
        )
        .expect("dip export");
    let (dip_frame, dip_nodes) = parse_ninocut_comments(&dip_export.html);
    assert_eq!(dip_frame["timeline"]["active_video_clips"][0]["transition"], "dip_to_color");
    assert_eq!(dip_frame["timeline"]["active_video_clips"][0]["sampled_opacity"], 1.0);
    assert_eq!(dip_frame["timeline"]["active_video_clips"][0]["transition_in"]["progress"], 0.5);
    let dip_overlay_meta = node_meta(&dip_nodes, "timeline:clip-dip");
    assert_eq!(dip_overlay_meta["transition"]["kind"], "dip_to_color");
    assert_eq!(dip_overlay_meta["transition"]["visible"], 0.5);
    assert_eq!(dip_overlay_meta["opacity"], 1.0);
    assert_eq!(dip_overlay_meta["timeline"]["metadata"]["sampled_opacity"], 1.0);
    assert_eq!(tile_dims(&dip_export.html, "timeline:clip-dip"), Some((80, 40)));
    let dip_png = data_uri_frame(&dip_export.html, "data-node-ref=\"timeline:clip-dip\"");
    assert_eq!((dip_png.width(), dip_png.height()), (80, 40));
    assert_eq!(dip_png.pixel(0, 0).expect("dip pixel")[3], 255);
}
