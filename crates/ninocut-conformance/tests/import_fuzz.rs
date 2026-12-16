use std::panic::{catch_unwind, AssertUnwindSafe};

use ninocut_conformance::{
    glb_fixture_bytes, mutate_ascii, mutate_bytes, DeterministicRng, FUZZ_MUTATIONS,
};
use serde_json::{json, Value};

fn catch<R>(label: &str, iteration: usize, operation: impl FnOnce() -> R) -> R {
    match catch_unwind(AssertUnwindSafe(operation)) {
        Ok(value) => value,
        Err(_) => panic!("{label} panicked at iteration {iteration}"),
    }
}

#[test]
fn glb_import_never_panics_on_mutations() {
    let seed = glb_fixture_bytes().expect("build GLB fixture");
    assert!(
        ninocut_3d::import_bytes(&seed, None).is_ok(),
        "the unmutated GLB fixture must import"
    );

    let mut rng = DeterministicRng::new(0x3D_C0_0F_1);
    for iteration in 0..FUZZ_MUTATIONS {
        let mutated = mutate_bytes(&seed, &mut rng);
        let result = catch("glTF/GLB import_bytes", iteration, || {
            ninocut_3d::import_bytes(&mutated, None)
        });
        match result {
            Ok(scene) => assert_eq!(scene.asset.version, "2.0"),
            Err(_error) => {}
        }
    }
}

#[test]
fn otio_import_never_panics_on_mutations() {
    let seed = ninocut_otio::timeline_to_json(&ninocut_otio::Timeline::new("Conformance"))
        .expect("serialize minimal OTIO timeline");
    assert!(ninocut_otio::io::timeline_from_json(&seed).is_ok());

    let mut rng = DeterministicRng::new(0x07_10_00_01);
    for iteration in 0..FUZZ_MUTATIONS {
        let mutated = mutate_ascii(&seed, &mut rng);
        let result = catch("OTIO timeline_from_json", iteration, || {
            ninocut_otio::io::timeline_from_json(&mutated)
        });
        let _typed = result.map(|timeline| timeline.name);
    }

    // Targeted structural damage in addition to the seeded mutations.
    let targeted = [
        "",
        "not json",
        "[]",
        "{}",
        r#"{"OTIO_SCHEMA":"Timeline.1"}"#,
        r#"{"OTIO_SCHEMA":"Timeline.1","tracks":null}"#,
        r#"{"OTIO_SCHEMA":"Timeline.1","tracks":{"OTIO_SCHEMA":"Stack.1","children":[]}}"#,
        r#"{"OTIO_SCHEMA":"Timeline.1","tracks":{"OTIO_SCHEMA":"Stack.1","children":[{"OTIO_SCHEMA":"Clip.2","source_range":null}]}}"#,
    ];
    for (index, raw) in targeted.iter().enumerate() {
        let result = catch("OTIO targeted import", index, || {
            ninocut_otio::io::timeline_from_json(raw)
        });
        let _typed = result;
    }
}

#[test]
fn html_compile_never_panics_on_mutations() {
    const HTML_SEED: &str = r#"<body style="margin:0"><div id="card" class="card" style="width:200px;height:100px;border-radius:8px;background-image:linear-gradient(90deg,#ff0000,#0000ff)"><span>Hello <b>conformance</b></span></div></body>"#;
    const CSS_SEED: &str = r#".card { color: #ffffff; display: flex; align-items: center; padding: 8px; box-shadow: 0 2px 4px #000000; } @keyframes pulse { from { opacity: 0.5; } to { opacity: 1.0; } }"#;
    let options = ninocut_html::CompileOptions {
        max_elements: 4_096,
        ..ninocut_html::CompileOptions::default()
    };

    let mut rng = DeterministicRng::new(0x48_54_4D_4C);
    for iteration in 0..FUZZ_MUTATIONS {
        let html = mutate_ascii(HTML_SEED, &mut rng);
        let css = mutate_ascii(CSS_SEED, &mut rng);
        let result = catch("HTML compile", iteration, || {
            ninocut_html::compile(&html, &[css.as_str()], &options)
        });
        let _typed = result.map(|compilation| compilation.diagnostics.len());
    }

    let targeted = [
        ("<div", ""),
        ("<div><span></div>", ".card {"),
        ("<style>@keyframes {</style><div>", ""),
        (r#"<div style="width:">"#, ".x { color: }"),
        ("<body><div></body></div>", "@media { .x { color: red; } }"),
        (
            r#"<div style="background-image:linear-gradient()">"#,
            ".x { background-image: radial-gradient(circle); }",
        ),
    ];
    for (index, (html, css)) in targeted.iter().enumerate() {
        let result = catch("HTML targeted compile", index, || {
            ninocut_html::compile(html, &[css], &options)
        });
        let _typed = result;
    }
}

fn valid_manifest() -> Value {
    json!({
        "schema": "ninocut.plugin/v2",
        "id": "com.example.blur",
        "name": "Blur Pro",
        "type": "effect",
        "description": "Golden conformance effect",
        "author": "NinoCut",
        "license": "MIT",
        "effect": {
            "name": "Blur",
            "description": "Gaussian blur",
            "params": [
                {
                    "name": "radius",
                    "type": "float",
                    "default": 0.5,
                    "min": 0.0,
                    "max": 1.0,
                    "description": "Blur radius"
                }
            ]
        }
    })
}

#[test]
fn plugin_manifest_parsing_never_panics_on_mutations() {
    let valid = valid_manifest();
    let seed = serde_json::to_string(&valid).expect("serialize manifest");
    assert!(ninocut_plugins::PluginManifest::from_json(&seed).is_ok());

    let mut rng = DeterministicRng::new(0x50_4C_55_47);
    let temp = tempfile::tempdir().expect("create manifest temp dir");
    for iteration in 0..FUZZ_MUTATIONS {
        let mutated = mutate_ascii(&seed, &mut rng);
        let result = catch("PluginManifest::from_json", iteration, || {
            ninocut_plugins::PluginManifest::from_json(&mutated)
        });
        let _typed = result;

        if iteration < 100 {
            let path = temp.path().join(format!("plugin-{iteration}.json"));
            std::fs::write(&path, &mutated).expect("write mutated manifest");
            let from_path = catch("PluginManifest::from_path", iteration, || {
                ninocut_plugins::PluginManifest::from_path(&path)
            });
            let _typed = from_path;
        }
    }

    let missing = ninocut_plugins::PluginManifest::from_path(&temp.path().join("missing.json"));
    assert!(missing.is_err());

    let mut malformed = Vec::new();
    let mut value = valid_manifest();
    value["schema"] = json!("ninocut.plugin/v99");
    malformed.push(value);
    let mut value = valid_manifest();
    value["type"] = json!("renderer");
    malformed.push(value);
    let mut value = valid_manifest();
    value["name"] = json!("   ");
    malformed.push(value);
    value = valid_manifest();
    value["capabilities"] = json!(["effect"]);
    malformed.push(value);
    let mut value = valid_manifest();
    value["effect"] = json!(null);
    malformed.push(value);
    let mut value = valid_manifest();
    value["effect"]["name"] = json!("");
    malformed.push(value);
    let mut value = valid_manifest();
    value["effect"]["params"][0]["name"] = json!("1bad");
    malformed.push(value);
    let mut value = valid_manifest();
    value["effect"]["params"][0]["type"] = json!("int");
    malformed.push(value);
    let mut value = valid_manifest();
    value["effect"]["params"][0]["min"] = json!(2.0);
    malformed.push(value);
    let mut value = valid_manifest();
    value["effect"]["params"][0]["default"] = json!(5.0);
    malformed.push(value);
    let mut value = valid_manifest();
    value["id"] = json!("../escape");
    malformed.push(value);
    let mut value = valid_manifest();
    let duplicate = valid_manifest();
    value["effect"]["params"] = json!([
        duplicate["effect"]["params"][0].clone(),
        duplicate["effect"]["params"][0].clone()
    ]);
    malformed.push(value);

    for (index, value) in malformed.iter().enumerate() {
        let raw = serde_json::to_string(value).expect("serialize malformed manifest");
        let result = catch("PluginManifest malformed fields", index, || {
            ninocut_plugins::PluginManifest::from_json(&raw)
        });
        assert!(
            result.is_err(),
            "malformed manifest {index} was accepted: {raw}"
        );
    }
}