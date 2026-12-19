//! M21 integration coverage: masks, gradients, vector paths, M19 effects,
//! generic-bool animation, timeline fades/track mixer fields, audio mixing,
//! and current-frame HTML export through strict folder-owned sessions.

mod common;

use std::f64::consts::TAU;
use std::path::{Path, PathBuf};
use std::process::Output;

use common::TestSession;
use serde_json::Value;

struct Harness {
    session: TestSession,
    root: PathBuf,
    plugins: PathBuf,
}

impl Harness {
    fn new(label: &str) -> Self {
        let session = TestSession::new(label);
        let root = session.root.clone();
        let plugins = root.join(".test-plugins");
        Self {
            session,
            root,
            plugins,
        }
    }

    fn raw(&self, args: &[String]) -> Output {
        self.session
            .command()
            .env("NINOCUT_PLUGIN_ROOT", &self.plugins)
            .args(args)
            .arg("--session-id")
            .arg(&self.session.id)
            .arg("--json")
            .output()
            .expect("run ninocut")
    }

    fn ok(&self, args: &[String]) -> Value {
        let output = self.raw(args);
        let value: Value = serde_json::from_slice(&output.stdout).unwrap_or_else(|error| {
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
        assert_eq!(value["schema"], "ninocut.cli/v1");
        assert_eq!(value["ok"], true, "unexpected failure envelope: {value}");
        value["data"].clone()
    }

    fn err(&self, args: &[String], expected_code: &str) -> Value {
        let output = self.raw(args);
        let value: Value = serde_json::from_slice(&output.stdout).unwrap_or_else(|error| {
            panic!(
                "invalid JSON stdout: {error}\nargs: {args:?}\nstdout: {}\nstderr: {}",
                String::from_utf8_lossy(&output.stdout),
                String::from_utf8_lossy(&output.stderr)
            )
        });
        assert!(
            !output.status.success(),
            "command unexpectedly succeeded: {args:?}\n{value}"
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
        let args = vec!["project".to_owned(), "create".to_owned(), name.to_owned()];
        let data = self.ok(&args);
        PathBuf::from(data["project"].as_str().expect("project path"))
    }
}

fn sv(items: &[&str]) -> Vec<String> {
    items.iter().map(|item| (*item).to_owned()).collect()
}

fn with_project(items: &[&str], project: &Path) -> Vec<String> {
    let mut args = sv(items);
    args.push("--project".to_owned());
    args.push(project.to_string_lossy().into_owned());
    args
}

fn assert_close(value: &Value, expected: f64) {
    let actual = value.as_f64().unwrap_or_else(|| panic!("expected number, got {value}"));
    assert!(
        (actual - expected).abs() < 0.001,
        "expected {expected}, got {actual}"
    );
}

fn write_tone_wav(path: &Path) {
    let rate = 48_000u32;
    let samples: Vec<i16> = (0..rate)
        .map(|frame| {
            let time = f64::from(frame) / f64::from(rate);
            let value = (TAU * 440.0 * time).sin() * 0.2;
            (value * f64::from(i16::MAX)).round() as i16
        })
        .collect();
    let audio = ninocut_codec::AudioBuffer::new(rate, 1, samples).expect("audio buffer");
    let bytes = ninocut_codec::encode_wav_pcm16(&audio).expect("encode tone");
    std::fs::write(path, bytes).expect("write tone");
}

#[test]
fn node_masks_add_update_list_show_remove_and_errors() {
    let harness = Harness::new("masks");
    let project = harness.project("Masks");
    harness.ok(&with_project(
        &[
            "node", "create", "--kind", "rect", "--id", "card", "--size", "100,100", "--fill",
            "#ffffff",
        ],
        &project,
    ));

    let rect = harness.ok(&with_project(
        &[
            "node", "mask", "add", "card", "--id", "focus", "--name", "Focus", "--shape",
            "rect", "--x", "10", "--y", "20", "--width", "30", "--height", "40",
            "--corner-radius", "4", "--position", "1,2,0", "--rotation", "0,0,15", "--scale",
            "1,1,1", "--anchor", "0.5,0.5", "--feather", "2", "--invert", "false", "--opacity",
            "0.8", "--mode", "add",
        ],
        &project,
    ));
    assert_eq!(rect["node"], "card");
    assert_eq!(rect["id"], "focus");
    assert_eq!(rect["masks"], 1);
    assert_eq!(rect["mask"]["name"], "Focus");
    assert_eq!(rect["mask"]["enabled"], true);
    assert_eq!(rect["mask"]["shape"]["type"], "rect");
    assert_eq!(rect["mask"]["shape"]["x"], 10.0);
    assert_eq!(rect["mask"]["shape"]["width"], 30.0);
    assert_eq!(rect["mask"]["shape"]["corner_radius"], 4.0);
    assert_eq!(rect["mask"]["transform"]["position"]["x"], 1.0);
    assert_eq!(rect["mask"]["transform"]["rotation"]["z"], 15.0);
    assert_eq!(rect["mask"]["transform"]["anchor"]["x"], 0.5);
    assert_eq!(rect["mask"]["feather"], 2.0);
    assert_eq!(rect["mask"]["invert"], false);
    assert_close(&rect["mask"]["opacity"], 0.8);
    assert_eq!(rect["mask"]["mode"], "add");

    harness.ok(&with_project(
        &[
            "node", "mask", "add", "card", "--id", "soft", "--shape", "ellipse", "--center",
            "50,50", "--radii", "20,10", "--mode", "subtract",
        ],
        &project,
    ));
    harness.ok(&with_project(
        &[
            "node", "mask", "add", "card", "--id", "poly", "--shape", "polygon", "--points",
            "[[0,0],[40,0],[20,30]]", "--mode", "intersect",
        ],
        &project,
    ));
    harness.ok(&with_project(
        &[
            "node", "mask", "add", "card", "--id", "jsonrect", "--shape-json",
            "{\"type\":\"rect\",\"x\":0,\"y\":0,\"width\":10,\"height\":10}",
        ],
        &project,
    ));
    let listed = harness.ok(&with_project(&["node", "mask", "list", "card"], &project));
    assert_eq!(listed["count"], 4);
    assert_eq!(listed["masks"][1]["shape"]["type"], "ellipse");
    assert_eq!(listed["masks"][1]["shape"]["center"]["x"], 50.0);
    assert_eq!(listed["masks"][2]["shape"]["points"].as_array().unwrap().len(), 3);
    assert_eq!(listed["masks"][2]["mode"], "intersect");
    let shown = harness.ok(&with_project(&["node", "show", "card"], &project));
    assert_eq!(shown["masks"].as_array().unwrap().len(), 4);
    assert_eq!(shown["node"]["masks"].as_array().unwrap().len(), 4);
    assert_eq!(shown["bounds"]["mask_count"], 4);
    let bounds = harness.ok(&with_project(&["node", "bounds", "card"], &project));
    assert_eq!(bounds["mask_count"], 4);

    let updated = harness.ok(&with_project(
        &[
            "node", "mask", "update", "card", "--id", "focus", "--name", "Focused",
            "--enabled", "false", "--width", "50", "--feather", "3", "--opacity", "0.5",
            "--invert", "true", "--mode", "subtract", "--position", "5,6,0",
        ],
        &project,
    ));
    assert_eq!(updated["mask"]["name"], "Focused");
    assert_eq!(updated["mask"]["enabled"], false);
    assert_eq!(updated["mask"]["shape"]["width"], 50.0);
    assert_eq!(updated["mask"]["shape"]["height"], 40.0);
    assert_eq!(updated["mask"]["feather"], 3.0);
    assert_eq!(updated["mask"]["opacity"], 0.5);
    assert_eq!(updated["mask"]["invert"], true);
    assert_eq!(updated["mask"]["mode"], "subtract");
    assert_eq!(updated["mask"]["transform"]["position"]["x"], 5.0);

    let updated_ellipse = harness.ok(&with_project(
        &[
            "node", "mask", "update", "card", "--id", "soft", "--center", "30,40", "--radii",
            "15,5",
        ],
        &project,
    ));
    assert_eq!(updated_ellipse["mask"]["shape"]["center"]["x"], 30.0);
    assert_eq!(updated_ellipse["mask"]["shape"]["radii"]["x"], 15.0);
    let updated_poly = harness.ok(&with_project(
        &[
            "node", "mask", "update", "card", "--id", "poly", "--points", "0,0;10,0;5,10",
        ],
        &project,
    ));
    assert_eq!(updated_poly["mask"]["shape"]["points"].as_array().unwrap().len(), 3);
    let replaced = harness.ok(&with_project(
        &[
            "node", "mask", "update", "card", "--id", "jsonrect", "--shape", "polygon",
            "--points", "[{\"x\":0,\"y\":0},{\"x\":4,\"y\":0},{\"x\":2,\"y\":3}]",
        ],
        &project,
    ));
    assert_eq!(replaced["mask"]["shape"]["type"], "polygon");

    harness.err(
        &with_project(
            &[
                "node", "mask", "add", "card", "--id", "focus", "--shape", "rect", "--width",
                "10", "--height", "10",
            ],
            &project,
        ),
        "invalid_state",
    );
    harness.err(
        &with_project(&["node", "mask", "add", "card", "--id", "missing"], &project),
        "invalid_argument",
    );
    harness.err(
        &with_project(
            &[
                "node", "mask", "add", "card", "--id", "badpoly", "--shape", "polygon",
                "--points", "0,0;10,0",
            ],
            &project,
        ),
        "invalid_argument",
    );
    harness.err(
        &with_project(
            &[
                "node", "mask", "add", "card", "--id", "neg", "--shape", "rect", "--width",
                "-1", "--height", "10",
            ],
            &project,
        ),
        "invalid_argument",
    );
    harness.err(
        &with_project(
            &[
                "node", "mask", "add", "card", "--id", "badop", "--shape", "rect", "--width",
                "10", "--height", "10", "--opacity", "2",
            ],
            &project,
        ),
        "invalid_argument",
    );
    harness.err(
        &with_project(
            &[
                "node", "mask", "add", "card", "--id", "badmode", "--shape", "rect", "--width",
                "10", "--height", "10", "--mode", "multiply",
            ],
            &project,
        ),
        "invalid_argument",
    );
    harness.err(
        &with_project(
            &[
                "node", "mask", "add", "missing", "--id", "m", "--shape", "rect", "--width",
                "10", "--height", "10",
            ],
            &project,
        ),
        "not_found",
    );
    harness.err(
        &with_project(
            &[
                "node", "mask", "update", "card", "--id", "missing", "--name", "x",
            ],
            &project,
        ),
        "not_found",
    );
    harness.err(
        &with_project(&["node", "mask", "update", "card", "--id", "focus"], &project),
        "invalid_argument",
    );
    harness.err(
        &with_project(&["node", "mask", "remove", "card", "--id", "missing"], &project),
        "not_found",
    );
    let removed = harness.ok(&with_project(
        &["node", "mask", "remove", "card", "--id", "soft"],
        &project,
    ));
    assert_eq!(removed["id"], "soft");
    assert_eq!(removed["removed"]["shape"]["type"], "ellipse");
    assert_eq!(removed["masks"], 3);
    let loaded = ninocut_engine::Project::load(&project).expect("reload masks");
    loaded.validate().expect("valid masks");
    assert_eq!(
        loaded
            .scene
            .node(&ninocut_core::NodeId::new("card").unwrap())
            .unwrap()
            .masks
            .len(),
        3
    );
}

#[test]
fn gradients_fill_stroke_flags_json_and_mutual_exclusion() {
    let harness = Harness::new("gradients");
    let project = harness.project("Gradients");
    harness.ok(&with_project(
        &[
            "node", "create", "--kind", "rect", "--id", "card", "--size", "100,80", "--fill",
            "#112233", "--stroke-color", "#ffffff", "--stroke-width", "2",
        ],
        &project,
    ));
    let updated = harness.ok(&with_project(
        &[
            "node", "update", "card", "--clear-fill", "--clear-stroke",
            "--fill-gradient-kind", "linear", "--fill-gradient-angle", "90",
            "--fill-gradient-stop", "#ff0000@0", "--fill-gradient-stop", "#0000ff@1",
            "--stroke-gradient-kind", "radial", "--stroke-gradient-shape", "ellipse",
            "--stroke-gradient-center", "10,20", "--stroke-gradient-width", "3",
            "--stroke-gradient-stop", "#00ff00@0", "--stroke-gradient-stop", "#000000@1",
        ],
        &project,
    ));
    let material = &updated["node"]["material"];
    assert!(material["fill"].is_null());
    assert!(material["stroke"].is_null());
    assert_eq!(material["fill_gradient"]["kind"], "linear");
    assert_eq!(material["fill_gradient"]["angle_deg"], 90.0);
    assert_eq!(material["fill_gradient"]["stops"].as_array().unwrap().len(), 2);
    assert_eq!(material["fill_gradient"]["stops"][0]["position"], 0.0);
    assert!((material["fill_gradient"]["stops"][0]["color"]["r"].as_f64().unwrap() - 1.0).abs() < 0.001);
    assert_eq!(material["stroke_gradient"]["width"], 3.0);
    assert_eq!(material["stroke_gradient"]["gradient"]["kind"], "radial");
    assert_eq!(material["stroke_gradient"]["gradient"]["shape"], "ellipse");
    assert_eq!(material["stroke_gradient"]["gradient"]["center"]["x"], 10.0);
    let shown = harness.ok(&with_project(&["node", "show", "card"], &project));
    assert_eq!(shown["node"]["material"]["fill_gradient"]["kind"], "linear");
    let listed = harness.ok(&with_project(&["node", "list"], &project));
    assert_eq!(listed["nodes"][0]["material"]["stroke_gradient"]["width"], 3.0);

    let json_update = harness.ok(&with_project(
        &[
            "node", "update", "card", "--fill-gradient",
            "{\"kind\":\"radial\",\"shape\":\"circle\",\"center\":[5,6],\"stops\":[{\"color\":\"#00ff00\",\"position\":0},{\"color\":\"#0000ff\",\"position\":1}]}",
            "--stroke-gradient",
            "{\"width\":4,\"gradient\":{\"kind\":\"linear\",\"angle_deg\":45,\"stops\":[{\"color\":\"#ff0000\",\"position\":0},{\"color\":\"#ffffff\",\"position\":1}]}}",
        ],
        &project,
    ));
    assert_eq!(json_update["node"]["material"]["fill_gradient"]["kind"], "radial");
    assert_eq!(json_update["node"]["material"]["fill_gradient"]["center"]["y"], 6.0);
    assert_eq!(json_update["node"]["material"]["stroke_gradient"]["width"], 4.0);
    assert_eq!(json_update["node"]["material"]["stroke_gradient"]["gradient"]["angle_deg"], 45.0);

    harness.err(
        &with_project(
            &[
                "node", "create", "--kind", "rect", "--id", "bad", "--size", "10,10",
                "--fill", "#ffffff", "--fill-gradient-kind", "linear", "--fill-gradient-stop",
                "#ff0000@0", "--fill-gradient-stop", "#0000ff@1",
            ],
            &project,
        ),
        "invalid_argument",
    );
    harness.err(
        &with_project(
            &[
                "node", "create", "--kind", "rect", "--id", "bad2", "--size", "10,10",
                "--stroke-color", "#ffffff", "--stroke-width", "1", "--stroke-gradient-width",
                "2", "--stroke-gradient-kind", "linear", "--stroke-gradient-stop", "#ff0000@0",
                "--stroke-gradient-stop", "#0000ff@1",
            ],
            &project,
        ),
        "invalid_argument",
    );
    let auto_solid = harness.ok(&with_project(
        &["node", "update", "card", "--fill", "#ffffff"],
        &project,
    ));
    assert!(auto_solid["node"]["material"]["fill_gradient"].is_null());
    assert!(!auto_solid["node"]["material"]["fill"].is_null());
    let swapped = harness.ok(&with_project(
        &["node", "update", "card", "--fill", "#ffffff", "--clear-fill-gradient"],
        &project,
    ));
    assert!(swapped["node"]["material"]["fill_gradient"].is_null());
    assert!(!swapped["node"]["material"]["fill"].is_null());
    let auto_gradient = harness.ok(&with_project(
        &[
            "node", "update", "card", "--fill-gradient-kind", "linear",
            "--fill-gradient-stop", "#ff0000@0", "--fill-gradient-stop", "#0000ff@1",
        ],
        &project,
    ));
    assert!(auto_gradient["node"]["material"]["fill"].is_null());
    assert_eq!(auto_gradient["node"]["material"]["fill_gradient"]["kind"], "linear");
    let swapped_back = harness.ok(&with_project(
        &[
            "node", "update", "card", "--clear-fill", "--fill-gradient-kind", "linear",
            "--fill-gradient-stop", "#ff0000@0", "--fill-gradient-stop", "#0000ff@1",
        ],
        &project,
    ));
    assert!(swapped_back["node"]["material"]["fill"].is_null());
    assert_eq!(swapped_back["node"]["material"]["fill_gradient"]["kind"], "linear");
    let stroke_swapped = harness.ok(&with_project(
        &[
            "node", "update", "card", "--clear-stroke-gradient", "--stroke-color", "#ffffff",
            "--stroke-width", "1",
        ],
        &project,
    ));
    assert!(stroke_swapped["node"]["material"]["stroke_gradient"].is_null());
    assert_eq!(stroke_swapped["node"]["material"]["stroke"]["width"], 1.0);

    harness.err(
        &with_project(
            &["node", "update", "card", "--fill-gradient", "not json"],
            &project,
        ),
        "invalid_argument",
    );
    harness.err(
        &with_project(
            &[
                "node", "update", "card", "--clear-fill", "--fill-gradient-kind", "linear",
                "--fill-gradient-stop", "#ff0000@0",
            ],
            &project,
        ),
        "invalid_argument",
    );
    harness.err(
        &with_project(
            &[
                "node", "update", "card", "--clear-fill", "--fill-gradient-kind", "linear",
                "--fill-gradient-stop", "#ff0000@0.8", "--fill-gradient-stop", "#0000ff@0.2",
            ],
            &project,
        ),
        "invalid_argument",
    );
    harness.err(
        &with_project(
            &[
                "node", "update", "card", "--clear-fill", "--fill-gradient-kind", "spiral",
                "--fill-gradient-stop", "#ff0000@0", "--fill-gradient-stop", "#0000ff@1",
            ],
            &project,
        ),
        "invalid_argument",
    );
    harness.err(
        &with_project(
            &[
                "node", "update", "card", "--clear-fill", "--fill-gradient-kind", "radial",
                "--fill-gradient-angle", "30", "--fill-gradient-stop", "#ff0000@0",
                "--fill-gradient-stop", "#0000ff@1",
            ],
            &project,
        ),
        "invalid_argument",
    );
    harness.err(
        &with_project(
            &["node", "update", "card", "--fill-gradient-kind", "linear"],
            &project,
        ),
        "invalid_argument",
    );
}

#[test]
fn path_nodes_create_update_bounds_and_commands_file() {
    let harness = Harness::new("paths");
    let project = harness.project("Paths");
    let triangle = r#"[{"cmd":"move_to","to":{"x":0,"y":0}},{"cmd":"line_to","to":{"x":40,"y":0}},{"cmd":"line_to","to":{"x":20,"y":30}},{"cmd":"close"}]"#;
    let created = harness.ok(&with_project(
        &[
            "node", "create", "--kind", "path", "--id", "tri", "--commands", triangle,
            "--closed", "true", "--fill-rule", "nonzero", "--fill", "#ffffff",
        ],
        &project,
    ));
    assert_eq!(created["node"]["kind"], "path");
    assert_eq!(created["node"]["commands"].as_array().unwrap().len(), 4);
    assert_eq!(created["node"]["closed"], true);
    assert_eq!(created["node"]["fill_rule"], "non_zero");
    let bounds = harness.ok(&with_project(&["node", "bounds", "tri"], &project));
    assert_eq!(bounds["kind"], "path");
    assert_eq!(bounds["local_bounds"]["x"], 0.0);
    assert_eq!(bounds["local_bounds"]["y"], 0.0);
    assert_eq!(bounds["local_bounds"]["width"], 40.0);
    assert_eq!(bounds["local_bounds"]["height"], 30.0);
    assert_eq!(bounds["world_bounds"]["width"], 40.0);
    let shown = harness.ok(&with_project(&["node", "show", "tri"], &project));
    assert_eq!(shown["node"]["commands"].as_array().unwrap().len(), 4);

    let curve_commands = r#"[{"cmd":"move_to","to":[0,0]},{"cmd":"cubic_to","control1":{"x":0,"y":10},"control2":[10,10],"to":[10,0]}]"#;
    let file = harness.root.join("path-commands.json");
    std::fs::write(&file, curve_commands).unwrap();
    let curved = harness.ok(&with_project(
        &[
            "node", "create", "--kind", "path", "--id", "curve", "--commands-file",
            file.to_str().unwrap(), "--stroke-color", "#ffffff", "--stroke-width", "2",
        ],
        &project,
    ));
    assert_eq!(curved["node"]["commands"].as_array().unwrap().len(), 2);
    assert_eq!(curved["node"]["closed"], false);

    let star = r#"[{"cmd":"move_to","to":{"x":0,"y":-20}},{"cmd":"line_to","to":{"x":6,"y":-6}},{"cmd":"line_to","to":{"x":20,"y":0}},{"cmd":"line_to","to":{"x":6,"y":6}},{"cmd":"line_to","to":{"x":0,"y":20}},{"cmd":"line_to","to":{"x":-6,"y":6}},{"cmd":"line_to","to":{"x":-20,"y":0}},{"cmd":"line_to","to":{"x":-6,"y":-6}},{"cmd":"close"}]"#;
    let updated = harness.ok(&with_project(
        &[
            "node", "update", "tri", "--commands", star, "--fill-rule", "even_odd",
        ],
        &project,
    ));
    assert_eq!(updated["node"]["commands"].as_array().unwrap().len(), 9);
    assert_eq!(updated["node"]["fill_rule"], "even_odd");
    let star_bounds = harness.ok(&with_project(&["node", "bounds", "tri"], &project));
    assert_eq!(star_bounds["local_bounds"]["x"], -20.0);
    assert_eq!(star_bounds["local_bounds"]["y"], -20.0);
    assert_eq!(star_bounds["local_bounds"]["width"], 40.0);
    assert_eq!(star_bounds["local_bounds"]["height"], 40.0);
    harness.ok(&with_project(
        &["node", "update", "tri", "--closed", "false"],
        &project,
    ));
    harness.err(
        &with_project(
            &["node", "update", "tri", "--commands", "[]", "--closed", "true"],
            &project,
        ),
        "invalid_argument",
    );

    let outside = common::unique_root("path-outside");
    let outside_file = outside.join("commands.json");
    std::fs::write(&outside_file, triangle).unwrap();
    harness.err(
        &with_project(
            &[
                "node", "create", "--kind", "path", "--id", "escape", "--commands-file",
                outside_file.to_str().unwrap(),
            ],
            &project,
        ),
        "invalid_state",
    );
    let _ = std::fs::remove_dir_all(&outside);
    harness.err(
        &with_project(
            &[
                "node", "create", "--kind", "path", "--id", "missingfile", "--commands-file",
                harness.root.join("missing.json").to_str().unwrap(),
            ],
            &project,
        ),
        "not_found",
    );
    harness.err(
        &with_project(
            &["node", "create", "--kind", "path", "--id", "nocmd"],
            &project,
        ),
        "invalid_argument",
    );
    let wrong_size = harness.err(
        &with_project(
            &[
                "node", "create", "--kind", "path", "--id", "sized", "--size", "200,200",
                "--commands", triangle,
            ],
            &project,
        ),
        "invalid_argument",
    );
    let wrong_size_message = wrong_size["error"]["message"].as_str().unwrap_or_default();
    assert!(
        wrong_size_message.contains("path nodes"),
        "path --size error must name path nodes: {wrong_size_message}"
    );
    assert!(
        !wrong_size_message.contains("group nodes"),
        "path --size error must not mention group nodes: {wrong_size_message}"
    );
    let wrong_clear_size = harness.err(
        &with_project(&["node", "update", "tri", "--clear-size"], &project),
        "invalid_argument",
    );
    let wrong_clear_message = wrong_clear_size["error"]["message"].as_str().unwrap_or_default();
    assert!(
        wrong_clear_message.contains("path nodes"),
        "path --clear-size error must name path nodes: {wrong_clear_message}"
    );
    harness.err(
        &with_project(
            &[
                "node", "create", "--kind", "path", "--id", "badjson", "--commands", "{",
            ],
            &project,
        ),
        "invalid_argument",
    );
    harness.err(
        &with_project(
            &[
                "node", "create", "--kind", "path", "--id", "badstart", "--commands",
                r#"[{"cmd":"line_to","to":{"x":1,"y":1}}]"#,
            ],
            &project,
        ),
        "invalid_argument",
    );
    harness.err(
        &with_project(
            &[
                "node", "create", "--kind", "path", "--id", "afterclose", "--commands",
                r#"[{"cmd":"move_to","to":{"x":0,"y":0}},{"cmd":"line_to","to":{"x":1,"y":1}},{"cmd":"close"},{"cmd":"line_to","to":{"x":2,"y":2}}]"#,
            ],
            &project,
        ),
        "invalid_argument",
    );
    harness.err(
        &with_project(
            &[
                "node", "create", "--kind", "path", "--id", "unknowncmd", "--commands",
                r#"[{"cmd":"spin_to","to":{"x":0,"y":0}}]"#,
            ],
            &project,
        ),
        "invalid_argument",
    );
    harness.err(
        &with_project(
            &[
                "node", "create", "--kind", "path", "--id", "badcubic", "--commands",
                r#"[{"cmd":"move_to","to":{"x":0,"y":0}},{"cmd":"cubic_to","control1":{"x":0,"y":0},"to":{"x":1,"y":1}}]"#,
            ],
            &project,
        ),
        "invalid_argument",
    );
    harness.err(
        &with_project(
            &["node", "create", "--kind", "rect", "--id", "r", "--size", "1,1", "--closed", "true"],
            &project,
        ),
        "invalid_argument",
    );
    harness.err(
        &with_project(
            &[
                "node", "update", "tri", "--commands", triangle, "--commands-file",
                file.to_str().unwrap(),
            ],
            &project,
        ),
        "invalid_argument",
    );
    harness.err(
        &with_project(
            &["node", "update", "tri", "--fill-rule", "winding"],
            &project,
        ),
        "invalid_argument",
    );
}

#[test]
fn effects_color_adjust_glow_and_list_roundtrip() {
    let harness = Harness::new("effects19");
    let project = harness.project("Effects");
    harness.ok(&with_project(
        &[
            "node", "create", "--kind", "rect", "--id", "card", "--size", "20,20", "--fill",
            "#ffffff",
        ],
        &project,
    ));
    let adjust = harness.ok(&with_project(
        &[
            "node", "effect", "add", "card", "--type", "color_adjust", "--brightness", "1.2",
            "--contrast", "0.9", "--saturation", "1.5",
        ],
        &project,
    ));
    assert_eq!(adjust["effect"]["type"], "color_adjust");
    assert_eq!(adjust["effect"]["source"], "html_parse");
    assert_close(&adjust["effect"]["brightness"], 1.2);
    assert_eq!(adjust["index"], 0);
    let glow = harness.ok(&with_project(
        &[
            "node", "effect", "add", "card", "--type", "glow", "--color", "#ffaa00",
            "--radius", "8", "--intensity", "2",
        ],
        &project,
    ));
    assert_eq!(glow["effect"]["type"], "glow");
    assert_eq!(glow["effect"]["radius"], 8.0);
    assert_eq!(glow["effect"]["intensity"], 2.0);
    let blur = harness.ok(&with_project(
        &["node", "effect", "add", "card", "--type", "blur", "--radius", "1"],
        &project,
    ));
    assert_eq!(blur["index"], 2);
    let shadow = harness.ok(&with_project(
        &[
            "node", "effect", "add", "card", "--type", "shadow", "--color", "#000000",
            "--offset", "1,2", "--blur", "3",
        ],
        &project,
    ));
    assert_eq!(shadow["index"], 3);
    let listed = harness.ok(&with_project(&["node", "effect", "list", "card"], &project));
    assert_eq!(listed["count"], 4);
    for effect in listed["effects"].as_array().expect("effects array") {
        assert_eq!(effect["source"], "html_parse");
    }
    let updated_adjust = harness.ok(&with_project(
        &[
            "node", "effect", "update", "card", "--index", "0", "--contrast", "1.1",
        ],
        &project,
    ));
    assert_close(&updated_adjust["effect"]["brightness"], 1.2);
    assert_close(&updated_adjust["effect"]["contrast"], 1.1);
    assert_close(&updated_adjust["effect"]["saturation"], 1.5);
    let updated_glow = harness.ok(&with_project(
        &["node", "effect", "update", "card", "--index", "1", "--intensity", "0.5"],
        &project,
    ));
    assert_eq!(updated_glow["effect"]["color"]["r"], 1.0);
    assert_eq!(updated_glow["effect"]["radius"], 8.0);
    assert_eq!(updated_glow["effect"]["intensity"], 0.5);
    let shown = harness.ok(&with_project(&["node", "show", "card"], &project));
    assert_eq!(shown["node"]["effects"].as_array().unwrap().len(), 4);
    let removed = harness.ok(&with_project(
        &["node", "effect", "remove", "card", "--index", "1"],
        &project,
    ));
    assert_eq!(removed["removed"]["type"], "glow");
    assert_eq!(removed["effects"], 3);

    harness.err(
        &with_project(
            &["node", "effect", "add", "card", "--type", "color_adjust"],
            &project,
        ),
        "invalid_argument",
    );
    harness.err(
        &with_project(
            &["node", "effect", "add", "card", "--type", "color_adjust", "--brightness", "-1"],
            &project,
        ),
        "invalid_argument",
    );
    harness.err(
        &with_project(
            &["node", "effect", "add", "card", "--type", "glow", "--color", "#ffffff"],
            &project,
        ),
        "invalid_argument",
    );
    harness.err(
        &with_project(
            &[
                "node", "effect", "add", "card", "--type", "glow", "--color", "#ffffff",
                "--radius", "1", "--blur", "2",
            ],
            &project,
        ),
        "invalid_argument",
    );
    harness.err(
        &with_project(
            &["node", "effect", "add", "card", "--type", "color_adjust", "--radius", "2"],
            &project,
        ),
        "invalid_argument",
    );
    let wrong_type = harness.err(
        &with_project(
            &["node", "effect", "update", "card", "--index", "0", "--radius", "2"],
            &project,
        ),
        "invalid_argument",
    );
    let message = wrong_type["error"]["message"]
        .as_str()
        .expect("error message");
    assert!(
        message.contains("effect 0 on node `card` is color_adjust")
            && message.contains("--brightness, --contrast, and --saturation"),
        "wrong-type error must name index, actual type, and accepted flags: {message}"
    );
    let wrong_glow_on_blur = harness.err(
        &with_project(
            &["node", "effect", "update", "card", "--index", "1", "--intensity", "1"],
            &project,
        ),
        "invalid_argument",
    );
    let message = wrong_glow_on_blur["error"]["message"]
        .as_str()
        .expect("error message");
    assert!(
        message.contains("effect 1 on node `card` is blur")
            && message.contains("blur effects only accept --radius")
            && message.contains("node effect list card"),
        "misleading wrong-index update must name actual index/type and guidance: {message}"
    );
    let missing_index = harness.err(
        &with_project(
            &["node", "effect", "update", "card", "--index", "9", "--intensity", "1"],
            &project,
        ),
        "not_found",
    );
    let message = missing_index["error"]["message"]
        .as_str()
        .expect("error message");
    assert!(
        message.contains("effect index 9 does not exist on node `card`")
            && message.contains("3 effect(s)")
            && message.contains("0..=2"),
        "missing-index error must include count and valid range: {message}"
    );
    let no_fields = harness.err(
        &with_project(&["node", "effect", "update", "card", "--index", "1"], &project),
        "invalid_argument",
    );
    let message = no_fields["error"]["message"]
        .as_str()
        .expect("error message");
    assert!(
        message.contains("effect 1 on node `card` is blur")
            && message.contains("update requires at least one of --radius"),
        "no-field update error must name index, type, and accepted flags: {message}"
    );
    harness.err(
        &with_project(
            &["node", "effect", "add", "card", "--type", "sparkle", "--radius", "1"],
            &project,
        ),
        "invalid_argument",
    );
    let loaded = ninocut_engine::Project::load(&project).expect("reload effects");
    loaded.validate().expect("valid effects");
}

#[test]
fn animation_generic_bool_and_generic_m19_channels() {
    let harness = Harness::new("animation19");
    let project = harness.project("Animation19");
    harness.ok(&with_project(
        &[
            "node", "create", "--kind", "rect", "--id", "box", "--size", "10,10", "--fill",
            "#ffffff",
        ],
        &project,
    ));
    harness.ok(&with_project(
        &[
            "animation", "clip", "add", "box", "--id", "clip", "--duration-frames", "30",
        ],
        &project,
    ));
    let bool_channel = harness.ok(&with_project(
        &[
            "animation", "channel", "add", "box", "clip", "--path",
            "generic.bool:mask.focus.enabled", "--frame", "0", "--value", "false", "--easing",
            "step",
        ],
        &project,
    ));
    assert_eq!(bool_channel["path"], "generic.bool:mask.focus.enabled");
    assert_eq!(bool_channel["channel"]["path"]["channel"], "generic_bool");
    assert_eq!(bool_channel["channel"]["path"]["name"], "mask.focus.enabled");
    assert_eq!(bool_channel["channel"]["path_text"], "generic.bool:mask.focus.enabled");
    assert_eq!(bool_channel["channel"]["keyframes"][0]["value"]["type"], "bool");
    assert_eq!(bool_channel["channel"]["keyframes"][0]["value"]["value"], false);
    let bool_keyframe = harness.ok(&with_project(
        &[
            "animation", "keyframe", "add", "box", "clip", "--path",
            "generic_bool:mask.focus.enabled", "--frame", "10", "--value", "true",
        ],
        &project,
    ));
    assert_eq!(bool_keyframe["path"], "generic.bool:mask.focus.enabled");
    assert_eq!(bool_keyframe["keyframe"]["value"]["value"], true);
    let updated_bool = harness.ok(&with_project(
        &[
            "animation", "keyframe", "update", "box", "clip", "--path",
            "generic.bool:mask.focus.enabled", "--frame", "0", "--value", "true",
        ],
        &project,
    ));
    assert_eq!(updated_bool["keyframe"]["value"]["value"], true);
    let named_channels: &[(&str, &str)] = &[
        ("generic.scalar:mask.focus.opacity", "0.5"),
        ("generic.scalar:mask.focus.feather", "2"),
        ("generic.scalar:gradient.angle", "45"),
        ("generic.color:gradient.stop.0.color", "#ff0000"),
        ("generic.scalar:gradient.stop.0.position", "0"),
        ("generic.scalar:stroke.gradient.angle", "90"),
        ("generic.color:stroke.gradient.stop.0.color", "#00ff00"),
        ("generic.scalar:stroke.gradient.stop.0.position", "1"),
        ("generic.scalar:effect.0.radius", "4"),
        ("generic.color:effect.0.color", "#ffffff"),
        ("generic.scalar:effect.0.intensity", "1"),
        ("generic.scalar:effect.0.offset_x", "2"),
        ("generic.scalar:effect.0.offset_y", "3"),
        ("generic.scalar:effect.0.brightness", "1.1"),
        ("generic.scalar:effect.0.contrast", "1.2"),
        ("generic.scalar:effect.0.saturation", "1.3"),
        (
            "generic.transform:mask.focus.transform",
            "{\"position\":{\"x\":1,\"y\":2,\"z\":0}}",
        ),
    ];
    for (path, value) in named_channels {
        let added = harness.ok(&with_project(
            &[
                "animation", "channel", "add", "box", "clip", "--path", path, "--frame", "0",
                "--value", value,
            ],
            &project,
        ));
        assert_eq!(added["path"], *path);
    }
    let keyframes = harness.ok(&with_project(
        &["animation", "keyframe", "list", "box", "clip"],
        &project,
    ));
    assert_eq!(keyframes["channels"].as_array().unwrap().len(), 18);
    harness.err(
        &with_project(
            &[
                "animation", "keyframe", "update", "box", "clip", "--path",
                "generic.bool:mask.focus.enabled", "--frame", "0", "--value", "notabool",
            ],
            &project,
        ),
        "invalid_argument",
    );
    harness.err(
        &with_project(
            &[
                "animation", "channel", "add", "box", "clip", "--path",
                "generic.bool:bad name", "--frame", "0", "--value", "true",
            ],
            &project,
        ),
        "invalid_argument",
    );
    let loaded = ninocut_engine::Project::load(&project).expect("reload animation");
    loaded.validate().expect("valid animation");
    let clips = loaded
        .scene
        .animations_for(&ninocut_core::NodeId::new("box").unwrap());
    assert_eq!(clips.len(), 1);
    assert_eq!(clips[0].channels.len(), 18);
}

#[test]
fn animation_typed_effect_paths_map_to_generic_channels() {
    let harness = Harness::new("animation-effect-paths");
    let project = harness.project("EffectPaths");
    harness.ok(&with_project(
        &[
            "node", "create", "--kind", "rect", "--id", "box", "--size", "20,20",
        ],
        &project,
    ));
    harness.ok(&with_project(
        &[
            "node", "effect", "add", "box", "--type", "blur", "--radius", "1",
        ],
        &project,
    ));
    harness.ok(&with_project(
        &[
            "node", "effect", "add", "box", "--type", "glow", "--color", "#000000",
            "--radius", "2", "--intensity", "1",
        ],
        &project,
    ));
    harness.ok(&with_project(
        &[
            "node", "effect", "add", "box", "--type", "shadow", "--color", "#000000",
            "--offset", "0,0", "--blur", "1",
        ],
        &project,
    ));
    harness.ok(&with_project(
        &[
            "node", "effect", "add", "box", "--type", "color_adjust", "--brightness", "1",
        ],
        &project,
    ));
    harness.ok(&with_project(
        &[
            "animation", "clip", "add", "box", "--id", "anim", "--duration-frames", "30",
        ],
        &project,
    ));

    let cases = [
        ("effect.0.radius", "generic.scalar:effect.0.radius", "0", "scalar"),
        ("effect.1.radius", "generic.scalar:effect.1.radius", "2", "scalar"),
        ("effect.1.intensity", "generic.scalar:effect.1.intensity", "1", "scalar"),
        ("effect.1.color", "generic.color:effect.1.color", "#ff0000", "color"),
        ("effect.2.blur", "generic.scalar:effect.2.blur", "3", "scalar"),
        ("effect.2.offset_x", "generic.scalar:effect.2.offset_x", "2", "scalar"),
        ("effect.2.offset_y", "generic.scalar:effect.2.offset_y", "-3", "scalar"),
        ("effect.2.color", "generic.color:effect.2.color", "#00ff00", "color"),
        ("effect.3.brightness", "generic.scalar:effect.3.brightness", "1.1", "scalar"),
        ("effect.3.contrast", "generic.scalar:effect.3.contrast", "1.2", "scalar"),
        ("effect.3.saturation", "generic.scalar:effect.3.saturation", "1.3", "scalar"),
    ];
    for (typed, generic, value, kind) in cases {
        let added = harness.ok(&with_project(
            &[
                "animation", "channel", "add", "box", "anim", "--path", typed, "--frame",
                "0", "--value", value,
            ],
            &project,
        ));
        assert_eq!(added["path"], generic, "typed path {typed}");
        assert_eq!(added["channel"]["path_text"], generic);
        if kind == "scalar" {
            assert_eq!(added["channel"]["path"]["channel"], "generic_scalar");
        } else {
            assert_eq!(added["channel"]["path"]["channel"], "generic_color");
        }
        let keyframe = harness.ok(&with_project(
            &[
                "animation", "keyframe", "add", "box", "anim", "--path", typed, "--frame",
                "10", "--value", value,
            ],
            &project,
        ));
        assert_eq!(keyframe["path"], generic);
        let evaluated = harness.ok(&with_project(
            &[
                "animation", "evaluate", "box", "--clip", "anim", "--path", typed,
                "--frame", "10",
            ],
            &project,
        ));
        assert_eq!(evaluated["path"], generic);
        assert!(
            evaluated["values"].get(generic).is_some(),
            "evaluated values must use generic key {generic}: {evaluated}"
        );
    }
    // project.json persists generic property_path variants, not typed CLI aliases.
    let project_json: Value = serde_json::from_str(
        &std::fs::read_to_string(&project).expect("read project.json"),
    )
    .expect("project JSON");
    let channels = project_json["scene"]["animations"]["box"][0]["channels"]
        .as_array()
        .expect("project animation channels");
    assert_eq!(channels.len(), cases.len());
    assert!(
        channels.iter().any(|channel| {
            channel["path"]
                == serde_json::json!({"channel": "generic_scalar", "name": "effect.0.radius"})
        }),
        "project.json must store generic scalar property_path for effect.0.radius: {channels:?}"
    );
    assert!(
        channels.iter().any(|channel| {
            channel["path"]
                == serde_json::json!({"channel": "generic_color", "name": "effect.1.color"})
        }),
        "project.json must store generic color property_path for effect.1.color: {channels:?}"
    );
    let keyframe_update = harness.ok(&with_project(
        &[
            "animation", "keyframe", "update", "box", "anim", "--path", "effect.0.radius",
            "--frame", "0", "--value", "5",
        ],
        &project,
    ));
    assert_eq!(keyframe_update["path"], "generic.scalar:effect.0.radius");
    let listed = harness.ok(&with_project(
        &[
            "animation", "keyframe", "list", "box", "anim", "--path", "effect.0.radius",
        ],
        &project,
    ));
    assert_eq!(listed["path"], "generic.scalar:effect.0.radius");
    assert_eq!(listed["channels"].as_array().unwrap().len(), 1);
    let removed = harness.ok(&with_project(
        &[
            "animation", "channel", "remove", "box", "anim", "--path", "effect.0.radius",
        ],
        &project,
    ));
    assert_eq!(removed["path"], "generic.scalar:effect.0.radius");

    let shown = harness.ok(&with_project(
        &["animation", "clip", "show", "box", "anim"],
        &project,
    ));
    let mut imported_clip = shown["clip"].clone();
    imported_clip["id"] = serde_json::json!("imported");
    let import_file = harness.root.join("imported-clip.json");
    std::fs::write(
        &import_file,
        serde_json::to_vec_pretty(&imported_clip).expect("serialize clip"),
    )
    .expect("write clip");
    let import_path = import_file.to_string_lossy().into_owned();
    let imported = harness.ok(&with_project(
        &[
            "animation", "clip", "import", "box", "--file", import_path.as_str(),
        ],
        &project,
    ));
    assert_eq!(imported["id"], "imported");
    let imported_eval = harness.ok(&with_project(
        &[
            "animation", "evaluate", "box", "--clip", "imported", "--path",
            "effect.1.color", "--frame", "10",
        ],
        &project,
    ));
    assert_eq!(imported_eval["path"], "generic.color:effect.1.color");
    assert!(imported_eval["values"]
        .get("generic.color:effect.1.color")
        .is_some());

    for invalid in [
        "effect.0",
        "effect..radius",
        "effect.x.radius",
        "effect.0.unknown",
        "effect.0.radius.extra",
    ] {
        let failure = harness.err(
            &with_project(
                &[
                    "animation", "channel", "add", "box", "anim", "--path", invalid,
                    "--frame", "20", "--value", "1",
                ],
                &project,
            ),
            "invalid_argument",
        );
        let message = failure["error"]["message"].as_str().expect("error message");
        assert!(message.contains("effect.<index>.radius"), "{message}");
        assert!(message.contains("effect.<index>.color"), "{message}");
    }
    harness.err(
        &with_project(
            &[
                "animation", "channel", "add", "box", "anim", "--path", "effect.1.color",
                "--frame", "20", "--value", "not-a-color",
            ],
            &project,
        ),
        "invalid_argument",
    );
}

#[test]
fn node_effect_rejects_non_adjustment_groups_and_materialized_html() {
    let harness = Harness::new("effect-targets");
    let project = harness.project("EffectTargets");
    harness.ok(&with_project(
        &[
            "node", "create", "--kind", "group", "--id", "grp",
        ],
        &project,
    ));
    let error = harness.err(
        &with_project(
            &[
                "node", "effect", "add", "grp", "--type", "blur", "--radius", "2",
            ],
            &project,
        ),
        "invalid_argument",
    );
    assert!(error["error"]["message"]
        .as_str()
        .unwrap()
        .contains("non-adjustment group"));
    let error = harness.err(
        &with_project(
            &[
                "node", "effect", "update", "grp", "--index", "0", "--radius", "2",
            ],
            &project,
        ),
        "invalid_argument",
    );
    assert!(error["error"]["message"]
        .as_str()
        .unwrap()
        .contains("non-adjustment group"));
    harness.ok(&with_project(
        &["node", "update", "grp", "--adjustment", "true"],
        &project,
    ));
    harness.ok(&with_project(
        &[
            "node", "effect", "add", "grp", "--type", "blur", "--radius", "2",
        ],
        &project,
    ));
    harness.ok(&with_project(
        &[
            "node", "effect", "update", "grp", "--index", "0", "--radius", "3",
        ],
        &project,
    ));

    harness.ok(&with_project(
        &[
            "node", "create", "--kind", "html", "--id", "page", "--size", "32,32",
            "--markup", "<div id='card' style='width:16px;height:16px;background:#ff0000'></div>",
        ],
        &project,
    ));
    harness.ok(&with_project(
        &[
            "node", "effect", "add", "page", "--type", "blur", "--radius", "1",
        ],
        &project,
    ));
    harness.ok(&with_project(&["project", "materialize-html"], &project));
    let error = harness.err(
        &with_project(
            &[
                "node", "effect", "add", "page", "--type", "blur", "--radius", "1",
            ],
            &project,
        ),
        "invalid_argument",
    );
    assert!(error["error"]["message"]
        .as_str()
        .unwrap()
        .contains("materialized HTML"));
    let error = harness.err(
        &with_project(
            &[
                "node", "effect", "update", "page", "--index", "0", "--radius", "2",
            ],
            &project,
        ),
        "invalid_argument",
    );
    assert!(error["error"]["message"]
        .as_str()
        .unwrap()
        .contains("materialized HTML"));
}

#[test]
fn node_reparent_index_equal_to_target_length_appends() {
    let harness = Harness::new("reparent-append");
    let project = harness.project("ReparentAppend");
    harness.ok(&with_project(
        &[
            "node", "create", "--kind", "group", "--id", "target",
        ],
        &project,
    ));
    for id in ["a", "b"] {
        harness.ok(&with_project(
            &[
                "node", "create", "--kind", "rect", "--id", id, "--parent", "target",
                "--size", "4,4",
            ],
            &project,
        ));
    }
    harness.ok(&with_project(
        &[
            "node", "create", "--kind", "rect", "--id", "mover", "--size", "4,4",
        ],
        &project,
    ));
    let appended = harness.ok(&with_project(
        &[
            "node", "reparent", "mover", "--parent", "target", "--index", "2",
        ],
        &project,
    ));
    assert_eq!(appended["parent"], "target");
    assert_eq!(appended["index"], 2);
    let tree = harness.ok(&with_project(&["node", "tree", "--node", "target"], &project));
    let children: Vec<&str> = tree["tree"][0]["children"]
        .as_array()
        .unwrap()
        .iter()
        .map(|child| child["id"].as_str().unwrap())
        .collect();
    assert_eq!(children, vec!["a", "b", "mover"]);

    // Reparenting within the same parent accepts its pre-move sibling count
    // as append and clamps to the final position.
    let same_parent_append = harness.ok(&with_project(
        &[
            "node", "reparent", "mover", "--parent", "target", "--index", "3",
        ],
        &project,
    ));
    assert_eq!(same_parent_append["parent"], "target");
    let tree = harness.ok(&with_project(&["node", "tree", "--node", "target"], &project));
    let children: Vec<&str> = tree["tree"][0]["children"]
        .as_array()
        .unwrap()
        .iter()
        .map(|child| child["id"].as_str().unwrap())
        .collect();
    assert_eq!(children, vec!["a", "b", "mover"]);

    harness.ok(&with_project(&["node", "reparent", "mover", "--to-root"], &project));
    harness.ok(&with_project(
        &[
            "node", "create", "--kind", "rect", "--id", "other", "--size", "4,4",
        ],
        &project,
    ));
    let appended_root = harness.ok(&with_project(
        &[
            "node", "reparent", "mover", "--to-root", "--index", "3",
        ],
        &project,
    ));
    assert!(appended_root["parent"].is_null());
    assert_eq!(appended_root["index"], 3);
    let tree = harness.ok(&with_project(&["node", "tree"], &project));
    let roots: Vec<&str> = tree["tree"]
        .as_array()
        .unwrap()
        .iter()
        .map(|entry| entry["id"].as_str().unwrap())
        .collect();
    assert_eq!(roots, vec!["target", "other", "mover"]);

    let error = harness.err(
        &with_project(
            &[
                "node", "reparent", "mover", "--parent", "target", "--index", "3",
            ],
            &project,
        ),
        "invalid_argument",
    );
    let message = error["error"]["message"].as_str().unwrap();
    assert!(message.contains("0..=2"), "{message}");
    assert!(message.contains("appends"), "{message}");
}

#[test]
fn timeline_m19_fades_track_fields_and_transitions() {
    let harness = Harness::new("timeline19");
    let project = harness.project("Timeline19");
    harness.ok(&with_project(&["timeline", "create", "--duration", "2"], &project));
    let track = harness.ok(&with_project(
        &[
            "timeline", "track", "add", "--id", "audio.main", "--kind", "audio", "--gain",
            "0.5", "--pan", "-0.25", "--solo", "true",
        ],
        &project,
    ));
    assert_eq!(track["track"]["gain"], 0.5);
    assert_eq!(track["track"]["pan"], -0.25);
    assert_eq!(track["track"]["solo"], true);
    let updated_track = harness.ok(&with_project(
        &[
            "timeline", "track", "update", "audio.main", "--gain", "0.75", "--pan", "0.5",
            "--solo", "false",
        ],
        &project,
    ));
    assert_eq!(updated_track["track"]["gain"], 0.75);
    assert_eq!(updated_track["track"]["pan"], 0.5);
    assert_eq!(
        updated_track["track"].get("solo").and_then(Value::as_bool).unwrap_or(false),
        false
    );
    let tracks = harness.ok(&with_project(&["timeline", "track", "list"], &project));
    assert_eq!(tracks["tracks"][0]["gain"], 0.75);
    assert_eq!(tracks["tracks"][0]["pan"], 0.5);

    let clip = harness.ok(&with_project(
        &[
            "timeline", "clip", "add", "audio.main", "--id", "tone", "--kind", "audio",
            "--asset", "tone", "--start", "0", "--duration", "1", "--gain", "0.8",
            "--fade-in", "1/4", "--fade-out", "0.5", "--transition-in-kind", "slide",
            "--transition-in-duration", "0.1", "--transition-out-kind", "dip_to_color",
            "--transition-out-duration-frames", "3",
        ],
        &project,
    ));
    assert_eq!(clip["clip"]["fade_in"]["numerator"], 1);
    assert_eq!(clip["clip"]["fade_in"]["denominator"], 4);
    assert_eq!(clip["clip"]["fade_out"]["numerator"], 1);
    assert_eq!(clip["clip"]["fade_out"]["denominator"], 2);
    assert_eq!(clip["clip"]["transition_in"]["kind"], "slide");
    assert_eq!(clip["clip"]["transition_out"]["kind"], "dip_to_color");
    assert_eq!(clip["clip"]["transition_out"]["duration"]["numerator"], 1);
    assert_eq!(clip["clip"]["transition_out"]["duration"]["denominator"], 10);
    let updated_clip = harness.ok(&with_project(
        &[
            "timeline", "clip", "update", "tone", "--fade-in-frames", "5", "--fade-out",
            "1/10", "--gain", "0.6",
        ],
        &project,
    ));
    assert_eq!(updated_clip["clip"]["fade_in"]["numerator"], 1);
    assert_eq!(updated_clip["clip"]["fade_in"]["denominator"], 6);
    assert_eq!(updated_clip["clip"]["fade_out"]["numerator"], 1);
    assert_eq!(updated_clip["clip"]["fade_out"]["denominator"], 10);
    assert!((updated_clip["clip"]["gain"].as_f64().unwrap() - 0.6).abs() < 0.001);
    let cleared_clip = harness.ok(&with_project(
        &[
            "timeline", "clip", "update", "tone", "--clear-fade-in", "--clear-fade-out",
        ],
        &project,
    ));
    assert!(cleared_clip["clip"].get("fade_in").is_none());
    assert!(cleared_clip["clip"].get("fade_out").is_none());
    let transition = harness.ok(&with_project(
        &[
            "timeline", "transition", "set", "tone", "--edge", "out", "--kind",
            "dip_to_color", "--duration", "0.2",
        ],
        &project,
    ));
    assert_eq!(transition["clip"]["transition_out"]["kind"], "dip_to_color");
    let cleared_transition = harness.ok(&with_project(
        &["timeline", "transition", "clear", "tone", "--edge", "out"],
        &project,
    ));
    assert!(cleared_transition["clip"].get("transition_out").is_none());
    let info = harness.ok(&with_project(&["timeline", "info"], &project));
    assert_eq!(info["timeline"]["tracks"][0]["gain"], 0.75);
    assert_eq!(info["timeline"]["tracks"][0]["pan"], 0.5);
    assert_eq!(info["timeline"]["tracks"][0]["clips"][0]["id"], "tone");
    let clips = harness.ok(&with_project(&["timeline", "clip", "list"], &project));
    assert_eq!(clips["clips"][0]["clip"]["transition_in"]["kind"], "slide");

    harness.err(
        &with_project(
            &[
                "timeline", "clip", "update", "tone", "--fade-in", "0.6", "--fade-out", "0.6",
            ],
            &project,
        ),
        "invalid_argument",
    );
    harness.err(
        &with_project(&["timeline", "track", "update", "audio.main", "--pan", "2"], &project),
        "invalid_argument",
    );
    harness.err(
        &with_project(&["timeline", "track", "update", "audio.main", "--gain", "-1"], &project),
        "invalid_argument",
    );
    harness.err(
        &with_project(
            &[
                "timeline", "clip", "add", "audio.main", "--id", "bad", "--kind", "audio",
                "--asset", "tone", "--duration", "1", "--transition-in-kind", "bogus",
                "--transition-in-duration", "0.1",
            ],
            &project,
        ),
        "invalid_argument",
    );
    harness.err(
        &with_project(
            &["timeline", "clip", "update", "tone", "--clear-fade-in", "--fade-in", "0.1"],
            &project,
        ),
        "invalid_argument",
    );
    harness.err(
        &with_project(&["timeline", "track", "update", "audio.main"], &project),
        "invalid_argument",
    );
    let loaded = ninocut_engine::Project::load(&project).expect("reload timeline19");
    loaded.validate().expect("valid timeline19");
    let timeline = loaded.timeline.expect("timeline");
    assert_eq!(timeline.tracks[0].gain, 0.75);
    assert_eq!(timeline.tracks[0].pan, 0.5);
    assert_eq!(timeline.tracks[0].clips[0].fade_in, ninocut_core::Time::ZERO);
}

fn rms_channel(
    audio: &ninocut_codec::AudioBuffer,
    channel: usize,
    start_seconds: f64,
    end_seconds: f64,
) -> f64 {
    let rate = f64::from(audio.sample_rate());
    let channels = usize::from(audio.channels());
    let frames = audio.samples().len() / channels;
    let start = ((start_seconds * rate).floor() as usize).min(frames);
    let end = ((end_seconds * rate).ceil() as usize).min(frames);
    if end <= start {
        return 0.0;
    }
    let sum: f64 = (start..end)
        .map(|frame| {
            let sample = f64::from(audio.samples()[frame * channels + channel]) / 32768.0;
            sample * sample
        })
        .sum();
    (sum / (end - start) as f64).sqrt()
}

fn render_timeline_audio(harness: &Harness, name: &str) -> ninocut_codec::AudioBuffer {
    let output = harness.root.join(name);
    let _result = harness.ok(&sv(&[
        "render",
        "start",
        "--output",
        output.to_str().unwrap(),
        "--frames",
        "0:30",
        "--backend",
        "cpu",
        "--quality",
        "draft",
    ]));
    let bytes = std::fs::read(&output).expect("read rendered mp4");
    let (_frames, audio) = ninocut_codec::decode_native_mp4(&bytes).expect("decode mp4");
    audio.expect("rendered mp4 has timeline audio")
}

#[test]
fn timeline_audio_mixing_honors_gain_pan_fade_and_solo() {
    let harness = Harness::new("audio19");
    let project = harness.project("Audio19");
    harness.ok(&with_project(
        &["project", "update", "--width", "16", "--height", "16"],
        &project,
    ));
    harness.ok(&with_project(
        &[
            "node", "create", "--kind", "rect", "--id", "bg", "--size", "16,16", "--fill",
            "#101010",
        ],
        &project,
    ));
    let tone = harness.root.join("tone.wav");
    write_tone_wav(&tone);
    harness.ok(&with_project(
        &["asset", "import", tone.to_str().unwrap(), "--id", "tone"],
        &project,
    ));
    harness.ok(&with_project(
        &["timeline", "create", "--duration", "1", "--fps", "30"],
        &project,
    ));
    harness.ok(&with_project(
        &["timeline", "track", "add", "--id", "audio.main", "--kind", "audio"],
        &project,
    ));
    harness.ok(&with_project(
        &[
            "timeline", "clip", "add", "audio.main", "--id", "tone", "--kind", "audio",
            "--asset", "tone", "--start", "0", "--duration", "1",
        ],
        &project,
    ));

    let baseline = render_timeline_audio(&harness, "base.mp4");
    let base_l = rms_channel(&baseline, 0, 0.1, 0.8);
    let base_r = rms_channel(&baseline, 1, 0.1, 0.8);
    assert!(base_l > 0.03, "baseline left rms {base_l}");
    assert!((base_l - base_r).abs() < 0.01, "baseline stereo mismatch {base_l} {base_r}");

    harness.ok(&with_project(
        &["timeline", "track", "update", "audio.main", "--pan", "1"],
        &project,
    ));
    let right_pan = render_timeline_audio(&harness, "pan-right.mp4");
    let pan_r_l = rms_channel(&right_pan, 0, 0.1, 0.8);
    let pan_r_r = rms_channel(&right_pan, 1, 0.1, 0.8);
    assert!(pan_r_l < base_l * 0.15, "pan right leaked left {pan_r_l}");
    assert!(pan_r_r > base_r * 0.5, "pan right attenuated right {pan_r_r}");

    harness.ok(&with_project(
        &["timeline", "track", "update", "audio.main", "--pan", "-1"],
        &project,
    ));
    let left_pan = render_timeline_audio(&harness, "pan-left.mp4");
    let pan_l_l = rms_channel(&left_pan, 0, 0.1, 0.8);
    let pan_l_r = rms_channel(&left_pan, 1, 0.1, 0.8);
    assert!(pan_l_l > base_l * 0.5, "pan left attenuated left {pan_l_l}");
    assert!(pan_l_r < base_r * 0.15, "pan left leaked right {pan_l_r}");

    harness.ok(&with_project(
        &[
            "timeline", "track", "update", "audio.main", "--pan", "0", "--gain", "0.5",
        ],
        &project,
    ));
    let half_gain = render_timeline_audio(&harness, "gain-half.mp4");
    let gain_l = rms_channel(&half_gain, 0, 0.1, 0.8);
    let ratio = gain_l / base_l;
    assert!(
        (0.35..=0.65).contains(&ratio),
        "track gain 0.5 ratio was {ratio}"
    );
    harness.ok(&with_project(
        &[
            "timeline", "track", "update", "audio.main", "--gain", "1",
        ],
        &project,
    ));
    harness.ok(&with_project(
        &[
            "timeline", "clip", "update", "tone", "--gain", "0.5", "--fade-in", "0.25",
            "--fade-out", "0.25",
        ],
        &project,
    ));
    let faded = render_timeline_audio(&harness, "faded.mp4");
    let early = rms_channel(&faded, 0, 0.0, 0.05);
    let middle = rms_channel(&faded, 0, 0.35, 0.65);
    let late = rms_channel(&faded, 0, 0.93, 0.98);
    assert!(middle > 0.015, "middle rms {middle}");
    assert!(early < middle * 0.6, "fade-in early {early} middle {middle}");
    assert!(late < middle * 0.6, "fade-out late {late} middle {middle}");
    assert!(
        (middle / base_l - 0.5).abs() < 0.2,
        "clip gain ratio {}",
        middle / base_l
    );
    harness.ok(&with_project(
        &[
            "timeline", "clip", "update", "tone", "--gain", "1", "--clear-fade-in",
            "--clear-fade-out",
        ],
        &project,
    ));
    harness.ok(&with_project(
        &[
            "timeline", "track", "update", "audio.main", "--pan", "-1",
        ],
        &project,
    ));
    harness.ok(&with_project(
        &["timeline", "track", "add", "--id", "audio.alt", "--kind", "audio", "--pan", "1"],
        &project,
    ));
    harness.ok(&with_project(
        &[
            "timeline", "clip", "add", "audio.alt", "--id", "tone2", "--kind", "audio",
            "--asset", "tone", "--start", "0", "--duration", "1",
        ],
        &project,
    ));
    let both = render_timeline_audio(&harness, "both.mp4");
    let both_l = rms_channel(&both, 0, 0.1, 0.8);
    let both_r = rms_channel(&both, 1, 0.1, 0.8);
    assert!(both_l > 0.03 && both_r > 0.03, "both tracks {both_l} {both_r}");
    harness.ok(&with_project(
        &["timeline", "track", "update", "audio.main", "--solo", "true"],
        &project,
    ));
    let solo_main = render_timeline_audio(&harness, "solo-main.mp4");
    let solo_main_l = rms_channel(&solo_main, 0, 0.1, 0.8);
    let solo_main_r = rms_channel(&solo_main, 1, 0.1, 0.8);
    assert!(solo_main_l > 0.03, "solo main left {solo_main_l}");
    assert!(solo_main_r < both_r * 0.2, "solo main leaked right {solo_main_r}");
    harness.ok(&with_project(
        &[
            "timeline", "track", "update", "audio.main", "--solo", "false",
        ],
        &project,
    ));
    harness.ok(&with_project(
        &["timeline", "track", "update", "audio.alt", "--solo", "true"],
        &project,
    ));
    let solo_alt = render_timeline_audio(&harness, "solo-alt.mp4");
    let solo_alt_l = rms_channel(&solo_alt, 0, 0.1, 0.8);
    let solo_alt_r = rms_channel(&solo_alt, 1, 0.1, 0.8);
    assert!(solo_alt_l < both_l * 0.2, "solo alt leaked left {solo_alt_l}");
    assert!(solo_alt_r > 0.03, "solo alt right {solo_alt_r}");
}

#[test]
fn project_export_html_flags_new_features_and_containment() {
    let harness = Harness::new("html-export19");
    let project = harness.project("HtmlExport");
    harness.ok(&with_project(
        &["project", "update", "--width", "64", "--height", "64", "--fps", "30"],
        &project,
    ));
    harness.ok(&with_project(
        &[
            "node", "create", "--kind", "rect", "--id", "card", "--size", "40,40", "--fill",
            "#ffffff",
        ],
        &project,
    ));
    harness.ok(&with_project(
        &[
            "node", "update", "card", "--clear-fill", "--fill-gradient-kind", "linear",
            "--fill-gradient-stop", "#ff0000@0", "--fill-gradient-stop", "#0000ff@1",
        ],
        &project,
    ));
    harness.ok(&with_project(
        &[
            "node", "mask", "add", "card", "--id", "focus", "--shape", "rect", "--x", "4",
            "--y", "4", "--width", "20", "--height", "20",
        ],
        &project,
    ));
    harness.ok(&with_project(
        &[
            "node", "effect", "add", "card", "--type", "glow", "--color", "#ffffff",
            "--radius", "2",
        ],
        &project,
    ));
    harness.ok(&with_project(
        &[
            "node", "create", "--kind", "path", "--id", "tri", "--commands",
            r#"[{"cmd":"move_to","to":{"x":0,"y":0}},{"cmd":"line_to","to":{"x":16,"y":0}},{"cmd":"line_to","to":{"x":8,"y":12}},{"cmd":"close"}]"#,
        ],
        &project,
    ));
    let output = harness.root.join("frame.html");
    let exported = harness.ok(&sv(&[
        "project",
        "export-html",
        "--output",
        output.to_str().unwrap(),
        "--frame",
        "0",
        "--fps",
        "30",
        "--backend",
        "cpu",
    ]));
    assert_eq!(exported["schema"], "ninocut.htmlframe/v1");
    assert_eq!(exported["frame"], 0);
    assert_eq!(exported["fps"], "30/1");
    assert_eq!(exported["width"], 64);
    assert_eq!(exported["height"], 64);
    assert_eq!(exported["backend"], "cpu");
    assert!(exported["parity"].is_object());
    assert!(exported["warnings"].is_array());
    let html = std::fs::read_to_string(&output).expect("read exported html");
    assert!(html.contains("data-node-id=\"card\""));
    assert!(!html.contains("<script"));

    let outside = common::unique_root("export-outside");
    let outside_path = outside.join("escape.html");
    harness.err(
        &sv(&[
            "project",
            "export-html",
            "--output",
            outside_path.to_str().unwrap(),
            "--backend",
            "cpu",
        ]),
        "invalid_state",
    );
    assert!(!outside_path.exists());
    let _ = std::fs::remove_dir_all(outside);
}
