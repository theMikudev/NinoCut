use ninocut_js::{
    BudgetResource, HostNode, JsConfig, JsError, JsHost, JsRuntime, MemoryHost, NodeId,
    ResourceLimits,
};
use serde_json::{json, Value};

fn id(value: &str) -> NodeId {
    NodeId::new(value).unwrap()
}

fn base_host() -> MemoryHost {
    let html = id("html");
    let body = id("body");
    let root = id("root");
    MemoryHost::from_nodes(vec![
        HostNode::new("html", "html")
            .unwrap()
            .with_attribute("id", "html"),
        HostNode::new("body", "body")
            .unwrap()
            .with_parent(html)
            .with_attribute("id", "body"),
        HostNode::new("root", "div")
            .unwrap()
            .with_parent(body)
            .with_attribute("id", "root"),
        HostNode::new("title", "h1")
            .unwrap()
            .with_parent(root.clone())
            .with_attribute("id", "title")
            .with_text("Old title"),
        HostNode::new("list", "ul")
            .unwrap()
            .with_parent(root)
            .with_attribute("id", "list"),
        HostNode::new("item-1", "li")
            .unwrap()
            .with_parent(id("list"))
            .with_attribute("id", "item-1")
            .with_attribute("data-kind", "primary")
            .with_class("item")
            .with_class("active"),
        HostNode::new("item-2", "li")
            .unwrap()
            .with_parent(id("list"))
            .with_attribute("id", "item-2")
            .with_attribute("data-kind", "secondary")
            .with_class("item"),
        HostNode::new("btn", "button")
            .unwrap()
            .with_parent(id("root"))
            .with_attribute("id", "btn")
            .with_text("Click")
            .with_class("btn"),
    ])
    .unwrap()
}

fn runtime_with(host: MemoryHost, config: JsConfig) -> JsRuntime<MemoryHost> {
    JsRuntime::new(host, config).unwrap()
}

fn runtime() -> JsRuntime<MemoryHost> {
    runtime_with(base_host(), JsConfig::default())
}

fn json_result(runtime: &mut JsRuntime<MemoryHost>, source: &str) -> Value {
    runtime
        .eval_script(source)
        .unwrap()
        .json
        .unwrap_or(Value::Null)
}

#[test]
fn eval_returns_json_and_captures_console() {
    let mut runtime = runtime();
    let result = runtime.eval_script("1 + 2;").unwrap();
    assert_eq!(result.json, Some(json!(3)));
    assert_eq!(result.display, "3");

    let circular = runtime
        .eval_script("var object = { a: 1 }; object.self = object; object;")
        .unwrap();
    assert_eq!(circular.json, Some(json!({ "a": 1 })));
    runtime
        .eval_script(
            "globalThis.side = 0; var getter = {}; Object.defineProperty(getter, 'x', { enumerable: true, get: function () { side = 1; return 1; } }); getter;",
        )
        .unwrap();
    assert_eq!(json_result(&mut runtime, "side"), json!(0));

    runtime
        .eval_script("console.log('hello', 42); console.warn('careful');")
        .unwrap();
    let console = runtime.take_console();
    assert_eq!(console.len(), 2);
    assert_eq!(console[0].message, "hello 42");
    assert_eq!(console[0].timestamp_ms, 0);
    assert_eq!(
        console[1].level,
        ninocut_js::ConsoleLevel::Warn
    );
    assert!(runtime.console().is_empty());
}

#[test]
fn scripts_mutate_host_text_attributes_styles_and_classes() {
    let mut runtime = runtime();
    runtime
        .eval_script(
            r#"
            const title = document.getElementById("title");
            title.textContent = "New title";
            title.setAttribute("data-state", "ready");
            title.style.color = "red";
            title.style.setProperty("font-size", "20px");
            title.classList.add("highlight");
            document.getElementById("btn").className = "btn primary";
            document.getElementById("btn").style.cssText = "border-width: 2px; color: blue";
            ninocut.requestRedraw();
            "#,
        )
        .unwrap();

    let title = runtime.host().node(&id("title")).unwrap();
    assert_eq!(title.text, "New title");
    assert_eq!(
        title.attributes.get("data-state").map(String::as_str),
        Some("ready")
    );
    assert_eq!(title.styles.get("color").map(String::as_str), Some("red"));
    assert_eq!(
        title.styles.get("font-size").map(String::as_str),
        Some("20px")
    );
    assert!(title.classes.iter().any(|class| class == "highlight"));

    let button = runtime.host().node(&id("btn")).unwrap();
    assert_eq!(button.classes, vec!["btn", "primary"]);
    assert_eq!(
        button.styles.get("border-width").map(String::as_str),
        Some("2px")
    );
    assert_eq!(
        button.styles.get("color").map(String::as_str),
        Some("blue")
    );

    let changes = runtime.changes();
    assert!(changes.dirty);
    assert!(changes.host_mutations >= 8);
    assert!(changes.redraw_requests >= 8);
    assert!(runtime.host().redraw_count() >= 8);

    let taken = runtime.take_changes();
    assert!(taken.dirty);
    assert!(!runtime.changes().dirty);
    assert_eq!(runtime.changes().revision, taken.revision);
}

#[test]
fn selector_subset_queries_in_document_order() {
    let mut runtime = runtime();
    assert_eq!(json_result(&mut runtime, "document.querySelectorAll('.item').length"), json!(2));
    assert_eq!(
        json_result(&mut runtime, "document.querySelector('#item-2').id"),
        json!("item-2")
    );
    assert_eq!(
        json_result(&mut runtime, "document.querySelector('li.active').id"),
        json!("item-1")
    );
    assert_eq!(
        json_result(&mut runtime, "document.querySelector('#list .active').id"),
        json!("item-1")
    );
    assert_eq!(
        json_result(&mut runtime, "document.querySelector('[data-kind=\"secondary\"]').id"),
        json!("item-2")
    );
    assert_eq!(
        json_result(&mut runtime, "document.querySelectorAll('#list li.item').length"),
        json!(2)
    );
    assert_eq!(
        json_result(&mut runtime, "document.body.id + '/' + document.documentElement.id"),
        json!("body/html")
    );

    let err = runtime
        .eval_script("document.querySelectorAll('li:first-child');")
        .unwrap_err();
    assert_eq!(err.code(), ninocut_js::JsErrorCode::ExecutionError);
}

#[test]
fn virtual_timers_fire_in_deadline_and_registration_order() {
    let mut runtime = runtime();
    runtime
        .eval_script(
            r#"
            globalThis.order = [];
            var interval = setInterval(function () {
                order.push("i" + ninocut.now());
                if (order.filter(function (x) { return x.charAt(0) === "i"; }).length >= 2) {
                    clearInterval(interval);
                }
            }, 5);
            setTimeout(function () { order.push("a"); }, 20);
            setTimeout(function () { order.push("b"); }, 10);
            setTimeout(function () { order.push("c"); }, 10);
            "#,
        )
        .unwrap();
    assert_eq!(runtime.pending_timers(), 4);
    assert_eq!(runtime.now_ms(), 0);

    let report = runtime.advance_by(20).unwrap();
    assert_eq!(runtime.now_ms(), 20);
    assert_eq!(report.timers_fired, 5);
    assert_eq!(runtime.pending_timers(), 0);
    assert_eq!(
        json_result(&mut runtime, "JSON.stringify(order)"),
        json!(r#"["i5","i10","b","c","a"]"#)
    );
}

#[test]
fn animation_frames_use_virtual_frame_boundaries_and_next_frame_queueing() {
    let mut runtime = runtime();
    runtime
        .eval_script(
            r#"
            globalThis.frames = [];
            requestAnimationFrame(function (time) { frames.push("a:" + time); });
            requestAnimationFrame(function (time) {
                frames.push("b:" + time);
                requestAnimationFrame(function (next) { frames.push("c:" + next); });
            });
            "#,
        )
        .unwrap();
    assert_eq!(runtime.pending_animation_frames(), 2);

    let first = runtime.run_next_frame().unwrap();
    assert_eq!(first.frames, 1);
    assert_eq!(first.raf_callbacks, 2);
    assert_eq!(runtime.now_ms(), 16);
    assert_eq!(runtime.frame_index(), 1);
    assert_eq!(runtime.pending_animation_frames(), 1);

    let second = runtime.run_next_frame().unwrap();
    assert_eq!(second.frames, 1);
    assert_eq!(second.raf_callbacks, 1);
    assert_eq!(runtime.now_ms(), 32);
    assert_eq!(runtime.frame_index(), 2);
    assert_eq!(
        json_result(&mut runtime, "JSON.stringify(frames)"),
        json!(r#"["a:16","b:16","c:32"]"#)
    );
}

#[test]
fn timers_run_before_animation_frames_at_the_same_timestamp() {
    let mut runtime = runtime();
    runtime
        .eval_script(
            r#"
            globalThis.order = [];
            setTimeout(function () { order.push("timer16"); }, 16);
            requestAnimationFrame(function (time) { order.push("raf" + time); });
            "#,
        )
        .unwrap();
    runtime.advance_to(16).unwrap();
    assert_eq!(
        json_result(&mut runtime, "JSON.stringify(order)"),
        json!(r#"["timer16","raf16"]"#)
    );
}

#[test]
fn events_dispatch_to_js_listeners_and_the_host() {
    let mut runtime = runtime();
    runtime
        .eval_script(
            r#"
            globalThis.seen = [];
            var button = document.getElementById("btn");
            button.addEventListener("click", function (event) {
                seen.push("a:" + event.type + ":" + event.isTrusted);
            });
            button.addEventListener("click", function () { seen.push("b"); });
            button.onclick = function (event) {
                seen.push("inline");
                event.preventDefault();
            };
            button.addEventListener("click", function () { seen.push("once"); }, { once: true });
            button.addEventListener("focus", function () { seen.push("focus"); });
            "#,
        )
        .unwrap();

    let report = runtime.dispatch_event(&id("btn"), "click").unwrap();
    assert_eq!(report.dispatched, 1);
    assert_eq!(report.handlers, 4);
    assert_eq!(report.host_dispatches, 1);
    assert_eq!(runtime.pending_events(), 0);
    assert_eq!(runtime.host().events().len(), 1);
    assert_eq!(runtime.host().events()[0].kind, "click");
    assert_eq!(
        json_result(&mut runtime, "JSON.stringify(seen)"),
        json!(r#"["a:click:true","b","once","inline"]"#)
    );

    let second = runtime.dispatch_event(&id("btn"), "click").unwrap();
    assert_eq!(second.handlers, 3);

    runtime.queue_event(&id("btn"), "focus").unwrap();
    runtime.queue_event(&id("btn"), "click").unwrap();
    let pumped = runtime.pump_events().unwrap();
    assert_eq!(pumped.dispatched, 2);
    assert_eq!(
        json_result(&mut runtime, "JSON.stringify(seen.slice(-4))"),
        json!(r#"["focus","a:click:true","b","inline"]"#)
    );
}

#[test]
fn same_script_and_seed_produce_identical_results() {
    fn run() -> (Vec<String>, String, String) {
        let mut runtime = runtime_with(
            base_host(),
            JsConfig {
                seed: 0x1234_5678_9abc_def0,
                ..JsConfig::default()
            },
        );
        runtime
            .eval_script(
                r#"
                globalThis.trace = [];
                for (var i = 0; i < 5; i += 1) { trace.push(Math.random()); }
                setTimeout(function () {
                    trace.push(Math.random());
                    document.getElementById("title").textContent = "t" + ninocut.now();
                }, 7);
                setTimeout(function () {
                    console.log("x", Math.random());
                }, 3);
                "#,
            )
            .unwrap();
        runtime.advance_by(16).unwrap();
        let console = runtime
            .take_console()
            .into_iter()
            .map(|entry| entry.message)
            .collect();
        let text = runtime.host().node(&id("title")).unwrap().text.clone();
        let trace = runtime
            .eval_script("JSON.stringify(trace)")
            .unwrap()
            .json
            .unwrap()
            .to_string();
        (console, text, trace)
    }

    let first = run();
    let second = run();
    assert_eq!(first.0, second.0);
    assert_eq!(first.1, second.1);
    assert_eq!(first.2, second.2);
    assert!(first.2.contains("0."));
}

#[test]
fn seeded_random_is_reproducible_and_seed_sensitive() {
    let script = "JSON.stringify([Math.random(), ninocut.random(), Math.random(), ninocut.random()])";

    let mut first = runtime_with(
        base_host(),
        JsConfig {
            seed: 42,
            ..JsConfig::default()
        },
    );
    let mut second = runtime_with(
        base_host(),
        JsConfig {
            seed: 42,
            ..JsConfig::default()
        },
    );
    let mut different = runtime_with(
        base_host(),
        JsConfig {
            seed: 43,
            ..JsConfig::default()
        },
    );

    let a = first.eval_script(script).unwrap().display;
    let b = second.eval_script(script).unwrap().display;
    let c = different.eval_script(script).unwrap().display;
    assert_eq!(a, b);
    assert_ne!(a, c);
    assert!(a.contains("0."));
}

#[test]
fn infinite_loops_and_recursion_report_budget_errors() {
    let mut loop_config = JsConfig::default();
    loop_config.limits.max_loop_iterations = 1_000;
    let mut looping = runtime_with(base_host(), loop_config);
    let error = looping.eval_script("while (true) {}").unwrap_err();
    assert_eq!(error.code(), ninocut_js::JsErrorCode::BudgetExceeded);
    assert_eq!(
        error.budget_resource(),
        Some(BudgetResource::LoopIterations)
    );

    let mut recursion_config = JsConfig::default();
    recursion_config.limits.max_recursion_depth = 32;
    let mut recursive = runtime_with(base_host(), recursion_config);
    let error = recursive
        .eval_script("function recurse() { return recurse(); } recurse();")
        .unwrap_err();
    assert_eq!(error.code(), ninocut_js::JsErrorCode::BudgetExceeded);
    assert_eq!(
        error.budget_resource(),
        Some(BudgetResource::RecursionDepth)
    );

    let mut job_config = JsConfig::default();
    job_config.limits.max_jobs_per_turn = 200;
    let mut jobs = runtime_with(base_host(), job_config);
    let error = jobs
        .eval_script(
            "globalThis.jobs = 0; function loop() { jobs += 1; Promise.resolve().then(loop); } loop();",
        )
        .unwrap_err();
    assert_eq!(error.code(), ninocut_js::JsErrorCode::BudgetExceeded);
    assert_eq!(error.budget_resource(), Some(BudgetResource::Jobs));
}

#[test]
fn source_text_and_console_limits_are_typed_errors() {
    let mut source_config = JsConfig::default();
    source_config.limits.max_source_bytes = 8;
    let mut source = runtime_with(base_host(), source_config);
    let error = source
        .eval_script("console.log('too long');")
        .unwrap_err();
    assert_eq!(error.budget_resource(), Some(BudgetResource::SourceBytes));

    let mut text_config = JsConfig::default();
    text_config.limits.max_text_bytes = 12;
    let mut text = runtime_with(base_host(), text_config);
    let error = text
        .eval_script("document.getElementById('title').textContent = 'abcdefghijklmnop';")
        .unwrap_err();
    assert_eq!(error.budget_resource(), Some(BudgetResource::TextBytes));

    let mut console_config = JsConfig::default();
    console_config.limits.max_console_entries = 2;
    let mut console = runtime_with(base_host(), console_config);
    let error = console
        .eval_script("console.log('1'); console.log('2'); console.log('3');")
        .unwrap_err();
    assert_eq!(
        error.budget_resource(),
        Some(BudgetResource::ConsoleEntries)
    );

    let mut output_config = JsConfig::default();
    output_config.limits.max_host_output_bytes = 16;
    let mut output = runtime_with(base_host(), output_config);
    let error = output
        .eval_script("document.getElementById('title').textContent = 'x';")
        .unwrap_err();
    assert_eq!(
        error.budget_resource(),
        Some(BudgetResource::HostOutputBytes)
    );
}

#[test]
fn forbidden_host_globals_are_absent() {
    let mut runtime = runtime();
    let names = [
        "fetch",
        "XMLHttpRequest",
        "require",
        "process",
        "Deno",
        "Bun",
        "WebAssembly",
        "localStorage",
        "sessionStorage",
        "indexedDB",
        "crypto",
        "module",
        "exports",
        "Atomics",
        "SharedArrayBuffer",
        "WeakRef",
        "FinalizationRegistry",
        "Intl",
    ];
    let source = format!(
        "JSON.stringify([{}].map(function (name) {{ return typeof globalThis[name]; }}))",
        names
            .iter()
            .map(|name| format!("\"{name}\""))
            .collect::<Vec<_>>()
            .join(",")
    );
    let values = json_result(&mut runtime, &format!("JSON.parse({source})"));
    assert_eq!(
        values,
        json!([
            "undefined",
            "undefined",
            "undefined",
            "undefined",
            "undefined",
            "undefined",
            "undefined",
            "undefined",
            "undefined",
            "undefined",
            "undefined",
            "undefined",
            "undefined",
            "undefined",
            "undefined",
            "undefined",
            "undefined",
            "undefined"
        ])
    );

    assert_eq!(
        json_result(
            &mut runtime,
            "JSON.parse(JSON.stringify([Function('return typeof process')(), eval('typeof fetch')]))"
        ),
        json!(["undefined", "undefined"])
    );

    runtime
        .eval_script(
            r#"
            globalThis.importState = "pending";
            import("./ninocut-js-sandbox-probe.js").then(
                function () { importState = "loaded"; },
                function () { importState = "rejected"; }
            );
            "#,
        )
        .unwrap();
    assert_eq!(
        json_result(&mut runtime, "importState"),
        json!("rejected")
    );
}

#[test]
fn runtime_instances_do_not_share_state() {
    let mut first_host = base_host();
    first_host.set_text(&id("title"), "First").unwrap();
    let second_host = base_host();
    let mut first = runtime_with(
        first_host,
        JsConfig {
            seed: 1,
            ..JsConfig::default()
        },
    );
    let mut second = runtime_with(
        second_host,
        JsConfig {
            seed: 2,
            ..JsConfig::default()
        },
    );

    first
        .eval_script(
            r#"
            document.getElementById("title").textContent = "Changed";
            globalThis.marker = "first";
            setTimeout(function () { console.log("first timer"); }, 5);
            "#,
        )
        .unwrap();
    second.eval_script("globalThis.marker = 'second';").unwrap();

    assert_eq!(
        first.host().node(&id("title")).unwrap().text,
        "Changed"
    );
    assert_eq!(
        second.host().node(&id("title")).unwrap().text,
        "Old title"
    );
    assert_eq!(
        json_result(&mut second, "typeof marker === 'undefined' ? 'none' : marker"),
        json!("second")
    );
    assert_eq!(first.take_console().len(), 0);
    assert_eq!(second.pending_timers(), 0);
    first.advance_by(5).unwrap();
    assert_eq!(first.take_console().len(), 1);
    assert_eq!(second.take_console().len(), 0);

    let first_random = first.eval_script("Math.random()").unwrap().display;
    let second_random = second.eval_script("Math.random()").unwrap().display;
    assert_ne!(first_random, second_random);
}

#[test]
fn date_and_performance_use_the_virtual_clock() {
    let mut runtime = runtime();
    let probe = "JSON.stringify([ninocut.now(), Date.now(), new Date().getTime(), performance.now()])";
    assert_eq!(
        json_result(&mut runtime, &format!("JSON.parse({probe})")),
        json!([0, 0, 0, 0])
    );
    assert_eq!(
        json_result(
            &mut runtime,
            "JSON.parse(JSON.stringify([new Date().constructor === Date, new (new Date().constructor)().getTime()]))"
        ),
        json!([true, 0])
    );
    runtime.advance_to(25).unwrap();
    assert_eq!(
        json_result(&mut runtime, &format!("JSON.parse({probe})")),
        json!([25, 25, 25, 25])
    );
    assert_eq!(
        json_result(
            &mut runtime,
            "JSON.parse(JSON.stringify([new Date().constructor === Date, new (new Date().constructor)().getTime()]))"
        ),
        json!([true, 25])
    );
    assert_eq!(runtime.now_ms(), 25);
}

#[test]
fn host_snapshot_validation_rejects_duplicates_and_cycles() {
    let duplicate = MemoryHost::from_nodes(vec![
        HostNode::new("a", "div").unwrap(),
        HostNode::new("a", "div").unwrap(),
    ]);
    assert!(duplicate.is_err());

    let cycle = MemoryHost::from_nodes(vec![
        HostNode::new("a", "div")
            .unwrap()
            .with_parent(id("b")),
        HostNode::new("b", "div")
            .unwrap()
            .with_parent(id("a")),
    ]);
    assert!(cycle.is_err());

    let host = base_host();
    assert_eq!(host.query_selector("#title").len(), 1);
    assert_eq!(host.query_selector(".item").len(), 2);
    assert_eq!(host.query_selector("li.active").len(), 1);
}

#[test]
fn invalid_selector_and_unknown_event_nodes_are_rejected() {
    let mut runtime = runtime();
    let error = runtime.dispatch_event(&id("missing"), "click").unwrap_err();
    assert_eq!(error.code(), ninocut_js::JsErrorCode::HostError);

    let error = runtime.dispatch_event(&id("btn"), "bad event!").unwrap_err();
    assert_eq!(error.code(), ninocut_js::JsErrorCode::HostError);
}

#[test]
fn default_limits_are_usable_and_validate() {
    let limits = ResourceLimits::default();
    assert!(limits.validate().is_ok());
    assert!(limits.max_source_bytes > 0);
    assert!(limits.max_loop_iterations > 0);

    let mut invalid = ResourceLimits::default();
    invalid.max_callbacks_per_pump = 0;
    assert!(invalid.validate().is_err());

    let config = JsConfig::default();
    assert!(config.validate().is_ok());
    assert_eq!(config.frame_interval_ms, 16);

    let error: JsError = JsError::InvalidConfig("test".to_owned());
    assert_eq!(error.code().as_str(), "invalid_config");
}
#[test]
fn clock_offsets_parse_errors_and_backwards_time_are_typed() {
    let mut runtime = runtime_with(
        base_host(),
        JsConfig {
            start_time_ms: 100,
            frame_interval_ms: 20,
            ..JsConfig::default()
        },
    );
    assert_eq!(runtime.now_ms(), 100);
    assert_eq!(runtime.frame_index(), 0);
    assert_eq!(
        json_result(
            &mut runtime,
            "JSON.parse(JSON.stringify([ninocut.now(), performance.timeOrigin, ninocut.version]))"
        ),
        json!([100, 100, env!("CARGO_PKG_VERSION")])
    );

    runtime
        .eval_script("globalThis.frameTime = null; requestAnimationFrame(function (t) { frameTime = t; });")
        .unwrap();
    let report = runtime.run_next_frame().unwrap();
    assert_eq!(runtime.now_ms(), 120);
    assert_eq!(runtime.frame_index(), 1);
    assert_eq!(report.raf_callbacks, 1);
    assert_eq!(json_result(&mut runtime, "frameTime"), json!(120));

    let error = runtime.eval_script("function {").unwrap_err();
    assert_eq!(error.code(), ninocut_js::JsErrorCode::ParseError);

    let error = runtime
        .eval_script("throw new SyntaxError('user error');")
        .unwrap_err();
    assert_eq!(
        error.code(),
        ninocut_js::JsErrorCode::ExecutionError
    );

    let error = runtime.advance_to(0).unwrap_err();
    assert_eq!(error.code(), ninocut_js::JsErrorCode::InvalidConfig);
}