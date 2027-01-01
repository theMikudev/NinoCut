//! End-to-end still editing in isolated, live sessions.
mod common;

use common::TestSession;
use ninocut_core::Color;
use ninocut_render::Frame;
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::fs;

fn run(session: &TestSession, args: &[&str]) -> Value {
    let output = session.run_session(&[args, &["--json"]].concat());
    let envelope = common::json(&output);
    assert_eq!(
        output.status.success(),
        envelope["ok"] == true,
        "{envelope}"
    );
    envelope
}

#[test]
fn image_commands_are_discoverable_and_session_scoped() {
    let session = TestSession::new("image-capabilities");
    for (command, flag) in [("image.create", "input"), ("image.export", "crop")] {
        let response = run(&session, &["capabilities", command]);
        let entry = &common::ok(&response)[0];
        assert_eq!(entry["command"], command);
        assert_eq!(entry["implemented"], true);
        assert_eq!(entry["requires_session"], true);
        assert!(
            entry["flags"]
                .as_array()
                .unwrap()
                .iter()
                .any(|f| f["long"] == flag)
        );
    }
}

#[test]
fn edited_layers_export_deterministically_without_changing_project_or_original() {
    let session = TestSession::new("image-layers");
    let source = session.folder.join("photo.png");
    let red = Frame::filled(16, 8, Color::from_srgba8(255, 0, 0, 255)).unwrap();
    red.save_png(&source).unwrap();
    let original = fs::read(&source).unwrap();
    let created = run(
        &session,
        &[
            "image",
            "create",
            "Cover",
            "--input",
            source.to_str().unwrap(),
        ],
    );
    let data = common::ok(&created);
    assert_eq!(created["command"], "image.create");
    assert_eq!(data["source"]["node"], "base");
    assert_eq!(data["width"], 16);
    assert_eq!(data["height"], 8);
    assert_eq!(
        fs::read(session.folder.join("Cover/assets/source.png")).unwrap(),
        original
    );
    let project = data["project"].as_str().unwrap();
    common::ok(&run(
        &session,
        &[
            "node",
            "effect",
            "add",
            "base",
            "--type",
            "color_adjust",
            "--brightness",
            "0",
        ],
    ));
    common::ok(&run(
        &session,
        &[
            "node", "create", "--kind", "rect", "--id", "badge", "--size", "8,8", "--fill",
            "#00ff00",
        ],
    ));
    let before = fs::read(project).unwrap();
    let mut outputs = Vec::new();
    for file in ["out/first.png", "out/second.png"] {
        let path = session.folder.join(file);
        let result = run(
            &session,
            &[
                "image",
                "export",
                "--crop",
                "2,1,12,6",
                "--flip",
                "horizontal",
                "--rotate",
                "90",
                "--output",
                path.to_str().unwrap(),
            ],
        );
        let data = common::ok(&result);
        assert_eq!(result["command"], "image.export");
        assert_eq!(data["width"], 6);
        assert_eq!(data["height"], 12);
        assert_eq!(data["frame"], 0);
        let bytes = fs::read(path).unwrap();
        assert_eq!(data["sha256"], format!("{:x}", Sha256::digest(&bytes)));
        let image = Frame::from_png_bytes(&bytes).unwrap();
        assert_eq!(image.pixel(3, 2), Some([0, 0, 0, 255]));
        assert_eq!(image.pixel(3, 9), Some([0, 255, 0, 255]));
        outputs.push(bytes);
    }
    assert_eq!(outputs[0], outputs[1]);
    assert_eq!(fs::read(project).unwrap(), before);
    assert_eq!(fs::read(source).unwrap(), original);
}

#[test]
fn blank_canvas_preserves_alpha_and_protects_files() {
    let session = TestSession::new("image-blank");
    let bad = session.folder.join("bad.png");
    fs::write(&bad, b"not a PNG").unwrap();
    let failed = run(
        &session,
        &["image", "create", "Card", "--input", bad.to_str().unwrap()],
    );
    assert_eq!(failed["ok"], false);
    assert!(!session.folder.join("Card").exists());
    let created = run(
        &session,
        &["image", "create", "Card", "--width", "20", "--height", "10"],
    );
    assert!(common::ok(&created)["source"].is_null());
    let webp = session.folder.join("small.webp");
    let jpg = session.folder.join("opaque.jpg");
    let webp_path = webp.to_str().unwrap();
    let jpg_path = jpg.to_str().unwrap();
    let failed = run(
        &session,
        &[
            "image",
            "export",
            "--output",
            webp_path,
            "--crop",
            "1,1,20,10",
        ],
    );
    assert_eq!(failed["error"]["code"], "invalid_argument");
    assert!(!webp.exists());
    common::ok(&run(
        &session,
        &["image", "export", "--output", webp_path, "--width", "10"],
    ));
    let bytes = fs::read(&webp).unwrap();
    let image = ninocut_codec::decode_webp(&bytes).unwrap();
    assert_eq!((image.width(), image.height()), (10, 5));
    assert!(image.rgba().chunks_exact(4).all(|p| p[3] == 0));
    let failed = run(&session, &["image", "export", "--output", webp_path]);
    assert_eq!(failed["error"]["code"], "invalid_state");
    assert_eq!(fs::read(&webp).unwrap(), bytes);
    let failed = run(&session, &["image", "export", "--output", jpg_path]);
    assert_eq!(failed["error"]["code"], "invalid_argument");
    assert!(!jpg.exists());
    common::ok(&run(
        &session,
        &["project", "update", "--background", "#fff"],
    ));
    common::ok(&run(&session, &["image", "export", "--output", jpg_path]));
    let image = ninocut_codec::decode_jpeg(&fs::read(jpg).unwrap()).unwrap();
    assert_eq!((image.width(), image.height()), (20, 10));
}
