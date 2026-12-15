use ninocut_3d::{
    DirectionalLight, Image, ImageFormat, ImageSource, Lighting, Material, RenderOptions, Sampler,
    Scene3D, Texture, TextureRef, Vec3, ViewCamera, WrappingMode, plane, render_scene,
};
use ninocut_core::Color;

const SIZE: u32 = 64;

fn camera() -> ViewCamera {
    ViewCamera::perspective(
        Vec3::new(0.0, 0.0, 3.0),
        Vec3::ZERO,
        Vec3::new(0.0, 1.0, 0.0),
        1.0,
        0.1,
        100.0,
    )
    .expect("camera")
}

fn x_axis_lighting() -> Lighting {
    Lighting {
        ambient: Color::BLACK,
        use_scene_lights: false,
        key_light: Some(DirectionalLight::new(
            Vec3::new(-1.0, 0.0, 0.0),
            Color::WHITE,
            1.0,
        )),
        intensity_scale: 1.0,
    }
}

fn options() -> RenderOptions {
    RenderOptions::new(SIZE, SIZE)
        .with_background(Color::BLACK)
        .with_lighting(x_axis_lighting())
}

fn ambient_options() -> RenderOptions {
    RenderOptions::new(SIZE, SIZE)
        .with_background(Color::BLACK)
        .with_lighting(Lighting {
            ambient: Color::WHITE,
            use_scene_lights: false,
            key_light: None,
            intensity_scale: 1.0,
        })
}

fn constant_png(width: u32, height: u32, texel: [u8; 4]) -> Vec<u8> {
    let mut bytes = Vec::new();
    {
        let mut encoder = png::Encoder::new(&mut bytes, width, height);
        encoder.set_color(png::ColorType::Rgba);
        encoder.set_depth(png::BitDepth::Eight);
        let mut writer = encoder.write_header().expect("png header");
        let mut data = Vec::with_capacity((width * height * 4) as usize);
        for _ in 0..width * height {
            data.extend_from_slice(&texel);
        }
        writer.write_image_data(&data).expect("png data");
    }
    bytes
}

fn quad_scene() -> Scene3D {
    let mut scene = plane(2.0, 2.0, 1).expect("plane geometry");
    if let Some(material) = scene.materials.get_mut(0) {
        material.metallic_factor = 0.0;
        material.roughness_factor = 1.0;
    }
    scene
}

fn attach_image(scene: &mut Scene3D, format: ImageFormat, bytes: Vec<u8>) {
    scene.images = vec![Image {
        name: None,
        mime_type: None,
        format,
        bytes: Some(bytes),
        source: ImageSource::BufferView { buffer_view: 0 },
    }];
    scene.samplers = vec![Sampler {
        name: None,
        mag_filter: None,
        min_filter: None,
        wrap_s: WrappingMode::ClampToEdge,
        wrap_t: WrappingMode::ClampToEdge,
    }];
    scene.textures = vec![Texture {
        name: None,
        sampler: Some(0),
        source: Some(0),
    }];
}

fn attach_normal_map(scene: &mut Scene3D, format: ImageFormat, bytes: Vec<u8>) {
    attach_image(scene, format, bytes);
    scene.materials[0].normal_texture = Some(TextureRef {
        texture: 0,
        tex_coord: 0,
        scale: Some(1.0),
        strength: None,
    });
}

fn center(frame: &ninocut_render::Frame) -> [u8; 4] {
    frame.pixel(SIZE / 2, SIZE / 2).expect("center pixel")
}

#[test]
fn a_constant_normal_map_changes_lighting() {
    let plain = quad_scene();
    let plain_output = render_scene(&plain, &camera(), &options()).expect("plain render");
    assert_eq!(center(&plain_output.frame), [0, 0, 0, 255]);

    let mut mapped = quad_scene();
    // Tangent-space +X encoded as (255, 128, 255).
    attach_normal_map(&mut mapped, ImageFormat::Png, constant_png(1, 1, [255, 128, 255, 255]));
    let mapped_output = render_scene(&mapped, &camera(), &options()).expect("mapped render");
    let pixel = center(&mapped_output.frame);
    assert!(
        pixel[0] > 100,
        "the mapped normal should receive the +X light: {pixel:?}"
    );
    assert!(
        mapped_output.report.warnings.is_empty(),
        "{:?}",
        mapped_output.report.warnings
    );
}

#[test]
fn a_neutral_normal_map_stays_dark_under_a_side_light() {
    let mut flat = quad_scene();
    attach_normal_map(&mut flat, ImageFormat::Png, constant_png(1, 1, [128, 128, 255, 255]));
    let output = render_scene(&flat, &camera(), &options()).expect("flat map render");
    let pixel = center(&output.frame);
    // 128/255 decodes to a tiny +X tilt, so the surface is almost unlit.
    assert!(pixel[0] < 20, "neutral map should stay nearly dark: {pixel:?}");
}

#[test]
fn missing_normal_uvs_use_a_deterministic_fallback_basis() {
    let mut scene = quad_scene();
    scene.meshes[0].primitives[0].tex_coords.clear();
    // Fallback basis maps tangent-space +Y onto the geometric +X direction.
    attach_normal_map(&mut scene, ImageFormat::Png, constant_png(1, 1, [128, 255, 255, 255]));
    let output = render_scene(&scene, &camera(), &options()).expect("fallback render");
    let pixel = center(&output.frame);
    assert!(pixel[0] > 100, "fallback basis should light the quad: {pixel:?}");
    assert!(
        output
            .report
            .warnings
            .iter()
            .any(|warning| warning.code == "missing_normal_uv_set"),
        "{:?}",
        output.report.warnings
    );
}

#[test]
fn malformed_normal_maps_warn_instead_of_panicking() {
    for (format, bytes) in [
        (ImageFormat::Png, vec![0u8, 1, 2, 3, 4]),
        (ImageFormat::Jpeg, vec![0xff, 0xd8, 0xff, 0xd9]),
    ] {
        let mut scene = quad_scene();
        attach_normal_map(&mut scene, format, bytes);
        let output = render_scene(&scene, &camera(), &options()).expect("render still succeeds");
        assert_eq!(center(&output.frame), [0, 0, 0, 255]);
        assert!(
            output
                .report
                .warnings
                .iter()
                .any(|warning| warning.code == "texture_decode_failed"),
            "expected a typed texture warning, got {:?}",
            output.report.warnings
        );
    }
}

#[test]
fn metallic_roughness_and_emissive_maps_are_sampled() {
    let plain = quad_scene();
    let plain_output = render_scene(&plain, &camera(), &ambient_options()).expect("plain render");
    assert_eq!(center(&plain_output.frame), [255, 255, 255, 255]);

    let mut scene = quad_scene();
    // G is roughness and B is metallic; fully metallic kills diffuse light.
    // The factor multiplies the map, so keep it at 1 for this test.
    scene.materials[0].metallic_factor = 1.0;
    attach_image(&mut scene, ImageFormat::Png, constant_png(1, 1, [0, 255, 255, 255]));
    scene.materials[0].metallic_roughness_texture = Some(TextureRef {
        texture: 0,
        tex_coord: 0,
        scale: None,
        strength: None,
    });
    let output = render_scene(&scene, &camera(), &ambient_options()).expect("mr render");
    assert_eq!(center(&output.frame), [0, 0, 0, 255]);

    let mut occluded = quad_scene();
    attach_image(&mut occluded, ImageFormat::Png, constant_png(1, 1, [0, 0, 0, 255]));
    occluded.materials[0].occlusion_texture = Some(TextureRef {
        texture: 0,
        tex_coord: 0,
        scale: None,
        strength: Some(1.0),
    });
    let occluded_output = render_scene(&occluded, &camera(), &ambient_options())
        .expect("occlusion render");
    assert_eq!(center(&occluded_output.frame), [0, 0, 0, 255]);

    let mut emissive = quad_scene();
    attach_image(
        &mut emissive,
        ImageFormat::Png,
        constant_png(1, 1, [255, 0, 0, 255]),
    );
    emissive.materials[0].emissive_factor = Vec3::new(1.0, 1.0, 1.0);
    emissive.materials[0].emissive_texture = Some(TextureRef {
        texture: 0,
        tex_coord: 0,
        scale: None,
        strength: None,
    });
    let emissive_output = render_scene(&emissive, &camera(), &options()).expect("emissive render");
    let pixel = center(&emissive_output.frame);
    assert!(pixel[0] > 200, "emissive texture should be red: {pixel:?}");
    assert!(pixel[1] < 40 && pixel[2] < 40);
}

#[test]
fn default_material_has_no_textures() {
    let material = Material::default();
    assert!(material.normal_texture.is_none());
    assert!(material.metallic_roughness_texture.is_none());
}