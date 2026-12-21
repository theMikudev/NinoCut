//! End-to-end tests for the sandboxed WebAssembly effect host.

#![cfg(feature = "wasm")]

mod common;

use ninocut_plugins::wasm::{EffectInput, EffectLimits, HostError, WasmHost};

fn host() -> WasmHost {
    WasmHost::new(EffectLimits {
        fuel: 5_000_000,
        ..EffectLimits::default()
    })
    .expect("create effect host")
}

fn effect_fixture(label: &str) -> common::Fixture {
    common::fixture(label, "com.example.effect", common::EFFECT_WAT)
}

fn pixels() -> Vec<u8> {
    (0u8..16).collect()
}

#[test]
fn runs_an_effect_that_transforms_pixels() {
    let fixture = effect_fixture("pixels");
    let host = host();
    let mut effect = host.load(&fixture.plugin).expect("load effect");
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
fn frees_output_params_and_input_in_reverse_allocation_order_after_copy() {
    let fixture = common::fixture(
        "dealloc-order",
        "com.example.dealloc-order",
        common::DEALLOC_ORDER_WAT,
    );
    let mut effect = host().load(&fixture.plugin).expect("load effect");
    let input = pixels();
    let params = [1u8, 2, 3];
    let output = effect
        .run(&EffectInput {
            width: 2,
            height: 2,
            rgba: &input,
            params: &params,
        })
        .expect("run effect");
    // The guest zeroes the first byte of each freed buffer; output must have
    // been copied before output deallocation ran.
    assert_eq!(output.rgba, input);
    // Allocation order: input 1024, params 1040, output 1048 -> reverse frees.
    assert_eq!(effect.trace(), &[(2, 1048), (2, 1040), (2, 1024)]);
}

#[test]
fn links_only_the_documented_trace_host_function() {
    let fixture = common::fixture("trace", "com.example.trace", common::TRACING_WAT);
    let mut effect = host().load(&fixture.plugin).expect("load tracing effect");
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
fn rejects_non_effect_plugins() {
    let mut fixture = effect_fixture("non-effect");
    fixture.plugin.manifest.plugin_type = "renderer".to_string();
    let error = host()
        .load(&fixture.plugin)
        .expect_err("non-effect plugin must not load");
    assert_eq!(error.code(), "plugin.not_effect");
}

#[test]
fn rejects_tampered_payloads() {
    let mut fixture = effect_fixture("checksum");
    fixture.tamper_payload();
    let error = host()
        .load(&fixture.plugin)
        .expect_err("tampered payload must be rejected");
    assert_eq!(error.code(), "plugin.checksum");
}

#[test]
fn requires_a_checksum_unless_the_host_opts_out() {
    let mut fixture = common::fixture("unsigned", "com.example.unsigned", common::EFFECT_WAT);
    fixture.plugin.record.checksum.clear();
    let error = host()
        .load(&fixture.plugin)
        .expect_err("checksumless record must be rejected by default");
    assert_eq!(error.code(), "plugin.unsigned");

    let relaxed = WasmHost::new(EffectLimits {
        require_checksum: false,
        ..EffectLimits::default()
    })
    .expect("create relaxed host");
    let mut effect = relaxed
        .load(&fixture.plugin)
        .expect("opt-out host accepts a checksumless record");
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
        .load(&fixture.plugin)
        .expect_err("disabled plugin must not load");
    assert_eq!(error.code(), "plugin.disabled");
}

#[test]
fn rejects_wasi_and_unknown_imports() {
    let fixture = common::fixture("imports", "com.example.wasi", common::WASI_IMPORT_WAT);
    let error = host()
        .load(&fixture.plugin)
        .expect_err("WASI import must be rejected");
    assert_eq!(error.code(), "plugin.unsupported_import");
    assert!(error.to_string().contains("wasi_snapshot_preview1.fd_write"));
}

#[test]
fn enforces_the_fuel_budget() {
    let fixture = common::fixture("fuel", "com.example.loop", common::LOOPING_WAT);
    let host = WasmHost::new(EffectLimits {
        fuel: 1_000_000,
        fuel_per_pixel: 0,
        ..EffectLimits::default()
    })
    .expect("create fuel-limited host");
    let mut effect = host.load(&fixture.plugin).expect("load looping plugin");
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
    match error {
        HostError::FuelExhausted { plugin, fuel } => {
            assert_eq!(plugin, "com.example.loop");
            assert_eq!(fuel, 1_000_000);
        }
        other => panic!("unexpected error: {other:?}"),
    }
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
fn explicit_fuel_limit_override_controls_host_budget_and_exhaustion() {
    let raised = EffectLimits::default()
        .with_fuel_limit(4_000_000_000)
        .expect("raised explicit limit");
    let host = WasmHost::new(raised).expect("create raised host");
    assert_eq!(host.limits().fuel, 200_000_000);
    assert_eq!(host.limits().max_fuel, 4_000_000_000);
    assert_eq!(host.limits().fuel_for_image(1920, 1080), 2_323_366_400);

    let limited = WasmHost::new(
        EffectLimits::default()
            .with_fuel_limit(1_000_000)
            .expect("lowered explicit limit"),
    )
    .expect("create lowered host");
    assert_eq!(limited.limits().fuel, 1_000_000);
    assert_eq!(limited.limits().max_fuel, 1_000_000);
    let fixture = common::fixture(
        "override-fuel",
        "com.example.override-loop",
        common::LOOPING_WAT,
    );
    let input = pixels();
    for _ in 0..2 {
        let mut effect = limited.load(&fixture.plugin).expect("load looping plugin");
        let error = effect
            .run(&EffectInput {
                width: 2,
                height: 2,
                rgba: &input,
                params: &[],
            })
            .expect_err("endless loop must exhaust the override budget");
        assert_eq!(error.code(), "plugin.fuel_exhausted");
        match error {
            HostError::FuelExhausted { plugin, fuel } => {
                assert_eq!(plugin, "com.example.override-loop");
                assert_eq!(fuel, 1_000_000);
            }
            other => panic!("unexpected error: {other:?}"),
        }
    }
}

#[test]
fn scales_image_fuel_with_source_resolution() {
    let fixture = common::fixture(
        "finite-loop",
        "com.example.finite-loop",
        common::FINITE_LOOP_WAT,
    );
    let host = WasmHost::new(EffectLimits {
        fuel: 10_000,
        fuel_per_pixel: 1000,
        max_fuel: 50_000_000,
        ..EffectLimits::default()
    })
    .expect("create scaled-fuel host");
    assert_eq!(host.limits().fuel_for_image(2, 2), 14_000);
    assert_eq!(host.limits().fuel_for_image(64, 64), 10_000 + 4096 * 1000);

    let low_input = [0u8; 16];
    let mut low = host.load(&fixture.plugin).expect("load low-resolution fixture");
    let error = low
        .run(&EffectInput {
            width: 2,
            height: 2,
            rgba: &low_input,
            params: &[],
        })
        .expect_err("fixed burn exceeds the small base budget");
    assert_eq!(error.code(), "plugin.fuel_exhausted");
    match error {
        HostError::FuelExhausted { plugin, fuel } => {
            assert_eq!(plugin, "com.example.finite-loop");
            assert_eq!(fuel, 14_000);
        }
        other => panic!("unexpected error: {other:?}"),
    }

    let high_input: Vec<u8> = (0..(64 * 64 * 4))
        .map(|index| (index % 251) as u8)
        .collect();
    let run = |effect: &mut ninocut_plugins::WasmEffect| {
        effect
            .run(&EffectInput {
                width: 64,
                height: 64,
                rgba: &high_input,
                params: &[],
            })
            .expect("scaled budget covers the fixed burn")
    };
    let mut high = host.load(&fixture.plugin).expect("load high-resolution fixture");
    let first = run(&mut high);
    assert_eq!(first.rgba, high_input);
    assert!(
        first.fuel_used > host.limits().fuel,
        "high-resolution call uses more than the base budget"
    );
    assert!(first.fuel_used <= host.limits().fuel_for_image(64, 64));

    let mut second_effect = host.load(&fixture.plugin).expect("load second fixture");
    let second = run(&mut second_effect);
    assert_eq!(
        second.fuel_used, first.fuel_used,
        "fuel accounting is deterministic"
    );
}

#[test]
fn caps_scaled_fuel_at_max_fuel() {
    let fixture = common::fixture(
        "fuel-cap",
        "com.example.loop-cap",
        common::LOOPING_WAT,
    );
    let host = WasmHost::new(EffectLimits {
        fuel: 10_000,
        fuel_per_pixel: 1000,
        max_fuel: 50_000,
        ..EffectLimits::default()
    })
    .expect("create capped-fuel host");
    assert_eq!(host.limits().fuel_for_image(64, 64), 50_000);
    let mut effect = host.load(&fixture.plugin).expect("load looping plugin");
    let input = vec![0u8; 64 * 64 * 4];
    let error = effect
        .run(&EffectInput {
            width: 64,
            height: 64,
            rgba: &input,
            params: &[],
        })
        .expect_err("endless loop must exhaust the capped budget");
    assert_eq!(error.code(), "plugin.fuel_exhausted");
    match error {
        HostError::FuelExhausted { plugin, fuel } => {
            assert_eq!(plugin, "com.example.loop-cap");
            assert_eq!(fuel, 50_000);
        }
        other => panic!("unexpected error: {other:?}"),
    }
}

#[test]
fn enforces_the_memory_budget() {
    let fixture = common::fixture(
        "memory",
        "com.example.hungry",
        common::MEMORY_HUNGRY_WAT,
    );
    let host = WasmHost::new(EffectLimits {
        max_memory_bytes: 1024 * 1024,
        ..EffectLimits::default()
    })
    .expect("create memory-limited host");
    let error = host
        .load(&fixture.plugin)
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
        .load(&fixture.plugin)
        .expect_err("oversized module must be rejected");
    assert_eq!(error.code(), "plugin.resource_limit");
}

#[test]
fn isolates_trapping_modules_and_keeps_running() {
    let fixture = common::fixture("trap", "com.example.trap", common::TRAPPING_WAT);
    let host = host();
    let mut effect = host.load(&fixture.plugin).expect("load trapping plugin");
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
        .load(&recovery.plugin)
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
    let fixture = common::fixture("guest-failure", "com.example.fail", common::FAILING_WAT);
    let mut effect = host().load(&fixture.plugin).expect("load plugin");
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
        common::INCOMPLETE_WAT,
    );
    let error = host()
        .load(&fixture.plugin)
        .expect_err("module without alloc must be rejected");
    assert_eq!(error.code(), "plugin.abi");
    assert!(error.to_string().contains("alloc"));
}

#[test]
fn rejects_invalid_input_without_running_the_guest() {
    let fixture = effect_fixture("input");
    let mut effect = host().load(&fixture.plugin).expect("load effect");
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
    let mut effect = host.load(&fixture.plugin).expect("load effect");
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
#[test]
fn runs_abi_v2_with_context_params_and_named_inputs() {
    use ninocut_plugins::manifest::{InputRole, InputSpec};
    use ninocut_plugins::wasm::{
        EffectFrameContext, EffectInputV2, EffectNamedInput, EffectNamedInputData,
    };

    let mut manifest = common::v3_manifest(
        "com.example.v2-context",
        vec![common::float_param("amount", 0.0, None, None)],
    );
    manifest.effect.inputs = vec![
        InputSpec {
            name: "mask".to_string(),
            role: InputRole::Image,
            required: false,
            description: String::new(),
        },
        InputSpec {
            name: "prev".to_string(),
            role: InputRole::PreviousFrame,
            required: false,
            description: String::new(),
        },
    ];
    let fixture = common::fixture_with_manifest(
        "v2-context",
        manifest,
        common::V2_CONTEXT_WAT,
    );
    let mut effect = host().load(&fixture.plugin).expect("load v2 effect");
    assert_eq!(effect.abi_version(), 2);
    let source: Vec<u8> = (1u8..=16).collect();
    let mask = [0x22u8; 16];
    let params = [0xabu8, 0, 0, 0];
    let inputs = [EffectNamedInput {
        name: "mask",
        data: EffectNamedInputData::Rgba8 {
            width: 2,
            height: 2,
            rgba: &mask,
        },
    }];
    let output = effect
        .run_v2(&EffectInputV2 {
            width: 2,
            height: 2,
            rgba: &source,
            params: &params,
            context: EffectFrameContext {
                frame_index: 7,
                fps_num: 24,
                fps_den: 2,
                duration_frames: 48,
            },
            inputs: &inputs,
        })
        .expect("run v2");
    assert_eq!(output.width, 2);
    assert_eq!(output.height, 2);
    assert_eq!(output.rgba, source);
    assert_eq!(output.format, 0);
    assert_eq!(output.color_space, 0);
    assert_eq!(output.linear_rgba, None);
    assert_eq!(output.bounds, Some((0, 0)));
    assert_eq!(
        effect.trace(),
        &[
            (1, 2),
            (2, 7),
            (3, 583),
            (4, 4000),
            (5, 24),
            (6, 2),
            (7, 4),
            (8, 3),
            (9, 16),
            (10, 0),
            (11, 0),
            (12, 1),
            (13, 2),
            (14, 2),
            (15, 0),
            (16, 1),
            (17, 1),
            (18, 0),
            (19, 0),
            (20, 5),
            (21, 0),
            (22, 1),
            (23, 0x22),
            (24, 0),
            (25, 0xab),
            (26, 0),
            (27, 0),
            (28, 0),
        ]
    );
}

#[test]
fn validates_v2_named_inputs_and_limits() {
    use ninocut_plugins::manifest::{InputRole, InputSpec};
    use ninocut_plugins::wasm::{
        EffectFrameContext, EffectInputV2, EffectNamedInput, EffectNamedInputData,
    };

    let mut manifest = common::v3_manifest("com.example.v2-validate", Vec::new());
    manifest.effect.inputs = vec![InputSpec {
        name: "mask".to_string(),
        role: InputRole::Image,
        required: true,
        description: String::new(),
    }];
    let fixture = common::fixture_with_manifest(
        "v2-validate",
        manifest.clone(),
        common::V2_DEALLOC_WAT,
    );
    let mut effect = host().load(&fixture.plugin).expect("load v2");
    let source = pixels();
    let context = EffectFrameContext::default();
    let error = effect
        .run_v2(&EffectInputV2 {
            width: 2,
            height: 2,
            rgba: &source,
            params: &[],
            context,
            inputs: &[],
        })
        .expect_err("missing required input");
    assert_eq!(error.code(), "plugin.invalid_input");
    assert!(!effect.is_poisoned());

    let data = [1u8; 16];
    let wrong_role = [EffectNamedInput {
        name: "mask",
        data: EffectNamedInputData::RawBytes(&data),
    }];
    let error = effect
        .run_v2(&EffectInputV2 {
            width: 2,
            height: 2,
            rgba: &source,
            params: &[],
            context,
            inputs: &wrong_role,
        })
        .expect_err("wrong data kind");
    assert_eq!(error.code(), "plugin.invalid_input");

    let valid = [EffectNamedInput {
        name: "mask",
        data: EffectNamedInputData::Rgba8 {
            width: 2,
            height: 2,
            rgba: &data,
        },
    }];
    let unknown = [EffectNamedInput {
        name: "other",
        data: EffectNamedInputData::Rgba8 {
            width: 2,
            height: 2,
            rgba: &data,
        },
    }];
    let error = effect
        .run_v2(&EffectInputV2 {
            width: 2,
            height: 2,
            rgba: &source,
            params: &[],
            context,
            inputs: &unknown,
        })
        .expect_err("unknown input");
    assert_eq!(error.code(), "plugin.invalid_input");
    let duplicate = [
        valid[0],
        EffectNamedInput {
            name: "mask",
            data: EffectNamedInputData::Rgba8 {
                width: 2,
                height: 2,
                rgba: &data,
            },
        },
    ];
    let error = effect
        .run_v2(&EffectInputV2 {
            width: 2,
            height: 2,
            rgba: &source,
            params: &[],
            context,
            inputs: &duplicate,
        })
        .expect_err("duplicate input");
    assert_eq!(error.code(), "plugin.invalid_input");

    let limited = WasmHost::new(EffectLimits {
        max_total_input_bytes: 16,
        ..EffectLimits::default()
    })
    .expect("limited host");
    let mut effect = limited.load(&fixture.plugin).expect("load limited");
    let error = effect
        .run_v2(&EffectInputV2 {
            width: 2,
            height: 2,
            rgba: &source,
            params: &[],
            context,
            inputs: &valid,
        })
        .expect_err("total input limit");
    assert_eq!(error.code(), "plugin.resource_limit");

    let max_inputs_host = WasmHost::new(EffectLimits {
        max_inputs: 0,
        ..EffectLimits::default()
    });
    assert_eq!(max_inputs_host.expect_err("max_inputs zero").code(), "plugin.invalid_input");
    let too_few = WasmHost::new(EffectLimits {
        max_inputs: 1,
        ..EffectLimits::default()
    })
    .expect("host");
    let mut manifest_two = manifest.clone();
    manifest_two.effect.inputs.push(InputSpec {
        name: "second".to_string(),
        role: InputRole::Matte,
        required: false,
        description: String::new(),
    });
    let fixture_two = common::fixture_with_manifest(
        "v2-input-count",
        manifest_two,
        common::V2_DEALLOC_WAT,
    );
    let mut effect = too_few.load(&fixture_two.plugin).expect("load two");
    let error = effect
        .run_v2(&EffectInputV2 {
            width: 2,
            height: 2,
            rgba: &source,
            params: &[],
            context,
            inputs: &valid,
        })
        .expect_err("manifest input count exceeds max_inputs");
    assert_eq!(error.code(), "plugin.resource_limit");
}

#[test]
fn frees_v2_buffers_in_documented_reverse_order_after_copy() {
    use ninocut_plugins::manifest::{InputRole, InputSpec};
    use ninocut_plugins::wasm::{
        EffectFrameContext, EffectInputV2, EffectNamedInput, EffectNamedInputData,
    };

    let mut manifest = common::v3_manifest("com.example.v2-dealloc", Vec::new());
    manifest.effect.inputs = vec![
        InputSpec {
            name: "one".to_string(),
            role: InputRole::Image,
            required: false,
            description: String::new(),
        },
        InputSpec {
            name: "two".to_string(),
            role: InputRole::Matte,
            required: false,
            description: String::new(),
        },
    ];
    let fixture = common::fixture_with_manifest(
        "v2-dealloc",
        manifest,
        common::V2_DEALLOC_WAT,
    );
    let mut effect = host().load(&fixture.plugin).expect("load v2");
    let source = pixels();
    let one = [0x31u8; 16];
    let two = [0x32u8; 16];
    let params = [1u8, 2, 3, 4];
    let inputs = [
        EffectNamedInput {
            name: "one",
            data: EffectNamedInputData::Rgba8 {
                width: 2,
                height: 2,
                rgba: &one,
            },
        },
        EffectNamedInput {
            name: "two",
            data: EffectNamedInputData::Rgba8 {
                width: 2,
                height: 2,
                rgba: &two,
            },
        },
    ];
    let output = effect
        .run_v2(&EffectInputV2 {
            width: 2,
            height: 2,
            rgba: &source,
            params: &params,
            context: EffectFrameContext::default(),
            inputs: &inputs,
        })
        .expect("run v2");
    assert_eq!(output.rgba, source);
    assert_eq!(
        effect.trace(),
        &[
            (2, 4340),
            (2, 4324),
            (2, 4308),
            (2, 4292),
            (2, 4288),
            (2, 4096),
        ]
    );
}

#[test]
fn converts_v2_rgba32f_output_to_srgb_premultiplied_rgba8() {
    use ninocut_plugins::manifest::{OutputDimensions, OutputFormat, OutputSpec};
    use ninocut_plugins::wasm::{EffectFrameContext, EffectInputV2};

    let mut manifest = common::v3_manifest("com.example.v2-float", Vec::new());
    manifest.effect.output = Some(OutputSpec {
        formats: vec![OutputFormat::Rgba32f],
        dimensions: OutputDimensions::Same,
    });
    let fixture = common::fixture_with_manifest(
        "v2-float",
        manifest.clone(),
        common::V2_RGBA32F_WAT,
    );
    let mut effect = host().load(&fixture.plugin).expect("load float effect");
    let source = pixels();
    let output = effect
        .run_v2(&EffectInputV2 {
            width: 2,
            height: 2,
            rgba: &source,
            params: &[],
            context: EffectFrameContext::default(),
            inputs: &[],
        })
        .expect("run float effect");
    assert_eq!(output.format, 1);
    assert_eq!(output.color_space, 1);
    assert_eq!(output.bounds, Some((1, -2)));
    assert_eq!(
        output.linear_rgba.as_deref(),
        Some(
            &[
                0.5f32, 0.5, 0.5, 1.0, 0.0, 0.0, 0.0, 0.0, 0.25, 0.25, 0.25, 0.5, 1.0,
                0.25, 0.0, 1.0
            ][..]
        )
    );
    assert_eq!(
        output.rgba,
        vec![188, 188, 188, 255, 0, 0, 0, 0, 94, 94, 94, 128, 255, 137, 0, 255]
    );

    let mut undeclared = manifest;
    undeclared.effect.output = Some(OutputSpec {
        formats: vec![OutputFormat::Rgba8],
        dimensions: OutputDimensions::Same,
    });
    let fixture = common::fixture_with_manifest(
        "v2-float-undeclared",
        undeclared,
        common::V2_RGBA32F_WAT,
    );
    let mut effect = host().load(&fixture.plugin).expect("load undeclared");
    let error = effect
        .run_v2(&EffectInputV2 {
            width: 2,
            height: 2,
            rgba: &source,
            params: &[],
            context: EffectFrameContext::default(),
            inputs: &[],
        })
        .expect_err("undeclared format must fail");
    assert_eq!(error.code(), "plugin.abi");

    let fixture = common::fixture_with_manifest(
        "v2-nan",
        {
            let mut nan = common::v3_manifest("com.example.v2-nan", Vec::new());
            nan.effect.output = Some(OutputSpec {
                formats: vec![OutputFormat::Rgba32f],
                dimensions: OutputDimensions::Same,
            });
            nan
        },
        common::V2_BAD_FLOAT_WAT,
    );
    let mut effect = host().load(&fixture.plugin).expect("load nan");
    let error = effect
        .run_v2(&EffectInputV2 {
            width: 2,
            height: 2,
            rgba: &source,
            params: &[],
            context: EffectFrameContext::default(),
            inputs: &[],
        })
        .expect_err("non-finite float must fail");
    assert_eq!(error.code(), "plugin.abi");
}

#[test]
fn validates_v2_custom_dimensions_and_abi_exports() {
    use ninocut_plugins::manifest::{OutputDimensions, OutputFormat, OutputSpec};
    use ninocut_plugins::wasm::{EffectFrameContext, EffectInputV2};

    let mut manifest = common::v3_manifest("com.example.v2-custom", Vec::new());
    manifest.effect.output = Some(OutputSpec {
        formats: vec![OutputFormat::Rgba8],
        dimensions: OutputDimensions::Custom,
    });
    let fixture = common::fixture_with_manifest(
        "v2-custom",
        manifest.clone(),
        common::V2_CUSTOM_DIMS_WAT,
    );
    let mut effect = host().load(&fixture.plugin).expect("load custom");
    let source = pixels();
    let output = effect
        .run_v2(&EffectInputV2 {
            width: 2,
            height: 2,
            rgba: &source,
            params: &[],
            context: EffectFrameContext::default(),
            inputs: &[],
        })
        .expect("run custom dims");
    assert_eq!(output.width, 4);
    assert_eq!(output.height, 2);
    assert_eq!(output.rgba, vec![17u8; 32]);

    let mut same = manifest.clone();
    same.effect.output = Some(OutputSpec {
        formats: vec![OutputFormat::Rgba8],
        dimensions: OutputDimensions::Same,
    });
    same.id = "com.example.v2-same".to_string();
    let fixture = common::fixture_with_manifest(
        "v2-same",
        same,
        common::V2_CUSTOM_DIMS_WAT,
    );
    let mut effect = host().load(&fixture.plugin).expect("load same");
    let error = effect
        .run_v2(&EffectInputV2 {
            width: 2,
            height: 2,
            rgba: &source,
            params: &[],
            context: EffectFrameContext::default(),
            inputs: &[],
        })
        .expect_err("dimension mismatch must fail");
    assert_eq!(error.code(), "plugin.abi");

    // v3 manifest needs process_v2; v1-only module must be rejected.
    let bad_v3 = common::v3_manifest("com.example.v3-no-process", Vec::new());
    let fixture =
        common::fixture_with_manifest("v3-no-process", bad_v3, common::EFFECT_WAT);
    let error = host()
        .load(&fixture.plugin)
        .expect_err("v3 module without process_v2");
    assert_eq!(error.code(), "plugin.abi");
    assert!(error.to_string().contains("process_v2"));

    // v2 manifest needs process; v2-only module must be rejected.
    let bad_v2 = common::effect_manifest("com.example.v2-no-process", Vec::new());
    let fixture = common::fixture_with_manifest(
        "v2-no-process",
        bad_v2,
        common::V2_CUSTOM_DIMS_WAT,
    );
    let error = host()
        .load(&fixture.plugin)
        .expect_err("v2 module without process");
    assert_eq!(error.code(), "plugin.abi");
    assert!(error.to_string().contains("process"));

    // run() wraps a v3 manifest with a default context.
    let fixture = common::fixture_with_manifest(
        "v2-run-wrapper",
        common::v3_manifest("com.example.v2-wrap", Vec::new()),
        common::V2_RGBA32F_WAT,
    );
    let mut effect = host().load(&fixture.plugin).expect("load wrapper");
    assert_eq!(effect.abi_version(), 2);
    let error = effect
        .run(&EffectInput {
            width: 2,
            height: 2,
            rgba: &source,
            params: &[],
        })
        .expect_err("undeclared rgba32f output still fails");
    assert_eq!(error.code(), "plugin.abi");

    let legacy = effect_fixture("run-v2-legacy");
    let mut legacy_effect = host().load(&legacy.plugin).expect("load legacy");
    assert_eq!(legacy_effect.abi_version(), 1);
    let error = legacy_effect
        .run_v2(&EffectInputV2 {
            width: 2,
            height: 2,
            rgba: &source,
            params: &[],
            context: EffectFrameContext::default(),
            inputs: &[],
        })
        .expect_err("v1 module rejects run_v2");
    assert_eq!(error.code(), "plugin.abi");
}

#[test]
fn validates_v2_custom_dimensions_bounds_and_limits() {
    use ninocut_plugins::manifest::{OutputDimensions, OutputFormat, OutputSpec};
    use ninocut_plugins::wasm::{EffectFrameContext, EffectInputV2};

    let mut manifest = common::v3_manifest("com.example.v2-custom-bounds", Vec::new());
    manifest.effect.output = Some(OutputSpec {
        formats: vec![OutputFormat::Rgba8],
        dimensions: OutputDimensions::Custom,
    });
    let fixture = common::fixture_with_manifest(
        "v2-custom-bounds",
        manifest.clone(),
        common::V2_CUSTOM_BOUNDS_WAT,
    );
    let source = pixels();
    let input = EffectInputV2 {
        width: 2,
        height: 2,
        rgba: &source,
        params: &[],
        context: EffectFrameContext::default(),
        inputs: &[],
    };
    let mut effect = host().load(&fixture.plugin).expect("load custom bounds");
    let output = effect.run_v2(&input).expect("run custom bounds");
    assert_eq!(output.width, 4);
    assert_eq!(output.height, 2);
    assert_eq!(output.rgba, vec![17u8; 32]);
    assert_eq!(output.format, 0);
    assert_eq!(output.color_space, 0);
    assert_eq!(output.bounds, Some((-3, 5)));
    assert_eq!(output.linear_rgba, None);

    let mut same = manifest.clone();
    same.id = "com.example.v2-custom-bounds-same".to_string();
    same.effect.output = Some(OutputSpec {
        formats: vec![OutputFormat::Rgba8],
        dimensions: OutputDimensions::Same,
    });
    let same_fixture = common::fixture_with_manifest(
        "v2-custom-bounds-same",
        same,
        common::V2_CUSTOM_BOUNDS_WAT,
    );
    let mut same_effect = host()
        .load(&same_fixture.plugin)
        .expect("load same manifest");
    let error = same_effect
        .run_v2(&input)
        .expect_err("same dimensions manifest rejects custom output");
    assert_eq!(error.code(), "plugin.abi");
    assert!(error.to_string().contains("must match source dimensions"));

    let limited = WasmHost::new(EffectLimits {
        fuel: 5_000_000,
        max_output_bytes: 16,
        ..EffectLimits::default()
    })
    .expect("create output-limited host");
    let mut limited_effect = limited
        .load(&fixture.plugin)
        .expect("load output-limited effect");
    let error = limited_effect
        .run_v2(&input)
        .expect_err("oversized custom output must fail");
    assert_eq!(error.code(), "plugin.resource_limit");

    let dimension_limited = WasmHost::new(EffectLimits {
        fuel: 5_000_000,
        max_dimension: 3,
        ..EffectLimits::default()
    })
    .expect("create dimension-limited host");
    let mut dimension_effect = dimension_limited
        .load(&fixture.plugin)
        .expect("load dimension-limited effect");
    let error = dimension_effect
        .run_v2(&input)
        .expect_err("oversized custom dimension must fail");
    assert_eq!(error.code(), "plugin.resource_limit");

    let overflow_fixture = common::fixture_with_manifest(
        "v2-overflow-dims",
        manifest,
        common::V2_OVERFLOW_DIMS_WAT,
    );
    let overflow_host = WasmHost::new(EffectLimits {
        fuel: 5_000_000,
        max_dimension: u32::MAX,
        ..EffectLimits::default()
    })
    .expect("create overflow host");
    let mut overflow_effect = overflow_host
        .load(&overflow_fixture.plugin)
        .expect("load overflow effect");
    let error = overflow_effect
        .run_v2(&input)
        .expect_err("overflowing output dimensions must fail");
    assert_eq!(error.code(), "plugin.abi");
    assert!(error.to_string().contains("overflow"), "{error}");
}

#[test]
fn rejects_state_bytes_above_manifest_limit() {
    use ninocut_plugins::manifest::MAX_STATE_BYTES;

    let mut manifest = common::v3_manifest("com.example.state-limit", Vec::new());
    manifest.effect.state_bytes = MAX_STATE_BYTES + 1;
    let error = manifest
        .validate()
        .expect_err("state_bytes above limit must fail validation");
    assert!(error.to_string().contains("state_bytes"));

    let mut fixture = common::fixture_with_manifest(
        "v2-state-limit",
        common::v3_manifest("com.example.state-limit", Vec::new()),
        common::V2_STATE_WAT,
    );
    fixture.plugin.manifest.effect.state_bytes = MAX_STATE_BYTES + 1;
    fixture.plugin.record.effect.state_bytes = MAX_STATE_BYTES + 1;
    let error = host()
        .load(&fixture.plugin)
        .expect_err("host must reject manifest with oversized state");
    assert_eq!(error.code(), "plugin.manifest");
}

#[test]
fn image_state_persists_fresh_flags_and_resets() {
    use ninocut_plugins::wasm::{EffectFrameContext, EffectInputV2};

    let mut manifest = common::v3_manifest("com.example.state", Vec::new());
    manifest.effect.state_bytes = 4;
    let fixture = common::fixture_with_manifest("v2-state", manifest, common::V2_STATE_WAT);
    let mut effect = host().load(&fixture.plugin).expect("load state effect");
    assert_eq!(effect.state_len(), 4);
    let source = [10u8, 20, 30, 255];
    let run = |effect: &mut ninocut_plugins::WasmEffect, params: &[u8]| {
        effect.run_v2(&EffectInputV2 {
            width: 1,
            height: 1,
            rgba: &source,
            params,
            context: EffectFrameContext::default(),
            inputs: &[],
        })
    };

    let first = run(&mut effect, &[]).expect("first run");
    assert_eq!(first.rgba, [1, 20, 30, 255]);
    assert_eq!(effect.trace()[0], (1, 1));
    assert_eq!(effect.trace()[1], (3, 4));
    assert_ne!(effect.trace()[2].1, 0);
    assert_eq!(effect.trace()[3], (5, 0));

    let mark = effect.trace().len();
    let second = run(&mut effect, &[]).expect("second run");
    assert_eq!(second.rgba, [2, 20, 30, 255]);
    let trace = &effect.trace()[mark..];
    assert_eq!(trace[0], (1, 0));
    assert_eq!(trace[1], (3, 4));
    assert_eq!(trace[3], (5, 1));

    effect.reset_state();
    assert_eq!(effect.state_len(), 4);
    let mark = effect.trace().len();
    let after_reset = run(&mut effect, &[]).expect("run after reset");
    assert_eq!(after_reset.rgba, [1, 20, 30, 255]);
    let trace = &effect.trace()[mark..];
    assert_eq!(trace[0], (1, 1));
    assert_eq!(trace[3], (5, 0));
}

#[test]
fn image_state_failure_keeps_prior_state_and_trap_poisons() {
    use ninocut_plugins::wasm::{EffectFrameContext, EffectInputV2};

    let mut manifest = common::v3_manifest("com.example.state-fail", Vec::new());
    manifest.effect.state_bytes = 4;
    let fixture = common::fixture_with_manifest(
        "v2-state-fail",
        manifest,
        common::V2_STATE_WAT,
    );
    let mut effect = host().load(&fixture.plugin).expect("load state effect");
    let source = [0u8, 0, 0, 255];
    let run = |effect: &mut ninocut_plugins::WasmEffect, params: &[u8]| {
        effect.run_v2(&EffectInputV2 {
            width: 1,
            height: 1,
            rgba: &source,
            params,
            context: EffectFrameContext::default(),
            inputs: &[],
        })
    };
    assert_eq!(run(&mut effect, &[]).expect("run one").rgba[0], 1);
    assert_eq!(run(&mut effect, &[]).expect("run two").rgba[0], 2);

    let error = run(&mut effect, &[1]).expect_err("guest failure");
    assert_eq!(error.code(), "plugin.guest_failure");
    match error {
        HostError::GuestFailure { status, .. } => assert_eq!(status, 7),
        other => panic!("unexpected error: {other:?}"),
    }
    assert!(!effect.is_poisoned());
    assert_eq!(run(&mut effect, &[]).expect("run after failure").rgba[0], 3);

    let error = run(&mut effect, &[2]).expect_err("guest trap");
    assert_eq!(error.code(), "plugin.trap");
    assert!(effect.is_poisoned());
    let error = run(&mut effect, &[]).expect_err("poisoned");
    assert_eq!(error.code(), "plugin.poisoned");
}

#[test]
fn image_state_allocates_after_extras_and_frees_in_reverse_order() {
    use ninocut_plugins::wasm::{EffectFrameContext, EffectInputV2};

    let mut manifest = common::v3_manifest("com.example.state-order", Vec::new());
    manifest.effect.state_bytes = 4;
    let fixture = common::fixture_with_manifest(
        "v2-state-order",
        manifest,
        common::V2_STATE_WAT,
    );
    let mut effect = host().load(&fixture.plugin).expect("load state effect");
    let source = [10u8, 20, 30, 255];
    let params = [0u8];
    let output = effect
        .run_v2(&EffectInputV2 {
            width: 1,
            height: 1,
            rgba: &source,
            params: &params,
            context: EffectFrameContext::default(),
            inputs: &[],
        })
        .expect("run state effect");
    assert_eq!(output.rgba[0], 1);
    // Image context is 96 bytes plus one 32-byte source descriptor = 128 bytes
    // at 4096; params at 4224 (1 byte, aligned to 4228), source at 4228 (4),
    // state at 4232 (4), guest output at 4236 (4). Reverse free order is
    // output, state, source, params, context.
    assert_eq!(
        effect.trace(),
        &[
            (1, 1),
            (3, 4),
            (4, 4232),
            (5, 0),
            (2, 4236),
            (2, 4232),
            (2, 4228),
            (2, 4224),
            (2, 4096),
        ]
    );
}

#[test]
fn exposes_v2_input_availability_and_dimensions_in_descriptors() {
    use ninocut_plugins::manifest::{InputRole, InputSpec};
    use ninocut_plugins::wasm::{
        EffectFrameContext, EffectInputV2, EffectNamedInput, EffectNamedInputData,
    };

    let mut manifest = common::v3_manifest("com.example.v2-query", Vec::new());
    manifest.effect.inputs = vec![
        InputSpec {
            name: "img".to_string(),
            role: InputRole::Image,
            required: false,
            description: String::new(),
        },
        InputSpec {
            name: "opt".to_string(),
            role: InputRole::Matte,
            required: false,
            description: String::new(),
        },
        InputSpec {
            name: "blob".to_string(),
            role: InputRole::Data,
            required: false,
            description: String::new(),
        },
    ];
    let fixture = common::fixture_with_manifest("v2-query", manifest, common::V2_QUERY_WAT);
    let mut effect = host().load(&fixture.plugin).expect("load v2 query plugin");
    let source = [0x11u8; 16];
    let img = [0x22u8; 24];
    let blob = [1u8, 2, 3, 4];
    let inputs = [
        EffectNamedInput {
            name: "img",
            data: EffectNamedInputData::Rgba8 {
                width: 3,
                height: 2,
                rgba: &img,
            },
        },
        EffectNamedInput {
            name: "blob",
            data: EffectNamedInputData::RawBytes(&blob),
        },
    ];
    let output = effect
        .run_v2(&EffectInputV2 {
            width: 2,
            height: 2,
            rgba: &source,
            params: &[],
            context: EffectFrameContext::default(),
            inputs: &inputs,
        })
        .expect("run v2 query plugin");
    assert_eq!(output.rgba, source);
    assert_eq!(
        effect.trace(),
        &[
            (10, 1),
            (20, 2),
            (30, 2),
            (40, 0),
            (11, 1),
            (21, 3),
            (31, 2),
            (41, 0),
            (12, 0),
            (22, 0),
            (32, 0),
            (42, 0),
            (13, 1),
            (23, 0),
            (33, 0),
            (43, u32::MAX),
        ]
    );
}

