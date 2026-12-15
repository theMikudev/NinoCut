use std::io::Write;
use std::process::{Command, Stdio};

#[test]
fn mcp_stdio_exposes_the_cli_as_a_tool() {
    let mut child = Command::new(env!("CARGO_BIN_EXE_ninocut"))
        .arg("mcp")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("spawn mcp");
    let mut stdin = child.stdin.take().expect("stdin");
    for line in [
        r#"{"jsonrpc":"2.0","id":1,"method":"initialize"}"#,
        r#"{"jsonrpc":"2.0","method":"notifications/initialized"}"#,
        r#"{"jsonrpc":"2.0","id":2,"method":"tools/list"}"#,
        r#"{"jsonrpc":"2.0","id":3,"method":"tools/call","params":{"name":"ninocut","arguments":{"args":["version"]}}}"#,
    ] {
        writeln!(stdin, "{line}").unwrap();
    }
    drop(stdin);
    let output = child.wait_with_output().expect("mcp output");
    assert!(
        output.status.success(),
        "mcp failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    let lines: Vec<serde_json::Value> = String::from_utf8(output.stdout)
        .unwrap()
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect();
    assert_eq!(lines.len(), 3);
    assert_eq!(lines[0]["result"]["serverInfo"]["name"], "ninocut");
    assert_eq!(lines[1]["result"]["tools"][0]["name"], "ninocut");
    assert_eq!(lines[2]["result"]["isError"], false);
    let structured = &lines[2]["result"]["structuredContent"];
    assert_eq!(structured["ok"], true);
    assert_eq!(structured["command"], "version");
}