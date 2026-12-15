use ninocut_3d::{
    Light, LightKind, Lighting, LocalTransform, Node, RenderOptions, Scene3D, Trs, Vec3,
    ViewCamera, plane, render_scene,
};
use ninocut_core::Color as CoreColor;
use ninocut_core::Color;

const SIZE: u32 = 64;

fn camera() -> ViewCamera {
    ViewCamera::perspective(
        Vec3::new(0.0, 0.0, 4.0),
        Vec3::ZERO,
        Vec3::new(0.0, 1.0, 0.0),
        1.0,
        0.1,
        100.0,
    )
    .expect("camera")
}

fn scene_lighting() -> Lighting {
    Lighting {
        ambient: Color::BLACK,
        use_scene_lights: true,
        key_light: None,
        intensity_scale: 1.0,
    }
}

fn options() -> RenderOptions {
    RenderOptions::new(SIZE, SIZE)
        .with_background(Color::BLACK)
        .with_lighting(scene_lighting())
}

fn empty_node(translation: Vec3) -> Node {
    Node {
        name: None,
        parent: None,
        children: Vec::new(),
        local_transform: LocalTransform::Trs(Trs {
            translation,
            ..Trs::identity()
        }),
        mesh: None,
        skin: None,
        camera: None,
        light: None,
        weights: None,
    }
}

fn scene_with_light(light: Light, translation: Vec3) -> Scene3D {
    let mut scene = plane(2.0, 2.0, 1).expect("plane geometry");
    if let Some(material) = scene.materials.get_mut(0) {
        material.metallic_factor = 0.0;
        material.roughness_factor = 1.0;
    }
    scene.lights = vec![light];
    let mut node = empty_node(translation);
    node.light = Some(0);
    let index = scene.nodes.len();
    scene.nodes.push(node);
    scene.scenes[0].nodes.push(index);
    scene
}

fn linear_red(pixel: [u8; 4]) -> f32 {
    CoreColor::from_srgba8(pixel[0], pixel[1], pixel[2], pixel[3]).r
}

fn point_light(distance: f32) -> (Light, Vec3) {
    (
        Light {
            name: None,
            color: Vec3::new(1.0, 1.0, 1.0),
            intensity: 1.0,
            range: None,
            kind: LightKind::Point,
        },
        Vec3::new(0.0, 0.0, distance),
    )
}

fn center_red(scene: &Scene3D) -> f32 {
    let output = render_scene(scene, &camera(), &options()).expect("render");
    let pixel = output.frame.pixel(SIZE / 2, SIZE / 2).expect("center");
    linear_red(pixel)
}

#[test]
fn point_lights_fall_off_with_inverse_square_distance() {
    let (near_light, near_position) = point_light(1.0);
    let (far_light, far_position) = point_light(2.0);
    let near = scene_with_light(near_light, near_position);
    let far = scene_with_light(far_light, far_position);

    let near_value = center_red(&near);
    let far_value = center_red(&far);
    assert!(
        (near_value - 1.0).abs() < 0.02,
        "near point light should be full strength, got {near_value}"
    );
    assert!(
        (far_value - 0.25).abs() < 0.02,
        "far point light should be a quarter, got {far_value}"
    );
    assert!((near_value / far_value - 4.0).abs() < 0.1);

    let output = render_scene(&near, &camera(), &options()).expect("report render");
    assert_eq!(output.report.point_lights, 1);
    assert_eq!(output.report.directional_lights, 0);
}

#[test]
fn spot_lights_cut_off_outside_the_outer_cone() {
    let light = Light {
        name: None,
        color: Vec3::new(1.0, 1.0, 1.0),
        // Compensate the 1/d² falloff at the two-unit light distance.
        intensity: 4.0,
        range: None,
        kind: LightKind::Spot {
            inner_cone_angle: 5.0f32.to_radians(),
            outer_cone_angle: 10.0f32.to_radians(),
        },
    };
    let scene = scene_with_light(light, Vec3::new(0.0, 0.0, 2.0));
    let output = render_scene(&scene, &camera(), &options()).expect("spot render");
    let camera = camera();

    let center = camera
        .project_to_screen(SIZE, SIZE, Vec3::ZERO)
        .expect("center point");
    let inside = output
        .frame
        .pixel(center.x as u32, center.y as u32)
        .expect("inside pixel");
    assert!(inside[0] > 200, "spot center should be lit: {inside:?}");

    let outside_point = camera
        .project_to_screen(SIZE, SIZE, Vec3::new(0.7, 0.0, 0.0))
        .expect("outside point");
    let outside = output
        .frame
        .pixel(outside_point.x as u32, outside_point.y as u32)
        .expect("outside pixel");
    assert!(outside[0] < 20, "outside the cone should be dark: {outside:?}");
    assert_eq!(output.report.spot_lights, 1);
}

#[test]
fn the_light_budget_is_deterministic_and_reported() {
    let mut scene = plane(2.0, 2.0, 1).expect("plane geometry");
    scene.lights = (0..9)
        .map(|_| Light {
            name: None,
            color: Vec3::new(1.0, 1.0, 1.0),
            intensity: 1.0,
            range: None,
            kind: LightKind::Point,
        })
        .collect();
    for index in 0..9 {
        let mut node = empty_node(Vec3::new(0.2 * index as f32, 0.0, 1.0));
        node.light = Some(index);
        let node_index = scene.nodes.len();
        scene.nodes.push(node);
        scene.scenes[0].nodes.push(node_index);
    }
    let output = render_scene(&scene, &camera(), &options()).expect("budget render");
    assert_eq!(output.report.point_lights, ninocut_3d::MAX_SCENE_LIGHTS);
    assert_eq!(output.report.ignored_lights, 1);
    assert!(output.report.directional_lights == 0 && output.report.spot_lights == 0);
    assert!(
        output
            .report
            .warnings
            .iter()
            .any(|warning| warning.code == "light_budget_exceeded"),
        "{:?}",
        output.report.warnings
    );
}