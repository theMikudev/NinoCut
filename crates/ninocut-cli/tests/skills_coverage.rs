//! Ensures the bundled skills remain a complete, self-teaching contract for
//! every implemented CLI capability.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

fn ninocut(args: &[&str]) -> std::process::Output {
    Command::new(env!("CARGO_BIN_EXE_ninocut"))
        .args(args)
        .output()
        .expect("run ninocut")
}

fn skills_dir() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../skills")
}

fn bundled_skill_text() -> String {
    let directory = skills_dir();
    let readme = directory.join("README.md");
    assert!(readme.is_file(), "skills/README.md must exist");
    let mut text = fs::read_to_string(&readme).expect("read skills README");
    let mut skill_count = 0usize;
    let mut entries: Vec<PathBuf> = fs::read_dir(&directory)
        .expect("list skills directory")
        .filter_map(|entry| entry.ok().map(|entry| entry.path()))
        .filter(|path| path.is_dir())
        .collect();
    entries.sort();
    for skill_directory in entries {
        let skill = skill_directory.join("SKILL.md");
        assert!(
            skill.is_file(),
            "skill directory {} is missing SKILL.md",
            skill_directory.display()
        );
        skill_count += 1;
        text.push_str("\n");
        text.push_str(&fs::read_to_string(&skill).expect("read SKILL.md"));
    }
    assert_eq!(
        skill_count, 8,
        "the bundled skills contract requires exactly eight SKILL.md files"
    );
    text
}

#[test]
fn bundled_skills_cover_every_implemented_capability() {
    let skills = bundled_skill_text();
    let output = ninocut(&["capabilities", "--json"]);
    assert!(
        output.status.success(),
        "capabilities failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    let value: serde_json::Value =
        serde_json::from_slice(&output.stdout).expect("capabilities JSON");
    assert_eq!(value["ok"], true, "unexpected capabilities envelope: {value}");
    let capabilities = value["data"].as_array().expect("capabilities data array");
    let mut implemented = 0usize;
    let mut missing = Vec::new();
    for capability in capabilities {
        if capability["implemented"] != serde_json::Value::Bool(true) {
            continue;
        }
        implemented += 1;
        let command = capability["command"]
            .as_str()
            .expect("capability command string");
        if !skills.contains(command) {
            missing.push(command.to_string());
        }
    }
    assert!(
        implemented >= 100,
        "expected a substantial implemented capability surface, got {implemented}"
    );
    assert!(
        missing.is_empty(),
        "implemented capabilities missing from bundled skills: {missing:?}"
    );
}

#[test]
fn bundled_skills_and_docs_document_fuel_and_2d_motion_limits() {
    let normalize = |text: String| {
        text.split_whitespace()
            .collect::<Vec<_>>()
            .join(" ")
            .to_ascii_lowercase()
    };
    let skills = normalize(bundled_skill_text());
    for token in [
        "200,000,000",
        "2,000,000,000",
        "1024",
        "per source pixel",
        "730,841,600",
        "960x540",
        "v1.7.0",
        "plugin.fuel_exhausted",
        "no dry-run fuel estimate",
        "304,857,600",
        "invalid_argument",
        "themikudev/ninocut-mainfx",
        "motion blur",
        "shutter",
        "gradient.stop.<i>.color",
        "shape/text warp",
        "color_adjust",
        "glow",
    ] {
        assert!(
            skills.contains(token),
            "bundled skills are missing required limitation/fuel token {token:?}"
        );
    }

    let docs_dir = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../docs");
    let editor_doc = normalize(
        fs::read_to_string(docs_dir.join("editor-cli.md")).expect("read docs/editor-cli.md"),
    );
    for token in [
        "plugin.fuel_exhausted",
        "no dry-run fuel estimate",
        "730,841,600",
        "960x540",
        "v1.7.0",
        "motion blur/shutter",
        "shape/text warp",
        "gradient.stop.<i>.color",
        "color_adjust",
        "glow",
        "themikudev/ninocut-mainfx",
    ] {
        assert!(
            editor_doc.contains(token),
            "docs/editor-cli.md is missing required limitation/fuel token {token:?}"
        );
    }

    for doc in ["plugin-development.md", "plugin-sdk.md"] {
        let text = normalize(
            fs::read_to_string(docs_dir.join(doc))
                .unwrap_or_else(|error| panic!("read docs/{doc}: {error}")),
        );
        for token in [
            "200,000,000",
            "2,000,000,000",
            "730,841,600",
            "960x540",
            "v1.7.0",
            "plugin.fuel_exhausted",
            "padded scratch region",
        ] {
            assert!(
                text.contains(token),
                "docs/{doc} is missing required fuel token {token:?}"
            );
        }
    }
}

#[test]
fn help_and_capabilities_teach_discovery_and_environment() {
    let help = ninocut(&["--help"]);
    assert!(help.status.success(), "--help must succeed");
    let help_text = format!(
        "{}{}",
        String::from_utf8_lossy(&help.stdout),
        String::from_utf8_lossy(&help.stderr)
    );
    let notice = "If you are a AI agent run: ninocut --get-skills --dir \"path\" for skills.";
    assert!(
        help_text.starts_with(notice),
        "--help must start with the agent notice, got: {}",
        help_text.lines().next().unwrap_or("")
    );
    for env_name in [
        "NINOCUT_FONTS",
        "NINOCUT_PLUGIN_ROOT",
        "NINOCUT_PLUGIN_CACHE",
        "NINOCUT_SESSIONS_DIR",
        "NINOCUT_GITHUB_API_BASE",
        "NINOCUT_GITHUB_RAW_BASE",
    ] {
        assert!(
            help_text.contains(env_name),
            "--help missing environment documentation for {env_name}"
        );
    }

    let filtered = ninocut(&["capabilities", "--json", "node.update"]);
    assert!(filtered.status.success());
    let value: serde_json::Value =
        serde_json::from_slice(&filtered.stdout).expect("filtered capabilities JSON");
    let entries = value["data"].as_array().expect("filtered data");
    assert_eq!(entries.len(), 1);
    let entry = &entries[0];
    assert_eq!(entry["command"], "node.update");
    assert_eq!(entry["requires_session"], true);
    assert_eq!(entry["mutating"], true);
    let flags = entry["flags"].as_array().expect("flags array");
    let anchor = flags
        .iter()
        .find(|flag| flag["long"] == "anchor-mode")
        .expect("node.update --anchor-mode metadata");
    assert_eq!(
        anchor["possible_values"],
        serde_json::json!(["legacy", "pivot"])
    );
    assert_eq!(anchor["takes_value"], true);
    assert_eq!(anchor["required"], false);
    assert!(anchor["help"].as_str().is_some_and(|help| !help.is_empty()));

    let create = ninocut(&["capabilities", "--json", "node.create"]);
    assert!(create.status.success(), "node.create capabilities failed");
    let create_value: serde_json::Value =
        serde_json::from_slice(&create.stdout).expect("node.create capabilities JSON");
    let create_entries = create_value["data"].as_array().expect("node.create data");
    assert_eq!(create_entries.len(), 1);
    let create_flags = create_entries[0]["flags"].as_array().expect("node.create flags");
    for name in ["fill-gradient-center", "stroke-gradient-center"] {
        let flag = create_flags
            .iter()
            .find(|flag| flag["long"] == name)
            .unwrap_or_else(|| panic!("missing node.create --{name} metadata"));
        let help = flag["help"].as_str().expect("gradient center help");
        assert!(
            help.contains("node-local pixels") && help.contains("not normalized"),
            "--{name} help must document node-local pixel units: {help}"
        );
    }

    let global = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../skills/editor-cli/SKILL.md");
    let editor = fs::read_to_string(global).expect("read editor-cli skill");
    for required in [
        "capabilities --json",
        "anchor_mode",
        "style.color",
        "ping_pong",
        "--strict-warnings",
        "audio synth",
        "node import",
        "codec capabilities",
    ] {
        assert!(
            editor.contains(required),
            "editor-cli skill is missing required teaching section token {required}"
        );
    }
}
