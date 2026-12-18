mod common;

use std::path::PathBuf;
use std::process::Command;

fn run(args: &[&str], envs: &[(&str, String)]) -> std::process::Output {
    let mut command = Command::new(env!("CARGO_BIN_EXE_ninocut"));
    command.args(args);
    for (key, value) in envs {
        command.env(key, value);
    }
    command.output().expect("run ninocut")
}

fn write_skills_plugin(source: &PathBuf) {
    std::fs::create_dir_all(source.join("skills").join("ui")).unwrap();
    std::fs::write(source.join("plugin.wasm"), b"\0asm\x01\0\0\0").unwrap();
    std::fs::write(
        source.join("marketplace.json"),
        serde_json::json!({
            "schema": "ninocut.plugin/v3",
            "id": "com.example.skills",
            "name": "Skills Plugin",
            "type": "effect",
            "author": "NinoCut tests",
            "license": "MIT",
            "skills": ["SKILL.md", "skills/ui/SKILL.md"],
            "effect": {
                "name": "Skills Effect",
                "description": "Fixture",
                "params": [
                    { "name": "intensity", "type": "float", "default": 1.0, "min": 0.0, "max": 2.0 }
                ]
            }
        })
        .to_string(),
    )
    .unwrap();
    std::fs::write(source.join("SKILL.md"), "# Root skill\n").unwrap();
    std::fs::write(source.join("skills").join("ui").join("SKILL.md"), "# UI skill\n").unwrap();
}

#[test]
fn get_skills_extracts_enabled_plugin_skills_and_reports_installed_skills() {
    let root = common::unique_root("plugin-skills");
    let plugin_root = root.join("plugins");
    let source = root.join("source");
    write_skills_plugin(&source);
    let envs = [(
        "NINOCUT_PLUGIN_ROOT",
        plugin_root.display().to_string(),
    )];

    let install = run(
        &[
            "plugin",
            "install",
            source.to_str().unwrap(),
            "--version",
            "1.0.0",
            "--json",
        ],
        &envs,
    );
    assert!(
        install.status.success(),
        "plugin install failed: stdout={} stderr={}",
        String::from_utf8_lossy(&install.stdout),
        String::from_utf8_lossy(&install.stderr)
    );
    let value = common::json(&install);
    assert_eq!(
        common::ok(&value)["skills"],
        serde_json::json!(["SKILL.md", "skills/ui/SKILL.md"])
    );
    let list = run(&["plugin", "list", "--json"], &envs);
    assert!(list.status.success());
    let value = common::json(&list);
    assert_eq!(
        value["data"][0]["skills"],
        serde_json::json!(["SKILL.md", "skills/ui/SKILL.md"])
    );
    assert_eq!(value["data"][0]["enabled"], true);

    let destination = root.join("extracted");
    let extracted = run(
        &[
            "--get-skills",
            "--dir",
            destination.to_str().unwrap(),
            "--json",
        ],
        &envs,
    );
    assert!(
        extracted.status.success(),
        "--get-skills failed: stdout={} stderr={}",
        String::from_utf8_lossy(&extracted.stdout),
        String::from_utf8_lossy(&extracted.stderr)
    );
    let value = common::json(&extracted);
    let data = common::ok(&value);
    assert_eq!(data["written"], 11);
    let skills: Vec<&str> = data["skills"]
        .as_array()
        .unwrap()
        .iter()
        .map(|item| item.as_str().unwrap())
        .collect();
    assert_eq!(skills.len(), 10);
    assert!(skills.contains(&"plugin-com.example.skills"));
    assert!(skills.contains(&"plugin-com.example.skills-ui"));
    let files: Vec<&str> = data["files"]
        .as_array()
        .unwrap()
        .iter()
        .map(|item| item.as_str().unwrap())
        .collect();
    assert!(files.contains(&"skills/plugin-com.example.skills/SKILL.md"));
    assert!(files.contains(&"skills/plugin-com.example.skills-ui/SKILL.md"));
    assert_eq!(
        std::fs::read_to_string(
            destination
                .join("skills")
                .join("plugin-com.example.skills")
                .join("SKILL.md")
        )
        .unwrap(),
        "# Root skill\n"
    );
    assert_eq!(
        std::fs::read_to_string(
            destination
                .join("skills")
                .join("plugin-com.example.skills-ui")
                .join("SKILL.md")
        )
        .unwrap(),
        "# UI skill\n"
    );

    let disable = run(
        &["plugin", "disable", "com.example.skills", "--json"],
        &envs,
    );
    assert!(disable.status.success());
    let disabled_destination = root.join("extracted-disabled");
    let disabled = run(
        &[
            "--get-skills",
            "--dir",
            disabled_destination.to_str().unwrap(),
            "--json",
        ],
        &envs,
    );
    assert!(disabled.status.success());
    let value = common::json(&disabled);
    let data = common::ok(&value);
    assert_eq!(data["written"], 9);
    assert_eq!(data["skills"].as_array().unwrap().len(), 8);
    assert!(!disabled_destination
        .join("skills")
        .join("plugin-com.example.skills")
        .exists());

    let missing_root = root.join("missing-plugin-root");
    let clean_envs = [(
        "NINOCUT_PLUGIN_ROOT",
        missing_root.display().to_string(),
    )];
    let clean_destination = root.join("extracted-clean");
    let clean = run(
        &[
            "--get-skills",
            "--dir",
            clean_destination.to_str().unwrap(),
            "--json",
        ],
        &clean_envs,
    );
    assert!(clean.status.success());
    let value = common::json(&clean);
    let data = common::ok(&value);
    assert_eq!(data["written"], 9);
    assert_eq!(data["skills"].as_array().unwrap().len(), 8);
    assert!(!missing_root.exists());

    let _ = std::fs::remove_dir_all(root);
}

#[test]
fn install_json_reports_official_command_hint_and_non_interactive_notice() {
    let root = common::unique_root("install-official-hint");
    let plugin_root = root.join("plugins");
    let cache = root.join("cache");
    let envs = [
        ("NINOCUT_PLUGIN_ROOT", plugin_root.display().to_string()),
        ("NINOCUT_PLUGIN_CACHE", cache.display().to_string()),
        ("NINOCUT_GITHUB_API_BASE", "http://127.0.0.1:9".to_string()),
    ];

    let install_root = root.join("install-json");
    let json_install = run(
        &[
            "install",
            "--path",
            install_root.to_str().unwrap(),
            "--no-path",
            "--json",
        ],
        &envs,
    );
    assert!(
        json_install.status.success(),
        "json install failed: stdout={} stderr={}",
        String::from_utf8_lossy(&json_install.stdout),
        String::from_utf8_lossy(&json_install.stderr)
    );
    let value = common::json(&json_install);
    let data = common::ok(&value);
    assert_eq!(
        data["official_plugins_command"],
        "ninocut plugin install-official --json"
    );
    assert!(data.get("official_suite").is_none());
    assert!(!plugin_root.exists(), "JSON install must not touch plugins");

    let human_root = root.join("install-human");
    let human_install = run(
        &[
            "install",
            "--path",
            human_root.to_str().unwrap(),
            "--no-path",
        ],
        &envs,
    );
    assert!(
        human_install.status.success(),
        "human install failed: stdout={} stderr={}",
        String::from_utf8_lossy(&human_install.stdout),
        String::from_utf8_lossy(&human_install.stderr)
    );
    let stdout = String::from_utf8_lossy(&human_install.stdout);
    assert!(stdout.contains("NOT bundled"), "missing bundled notice: {stdout}");
    assert!(
        stdout.contains("ninocut plugin install-official --json"),
        "missing official command hint: {stdout}"
    );
    assert!(
        stdout.contains("--dry-run"),
        "missing dry-run hint: {stdout}"
    );
    assert!(!plugin_root.exists(), "non-interactive install must not touch plugins");

    let _ = std::fs::remove_dir_all(root);
}
