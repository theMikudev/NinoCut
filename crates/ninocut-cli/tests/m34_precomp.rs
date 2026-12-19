//! M34 precomposition CLI JSON integration tests.

mod common;

use common::TestSession;
use serde_json::{json, Value};

struct Harness {
    session: TestSession,
}

impl Harness {
    fn new(label: &str) -> Self {
        Self {
            session: TestSession::new(label),
        }
    }

    fn run(&self, args: &[&str]) -> Value {
        let output = self
            .session
            .command()
            .args(args)
            .arg("--session-id")
            .arg(&self.session.id)
            .arg("--json")
            .output()
            .expect("run ninocut");
        let value: Value = serde_json::from_slice(&output.stdout).unwrap_or_else(|error| {
            panic!(
                "invalid JSON stdout: {error}\nargs: {args:?}\nstdout: {}\nstderr: {}",
                String::from_utf8_lossy(&output.stdout),
                String::from_utf8_lossy(&output.stderr)
            )
        });
        value
    }

    fn ok(&self, args: &[&str]) -> Value {
        let value = self.run(args);
        assert_eq!(
            value["ok"],
            true,
            "command failed: {args:?}\n{value}"
        );
        value["data"].clone()
    }

    fn err(&self, args: &[&str], code: &str) -> Value {
        let value = self.run(args);
        assert_eq!(value["ok"], false, "expected failure: {args:?}\n{value}");
        assert_eq!(
            value["error"]["code"], code,
            "wrong error code: {args:?}\n{value}"
        );
        value
    }
}

const DEFINITION: &str = r#"{
  "nodes": {
    "tile": {
      "id": "tile",
      "name": "Tile",
      "children": [],
      "transform": {
        "position": { "x": 0.0, "y": 0.0, "z": 0.0 },
        "rotation": { "x": 0.0, "y": 0.0, "z": 0.0 },
        "scale": { "x": 1.0, "y": 1.0, "z": 1.0 },
        "anchor": { "x": 0.0, "y": 0.0 }
      },
      "visible": true,
      "opacity": 1.0,
      "blend_mode": "normal",
      "material": { "fill": { "r": 1.0, "g": 0.0, "b": 0.0, "a": 1.0 } },
      "effects": [],
      "kind": "rect",
      "size": { "x": 16.0, "y": 16.0 },
      "corner_radii": { "top_left": 0.0, "top_right": 0.0, "bottom_right": 0.0, "bottom_left": 0.0 }
    }
  },
  "roots": ["tile"],
  "animations": {
    "tile": [
      {
        "id": "fade",
        "name": "Fade",
        "start": { "numerator": 0, "denominator": 1 },
        "duration": { "numerator": 1, "denominator": 1 },
        "channels": [
          {
            "path": { "channel": "opacity" },
            "keyframes": [
              {
                "time": { "numerator": 0, "denominator": 1 },
                "value": { "type": "scalar", "value": 0.0 },
                "easing": { "type": "linear" }
              },
              {
                "time": { "numerator": 1, "denominator": 1 },
                "value": { "type": "scalar", "value": 1.0 },
                "easing": { "type": "linear" }
              }
            ]
          }
        ]
      }
    ]
  }
}"#;

#[test]
fn precomp_cli_create_list_show_update_instantiate_query_render_and_validate() {
    let harness = Harness::new("m34-precomp");
    harness.ok(&["project", "create", "M34Precomp"]);
    harness.ok(&[
        "project",
        "update",
        "--width",
        "64",
        "--height",
        "64",
        "--fps",
        "1",
        "--background",
        "#000000",
    ]);
    let definition_path = harness.session.root.join("badge-definition.json");
    std::fs::write(&definition_path, DEFINITION).expect("write definition file");
    let definition_path_text = definition_path.to_string_lossy().into_owned();

    let created = harness.ok(&[
        "precomp",
        "create",
        "--id",
        "badge",
        "--name",
        "Badge",
        "--width",
        "16",
        "--height",
        "16",
        "--background",
        "#00000000",
        "--definition-file",
        &definition_path_text,
    ]);
    assert_eq!(created["id"], "badge");
    assert_eq!(created["precomp"]["id"], "badge");
    assert_eq!(created["precomp"]["width"], 16.0);
    assert_eq!(created["precomp"]["height"], 16.0);
    assert_eq!(created["precomp"]["name"], "Badge");
    assert_eq!(
        created["precomp"]["nodes"]["tile"]["kind"],
        "rect"
    );
    assert!(created["precomp"]["animations"]["tile"].is_array());
    assert_eq!(created["precomps"], 1);

    // Creating a duplicate id fails with invalid_state.
    let duplicate = harness.err(
        &["precomp", "create", "--id", "badge"],
        "invalid_state",
    );
    assert!(duplicate["error"]["message"]
        .as_str()
        .is_some_and(|message| message.contains("already exists")));

    let listed = harness.ok(&["precomp", "list"]);
    assert_eq!(listed["count"], 1);
    assert_eq!(listed["precomps"][0]["id"], "badge");
    assert_eq!(listed["precomps"][0]["nodes"], 1);
    assert_eq!(listed["precomps"][0]["instances"], 0);
    assert_eq!(listed["precomps"][0]["animations"], 1);

    let shown = harness.ok(&["precomp", "show", "--id", "badge"]);
    assert_eq!(shown["precomp"]["nodes"]["tile"]["id"], "tile");
    assert_eq!(shown["references"]["nodes"].as_array().unwrap().len(), 0);

    let updated = harness.ok(&[
        "precomp",
        "update",
        "--id",
        "badge",
        "--name",
        "Badge Updated",
        "--width",
        "20",
        "--height",
        "20",
        "--background",
        "#00000000",
    ]);
    assert_eq!(updated["precomp"]["name"], "Badge Updated");
    assert_eq!(updated["precomp"]["width"], 20.0);
    assert_eq!(updated["precomp"]["height"], 20.0);
    harness.err(
        &["precomp", "update", "--id", "badge"],
        "invalid_argument",
    );
    harness.err(
        &["precomp", "update", "--id", "missing", "--name", "Nope"],
        "not_found",
    );

    // Instantiate with rational time scale and remap.
    let remap = r#"[{"at":"0/1","value":"0/1"},{"at":"1/1","value":"2/1"}]"#;
    let node = harness.ok(&[
        "node",
        "create",
        "--kind",
        "precomp",
        "--id",
        "hero",
        "--precomp",
        "badge",
        "--position",
        "4,4",
        "--time-scale",
        "1/2",
        "--time-remap",
        remap,
    ]);
    assert_eq!(node["node"]["kind"], "precomp");
    assert_eq!(node["node"]["precomp"], "badge");
    assert_eq!(
        node["node"]["time_scale"],
        json!({"numerator": 1, "denominator": 2})
    );
    assert_eq!(node["node"]["time_offset"], json!({"numerator": 0, "denominator": 1}));
    assert_eq!(node["node"]["time_remap"]["keyframes"].as_array().unwrap().len(), 2);

    harness.err(
        &[
            "node",
            "create",
            "--kind",
            "precomp",
            "--id",
            "missing-source",
            "--precomp",
            "nope",
        ],
        "not_found",
    );
    harness.err(
        &["node", "create", "--kind", "rect", "--id", "bad-rect", "--size", "4,4", "--time-offset", "1"],
        "invalid_argument",
    );

    let show = harness.ok(&["node", "show", "hero", "--frame", "1", "--fps", "1"]);
    assert_eq!(show["precomp"]["id"], "badge");
    assert_eq!(show["precomp"]["width"], 20.0);
    assert_eq!(show["precomp"]["height"], 20.0);
    // frame 1 at 1 fps -> 1s; (1 - 0) * 1/2 = 1/2; remap 0->0, 1->2 -> 1s.
    assert_eq!(
        show["precomp"]["local_time"],
        json!({"numerator": 1, "denominator": 1})
    );
    assert_eq!(show["bounds"]["local_bounds"]["width"], 20.0);
    assert_eq!(show["bounds"]["local_bounds"]["height"], 20.0);
    assert_eq!(show["bounds"]["world_bounds"]["width"], 20.0);

    let query = harness.ok(&["node", "query", "--kind", "precomp", "--frame", "1", "--fps", "1"]);
    assert_eq!(query["count"], 1);
    assert_eq!(query["nodes"][0]["id"], "hero");
    assert_eq!(query["nodes"][0]["precomp"]["id"], "badge");
    assert_eq!(
        query["nodes"][0]["precomp"]["local_time"],
        json!({"numerator": 1, "denominator": 1})
    );

    let tree = harness.ok(&["node", "tree"]);
    assert_eq!(tree["tree"][0]["precomp"], "badge");

    let info = harness.ok(&["project", "info"]);
    assert_eq!(info["precomps"], 1);

    let validation = harness.ok(&["project", "validate", "--stats"]);
    assert_eq!(validation["valid"], true);
    assert_eq!(validation["errors"], 0);

    // Preview/capture and still render work with the precomp instance.
    let capture_dir = harness.session.root.join("captures");
    let capture_dir_text = capture_dir.to_string_lossy().into_owned();
    let captured = harness.ok(&[
        "capture",
        "--frame",
        "0",
        "--output",
        &capture_dir_text,
        "--backend",
        "cpu",
    ]);
    assert_eq!(captured["count"], 1);
    assert!(captured["files"][0].as_str().is_some_and(|file| std::path::Path::new(file).is_file()));

    let rendered_path = harness.session.root.join("render.png");
    let rendered_path_text = rendered_path.to_string_lossy().into_owned();
    harness.ok(&[
        "render",
        "start",
        "--output",
        &rendered_path_text,
        "--frame",
        "0",
        "--backend",
        "cpu",
    ]);
    assert!(rendered_path.is_file());
    assert!(std::fs::metadata(&rendered_path).expect("metadata").len() > 0);

    // Implemented capabilities include the new precomp paths.
    let capability = harness.ok(&["capabilities", "precomp.create"]);
    assert_eq!(capability[0]["implemented"], true);
    assert_eq!(capability[0]["mutating"], true);
    let capability = harness.ok(&["capabilities", "precomp.list"]);
    assert_eq!(capability[0]["implemented"], true);
    assert_eq!(capability[0]["mutating"], false);

    // Removing an in-use definition is rejected; deleting the instance allows removal.
    let in_use = harness.err(&["precomp", "remove", "--id", "badge"], "invalid_state");
    assert!(in_use["error"]["message"]
        .as_str()
        .is_some_and(|message| message.contains("still referenced")));

    let node_update = harness.ok(&[
        "node",
        "update",
        "hero",
        "--time-offset",
        "1/2",
        "--clear-time-remap",
    ]);
    assert_eq!(
        node_update["node"]["time_offset"],
        json!({"numerator": 1, "denominator": 2})
    );
    assert!(node_update["node"].get("time_remap").is_none());

    let show_after = harness.ok(&["node", "show", "hero", "--frame", "1", "--fps", "1"]);
    // (1 - 1/2) * 1/2 = 1/4.
    assert_eq!(
        show_after["precomp"]["local_time"],
        json!({"numerator": 1, "denominator": 4})
    );
    assert!(show_after["precomp"].get("time_remap").is_none());

    harness.ok(&["node", "delete", "hero"]);
    let removed = harness.ok(&["precomp", "remove", "--id", "badge"]);
    assert_eq!(removed["removed"], true);
    assert_eq!(removed["precomps"], 0);
    let listed_empty = harness.ok(&["precomp", "list"]);
    assert_eq!(listed_empty["count"], 0);
    harness.err(&["precomp", "show", "--id", "badge"], "not_found");
    harness.err(&["precomp", "remove", "--id", "badge"], "not_found");
}

#[test]
fn precomp_cli_rejects_malformed_definitions_and_time_remaps() {
    let harness = Harness::new("m34-precomp-errors");
    harness.ok(&["project", "create", "M34Errors"]);
    // Definition content with a broken hierarchy fails validation.
    let broken = harness.err(
        &[
            "precomp",
            "create",
            "--id",
            "broken",
            "--definition",
            r#"{"nodes":{},"roots":["missing"],"animations":{}}"#,
        ],
        "not_found",
    );
    assert_eq!(broken["ok"], false);
    // Malformed JSON fails cleanly.
    harness.err(
        &["precomp", "create", "--id", "bad-json", "--definition", "{"],
        "invalid_argument",
    );
    // Missing definition-file fails cleanly.
    let missing_file = harness
        .session
        .root
        .join("does-not-exist.json")
        .to_string_lossy()
        .into_owned();
    harness.err(
        &[
            "precomp",
            "create",
            "--id",
            "missing-file",
            "--definition-file",
            &missing_file,
        ],
        "not_found",
    );
    harness.ok(&["precomp", "create", "--id", "badge", "--width", "8", "--height", "8"]);
    // Missing source on node create is not_found.
    harness.err(
        &["node", "create", "--kind", "precomp", "--id", "bad", "--precomp", "missing"],
        "not_found",
    );
    // Precomp node creation requires --precomp.
    harness.err(
        &["node", "create", "--kind", "precomp", "--id", "nosource"],
        "invalid_argument",
    );
    // Malformed time remap keyframes fail cleanly.
    harness.err(
        &[
            "node",
            "create",
            "--kind",
            "precomp",
            "--id",
            "bad-remap",
            "--precomp",
            "badge",
            "--time-remap",
            r#"[{"at":"1/1","value":"0/1"},{"at":"0/1","value":"1/1"}]"#,
        ],
        "invalid_argument",
    );
    harness.err(
        &[
            "node",
            "create",
            "--kind",
            "precomp",
            "--id",
            "bad-scale",
            "--precomp",
            "badge",
            "--time-scale",
            "1/0",
        ],
        "invalid_argument",
    );
}
