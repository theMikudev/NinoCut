//! M39 Automatic Video Variations v1 coverage: deterministic slot-axis
//! generation, seed/order/count/limit validation, in-memory validation
//! consistency with template apply, invalid variants, dry-run, out-dir
//! containment/symlink/collision safety, deterministic values/manifest files,
//! capabilities/help/human output, and master project immutability.

mod common;

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::process::Output;

use common::{display_canonical, unique_root, TestSession};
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
        let text = String::from_utf8_lossy(&output.stdout);
        let trimmed = text.trim();
        assert!(
            trimmed.starts_with('{') && trimmed.ends_with('}'),
            "expected one JSON envelope: {trimmed}"
        );
        assert_eq!(value["schema"], "ninocut.cli/v1");
        assert_eq!(value["ok"], true, "unexpected failure envelope: {value}");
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
        let data = self.ok(&sv(&["project", "create", name]));
        PathBuf::from(data["project"].as_str().expect("project path"))
    }

    fn create_node(&self, project: &Path, kind: &str, id: &str, extra: &[&str]) {
        let mut args = sv(&[
            "node",
            "create",
            "--kind",
            kind,
            "--id",
            id,
            "--project",
            project.to_str().expect("project path UTF-8"),
        ]);
        for item in extra {
            args.push((*item).to_owned());
        }
        self.ok(&args);
    }

    fn write_template(&self, project: &Path, value: &Value) -> PathBuf {
        let path = template_path(project);
        std::fs::create_dir_all(path.parent().expect("template parent")).expect("create .ninocut");
        std::fs::write(
            &path,
            serde_json::to_string_pretty(value)
                .expect("template JSON")
                .as_bytes(),
        )
        .expect("write template");
        path
    }

    fn write_values(&self, name: &str, value: &Value) -> PathBuf {
        let path = self.session.folder.join(name);
        std::fs::write(
            &path,
            serde_json::to_string_pretty(value).expect("values JSON"),
        )
        .expect("write values");
        path
    }

    fn template_apply_dry(&self, values: &Path, project: &Path) -> Value {
        self.ok(&with_project(
            &[
                "project",
                "template",
                "apply",
                "--values",
                values.to_str().expect("values UTF-8"),
                "--dry-run",
            ],
            project,
        ))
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

fn vary_args(project: &Path, extra: &[&str]) -> Vec<String> {
    let mut base = sv(&["project", "template", "vary"]);
    for item in extra {
        base.push((*item).to_owned());
    }
    base.push("--project".to_owned());
    base.push(project.to_string_lossy().into_owned());
    base
}

fn template_path(project: &Path) -> PathBuf {
    project
        .parent()
        .expect("project parent")
        .join(".ninocut")
        .join("template.json")
}

fn sha256_bytes(bytes: &[u8]) -> String {
    let digest = Sha256::digest(bytes);
    let mut hex = String::with_capacity(64);
    for byte in digest {
        use std::fmt::Write as _;
        let _ = write!(hex, "{byte:02x}");
    }
    hex
}

fn sha256_file(path: &Path) -> String {
    sha256_bytes(&std::fs::read(path).expect("read for hash"))
}

fn primary_template() -> Value {
    json!({
        "schema": "ninocut.template/v1",
        "id": "vary-primary",
        "name": "Vary Primary",
        "slots": {
            "palette": {
                "type": "color",
                "enum": ["#ff0000", "#00ff00", "#0000ff"],
                "target": {"node": "bg", "property": "fill"}
            },
            "width": {
                "type": "number",
                "enum": [12, 24],
                "target": {"node": "accent", "property": "size.width"}
            },
            "visible": {
                "type": "boolean",
                "target": {"node": "bg", "property": "visible"}
            },
            "headline": {
                "type": "text",
                "one_of": ["Hello", "Beta"],
                "default": "Hello",
                "target": {"node": "title", "property": "content"}
            },
            "caption": {
                "type": "text",
                "default": "Default caption",
                "target": {"node": "subtitle", "property": "content"}
            }
        }
    })
}

fn setup_primary(h: &Harness, name: &str) -> (PathBuf, PathBuf) {
    let project = h.project(name);
    h.create_node(&project, "rect", "bg", &["--size", "100,100", "--fill", "#000000"]);
    h.create_node(&project, "rect", "accent", &["--size", "20,20"]);
    h.create_node(
        &project,
        "text",
        "title",
        &["--content", "Hello", "--font-size", "16"],
    );
    h.create_node(
        &project,
        "text",
        "subtitle",
        &["--content", "Sub", "--font-size", "12"],
    );
    let template_file = h.write_template(&project, &primary_template());
    (project, template_file)
}

fn splitmix_next(state: &mut u64) -> u64 {
    *state = state.wrapping_add(0x9e37_79b9_7f4a_7c15);
    let mut z = *state;
    z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
    z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
    z ^ (z >> 31)
}

fn expected_shuffled(total: usize, seed: u64) -> Vec<usize> {
    let mut indices: Vec<usize> = (0..total).collect();
    let mut state = seed;
    for index in (1..total).rev() {
        let swap = (splitmix_next(&mut state) % (index as u64 + 1)) as usize;
        indices.swap(index, swap);
    }
    indices
}

fn expected_values(axes: &[(&str, Vec<Value>)], combination_index: usize) -> BTreeMap<String, Value> {
    let mut remaining = combination_index;
    let mut choice_indices = vec![0usize; axes.len()];
    for position in (0..axes.len()).rev() {
        let choices = axes[position].1.len();
        choice_indices[position] = remaining % choices;
        remaining /= choices;
    }
    let mut values = BTreeMap::new();
    for (axis, choice_index) in axes.iter().zip(choice_indices) {
        values.insert(axis.0.to_owned(), axis.1[choice_index].clone());
    }
    values
}

fn primary_axis_defs() -> Vec<(&'static str, Vec<Value>)> {
    vec![
        (
            "palette",
            vec![json!("#ff0000"), json!("#00ff00"), json!("#0000ff")],
        ),
        ("width", vec![json!(12), json!(24)]),
        ("visible", vec![json!(true), json!(false)]),
    ]
}

fn assert_no_timestamp_keys(value: &Value) {
    match value {
        Value::Object(object) => {
            for (key, nested) in object {
                let lower = key.to_ascii_lowercase();
                assert!(
                    !lower.contains("timestamp")
                        && lower != "created_at"
                        && lower != "generated_at"
                        && lower != "updated_at"
                        && lower != "time",
                    "manifest contains timestamp-like key: {key}"
                );
                assert_no_timestamp_keys(nested);
            }
        }
        Value::Array(items) => {
            for item in items {
                assert_no_timestamp_keys(item);
            }
        }
        _ => {}
    }
}

fn assert_variation_error(
    h: &Harness,
    args: &[String],
    kind: &str,
    axis: Option<&str>,
    limit: Option<&str>,
) {
    let error = h.err(args, "invalid_argument");
    assert_eq!(
        error["error"]["context"]["kind"], kind,
        "wrong error kind: {error}"
    );
    if let Some(axis) = axis {
        assert_eq!(error["error"]["context"]["axis"], axis, "{error}");
        assert!(
            error["error"]["message"]
                .as_str()
                .unwrap_or("")
                .contains(axis),
            "error message must name axis {axis}: {error}"
        );
    }
    if let Some(limit) = limit {
        assert_eq!(error["error"]["context"]["limit"], limit, "{error}");
    }
}

#[cfg(windows)]
fn try_symlink_file(target: &Path, link: &Path) -> bool {
    std::os::windows::fs::symlink_file(target, link).is_ok()
}

#[cfg(unix)]
fn try_symlink_file(target: &Path, link: &Path) -> bool {
    std::os::unix::fs::symlink(target, link).is_ok()
}

#[cfg(windows)]
fn try_symlink_dir(target: &Path, link: &Path) -> bool {
    std::os::windows::fs::symlink_dir(target, link).is_ok()
}

#[cfg(unix)]
fn try_symlink_dir(target: &Path, link: &Path) -> bool {
    std::os::unix::fs::symlink(target, link).is_ok()
}

#[cfg(windows)]
fn remove_dir_symlink(path: &Path) {
    let _ = std::fs::remove_dir(path);
    let _ = std::fs::remove_file(path);
}

#[cfg(unix)]
fn remove_dir_symlink(path: &Path) {
    let _ = std::fs::remove_file(path);
}

fn assert_apply_matches_variant(h: &Harness, project: &Path, variant: &Value, values_file: &Path) {
    let applied = h.template_apply_dry(values_file, project);
    assert_eq!(applied["valid"], true, "apply failed: {applied}");
    assert_eq!(applied["dry_run"], true);
    for field in [
        "valid",
        "changed",
        "changes",
        "changed_nodes",
        "resolved_values",
        "unset_slots",
        "visibility",
        "text_layout",
        "warnings",
        "warnings_truncated",
        "diagnostics",
    ] {
        assert_eq!(
            applied[field], variant[field],
            "apply/variant mismatch for {field}: apply={applied} variant={variant}"
        );
    }
    assert_eq!(applied["after"]["revision"], variant["revision"]);
    assert_eq!(applied["after"]["scene_hash"], variant["scene_hash"]);
    assert_eq!(applied["after"]["nodes"], variant["nodes"]);
}

#[test]
fn vary_multi_axis_determinism_order_choices_and_defaults() {
    let h = Harness::new("m39-vary-multi");
    let (project, template_file) = setup_primary(&h, "VaryMulti");
    let project_before = std::fs::read(&project).expect("read project");
    let template_before = std::fs::read(&template_file).expect("read template");
    let template_hash = sha256_file(&template_file);
    let args = vary_args(
        &project,
        &[
            "--axis", "palette", "--axis", "width", "--axis", "visible", "--count", "5", "--seed",
            "7",
        ],
    );
    let data = h.ok(&args);
    assert_eq!(data["schema"], "ninocut.project.template/v1");
    assert_eq!(data["valid"], true);
    assert_eq!(data["all_valid"], true);
    assert_eq!(data["template_revision"], json!(template_hash));
    assert_eq!(data["seed"], 7);
    assert_eq!(data["axis_count"], 3);
    assert_eq!(data["total_combinations"], 12);
    assert_eq!(data["max_variants"], 256);
    assert_eq!(data["count"], 5);
    assert_eq!(
        data["summary"],
        json!({"count": 5, "total_combinations": 12, "valid": 5, "invalid": 0})
    );
    assert_eq!(data["out_dir"], Value::Null);
    assert_eq!(data["manifest_path"], Value::Null);
    assert_eq!(data["written"], json!([]));
    let axes = data["axes"].as_array().expect("axes");
    assert_eq!(axes.len(), 3);
    assert_eq!(axes[0]["slot"], "palette");
    assert_eq!(axes[0]["choice_source"], "enum");
    assert_eq!(
        axes[0]["choices"],
        json!(["#ff0000", "#00ff00", "#0000ff"])
    );
    assert_eq!(axes[1]["slot"], "width");
    assert_eq!(axes[1]["choices"], json!([12, 24]));
    assert_eq!(axes[2]["slot"], "visible");
    assert_eq!(axes[2]["choice_source"], "boolean");
    assert_eq!(axes[2]["choices"], json!([true, false]));

    let order = expected_shuffled(12, 7);
    let axis_defs = primary_axis_defs();
    let variants = data["variants"].as_array().expect("variants");
    assert_eq!(variants.len(), 5);
    for (position, variant) in variants.iter().enumerate() {
        assert_eq!(variant["index"], json!(position));
        assert_eq!(variant["id"], json!(format!("variant-{:04}", position + 1)));
        assert_eq!(variant["valid"], true);
        assert_eq!(variant["errors"], json!([]));
        let expected = expected_values(&axis_defs, order[position]);
        assert_eq!(
            variant["values"],
            serde_json::to_value(&expected).expect("values JSON")
        );
        let resolved = variant["resolved_values"].as_array().expect("resolved");
        assert!(resolved
            .iter()
            .any(|entry| entry["slot"] == "palette" && entry["source"] == "value"));
        assert!(resolved.iter().any(|entry| {
            entry["slot"] == "headline"
                && entry["source"] == "default"
                && entry["value"] == "Hello"
        }));
        assert!(resolved.iter().any(|entry| {
            entry["slot"] == "caption"
                && entry["source"] == "default"
                && entry["value"] == "Default caption"
        }));
        assert_eq!(variant["unset_slots"], json!([]));
        assert!(variant["changes"]
            .as_array()
            .expect("changes")
            .iter()
            .any(|change| change["slot"] == "palette"
                && change["node"] == "bg"
                && change["property"] == "fill"));
        assert!(variant["visibility"]
            .as_array()
            .expect("visibility")
            .iter()
            .any(|entry| entry["node"] == "bg"));
        assert_eq!(variant["after"]["revision"], variant["revision"]);
        assert_eq!(variant["after"]["scene_hash"], variant["scene_hash"]);
        assert_eq!(variant["after"]["nodes"], variant["nodes"]);
        assert_eq!(variant["revision"].as_str().expect("revision").len(), 64);
        assert_eq!(
            variant["scene_hash"].as_str().expect("scene hash").len(),
            64
        );
    }

    let repeated = h.ok(&args);
    assert_eq!(data, repeated, "same inputs must produce identical output");

    let default_seed = h.ok(&vary_args(
        &project,
        &["--axis", "palette", "--axis", "width", "--count", "4"],
    ));
    let explicit_zero = h.ok(&vary_args(
        &project,
        &[
            "--axis", "palette", "--axis", "width", "--count", "4", "--seed", "0",
        ],
    ));
    assert_eq!(default_seed["variants"], explicit_zero["variants"]);
    let zero_order = expected_shuffled(6, 0);
    let two_axes = &axis_defs[..2];
    for (position, variant) in explicit_zero["variants"]
        .as_array()
        .expect("zero variants")
        .iter()
        .enumerate()
    {
        assert_eq!(
            variant["values"],
            serde_json::to_value(expected_values(two_axes, zero_order[position]))
                .expect("expected zero values")
        );
    }
    let seed_eight = h.ok(&vary_args(
        &project,
        &[
            "--axis", "palette", "--axis", "width", "--count", "4", "--seed", "8",
        ],
    ));
    let order_eight = expected_shuffled(6, 8);
    assert_eq!(
        seed_eight["variants"][0]["values"],
        serde_json::to_value(expected_values(two_axes, order_eight[0]))
            .expect("expected seed 8 values")
    );
    assert_ne!(
        explicit_zero["variants"][0]["values"], seed_eight["variants"][0]["values"],
        "different seeds should select a different first combination"
    );

    let capped = h.ok(&vary_args(
        &project,
        &[
            "--axis",
            "palette",
            "--axis",
            "width",
            "--max-variants",
            "4",
        ],
    ));
    assert_eq!(capped["total_combinations"], 6);
    assert_eq!(capped["count"], 4);
    assert_eq!(capped["summary"]["count"], 4);
    assert_eq!(capped["variants"].as_array().expect("capped").len(), 4);

    let single = h.ok(&vary_args(&project, &["--axis", "palette"]));
    assert_eq!(single["count"], 3);
    assert_eq!(single["total_combinations"], 3);
    assert_eq!(single["axes"].as_array().expect("single axes").len(), 1);
    assert_eq!(single["variants"][0]["id"], "variant-0001");
    assert_eq!(single["variants"][0]["index"], 0);

    let reversed = h.ok(&vary_args(
        &project,
        &[
            "--axis", "width", "--axis", "palette", "--count", "6", "--seed", "0",
        ],
    ));
    assert_eq!(reversed["axes"][0]["slot"], "width");
    assert_eq!(reversed["axes"][1]["slot"], "palette");
    let reversed_order = expected_shuffled(6, 0);
    let reversed_defs = vec![
        ("width", vec![json!(12), json!(24)]),
        (
            "palette",
            vec![json!("#ff0000"), json!("#00ff00"), json!("#0000ff")],
        ),
    ];
    assert_eq!(
        reversed["variants"][0]["values"],
        serde_json::to_value(expected_values(&reversed_defs, reversed_order[0]))
            .expect("reversed expected values")
    );

    assert_eq!(std::fs::read(&project).expect("project after"), project_before);
    assert_eq!(
        std::fs::read(&template_file).expect("template after"),
        template_before
    );
}

#[test]
fn vary_rejects_invalid_axes_and_bounds_typed() {
    let h = Harness::new("m39-vary-errors");
    let (project, _template_file) = setup_primary(&h, "VaryErrors");
    h.create_node(&project, "text", "label", &["--content", "Label"]);
    h.create_node(&project, "text", "plain", &["--content", "Plain"]);
    for index in 0..9 {
        let id = format!("flag_node_{index}");
        h.create_node(&project, "rect", &id, &["--size", "5,5"]);
    }
    for index in 0..5 {
        let id = format!("color_node_{index}");
        h.create_node(&project, "rect", &id, &["--size", "5,5"]);
    }
    let project_before = std::fs::read(&project).expect("project before");
    let mut template = primary_template();
    template["slots"]["single"] = json!({
        "type": "text",
        "enum": ["only"],
        "target": {"node": "label", "property": "content"}
    });
    template["slots"]["plain"] = json!({
        "type": "text",
        "target": {"node": "plain", "property": "content"}
    });
    h.write_template(&project, &template);

    assert_variation_error(
        &h,
        &vary_args(&project, &["--axis", "palette", "--axis", "palette"]),
        "template_variation_axis_duplicate",
        Some("palette"),
        None,
    );
    assert_variation_error(
        &h,
        &vary_args(&project, &["--axis", "nope"]),
        "template_variation_axis_unknown",
        Some("nope"),
        None,
    );
    assert_variation_error(
        &h,
        &vary_args(&project, &["--axis", "plain"]),
        "template_variation_axis_not_variable",
        Some("plain"),
        None,
    );
    assert_variation_error(
        &h,
        &vary_args(&project, &["--axis", "single"]),
        "template_variation_axis_choices",
        Some("single"),
        None,
    );

    let mut locked = template.clone();
    locked["locked"] = json!(["bg"]);
    h.write_template(&project, &locked);
    assert_variation_error(
        &h,
        &vary_args(&project, &["--axis", "palette"]),
        "slot_target_locked",
        None,
        None,
    );
    h.write_template(&project, &template);
    std::fs::write(template_path(&project), b"{broken").expect("write broken template");
    let error = h.err(
        &vary_args(&project, &["--axis", "palette"]),
        "invalid_argument",
    );
    assert_eq!(error["error"]["context"]["kind"], "template_invalid_json");
    h.write_template(&project, &template);

    assert_variation_error(
        &h,
        &vary_args(&project, &["--axis", "palette", "--count", "0"]),
        "template_variation_limit",
        None,
        Some("count"),
    );
    assert_variation_error(
        &h,
        &vary_args(
            &project,
            &["--axis", "palette", "--axis", "width", "--count", "7"],
        ),
        "template_variation_limit",
        None,
        Some("count"),
    );
    assert_variation_error(
        &h,
        &vary_args(
            &project,
            &["--axis", "palette", "--count", "3", "--max-variants", "2"],
        ),
        "template_variation_limit",
        None,
        Some("count"),
    );
    assert_variation_error(
        &h,
        &vary_args(&project, &["--axis", "palette", "--max-variants", "0"]),
        "template_variation_limit",
        None,
        Some("max-variants"),
    );
    let max_error = h.err(
        &vary_args(&project, &["--axis", "palette", "--max-variants", "257"]),
        "invalid_argument",
    );
    assert_eq!(
        max_error["error"]["context"]["kind"],
        "template_variation_limit"
    );
    assert_eq!(max_error["error"]["context"]["limit"], "max-variants");
    assert!(max_error["error"]["message"]
        .as_str()
        .unwrap_or("")
        .contains("256"));

    let choices: Vec<Value> = (1..=65).map(|value| json!(value)).collect();
    h.write_template(
        &project,
        &json!({
            "schema": "ninocut.template/v1",
            "slots": {
                "big": {
                    "type": "number",
                    "enum": choices,
                    "target": {"node": "accent", "property": "size.width"}
                }
            }
        }),
    );
    let too_many_choices = h.err(&vary_args(&project, &["--axis", "big"]), "invalid_argument");
    assert!(too_many_choices["error"]["message"]
        .as_str()
        .unwrap_or("")
        .contains("64"));
    h.write_template(&project, &template);

    let mut boolean_slots = serde_json::Map::new();
    let mut boolean_args = sv(&["project", "template", "vary"]);
    for index in 0..9 {
        let id = format!("flag_node_{index}");
        let slot = format!("flag{index}");
        boolean_slots.insert(
            slot.clone(),
            json!({"type": "boolean", "target": {"node": id, "property": "visible"}}),
        );
        boolean_args.push("--axis".to_owned());
        boolean_args.push(slot);
    }
    boolean_args.push("--project".to_owned());
    boolean_args.push(project.to_string_lossy().into_owned());
    h.write_template(
        &project,
        &json!({"schema": "ninocut.template/v1", "slots": Value::Object(boolean_slots)}),
    );
    let axes_error = h.err(&boolean_args, "invalid_argument");
    assert_eq!(
        axes_error["error"]["context"]["kind"],
        "template_variation_limit"
    );
    assert_eq!(axes_error["error"]["context"]["limit"], "axes");
    assert!(axes_error["error"]["message"]
        .as_str()
        .unwrap_or("")
        .contains("8"));

    let colors = ["#000000", "#111111", "#222222", "#333333", "#444444"];
    let mut combination_slots = serde_json::Map::new();
    let mut combination_args = sv(&["project", "template", "vary"]);
    for index in 0..5 {
        let id = format!("color_node_{index}");
        let slot = format!("color{index}");
        combination_slots.insert(
            slot.clone(),
            json!({
                "type": "color",
                "enum": colors,
                "target": {"node": id, "property": "fill"}
            }),
        );
        combination_args.push("--axis".to_owned());
        combination_args.push(slot);
    }
    combination_args.push("--project".to_owned());
    combination_args.push(project.to_string_lossy().into_owned());
    h.write_template(
        &project,
        &json!({"schema": "ninocut.template/v1", "slots": Value::Object(combination_slots)}),
    );
    let combination_error = h.err(&combination_args, "invalid_argument");
    assert_eq!(
        combination_error["error"]["context"]["kind"],
        "template_variation_limit"
    );
    assert_eq!(combination_error["error"]["context"]["limit"], "combinations");
    assert!(combination_error["error"]["message"]
        .as_str()
        .unwrap_or("")
        .contains("1024"));

    std::fs::remove_file(template_path(&project)).expect("remove template for absent check");
    let absent = h.err(
        &vary_args(&project, &["--axis", "palette"]),
        "not_found",
    );
    assert_eq!(absent["error"]["context"]["kind"], "template_not_found");
    assert_eq!(std::fs::read(&project).expect("project after"), project_before);
}

#[test]
fn vary_keeps_invalid_variants_and_handles_required_defaults() {
    let h = Harness::new("m39-vary-invalid");
    let project = h.project("VaryInvalid");
    h.create_node(&project, "rect", "bg", &["--size", "100,100", "--fill", "#000000"]);
    h.create_node(
        &project,
        "text",
        "title",
        &["--content", "Hello", "--font-size", "16"],
    );
    h.create_node(
        &project,
        "text",
        "subtitle",
        &["--content", "Sub", "--font-size", "12"],
    );
    h.write_template(
        &project,
        &json!({
            "schema": "ninocut.template/v1",
            "slots": {
                "tone": {
                    "type": "color",
                    "enum": ["#111111", "#222222"],
                    "target": {"node": "bg", "property": "fill"}
                },
                "headline": {
                    "type": "text",
                    "required": true,
                    "target": {"node": "title", "property": "content"}
                },
                "caption": {
                    "type": "text",
                    "default": "Cap",
                    "target": {"node": "subtitle", "property": "content"}
                }
            }
        }),
    );
    let project_before = std::fs::read(&project).expect("read project");
    let before_hash = sha256_file(&project);
    let out_dir = h.session.folder.join("invalid-variants");
    let data = h.ok(&vary_args(
        &project,
        &[
            "--axis",
            "tone",
            "--seed",
            "0",
            "--out-dir",
            out_dir.to_str().expect("out-dir UTF-8"),
        ],
    ));
    assert_eq!(data["valid"], true);
    assert_eq!(data["all_valid"], false);
    assert_eq!(
        data["summary"],
        json!({"count": 2, "total_combinations": 2, "valid": 0, "invalid": 2})
    );
    let variants = data["variants"].as_array().expect("variants");
    assert_eq!(variants.len(), 2);
    for (position, variant) in variants.iter().enumerate() {
        assert_eq!(variant["id"], json!(format!("variant-{:04}", position + 1)));
        assert_eq!(variant["valid"], false);
        assert_eq!(variant["changed"], false);
        let errors = variant["errors"].as_array().expect("errors");
        assert_eq!(errors.len(), 1);
        assert_eq!(errors[0]["code"], "invalid_argument");
        assert_eq!(errors[0]["context"]["kind"], "template_value_missing");
        assert_eq!(errors[0]["context"]["field"], "values.headline");
        assert_eq!(errors[0]["context"]["slot"], "headline");
        assert_eq!(variant["changes"], json!([]));
        assert_eq!(variant["resolved_values"], json!([]));
        assert_eq!(variant["unset_slots"], json!([]));
        assert_eq!(variant["visibility"], json!([]));
        assert_eq!(variant["text_layout"], json!([]));
        assert_eq!(variant["diagnostics"], json!([]));
        assert_eq!(variant["warnings"], 0);
        assert_eq!(variant["warnings_truncated"], false);
        assert_eq!(variant["revision"], json!(before_hash));
    }
    let first_values = std::fs::read(out_dir.join("variant-0001.json")).expect("variant file");
    let first_values: Value = serde_json::from_slice(&first_values).expect("variant JSON");
    assert_eq!(first_values, variants[0]["values"]);
    let manifest: Value = serde_json::from_slice(
        &std::fs::read(out_dir.join("variants.json")).expect("manifest"),
    )
    .expect("manifest JSON");
    assert_eq!(manifest["schema"], "ninocut.template.variations/v1");
    assert_eq!(manifest["valid"], false);
    assert_eq!(manifest["summary"]["invalid"], 2);
    assert_eq!(manifest["variants"], data["variants"]);
    let invalid_apply = h.err(
        &with_project(
            &[
                "project",
                "template",
                "apply",
                "--values",
                out_dir
                    .join("variant-0001.json")
                    .to_str()
                    .expect("values UTF-8"),
            ],
            &project,
        ),
        "invalid_argument",
    );
    assert_eq!(
        invalid_apply["error"]["context"]["kind"],
        "template_value_missing"
    );
    assert_eq!(std::fs::read(&project).expect("project after"), project_before);

    h.write_template(
        &project,
        &json!({
            "schema": "ninocut.template/v1",
            "slots": {
                "headline": {
                    "type": "text",
                    "required": true,
                    "enum": ["One", "Two"],
                    "target": {"node": "title", "property": "content"}
                },
                "caption": {
                    "type": "text",
                    "default": "Cap",
                    "target": {"node": "subtitle", "property": "content"}
                }
            }
        }),
    );
    let required = h.ok(&vary_args(
        &project,
        &["--axis", "headline", "--seed", "0"],
    ));
    assert_eq!(required["summary"]["valid"], 2);
    assert_eq!(required["summary"]["invalid"], 0);
    let order = expected_shuffled(2, 0);
    let choices = vec![json!("One"), json!("Two")];
    for (position, variant) in required["variants"]
        .as_array()
        .expect("required variants")
        .iter()
        .enumerate()
    {
        let expected = json!({"headline": choices[order[position]].clone()});
        assert_eq!(variant["values"], expected);
        assert_eq!(variant["valid"], true);
        let resolved = variant["resolved_values"].as_array().expect("resolved");
        assert!(resolved
            .iter()
            .any(|entry| entry["slot"] == "headline" && entry["source"] == "value"));
        assert!(resolved.iter().any(|entry| entry["slot"] == "caption"
            && entry["source"] == "default"
            && entry["value"] == "Cap"));
        let values_file = h.write_values(
            &format!("required-variant-{position}.json"),
            &variant["values"],
        );
        assert_apply_matches_variant(&h, &project, variant, &values_file);
    }
}

#[test]
fn vary_out_dir_writes_deterministic_values_manifest_and_dry_run_is_read_only() {
    let h = Harness::new("m39-vary-outdir");
    let (project, template_file) = setup_primary(&h, "VaryOutDir");
    let project_before = std::fs::read(&project).expect("read project");
    let template_before = std::fs::read(&template_file).expect("read template");
    let template_hash = sha256_file(&template_file);
    let project_hash = sha256_file(&project);
    let out_dir = h.session.folder.join("variations");
    std::fs::create_dir_all(&out_dir).expect("create out-dir");
    let notes = out_dir.join("notes.txt");
    std::fs::write(&notes, b"keep me\n").expect("write unrelated file");
    let args = vary_args(
        &project,
        &[
            "--axis",
            "palette",
            "--axis",
            "width",
            "--count",
            "3",
            "--seed",
            "2",
            "--out-dir",
            out_dir.to_str().expect("out-dir UTF-8"),
        ],
    );
    let data = h.ok(&args);
    assert_eq!(data["dry_run"], false);
    assert_eq!(data["out_dir"], json!(display_canonical(&out_dir)));
    let manifest_path = out_dir.join("variants.json");
    assert_eq!(data["manifest_path"], json!(display_canonical(&manifest_path)));
    let written = data["written"].as_array().expect("written");
    assert_eq!(written.len(), 4);
    for ordinal in 1..=3 {
        assert_eq!(
            written[ordinal - 1],
            json!(display_canonical(&out_dir.join(format!("variant-{ordinal:04}.json"))))
        );
    }
    assert_eq!(written[3], json!(display_canonical(&manifest_path)));
    assert_eq!(std::fs::read(&notes).expect("notes"), b"keep me\n");
    assert_eq!(std::fs::read(&project).expect("project after"), project_before);
    assert_eq!(
        std::fs::read(&template_file).expect("template after"),
        template_before
    );

    let variants = data["variants"].as_array().expect("variants");
    assert_eq!(variants.len(), 3);
    for (position, variant) in variants.iter().enumerate() {
        let ordinal = position + 1;
        let file_name = format!("variant-{ordinal:04}.json");
        let values_path = out_dir.join(&file_name);
        let bytes = std::fs::read(&values_path).expect("read values file");
        assert!(bytes.ends_with(b"\n"));
        let values: Value = serde_json::from_slice(&bytes).expect("values JSON");
        assert_eq!(values, variant["values"]);
        assert_eq!(variant["values_file"], json!(file_name));
        assert_eq!(variant["values_revision"], json!(sha256_bytes(&bytes)));
        assert_apply_matches_variant(&h, &project, variant, &values_path);
    }
    let manifest_bytes = std::fs::read(&manifest_path).expect("manifest bytes");
    assert!(manifest_bytes.ends_with(b"\n"));
    let manifest: Value = serde_json::from_slice(&manifest_bytes).expect("manifest JSON");
    assert_eq!(manifest["schema"], "ninocut.template.variations/v1");
    assert_eq!(manifest["template_schema"], "ninocut.template/v1");
    assert_eq!(manifest["template_revision"], json!(template_hash));
    assert_eq!(manifest["project_revision"], json!(project_hash));
    assert_eq!(manifest["source"]["template_revision"], json!(template_hash));
    assert_eq!(manifest["source"]["project_revision"], json!(project_hash));
    assert_eq!(manifest["seed"], 2);
    assert_eq!(manifest["count"], 3);
    assert_eq!(manifest["valid"], true);
    assert_eq!(manifest["summary"], data["summary"]);
    assert_eq!(manifest["axes"], data["axes"]);
    assert_eq!(manifest["variants"], data["variants"]);
    assert_no_timestamp_keys(&manifest);
    let names: BTreeSet<String> = std::fs::read_dir(&out_dir)
        .expect("read out-dir")
        .map(|entry| {
            entry
                .expect("dir entry")
                .file_name()
                .to_string_lossy()
                .into_owned()
        })
        .collect();
    let expected_names: BTreeSet<String> = [
        "notes.txt",
        "variant-0001.json",
        "variant-0002.json",
        "variant-0003.json",
        "variants.json",
    ]
    .into_iter()
    .map(str::to_owned)
    .collect();
    assert_eq!(names, expected_names);

    // Same inputs to a different out-dir produce byte-identical values files
    // and manifest (the manifest contains no absolute output directory).
    let out_dir_two = h.session.folder.join("variations-two");
    let args_two = vary_args(
        &project,
        &[
            "--axis",
            "palette",
            "--axis",
            "width",
            "--count",
            "3",
            "--seed",
            "2",
            "--out-dir",
            out_dir_two.to_str().expect("out-dir UTF-8"),
        ],
    );
    let data_two = h.ok(&args_two);
    assert_eq!(data_two["variants"], data["variants"]);
    for file_name in [
        "variant-0001.json",
        "variant-0002.json",
        "variant-0003.json",
        "variants.json",
    ] {
        assert_eq!(
            std::fs::read(out_dir.join(file_name)).expect("first output"),
            std::fs::read(out_dir_two.join(file_name)).expect("second output"),
            "output file {file_name} must be deterministic"
        );
    }

    // Re-running into the same directory overwrites only its variation files.
    let rerun = h.ok(&args);
    assert_eq!(rerun["written"], data["written"]);
    assert_eq!(std::fs::read(&notes).expect("notes after rerun"), b"keep me\n");
    let names_after: BTreeSet<String> = std::fs::read_dir(&out_dir)
        .expect("read out-dir after rerun")
        .map(|entry| {
            entry
                .expect("dir entry")
                .file_name()
                .to_string_lossy()
                .into_owned()
        })
        .collect();
    assert_eq!(names_after, expected_names);

    // Dry-run never creates the directory or writes files even with out-dir.
    let dry_dir = h.session.folder.join("variations-dry");
    let dry_args = vary_args(
        &project,
        &[
            "--axis",
            "palette",
            "--axis",
            "width",
            "--count",
            "3",
            "--seed",
            "2",
            "--out-dir",
            dry_dir.to_str().expect("dry out-dir UTF-8"),
            "--dry-run",
        ],
    );
    let dry = h.ok(&dry_args);
    assert_eq!(dry["dry_run"], true);
    assert_eq!(dry["written"], json!([]));
    assert_eq!(dry["variants"], data["variants"]);
    let expected_dry_manifest = PathBuf::from(display_canonical(&h.session.folder))
        .join("variations-dry")
        .join("variants.json");
    assert_eq!(
        dry["manifest_path"],
        json!(expected_dry_manifest.to_string_lossy().into_owned())
    );
    assert!(!dry_dir.exists(), "dry-run must not create out-dir");

    // Dry-run against an existing out-dir also writes nothing and leaves
    // unrelated files and existing variation files untouched.
    let manifest_before_dry = std::fs::read(&manifest_path).expect("manifest before dry");
    let dry_existing = h.ok(&vary_args(
        &project,
        &[
            "--axis",
            "palette",
            "--axis",
            "width",
            "--count",
            "3",
            "--seed",
            "2",
            "--out-dir",
            out_dir.to_str().expect("out-dir UTF-8"),
            "--dry-run",
        ],
    ));
    assert_eq!(dry_existing["dry_run"], true);
    assert_eq!(dry_existing["written"], json!([]));
    assert_eq!(std::fs::read(&notes).expect("notes after dry"), b"keep me\n");
    assert_eq!(
        std::fs::read(&manifest_path).expect("manifest after dry"),
        manifest_before_dry
    );
    assert_eq!(std::fs::read(&project).expect("project final"), project_before);
}

#[test]
fn vary_out_dir_rejects_escape_symlinks_non_dirs_and_collisions() {
    let h = Harness::new("m39-vary-safety");
    let (project, template_file) = setup_primary(&h, "VarySafety");
    let project_before = std::fs::read(&project).expect("project before");
    let template_before = std::fs::read(&template_file).expect("template before");
    let base_args = ["--axis", "palette", "--count", "2"];

    let outside = unique_root("m39-vary-outside");
    let outside_str = outside.to_str().expect("outside UTF-8").to_owned();
    let error = h.err(
        &with_project(
            &[
                "project",
                "template",
                "vary",
                "--axis",
                "palette",
                "--count",
                "2",
                "--out-dir",
                &outside_str,
            ],
            &project,
        ),
        "invalid_state",
    );
    assert_eq!(
        error["error"]["context"]["kind"],
        "template_variations_unsafe_path"
    );
    assert!(error["error"]["message"]
        .as_str()
        .unwrap_or("")
        .contains("outside the session folder"));
    assert_eq!(
        std::fs::read_dir(&outside).expect("outside entries").count(),
        0
    );
    let _ = std::fs::remove_dir_all(&outside);

    let mut project_out_args = sv(&["project", "template", "vary"]);
    project_out_args.extend(sv(&base_args));
    project_out_args.push("--out-dir".to_owned());
    project_out_args.push(project.to_string_lossy().into_owned());
    project_out_args.push("--project".to_owned());
    project_out_args.push(project.to_string_lossy().into_owned());
    let error = h.err(&project_out_args, "invalid_state");
    assert_eq!(
        error["error"]["context"]["kind"],
        "template_variations_unsafe_path"
    );
    assert!(error["error"]["message"]
        .as_str()
        .unwrap_or("")
        .contains("collides"));

    let mut template_out_args = sv(&["project", "template", "vary"]);
    template_out_args.extend(sv(&base_args));
    template_out_args.push("--out-dir".to_owned());
    template_out_args.push(template_file.to_string_lossy().into_owned());
    template_out_args.push("--project".to_owned());
    template_out_args.push(project.to_string_lossy().into_owned());
    let error = h.err(&template_out_args, "invalid_state");
    assert_eq!(
        error["error"]["context"]["kind"],
        "template_variations_unsafe_path"
    );

    let project_dir = project.parent().expect("project dir").to_path_buf();
    let error = h.err(
        &vary_args(
            &project,
            &[
                "--axis",
                "palette",
                "--count",
                "2",
                "--out-dir",
                project_dir.to_str().expect("project dir UTF-8"),
            ],
        ),
        "invalid_state",
    );
    assert_eq!(
        error["error"]["context"]["kind"],
        "template_variations_unsafe_path"
    );
    assert!(!project_dir.join("variants.json").exists());

    let template_dir = template_path(&project).parent().expect("template dir").to_path_buf();
    let error = h.err(
        &vary_args(
            &project,
            &[
                "--axis",
                "palette",
                "--count",
                "2",
                "--out-dir",
                template_dir.to_str().expect("template dir UTF-8"),
            ],
        ),
        "invalid_state",
    );
    assert_eq!(
        error["error"]["context"]["kind"],
        "template_variations_unsafe_path"
    );
    assert!(!template_dir.join("variants.json").exists());

    let regular_file = h.session.folder.join("not-a-dir");
    std::fs::write(&regular_file, b"file").expect("write regular file");
    let error = h.err(
        &vary_args(
            &project,
            &[
                "--axis",
                "palette",
                "--count",
                "2",
                "--out-dir",
                regular_file.to_str().expect("file UTF-8"),
            ],
        ),
        "invalid_argument",
    );
    assert_eq!(
        error["error"]["context"]["kind"],
        "template_variations_invalid_output"
    );
    let nested = regular_file.join("out");
    let error = h.err(
        &vary_args(
            &project,
            &[
                "--axis",
                "palette",
                "--count",
                "2",
                "--out-dir",
                nested.to_str().expect("nested UTF-8"),
            ],
        ),
        "invalid_argument",
    );
    assert_eq!(
        error["error"]["context"]["kind"],
        "template_variations_invalid_output"
    );

    let escape = h
        .session
        .folder
        .join("..")
        .join(format!("ninocut-m39-vary-escape-{}-{}", std::process::id(), h.session.id));
    let error = h.err(
        &vary_args(
            &project,
            &[
                "--axis",
                "palette",
                "--count",
                "2",
                "--out-dir",
                escape.to_str().expect("escape UTF-8"),
            ],
        ),
        "invalid_state",
    );
    assert!(error["error"]["message"]
        .as_str()
        .unwrap_or("")
        .contains("outside the session folder"));
    assert!(!escape.exists());

    let real_dir = h.session.folder.join("real-variations");
    std::fs::create_dir_all(&real_dir).expect("create real dir");
    let link_dir = h.session.folder.join("link-variations");
    if try_symlink_dir(&real_dir, &link_dir) {
        let error = h.err(
            &vary_args(
                &project,
                &[
                    "--axis",
                    "palette",
                    "--count",
                    "2",
                    "--out-dir",
                    link_dir.to_str().expect("link UTF-8"),
                ],
            ),
            "invalid_state",
        );
        assert_eq!(
            error["error"]["context"]["kind"],
            "template_variations_unsafe_path"
        );
        assert!(error["error"]["message"]
            .as_str()
            .unwrap_or("")
            .contains("symlink"));
        assert_eq!(
            std::fs::read_dir(&real_dir).expect("real dir entries").count(),
            0
        );
        remove_dir_symlink(&link_dir);
    }

    let link_target_dir = h.session.folder.join("symlink-target-out");
    std::fs::create_dir_all(&link_target_dir).expect("create link target out");
    let link_manifest = link_target_dir.join("variants.json");
    if try_symlink_file(&template_file, &link_manifest) {
        let error = h.err(
            &vary_args(
                &project,
                &[
                    "--axis",
                    "palette",
                    "--count",
                    "2",
                    "--out-dir",
                    link_target_dir.to_str().expect("link target UTF-8"),
                ],
            ),
            "invalid_state",
        );
        assert_eq!(
            error["error"]["context"]["kind"],
            "template_variations_unsafe_path"
        );
        assert!(error["error"]["message"]
            .as_str()
            .unwrap_or("")
            .contains("symlink"));
        assert!(!link_target_dir.join("variant-0001.json").exists());
        assert!(!link_target_dir.join("variant-0002.json").exists());
        std::fs::remove_file(&link_manifest).expect("remove manifest symlink");
    }
    assert_eq!(std::fs::read(&project).expect("project after"), project_before);
    assert_eq!(
        std::fs::read(&template_file).expect("template after"),
        template_before
    );
}

#[test]
fn capabilities_help_and_human_output_expose_variations() {
    let h = Harness::new("m39-vary-cap");
    let capability = h.ok(&sv(&["capabilities", "project.template.vary"]));
    let capability = &capability.as_array().expect("capabilities")[0];
    assert_eq!(capability["command"], "project.template.vary");
    assert_eq!(capability["implemented"], true);
    assert_eq!(capability["requires_session"], true);
    assert_eq!(capability["mutating"], true);
    assert_eq!(capability["mutating_flags"], json!(["out-dir"]));
    assert!(capability["summary"]
        .as_str()
        .unwrap_or("")
        .contains("variation"));
    let flags = capability["flags"].as_array().expect("flags");
    let axis = flags
        .iter()
        .find(|flag| flag["long"] == "axis")
        .expect("--axis flag");
    assert_eq!(axis["required"], true);
    assert_eq!(axis["takes_value"], true);
    assert_eq!(axis["value_name"], "SLOT");
    let seed = flags
        .iter()
        .find(|flag| flag["long"] == "seed")
        .expect("--seed flag");
    assert_eq!(seed["default"], "0");
    let max_variants = flags
        .iter()
        .find(|flag| flag["long"] == "max-variants")
        .expect("--max-variants flag");
    assert_eq!(max_variants["default"], "256");
    for long in ["count", "out-dir", "dry-run", "project"] {
        assert!(
            flags.iter().any(|flag| flag["long"] == long),
            "missing capability flag {long}"
        );
    }
    let dry_run = flags
        .iter()
        .find(|flag| flag["long"] == "dry-run")
        .expect("--dry-run flag");
    assert_eq!(dry_run["takes_value"], false);

    let all = h.ok(&sv(&["capabilities"]));
    assert!(all
        .as_array()
        .expect("all capabilities")
        .iter()
        .any(|entry| {
            entry["command"] == "project.template.vary" && entry["implemented"] == true
        }));

    let template_help = h
        .session
        .command()
        .args(["project", "template", "--help"])
        .output()
        .expect("template help");
    assert!(template_help.status.success());
    let text = String::from_utf8_lossy(&template_help.stdout);
    assert!(text.contains("vary"), "template help missing vary: {text}");
    let vary_help = h
        .session
        .command()
        .args(["project", "template", "vary", "--help"])
        .output()
        .expect("vary help");
    assert!(vary_help.status.success());
    let text = String::from_utf8_lossy(&vary_help.stdout);
    for needle in [
        "--axis",
        "--count",
        "--seed",
        "--out-dir",
        "--max-variants",
        "--dry-run",
        "--project",
    ] {
        assert!(text.contains(needle), "vary help missing {needle}: {text}");
    }

    let (project, _template_file) = setup_primary(&h, "VaryHuman");
    let human = h.human(&vary_args(
        &project,
        &["--axis", "palette", "--count", "2", "--seed", "0"],
    ));
    assert!(human.status.success());
    assert!(human.stderr.is_empty());
    let text = String::from_utf8_lossy(&human.stdout);
    for needle in [
        "template variations",
        "valid",
        "invalid",
        "variant-0001",
        "no --out-dir",
    ] {
        assert!(text.contains(needle), "human output missing {needle}: {text}");
    }
    let out_dir = h.session.folder.join("human-variations");
    let human_written = h.human(&vary_args(
        &project,
        &[
            "--axis",
            "palette",
            "--count",
            "2",
            "--seed",
            "0",
            "--out-dir",
            out_dir.to_str().expect("out-dir UTF-8"),
        ],
    ));
    assert!(human_written.status.success());
    assert!(human_written.stderr.is_empty());
    let text = String::from_utf8_lossy(&human_written.stdout);
    assert!(text.contains("wrote"), "human output missing wrote: {text}");
    assert!(text.contains("variants.json"), "{text}");
    let dry_out = h.session.folder.join("human-dry");
    let human_dry = h.human(&vary_args(
        &project,
        &[
            "--axis",
            "palette",
            "--count",
            "2",
            "--seed",
            "0",
            "--out-dir",
            dry_out.to_str().expect("dry out-dir UTF-8"),
            "--dry-run",
        ],
    ));
    assert!(human_dry.status.success());
    assert!(human_dry.stderr.is_empty());
    let text = String::from_utf8_lossy(&human_dry.stdout);
    assert!(text.contains("dry-run"), "human dry output missing dry-run: {text}");
    assert!(!dry_out.exists());
}
