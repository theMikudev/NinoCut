//! M37 atomic project patch coverage: schema/unknown field errors, dry-run
//! diffs without writes, deterministic conflicts, expected-revision checks,
//! atomic apply/session notification, references, human output, capabilities,
//! and strict JSON envelopes.

mod common;

use std::path::{Path, PathBuf};
use std::process::Output;
use std::time::{Duration, Instant};

use common::TestSession;
use serde_json::{json, Value};
use sha2::{Digest, Sha256};

struct Harness {
    session: TestSession,
}

impl Harness {
    fn new(label: &str) -> Self {
        Self {
            session: TestSession::new(label),
        }
    }

    fn raw(&self, args: &[String]) -> Output {
        self.session
            .command()
            .args(args)
            .arg("--session-id")
            .arg(&self.session.id)
            .arg("--json")
            .output()
            .expect("run ninocut")
    }

    fn human(&self, args: &[String]) -> Output {
        self.session
            .command()
            .args(args)
            .arg("--session-id")
            .arg(&self.session.id)
            .output()
            .expect("run ninocut")
    }

    fn parse(&self, args: &[String]) -> (Output, Value) {
        let output = self.raw(args);
        let value: Value = serde_json::from_slice(&output.stdout).unwrap_or_else(|error| {
            panic!(
                "invalid JSON stdout: {error}\nargs: {args:?}\nstdout: {}\nstderr: {}",
                String::from_utf8_lossy(&output.stdout),
                String::from_utf8_lossy(&output.stderr)
            )
        });
        (output, value)
    }

    fn ok(&self, args: &[String]) -> Value {
        let (output, value) = self.parse(args);
        assert!(
            output.status.success(),
            "command failed: {args:?}\nstdout: {}\nstderr: {}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );
        assert!(
            output.stderr.is_empty(),
            "unexpected stderr in JSON mode: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        assert_eq!(value["schema"], "ninocut.cli/v1");
        assert_eq!(value["ok"], true, "unexpected failure envelope: {value}");
        assert_eq!(value["command"], "project.patch.apply");
        value["data"].clone()
    }

    fn err(&self, args: &[String], expected_code: &str) -> Value {
        let (output, value) = self.parse(args);
        assert!(
            !output.status.success(),
            "command unexpectedly succeeded: {args:?}\n{value}"
        );
        assert!(
            output.stderr.is_empty(),
            "unexpected stderr in JSON failure mode: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        assert_eq!(value["schema"], "ninocut.cli/v1");
        assert_eq!(value["ok"], false, "expected failure envelope: {value}");
        assert_eq!(
            value["error"]["code"], expected_code,
            "wrong error code: {value}"
        );
        value
    }

    fn project(&self, name: &str) -> PathBuf {
        let args = sv(&["project", "create", name, "--json"]);
        let data = self.ok_unscoped(&args);
        PathBuf::from(data["project"].as_str().expect("project path"))
    }

    fn ok_unscoped(&self, args: &[String]) -> Value {
        let output = self.human(args);
        assert!(
            output.status.success(),
            "command failed: {args:?}\nstdout: {}\nstderr: {}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );
        let value: Value = serde_json::from_slice(&output.stdout).expect("valid JSON stdout");
        assert_eq!(value["ok"], true, "unexpected failure envelope: {value}");
        value["data"].clone()
    }

    fn write_patch(&self, name: &str, value: &Value) -> PathBuf {
        let path = self.session.folder.join(name);
        std::fs::write(
            &path,
            serde_json::to_string_pretty(value).expect("patch JSON"),
        )
        .expect("write patch");
        path
    }

    fn write_raw_patch(&self, name: &str, raw: &str) -> PathBuf {
        let path = self.session.folder.join(name);
        std::fs::write(&path, raw).expect("write raw patch");
        path
    }

    fn apply(&self, patch: &Path, project: &Path, extra: &[&str]) -> Vec<String> {
        let mut args = sv(&[
            "project",
            "patch",
            "apply",
            patch.to_str().expect("patch path UTF-8"),
            "--project",
            project.to_str().expect("project path UTF-8"),
        ]);
        for item in extra {
            args.push((*item).to_owned());
        }
        args
    }

    fn state_path(&self) -> PathBuf {
        self.session.folder.join(".ninocut").join("state.json")
    }

    fn state_seq(&self) -> u64 {
        let raw = std::fs::read_to_string(self.state_path()).unwrap_or_default();
        let value: Value = serde_json::from_str(&raw).unwrap_or(Value::Null);
        value["seq"].as_u64().unwrap_or(0)
    }

    fn settle(&self, project: &Path) -> String {
        let expected = sha256_file(project);
        let deadline = Instant::now() + Duration::from_secs(10);
        loop {
            let raw = std::fs::read_to_string(self.state_path()).unwrap_or_default();
            if let Ok(value) = serde_json::from_str::<Value>(&raw) {
                if value["project_hash"].as_str() == Some(expected.as_str()) {
                    std::thread::sleep(Duration::from_millis(200));
                    let again =
                        std::fs::read_to_string(self.state_path()).unwrap_or_default();
                    if again == raw {
                        return raw;
                    }
                }
            }
            assert!(
                Instant::now() < deadline,
                "session watcher did not settle for {expected}"
            );
            std::thread::sleep(Duration::from_millis(100));
        }
    }

    fn wait_state_saved(&self, after_seq: u64, expected_hash: &str) {
        let deadline = Instant::now() + Duration::from_secs(10);
        loop {
            let raw = std::fs::read_to_string(self.state_path()).unwrap_or_default();
            if let Ok(value) = serde_json::from_str::<Value>(&raw) {
                if value["seq"].as_u64().unwrap_or(0) > after_seq
                    && value["project_hash"].as_str() == Some(expected_hash)
                {
                    return;
                }
            }
            assert!(
                Instant::now() < deadline,
                "session watcher did not save applied project hash {expected_hash}"
            );
            std::thread::sleep(Duration::from_millis(100));
        }
    }
}

fn sv(items: &[&str]) -> Vec<String> {
    items.iter().map(|item| (*item).to_owned()).collect()
}

fn sha256_file(path: &Path) -> String {
    let bytes = std::fs::read(path).expect("read for hash");
    let digest = Sha256::digest(&bytes);
    let mut hex = String::with_capacity(64);
    for byte in digest {
        use std::fmt::Write as _;
        let _ = write!(hex, "{byte:02x}");
    }
    hex
}

fn field<'a>(change: &'a Value, name: &str) -> &'a Value {
    change["fields"]
        .as_array()
        .unwrap_or_else(|| panic!("change fields missing: {change}"))
        .iter()
        .find(|entry| entry["field"] == name)
        .unwrap_or_else(|| panic!("field {name} missing in {change}"))
}

fn create_default_nodes(h: &Harness) -> PathBuf {
    let project = h.project("PatchDemo");
    h.ok_unscoped(&[
        "node".into(),
        "create".into(),
        "--kind".into(),
        "group".into(),
        "--id".into(),
        "stage".into(),
        "--project".into(),
        project.to_string_lossy().into_owned(),
        "--json".into(),
    ]);
    h.ok_unscoped(&[
        "node".into(),
        "create".into(),
        "--kind".into(),
        "rect".into(),
        "--id".into(),
        "bg".into(),
        "--parent".into(),
        "stage".into(),
        "--size".into(),
        "100,100".into(),
        "--fill".into(),
        "#000000".into(),
        "--project".into(),
        project.to_string_lossy().into_owned(),
        "--json".into(),
    ]);
    h.ok_unscoped(&[
        "node".into(),
        "create".into(),
        "--kind".into(),
        "text".into(),
        "--id".into(),
        "title".into(),
        "--parent".into(),
        "stage".into(),
        "--content".into(),
        "Hello".into(),
        "--font-size".into(),
        "16".into(),
        "--project".into(),
        project.to_string_lossy().into_owned(),
        "--json".into(),
    ]);
    project
}

#[test]
fn dry_run_and_apply_update_are_identical_validated_and_idempotent() {
    let h = Harness::new("m37-patch-update");
    let project = create_default_nodes(&h);
    let settled = h.settle(&project);
    let before_raw = std::fs::read_to_string(&project).expect("read project");
    let before_revision = sha256_file(&project);

    let patch_value = json!({
        "schema": "ninocut.patch/v1",
        "operations": [
            {
                "op": "node.update",
                "id": "bg",
                "set": {
                    "name": "Backdrop",
                    "visible": false,
                    "opacity": 0.5,
                    "blend_mode": "multiply",
                    "position": [10, 20],
                    "rotation": "0,0,45",
                    "scale": [2, 2, 1],
                    "anchor": "0.5,0.5",
                    "anchor_mode": "pivot",
                    "tags": ["Hero", "CAMERA.PRIMARY"]
                }
            },
            {
                "op": "node.update",
                "id": "title",
                "set": {
                    "content": "Patched",
                    "font_size": 24,
                    "text_color": "#ff0000",
                    "max_width": 120,
                    "box_size": [200, 50]
                }
            }
        ]
    });
    ninocut_schemas::validate_document("patch", &patch_value)
        .expect("patch document must satisfy embedded schema");
    let mut invalid_schema = patch_value.clone();
    invalid_schema["extra"] = json!(true);
    assert!(
        ninocut_schemas::validate_document("patch", &invalid_schema).is_err(),
        "patch schema must reject unknown root fields"
    );
    let patch = h.write_patch("update.json", &patch_value);

    let dry_args = h.apply(&patch, &project, &["--dry-run"]);
    let dry = h.ok(&dry_args);
    assert_eq!(dry["schema"], "ninocut.patch.result/v1");
    assert_eq!(dry["patch_schema"], "ninocut.patch/v1");
    assert_eq!(dry["applied"], false);
    assert_eq!(dry["dry_run"], true);
    assert_eq!(dry["valid"], true);
    assert_eq!(dry["operations"], 2);
    assert_eq!(dry["changed"], true);
    assert_eq!(dry["changed_nodes"], json!(["bg", "title"]));
    assert_eq!(dry["before"]["revision"], before_revision);
    assert_eq!(dry["before"]["nodes"], 3);
    assert_eq!(dry["before"]["scene_hash"].as_str().unwrap().len(), 64);
    assert_eq!(dry["after"]["nodes"], 3);
    assert_eq!(dry["after"]["revision"].as_str().unwrap().len(), 64);
    assert_ne!(dry["after"]["scene_hash"], dry["before"]["scene_hash"]);
    assert_ne!(dry["after"]["revision"], dry["before"]["revision"]);
    assert_eq!(dry["diagnostics"], json!([]));
    assert_eq!(dry["state"]["nodes"], 3);
    assert_eq!(dry["state"]["name"], "PatchDemo");
    assert_eq!(
        dry["limits"]["supported_operations"],
        json!(["node.update", "node.create", "node.delete", "node.reparent"])
    );
    let changes = dry["changes"].as_array().expect("changes array");
    assert_eq!(changes.len(), 2);
    assert_eq!(changes[0]["operation"], 0);
    assert_eq!(changes[0]["op"], "node.update");
    assert_eq!(changes[0]["id"], "bg");
    assert_eq!(changes[0]["change"], "updated");
    assert_eq!(field(&changes[0], "name")["before"], "bg");
    assert_eq!(field(&changes[0], "name")["after"], "Backdrop");
    assert_eq!(field(&changes[0], "visible")["before"], true);
    assert_eq!(field(&changes[0], "visible")["after"], false);
    assert_eq!(field(&changes[0], "opacity")["before"], 1.0);
    assert_eq!(field(&changes[0], "opacity")["after"], 0.5);
    assert_eq!(field(&changes[0], "blend_mode")["after"], "multiply");
    assert_eq!(field(&changes[0], "position")["before"], json!({"x":0.0,"y":0.0,"z":0.0}));
    assert_eq!(field(&changes[0], "position")["after"], json!({"x":10.0,"y":20.0,"z":0.0}));
    assert_eq!(field(&changes[0], "rotation")["after"], json!({"x":0.0,"y":0.0,"z":45.0}));
    assert_eq!(field(&changes[0], "scale")["after"], json!({"x":2.0,"y":2.0,"z":1.0}));
    assert_eq!(field(&changes[0], "anchor")["after"], json!({"x":0.5,"y":0.5}));
    assert_eq!(field(&changes[0], "anchor_mode")["before"], "legacy");
    assert_eq!(field(&changes[0], "anchor_mode")["after"], "pivot");
    assert_eq!(field(&changes[0], "tags")["before"], json!([]));
    assert_eq!(field(&changes[0], "tags")["after"], json!(["hero", "camera.primary"]));
    assert_eq!(changes[1]["operation"], 1);
    assert_eq!(changes[1]["id"], "title");
    assert_eq!(field(&changes[1], "content")["before"], "Hello");
    assert_eq!(field(&changes[1], "content")["after"], "Patched");
    assert_eq!(field(&changes[1], "font_size")["before"], 16.0);
    assert_eq!(field(&changes[1], "font_size")["after"], 24.0);
    assert_eq!(field(&changes[1], "max_width")["after"], 120.0);

    // Dry-run writes nothing and does not notify the watcher.
    assert_eq!(std::fs::read_to_string(&project).expect("project after dry"), before_raw);
    assert_eq!(std::fs::read_to_string(h.state_path()).expect("state after dry"), settled);

    // Apply with matching expected revision produces the projected result.
    let seq_before_apply = h.state_seq();
    let apply_args = h.apply(
        &patch,
        &project,
        &["--expected-revision", dry["before"]["revision"].as_str().unwrap()],
    );
    let applied = h.ok(&apply_args);
    assert_eq!(applied["schema"], "ninocut.patch.result/v1");
    assert_eq!(applied["applied"], true);
    assert_eq!(applied["dry_run"], false);
    assert_eq!(applied["operations"], 2);
    assert_eq!(applied["changed"], true);
    assert_eq!(applied["changes"], dry["changes"]);
    assert_eq!(applied["changed_nodes"], dry["changed_nodes"]);
    assert_eq!(applied["before"], dry["before"]);
    assert_eq!(applied["after"], dry["after"]);
    let after_raw = std::fs::read_to_string(&project).expect("project after apply");
    assert_ne!(after_raw, before_raw);
    assert_eq!(applied["after"]["revision"], sha256_file(&project));
    assert_eq!(applied["after"]["revision"], dry["after"]["revision"]);
    assert_eq!(applied["after"]["scene_hash"], dry["after"]["scene_hash"]);
    assert_eq!(applied["state"]["nodes"], 3);

    let node = h.ok_unscoped(&[
        "node".into(),
        "show".into(),
        "bg".into(),
        "--project".into(),
        project.to_string_lossy().into_owned(),
        "--json".into(),
    ]);
    assert_eq!(node["node"]["name"], "Backdrop");
    assert_eq!(node["node"]["opacity"], 0.5);
    assert_eq!(node["node"]["blend_mode"], "multiply");
    assert_eq!(node["node"]["transform"]["position"]["x"], 10.0);
    assert_eq!(node["node"]["transform"]["rotation"]["z"], 45.0);
    assert_eq!(node["node"]["anchor_mode"], "pivot");
    assert_eq!(node["node"]["tags"], json!(["hero", "camera.primary"]));
    let title = h.ok_unscoped(&[
        "node".into(),
        "show".into(),
        "title".into(),
        "--project".into(),
        project.to_string_lossy().into_owned(),
        "--json".into(),
    ]);
    assert_eq!(title["node"]["content"], "Patched");
    assert_eq!(title["node"]["style"]["font_size"], 24.0);
    assert_eq!(title["node"]["box_size"], json!([200.0, 50.0]));
    let validation = h.ok_unscoped(&[
        "project".into(),
        "validate".into(),
        "--project".into(),
        project.to_string_lossy().into_owned(),
        "--json".into(),
    ]);
    assert_eq!(validation["valid"], true);

    // One watcher notification updates the session state/snapshot with the new hash.
    h.wait_state_saved(
        seq_before_apply,
        applied["after"]["revision"].as_str().unwrap(),
    );

    // Reapplying the absolute-value patch is idempotent with the same canonical revision.
    let repeat = h.ok(&h.apply(
        &patch,
        &project,
        &["--expected-revision", applied["after"]["revision"].as_str().unwrap()],
    ));
    assert_eq!(repeat["applied"], true);
    assert_eq!(repeat["changed"], false);
    assert_eq!(repeat["changes"], json!([]));
    assert_eq!(repeat["changed_nodes"], json!([]));
    assert_eq!(repeat["operations"], 2);
    assert_eq!(repeat["before"]["revision"], repeat["after"]["revision"]);
    assert_eq!(repeat["before"]["scene_hash"], repeat["after"]["scene_hash"]);
    assert_eq!(std::fs::read_to_string(&project).expect("project after repeat"), after_raw);
}

#[test]
fn create_delete_reparent_validate_and_report_ordered_changes() {
    let h = Harness::new("m37-patch-ops");
    let project = create_default_nodes(&h);
    let patch_value = json!({
        "schema": "ninocut.patch/v1",
        "operations": [
            {
                "op": "node.create",
                "id": "card",
                "kind": "rect",
                "parent": "stage",
                "set": {
                    "size": [20, 10],
                    "fill": "#ff0000",
                    "corner_radius": 2,
                    "tags": ["Card"]
                }
            },
            {
                "op": "node.create",
                "id": "caption",
                "kind": "text",
                "parent": "card",
                "set": {
                    "content": "Hi",
                    "font_family": "Noto Sans",
                    "font_size": 12,
                    "font_weight": 600,
                    "font_style": "italic",
                    "text_align": "center",
                    "box_size": "auto",
                    "line_height": 1.5,
                    "letter_spacing": 1
                }
            },
            {
                "op": "node.update",
                "id": "caption",
                "set": {"opacity": 0.75}
            },
            {
                "op": "node.reparent",
                "id": "card",
                "parent": null,
                "index": 0
            },
            {
                "op": "node.create",
                "id": "section",
                "kind": "group"
            },
            {
                "op": "node.create",
                "id": "tmp",
                "kind": "path",
                "parent": "section",
                "set": {
                    "commands": [
                        {"cmd": "move_to", "to": {"x": 0, "y": 0}},
                        {"cmd": "line_to", "to": {"x": 10, "y": 0}},
                        {"cmd": "line_to", "to": {"x": 0, "y": 10}},
                        {"cmd": "close"}
                    ],
                    "closed": true,
                    "fill_rule": "evenodd"
                }
            },
            {
                "op": "node.delete",
                "id": "section"
            }
        ]
    });
    ninocut_schemas::validate_document("patch", &patch_value)
        .expect("multi-operation patch matches schema");
    let patch = h.write_patch("ops.json", &patch_value);
    let dry = h.ok(&h.apply(&patch, &project, &["--dry-run"]));
    assert_eq!(dry["operations"], 7);
    assert_eq!(dry["changed_nodes"], json!(["card", "caption", "section", "tmp"]));
    let changes = dry["changes"].as_array().expect("changes");
    assert_eq!(changes.len(), 7);
    assert_eq!(changes[0]["op"], "node.create");
    assert_eq!(changes[0]["id"], "card");
    assert_eq!(changes[0]["kind"], "rect");
    assert_eq!(changes[0]["parent"], "stage");
    assert_eq!(field(&changes[0], "kind")["after"], "rect");
    assert_eq!(field(&changes[0], "parent")["after"], "stage");
    assert_eq!(field(&changes[0], "size")["after"], json!({"x":20.0,"y":10.0}));
    assert_eq!(field(&changes[0], "tags")["after"], json!(["card"]));
    assert_eq!(changes[1]["op"], "node.create");
    assert_eq!(changes[1]["id"], "caption");
    assert_eq!(field(&changes[1], "content")["after"], "Hi");
    assert_eq!(field(&changes[1], "font_weight")["after"], 600);
    assert_eq!(field(&changes[1], "font_style")["after"], "italic");
    assert_eq!(changes[2]["op"], "node.update");
    assert_eq!(changes[2]["id"], "caption");
    assert_eq!(field(&changes[2], "opacity")["before"], 1.0);
    assert_eq!(field(&changes[2], "opacity")["after"], 0.75);
    assert_eq!(changes[3]["op"], "node.reparent");
    assert_eq!(changes[3]["id"], "card");
    assert_eq!(field(&changes[3], "parent")["before"], "stage");
    assert_eq!(field(&changes[3], "parent")["after"], Value::Null);
    assert_eq!(field(&changes[3], "index")["after"], 0);
    assert_eq!(changes[4]["op"], "node.create");
    assert_eq!(changes[4]["id"], "section");
    assert_eq!(changes[5]["op"], "node.create");
    assert_eq!(changes[5]["id"], "tmp");
    assert_eq!(changes[6]["op"], "node.delete");
    assert_eq!(changes[6]["id"], "section");
    assert_eq!(changes[6]["removed"], json!(["section", "tmp"]));

    let applied = h.ok(&h.apply(
        &patch,
        &project,
        &["--expected-revision", dry["before"]["revision"].as_str().unwrap()],
    ));
    assert_eq!(applied["applied"], true);
    assert_eq!(applied["after"], dry["after"]);
    assert_eq!(applied["state"]["nodes"], 5);
    let card = h.ok_unscoped(&[
        "node".into(),
        "show".into(),
        "card".into(),
        "--project".into(),
        project.to_string_lossy().into_owned(),
        "--json".into(),
    ]);
    assert_eq!(card["node"]["parent"], Value::Null);
    assert_eq!(card["node"]["tags"], json!(["card"]));
    assert_eq!(card["node"]["size"], json!({"x":20.0,"y":10.0}));
    let caption = h.ok_unscoped(&[
        "node".into(),
        "show".into(),
        "caption".into(),
        "--project".into(),
        project.to_string_lossy().into_owned(),
        "--json".into(),
    ]);
    assert_eq!(caption["node"]["opacity"], 0.75);
    assert_eq!(caption["node"]["parent"], "card");
    let missing = h.human(&[
        "node".into(),
        "show".into(),
        "section".into(),
        "--project".into(),
        project.to_string_lossy().into_owned(),
        "--json".into(),
    ]);
    let missing_value: Value = serde_json::from_slice(&missing.stdout).expect("JSON");
    assert_eq!(missing_value["error"]["code"], "not_found");
    let validation = h.ok_unscoped(&[
        "project".into(),
        "validate".into(),
        "--project".into(),
        project.to_string_lossy().into_owned(),
        "--json".into(),
    ]);
    assert_eq!(validation["valid"], true);
}

#[test]
fn conflicts_unknown_fields_invalid_references_and_errors_are_typed_atomic() {
    let h = Harness::new("m37-patch-errors");
    let project = create_default_nodes(&h);
    h.settle(&project);
    let state_before = std::fs::read_to_string(h.state_path()).expect("state before");
    let raw_before = std::fs::read_to_string(&project).expect("project before");
    let unchanged = |label: &str| {
        assert_eq!(
            std::fs::read_to_string(&project).expect("project unchanged read"),
            raw_before,
            "project file changed after {label}"
        );
        assert_eq!(
            std::fs::read_to_string(h.state_path()).expect("state unchanged read"),
            state_before,
            "session state changed after {label}"
        );
    };

    // Overlapping update to the same node+field.
    let overlap = h.write_patch(
        "overlap.json",
        &json!({
            "schema": "ninocut.patch/v1",
            "operations": [
                {"op": "node.update", "id": "bg", "set": {"opacity": 0.5}},
                {"op": "node.update", "id": "bg", "set": {"opacity": 0.25}}
            ]
        }),
    );
    let error = h.err(&h.apply(&overlap, &project, &[]), "invalid_state");
    let message = error["error"]["message"].as_str().unwrap();
    assert!(message.contains("patch conflict at operation 1"), "{message}");
    assert!(message.contains("bg"), "{message}");
    assert!(message.contains("opacity"), "{message}");
    assert!(message.contains("operation 0"), "{message}");
    assert_eq!(error["error"]["context"]["kind"], "conflict");
    assert_eq!(error["error"]["context"]["operation"], "1");
    assert_eq!(error["error"]["context"]["previous_operation"], "0");
    assert_eq!(error["error"]["context"]["node"], "bg");
    assert_eq!(error["error"]["context"]["field"], "opacity");
    unchanged("overlap conflict");
    let dry_error = h.err(&h.apply(&overlap, &project, &["--dry-run"]), "invalid_state");
    assert_eq!(dry_error["error"]["context"]["kind"], "conflict");
    unchanged("dry-run overlap conflict");

    // Update after delete (including a descendant removed by the delete).
    let after_delete = h.write_patch(
        "after-delete.json",
        &json!({
            "schema": "ninocut.patch/v1",
            "operations": [
                {"op": "node.delete", "id": "stage"},
                {"op": "node.update", "id": "bg", "set": {"name": "Nope"}}
            ]
        }),
    );
    let error = h.err(&h.apply(&after_delete, &project, &[]), "invalid_state");
    let message = error["error"]["message"].as_str().unwrap();
    assert!(message.contains("update after delete"), "{message}");
    assert!(message.contains("bg"), "{message}");
    assert!(message.contains("operation 0"), "{message}");
    assert_eq!(error["error"]["context"]["kind"], "conflict");
    assert_eq!(error["error"]["context"]["operation"], "1");
    assert_eq!(error["error"]["context"]["previous_operation"], "0");
    unchanged("update after delete");

    // Duplicate create of an existing id and duplicate create inside one patch.
    let duplicate_existing = h.write_patch(
        "dup-existing.json",
        &json!({
            "schema": "ninocut.patch/v1",
            "operations": [
                {"op": "node.create", "id": "bg", "kind": "rect", "set": {"size": [1, 1]}}
            ]
        }),
    );
    let error = h.err(&h.apply(&duplicate_existing, &project, &[]), "invalid_state");
    assert!(error["error"]["message"].as_str().unwrap().contains("already exists"));
    assert_eq!(error["error"]["context"]["kind"], "conflict");
    unchanged("duplicate existing create");
    let duplicate_new = h.write_patch(
        "dup-new.json",
        &json!({
            "schema": "ninocut.patch/v1",
            "operations": [
                {"op": "node.create", "id": "fresh", "kind": "group"},
                {"op": "node.create", "id": "fresh", "kind": "group"}
            ]
        }),
    );
    let error = h.err(&h.apply(&duplicate_new, &project, &[]), "invalid_state");
    assert_eq!(error["error"]["context"]["kind"], "conflict");
    assert_eq!(error["error"]["context"]["operation"], "1");
    assert_eq!(error["error"]["context"]["previous_operation"], "0");
    unchanged("duplicate new create");

    // Reparent cycle and duplicate reparent.
    let cycle = h.write_patch(
        "cycle.json",
        &json!({
            "schema": "ninocut.patch/v1",
            "operations": [
                {"op": "node.reparent", "id": "stage", "parent": "bg"}
            ]
        }),
    );
    let error = h.err(&h.apply(&cycle, &project, &[]), "invalid_state");
    let message = error["error"]["message"].as_str().unwrap();
    assert!(message.contains("cycle"), "{message}");
    assert_eq!(error["error"]["context"]["kind"], "conflict");
    assert_eq!(error["error"]["context"]["operation"], "0");
    unchanged("reparent cycle");
    let duplicate_reparent = h.write_patch(
        "dup-reparent.json",
        &json!({
            "schema": "ninocut.patch/v1",
            "operations": [
                {"op": "node.reparent", "id": "bg", "parent": null},
                {"op": "node.reparent", "id": "bg", "parent": "stage"}
            ]
        }),
    );
    let error = h.err(&h.apply(&duplicate_reparent, &project, &[]), "invalid_state");
    assert_eq!(error["error"]["context"]["kind"], "conflict");
    assert_eq!(error["error"]["context"]["operation"], "1");
    assert_eq!(error["error"]["context"]["previous_operation"], "0");
    unchanged("duplicate reparent");

    // Missing node/parent and invalid dependency references.
    let missing_node = h.write_patch(
        "missing-node.json",
        &json!({
            "schema": "ninocut.patch/v1",
            "operations": [
                {"op": "node.update", "id": "ghost", "set": {"opacity": 0.5}}
            ]
        }),
    );
    let error = h.err(&h.apply(&missing_node, &project, &[]), "not_found");
    let message = error["error"]["message"].as_str().unwrap();
    assert!(message.contains("patch operation 0"), "{message}");
    assert!(message.contains("ghost"), "{message}");
    unchanged("missing node");
    let missing_parent = h.write_patch(
        "missing-parent.json",
        &json!({
            "schema": "ninocut.patch/v1",
            "operations": [
                {"op": "node.create", "id": "orphan", "kind": "group", "parent": "ghost"}
            ]
        }),
    );
    let error = h.err(&h.apply(&missing_parent, &project, &[]), "not_found");
    assert!(error["error"]["message"].as_str().unwrap().contains("patch operation 0"));
    unchanged("missing parent");
    let missing_asset = h.write_patch(
        "missing-asset.json",
        &json!({
            "schema": "ninocut.patch/v1",
            "operations": [
                {
                    "op": "node.create",
                    "id": "img",
                    "kind": "image",
                    "set": {"asset": "missing", "size": [10, 10]}
                }
            ]
        }),
    );
    let error = h.err(&h.apply(&missing_asset, &project, &[]), "invalid_argument");
    let message = error["error"]["message"].as_str().unwrap();
    assert!(message.contains("patch operation 0"), "{message}");
    assert!(message.contains("unmapped asset `missing`"), "{message}");
    unchanged("missing asset");
    let missing_precomp = h.write_patch(
        "missing-precomp.json",
        &json!({
            "schema": "ninocut.patch/v1",
            "operations": [
                {
                    "op": "node.create",
                    "id": "inst",
                    "kind": "precomp",
                    "set": {"precomp": "nope"}
                }
            ]
        }),
    );
    let error = h.err(&h.apply(&missing_precomp, &project, &[]), "not_found");
    let message = error["error"]["message"].as_str().unwrap();
    assert!(message.contains("patch operation 0"), "{message}");
    assert!(message.contains("precomp"), "{message}");
    unchanged("missing precomp");
    let invalid_tag = h.write_patch(
        "invalid-tag.json",
        &json!({
            "schema": "ninocut.patch/v1",
            "operations": [
                {"op": "node.update", "id": "bg", "set": {"tags": ["bad tag"]}}
            ]
        }),
    );
    let error = h.err(&h.apply(&invalid_tag, &project, &[]), "invalid_argument");
    let message = error["error"]["message"].as_str().unwrap();
    assert!(message.contains("patch operation 0"), "{message}");
    assert!(message.contains("tags"), "{message}");
    unchanged("invalid tag");
    let too_many_tags: Vec<String> = (0..33).map(|index| format!("tag{index}")).collect();
    let many_tags = h.write_patch(
        "many-tags.json",
        &json!({
            "schema": "ninocut.patch/v1",
            "operations": [
                {"op": "node.update", "id": "bg", "set": {"tags": too_many_tags}}
            ]
        }),
    );
    let error = h.err(&h.apply(&many_tags, &project, &[]), "invalid_argument");
    let message = error["error"]["message"].as_str().unwrap();
    assert!(message.contains("patch operation 0"), "{message}");
    assert!(message.contains("tags"), "{message}");
    unchanged("too many tags");
    let adjustment_parent = h.write_patch(
        "adjustment-parent.json",
        &json!({
            "schema": "ninocut.patch/v1",
            "operations": [
                {"op": "node.update", "id": "stage", "set": {"adjustment": true}}
            ]
        }),
    );
    let error = h.err(&h.apply(&adjustment_parent, &project, &[]), "invalid_argument");
    assert!(error["error"]["message"].as_str().unwrap().contains("children"));
    unchanged("adjustment parent");

    // Strict patch schema/field/operation diagnostics.
    let wrong_schema = h.write_patch(
        "wrong-schema.json",
        &json!({"schema": "ninocut.patch/v2", "operations": []}),
    );
    let error = h.err(&h.apply(&wrong_schema, &project, &[]), "invalid_argument");
    let message = error["error"]["message"].as_str().unwrap();
    assert!(message.contains("schema") && message.contains("ninocut.patch/v2"), "{message}");
    unchanged("wrong schema");
    let unknown_root = h.write_patch(
        "unknown-root.json",
        &json!({"schema": "ninocut.patch/v1", "operations": [], "extra": true}),
    );
    let error = h.err(&h.apply(&unknown_root, &project, &[]), "invalid_argument");
    let message = error["error"]["message"].as_str().unwrap();
    assert!(message.contains("extra"), "{message}");
    unchanged("unknown root field");
    let unknown_set = h.write_patch(
        "unknown-set.json",
        &json!({
            "schema": "ninocut.patch/v1",
            "operations": [
                {"op": "node.update", "id": "bg", "set": {"opacity": 0.5}},
                {"op": "node.update", "id": "bg", "set": {"bogus": 1}}
            ]
        }),
    );
    let error = h.err(&h.apply(&unknown_set, &project, &[]), "invalid_argument");
    let message = error["error"]["message"].as_str().unwrap();
    assert!(message.contains("operations[1].set.bogus"), "{message}");
    assert!(message.contains("patch operation 1"), "{message}");
    unchanged("unknown set field");
    let unknown_op_field = h.write_patch(
        "unknown-op-field.json",
        &json!({
            "schema": "ninocut.patch/v1",
            "operations": [
                {"op": "node.delete", "id": "bg", "extra": 1}
            ]
        }),
    );
    let error = h.err(&h.apply(&unknown_op_field, &project, &[]), "invalid_argument");
    let message = error["error"]["message"].as_str().unwrap();
    assert!(message.contains("operations[0].extra"), "{message}");
    assert!(message.contains("patch operation 0"), "{message}");
    unchanged("unknown operation field");
    let unknown_op = h.write_patch(
        "unknown-op.json",
        &json!({
            "schema": "ninocut.patch/v1",
            "operations": [
                {"op": "node.rename", "id": "bg", "name": "x"}
            ]
        }),
    );
    let error = h.err(&h.apply(&unknown_op, &project, &[]), "invalid_argument");
    let message = error["error"]["message"].as_str().unwrap();
    assert!(message.contains("operations[0].op"), "{message}");
    assert!(message.contains("unsupported patch operation"), "{message}");
    unchanged("unknown operation");
    let missing_operations = h.write_patch(
        "missing-operations.json",
        &json!({"schema": "ninocut.patch/v1"}),
    );
    let error = h.err(&h.apply(&missing_operations, &project, &[]), "invalid_argument");
    assert!(error["error"]["message"].as_str().unwrap().contains("operations"));
    unchanged("missing operations");
    let malformed = h.write_raw_patch("malformed.json", "{not json");
    let error = h.err(&h.apply(&malformed, &project, &[]), "invalid_argument");
    assert!(error["error"]["message"].as_str().unwrap().contains("invalid patch JSON"));
    unchanged("malformed patch");
    let missing_patch = h.session.folder.join("missing-patch.json");
    let error = h.err(&h.apply(&missing_patch, &project, &[]), "not_found");
    assert!(error["error"]["message"].as_str().unwrap().contains("does not exist"));
    unchanged("missing patch file");
    let outside_root = common::unique_root("m37-outside");
    let outside = outside_root.join("outside.json");
    let outside_patch = h.write_patch(
        "valid.json",
        &json!({
            "schema": "ninocut.patch/v1",
            "operations": [{"op": "node.update", "id": "bg", "set": {"opacity": 0.5}}]
        }),
    );
    std::fs::write(&outside, std::fs::read(&outside_patch).unwrap()).expect("write outside");
    let error = h.err(&h.apply(&outside, &project, &[]), "invalid_state");
    assert!(error["error"]["message"].as_str().unwrap().contains("outside the session folder"));
    let _ = std::fs::remove_file(&outside);
    let _ = std::fs::remove_dir_all(&outside_root);
    unchanged("outside patch");
    let missing_project = h.session.folder.join("MissingProject").join("project.json");
    let error = h.err(&h.apply(&outside_patch, &missing_project, &[]), "not_found");
    assert!(error["error"]["message"].as_str().unwrap().contains("project file does not exist"));

    // Malformed project JSON is a typed invalid_argument and stays byte-identical.
    std::fs::write(&project, "{broken project").expect("write broken project");
    let error = h.err(&h.apply(&outside_patch, &project, &[]), "invalid_argument");
    assert!(error["error"]["message"].as_str().unwrap().contains("invalid project JSON"));
    assert_eq!(
        std::fs::read_to_string(&project).expect("broken project"),
        "{broken project"
    );
}

#[test]
fn expected_revision_human_output_help_and_capabilities() {
    let h = Harness::new("m37-patch-revision");
    let project = create_default_nodes(&h);
    let revision = sha256_file(&project);
    let raw_before = std::fs::read_to_string(&project).expect("project before");

    let patch = h.write_patch(
        "name.json",
        &json!({
            "schema": "ninocut.patch/v1",
            "operations": [
                {"op": "node.update", "id": "bg", "set": {"name": "Renamed"}}
            ]
        }),
    );
    let stale = "0".repeat(64);
    let error = h.err(
        &h.apply(&patch, &project, &["--expected-revision", &stale]),
        "invalid_state",
    );
    let message = error["error"]["message"].as_str().unwrap();
    assert!(message.contains("stale_revision"), "{message}");
    assert!(message.contains(&stale), "{message}");
    assert!(message.contains(&revision), "{message}");
    assert_eq!(error["error"]["context"]["kind"], "stale_revision");
    assert_eq!(error["error"]["context"]["expected"], stale);
    assert_eq!(error["error"]["context"]["actual"], revision);
    assert_eq!(std::fs::read_to_string(&project).expect("project after stale"), raw_before);

    // Matching revision is accepted (case-insensitive hex matching).
    let applied = h.ok(&h.apply(
        &patch,
        &project,
        &["--expected-revision", &revision.to_ascii_uppercase()],
    ));
    assert_eq!(applied["applied"], true);
    assert_eq!(applied["before"]["revision"], revision);
    assert_eq!(applied["after"]["revision"], sha256_file(&project));

    // Human dry-run output is plain text on stdout and writes nothing.
    let human_patch = h.write_patch(
        "opacity.json",
        &json!({
            "schema": "ninocut.patch/v1",
            "operations": [
                {"op": "node.update", "id": "bg", "set": {"opacity": 0.4}}
            ]
        }),
    );
    let raw_after_apply = std::fs::read_to_string(&project).expect("project after apply");
    let dry_human = h.human(&h.apply(&human_patch, &project, &["--dry-run"]));
    assert!(
        dry_human.status.success(),
        "human dry-run failed: {}",
        String::from_utf8_lossy(&dry_human.stderr)
    );
    assert!(dry_human.stderr.is_empty(), "human dry-run stderr noise");
    let dry_stdout = String::from_utf8_lossy(&dry_human.stdout);
    assert!(dry_stdout.contains("patch valid (dry-run)"), "{dry_stdout}");
    assert!(dry_stdout.contains("node.update"), "{dry_stdout}");
    assert!(dry_stdout.contains("opacity"), "{dry_stdout}");
    assert!(dry_stdout.contains("0.4"), "{dry_stdout}");
    assert_eq!(std::fs::read_to_string(&project).expect("project after human dry"), raw_after_apply);

    let apply_human = h.human(&h.apply(&human_patch, &project, &[]));
    assert!(apply_human.status.success(), "human apply failed");
    assert!(apply_human.stderr.is_empty(), "human apply stderr noise");
    let apply_stdout = String::from_utf8_lossy(&apply_human.stdout);
    assert!(apply_stdout.contains("patch applied"), "{apply_stdout}");
    assert!(apply_stdout.contains("node.update"), "{apply_stdout}");
    let changed = h.ok_unscoped(&[
        "node".into(),
        "show".into(),
        "bg".into(),
        "--project".into(),
        project.to_string_lossy().into_owned(),
        "--json".into(),
    ]);
    let opacity = changed["node"]["opacity"].as_f64().expect("opacity number");
    assert!((opacity - 0.4).abs() < 1e-6, "unexpected opacity {opacity}");

    // Capabilities and help metadata.
    let caps = h.ok_unscoped(&sv(&["capabilities", "project.patch.apply", "--json"]));
    assert_eq!(caps.as_array().expect("caps array").len(), 1);
    let entry = &caps[0];
    assert_eq!(entry["command"], "project.patch.apply");
    assert_eq!(entry["implemented"], true);
    assert_eq!(entry["requires_session"], true);
    assert_eq!(entry["mutating"], true);
    let flags = entry["flags"].as_array().expect("flags");
    let file_flag = flags
        .iter()
        .find(|flag| flag["name"] == "file")
        .expect("file positional metadata");
    assert_eq!(file_flag["positional"], true);
    assert_eq!(file_flag["required"], true);
    assert_eq!(file_flag["takes_value"], true);
    let dry_flag = flags
        .iter()
        .find(|flag| flag["long"] == "dry-run")
        .expect("dry-run metadata");
    assert_eq!(dry_flag["takes_value"], false);
    let expected_flag = flags
        .iter()
        .find(|flag| flag["long"] == "expected-revision")
        .expect("expected-revision metadata");
    assert_eq!(expected_flag["takes_value"], true);
    assert!(expected_flag["help"]
        .as_str()
        .is_some_and(|help| help.contains("stale_revision")));
    assert!(flags.iter().any(|flag| flag["long"] == "project"));
    let help = h
        .session
        .command()
        .args(["project", "patch", "apply", "--help"])
        .output()
        .expect("patch help");
    assert!(help.status.success(), "patch help failed");
    let help_text = format!(
        "{}{}",
        String::from_utf8_lossy(&help.stdout),
        String::from_utf8_lossy(&help.stderr)
    );
    for token in [
        "ninocut.patch/v1",
        "node.update",
        "node.create",
        "node.delete",
        "node.reparent",
        "--dry-run",
        "--expected-revision",
        "--project",
    ] {
        assert!(help_text.contains(token), "patch help missing {token}: {help_text}");
    }
}

#[test]
fn noop_apply_validates_without_rewriting_or_notifying_watcher() {
    let h = Harness::new("m37-patch-noop");
    let project = create_default_nodes(&h);
    let raw_before = std::fs::read(&project).expect("project bytes before");
    let revision = sha256_file(&project);
    let state_before = std::fs::read_to_string(h.state_path()).unwrap_or_default();
    let seq_before = h.state_seq();
    let empty = h.write_patch(
        "empty.json",
        &json!({"schema": "ninocut.patch/v1", "operations": []}),
    );
    let same_value = h.write_patch(
        "same.json",
        &json!({
            "schema": "ninocut.patch/v1",
            "operations": [
                {"op": "node.update", "id": "bg", "set": {"name": "bg"}}
            ]
        }),
    );
    for patch in [&empty, &same_value] {
        let dry = h.ok(&h.apply(patch, &project, &["--dry-run"]));
        assert_eq!(dry["applied"], false);
        assert_eq!(dry["dry_run"], true);
        assert_eq!(dry["changed"], false);
        assert_eq!(dry["changes"], json!([]));
        assert_eq!(dry["before"]["revision"], revision);
        assert_eq!(dry["after"]["revision"], revision);

        let applied = h.ok(&h.apply(patch, &project, &[]));
        assert_eq!(applied["applied"], true);
        assert_eq!(applied["dry_run"], false);
        assert_eq!(applied["changed"], false);
        assert_eq!(applied["changes"], json!([]));
        assert_eq!(applied["changed_nodes"], json!([]));
        assert_eq!(applied["before"]["revision"], revision);
        assert_eq!(applied["after"]["revision"], revision);
        assert_eq!(applied["before"]["scene_hash"], applied["after"]["scene_hash"]);
        assert_eq!(std::fs::read(&project).expect("project bytes after"), raw_before);
        assert_eq!(h.state_seq(), seq_before);
        std::thread::sleep(Duration::from_millis(300));
        assert_eq!(h.state_seq(), seq_before);
        assert_eq!(
            std::fs::read_to_string(h.state_path()).unwrap_or_default(),
            state_before
        );
    }
}
