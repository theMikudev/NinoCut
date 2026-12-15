use ninocut_3d::{GeometryErrorCode, Vec3, cube, plane, uv_sphere};

fn primitive(scene: &ninocut_3d::Scene3D) -> &ninocut_3d::Primitive {
    &scene.meshes[0].primitives[0]
}

fn cross(a: Vec3, b: Vec3) -> Vec3 {
    Vec3::new(
        a.y * b.z - a.z * b.y,
        a.z * b.x - a.x * b.z,
        a.x * b.y - a.y * b.x,
    )
}

fn assert_outward_winding(primitive: &ninocut_3d::Primitive) {
    for triangle in primitive.indices.chunks_exact(3) {
        let a = primitive.positions[triangle[0] as usize];
        let b = primitive.positions[triangle[1] as usize];
        let c = primitive.positions[triangle[2] as usize];
        let face = cross(
            Vec3::new(b.x - a.x, b.y - a.y, b.z - a.z),
            Vec3::new(c.x - a.x, c.y - a.y, c.z - a.z),
        );
        let normals = [
            primitive.normals[triangle[0] as usize],
            primitive.normals[triangle[1] as usize],
            primitive.normals[triangle[2] as usize],
        ];
        let sum = Vec3::new(
            normals[0].x + normals[1].x + normals[2].x,
            normals[0].y + normals[1].y + normals[2].y,
            normals[0].z + normals[1].z + normals[2].z,
        );
        let dot = face.x * sum.x + face.y * sum.y + face.z * sum.z;
        assert!(dot > 0.0, "triangle {triangle:?} winds inward");
    }
}

#[test]
fn cube_has_six_flat_faces_and_expected_bounds() {
    let scene = cube(Vec3::new(2.0, 4.0, 6.0)).expect("cube");
    let primitive = primitive(&scene);
    assert_eq!(primitive.vertex_count(), 24);
    assert_eq!(primitive.indices.len(), 36);
    assert_eq!(primitive.tex_coords.len(), 1);
    assert_eq!(primitive.tex_coords[0].len(), 24);
    assert_eq!(
        primitive.bounds,
        ninocut_3d::Aabb {
            min: Vec3::new(-1.0, -2.0, -3.0),
            max: Vec3::new(1.0, 2.0, 3.0),
        }
    );

    let mut normals: Vec<[i32; 3]> = primitive
        .normals
        .iter()
        .map(|normal| {
            assert!((normal.x.abs() + normal.y.abs() + normal.z.abs() - 1.0).abs() < 1.0e-6);
            [
                normal.x.round() as i32,
                normal.y.round() as i32,
                normal.z.round() as i32,
            ]
        })
        .collect();
    normals.sort_unstable();
    normals.dedup();
    assert_eq!(normals.len(), 6, "one normal per cube face");
    assert_outward_winding(primitive);
}

#[test]
fn plane_grid_counts_and_winding_are_stable() {
    let scene = plane(2.0, 1.0, 2).expect("plane");
    let primitive = primitive(&scene);
    assert_eq!(primitive.vertex_count(), 9);
    assert_eq!(primitive.indices.len(), 24);
    assert_eq!(
        primitive.bounds,
        ninocut_3d::Aabb {
            min: Vec3::new(-1.0, -0.5, 0.0),
            max: Vec3::new(1.0, 0.5, 0.0),
        }
    );
    assert!(primitive
        .normals
        .iter()
        .all(|normal| *normal == Vec3::new(0.0, 0.0, 1.0)));
    assert_eq!(primitive.tex_coords[0][0].to_array(), [0.0, 0.0]);
    assert_eq!(primitive.tex_coords[0][8].to_array(), [1.0, 1.0]);
    assert_outward_winding(primitive);
}

#[test]
fn uv_sphere_counts_bounds_and_vertex_normals() {
    let scene = uv_sphere(1.0, 8, 6).expect("sphere");
    let primitive = primitive(&scene);
    assert_eq!(primitive.vertex_count(), 8 * 5 + 2);
    assert_eq!(primitive.indices.len(), 6 * 8 * 5);
    assert_eq!(primitive.indices.len() / 3, 2 * 8 * 5);

    let bounds = primitive.bounds;
    assert!((bounds.min.y + 1.0).abs() < 1.0e-6);
    assert!((bounds.max.y - 1.0).abs() < 1.0e-6);
    for axis in [bounds.min.x, bounds.min.z, bounds.max.x, bounds.max.z] {
        assert!(axis >= -1.0 - 1.0e-6 && axis <= 1.0 + 1.0e-6);
    }
    for normal in &primitive.normals {
        let length = (normal.x * normal.x + normal.y * normal.y + normal.z * normal.z).sqrt();
        assert!((length - 1.0).abs() < 1.0e-5);
    }
    assert_outward_winding(primitive);
}

#[test]
fn builders_are_byte_for_byte_deterministic() {
    let first = uv_sphere(0.5, 12, 7).expect("first");
    let second = uv_sphere(0.5, 12, 7).expect("second");
    assert_eq!(
        primitive(&first).positions,
        primitive(&second).positions
    );
    assert_eq!(primitive(&first).normals, primitive(&second).normals);
    assert_eq!(primitive(&first).indices, primitive(&second).indices);
    assert_eq!(
        primitive(&first).tex_coords,
        primitive(&second).tex_coords
    );

    let first_cube = cube(Vec3::ONE).expect("cube");
    let second_cube = cube(Vec3::ONE).expect("cube");
    assert_eq!(
        primitive(&first_cube).positions,
        primitive(&second_cube).positions
    );
    assert_eq!(
        primitive(&first_cube).indices,
        primitive(&second_cube).indices
    );
}

#[test]
fn invalid_parameters_are_typed_errors() {
    assert_eq!(
        cube(Vec3::new(0.0, 1.0, 1.0))
            .expect_err("zero extent")
            .code(),
        GeometryErrorCode::InvalidSize
    );
    assert_eq!(
        plane(1.0, 1.0, 0).expect_err("zero subdivisions").code(),
        GeometryErrorCode::InvalidSubdivision
    );
    assert_eq!(
        uv_sphere(1.0, 2, 4).expect_err("too few segments").code(),
        GeometryErrorCode::InvalidSubdivision
    );
    assert_eq!(
        uv_sphere(1.0, 8, 1).expect_err("too few rings").code(),
        GeometryErrorCode::InvalidSubdivision
    );
    assert_eq!(
        uv_sphere(f32::NAN, 8, 4).expect_err("non-finite radius").code(),
        GeometryErrorCode::InvalidSize
    );
}