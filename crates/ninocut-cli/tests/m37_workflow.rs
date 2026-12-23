//! M37 P0 agent workflow engine coverage: strict validation and typed step
//! errors, read-only validation, deterministic order, real allowlisted CLI
//! execution, captured outputs, retries, stop-on-failure, atomic checkpoints,
//! containment, status/list, human output, capabilities, and exact resume.

mod common;

use std::path::{Path, PathBuf};
use std::process::Output;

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

    fn parse(&self, output: Output) -> (Output, Value) {
        let value: Value = serde_json::from_slice(&output.stdout).unwrap_or_else(|error| {
            panic!(
                "invalid JSON stdout: {error}\nstdout: {}\nstderr: {}",
                String::from_utf8_lossy(&output.stdout),
                String::from_utf8_lossy(&output.stderr)
            )
        });
        (output, value)
    }

    fn global_raw(&self, args: &[String]) -> Output {
        let mut command = self.session.command();
        command.args(args).arg("--json");
        command.output().expect("run global ninocut")
    }

    fn session_raw(&self, args: &[String]) -> Output {
        let mut command = self.session.command();
        command
            .args(args)
            .arg("--session-id")
            .arg(&self.session.id)
            .arg("--json");
        command.output().expect("run session ninocut")
    }

    fn global_ok(&self, args: &[String]) -> Value {
        let (output, value) = self.parse(self.global_raw(args));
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
        value["data"].clone()
    }

    fn ok(&self, args: &[String]) -> Value {
        let (output, value) = self.parse(self.session_raw(args));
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
        value["data"].clone()
    }

    fn err_global(&self, args: &[String], expected_code: &str) -> Value {
        let (output, value) = self.parse(self.global_raw(args));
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

    fn err(&self, args: &[String], expected_code: &str) -> Value {
        let (output, value) = self.parse(self.session_raw(args));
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

    fn human_session(&self, args: &[String]) -> Output {
        let mut command = self.session.command();
        command
            .args(args)
            .arg("--session-id")
            .arg(&self.session.id);
        command.output().expect("run human ninocut")
    }

    fn project(&self, name: &str) -> PathBuf {
        let data = self.ok(&sv(&["project", "create", name]));
        PathBuf::from(data["project"].as_str().expect("project path"))
    }

    fn write_json(&self, name: &str, value: &Value) -> PathBuf {
        let path = self.session.folder.join(name);
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent).expect("create workflow parent");
        }
        std::fs::write(
            &path,
            serde_json::to_string_pretty(value).expect("serialize test JSON"),
        )
        .expect("write test JSON");
        path
    }

    fn workflow_path(&self, name: &str, value: &Value) -> PathBuf {
        self.write_json(name, value)
    }

    fn checkpoint_path(&self, project: &Path, run_id: &str) -> PathBuf {
        project
            .parent()
            .expect("project parent")
            .join(".ninocut")
            .join("workflows")
            .join(format!("{run_id}.json"))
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

fn workflow(id: &str, steps: Vec<Value>) -> Value {
    json!({
        "schema": "ninocut.workflow/v1",
        "id": id,
        "name": format!("Workflow {id}"),
        "description": "integration test workflow",
        "steps": steps,
    })
}

fn step(id: &str, command: &[&str]) -> Value {
    json!({
        "id": id,
        "command": command.iter().map(|item| (*item).to_owned()).collect::<Vec<_>>(),
    })
}

fn patch_create(node_id: &str) -> Value {
    json!({
        "schema": "ninocut.patch/v1",
        "operations": [{
            "op": "node.create",
            "id": node_id,
            "kind": "rect",
            "set": {"size": [10, 10], "fill": "#ff0000"}
        }]
    })
}

fn step_by_id<'a>(data: &'a Value, id: &str) -> &'a Value {
    data["steps"]
        .as_array()
        .expect("steps array")
        .iter()
        .find(|step| step["id"] == id)
        .unwrap_or_else(|| panic!("step {id} missing in {data}"))
}

#[test]
fn validate_is_read_only_reports_order_and_rejects_strict_errors_with_step_ids() {
    let h = Harness::new("m37-workflow-validate");
    let valid = workflow(
        "ordered-flow",
        vec![
            {
                let mut s = step("finish", &["project", "validate"]);
                s["depends_on"] = json!(["build"]);
                s["capture_output"] = json!(true);
                s["retry"] = json!({"max_attempts": 2});
                s
            },
            step("first", &["node", "list"]),
            {
                let mut s = step("build", &["project", "context"]);
                s["depends_on"] = json!(["first"]);
                s
            },
        ],
    );
    let valid_path = h.workflow_path("valid.json", &valid);
    let before = std::fs::read(&valid_path).expect("read workflow");
    let data = h.global_ok(&sv(&[
        "workflow",
        "validate",
        valid_path.to_str().expect("workflow path UTF-8"),
    ]));
    assert_eq!(data["schema"], "ninocut.workflow.validation/v1");
    assert_eq!(data["valid"], true);
    assert_eq!(data["workflow_id"], "ordered-flow");
    assert_eq!(data["workflow_schema"], "ninocut.workflow/v1");
    assert_eq!(data["workflow_hash"], sha256_file(&valid_path));
    assert_eq!(data["step_count"], 3);
    assert_eq!(data["order"], json!(["first", "build", "finish"]));
    assert_eq!(data["steps"][0]["operation"], "project.validate");
    assert_eq!(data["steps"][0]["max_attempts"], 2);
    assert_eq!(data["steps"][0]["capture_output"], true);
    assert_eq!(data["steps"][0]["project_context"], "flag");
    let allowlist = data["allowlist"].as_array().expect("allowlist");
    assert!(allowlist.iter().any(|entry| entry["operation"] == "render.start"));
    assert!(allowlist.iter().any(|entry| entry["operation"] == "audio.analyze"));
    assert!(!allowlist.iter().any(|entry| entry["operation"] == "install"));
    assert_eq!(std::fs::read(&valid_path).expect("reread workflow"), before);
    assert!(data["limits"]["max_workflow_bytes"].as_u64().is_some());

    // Validate does not need a session and can run anywhere; no state is written.
    let standalone = common::unique_root("m37-workflow-standalone");
    let standalone_path = standalone.join("workflow.json");
    std::fs::write(
        &standalone_path,
        serde_json::to_string_pretty(&valid).expect("serialize standalone"),
    )
    .expect("write standalone");
    let mut command = std::process::Command::new(env!("CARGO_BIN_EXE_ninocut"));
    command.env("NINOCUT_SESSIONS_DIR", &h.session.sessions);
    command
        .args(["workflow", "validate"])
        .arg(&standalone_path)
        .arg("--json");
    let (output, value) = h.parse(command.output().expect("run standalone validate"));
    assert!(output.status.success());
    assert!(output.stderr.is_empty());
    assert_eq!(value["ok"], true);
    assert_eq!(value["data"]["order"], json!(["first", "build", "finish"]));
    let _ = std::fs::remove_dir_all(&standalone);

    let human = h
        .session
        .command()
        .args(["workflow", "validate"])
        .arg(&valid_path)
        .output()
        .expect("run human validate");
    assert!(human.status.success());
    let human_text = String::from_utf8_lossy(&human.stdout);
    assert!(human_text.contains("ordered-flow valid"));
    assert!(human_text.contains("order: first -> build -> finish"));

    let cases: Vec<(&str, Value, &str)> = vec![
        (
            "unknown-field.json",
            {
                let mut value = workflow("bad-field", vec![step("one", &["project", "validate"])]);
                value["bogus"] = json!(true);
                value
            },
            "unknown field `bogus`",
        ),
        (
            "wrong-schema.json",
            {
                let mut value = workflow("bad-schema", vec![step("one", &["project", "validate"])]);
                value["schema"] = json!("ninocut.workflow/v2");
                value
            },
            "workflow.schema",
        ),
        (
            "duplicate-id.json",
            workflow(
                "dup",
                vec![
                    step("same", &["project", "validate"]),
                    step("same", &["project", "context"]),
                ],
            ),
            "duplicate step id",
        ),
        (
            "unknown-dep.json",
            {
                let mut s = step("uses-missing", &["project", "validate"]);
                s["depends_on"] = json!(["ghost"]);
                workflow("bad-dep", vec![s])
            },
            "unknown dependency `ghost`",
        ),
        (
            "self-dep.json",
            {
                let mut s = step("selfy", &["project", "validate"]);
                s["depends_on"] = json!(["selfy"]);
                workflow("self-dep", vec![s])
            },
            "cannot depend on itself",
        ),
        (
            "cycle.json",
            {
                let mut a = step("cycle-a", &["project", "validate"]);
                a["depends_on"] = json!(["cycle-b"]);
                let mut b = step("cycle-b", &["project", "context"]);
                b["depends_on"] = json!(["cycle-a"]);
                workflow("cycle", vec![a, b])
            },
            "dependency cycle",
        ),
        (
            "unknown-command.json",
            workflow("bad-command", vec![step("install-step", &["install"])]),
            "not allowlisted",
        ),
        (
            "nested-workflow.json",
            workflow(
                "nested",
                vec![step("nested-step", &["workflow", "validate", "x.json"])],
            ),
            "not allowlisted",
        ),
        (
            "reserved-flag.json",
            workflow(
                "reserved",
                vec![step("reserved-step", &["project", "validate", "--project", "x.json"])],
            ),
            "reserved flag `--project`",
        ),
        (
            "bad-argv.json",
            workflow(
                "bad-argv",
                vec![step("missing-patch", &["project", "patch", "apply"])],
            ),
            "invalid command argv",
        ),
        (
            "bad-retry.json",
            {
                let mut s = step("retry-step", &["project", "validate"]);
                s["retry"] = json!({"max_attempts": 6});
                workflow("bad-retry", vec![s])
            },
            "retry.max_attempts",
        ),
        (
            "too-many-args.json",
            workflow(
                "many-args",
                vec![step(
                    "args-step",
                    &vec!["project"; 33],
                )],
            ),
            "1..=32",
        ),
        (
            "empty-steps.json",
            workflow("empty", Vec::new()),
            "1..=64",
        ),
    ];
    for (name, doc, expected) in cases {
        let path = h.workflow_path(name, &doc);
        let error = h.err_global(
            &sv(&["workflow", "validate", path.to_str().expect("UTF-8")]),
            "invalid_argument",
        );
        let message = error["error"]["message"].as_str().expect("error message");
        assert!(
            message.contains(expected),
            "{name}: expected {expected:?} in error message {message:?}"
        );
        assert!(
            message.contains("steps[") || message.contains("workflow"),
            "{name}: error should name the workflow/step field: {message}"
        );
    }
    let cycle_error = h.err_global(
        &sv(&[
            "workflow",
            "validate",
            h.workflow_path(
                "cycle2.json",
                &{
                    let mut a = step("alpha", &["project", "validate"]);
                    a["depends_on"] = json!(["beta"]);
                    let mut b = step("beta", &["project", "context"]);
                    b["depends_on"] = json!(["alpha"]);
                    workflow("cycle2", vec![a, b])
                },
            )
            .to_str()
            .expect("UTF-8"),
        ]),
        "invalid_argument",
    );
    assert_eq!(cycle_error["error"]["context"]["kind"], "dependency_cycle");
    let cycle_message = cycle_error["error"]["message"].as_str().expect("message");
    assert!(cycle_message.contains("alpha") && cycle_message.contains("beta"));

    let oversized = " ".repeat(256 * 1024 + 1);
    let oversized_path = h.session.folder.join("oversized.json");
    std::fs::write(&oversized_path, oversized).expect("write oversized");
    let error = h.err_global(
        &sv(&["workflow", "validate", oversized_path.to_str().expect("UTF-8")]),
        "invalid_argument",
    );
    assert!(error["error"]["message"]
        .as_str()
        .expect("message")
        .contains("larger than"));
}

#[test]
fn run_executes_real_allowlisted_operations_records_checkpoints_and_status() {
    let h = Harness::new("m37-workflow-run");
    let project = h.project("WorkflowRunProject");
    h.write_json("patch.json", &patch_create("bg"));
    let wf = workflow(
        "full-flow",
        vec![
            {
                let mut s = step("validate", &["project", "validate"]);
                s["capture_output"] = json!(true);
                s
            },
            {
                let mut s = step(
                    "patch_dry",
                    &["project", "patch", "apply", "patch.json", "--dry-run"],
                );
                s["depends_on"] = json!(["validate"]);
                s["capture_output"] = json!(true);
                s
            },
            {
                let mut s = step("patch_apply", &["project", "patch", "apply", "patch.json"]);
                s["depends_on"] = json!(["patch_dry"]);
                s["capture_output"] = json!(true);
                s
            },
            {
                let mut s = step("show_bg", &["node", "show", "bg"]);
                s["depends_on"] = json!(["patch_apply"]);
                s["capture_output"] = json!(true);
                s
            },
            {
                let mut s = step(
                    "render_dry",
                    &[
                        "render",
                        "start",
                        "--output",
                        "WorkflowRunProject/renders/dry.mp4",
                        "--frame",
                        "0",
                        "--dry-run",
                    ],
                );
                s["depends_on"] = json!(["show_bg"]);
                s["capture_output"] = json!(true);
                s
            },
            {
                let mut s = step("context", &["project", "context"]);
                s["depends_on"] = json!(["render_dry"]);
                s["capture_output"] = json!(true);
                s
            },
            {
                let mut s = step("doctor", &["project", "doctor"]);
                s["depends_on"] = json!(["context"]);
                s["capture_output"] = json!(true);
                s
            },
            {
                let mut s = step(
                    "audio_synth",
                    &[
                        "audio",
                        "synth",
                        "--output",
                        "WorkflowRunProject/tone.wav",
                        "--waveform",
                        "sine",
                        "--duration",
                        "0.1",
                    ],
                );
                s["depends_on"] = json!(["doctor"]);
                s["capture_output"] = json!(true);
                s
            },
            {
                let mut s = step("audio_analyze", &["audio", "analyze", "WorkflowRunProject/tone.wav"]);
                s["depends_on"] = json!(["audio_synth"]);
                s["capture_output"] = json!(true);
                s
            },
        ],
    );
    let workflow_path = h.workflow_path("run.json", &wf);
    let workflow_hash = sha256_file(&workflow_path);
    let data = h.ok(&sv(&[
        "workflow",
        "run",
        workflow_path.to_str().expect("workflow path UTF-8"),
        "--run-id",
        "full-run",
        "--project",
        project.to_str().expect("project path UTF-8"),
    ]));
    ninocut_schemas::validate_document("workflow-checkpoint", &data)
        .expect("run result must satisfy checkpoint schema");
    assert_eq!(data["schema"], "ninocut.workflow.checkpoint/v1");
    assert_eq!(data["run_id"], "full-run");
    assert_eq!(data["workflow_id"], "full-flow");
    assert_eq!(data["workflow_schema"], "ninocut.workflow/v1");
    assert_eq!(data["workflow_hash"], workflow_hash);
    assert_eq!(data["workflow_path"], "run.json");
    assert_eq!(data["status"], "succeeded", "workflow run checkpoint: {data}");
    assert_eq!(data["resume_count"], 0);
    let steps = data["steps"].as_array().expect("steps");
    assert_eq!(steps.len(), 9);
    for (index, expected) in [
        "validate",
        "patch_dry",
        "patch_apply",
        "show_bg",
        "render_dry",
        "context",
        "doctor",
        "audio_synth",
        "audio_analyze",
    ]
    .iter()
    .enumerate()
    {
        assert_eq!(steps[index]["id"], *expected);
        assert_eq!(steps[index]["status"], "succeeded");
        assert_eq!(steps[index]["attempts"], 1);
        assert_eq!(steps[index]["exit_code"], 0);
        assert!(steps[index]["error"].is_null());
        assert_eq!(steps[index]["attempt_errors"], json!([]));
        let output = &steps[index]["output"];
        assert_eq!(output["capture_requested"], true);
        assert_eq!(output["max_envelope_bytes"], 4096);
        assert!(output["stdout_bytes"].as_u64().unwrap_or(0) > 0);
        assert_eq!(output["stdout_truncated"], false);
        assert_eq!(output["stderr_truncated"], false);
        if output["envelope_truncated"] == true {
            assert!(output["envelope"].is_null());
        } else {
            assert_eq!(output["envelope"]["schema"], "ninocut.cli/v1");
            assert_eq!(output["envelope"]["ok"], true);
            assert!(
                output["envelope_bytes"].as_u64().unwrap_or(0) <= 4096,
                "captured envelope exceeds bound: {output}"
            );
        }
    }
    assert_eq!(step_by_id(&data, "validate")["output"]["envelope"]["data"]["valid"], true);
    assert_eq!(
        step_by_id(&data, "validate")["output"]["envelope"]["command"],
        "project.validate"
    );
    assert_eq!(
        step_by_id(&data, "patch_apply")["output"]["envelope"]["data"]["applied"],
        true
    );
    assert_eq!(
        step_by_id(&data, "patch_apply")["output"]["envelope"]["data"]["changed"],
        true
    );
    assert_eq!(
        step_by_id(&data, "show_bg")["output"]["envelope"]["data"]["node"]["id"],
        "bg"
    );
    let render_dry = &step_by_id(&data, "render_dry")["output"]["envelope"]["data"];
    assert_eq!(render_dry["dry_run"], true);
    assert!(
        render_dry["output"]
            .as_str()
            .is_some_and(|output| output.ends_with("WorkflowRunProject/renders/dry.mp4")
                || output.ends_with("WorkflowRunProject\\renders\\dry.mp4")),
        "unexpected dry-run output path: {}",
        render_dry["output"]
    );
    assert_eq!(
        step_by_id(&data, "audio_analyze")["output"]["envelope"]["command"],
        "audio.analyze"
    );
    assert!(
        project.parent().expect("project dir").join("tone.wav").is_file(),
        "audio synth output missing"
    );
    let node = h.ok(&sv(&[
        "node",
        "show",
        "bg",
        "--project",
        project.to_str().expect("project path UTF-8"),
    ]));
    assert_eq!(node["node"]["id"], "bg");

    let checkpoint_path = h.checkpoint_path(&project, "full-run");
    assert!(checkpoint_path.is_file(), "checkpoint missing at {}", checkpoint_path.display());
    let stored: Value = serde_json::from_slice(
        &std::fs::read(&checkpoint_path).expect("read checkpoint"),
    )
    .expect("checkpoint JSON");
    assert_eq!(stored, data);
    let dir = checkpoint_path.parent().expect("workflow dir");
    let names: Vec<String> = std::fs::read_dir(dir)
        .expect("read workflow dir")
        .filter_map(|entry| entry.ok())
        .map(|entry| entry.file_name().to_string_lossy().into_owned())
        .collect();
    assert_eq!(names, vec!["full-run.json".to_owned()], "unexpected temp files: {names:?}");

    let checkpoint_bytes = std::fs::read(&checkpoint_path).expect("checkpoint bytes");
    let status = h.ok(&sv(&["workflow", "status", "full-run"]));
    assert_eq!(status, data);
    assert_eq!(
        std::fs::read(&checkpoint_path).expect("checkpoint after status"),
        checkpoint_bytes,
        "status must be read-only"
    );
    let list = h.ok(&sv(&["workflow", "status"]));
    assert_eq!(
        std::fs::read(&checkpoint_path).expect("checkpoint after list"),
        checkpoint_bytes,
        "status list must be read-only"
    );
    assert_eq!(list["schema"], "ninocut.workflow.runs/v1");
    assert_eq!(list["count"], 1);
    assert_eq!(list["skipped"], 0);
    assert_eq!(list["truncated"], false);
    assert_eq!(list["runs"][0]["run_id"], "full-run");
    assert_eq!(list["runs"][0]["status"], "succeeded");
    assert_eq!(list["runs"][0]["steps_succeeded"], 9);
    assert_eq!(list["runs"][0]["steps_total"], 9);

    let human_status = h.human_session(&sv(&["workflow", "status", "full-run"]));
    assert!(human_status.status.success());
    let text = String::from_utf8_lossy(&human_status.stdout);
    assert!(text.contains("workflow run full-run status=succeeded"));
    assert!(text.contains("steps=9/9"));
    let human_list = h.human_session(&sv(&["workflow", "status"]));
    assert!(human_list.status.success());
    let list_text = String::from_utf8_lossy(&human_list.stdout);
    assert!(list_text.contains("full-run status=succeeded workflow=full-flow"));

    let collision = h.err(
        &sv(&[
            "workflow",
            "run",
            workflow_path.to_str().expect("workflow path UTF-8"),
            "--run-id",
            "full-run",
        ]),
        "invalid_state",
    );
    assert_eq!(collision["error"]["context"]["kind"], "run_exists");
    let status_after = h.ok(&sv(&["workflow", "status", "full-run"]));
    assert_eq!(status_after, data);

    let derived = workflow(
        "derived-flow",
        vec![step("validate", &["project", "validate"])],
    );
    let derived_path = h.workflow_path("derived.json", &derived);
    let derived_hash = sha256_file(&derived_path);
    let derived_data = h.ok(&sv(&[
        "workflow",
        "run",
        derived_path.to_str().expect("workflow path UTF-8"),
    ]));
    let expected_id = format!("derived-flow-{}", &derived_hash[..12]);
    assert_eq!(derived_data["run_id"], expected_id);
    assert_eq!(derived_data["status"], "succeeded");
    let derived_collision = h.err(
        &sv(&[
            "workflow",
            "run",
            derived_path.to_str().expect("workflow path UTF-8"),
        ]),
        "invalid_state",
    );
    assert_eq!(derived_collision["error"]["context"]["kind"], "run_exists");
    let missing_status = h.err(&sv(&["workflow", "status", "no-such-run"]), "not_found");
    assert_eq!(missing_status["error"]["context"]["kind"], "run_not_found");
}

#[test]
fn retries_record_attempt_errors_stop_on_failure_and_resume_skips_succeeded_steps() {
    let h = Harness::new("m37-workflow-retry");
    let project = h.project("WorkflowRetryProject");
    let invalid_patch = json!({
        "schema": "ninocut.patch/v1",
        "operations": [{"op": "node.update", "id": "a", "set": {"bogus": 1}}]
    });
    let fix_path = h.write_json("fix.patch.json", &invalid_patch);
    let wf = workflow(
        "retry-flow",
        vec![
            {
                let mut s = step(
                    "create_a",
                    &["node", "create", "--kind", "rect", "--id", "a", "--size", "10,10"],
                );
                s["capture_output"] = json!(true);
                s
            },
            {
                let mut s = step(
                    "create_b",
                    &["node", "create", "--kind", "rect", "--id", "b", "--size", "10,10"],
                );
                s["depends_on"] = json!(["create_a"]);
                s["capture_output"] = json!(true);
                s
            },
            {
                let mut s = step("apply_patch", &["project", "patch", "apply", "fix.patch.json"]);
                s["depends_on"] = json!(["create_b"]);
                s["retry"] = json!({"max_attempts": 3});
                s["capture_output"] = json!(true);
                s
            },
            {
                let mut s = step("final_validate", &["project", "validate"]);
                s["depends_on"] = json!(["apply_patch"]);
                s["capture_output"] = json!(true);
                s
            },
        ],
    );
    let workflow_path = h.workflow_path("retry.json", &wf);
    let original_workflow_bytes = std::fs::read(&workflow_path).expect("read workflow");
    let failed = h.ok(&sv(&[
        "workflow",
        "run",
        workflow_path.to_str().expect("workflow path UTF-8"),
        "--run-id",
        "retry-run",
    ]));
    assert_eq!(failed["status"], "failed");
    assert_eq!(step_by_id(&failed, "create_a")["status"], "succeeded");
    assert_eq!(step_by_id(&failed, "create_b")["status"], "succeeded");
    let failed_step = step_by_id(&failed, "apply_patch");
    assert_eq!(failed_step["status"], "failed");
    assert_eq!(failed_step["attempts"], 3);
    let attempt_errors = failed_step["attempt_errors"].as_array().expect("attempt errors");
    assert_eq!(attempt_errors.len(), 3);
    for (index, error) in attempt_errors.iter().enumerate() {
        assert_eq!(error["attempt"], index as u64 + 1);
        assert_eq!(error["code"], "invalid_argument");
        assert!(
            error["message"]
                .as_str()
                .is_some_and(|message| message.contains("bogus")),
            "unexpected attempt error: {error}"
        );
        assert_eq!(error["message_truncated"], false);
    }
    assert_eq!(failed_step["error"]["code"], "invalid_argument");
    assert!(failed_step["output"]["envelope"].is_object(), "failure envelope should be captured");
    assert_eq!(failed_step["output"]["envelope"]["ok"], false);
    let pending = step_by_id(&failed, "final_validate");
    assert_eq!(pending["status"], "pending");
    assert_eq!(pending["attempts"], 0);
    assert!(pending["output"].is_null());
    assert!(pending["error"].is_null());
    let checkpoint_path = h.checkpoint_path(&project, "retry-run");
    let stored: Value = serde_json::from_slice(
        &std::fs::read(&checkpoint_path).expect("read failed checkpoint"),
    )
    .expect("failed checkpoint JSON");
    assert_eq!(stored, failed);
    let status_failed = h.ok(&sv(&["workflow", "status", "retry-run"]));
    assert_eq!(status_failed["status"], "failed");

    // Changed workflow raw bytes are rejected without mutating the checkpoint.
    let checkpoint_before = std::fs::read(&checkpoint_path).expect("checkpoint bytes");
    let mut changed = wf.clone();
    changed["description"] = json!("changed after failure");
    std::fs::write(
        &workflow_path,
        serde_json::to_string_pretty(&changed).expect("serialize changed"),
    )
    .expect("write changed workflow");
    let changed_error = h.err(&sv(&["workflow", "resume", "retry-run"]), "invalid_state");
    assert_eq!(changed_error["error"]["context"]["kind"], "workflow_changed");
    assert!(changed_error["error"]["message"]
        .as_str()
        .expect("message")
        .contains("workflow definition changed"));
    assert_eq!(
        std::fs::read(&checkpoint_path).expect("checkpoint after rejection"),
        checkpoint_before
    );
    std::fs::write(&workflow_path, &original_workflow_bytes).expect("restore workflow");

    // Fix the external input (valid patch creating node c) and resume.
    h.write_json("fix.patch.json", &patch_create("c"));
    let original_create_a = step_by_id(&failed, "create_a").clone();
    let original_create_b = step_by_id(&failed, "create_b").clone();
    let resumed = h.ok(&sv(&["workflow", "resume", "retry-run"]));
    ninocut_schemas::validate_document("workflow-checkpoint", &resumed)
        .expect("resume result checkpoint schema");
    assert_eq!(resumed["status"], "succeeded");
    assert_eq!(resumed["resume_count"], 1);
    assert_eq!(step_by_id(&resumed, "create_a"), &original_create_a);
    assert_eq!(step_by_id(&resumed, "create_b"), &original_create_b);
    let resumed_step = step_by_id(&resumed, "apply_patch");
    assert_eq!(resumed_step["status"], "succeeded");
    assert_eq!(resumed_step["attempts"], 1);
    assert_eq!(resumed_step["attempt_errors"], json!([]));
    assert_eq!(resumed_step["output"]["envelope"]["data"]["applied"], true);
    assert_eq!(step_by_id(&resumed, "final_validate")["status"], "succeeded");
    let node_c = h.ok(&sv(&["node", "show", "c"]));
    assert_eq!(node_c["node"]["id"], "c");
    assert!(fix_path.is_file());

    let already = h.err(&sv(&["workflow", "resume", "retry-run"]), "invalid_state");
    assert_eq!(already["error"]["context"]["kind"], "run_already_succeeded");
    let missing = h.err(&sv(&["workflow", "resume", "missing-run"]), "not_found");
    assert_eq!(missing["error"]["context"]["kind"], "run_not_found");
    let invalid_id = h.err(
        &sv(&[
            "workflow",
            "run",
            workflow_path.to_str().expect("workflow path UTF-8"),
            "--run-id",
            "../escape",
        ]),
        "invalid_argument",
    );
    assert!(invalid_id["error"]["message"]
        .as_str()
        .expect("message")
        .contains("invalid workflow run id"));
}

#[test]
fn resume_from_interrupted_running_checkpoint_resets_running_step_and_keeps_succeeded() {
    let h = Harness::new("m37-workflow-interrupt");
    let project = h.project("WorkflowInterruptProject");
    h.write_json(
        "fix.patch.json",
        &json!({"schema": "ninocut.patch/v1", "operations": [{"op": "node.delete", "id": "missing"}]}),
    );
    let wf = workflow(
        "interrupt-flow",
        vec![
            {
                let mut s = step(
                    "create_a",
                    &["node", "create", "--kind", "rect", "--id", "a", "--size", "10,10"],
                );
                s["capture_output"] = json!(true);
                s
            },
            {
                let mut s = step("apply_patch", &["project", "patch", "apply", "fix.patch.json"]);
                s["depends_on"] = json!(["create_a"]);
                s["retry"] = json!({"max_attempts": 2});
                s["capture_output"] = json!(true);
                s
            },
            {
                let mut s = step("final_validate", &["project", "validate"]);
                s["depends_on"] = json!(["apply_patch"]);
                s
            },
        ],
    );
    let workflow_path = h.workflow_path("interrupt.json", &wf);
    let failed = h.ok(&sv(&[
        "workflow",
        "run",
        workflow_path.to_str().expect("workflow path UTF-8"),
        "--run-id",
        "interrupted-run",
    ]));
    assert_eq!(failed["status"], "failed");
    assert_eq!(step_by_id(&failed, "apply_patch")["attempts"], 2);
    let original_create_a = step_by_id(&failed, "create_a").clone();

    // Simulate a crash after the second attempt started: workflow/step are running.
    let checkpoint_path = h.checkpoint_path(&project, "interrupted-run");
    let mut checkpoint: Value =
        serde_json::from_slice(&std::fs::read(&checkpoint_path).expect("read checkpoint"))
            .expect("checkpoint JSON");
    checkpoint["status"] = json!("running");
    let steps = checkpoint["steps"].as_array_mut().expect("steps");
    let running = steps
        .iter_mut()
        .find(|step| step["id"] == "apply_patch")
        .expect("apply_patch");
    running["status"] = json!("running");
    running["attempts"] = json!(1);
    running["exit_code"] = json!(null);
    running["error"] = json!(null);
    running["attempt_errors"] = json!([]);
    running["output"] = json!(null);
    std::fs::write(
        &checkpoint_path,
        format!(
            "{}\n",
            serde_json::to_string_pretty(&checkpoint).expect("serialize checkpoint")
        ),
    )
    .expect("write simulated interrupted checkpoint");

    h.write_json("fix.patch.json", &patch_create("c"));
    let resumed = h.ok(&sv(&["workflow", "resume", "interrupted-run"]));
    assert_eq!(resumed["status"], "succeeded");
    assert_eq!(resumed["resume_count"], 1);
    assert_eq!(step_by_id(&resumed, "create_a"), &original_create_a);
    let patched = step_by_id(&resumed, "apply_patch");
    assert_eq!(patched["status"], "succeeded");
    assert_eq!(patched["attempts"], 1);
    assert_eq!(patched["attempt_errors"], json!([]));
    assert_eq!(patched["output"]["envelope"]["data"]["applied"], true);
    assert_eq!(step_by_id(&resumed, "final_validate")["status"], "succeeded");
    let node_c = h.ok(&sv(&["node", "show", "c"]));
    assert_eq!(node_c["node"]["id"], "c");
}

#[test]
fn containment_run_id_and_checkpoint_path_safety_reject_unsafe_state() {
    let h = Harness::new("m37-workflow-safe");
    let project = h.project("WorkflowSafetyProject");
    let wf = workflow(
        "safe-flow",
        vec![step("validate", &["project", "validate"])],
    );
    let workflow_path = h.workflow_path("safe.json", &wf);
    let project_dir = project.parent().expect("project dir");
    let ninocut_path = project_dir.join(".ninocut");
    std::fs::write(&ninocut_path, b"not a directory").expect("write unsafe .ninocut file");
    let error = h.err(
        &sv(&[
            "workflow",
            "run",
            workflow_path.to_str().expect("workflow path UTF-8"),
            "--run-id",
            "safe-run",
        ]),
        "invalid_state",
    );
    assert_eq!(error["error"]["context"]["kind"], "workflow_unsafe_path");
    assert!(ninocut_path.is_file(), "unsafe path must not be replaced");
    assert_eq!(std::fs::read(&ninocut_path).expect("read unsafe path"), b"not a directory");
    std::fs::remove_file(&ninocut_path).expect("remove unsafe file");
    std::fs::create_dir(&ninocut_path).expect("create .ninocut");
    let workflows_file = ninocut_path.join("workflows");
    std::fs::write(&workflows_file, b"not a directory").expect("write unsafe workflows file");
    let error = h.err(
        &sv(&[
            "workflow",
            "run",
            workflow_path.to_str().expect("workflow path UTF-8"),
            "--run-id",
            "safe-run",
        ]),
        "invalid_state",
    );
    assert_eq!(error["error"]["context"]["kind"], "workflow_unsafe_path");
    assert!(workflows_file.is_file());
    std::fs::remove_file(&workflows_file).expect("remove unsafe workflows file");

    let outside = common::unique_root("m37-workflow-outside");
    let outside_path = outside.join("outside.json");
    std::fs::write(
        &outside_path,
        serde_json::to_string_pretty(&wf).expect("serialize outside workflow"),
    )
    .expect("write outside workflow");
    let outside_error = h.err(
        &sv(&[
            "workflow",
            "run",
            outside_path.to_str().expect("outside path UTF-8"),
            "--run-id",
            "outside-run",
        ]),
        "invalid_state",
    );
    assert!(outside_error["error"]["message"]
        .as_str()
        .expect("message")
        .contains("outside the session folder"));
    let _ = std::fs::remove_dir_all(&outside);
    assert!(!h.checkpoint_path(&project, "outside-run").exists());

    let bad_id = h.err(
        &sv(&[
            "workflow",
            "run",
            workflow_path.to_str().expect("workflow path UTF-8"),
            "--run-id",
            "bad/id",
        ]),
        "invalid_argument",
    );
    assert!(bad_id["error"]["context"].is_null() || bad_id["error"]["context"]["kind"] != "run_exists");

    let success = h.ok(&sv(&[
        "workflow",
        "run",
        workflow_path.to_str().expect("workflow path UTF-8"),
        "--run-id",
        "safe-run",
    ]));
    assert_eq!(success["status"], "succeeded");
    assert!(h.checkpoint_path(&project, "safe-run").is_file());

    #[cfg(unix)]
    {
        use std::os::unix::fs::symlink;
        let checkpoint_path = h.checkpoint_path(&project, "safe-run");
        let real = project_dir.join("real-checkpoint.json");
        std::fs::rename(&checkpoint_path, &real).expect("move checkpoint away");
        symlink(&real, &checkpoint_path).expect("create checkpoint symlink");
        let error = h.err(&sv(&["workflow", "status", "safe-run"]), "invalid_state");
        assert_eq!(error["error"]["context"]["kind"], "workflow_unsafe_path");
        std::fs::remove_file(&checkpoint_path).expect("remove symlink");
        std::fs::rename(&real, &checkpoint_path).expect("restore checkpoint");
    }

    let corrupt_path = h.checkpoint_path(&project, "corrupt-run");
    std::fs::write(&corrupt_path, b"{\"schema\":\"ninocut.workflow.checkpoint/v1\"}").expect("write corrupt");
    let corrupt = h.err(&sv(&["workflow", "status", "corrupt-run"]), "invalid_state");
    assert_eq!(corrupt["error"]["context"]["kind"], "invalid_checkpoint");
}

#[test]
fn capture_output_is_bounded_and_marks_large_envelopes_truncated() {
    let h = Harness::new("m37-workflow-capture-bound");
    let project = h.project("WorkflowCaptureProject");
    let operations: Vec<Value> = (0..30)
        .map(|index| {
            json!({
                "op": "node.create",
                "id": format!("n{index:02}"),
                "kind": "rect",
                "set": {"size": [10, 10], "fill": "#ff0000"}
            })
        })
        .collect();
    h.write_json(
        "many.patch.json",
        &json!({"schema": "ninocut.patch/v1", "operations": operations}),
    );
    let wf = workflow(
        "truncate-flow",
        vec![
            {
                let mut s = step("patch_many", &["project", "patch", "apply", "many.patch.json"]);
                s["capture_output"] = json!(true);
                s
            },
            {
                let mut s = step("context_many", &["project", "context"]);
                s["depends_on"] = json!(["patch_many"]);
                s["capture_output"] = json!(true);
                s
            },
        ],
    );
    let path = h.workflow_path("truncate.json", &wf);
    let data = h.ok(&sv(&[
        "workflow",
        "run",
        path.to_str().expect("workflow path UTF-8"),
        "--run-id",
        "truncate-run",
    ]));
    assert_eq!(data["status"], "succeeded");
    let _ = project;
    for id in ["patch_many", "context_many"] {
        let output = &step_by_id(&data, id)["output"];
        assert_eq!(output["capture_requested"], true);
        assert_eq!(output["stdout_truncated"], false);
        assert_eq!(output["stderr_truncated"], false);
        assert_eq!(output["envelope_truncated"], true, "{id}: {output}");
        assert!(output["envelope"].is_null(), "{id}: {output}");
        assert_eq!(output["max_envelope_bytes"], 4096);
        let envelope_bytes = output["envelope_bytes"].as_u64().expect("envelope_bytes");
        assert!(
            envelope_bytes > 4096,
            "{id}: expected compact envelope > 4096 bytes, got {envelope_bytes}"
        );
        assert!(output["stdout_bytes"].as_u64().unwrap_or(0) >= envelope_bytes);
    }
}

#[test]
fn capabilities_help_and_human_run_cover_workflow_commands() {
    let h = Harness::new("m37-workflow-capabilities");
    for (command, requires_session, mutating) in [
        ("workflow.validate", false, false),
        ("workflow.run", true, true),
        ("workflow.status", true, false),
        ("workflow.resume", true, true),
    ] {
        let mut raw = h.session.command();
        raw.args(["capabilities", "--json", command]);
        let (output, value) = h.parse(raw.output().expect("capabilities"));
        assert!(output.status.success());
        assert!(output.stderr.is_empty());
        let selected = value["data"].as_array().expect("capability data");
        assert_eq!(selected.len(), 1);
        assert_eq!(selected[0]["command"], command);
        assert_eq!(selected[0]["implemented"], true);
        assert_eq!(selected[0]["requires_session"], requires_session);
        assert_eq!(selected[0]["mutating"], mutating);
    }
    let mut help = h.session.command();
    help.args(["workflow", "--help"]);
    let help_output = help.output().expect("workflow help");
    assert!(help_output.status.success());
    let help_text = format!(
        "{}{}",
        String::from_utf8_lossy(&help_output.stdout),
        String::from_utf8_lossy(&help_output.stderr)
    );
    for token in ["validate", "run", "status", "resume"] {
        assert!(help_text.contains(token), "workflow --help missing {token}: {help_text}");
    }
    let mut run_help = h.session.command();
    run_help.args(["workflow", "run", "--help"]);
    let run_help_output = run_help.output().expect("workflow run help");
    assert!(run_help_output.status.success());
    let run_help_text = format!(
        "{}{}",
        String::from_utf8_lossy(&run_help_output.stdout),
        String::from_utf8_lossy(&run_help_output.stderr)
    );
    for token in ["--run-id", "--project", "FILE"] {
        assert!(run_help_text.contains(token), "workflow run --help missing {token}: {run_help_text}");
    }

    let project = h.project("WorkflowHumanProject");
    let wf = workflow(
        "human-flow",
        vec![step("validate", &["project", "validate"])],
    );
    let path = h.workflow_path("human.json", &wf);
    let output = h.human_session(&sv(&[
        "workflow",
        "run",
        path.to_str().expect("workflow path UTF-8"),
        "--run-id",
        "human-run",
        "--project",
        project.to_str().expect("project path UTF-8"),
    ]));
    assert!(output.status.success());
    assert!(String::from_utf8_lossy(&output.stderr).is_empty());
    let text = String::from_utf8_lossy(&output.stdout);
    assert!(text.contains("workflow run human-run status=succeeded"), "{text}");
    assert!(text.contains("[succeeded] validate"), "{text}");
    assert!(text.contains("steps=1/1"), "{text}");
    let _ = h.ok(&sv(&["workflow", "status", "human-run"]));
}


