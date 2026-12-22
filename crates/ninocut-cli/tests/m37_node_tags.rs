//! M37 semantic node tag CLI coverage: create/update/clear, query filters,
//! outputs, context, capabilities, and typed validation errors.

mod common;

use std::path::PathBuf;
use std::process::Output;

use common::TestSession;
use serde_json::{json, Value};

fn session_output(session: &TestSession, args: &[&str]) -> Output {
    session
        .command()
        .args(args)
        .arg("--session-id")
        .arg(&session.id)
        .arg("--json")
        .output()
        .expect("run ninocut session command")
}

fn ok(session: &TestSession, args: &[&str]) -> Value {
    let output = session_output(session, args);
    let value = common::json(&output);
    assert!(
        output.status.success(),
        "command failed: {args:?}\nstdout: {}\nstderr: {}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(value["ok"], true, "unexpected error envelope: {value}");
    value["data"].clone()
}

fn global(session: &TestSession, args: &[&str]) -> Value {
    let output = session.command().args(args).output().expect("run global command");
    let value = common::json(&output);
    assert!(
        output.status.success(),
        "global command failed: {args:?}\nstdout: {}\nstderr: {}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(value["ok"], true, "unexpected error envelope: {value}");
    value["data"].clone()
}

fn err(session: &TestSession, args: &[&str], code: &str) -> Value {
    let output = session_output(session, args);
    let value = common::json(&output);
    assert!(
        !output.status.success(),
        "command unexpectedly succeeded: {args:?}\n{value}"
    );
    assert_eq!(value["ok"], false, "expected failure envelope: {value}");
    assert_eq!(value["error"]["code"], code, "wrong error code: {value}");
    value
}

fn create_project(session: &TestSession, name: &str) -> PathBuf {
    let data = ok(session, &["project", "create", name]);
    PathBuf::from(data["project"].as_str().expect("project path"))
}

fn ids(data: &Value) -> Vec<&str> {
    data["nodes"]
        .as_array()
        .expect("nodes array")
        .iter()
        .map(|node| node["id"].as_str().expect("node id"))
        .collect()
}

#[test]
fn semantic_node_tags_create_update_clear_query_context_and_capabilities() {
    let session = TestSession::new("m37-node-tags");
    let project = create_project(&session, "NodeTags");
    ok(
        &session,
        &[
            "project", "update", "--width", "100", "--height", "100", "--fps", "30",
        ],
    );

    // Create with repeatable --tag; CLI input is trimmed and lowercased.
    let stage = ok(
        &session,
        &[
            "node",
            "create",
            "--kind",
            "group",
            "--id",
            "stage",
            "--tag",
            "  Hero ",
            "--tag",
            "CAMERA.PRIMARY",
        ],
    );
    assert_eq!(
        stage["node"]["tags"],
        json!(["hero", "camera.primary"])
    );
    ok(
        &session,
        &[
            "node", "create", "--kind", "rect", "--id", "bg", "--parent", "stage",
            "--size", "100,100", "--fill", "#000000",
        ],
    );
    let bg = ok(&session, &["node", "show", "bg"]);
    assert!(bg["node"].get("tags").is_none());
    let title = ok(
        &session,
        &[
            "node",
            "create",
            "--kind",
            "text",
            "--id",
            "title",
            "--parent",
            "stage",
            "--content",
            "Hello",
            "--font-size",
            "16",
            "--tag",
            "title",
            "--tag",
            "hero.product.logo",
        ],
    );
    assert_eq!(title["node"]["tags"], json!(["title", "hero.product.logo"]));
    ok(
        &session,
        &[
            "node", "create", "--kind", "rect", "--id", "cta", "--parent", "stage",
            "--size", "20,10", "--fill", "#ff0000", "--tag", "primary", "--tag", "hero.cta",
        ],
    );
    ok(
        &session,
        &[
            "node",
            "create",
            "--kind",
            "text",
            "--id",
            "voice",
            "--parent",
            "stage",
            "--content",
            "Voice",
            "--font-size",
            "12",
            "--tag",
            "audio.voiceover",
        ],
    );
    ok(
        &session,
        &[
            "node", "create", "--kind", "rect", "--id", "plain", "--parent", "stage",
            "--size", "4,4", "--fill", "#00ff00",
        ],
    );

    // Scene JSON persists tags only when non-empty; old nodes have no tags key.
    let project_json = std::fs::read_to_string(&project).expect("read project");
    assert!(project_json.contains("\"tags\""));
    let project_value: Value = serde_json::from_str(&project_json).expect("project JSON");
    assert_eq!(
        project_value["scene"]["nodes"]["stage"]["tags"],
        json!(["hero", "camera.primary"])
    );
    assert!(project_value["scene"]["nodes"]["plain"].get("tags").is_none());

    // show (static + sampled effective node), list, and tree include tags.
    let shown = ok(&session, &["node", "show", "stage"]);
    assert_eq!(shown["node"]["tags"], json!(["hero", "camera.primary"]));
    let shown_frame = ok(&session, &["node", "show", "stage", "--frame", "0"]);
    assert_eq!(
        shown_frame["effective"]["node"]["tags"],
        json!(["hero", "camera.primary"])
    );
    let listed = ok(&session, &["node", "list"]);
    let list_nodes = listed["nodes"].as_array().expect("node list");
    let listed_stage = list_nodes
        .iter()
        .find(|node| node["id"] == "stage")
        .expect("listed stage");
    assert_eq!(listed_stage["tags"], json!(["hero", "camera.primary"]));
    let listed_plain = list_nodes
        .iter()
        .find(|node| node["id"] == "plain")
        .expect("listed plain");
    assert!(listed_plain.get("tags").is_none());
    let tree = ok(&session, &["node", "tree"]);
    let tree_root = &tree["tree"][0];
    assert_eq!(tree_root["id"], "stage");
    assert_eq!(tree_root["tags"], json!(["hero", "camera.primary"]));
    assert_eq!(
        tree_root["children"][1]["tags"],
        json!(["title", "hero.product.logo"])
    );

    // Exact --tag is case-insensitive on input but exact on stored canonical tags.
    let exact_hero = ok(&session, &["node", "query", "--tag", "HERO"]);
    assert_eq!(ids(&exact_hero), vec!["stage"]);
    assert_eq!(
        exact_hero["nodes"][0]["tags"],
        json!(["hero", "camera.primary"])
    );
    assert_eq!(exact_hero["filters"]["tags"], json!(["hero"]));
    assert_eq!(exact_hero["filters"]["tag_prefixes"], json!([]));

    // --tag-prefix matches the tag itself and dotted relationship descendants.
    let prefix_hero = ok(&session, &["node", "query", "--tag-prefix", "Hero"]);
    assert_eq!(ids(&prefix_hero), vec!["stage", "title", "cta"]);
    assert_eq!(prefix_hero["filters"]["tag_prefixes"], json!(["hero"]));
    let prefix_product = ok(&session, &["node", "query", "--tag-prefix", "hero.product"]);
    assert_eq!(ids(&prefix_product), vec!["title"]);
    let prefix_audio = ok(&session, &["node", "query", "--tag-prefix", "audio"]);
    assert_eq!(ids(&prefix_audio), vec!["voice"]);
    assert_eq!(prefix_audio["nodes"][0]["tags"], json!(["audio.voiceover"]));

    // Repeated filters AND together and compose with existing filters; missing
    // tags stay absent from query entries and traversal order stays preorder.
    let and_tags = ok(
        &session,
        &["node", "query", "--tag", "hero", "--tag", "primary"],
    );
    assert_eq!(and_tags["count"], 0);
    let and_prefix_tag = ok(
        &session,
        &[
            "node",
            "query",
            "--tag-prefix",
            "hero",
            "--tag",
            "primary",
        ],
    );
    assert_eq!(ids(&and_prefix_tag), vec!["cta"]);
    let text_prefix = ok(
        &session,
        &[
            "node",
            "query",
            "--tag-prefix",
            "hero",
            "--kind",
            "text",
        ],
    );
    assert_eq!(ids(&text_prefix), vec!["title"]);
    let all = ok(&session, &["node", "query"]);
    let plain_entry = all["nodes"]
        .as_array()
        .expect("query nodes")
        .iter()
        .find(|node| node["id"] == "plain")
        .expect("queried plain");
    assert!(plain_entry.get("tags").is_none());

    // Invalid query filters are typed invalid_argument errors.
    let bad_query = err(&session, &["node", "query", "--tag", "bad tag"], "invalid_argument");
    assert!(bad_query["error"]["message"]
        .as_str()
        .unwrap()
        .contains("tags[0]"));
    let bad_prefix = err(
        &session,
        &["node", "query", "--tag-prefix", "hero."],
        "invalid_argument",
    );
    assert!(bad_prefix["error"]["message"]
        .as_str()
        .unwrap()
        .contains("tag_prefixes[0]"));

    // Project context node list and focused detail include tags when present.
    let context = ok(&session, &["project", "context"]);
    let context_nodes = context["scene"]["nodes"].as_array().expect("context nodes");
    let context_stage = context_nodes
        .iter()
        .find(|node| node["id"] == "stage")
        .expect("context stage");
    assert_eq!(context_stage["tags"], json!(["hero", "camera.primary"]));
    let context_plain = context_nodes
        .iter()
        .find(|node| node["id"] == "plain")
        .expect("context plain");
    assert!(context_plain.get("tags").is_none());
    let focused = ok(&session, &["project", "context", "--node", "stage"]);
    assert_eq!(focused["node"]["tags"], json!(["hero", "camera.primary"]));

    // --tag replaces the full tag list; --clear-tags removes all tags.
    let replaced = ok(&session, &["node", "update", "cta", "--tag", "Primary"]);
    assert_eq!(replaced["node"]["tags"], json!(["primary"]));
    assert_eq!(
        ids(&ok(&session, &["node", "query", "--tag-prefix", "hero"])),
        vec!["stage", "title"]
    );
    let cleared = ok(&session, &["node", "update", "cta", "--clear-tags"]);
    assert!(cleared["node"].get("tags").is_none());
    let cleared_show = ok(&session, &["node", "show", "cta"]);
    assert!(cleared_show["node"].get("tags").is_none());
    assert_eq!(
        ok(&session, &["node", "query", "--tag", "primary"])["count"],
        0
    );
    let cleared_file = std::fs::read_to_string(&project).expect("read project after clear");
    let cleared_json: Value = serde_json::from_str(&cleared_file).expect("cleared project JSON");
    assert!(cleared_json["scene"]["nodes"]["cta"].get("tags").is_none());

    // Clear conflicts with --tag; invalid and duplicate tags are rejected
    // transactionally with node/field paths and do not modify the node.
    let conflict = err(
        &session,
        &[
            "node",
            "update",
            "title",
            "--tag",
            "hero",
            "--clear-tags",
        ],
        "invalid_argument",
    );
    assert!(conflict["error"]["message"]
        .as_str()
        .unwrap()
        .contains("--clear-tags conflicts with --tag"));
    let duplicate = err(
        &session,
        &["node", "update", "title", "--tag", "hero", "--tag", "HERO"],
        "invalid_argument",
    );
    let duplicate_message = duplicate["error"]["message"].as_str().unwrap();
    assert!(duplicate_message.contains("invalid node `title` field `tags[1]`"));
    assert!(duplicate_message.contains("duplicate tag `hero`"));
    for bad in ["bad tag", ".hero", "hero.", "hero..primary", "héro"] {
        let error = err(
            &session,
            &["node", "create", "--kind", "group", "--id", "bad", "--tag", bad],
            "invalid_argument",
        );
        let message = error["error"]["message"].as_str().unwrap();
        assert!(
            message.contains("invalid node `bad` field `tags[0]`"),
            "{bad:?}: {message}"
        );
    }
    let long_tag = "a".repeat(65);
    let too_long = err(
        &session,
        &[
            "node", "update", "title", "--tag", long_tag.as_str(),
        ],
        "invalid_argument",
    );
    assert!(too_long["error"]["message"]
        .as_str()
        .unwrap()
        .contains("tags[0]"));
    let many_args: Vec<String> = (0..33).map(|index| format!("tag{index}")).collect();
    let mut many_command: Vec<&str> = vec!["node", "update", "title"];
    for tag in &many_args {
        many_command.push("--tag");
        many_command.push(tag);
    }
    let too_many = err(&session, &many_command, "invalid_argument");
    assert!(too_many["error"]["message"]
        .as_str()
        .unwrap()
        .contains("field `tags`"));
    assert_eq!(
        ok(&session, &["node", "show", "title"])["node"]["tags"],
        json!(["title", "hero.product.logo"])
    );

    // Capabilities expose the additive tag/query flags and help text.
    let create_caps = global(&session, &["capabilities", "--json", "node.create"]);
    let create_flags = create_caps[0]["flags"].as_array().expect("create flags");
    let tag_flag = create_flags
        .iter()
        .find(|flag| flag["long"] == "tag")
        .expect("node.create --tag metadata");
    assert_eq!(tag_flag["takes_value"], true);
    assert!(tag_flag["help"]
        .as_str()
        .is_some_and(|help| help.contains("Semantic")));
    assert!(create_flags
        .iter()
        .any(|flag| flag["long"] == "clear-tags"));
    let update_caps = global(&session, &["capabilities", "--json", "node.update"]);
    let update_flags = update_caps[0]["flags"].as_array().expect("update flags");
    assert!(update_flags.iter().any(|flag| flag["long"] == "tag"));
    assert!(update_flags.iter().any(|flag| flag["long"] == "clear-tags"));
    let query_caps = global(&session, &["capabilities", "--json", "node.query"]);
    let query_flags = query_caps[0]["flags"].as_array().expect("query flags");
    let query_tag = query_flags
        .iter()
        .find(|flag| flag["long"] == "tag")
        .expect("node.query --tag metadata");
    assert_eq!(query_tag["takes_value"], true);
    let query_prefix = query_flags
        .iter()
        .find(|flag| flag["long"] == "tag-prefix")
        .expect("node.query --tag-prefix metadata");
    assert!(query_prefix["help"]
        .as_str()
        .is_some_and(|help| help.contains("PREFIX")));

    let validation = ok(&session, &["project", "validate"]);
    assert_eq!(validation["valid"], true);
}

#[test]
fn invalid_project_tags_fail_load_with_typed_error_and_node_field_path() {
    let session = TestSession::new("m37-invalid-tags");
    let project = create_project(&session, "InvalidTags");
    ok(
        &session,
        &[
            "node", "create", "--kind", "group", "--id", "stage", "--tag", "hero",
        ],
    );
    let mut document: Value =
        serde_json::from_str(&std::fs::read_to_string(&project).expect("read project"))
            .expect("project JSON");
    document["scene"]["nodes"]["stage"]["tags"] = json!(["Hero"]);
    std::fs::write(
        &project,
        serde_json::to_string_pretty(&document).expect("project JSON text"),
    )
    .expect("write invalid project");
    let error = err(&session, &["node", "show", "stage"], "invalid_argument");
    let message = error["error"]["message"].as_str().unwrap();
    assert!(message.contains("invalid node 'stage'"), "{message}");
    assert!(message.contains("tags[0]"), "{message}");
}
