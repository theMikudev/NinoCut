//! End-to-end tests for the sandboxed WebAssembly effect host.

#![cfg(feature = "wasm")]

mod common;

use ninocut_plugins::manifest::{PluginCapability, PluginPermission};
use ninocut_plugins::wasm::{EffectInput, EffectLimits, HostError, WasmHost};

fn host() -> WasmHost {
    WasmHost::new(EffectLimits {
        fuel: 5_000_000,
        ..EffectLimits::default()
    })
    .expect("create effect host")
}

fn effect_fixture(label: &str) -> common::Fixture {
    common::fixture(
        label,
        "com.example.effect",
        vec![PluginCapability::Effect],
        vec![PluginPermission::Gpu],
        common::EFFECT_WAT,
    )
}

fn pixels() -> Vec<u8> {
    (0u8..16).collect()
}

#[test]
fn runs_an_effect_that_transforms_pixels() {
    let fixture = effect_fixture("pixels");
    let host = host();
    let mut effect = host
        .load(&fixture.plugin, &[PluginPermission::Gpu])
        .expect("load effect");
    assert_eq!(effect.plugin_id(), "com.example.effect");

    let input = pixels();
    let output = effect
        .run(&EffectInput {
            width: 2,
            height: 2,
            rgba: &input,
            params: &[0xff],
        })
        .expect("run effect");
    assert_eq!(output.width, 2);
    assert_eq!(output.height, 2);
    let expected: Vec<u8> = input
        .iter()
        .enumerate()
        .map(|(index, byte)| {
            if index % 4 == 3 {
                *byte
            } else {
                255 - *byte
            }
        })
        .collect();
    assert_eq!(output.rgba, expected);
    assert!(output.fuel_used > 0);

    let identity = effect
        .run(&EffectInput {
            width: 2,
            height: 2,
            rgba: &input,
            params: &[0],
        })
        .expect("run identity effect");
    assert_eq!(identity.rgba, input);
}

#[test]
fn links_only_the_documented_trace_host_function() {
    let fixture = common::fixture(
        "trace",
        "com.example.trace",
        vec![PluginCapability::Effect],
        vec![],
        common::TRACING_WAT,
    );
    let mut effect = host()
        .load(&fixture.plugin, &[])
        .expect("load tracing effect");
    let input = pixels();
    let output = effect
        .run(&EffectInput {
            width: 2,
            height: 2,
            rgba: &input,
            params: &[],
        })
        .expect("run tracing effect");
    assert_eq!(output.rgba, input);
    assert_eq!(effect.trace(), &[(1, 16)]);
}

#[test]
fn rejects_missing_effect_capability() {
    let fixture = common::fixture(
        "capability",
        "com.example.renderer",
        vec![PluginCapability::Renderer],
        vec![],
        common::EFFECT_WAT,
    );
    let error = host()
        .load(&fixture.plugin, &[])
        .expect_err("renderer-only plugin must not load as an effect");
    assert_eq!(error.code(), "plugin.missing_capability");
    assert!(error.to_string().contains("effect"));
}

#[test]
fn requires_explicitly_granted_permissions() {
    let fixture = effect_fixture("permission");
    let host = host();
    let error = host
        .load(&fixture.plugin, &[])
        .expect_err("gpu permission must be granted");
    assert_eq!(error.code(), "plugin.missing_permission");
    assert!(error.to_string().contains("gpu"));

    host.load(&fixture.plugin, &[PluginPermission::Gpu])
        .expect("granted permission allows loading");
}

#[test]
fn rejects_tampered_payloads() {
    let mut fixture = effect_fixture("checksum");
    fixture.tamper_payload();
    let error = host()
        .load(&fixture.plugin, &[PluginPermission::Gpu])
        .expect_err("tampered payload must be rejected");
    assert_eq!(error.code(), "plugin.checksum");
}

#[test]
fn requires_a_checksum_unless_the_host_opts_out() {
    let fixture = common::fixture_with_checksum(
        "unsigned",
        "com.example.unsigned",
        vec![PluginCapability::Effect],
        vec![],
        common::EFFECT_WAT,
        false,
    );
    let error = host()
        .load(&fixture.plugin, &[])
        .expect_err("unsigned plugin must be rejected by default");
    assert_eq!(error.code(), "plugin.unsigned");

    let relaxed = WasmHost::new(EffectLimits {
        require_checksum: false,
        ..EffectLimits::default()
    })
    .expect("create relaxed host");
    let mut effect = relaxed
        .load(&fixture.plugin, &[])
        .expect("opt-out host accepts an unsigned plugin");
    let input = pixels();
    let output = effect
        .run(&EffectInput {
            width: 2,
            height: 2,
            rgba: &input,
            params: &[0xff],
        })
        .expect("run unsigned effect");
    assert_eq!(output.rgba.len(), input.len());
}

#[test]
fn rejects_disabled_plugins() {
    let mut fixture = effect_fixture("disabled");
    fixture.set_enabled(false);
    let error = host()
        .load(&fixture.plugin, &[PluginPermission::Gpu])
        .expect_err("disabled plugin must not load");
    assert_eq!(error.code(), "plugin.disabled");
}

#[test]
fn rejects_wasi_and_unknown_imports() {
    let fixture = common::fixture(
        "imports",
        "com.example.wasi",
        vec![PluginCapability::Effect],
        vec![],
        common::WASI_IMPORT_WAT,
    );
    let error = host()
        .load(&fixture.plugin, &[])
        .expect_err("WASI import must be rejected");
    assert_eq!(error.code(), "plugin.unsupported_import");
    assert!(error.to_string().contains("wasi_snapshot_preview1.fd_write"));
}

#[test]
fn enforces_the_fuel_budget() {
    let fixture = common::fixture(
        "fuel",
        "com.example.loop",
        vec![PluginCapability::Effect],
        vec![],
        common::LOOPING_WAT,
    );
    let host = WasmHost::new(EffectLimits {
        fuel: 1_000_000,
        ..EffectLimits::default()
    })
    .expect("create fuel-limited host");
    let mut effect = host.load(&fixture.plugin, &[]).expect("load looping plugin");
    let input = pixels();
    let error = effect
        .run(&EffectInput {
            width: 2,
            height: 2,
            rgba: &input,
            params: &[],
        })
        .expect_err("endless loop must run out of fuel");
    assert_eq!(error.code(), "plugin.fuel_exhausted");
    assert!(effect.is_poisoned());
    assert_eq!(
        effect
            .run(&EffectInput {
                width: 2,
                height: 2,
                rgba: &input,
                params: &[],
            })
            .expect_err("poisoned instance refuses reuse")
            .code(),
        "plugin.poisoned"
    );
}

#[test]
fn enforces_the_memory_budget() {
    let fixture = common::fixture(
        "memory",
        "com.example.hungry",
        vec![PluginCapability::Effect],
        vec![],
        common::MEMORY_HUNGRY_WAT,
    );
    let host = WasmHost::new(EffectLimits {
        max_memory_bytes: 1024 * 1024,
        ..EffectLimits::default()
    })
    .expect("create memory-limited host");
    let error = host
        .load(&fixture.plugin, &[])
        .expect_err("32 MiB minimum memory must exceed a 1 MiB budget");
    assert_eq!(error.code(), "plugin.resource_limit");
}

#[test]
fn enforces_the_module_size_budget() {
    let fixture = effect_fixture("module-size");
    let host = WasmHost::new(EffectLimits {
        max_module_bytes: 64,
        ..EffectLimits::default()
    })
    .expect("create module-limited host");
    let error = host
        .load(&fixture.plugin, &[PluginPermission::Gpu])
        .expect_err("oversized module must be rejected");
    assert_eq!(error.code(), "plugin.resource_limit");
}

#[test]
fn isolates_trapping_modules_and_keeps_running() {
    let fixture = common::fixture(
        "trap",
        "com.example.trap",
        vec![PluginCapability::Effect],
        vec![],
        common::TRAPPING_WAT,
    );
    let host = host();
    let mut effect = host.load(&fixture.plugin, &[]).expect("load trapping plugin");
    let input = pixels();
    let error = effect
        .run(&EffectInput {
            width: 2,
            height: 2,
            rgba: &input,
            params: &[],
        })
        .expect_err("trap must be isolated");
    assert_eq!(error.code(), "plugin.trap");
    assert!(effect.is_poisoned());

    let recovery = effect_fixture("trap-recovery");
    let mut recovered = host
        .load(&recovery.plugin, &[PluginPermission::Gpu])
        .expect("host still loads plugins after a trap");
    let output = recovered
        .run(&EffectInput {
            width: 2,
            height: 2,
            rgba: &input,
            params: &[0],
        })
        .expect("host still runs plugins after a trap");
    assert_eq!(output.rgba, input);
}

#[test]
fn reports_guest_failures_with_their_status() {
    let fixture = common::fixture(
        "guest-failure",
        "com.example.fail",
        vec![PluginCapability::Effect],
        vec![],
        common::FAILING_WAT,
    );
    let mut effect = host().load(&fixture.plugin, &[]).expect("load plugin");
    let input = pixels();
    let error = effect
        .run(&EffectInput {
            width: 2,
            height: 2,
            rgba: &input,
            params: &[],
        })
        .expect_err("guest failure must be reported");
    assert_eq!(error.code(), "plugin.guest_failure");
    match error {
        HostError::GuestFailure { status, .. } => assert_eq!(status, 7),
        other => panic!("unexpected error: {other:?}"),
    }
}

#[test]
fn rejects_modules_that_do_not_implement_the_abi() {
    let fixture = common::fixture(
        "abi",
        "com.example.incomplete",
        vec![PluginCapability::Effect],
        vec![],
        common::INCOMPLETE_WAT,
    );
    let error = host()
        .load(&fixture.plugin, &[])
        .expect_err("module without alloc must be rejected");
    assert_eq!(error.code(), "plugin.abi");
    assert!(error.to_string().contains("alloc"));
}

#[test]
fn rejects_invalid_input_without_running_the_guest() {
    let fixture = effect_fixture("input");
    let mut effect = host()
        .load(&fixture.plugin, &[PluginPermission::Gpu])
        .expect("load effect");
    let short = [0u8; 12];
    let error = effect
        .run(&EffectInput {
            width: 2,
            height: 2,
            rgba: &short,
            params: &[],
        })
        .expect_err("short pixel buffer must be rejected");
    assert_eq!(error.code(), "plugin.invalid_input");
    assert!(!effect.is_poisoned());
}

#[test]
fn enforces_the_output_budget() {
    let fixture = effect_fixture("output");
    let host = WasmHost::new(EffectLimits {
        max_output_bytes: 8,
        ..EffectLimits::default()
    })
    .expect("create output-limited host");
    let mut effect = host
        .load(&fixture.plugin, &[PluginPermission::Gpu])
        .expect("load effect");
    let input = pixels();
    let error = effect
        .run(&EffectInput {
            width: 2,
            height: 2,
            rgba: &input,
            params: &[],
        })
        .expect_err("output over the budget must be rejected");
    assert_eq!(error.code(), "plugin.resource_limit");
}

#[test]
fn rejects_invalid_host_limits() {
    let error = WasmHost::new(EffectLimits {
        max_memory_bytes: 1024,
        ..EffectLimits::default()
    })
    .expect_err("invalid limits must be rejected");
    assert_eq!(error.code(), "plugin.invalid_input");
}