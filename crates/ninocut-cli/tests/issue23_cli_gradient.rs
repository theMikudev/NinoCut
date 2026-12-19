//! Issue #23 regression coverage: native gradients render stop alpha as
//! transparency and stay continuous across the center in CLI PNG output.

mod common;

use common::TestSession;

fn ok(session: &TestSession, args: &[&str]) -> serde_json::Value {
    let output = session
        .command()
        .args(args)
        .arg("--session-id")
        .arg(&session.id)
        .arg("--json")
        .output()
        .expect("run ninocut");
    let value: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap_or_else(|error| {
        panic!(
            "invalid JSON stdout: {error}\nargs: {args:?}\nstdout: {}\nstderr: {}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        )
    });
    assert!(
        output.status.success(),
        "command failed: {args:?}\nstdout: {}\nstderr: {}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(value["ok"], true, "unexpected failure envelope: {value}");
    value["data"].clone()
}

fn create_project(session: &TestSession, width: u32, height: u32, background: &str) -> String {
    let created = ok(session, &["project", "create", "Gradient"]);
    let project = created["project"].as_str().expect("project path").to_string();
    let width = width.to_string();
    let height = height.to_string();
    ok(
        session,
        &[
            "project",
            "update",
            "--project",
            &project,
            "--width",
            &width,
            "--height",
            &height,
            "--background",
            background,
        ],
    );
    project
}

fn render_png(session: &TestSession, project: &str, name: &str) -> ninocut_render::Frame {
    let png = session.root.join(name);
    let png_text = png.to_string_lossy().into_owned();
    let rendered = ok(
        session,
        &[
            "render",
            "start",
            project,
            "--output",
            &png_text,
            "--frame",
            "0",
            "--backend",
            "cpu",
        ],
    );
    assert_eq!(rendered["format"], "png");
    assert!(
        rendered["warnings"].as_array().is_some_and(|warnings| warnings.is_empty()),
        "unexpected render warnings: {rendered}"
    );
    ninocut_render::Frame::load_png(&png).expect("decode rendered PNG")
}

fn assert_blue(pixel: [u8; 4], label: &str) {
    for (channel, expected) in [46u8, 107, 255].into_iter().enumerate() {
        assert!(
            pixel[channel].abs_diff(expected) <= 2,
            "{label} changed straight gradient RGB: {pixel:?}"
        );
    }
}

#[test]
fn native_gradient_stop_alpha_renders_in_cli_png() {
    let session = TestSession::new("issue23-cli-alpha");
    let project = create_project(&session, 160, 160, "#00000000");
    ok(
        &session,
        &[
            "node",
            "create",
            "--project",
            &project,
            "--kind",
            "ellipse",
            "--id",
            "radial_blob",
            "--size",
            "64,64",
            "--position",
            "8,8",
            "--fill",
            "#2e6bff",
        ],
    );
    let radial = ok(
        &session,
        &[
            "node",
            "update",
            "radial_blob",
            "--project",
            &project,
            "--fill-gradient-kind",
            "radial",
            "--fill-gradient-shape",
            "ellipse",
            "--fill-gradient-center",
            "32,32",
            "--fill-gradient-stop",
            "#2e6bff@0",
            "--fill-gradient-stop",
            "#2e6bff00@1",
        ],
    );
    let radial_stops = &radial["node"]["material"]["fill_gradient"]["stops"];
    assert_eq!(radial_stops[0]["color"]["a"], 1.0);
    assert_eq!(radial_stops[1]["color"]["a"], 0.0);

    ok(
        &session,
        &[
            "node",
            "create",
            "--project",
            &project,
            "--kind",
            "rect",
            "--id",
            "linear_bar",
            "--size",
            "64,64",
            "--position",
            "88,8",
            "--fill",
            "#2e6bff",
        ],
    );
    ok(
        &session,
        &[
            "node",
            "update",
            "linear_bar",
            "--project",
            &project,
            "--fill-gradient-kind",
            "linear",
            "--fill-gradient-angle",
            "90",
            "--fill-gradient-stop",
            "#2e6bff@0",
            "--fill-gradient-stop",
            "#2e6bff00@1",
        ],
    );

    ok(
        &session,
        &[
            "node",
            "create",
            "--project",
            &project,
            "--kind",
            "rect",
            "--id",
            "radial_box",
            "--size",
            "64,64",
            "--position",
            "8,88",
            "--fill",
            "#2e6bff",
        ],
    );
    ok(
        &session,
        &[
            "node",
            "update",
            "radial_box",
            "--project",
            &project,
            "--fill-gradient-kind",
            "radial",
            "--fill-gradient-shape",
            "circle",
            "--fill-gradient-center",
            "32,32",
            "--fill-gradient-stop",
            "#2e6bff@0",
            "--fill-gradient-stop",
            "#2e6bff00@1",
        ],
    );

    let frame = render_png(&session, &project, "alpha.png");
    assert_eq!(frame.width(), 160);
    assert_eq!(frame.height(), 160);
    assert_eq!(frame.pixel(0, 0).unwrap()[3], 0);

    // Radial ellipse: opaque interior fading along the visible ellipse edge,
    // fully transparent outside.
    let radial_center = frame.pixel(40, 40).unwrap();
    assert!(radial_center[3] >= 245, "radial center alpha {radial_center:?}");
    assert_blue(radial_center, "radial center");
    let radial_edge = frame.pixel(8, 40).unwrap();
    assert!(
        (65..=90).contains(&radial_edge[3]),
        "radial edge alpha should match farthest-corner fade: {radial_edge:?}"
    );
    assert_blue(radial_edge, "radial edge");
    assert_eq!(frame.pixel(6, 40).unwrap()[3], 0);
    assert_eq!(frame.pixel(40, 6).unwrap()[3], 0);
    let mut previous_alpha = 0i32;
    for y in 8..40 {
        let pixel = frame.pixel(40, y).unwrap();
        assert!(
            i32::from(pixel[3]) + 2 >= previous_alpha,
            "radial alpha decreased inward at y={y}: {pixel:?}"
        );
        previous_alpha = i32::from(pixel[3]);
    }

    // Linear 90deg fade left to right.
    let linear_center = frame.pixel(120, 40).unwrap();
    assert!(
        (120..=135).contains(&linear_center[3]),
        "linear center alpha {linear_center:?}"
    );
    assert_blue(linear_center, "linear center");
    assert_blue(frame.pixel(89, 40).unwrap(), "linear inner");
    let linear_outer = frame.pixel(151, 40).unwrap();
    assert!(linear_outer[3] <= 10, "linear outer alpha {linear_outer:?}");
    assert_blue(linear_outer, "linear outer");

    // Radial on a rect: bounding-box corners reach the transparent outer stop.
    let radial_box_center = frame.pixel(40, 120).unwrap();
    assert!(radial_box_center[3] >= 245);
    for (x, y) in [(8, 88), (71, 88), (8, 151), (71, 151)] {
        let corner = frame.pixel(x, y).unwrap();
        assert!(
            corner[3] <= 10,
            "radial box corner alpha should approach 0 at ({x},{y}): {corner:?}"
        );
    }
}

#[test]
fn native_opaque_gradients_stay_continuous_in_cli_png() {
    let session = TestSession::new("issue23-cli-seam");
    let project = create_project(&session, 128, 96, "#000000");
    ok(
        &session,
        &[
            "node",
            "create",
            "--project",
            &project,
            "--kind",
            "rect",
            "--id",
            "linear_bar",
            "--size",
            "48,64",
            "--position",
            "8,16",
            "--fill",
            "#2e6bff",
        ],
    );
    ok(
        &session,
        &[
            "node",
            "update",
            "linear_bar",
            "--project",
            &project,
            "--fill-gradient-kind",
            "linear",
            "--fill-gradient-angle",
            "90",
            "--fill-gradient-stop",
            "#2e6bff@0",
            "--fill-gradient-stop",
            "#000000@1",
        ],
    );
    ok(
        &session,
        &[
            "node",
            "create",
            "--project",
            &project,
            "--kind",
            "ellipse",
            "--id",
            "radial_blob",
            "--size",
            "48,48",
            "--position",
            "72,16",
            "--fill",
            "#2e6bff",
        ],
    );
    ok(
        &session,
        &[
            "node",
            "update",
            "radial_blob",
            "--project",
            &project,
            "--fill-gradient-kind",
            "radial",
            "--fill-gradient-shape",
            "ellipse",
            "--fill-gradient-center",
            "24,24",
            "--fill-gradient-stop",
            "#2e6bff@0",
            "--fill-gradient-stop",
            "#000000@1",
        ],
    );

    let frame = render_png(&session, &project, "opaque.png");

    // Linear gradient: continuous smooth transition across the center with
    // gradient on both sides.
    let row: Vec<[u8; 4]> = (10..54).map(|x| frame.pixel(x, 48).unwrap()).collect();
    for x in 16..46 {
        let a = frame.pixel(x, 48).unwrap();
        let b = frame.pixel(x + 1, 48).unwrap();
        assert!(
            a[2].abs_diff(b[2]) <= 6,
            "linear center seam jump at x={x}: {a:?} {b:?}"
        );
    }
    let left_center = frame.pixel(31, 48).unwrap();
    let right_center = frame.pixel(32, 48).unwrap();
    assert!(
        left_center[2].abs_diff(right_center[2]) <= 3,
        "linear center pair should be smooth: {left_center:?} {right_center:?}"
    );
    assert!(
        left_center[2] > frame.pixel(52, 48).unwrap()[2] + 40,
        "linear gradient direction wrong"
    );
    assert!(
        (175..=200).contains(&left_center[2]),
        "linear midpoint {left_center:?}"
    );
    let left_range = row[1..17].iter().map(|p| p[2]).max().unwrap()
        - row[1..17].iter().map(|p| p[2]).min().unwrap();
    let right_range = row[18..34].iter().map(|p| p[2]).max().unwrap()
        - row[18..34].iter().map(|p| p[2]).min().unwrap();
    assert!(
        left_range > 15 && right_range > 15,
        "linear half-flat: left {left_range}, right {right_range}"
    );

    // Radial gradient: symmetric across the center and continuous.
    let radial_row: Vec<[u8; 4]> = (72..120).map(|x| frame.pixel(x, 40).unwrap()).collect();
    for x in 72..120 {
        let pixel = frame.pixel(x, 40).unwrap();
        let mirror = frame.pixel(191 - x, 40).unwrap();
        assert!(
            pixel[2].abs_diff(mirror[2]) <= 2,
            "radial x symmetry at {x}: {pixel:?} vs {mirror:?}"
        );
    }
    for pair in radial_row.windows(2) {
        assert!(
            pair[0][2].abs_diff(pair[1][2]) <= 10,
            "radial center seam jump: {pair:?}"
        );
    }
    let radial_center_left = frame.pixel(95, 40).unwrap();
    let radial_center_right = frame.pixel(96, 40).unwrap();
    assert!(
        radial_center_left[2].abs_diff(radial_center_right[2]) <= 3,
        "radial center seam: {radial_center_left:?} {radial_center_right:?}"
    );
    assert!(
        radial_center_left[2] >= 235 && radial_center_right[2] >= 235,
        "radial center not bright: {radial_center_left:?} {radial_center_right:?}"
    );
    let radial_outer = frame.pixel(73, 40).unwrap();
    assert!(
        radial_outer[2] + 30 < radial_center_left[2],
        "radial gradient flat: outer {radial_outer:?} center {radial_center_left:?}"
    );
}
