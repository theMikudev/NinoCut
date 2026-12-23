//! Validation tests that build documents through the real Rust types and
//! check the published schemas accept exactly what the serializers emit.

use std::collections::{BTreeMap, BTreeSet};

use ninocut_anim::{
    AnimValue, AnimationChannel, AnimationClip, ChannelModifier, ClipId, ClipKind, Easing,
    Keyframe, Marker, PropertyPath, Timeline, TimelineClip, Track, TrackKind, TrackId,
    Transition, TransitionKind,
};
use ninocut_core::{
    AssetId, BlendMode, Color, ErrorCode, ErrorInfo, FrameRate, NodeId, PrecompId, Time,
    Transform, Vec2, Vec3, Vec4, CLI_SCHEMA, VERSION,
};
use ninocut_engine::{InteractionState, Project};
use ninocut_plugins::{
    EffectMetadata, EffectParam, MarketplaceEntry, MarketplaceIndex, PluginManifest, PluginSuite,
    SuitePlugin, MARKETPLACE_INDEX_SCHEMA, PLUGIN_SCHEMA, PLUGIN_SUITE_SCHEMA,
};
use ninocut_scene::{
    AnchorMode, CornerRadii, Effect, FontStyle, Gradient, GradientStop, ImageFit, Mask, MaskId,
    MaskShape, Node, NodeKind, PathCommand, PathFillRule, PrecompDefinition, Scene, Stroke,
    TextAlign, TextStyle, TextBoxSize, TimeRemap, TimeRemapKeyframe,
};
use ninocut_schemas::{schema_for, validate_document, SchemaError};
use serde_json::{json, Value};

fn node_id(value: &str) -> NodeId {
    NodeId::new(value).expect("valid node id")
}

fn asset_id(value: &str) -> AssetId {
    AssetId::new(value).expect("valid asset id")
}

fn clip_id(value: &str) -> ClipId {
    ClipId::new(value).expect("valid clip id")
}

fn track_id(value: &str) -> TrackId {
    TrackId::new(value).expect("valid track id")
}

fn time(numerator: i64, denominator: i64) -> Time {
    Time::new(numerator, denominator).expect("valid time")
}

#[test]
fn schemas_document_text_font_style_as_optional_enum() {
    for (name, schema) in [
        ("scene.schema.json", ninocut_schemas::SCENE_SCHEMA),
        ("project.schema.json", ninocut_schemas::PROJECT_SCHEMA),
        ("checkpoint.schema.json", ninocut_schemas::CHECKPOINT_SCHEMA),
    ] {
        let value: Value = serde_json::from_str(schema).expect("schema JSON");
        let style = &value["$defs"]["text_style"];
        let required = style["required"].as_array().expect("required array");
        assert!(
            !required.iter().any(|entry| entry == "font_style"),
            "{name}: font_style must stay optional for existing documents"
        );
        let font_style = &style["properties"]["font_style"];
        assert_eq!(font_style["type"], "string", "{name}");
        assert_eq!(
            font_style["enum"],
            json!(["normal", "italic", "oblique"]),
            "{name}"
        );
        assert_eq!(font_style["default"], "normal", "{name}");
    }
}

#[test]
fn schemas_document_radial_gradient_center_units() {
    for (name, schema) in [
        ("scene.schema.json", ninocut_schemas::SCENE_SCHEMA),
        ("project.schema.json", ninocut_schemas::PROJECT_SCHEMA),
        ("checkpoint.schema.json", ninocut_schemas::CHECKPOINT_SCHEMA),
    ] {
        let value: Value = serde_json::from_str(schema).expect("schema JSON");
        let radial = &value["$defs"]["gradient"]["oneOf"][1];
        let description = radial["description"].as_str().expect("radial description");
        assert!(
            description.contains("node-local pixels") && description.contains("not normalized"),
            "{name}: {description}"
        );
        let center = radial["properties"]["center"]["description"]
            .as_str()
            .expect("radial center description");
        assert!(
            center.contains("node-local pixels") && center.contains("not normalized"),
            "{name}: {center}"
        );
        let shape = value["$defs"]["radial_shape"]["description"]
            .as_str()
            .expect("radial shape description");
        assert!(shape.contains("farthest"), "{name}: {shape}");
    }
}

fn validate(schema: &str, document: &Value) {
    if let Err(error) = validate_document(schema, document) {
        panic!("{schema} rejected a real document: {error}");
    }
}

#[test]
fn schemas_validate_image_corner_radii_additively() {
    let scene = fixture_scene();
    let document: Value =
        serde_json::from_str(&scene.to_json().expect("scene JSON")).expect("scene value");
    assert_eq!(document["nodes"]["image"]["kind"], "image");
    assert_eq!(document["nodes"]["image"]["corner_radii"]["top_left"], 18.0);
    assert_eq!(document["nodes"]["image"]["corner_radii"]["bottom_right"], 4.0);
    validate("scene", &document);

    // Old image nodes without corner_radii remain valid.
    let mut legacy = document.clone();
    legacy["nodes"]["image"]
        .as_object_mut()
        .expect("image node object")
        .remove("corner_radii");
    validate("scene", &legacy);

    // Negative radii are rejected by the shared corner_radii definition.
    let mut negative = document.clone();
    negative["nodes"]["image"]["corner_radii"]["bottom_left"] = json!(-1.0);
    assert!(
        validate_document("scene", &negative).is_err(),
        "negative image corner radius must be rejected"
    );

    let project = fixture_project();
    let project_document: Value =
        serde_json::from_str(&project.to_json_pretty().expect("project JSON"))
            .expect("project value");
    validate("project", &project_document);
    assert_eq!(
        project_document["scene"]["nodes"]["image"]["corner_radii"]["top_right"],
        10.0
    );
    let checkpoint = json!({
        "schema": "ninocut.checkpoint/v1",
        "id": "image-corner-checkpoint",
        "label": "image corners",
        "created": 1_766_000_000u64,
        "snapshot": serde_json::to_value(scene.snapshot().expect("snapshot")).expect("snapshot"),
    });
    validate("checkpoint", &checkpoint);
    assert_eq!(
        checkpoint["snapshot"]["scene"]["nodes"]["image"]["corner_radii"]["top_left"],
        18.0
    );
}

fn without_key(document: &Value, key: &str) -> Value {
    let mut object = document
        .as_object()
        .expect("document is an object")
        .clone();
    object.remove(key);
    Value::Object(object)
}

fn fixture_scene() -> Scene {
    let mut scene = Scene::new(1920.0, 1080.0, Color::new(0.02, 0.02, 0.03, 1.0))
        .expect("scene");
    let mut metadata = BTreeMap::new();
    metadata.insert("author".to_string(), json!("schema tests"));
    metadata.insert(
        "nested".to_string(),
        json!({ "tags": ["scene", "schema"], "revision": 3 }),
    );
    scene.set_metadata(Some(metadata));

    let mut root = Node::group(node_id("root"));
    root.transform = Transform {
        position: Vec3::new(120.0, 80.0, 0.0),
        rotation: Vec3::new(0.0, 0.0, 15.0),
        scale: Vec3::new(1.0, 1.0, 1.0),
        anchor: Vec2::new(0.5, 0.5),
    };
    root.blend_mode = BlendMode::Multiply;
    root.material.fill = Some(Color::WHITE);
    root.material.stroke = Some(Stroke {
        color: Color::BLACK,
        width: 2.0,
    });
    root.effects.push(Effect::Blur { radius: 1.5 });
    root.effects.push(Effect::Shadow {
        color: Color::new(0.0, 0.0, 0.0, 0.4),
        offset: Vec2::new(4.0, 6.0),
        blur: 8.0,
    });
    root.effects.push(Effect::ColorAdjust {
        brightness: 1.1,
        contrast: 0.9,
        saturation: 1.2,
    });
    root.effects.push(Effect::Glow {
        color: Color::new(1.0, 0.6, 0.2, 0.8),
        radius: 5.0,
        intensity: 1.5,
    });
    root.masks.push(Mask {
        feather: 2.0,
        ..Mask::new(
            MaskId::new("root-mask").expect("mask id"),
            MaskShape::Ellipse {
                center: Vec2::new(640.0, 360.0),
                radii: Vec2::new(600.0, 320.0),
            },
        )
    });
    scene.add_node(root).expect("root");

    let mut layer = Node::group(node_id("layer"));
    layer.parent = Some(node_id("root"));
    layer.blend_mode = BlendMode::Screen;
    scene.add_node(layer).expect("layer");

    let mut rect = Node::new(
        node_id("rect"),
        NodeKind::Rect {
            size: Vec2::new(640.0, 360.0),
            corner_radii: CornerRadii {
                top_left: 12.0,
                top_right: 12.0,
                bottom_right: 4.0,
                bottom_left: 0.0,
            },
        },
    );
    rect.parent = Some(node_id("root"));
    rect.anchor_mode = AnchorMode::Pivot;
    rect.blend_mode = BlendMode::Overlay;
    rect.material.fill = Some(Color::new(0.9, 0.2, 0.1, 1.0));
    rect.material.stroke = Some(Stroke {
        color: Color::WHITE,
        width: 3.0,
    });
    rect.effects.push(Effect::Blur { radius: 2.0 });
    rect.plugin_effects.push(ninocut_scene::PluginEffect {
        plugin: "com.example.tint".to_string(),
        params: json!({"amount": 0.5}),
        enabled: true,
        padding: 4.0,
    });
    scene.add_node(rect).expect("rect");

    let mut ellipse = Node::new(
        node_id("ellipse"),
        NodeKind::Ellipse {
            radii: Vec2::new(80.0, 40.0),
        },
    );
    ellipse.parent = Some(node_id("layer"));
    ellipse.opacity = 0.75;
    ellipse.material.fill = Some(Color::new(0.1, 0.8, 0.4, 0.5));
    scene.add_node(ellipse).expect("ellipse");

    let mut image = Node::new(
        node_id("image"),
        NodeKind::Image {
            asset: asset_id("logo"),
            size: Vec2::new(256.0, 256.0),
            fit: ImageFit::Fill,
            corner_radii: CornerRadii {
                top_left: 18.0,
                top_right: 10.0,
                bottom_right: 4.0,
                bottom_left: 0.0,
            },
        },
    );
    image.parent = Some(node_id("layer"));
    image.blend_mode = BlendMode::Add;
    scene.add_node(image).expect("image");

    let mut text = Node::new(
        node_id("text"),
        NodeKind::Text {
            content: "Schema driven".to_string(),
            style: TextStyle {
                font_family: "Inter".to_string(),
                font_size: 48.0,
                font_weight: 700,
                font_style: FontStyle::Italic,
                color: Color::WHITE,
                line_height: 1.1,
                letter_spacing: -0.5,
                align: TextAlign::Center,
                max_width: Some(800.0),
            },
            box_size: Some(TextBoxSize::Fixed(Vec2::new(800.0, 120.0))),
        },
    );
    text.parent = Some(node_id("root"));
    scene.add_node(text).expect("text");

    let mut video = Node::new(
        node_id("video"),
        NodeKind::Video {
            asset: asset_id("clip.mp4"),
            size: Vec2::new(1280.0, 720.0),
            source_in: time(1, 2),
            source_out: Some(time(9, 2)),
            speed: 1.5,
            volume: 0.65,
            looped: true,
        },
    );
    video.parent = Some(node_id("root"));
    video.visible = false;
    scene.add_node(video).expect("video");

    let mut html = Node::new(
        node_id("html"),
        NodeKind::Html {
            markup: "<div class=\"title\">Hello</div>".to_string(),
            size: Vec2::new(420.0, 120.0),
        },
    );
    html.parent = Some(node_id("root"));
    scene.add_node(html).expect("html");

    let mut mesh = Node::new(
        node_id("mesh"),
        NodeKind::Mesh3D {
            asset: asset_id("model.glb"),
            size: Some(Vec2::new(400.0, 400.0)),
        },
    );
    mesh.parent = Some(node_id("root"));
    scene.add_node(mesh).expect("mesh");

    let mut path = Node::new(
        node_id("path"),
        NodeKind::Path {
            commands: vec![
                PathCommand::MoveTo {
                    to: Vec2::new(0.0, 0.0),
                },
                PathCommand::LineTo {
                    to: Vec2::new(120.0, 0.0),
                },
                PathCommand::CubicTo {
                    control1: Vec2::new(160.0, 0.0),
                    control2: Vec2::new(160.0, 80.0),
                    to: Vec2::new(120.0, 80.0),
                },
                PathCommand::Close,
            ],
            closed: true,
            fill_rule: PathFillRule::EvenOdd,
        },
    );
    path.parent = Some(node_id("root"));
    path.material.fill_gradient = Some(Gradient::linear(
        90.0,
        vec![
            GradientStop {
                color: Color::new(1.0, 0.0, 0.0, 1.0),
                position: Some(0.0),
            },
            GradientStop {
                color: Color::new(0.0, 0.0, 1.0, 0.5),
                position: None,
            },
        ],
    ));
    path.material.stroke_gradient = Some(ninocut_scene::StrokeGradient {
        width: 3.0,
        gradient: Gradient::radial(
            ninocut_scene::RadialShape::Circle,
            Vec2::new(60.0, 40.0),
            vec![
                GradientStop {
                    color: Color::WHITE,
                    position: Some(0.0),
                },
                GradientStop {
                    color: Color::BLACK,
                    position: Some(1.0),
                },
            ],
        ),
    });
    path.masks.push(Mask {
        invert: true,
        ..Mask::new(
            MaskId::new("path-mask").expect("mask id"),
            MaskShape::Polygon {
                points: vec![
                    Vec2::new(0.0, 0.0),
                    Vec2::new(120.0, 0.0),
                    Vec2::new(60.0, 80.0),
                ],
            },
        )
    });
    scene.add_node(path).expect("path");

    let mut badge_definition =
        PrecompDefinition::new(320.0, 180.0, Color::TRANSPARENT).expect("precomp definition");
    badge_definition.name = "Badge".to_string();
    let mut badge_rect = Node::rect(node_id("badge-rect"), Vec2::new(160.0, 90.0));
    badge_rect.material.fill = Some(Color::WHITE);
    badge_definition.add_node(badge_rect).expect("badge rect");
    let mut badge_clip =
        AnimationClip::new(clip_id("badge-fade"), "Badge Fade", time(1, 1)).expect("badge clip");
    badge_clip
        .add_channel(
            AnimationChannel::new(
                PropertyPath::Opacity,
                vec![
                    Keyframe::new(time(0, 1), AnimValue::scalar(0.0)),
                    Keyframe::new(time(1, 1), AnimValue::scalar(1.0)),
                ],
            )
            .expect("badge opacity"),
        )
        .expect("badge channel");
    badge_definition
        .attach_animation(&node_id("badge-rect"), badge_clip)
        .expect("badge animation");
    scene
        .add_precomp(PrecompId::new("badge").expect("precomp id"), badge_definition)
        .expect("precomp definition");
    let precomp_id = PrecompId::new("badge").expect("precomp id");
    let mut precomp_instance = Node::new(
        node_id("precomp"),
        NodeKind::Precomp {
            precomp: precomp_id,
            time_offset: time(1, 2),
            time_scale: time(2, 1),
            time_remap: Some(TimeRemap {
                keyframes: vec![
                    TimeRemapKeyframe {
                        at: time(0, 1),
                        value: time(0, 1),
                    },
                    TimeRemapKeyframe {
                        at: time(1, 1),
                        value: time(1, 2),
                    },
                ],
            }),
        },
    );
    precomp_instance.parent = Some(node_id("root"));
    precomp_instance.effects.push(Effect::Blur { radius: 1.0 });
    scene.add_node(precomp_instance).expect("precomp");

    let mut clip =
        AnimationClip::new(clip_id("fade"), "Fade", time(2, 1)).expect("clip");
    clip.start = time(0, 1);
    clip.add_channel(
        AnimationChannel::new(
            PropertyPath::Opacity,
            vec![
                Keyframe::with_easing(time(0, 1), AnimValue::scalar(0.0), Easing::Linear),
                Keyframe::with_easing(
                    time(1, 1),
                    AnimValue::scalar(1.0),
                    Easing::cubic_bezier(0.42, 0.0, 0.58, 1.0).expect("bezier"),
                ),
            ],
        )
        .expect("opacity channel"),
    )
    .expect("opacity");
    clip.add_channel(
        AnimationChannel::new(
            PropertyPath::Position,
            vec![
                Keyframe::with_easing(
                    time(0, 1),
                    AnimValue::vec3(Vec3::new(0.0, 0.0, 0.0)),
                    Easing::Step,
                ),
                Keyframe::with_easing(
                    time(2, 1),
                    AnimValue::vec3(Vec3::new(100.0, 40.0, 0.0)),
                    Easing::Linear,
                ),
            ],
        )
        .expect("position channel"),
    )
    .expect("position");
    clip.add_channel(
        AnimationChannel::new(
            PropertyPath::Visible,
            vec![
                Keyframe::new(time(0, 1), AnimValue::boolean(true)),
                Keyframe::new(time(1, 1), AnimValue::boolean(false)),
            ],
        )
        .expect("visible channel"),
    )
    .expect("visible");
    clip.add_channel(
        AnimationChannel::new(
            PropertyPath::FillColor,
            vec![
                Keyframe::new(
                    time(0, 1),
                    AnimValue::color(Color::new(0.0, 0.0, 0.0, 1.0)),
                ),
                Keyframe::new(
                    time(1, 1),
                    AnimValue::color(Color::new(1.0, 0.5, 0.0, 1.0)),
                ),
            ],
        )
        .expect("color channel"),
    )
    .expect("color");
    clip.add_channel(
        AnimationChannel::new(
            PropertyPath::Transform,
            vec![
                Keyframe::new(time(0, 1), AnimValue::transform(Transform::identity())),
                Keyframe::new(
                    time(1, 1),
                    AnimValue::transform(Transform::translation(20.0, 10.0, 0.0)),
                ),
            ],
        )
        .expect("transform channel"),
    )
    .expect("transform");
    clip.add_channel(
        AnimationChannel::new(
            PropertyPath::GenericBool("mask.root-mask.enabled".to_string()),
            vec![Keyframe::new(time(0, 1), AnimValue::boolean(true))],
        )
        .expect("generic bool channel"),
    )
    .expect("generic bool");
    clip.add_channel(
        AnimationChannel::new(
            PropertyPath::GenericColor("glow".to_string()),
            vec![Keyframe::new(
                time(0, 1),
                AnimValue::color(Color::new(1.0, 0.8, 0.2, 1.0)),
            )],
        )
        .expect("generic channel"),
    )
    .expect("generic");
    clip.add_channel(
        AnimationChannel::new(
            PropertyPath::GenericVec2("plugin_effect.0.offset".to_string()),
            vec![
                Keyframe::new(time(0, 1), AnimValue::vec2(Vec2::new(0.0, 0.0))),
                Keyframe::new(time(1, 1), AnimValue::vec2(Vec2::new(1.0, 2.0))),
            ],
        )
        .expect("generic vec2 channel"),
    )
    .expect("generic vec2");
    clip.add_channel(
        AnimationChannel::new(
            PropertyPath::GenericVec3("plugin_effect.0.bias".to_string()),
            vec![
                Keyframe::new(time(0, 1), AnimValue::vec3(Vec3::new(0.0, 0.0, 0.0))),
                Keyframe::new(time(1, 1), AnimValue::vec3(Vec3::new(0.2, 0.4, 0.6))),
            ],
        )
        .expect("generic vec3 channel"),
    )
    .expect("generic vec3");
    clip.add_channel(
        AnimationChannel::new(
            PropertyPath::GenericVec4("plugin_effect.0.quad".to_string()),
            vec![
                Keyframe::new(time(0, 1), AnimValue::vec4(Vec4::new(0.0, 0.0, 0.0, 0.0))),
                Keyframe::new(time(1, 1), AnimValue::vec4(Vec4::new(0.2, 0.4, 0.6, 0.8))),
            ],
        )
        .expect("generic vec4 channel"),
    )
    .expect("generic vec4");
    clip.add_channel(
        AnimationChannel::new(
            PropertyPath::StyleColor,
            vec![Keyframe::new(
                time(0, 1),
                AnimValue::color(Color::new(1.0, 1.0, 1.0, 1.0)),
            )],
        )
        .expect("style color channel"),
    )
    .expect("style color");
    clip.add_channel(
        AnimationChannel::new(
            PropertyPath::FontSize,
            vec![Keyframe::new(time(0, 1), AnimValue::scalar(24.0))],
        )
        .expect("font size channel"),
    )
    .expect("font size");
    clip.add_channel(
        AnimationChannel::new(
            PropertyPath::LetterSpacing,
            vec![Keyframe::new(time(0, 1), AnimValue::scalar(0.5))],
        )
        .expect("letter spacing channel"),
    )
    .expect("letter spacing");
    clip.add_channel(
        AnimationChannel::new(
            PropertyPath::Size,
            vec![
                Keyframe::new(time(0, 1), AnimValue::vec2(Vec2::new(10.0, 20.0))),
                Keyframe::new(time(1, 1), AnimValue::vec2(Vec2::new(30.0, 40.0))),
            ],
        )
        .expect("size channel")
        .with_modifiers(vec![ChannelModifier::looped(Some(2))])
        .expect("loop modifier"),
    )
    .expect("size");
    clip.add_channel(
        AnimationChannel::new(
            PropertyPath::CornerRadius,
            vec![Keyframe::new(time(0, 1), AnimValue::scalar(4.0))],
        )
        .expect("corner radius channel"),
    )
    .expect("corner radius");
    clip.add_channel(
        AnimationChannel::new(
            PropertyPath::StrokeWidth,
            vec![Keyframe::new(time(0, 1), AnimValue::scalar(2.0))],
        )
        .expect("stroke width channel")
        .with_modifiers(vec![ChannelModifier::ping_pong(None)])
        .expect("ping pong modifier"),
    )
    .expect("stroke width");
    clip.add_channel(
        AnimationChannel::new(
            PropertyPath::StrokeColor,
            vec![Keyframe::new(
                time(0, 1),
                AnimValue::color(Color::new(0.0, 1.0, 0.0, 1.0)),
            )],
        )
        .expect("stroke color channel"),
    )
    .expect("stroke color");
    scene
        .attach_animation(&node_id("rect"), clip)
        .expect("attach animation");

    scene
}

fn fixture_timeline() -> Timeline {
    let mut timeline = Timeline::new(
        FrameRate::new(30000, 1001).expect("frame rate"),
        time(10, 1),
    )
    .expect("timeline");

    let mut video_track = Track::new(track_id("video.main"), "Video", TrackKind::Video);
    let mut intro = TimelineClip::new(
        clip_id("intro"),
        "Intro",
        ClipKind::Video,
        time(0, 1),
        time(4, 1),
    )
    .with_asset(asset_id("clip.mp4"));
    intro.source_in = time(1, 2);
    intro.source_out = Some(time(9, 2));
    intro.speed = 1.25;
    intro.gain = 0.75;
    intro.fade_in = time(1, 4);
    intro.fade_out = time(1, 4);
    intro.transition_in = Some(
        Transition::new(TransitionKind::CrossDissolve, time(1, 2)).expect("transition"),
    );
    intro.transition_out =
        Some(Transition::new(TransitionKind::Fade, time(1, 2)).expect("transition"));
    video_track.clips.push(intro);

    let mut still = TimelineClip::new(
        clip_id("still"),
        "Still",
        ClipKind::Image,
        time(4, 1),
        time(2, 1),
    )
    .with_asset(asset_id("logo"));
    still.transition_in =
        Some(Transition::new(TransitionKind::Wipe, time(1, 2)).expect("transition"));
    still.transition_out =
        Some(Transition::new(TransitionKind::Slide, time(1, 2)).expect("transition"));
    video_track.clips.push(still);
    let mut outro = TimelineClip::new(
        clip_id("outro"),
        "Outro",
        ClipKind::Image,
        time(6, 1),
        time(4, 1),
    )
    .with_asset(asset_id("logo"));
    outro.transition_in =
        Some(Transition::new(TransitionKind::DipToColor, time(1, 2)).expect("transition"));
    video_track.clips.push(outro);
    video_track.gain = 0.8;
    video_track.pan = -0.25;
    video_track.solo = true;
    timeline.add_track(video_track).expect("video track");

    let mut audio_track = Track::new(track_id("audio.main"), "Audio", TrackKind::Audio);
    let mut music = TimelineClip::new(
        clip_id("music"),
        "Music",
        ClipKind::Audio,
        time(1, 1),
        time(5, 1),
    )
    .with_asset(asset_id("music.wav"));
    music.source_out = Some(time(7, 1));
    music.gain = 0.5;
    audio_track.clips.push(music);
    timeline.add_track(audio_track).expect("audio track");

    let mut text_track = Track::new(track_id("text.main"), "Text", TrackKind::Text);
    text_track.clips.push(TimelineClip::new(
        clip_id("title"),
        "Title",
        ClipKind::Text,
        time(0, 1),
        time(2, 1),
    ));
    timeline.add_track(text_track).expect("text track");

    let mut group_track = Track::new(track_id("group.main"), "Groups", TrackKind::Group);
    group_track.clips.push(TimelineClip::new(
        clip_id("bundle"),
        "Bundle",
        ClipKind::Group,
        time(0, 1),
        time(3, 1),
    ));
    timeline.add_track(group_track).expect("group track");

    timeline
        .add_marker(Marker::new(time(1, 1), "intro"))
        .expect("marker");
    timeline
        .add_marker(Marker::new(time(5, 1), "middle"))
        .expect("marker");
    timeline
        .add_marker(Marker::new(time(9, 1), "outro"))
        .expect("marker");
    timeline
        .set_in_out(Some(time(0, 1)), Some(time(9, 1)))
        .expect("in/out");
    timeline
}

fn fixture_project() -> Project {
    let mut project = Project::new("Schema Fixture", 640.0, 360.0).expect("project");
    project.scene = fixture_scene();
    project
        .assets
        .insert(asset_id("logo"), "assets/logo.png".to_string());
    project
        .assets
        .insert(asset_id("clip.mp4"), "media/clip.mp4".to_string());
    project
        .assets
        .insert(asset_id("music.wav"), "media/music.wav".to_string());
    project
        .assets
        .insert(asset_id("model.glb"), "models/model.glb".to_string());
    project.timeline = Some(fixture_timeline());
    project
}

fn fixture_manifest() -> PluginManifest {
    let manifest = PluginManifest {
        schema: PLUGIN_SCHEMA.to_string(),
        id: "com.example.blur".to_string(),
        name: "Blur Pro".to_string(),
        plugin_type: "effect".to_string(),
        description: "Gaussian blur effect".to_string(),
        author: "Example".to_string(),
        license: "MIT".to_string(),
        skills: Vec::new(),
        effect: EffectMetadata {
            name: "Blur".to_string(),
            description: "Gaussian blur".to_string(),
            media: ninocut_plugins::manifest::EffectMedia::Image,
            state_bytes: 0,
            fuel_limit: None,
            params: vec![EffectParam {
                name: "radius".to_string(),
                param_type: "float".to_string(),
                default: serde_json::json!(0.5),
                min: Some(0.0),
                max: Some(1.0),
                description: "Blur radius".to_string(),
                label: None,
                group: None,
                unit: None,
                ui: None,
                options: Vec::new(),
                animatable: true,
            }],
            inputs: Vec::new(),
            output: None,
            presets: Vec::new(),
        },
    };
    manifest.validate().expect("valid manifest");
    manifest
}

fn fixture_index() -> MarketplaceIndex {
    MarketplaceIndex {
        schema: MARKETPLACE_INDEX_SCHEMA.to_string(),
        plugins: vec![
            MarketplaceEntry {
                name: "blur".to_string(),
                repository: "https://github.com/example/blur".to_string(),
                official: false,
                suite: false,
            },
            MarketplaceEntry {
                name: "brightness".to_string(),
                repository: "https://github.com/example/brightness".to_string(),
                official: false,
                suite: false,
            },
        ],
    }
}

fn fixture_suite() -> PluginSuite {
    PluginSuite {
        schema: PLUGIN_SUITE_SCHEMA.to_string(),
        name: "NinoCut MainFX".to_string(),
        description: "Official effect suite".to_string(),
        author: "theMikudev".to_string(),
        license: "MIT".to_string(),
        plugins: vec![
            SuitePlugin {
                asset: Some("brightness.wasm".to_string()),
                path: None,
                manifest: fixture_manifest(),
            },
            SuitePlugin {
                asset: None,
                path: None,
                manifest: PluginManifest {
                    id: "com.example.contrast".to_string(),
                    name: "Contrast Pro".to_string(),
                    ..fixture_manifest()
                },
            },
        ],
    }
}

fn frame_metadata(frame_index: u64) -> Value {
    json!({
        "frame_index": frame_index,
        "width": 640,
        "height": 360,
        "alpha": {
            "min": 0,
            "max": 255,
            "mean": 127.5,
            "transparent_pixels": 10,
            "partial_pixels": 20,
            "opaque_pixels": 230,
            "total_pixels": 260
        },
        "mean_luma": 88.25,
        "phash": "0123456789abcdef"
    })
}

#[test]
fn scene_documents_with_every_node_kind_validate() {
    let scene = fixture_scene();
    let document: Value = serde_json::from_str(&scene.to_json().expect("scene JSON"))
        .expect("scene value");
    validate("scene", &document);

    let kinds: BTreeSet<&str> = document["nodes"]
        .as_object()
        .expect("nodes map")
        .values()
        .map(|node| node["kind"].as_str().expect("kind"))
        .collect();
    assert_eq!(
        kinds,
        BTreeSet::from([
            "ellipse", "group", "html", "image", "mesh3d", "path", "precomp", "rect", "text",
            "video"
        ])
    );
    assert!(document["animations"]
        .as_object()
        .expect("animations")
        .contains_key("rect"));

    let minimal = Scene::default();
    let minimal_document: Value =
        serde_json::from_str(&minimal.to_json().expect("minimal scene JSON"))
            .expect("minimal scene value");
    validate("scene", &minimal_document);
    assert!(minimal_document.get("metadata").is_none());
    assert_eq!(minimal_document["nodes"].as_object().unwrap().len(), 0);
}

#[test]
fn m23_additive_scene_fields_and_aliases_validate_and_round_trip() {
    let mut document: Value = serde_json::from_str(
        &fixture_scene().to_json().expect("scene JSON"),
    )
    .expect("scene value");
    document["nodes"]["rect"]["anchor_mode"] = json!("pivot");
    document["nodes"]["text"]["box_size"] = json!("auto");
    document["nodes"]["path"]["fill_rule"] = json!("even-odd");
    validate("scene", &document);

    let parsed = Scene::from_json(&document.to_string()).expect("aliases parse");
    let canonical = parsed.to_json().expect("canonical JSON");
    let canonical_value: Value = serde_json::from_str(&canonical).expect("canonical value");
    validate("scene", &canonical_value);
    assert_eq!(canonical_value["nodes"]["rect"]["anchor_mode"], json!("pivot"));
    assert_eq!(canonical_value["nodes"]["text"]["box_size"], json!("auto"));
    assert_eq!(canonical_value["nodes"]["path"]["fill_rule"], json!("even_odd"));

    for fill_rule in ["non_zero", "nonzero", "non-zero", "even_odd", "evenodd", "even-odd"] {
        let mut alias = document.clone();
        alias["nodes"]["path"]["fill_rule"] = json!(fill_rule);
        validate("scene", &alias);
    }
    for box_size in [json!("auto"), json!([800.0, 120.0]), json!({"x": 800.0, "y": 120.0})] {
        let mut alias = document.clone();
        alias["nodes"]["text"]["box_size"] = box_size;
        validate("scene", &alias);
    }
}

#[test]
fn m34_adjustment_layer_documents_validate_and_round_trip() {
    let mut scene = Scene::new(32.0, 16.0, Color::BLACK).expect("scene");
    let mut lower = Node::rect(node_id("lower"), Vec2::new(32.0, 16.0));
    lower.material.fill = Some(Color::new(1.0, 0.0, 0.0, 1.0));
    scene.add_node(lower).expect("lower");
    let mut grade = Node::adjustment_group(node_id("grade"));
    grade.effects.push(Effect::ColorAdjust {
        brightness: 0.5,
        contrast: 1.0,
        saturation: 1.0,
    });
    grade.masks.push(Mask::new(
        MaskId::new("focus").expect("mask id"),
        MaskShape::Rect {
            x: 0.0,
            y: 0.0,
            width: 16.0,
            height: 16.0,
            corner_radius: 0.0,
        },
    ));
    scene.add_node(grade).expect("grade");
    let mut upper = Node::rect(node_id("upper"), Vec2::new(8.0, 8.0));
    upper.material.fill = Some(Color::new(0.0, 1.0, 0.0, 1.0));
    scene.add_node(upper).expect("upper");

    let json = scene.to_json().expect("scene JSON");
    let document: Value = serde_json::from_str(&json).expect("scene value");
    assert_eq!(document["nodes"]["grade"]["adjustment"], json!(true));
    assert!(document["nodes"]["lower"].get("adjustment").is_none());
    validate("scene", &document);
    assert_eq!(Scene::from_json(&json).expect("round trip"), scene);

    let mut project = Project::new("Adjustment", 32.0, 16.0).expect("project");
    project.scene = scene.clone();
    let project_document = serde_json::to_value(&project).expect("project value");
    assert_eq!(
        project_document["scene"]["nodes"]["grade"]["adjustment"],
        json!(true)
    );
    validate("project", &project_document);

    let snapshot = scene.snapshot().expect("snapshot");
    let schema_id = schema_for("checkpoint").expect("checkpoint schema").id;
    let checkpoint = json!({
        "schema": schema_id,
        "id": "checkpoint-adjustment",
        "label": "adjustment",
        "created": 1_766_000_000u64,
        "snapshot": serde_json::to_value(&snapshot).expect("snapshot value"),
    });
    validate("checkpoint", &checkpoint);

    let mut explicit_false = document.clone();
    explicit_false["nodes"]["grade"]["adjustment"] = json!(false);
    validate("scene", &explicit_false);

    let mut bad_type = document.clone();
    bad_type["nodes"]["grade"]["adjustment"] = json!("yes");
    assert!(validate_document("scene", &bad_type).is_err());

    let mut non_group = document.clone();
    non_group["nodes"]["upper"]["adjustment"] = json!(true);
    assert!(validate_document("scene", &non_group).is_err());
}

#[test]
fn m37_semantic_node_tag_documents_validate_and_round_trip() {
    let mut scene = Scene::new(32.0, 16.0, Color::BLACK).expect("scene");
    let mut hero = Node::rect(node_id("hero"), Vec2::new(32.0, 16.0));
    hero.tags = vec![
        "hero".to_owned(),
        "camera.primary".to_owned(),
        "audio.voiceover".to_owned(),
    ];
    scene.add_node(hero).expect("hero");
    let json = scene.to_json().expect("scene JSON");
    let document: Value = serde_json::from_str(&json).expect("scene value");
    assert_eq!(
        document["nodes"]["hero"]["tags"],
        json!(["hero", "camera.primary", "audio.voiceover"])
    );
    validate("scene", &document);
    assert_eq!(Scene::from_json(&json).expect("round trip"), scene);

    // Every node kind schema variant accepts the optional tags array.
    let mut all_kinds: Value = serde_json::from_str(
        &fixture_scene().to_json().expect("fixture scene JSON"),
    )
    .expect("fixture scene value");
    for node in all_kinds["nodes"]
        .as_object_mut()
        .expect("nodes map")
        .values_mut()
    {
        node["tags"] = json!(["hero", "camera.primary"]);
    }
    validate("scene", &all_kinds);

    // Project documents and checkpoint snapshots carry tags through the nested
    // scene schema.
    let mut project = Project::new("Tags", 32.0, 16.0).expect("project");
    project.scene = scene.clone();
    let project_document = serde_json::to_value(&project).expect("project value");
    assert_eq!(
        project_document["scene"]["nodes"]["hero"]["tags"],
        json!(["hero", "camera.primary", "audio.voiceover"])
    );
    validate("project", &project_document);
    let snapshot = scene.snapshot().expect("snapshot");
    let checkpoint = json!({
        "schema": schema_for("checkpoint").expect("checkpoint schema").id,
        "id": "checkpoint-tags",
        "label": "tags",
        "created": 1_766_000_000u64,
        "snapshot": serde_json::to_value(&snapshot).expect("snapshot value"),
    });
    validate("checkpoint", &checkpoint);

    // Empty tags are omitted from serialization but explicit [] remains valid.
    let plain = Node::rect(node_id("plain"), Vec2::new(8.0, 8.0));
    assert!(serde_json::to_value(&plain)
        .expect("plain node")
        .get("tags")
        .is_none());
    let mut empty_tags = document.clone();
    empty_tags["nodes"]["hero"]["tags"] = json!([]);
    validate("scene", &empty_tags);

    // Boundary values are accepted.
    let mut boundaries = document.clone();
    boundaries["nodes"]["hero"]["tags"] = json!((0..32)
        .map(|index| format!("tag{index}"))
        .collect::<Vec<_>>());
    validate("scene", &boundaries);
    boundaries["nodes"]["hero"]["tags"] = json!(["a".repeat(64)]);
    validate("scene", &boundaries);

    // Invalid tags, duplicates, and bounds are rejected by the schema.
    let invalid_values = vec![
        ("empty", json!([""])),
        ("uppercase", json!(["Hero"])),
        ("space", json!(["hero product"])),
        ("unicode", json!(["héro"])),
        ("leading_dot", json!([".hero"])),
        ("trailing_dot", json!(["hero."])),
        ("double_dot", json!(["hero..primary"])),
        ("disallowed", json!(["hero/primary"])),
        ("duplicate", json!(["hero", "hero"])),
        ("too_long", json!(["a".repeat(65)])),
        ("too_many", json!((0..33)
            .map(|index| format!("tag{index}"))
            .collect::<Vec<_>>())),
        ("not_array", json!("hero")),
        ("non_string", json!([1])),
    ];
    for (label, value) in invalid_values {
        let mut bad = document.clone();
        bad["nodes"]["hero"]["tags"] = value;
        assert!(
            validate_document("scene", &bad).is_err(),
            "scene schema must reject invalid tags: {label}"
        );
    }
}

#[test]
fn m23_invalid_scene_and_animation_fields_are_rejected() {
    let document: Value = serde_json::from_str(
        &fixture_scene().to_json().expect("scene JSON"),
    )
    .expect("scene value");
    validate("scene", &document);

    let mutations: Vec<(&str, Value)> = vec![
        ("anchor_mode", json!("center")),
        ("box_size_string", json!("fixed")),
        ("box_size_short", json!([800.0])),
        ("box_size_long", json!([800.0, 120.0, 1.0])),
        ("box_size_negative", json!([-1.0, 120.0])),
        ("fill_rule", json!("winding")),
    ];
    for (label, value) in mutations {
        let mut bad = document.clone();
        match label {
            "anchor_mode" => bad["nodes"]["rect"]["anchor_mode"] = value,
            "fill_rule" => bad["nodes"]["path"]["fill_rule"] = value,
            _ => bad["nodes"]["text"]["box_size"] = value,
        }
        let error = validate_document("scene", &bad)
            .expect_err(&format!("scene should reject {label}"));
        assert!(matches!(error, SchemaError::InvalidDocument { .. }));
    }

    let mut bad_path = document.clone();
    bad_path["animations"]["rect"][0]["channels"][0]["path"] =
        json!({"channel": "style_shadow"});
    assert!(validate_document("scene", &bad_path).is_err());

    let mut missing_name = document.clone();
    missing_name["animations"]["rect"][0]["channels"][0]["path"] =
        json!({"channel": "generic_vec2"});
    assert!(validate_document("scene", &missing_name).is_err());

    let mut missing_name_v3 = document.clone();
    missing_name_v3["animations"]["rect"][0]["channels"][0]["path"] =
        json!({"channel": "generic_vec3"});
    assert!(validate_document("scene", &missing_name_v3).is_err());

    let mut missing_name_v4 = document.clone();
    missing_name_v4["animations"]["rect"][0]["channels"][0]["path"] =
        json!({"channel": "generic_vec4"});
    assert!(validate_document("scene", &missing_name_v4).is_err());

    let mut bad_vec4_value = document.clone();
    {
        let channels = bad_vec4_value["animations"]["rect"][0]["channels"]
            .as_array_mut()
            .expect("channels");
        let vec4_channel = channels
            .iter_mut()
            .find(|channel| channel["path"]["channel"] == json!("generic_vec4"))
            .expect("generic vec4 channel");
        vec4_channel["keyframes"][0]["value"]["value"]
            .as_object_mut()
            .expect("vec4 value object")
            .remove("w");
    }
    assert!(validate_document("scene", &bad_vec4_value).is_err());

    let mut extra_name_field = document.clone();
    extra_name_field["animations"]["rect"][0]["channels"][0]["path"] =
        json!({"channel": "generic_vec2", "name": "plugin_effect.0.offset", "extra": 1});
    assert!(validate_document("scene", &extra_name_field).is_err());

    let mut two_modifiers = document.clone();
    two_modifiers["animations"]["rect"][0]["channels"][0]["modifiers"] = json!([
        {"type": "loop"},
        {"type": "ping_pong"}
    ]);
    assert!(validate_document("scene", &two_modifiers).is_err());

    let mut zero_count = document.clone();
    zero_count["animations"]["rect"][0]["channels"][0]["modifiers"] = json!([
        {"type": "loop", "count": 0}
    ]);
    assert!(validate_document("scene", &zero_count).is_err());

    let mut unknown_modifier = document.clone();
    unknown_modifier["animations"]["rect"][0]["channels"][0]["modifiers"] =
        json!([{"type": "bounce"}]);
    assert!(validate_document("scene", &unknown_modifier).is_err());

    let mut extra_modifier_field = document.clone();
    extra_modifier_field["animations"]["rect"][0]["channels"][0]["modifiers"] =
        json!([{"type": "loop", "extra": 1}]);
    assert!(validate_document("scene", &extra_modifier_field).is_err());
}

#[test]
fn m34_track_matte_documents_validate_and_reject_bad_fields() {
    let base: Value = serde_json::from_str(
        &fixture_scene().to_json().expect("scene JSON"),
    )
    .expect("scene value");
    validate("scene", &base);
    let mut document = base.clone();
    document["nodes"]["rect"]["track_matte"] =
        json!({"layer": "layer", "mode": "luma_inverted"});
    validate("scene", &document);

    let mut scene = fixture_scene();
    scene
        .update_node(&node_id("rect"), |node| {
            node.track_matte = Some(ninocut_scene::TrackMatte::with_mode(
                node_id("layer"),
                ninocut_scene::TrackMatteMode::LumaInverted,
            ));
            Ok(())
        })
        .expect("track matte update");
    let serialized: Value =
        serde_json::from_str(&scene.to_json().expect("scene JSON")).expect("scene value");
    validate("scene", &serialized);
    assert_eq!(
        serialized["nodes"]["rect"]["track_matte"],
        document["nodes"]["rect"]["track_matte"]
    );

    for mode in ["alpha", "luma", "alpha_inverted", "luma_inverted"] {
        let mut variant = document.clone();
        variant["nodes"]["rect"]["track_matte"]["mode"] = json!(mode);
        validate("scene", &variant);
    }
    for (label, matte) in [
        ("unknown mode", json!({"layer": "layer", "mode": "screen"})),
        ("missing layer", json!({"mode": "alpha"})),
        ("missing mode", json!({"layer": "layer"})),
        ("extra field", json!({"layer": "layer", "mode": "alpha", "extra": 1})),
        ("bad layer id", json!({"layer": "../escape", "mode": "alpha"})),
    ] {
        let mut bad = document.clone();
        bad["nodes"]["rect"]["track_matte"] = matte;
        let error = validate_document("scene", &bad)
            .expect_err(&format!("scene should reject track matte {label}"));
        assert!(matches!(error, SchemaError::InvalidDocument { .. }));
    }

    let mut project: Value = serde_json::from_str(
        &fixture_project().to_json_pretty().expect("project JSON"),
    )
    .expect("project value");
    project["scene"] = document.clone();
    validate("project", &project);

    let snapshot = fixture_scene().snapshot().expect("snapshot");
    let mut snapshot_value: Value = serde_json::from_str(
        &snapshot.to_json().expect("snapshot JSON"),
    )
    .expect("snapshot value");
    snapshot_value["scene"] = document;
    let checkpoint = json!({
        "schema": schema_for("checkpoint").expect("checkpoint schema").id,
        "id": "checkpoint-m34",
        "label": "track matte",
        "created": 1u64,
        "snapshot": snapshot_value
    });
    validate("checkpoint", &checkpoint);
}

#[test]
fn project_documents_with_and_without_timeline_validate() {
    let project = fixture_project();
    let document: Value =
        serde_json::from_str(&project.to_json_pretty().expect("project JSON"))
            .expect("project value");
    validate("project", &document);
    assert_eq!(document["schema"], "ninocut.project/v1");
    assert_eq!(document["timeline"]["tracks"].as_array().unwrap().len(), 4);

    let minimal = Project::new("Minimal", 320.0, 180.0).expect("project");
    let minimal_document: Value =
        serde_json::from_str(&minimal.to_json_pretty().expect("minimal JSON"))
            .expect("minimal value");
    validate("project", &minimal_document);
    assert!(minimal_document.get("timeline").is_none());

    let mut timeline_only = Project::new("Timeline Only", 320.0, 180.0).expect("project");
    timeline_only.timeline = Some(
        Timeline::new(FrameRate::new(24, 1).expect("rate"), time(4, 1))
            .expect("empty timeline"),
    );
    let timeline_document: Value =
        serde_json::from_str(&timeline_only.to_json_pretty().expect("timeline JSON"))
            .expect("timeline value");
    validate("project", &timeline_document);
    assert!(timeline_document["timeline"].get("in_point").is_none());
    assert!(timeline_document["timeline"].get("out_point").is_none());
    assert_eq!(timeline_document["timeline"]["tracks"].as_array().unwrap().len(), 0);
    assert_eq!(timeline_document["timeline"]["markers"].as_array().unwrap().len(), 0);

    let mut with_states = fixture_project();
    with_states
        .force_html_state(&node_id("html"), "title", InteractionState::Hover)
        .expect("force hover");
    let states_document: Value =
        serde_json::from_str(&with_states.to_json_pretty().expect("states JSON"))
            .expect("states value");
    validate("project", &states_document);
    assert_eq!(states_document["html_states"]["html"]["title"][0], "hover");
}

#[test]
fn checkpoint_documents_with_a_real_snapshot_validate() {
    let scene = fixture_scene();
    let snapshot = scene.snapshot().expect("snapshot");
    let schema_id = schema_for("checkpoint").expect("checkpoint schema").id;
    let document = json!({
        "schema": schema_id,
        "id": "checkpoint-1766000000",
        "label": "before edit",
        "created": 1_766_000_000u64,
        "snapshot": serde_json::to_value(&snapshot).expect("snapshot value"),
    });
    validate("checkpoint", &document);
    assert_eq!(
        document["snapshot"]["schema"],
        "ninocut.scene.snapshot/v1"
    );
    assert_eq!(document["snapshot"]["hash"].as_str().unwrap().len(), 64);
}


#[test]
fn evidence_manifests_validate() {
    use ninocut_core::Rect;
    use ninocut_verify::{
        EvidenceOptions, EvidencePack, FrameImage, IssueCode, Severity, TechnicalIssue,
    };

    let frame = FrameImage::filled(8, 8, [10, 20, 30, 255]).expect("frame");
    let issue = TechnicalIssue::new(IssueCode::OutOfBounds, Severity::Error, "outside")
        .with_bounds(Rect::new(0.0, 0.0, 8.0, 8.0));
    let pack = EvidencePack::build(&frame, &[issue], None, EvidenceOptions::default())
        .expect("evidence pack");
    let document = serde_json::to_value(pack.manifest()).expect("manifest value");
    validate("evidence", &document);
    assert_eq!(document["schema"], "ninocut.evidence/v1");
    assert_eq!(document["crops"].as_array().unwrap().len(), 1);
    assert_eq!(document["crops"][0]["severity"], "error");
}
#[test]
fn plugin_manifest_documents_validate() {
    let manifest = fixture_manifest();
    let document = serde_json::to_value(&manifest).expect("manifest value");
    validate("plugin-manifest", &document);
    assert_eq!(document["schema"], "ninocut.plugin/v2");
    assert_eq!(document["type"], "effect");
    assert_eq!(document["effect"]["params"][0]["type"], "float");

    let mut optional = fixture_manifest();
    optional.description = String::new();
    optional.author = String::new();
    optional.license = String::new();
    optional.effect.description = String::new();
    optional.effect.params.clear();
    let optional_document = serde_json::to_value(&optional).expect("optional manifest value");
    validate("plugin-manifest", &optional_document);
    assert!(optional_document["description"].is_string());
    assert!(optional_document["effect"]["params"].is_array());
}

#[test]
fn plugin_ncx_package_documents_validate() {
    let plugin = serde_json::to_value(fixture_manifest()).expect("plugin manifest value");
    let document = json!({
        "schema": "ninocut.plugin-package/v1",
        "version": "1.2.3",
        "effect_version": "1.2.3",
        "plugin": plugin,
        "effect_wasm": {
            "size": 8,
            "blake3": "a".repeat(64),
            "sha256": "b".repeat(64)
        }
    });
    validate("plugin-ncx", &document);
    let serialized: Value = serde_json::from_str(
        &serde_json::to_string(&document).expect("package wrapper JSON"),
    )
    .expect("package wrapper parses");
    validate("plugin-ncx", &serialized);
    assert_eq!(serialized["schema"], "ninocut.plugin-package/v1");

    let mut wrong_schema = document.clone();
    wrong_schema["schema"] = json!("ninocut.plugin-package/v2");
    assert!(validate_document("plugin-ncx", &wrong_schema).is_err());
    let mut prefixed_version = document.clone();
    prefixed_version["version"] = json!("v1.2.3");
    assert!(validate_document("plugin-ncx", &prefixed_version).is_err());
    let mut native_dll = document.clone();
    native_dll["native_dll"] = json!("evil.dll");
    assert!(validate_document("plugin-ncx", &native_dll).is_err());
    let mut wrong_wasm_digest = document.clone();
    wrong_wasm_digest["effect_wasm"]["blake3"] = json!("not-hex");
    assert!(validate_document("plugin-ncx", &wrong_wasm_digest).is_err());
    let mut wrong_plugin_type = document.clone();
    wrong_plugin_type["plugin"]["type"] = json!("renderer");
    assert!(validate_document("plugin-ncx", &wrong_plugin_type).is_err());
}

#[test]
fn plugin_marketplace_index_documents_validate() {
    let index = fixture_index();
    let document = serde_json::to_value(&index).expect("index value");
    validate("plugin-marketplace-index", &document);
    assert!(document["plugins"][0].get("official").is_none());
    assert!(document["plugins"][0].get("suite").is_none());

    let raw = serde_json::to_string(&index).expect("index JSON");
    let loaded = MarketplaceIndex::from_json(&raw).expect("loader accepts index");
    assert_eq!(loaded.plugins.len(), 2);
    assert_eq!(loaded.plugins[0].name, "blur");
    assert!(!loaded.plugins[0].official);
    assert!(!loaded.plugins[0].suite);

    let flagged = json!({
        "schema": "ninocut.marketplace-index/v1",
        "plugins": [{
            "name": "NinoCut-MainFX",
            "repository": "https://github.com/theMikudev/NinoCut-MainFX",
            "official": true,
            "suite": true
        }]
    });
    validate("plugin-marketplace-index", &flagged);
    let loaded = MarketplaceIndex::from_json(&flagged.to_string()).expect("flagged index");
    assert!(loaded.plugins[0].official);
    assert!(loaded.plugins[0].suite);
    let serialized: Value =
        serde_json::from_str(&loaded.to_json_pretty()).expect("serialized index");
    assert_eq!(serialized["plugins"][0]["official"], true);
    assert_eq!(serialized["plugins"][0]["suite"], true);
}

#[test]
fn plugin_suite_documents_validate() {
    let suite = fixture_suite();
    suite.validate().expect("valid suite");
    let document = serde_json::to_value(&suite).expect("suite value");
    validate("plugin-suite", &document);
    assert_eq!(document["schema"], "ninocut.plugin-suite/v1");
    assert_eq!(document["plugins"][0]["asset"], "brightness.wasm");
    assert_eq!(document["plugins"][0]["manifest"]["type"], "effect");
    assert!(document["plugins"][1].get("asset").is_none());
    let parsed = PluginSuite::from_json(&serde_json::to_string(&suite).expect("suite JSON"))
        .expect("loader accepts suite");
    assert_eq!(parsed.plugins.len(), 2);
    assert_eq!(parsed.plugins[0].manifest.id, "com.example.blur");
    assert_eq!(
        parsed.plugins[1].resolved_asset().expect("default asset"),
        "com.example.contrast.wasm"
    );
    let mut ncx_suite = document.clone();
    ncx_suite["plugins"][0]["asset"] = json!("glow.ncx");
    validate("plugin-suite", &ncx_suite);
    let mut minimal_ncx_suite = document.clone();
    minimal_ncx_suite["plugins"][0]["asset"] = json!("a.ncx");
    validate("plugin-suite", &minimal_ncx_suite);
    let mut traversal_ncx = document.clone();
    traversal_ncx["plugins"][0]["asset"] = json!("../escape.ncx");
    assert!(validate_document("plugin-suite", &traversal_ncx).is_err());
    let mut wrong_extension = document.clone();
    wrong_extension["plugins"][0]["asset"] = json!("glow.ncx.exe");
    assert!(validate_document("plugin-suite", &wrong_extension).is_err());
}

#[test]
fn plugin_v3_state_bytes_schema_validation() {
    let v3_manifest = |state: Option<Value>| {
        let mut effect = json!({
            "name": "Stateful Effect",
            "media": "image"
        });
        if let Some(state) = state {
            effect["state_bytes"] = state;
        }
        json!({
            "schema": "ninocut.plugin/v3",
            "id": "com.example.stateful",
            "name": "Stateful Effect",
            "type": "effect",
            "effect": effect
        })
    };
    validate("plugin-manifest-v3", &v3_manifest(None));
    validate("plugin-manifest-v3", &v3_manifest(Some(json!(0))));
    validate("plugin-manifest-v3", &v3_manifest(Some(json!(64))));
    validate("plugin-manifest-v3", &v3_manifest(Some(json!(1_048_576))));
    assert!(
        validate_document("plugin-manifest-v3", &v3_manifest(Some(json!(-1)))).is_err()
    );
    assert!(validate_document(
        "plugin-manifest-v3",
        &v3_manifest(Some(json!(1_048_577)))
    )
    .is_err());
    assert!(
        validate_document("plugin-manifest-v3", &v3_manifest(Some(json!("4")))).is_err()
    );
    let audio_state = json!({
        "schema": "ninocut.plugin/v3",
        "id": "com.example.audiostate",
        "name": "Audio State",
        "type": "effect",
        "effect": {
            "name": "Audio State",
            "media": "audio",
            "state_bytes": 16
        }
    });
    validate("plugin-manifest-v3", &audio_state);
    let suite = json!({
        "schema": "ninocut.plugin-suite/v1",
        "name": "State Suite",
        "plugins": [
            { "manifest": v3_manifest(Some(json!(16))) }
        ]
    });
    validate("plugin-suite", &suite);
    let mut suite_bad = suite.clone();
    suite_bad["plugins"][0]["manifest"]["effect"]["state_bytes"] = json!(1_048_577);
    assert!(validate_document("plugin-suite", &suite_bad).is_err());
    let v2_with_state = json!({
        "schema": "ninocut.plugin/v2",
        "id": "com.example.legacy",
        "name": "Legacy",
        "type": "effect",
        "effect": {
            "name": "Legacy",
            "state_bytes": 4
        }
    });
    assert!(validate_document("plugin-manifest", &v2_with_state).is_err());
}

#[test]
fn cli_envelopes_validate_for_success_and_failure() {
    let success = json!({
        "schema": CLI_SCHEMA,
        "ok": true,
        "command": "version",
        "version": VERSION,
        "data": { "product": "NinoCut", "cli": "ninocut" }
    });
    validate("cli-envelope", &success);

    let error = ErrorInfo::new(ErrorCode::NotFound, "checkpoint 'missing' does not exist");
    let failure = json!({
        "schema": CLI_SCHEMA,
        "ok": false,
        "command": "checkpoint.restore",
        "version": VERSION,
        "error": serde_json::to_value(&error).expect("error value")
    });
    validate("cli-envelope", &failure);

    let listed = json!({
        "schema": CLI_SCHEMA,
        "ok": true,
        "command": "checkpoint.list",
        "version": VERSION,
        "data": []
    });
    validate("cli-envelope", &listed);
}

#[test]
fn inspection_reports_validate_in_both_cli_modes() {
    let comparison = json!({
        "reference_phash": "fedcba9876543210",
        "candidate_phash": "0123456789abcdef",
        "phash_distance": 12,
        "ssim": 0.98,
        "windowed_ssim": 0.97,
        "difference": {
            "differing_pixels": 12,
            "max_delta": 20,
            "mean_delta": 0.5,
            "ratio": 0.01,
            "total_pixels": 230400
        }
    });
    let frame_report = json!({
        "schema": "ninocut.inspect/v1",
        "project": "C:/work/demo/project.json",
        "width": 640,
        "height": 360,
        "frame": 0,
        "metadata": frame_metadata(0),
        "warnings": [{
            "node": "video",
            "code": "timeline_audio_decode",
            "message": "audio clip could not be decoded"
        }],
        "reference": {
            "path": "C:/work/demo/reference.png",
            "comparison": comparison
        },
        "evidence": {
            "frame_index": 0,
            "directory": "C:/work/demo/evidence",
            "manifest": "C:/work/demo/evidence/evidence.json",
            "summary": {
                "issues": 2,
                "errors": 0,
                "warnings": 1,
                "infos": 1,
                "crops": 2,
                "skipped": 0,
                "max_crops": 64
            }
        }
    });
    validate("inspection-report", &frame_report);

    let timeline_report = json!({
        "schema": "ninocut.inspect/v1",
        "project": "C:/work/demo/project.json",
        "width": 640,
        "height": 360,
        "timeline": { "start": 0, "end": 2 },
        "frames": [frame_metadata(0), frame_metadata(1)],
        "warnings": [{
            "node": null,
            "code": "unsupported_effect",
            "message": "effect is not supported by the CPU backend"
        }],
        "evidence": {
            "directory": "C:/work/demo/evidence",
            "frames": [{
                "frame_index": 0,
                "directory": "C:/work/demo/evidence/frame-000000",
                "manifest": "C:/work/demo/evidence/frame-000000/evidence.json",
                "summary": {
                    "issues": 0,
                    "errors": 0,
                    "warnings": 0,
                    "infos": 0,
                    "crops": 0,
                    "skipped": 0,
                    "max_crops": 64
                }
            }]
        }
    });
    validate("inspection-report", &timeline_report);
}

#[test]
fn html_frame_export_payload_matches_schema() {
    let payload = json!({
        "schema": "ninocut.htmlframe/v1",
        "project": "C:/work/demo/project.json",
        "output": "C:/work/demo/frame.html",
        "frame": 12,
        "fps": "30/1",
        "time": { "numerator": 2, "denominator": 5 },
        "width": 640,
        "height": 360,
        "backend": "cpu",
        "nodes": 4,
        "overlays": 1,
        "bytes": 2048,
        "scene_hash": "a".repeat(64),
        "parity": {
            "exact": 1,
            "approximate": 1,
            "raster_fallback": 3,
            "unsupported": 0
        },
        "warnings": [{
            "node": "label",
            "code": "text_warning",
            "message": "text shaping produced warnings"
        }],
        "timeline": {
            "solo_rule": "muted tracks are always skipped",
            "tracks": [{
                "id": "v1",
                "name": "Video",
                "kind": "video",
                "muted": false,
                "locked": false,
                "solo": true,
                "gain": 0.5,
                "pan": 0.0,
                "included_by_mute_and_solo": true
            }],
            "active_video_clips": [],
            "active_audio_clips": []
        },
        "session": "demo-session"
    });
    validate("html-frame-export", &payload);
    assert_eq!(
        schema_for("html-frame-export").expect("html frame schema").id,
        "ninocut.htmlframe/v1"
    );
}

#[test]
fn negative_documents_are_rejected_for_every_schema() {
    let project: Value = serde_json::from_str(
        &fixture_project().to_json_pretty().expect("project JSON"),
    )
    .expect("project value");
    let scene: Value = serde_json::from_str(
        &fixture_scene().to_json().expect("scene JSON"),
    )
    .expect("scene value");
    let manifest = serde_json::to_value(fixture_manifest()).expect("manifest value");
    let index = serde_json::to_value(fixture_index()).expect("index value");
    let suite = serde_json::to_value(fixture_suite()).expect("suite value");
    let envelope = json!({
        "schema": CLI_SCHEMA,
        "ok": true,
        "command": "version",
        "version": VERSION
    });
    let frame_report = json!({
        "schema": "ninocut.inspect/v1",
        "project": "C:/work/demo/project.json",
        "width": 640,
        "height": 360,
        "frame": 0,
        "warnings": []
    });

    let mut wrong_index = index.clone();
    wrong_index["plugins"] = json!({});
    let mut wrong_index_flag = index.clone();
    wrong_index_flag["plugins"][0]["official"] = json!("yes");
    let mut wrong_index_suite_flag = index.clone();
    wrong_index_suite_flag["plugins"][0]["suite"] = json!(1);
    let mut suite_without_plugins = suite.clone();
    suite_without_plugins["plugins"] = json!([]);
    let mut suite_bad_asset = suite.clone();
    suite_bad_asset["plugins"][0]["asset"] = json!("../escape.wasm");
    let mut suite_bad_nested = suite.clone();
    suite_bad_nested["plugins"][0]["manifest"]["type"] = json!("renderer");

    let cases: &[(&str, &str, &Value)] = &[
        ("cli-envelope", "success envelope without data", &envelope),
        ("scene", "scene without width", &without_key(&scene, "width")),
        ("project", "project without scene", &without_key(&project, "scene")),
        (
            "checkpoint",
            "checkpoint without snapshot",
            &json!({
                "schema": schema_for("checkpoint").expect("schema").id,
                "id": "checkpoint-1",
                "label": "missing snapshot",
                "created": 1u64
            }),
        ),
        (
            "plugin-manifest",
            "manifest without name",
            &without_key(&manifest, "name"),
        ),
        (
            "plugin-marketplace-index",
            "index with object plugins",
            &wrong_index,
        ),
        (
            "plugin-marketplace-index",
            "index with non-boolean official flag",
            &wrong_index_flag,
        ),
        (
            "plugin-marketplace-index",
            "index with non-boolean suite flag",
            &wrong_index_suite_flag,
        ),
        (
            "plugin-suite",
            "suite without plugins",
            &suite_without_plugins,
        ),
        (
            "plugin-suite",
            "suite with path traversal asset",
            &suite_bad_asset,
        ),
        (
            "plugin-suite",
            "suite with non-effect nested manifest",
            &suite_bad_nested,
        ),
        (
            "inspection-report",
            "frame report without metadata",
            &frame_report,
        ),
        (
            "html-frame-export",
            "HTML frame export without parity counts",
            &json!({
                "schema": "ninocut.htmlframe/v1",
                "frame": 0,
                "fps": "30/1",
                "time": { "numerator": 0, "denominator": 1 },
                "width": 640,
                "height": 360,
                "backend": "cpu",
                "scene_hash": "a".repeat(64),
                "nodes": 1,
                "overlays": 0,
                "warnings": []
            }),
        ),
    ];

    for (schema, label, document) in cases {
        let error = validate_document(schema, document)
            .expect_err(&format!("{schema} should reject {label}"));
        assert!(
            matches!(error, SchemaError::InvalidDocument { .. }),
            "{schema} returned non-document error for {label}: {error}"
        );
    }
}

#[test]
fn m34_precomp_scene_fields_validate_and_reject_bad_shapes() {
    let scene = fixture_scene();
    let document: Value =
        serde_json::from_str(&scene.to_json().expect("scene JSON")).expect("scene value");
    validate("scene", &document);
    assert_eq!(document["nodes"]["precomp"]["kind"], "precomp");
    assert_eq!(document["nodes"]["precomp"]["precomp"], "badge");
    assert_eq!(
        document["nodes"]["precomp"]["time_remap"]["keyframes"][0]["value"],
        json!({"numerator": 0, "denominator": 1})
    );
    assert_eq!(document["precomps"]["badge"]["nodes"]["badge-rect"]["kind"], "rect");
    assert_eq!(
        document["precomps"]["badge"]["animations"]["badge-rect"][0]["id"],
        "badge-fade"
    );
    // Minimal scenes still omit precomps entirely.
    let minimal = Scene::default();
    let minimal_document: Value =
        serde_json::from_str(&minimal.to_json().expect("minimal JSON")).expect("minimal value");
    validate("scene", &minimal_document);
    assert!(minimal_document.get("precomps").is_none());

    // The embedded copies in project and checkpoint schemas accept the same scene.
    let checkpoint = json!({
        "schema": "ninocut.checkpoint/v1",
        "id": "precomp-checkpoint",
        "label": "precomp",
        "created": 1_766_000_000u64,
        "snapshot": serde_json::to_value(scene.snapshot().expect("snapshot")).expect("snapshot"),
    });
    validate("checkpoint", &checkpoint);

    let mut bad_extra = document.clone();
    bad_extra["precomps"]["badge"]["extra"] = json!(true);
    assert!(validate_document("scene", &bad_extra).is_err());

    let mut bad_missing_nodes = document.clone();
    bad_missing_nodes["precomps"]["badge"]
        .as_object_mut()
        .expect("definition")
        .remove("nodes");
    assert!(validate_document("scene", &bad_missing_nodes).is_err());

    let mut bad_empty_remap = document.clone();
    bad_empty_remap["nodes"]["precomp"]["time_remap"]["keyframes"] = json!([]);
    assert!(validate_document("scene", &bad_empty_remap).is_err());

    let mut bad_remap_key = document.clone();
    bad_remap_key["nodes"]["precomp"]["time_remap"]["keyframes"][0]["at"] =
        json!({"numerator": 0, "denominator": 0});
    assert!(validate_document("scene", &bad_remap_key).is_err());

    let mut out_of_order_remap = document.clone();
    let keyframes = out_of_order_remap["nodes"]["precomp"]["time_remap"]["keyframes"]
        .as_array_mut()
        .expect("keyframes");
    keyframes.swap(0, 1);
    validate("scene", &out_of_order_remap);

    let mut bad_instance_missing_source = document.clone();
    bad_instance_missing_source["nodes"]["precomp"]
        .as_object_mut()
        .expect("precomp node")
        .remove("precomp");
    assert!(validate_document("scene", &bad_instance_missing_source).is_err());

    let mut bad_instance_scale = document.clone();
    bad_instance_scale["nodes"]["precomp"]["time_scale"] =
        json!({"numerator": 1, "denominator": 0});
    assert!(validate_document("scene", &bad_instance_scale).is_err());

    let mut bad_precomp_id = document.clone();
    bad_precomp_id["nodes"]["precomp"]["precomp"] = json!("../escape");
    assert!(validate_document("scene", &bad_precomp_id).is_err());

    let mut bad_definition_background = document.clone();
    bad_definition_background["precomps"]["badge"]["background"] =
        json!({"r": 0, "g": 0, "b": 0});
    assert!(validate_document("scene", &bad_definition_background).is_err());

    // Time remap keyframe keys must be closed objects.
    let mut bad_remap_null = document.clone();
    bad_remap_null["nodes"]["precomp"]["time_remap"] = Value::Null;
    assert!(validate_document("scene", &bad_remap_null).is_err());

    // Project schema rejects precomps at the wrong location.
    let project = fixture_project();
    let mut project_document: Value =
        serde_json::from_str(&project.to_json_pretty().expect("project JSON"))
            .expect("project value");
    validate("project", &project_document);
    assert_eq!(
        project_document["scene"]["nodes"]["precomp"]["kind"],
        "precomp"
    );
    project_document["precomps"] = project_document["scene"]["precomps"].clone();
    assert!(validate_document("project", &project_document).is_err());
}

#[test]
fn agent_memory_schema_is_closed_and_bounded() {
    let valid = json!({
        "schema": "ninocut.agent/v1",
        "style": "clean editorial",
        "target": "YouTube 16:9",
        "resolution": { "width": 1920, "height": 1080 },
        "fps": { "numerator": 30000, "denominator": 1001 },
        "rules": ["Keep text readable", "Use brand colors"],
        "preferred_plugins": ["com.example.glow", "mainfx-brush_strokes:1.0"]
    });
    validate_document("agent-memory", &valid).expect("valid agent memory");
    validate_document("agent-memory", &json!({"schema": "ninocut.agent/v1"}))
        .expect("minimal agent memory");

    let mut unknown = valid.clone();
    unknown["bogus"] = json!(true);
    assert!(validate_document("agent-memory", &unknown).is_err());

    let mut wrong_schema = valid.clone();
    wrong_schema["schema"] = json!("ninocut.agent/v2");
    assert!(validate_document("agent-memory", &wrong_schema).is_err());

    let mut bad_resolution = valid.clone();
    bad_resolution["resolution"]["width"] = json!(0);
    assert!(validate_document("agent-memory", &bad_resolution).is_err());

    let mut bad_fps = valid.clone();
    bad_fps["fps"]["denominator"] = json!(0);
    assert!(validate_document("agent-memory", &bad_fps).is_err());

    let mut duplicate_rules = valid.clone();
    duplicate_rules["rules"] = json!(["same", "same"]);
    assert!(validate_document("agent-memory", &duplicate_rules).is_err());

    let mut bad_plugin = valid.clone();
    bad_plugin["preferred_plugins"] = json!(["bad plugin!"]);
    assert!(validate_document("agent-memory", &bad_plugin).is_err());

    let mut too_many_plugins = valid.clone();
    too_many_plugins["preferred_plugins"] =
        json!((0..33).map(|index| format!("plugin{index}")).collect::<Vec<_>>());
    assert!(validate_document("agent-memory", &too_many_plugins).is_err());
}

#[test]
fn workflow_and_checkpoint_schemas_validate_closed_v1_documents() {
    let workflow = json!({
        "schema": "ninocut.workflow/v1",
        "id": "demo-flow",
        "name": "Demo workflow",
        "description": "validate then render dry-run",
        "steps": [
            {
                "id": "validate",
                "command": ["project", "validate", "--stats"],
                "retry": {"max_attempts": 2},
                "capture_output": true
            },
            {
                "id": "render",
                "command": ["render", "start", "--dry-run"],
                "depends_on": ["validate"]
            }
        ]
    });
    validate_document("workflow", &workflow).expect("valid workflow schema document");
    let mut unknown = workflow.clone();
    unknown["bogus"] = json!(true);
    assert!(validate_document("workflow", &unknown).is_err());
    let mut bad_attempts = workflow.clone();
    bad_attempts["steps"][0]["retry"]["max_attempts"] = json!(6);
    assert!(validate_document("workflow", &bad_attempts).is_err());
    let mut bad_command = workflow.clone();
    bad_command["steps"][0]["command"] = json!([]);
    assert!(validate_document("workflow", &bad_command).is_err());

    let output = json!({
        "stdout_bytes": 42,
        "stderr_bytes": 0,
        "stdout_truncated": false,
        "stderr_truncated": false,
        "capture_requested": true,
        "envelope": {"schema": "ninocut.cli/v1", "ok": true, "command": "project.validate", "version": "0.0.0", "data": {}},
        "envelope_bytes": 42,
        "envelope_truncated": false,
        "max_envelope_bytes": 4096
    });
    let limits = json!({
        "max_workflow_bytes": 262144,
        "max_steps": 64,
        "max_args": 32,
        "max_arg_bytes": 1024,
        "max_command_bytes": 4096,
        "max_attempts": 5,
        "max_captured_output_bytes": 4096,
        "max_child_stdout_bytes": 1048576,
        "max_child_stderr_bytes": 65536,
        "max_checkpoint_bytes": 2097152,
        "max_error_message_bytes": 1024,
        "max_checkpoint_files": 128,
        "max_checkpoint_list_bytes": 16777216
    });
    let checkpoint = json!({
        "schema": "ninocut.workflow.checkpoint/v1",
        "run_id": "demo-flow-0123456789ab",
        "workflow_id": "demo-flow",
        "workflow_name": "Demo workflow",
        "workflow_schema": "ninocut.workflow/v1",
        "workflow_hash": "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef",
        "workflow_path": "workflow.json",
        "project": "demo/project.json",
        "status": "succeeded",
        "resume_count": 0,
        "steps": [
            {
                "id": "validate",
                "command": ["project", "validate"],
                "depends_on": [],
                "capture_output": true,
                "max_attempts": 1,
                "status": "succeeded",
                "attempts": 1,
                "exit_code": 0,
                "error": null,
                "attempt_errors": [],
                "output": output
            }
        ],
        "limits": limits
    });
    validate_document("workflow-checkpoint", &checkpoint)
        .expect("valid workflow checkpoint schema document");
    let mut bad_checkpoint = checkpoint.clone();
    bad_checkpoint["extra"] = json!(true);
    assert!(validate_document("workflow-checkpoint", &bad_checkpoint).is_err());
    let mut bad_status = checkpoint.clone();
    bad_status["status"] = json!("paused");
    assert!(validate_document("workflow-checkpoint", &bad_status).is_err());
}
