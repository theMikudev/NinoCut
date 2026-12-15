use std::time::{SystemTime, UNIX_EPOCH};

use std::process::Command;

#[test]
fn resources_reports_the_budget_and_a_complete_split_plan() {
    let unique = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let root = std::env::temp_dir().join(format!(
        "ninocut-cli-resources-{}-{unique}",
        std::process::id()
    ));
    std::fs::create_dir_all(&root).unwrap();
    let config = root.join("resources.json");
    std::fs::write(
        &config,
        serde_json::json!({
            "budget": {
                "cpu_threads": 8,
                "ram_bytes": 8_589_934_592u64,
                "gpu_bytes": 16_106_127_360u64,
                "devices": [
                    {
                        "id": 0,
                        "name": "GPU A",
                        "dedicated_bytes": 8_589_934_592u64,
                        "backend": "vulkan",
                        "throughput_weight": 2
                    },
                    {
                        "id": 1,
                        "name": "GPU B",
                        "dedicated_bytes": 8_589_934_592u64,
                        "backend": "dx12",
                        "throughput_weight": 1
                    }
                ],
                "reserves": { "cpu_percent": 10, "ram_percent": 10, "gpu_percent": 10 }
            },
            "limits": {}
        })
        .to_string(),
    )
    .unwrap();

    let output = Command::new(env!("CARGO_BIN_EXE_ninocut"))
        .args([
            "resources",
            "--config",
            config.to_str().unwrap(),
            "--frames",
            "100:220",
            "--min-task-bytes",
            "1",
            "--json",
        ])
        .output()
        .expect("resource plan");
    assert!(
        output.status.success(),
        "resources failed: {}",
        String::from_utf8_lossy(&output.stdout)
    );
    let response: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(response["data"]["config"]["budget"]["cpu_threads"], 8);
    assert_eq!(response["data"]["plan"]["total_frames"], 120);
    let chunks = response["data"]["plan"]["chunks"].as_array().unwrap();
    assert_eq!(chunks.len(), 2);
    let mut cursor = 100;
    for chunk in chunks {
        assert_eq!(chunk["start"], cursor);
        cursor = chunk["end"].as_u64().unwrap();
    }
    assert_eq!(cursor, 220);
    assert_eq!(response["data"]["plan"]["merge"]["chunks"].as_array().unwrap().len(), 2);

    let probed = Command::new(env!("CARGO_BIN_EXE_ninocut"))
        .args(["resources", "--probe", "--json"])
        .output()
        .expect("probe resources");
    assert!(probed.status.success());
    let response: serde_json::Value = serde_json::from_slice(&probed.stdout).unwrap();
    assert!(
        response["data"]["probe"]["total_ram_bytes"]
            .as_u64()
            .unwrap_or(0)
            > 0
    );
    assert!(
        response["data"]["snapshot"]["available_ram_bytes"]
            .as_u64()
            .unwrap_or(0)
            > 0
    );

    let default = Command::new(env!("CARGO_BIN_EXE_ninocut"))
        .args(["resources", "--json"])
        .output()
        .expect("default resources");
    assert!(default.status.success());
    let response: serde_json::Value = serde_json::from_slice(&default.stdout).unwrap();
    assert_eq!(response["data"]["config"]["budget"]["cpu_threads"], 4);
    assert!(response["data"]["plan"].is_null());

    let _ = std::fs::remove_dir_all(root);
}