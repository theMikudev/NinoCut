//! End-to-end tests for the sandboxed audio effect host ABI.

#![cfg(feature = "wasm")]

mod common;

use ninocut_plugins::manifest::PresetSpec;
use ninocut_plugins::wasm::{
    AudioEffectInput, EffectInput, EffectInputV2, EffectLimits, EffectMedia, HostError, WasmHost,
};

fn host() -> WasmHost {
    WasmHost::new(EffectLimits {
        fuel: 5_000_000,
        ..EffectLimits::default()
    })
    .expect("create audio effect host")
}

fn approx(actual: f32, expected: f32, tolerance: f32, label: &str) {
    assert!(
        (actual - expected).abs() <= tolerance,
        "{label}: expected {expected}, got {actual}"
    );
}

fn assert_samples(actual: &[f32], expected: &[f32]) {
    assert_eq!(actual.len(), expected.len());
    for (index, (left, right)) in actual.iter().zip(expected).enumerate() {
        approx(*left, *right, 1e-6, &format!("sample {index}"));
    }
}

#[test]
fn runs_audio_gain_with_defaults_overrides_and_presets() {
    let params = vec![common::float_param("gain", 1.0, None, None)];
    let mut manifest = common::v3_audio_manifest("com.example.audio-gain", params);
    manifest.effect.presets = vec![PresetSpec {
        name: "loud".to_string(),
        description: String::new(),
        params: serde_json::from_value(serde_json::json!({ "gain": 2.0 }))
            .expect("preset params"),
    }];
    let fixture = common::fixture_with_manifest(
        "audio-gain",
        manifest.clone(),
        common::AUDIO_GAIN_WAT,
    );
    let mut effect = host().load(&fixture.plugin).expect("load audio plugin");
    assert_eq!(effect.media(), EffectMedia::Audio);
    assert_eq!(effect.abi_version(), 1);

    let input = [0.25f32, -0.5, 0.75, 1.0, 0.0, -1.0];
    let defaults = manifest.default_params_bytes();
    let output = effect
        .run_audio(&AudioEffectInput {
            sample_rate: 48_000,
            channels: 2,
            interleaved: &input,
            params: &defaults,
        })
        .expect("run audio gain");
    assert_eq!(output.sample_rate, 48_000);
    assert_eq!(output.channels, 2);
    assert_eq!(output.frames, 3);
    assert_samples(&output.interleaved, &input);
    assert!(output.fuel_used > 0);

    let overrides = manifest
        .encode_params_json(r#"{"gain": 0.5}"#)
        .expect("encode overrides");
    let output = effect
        .run_audio(&AudioEffectInput {
            sample_rate: 44_100,
            channels: 2,
            interleaved: &input,
            params: &overrides,
        })
        .expect("run override gain");
    assert_samples(
        &output.interleaved,
        &input.map(|sample| sample * 0.5).to_vec(),
    );

    let preset = manifest
        .compile_params("", Some("loud"))
        .expect("compile preset")
        .bytes_at(0);
    let output = effect
        .run_audio(&AudioEffectInput {
            sample_rate: 48_000,
            channels: 2,
            interleaved: &input,
            params: &preset,
        })
        .expect("run preset gain");
    assert_samples(
        &output.interleaved,
        &input.map(|sample| sample * 2.0).to_vec(),
    );

    let combined = manifest
        .compile_params(r#"{"gain": -1.0}"#, Some("loud"))
        .expect("compile preset plus override")
        .bytes_at(0);
    let output = effect
        .run_audio(&AudioEffectInput {
            sample_rate: 48_000,
            channels: 2,
            interleaved: &input,
            params: &combined,
        })
        .expect("run combined gain");
    assert_samples(
        &output.interleaved,
        &input.map(|sample| -sample).to_vec(),
    );

    let output = effect
        .run_audio(&AudioEffectInput {
            sample_rate: 8_000,
            channels: 2,
            interleaved: &input,
            params: &[],
        })
        .expect("run without params uses gain 1");
    assert_samples(&output.interleaved, &input);
}

#[test]
fn swaps_stereo_channels() {
    let manifest = common::v3_audio_manifest("com.example.audio-swap", Vec::new());
    let fixture = common::fixture_with_manifest(
        "audio-swap",
        manifest,
        common::AUDIO_SWAP_WAT,
    );
    let mut effect = host().load(&fixture.plugin).expect("load audio plugin");
    let input = [0.1f32, 0.2, 0.3, 0.4, -0.5, 0.5];
    let output = effect
        .run_audio(&AudioEffectInput {
            sample_rate: 48_000,
            channels: 2,
            interleaved: &input,
            params: &[],
        })
        .expect("run stereo swap");
    assert_eq!(output.frames, 3);
    assert_samples(&output.interleaved, &[0.2, 0.1, 0.4, 0.3, 0.5, -0.5]);
}

#[test]
fn frees_output_params_input_context_in_reverse_order() {
    let manifest = common::v3_audio_manifest("com.example.audio-trace", Vec::new());
    let fixture = common::fixture_with_manifest(
        "audio-trace",
        manifest,
        common::AUDIO_TRACE_WAT,
    );
    let mut effect = host().load(&fixture.plugin).expect("load tracing plugin");
    let input = [0.25f32, -0.5, 0.75, -1.0];
    let params = [0u8; 4];
    let output = effect
        .run_audio(&AudioEffectInput {
            sample_rate: 48_000,
            channels: 2,
            interleaved: &input,
            params: &params,
        })
        .expect("run tracing audio effect");
    assert_samples(&output.interleaved, &input);
    // context 1024 (96 bytes) -> params 1120 (4 bytes) -> input 1124 (16 bytes)
    // -> guest output 1140 (16 bytes); reverse free order output, input,
    // params, context.
    assert_eq!(
        effect.trace(),
        &[(2, 1140), (2, 1124), (2, 1120), (2, 1024)]
    );
}

#[test]
fn rejects_wrong_media_and_wrong_or_missing_exports() {
    let image_fixture = common::fixture_with_manifest(
        "audio-wrong-media-image",
        common::v3_manifest("com.example.image-only", Vec::new()),
        common::V2_CUSTOM_DIMS_WAT,
    );
    let mut image = host().load(&image_fixture.plugin).expect("load image plugin");
    assert_eq!(image.media(), EffectMedia::Image);
    let error = image
        .run_audio(&AudioEffectInput {
            sample_rate: 48_000,
            channels: 1,
            interleaved: &[0.0],
            params: &[],
        })
        .expect_err("run_audio on image plugin");
    assert_eq!(error.code(), "plugin.wrong_media");
    assert!(!image.is_poisoned());

    let audio_fixture = common::fixture_with_manifest(
        "audio-wrong-media-audio",
        common::v3_audio_manifest("com.example.audio-only", Vec::new()),
        common::AUDIO_GAIN_WAT,
    );
    let mut audio = host().load(&audio_fixture.plugin).expect("load audio plugin");
    let source = [0u8; 16];
    let error = audio
        .run(&EffectInput {
            width: 2,
            height: 2,
            rgba: &source,
            params: &[],
        })
        .expect_err("run on audio plugin");
    assert_eq!(error.code(), "plugin.wrong_media");
    let error = audio
        .run_v2(&EffectInputV2 {
            width: 2,
            height: 2,
            rgba: &source,
            params: &[],
            context: Default::default(),
            inputs: &[],
        })
        .expect_err("run_v2 on audio plugin");
    assert_eq!(error.code(), "plugin.wrong_media");
    assert!(!audio.is_poisoned());

    let missing_audio_fixture = common::fixture_with_manifest(
        "audio-missing-export",
        common::v3_audio_manifest("com.example.audio-missing", Vec::new()),
        common::V2_CUSTOM_DIMS_WAT,
    );
    let error = host()
        .load(&missing_audio_fixture.plugin)
        .expect_err("missing process_audio");
    assert_eq!(error.code(), "plugin.abi");
    assert!(error.to_string().contains("process_audio"));

    let image_with_audio_wat = common::fixture_with_manifest(
        "image-with-audio-export",
        common::v3_manifest("com.example.image-missing", Vec::new()),
        common::AUDIO_GAIN_WAT,
    );
    let error = host()
        .load(&image_with_audio_wat.plugin)
        .expect_err("missing process_v2");
    assert_eq!(error.code(), "plugin.abi");
    assert!(error.to_string().contains("process_v2"));
}

#[test]
fn validates_audio_inputs_and_limits() {
    let manifest = common::v3_audio_manifest("com.example.audio-validate", Vec::new());
    let fixture = common::fixture_with_manifest(
        "audio-validate",
        manifest,
        common::AUDIO_GAIN_WAT,
    );
    let mut effect = host().load(&fixture.plugin).expect("load audio plugin");
    let samples = [0.1f32, 0.2, 0.3, 0.4];

    let cases: [(u32, u32, usize); 6] = [
        (7_999, 2, samples.len()),
        (192_001, 2, samples.len()),
        (48_000, 0, samples.len()),
        (48_000, 9, samples.len()),
        (48_000, 2, 3),
        (48_000, 2, 0),
    ];
    for (sample_rate, channels, count) in cases {
        let error = effect
            .run_audio(&AudioEffectInput {
                sample_rate,
                channels,
                interleaved: &samples[..count],
                params: &[],
            })
            .expect_err("invalid audio input must fail");
        assert_eq!(
            error.code(),
            "plugin.invalid_input",
            "sample_rate={sample_rate} channels={channels} samples={count}"
        );
        assert!(!effect.is_poisoned());
    }

    let limited = WasmHost::new(EffectLimits {
        max_audio_samples: 3,
        ..EffectLimits::default()
    })
    .expect("sample-limited host");
    let mut limited_effect = limited.load(&fixture.plugin).expect("load limited");
    let error = limited_effect
        .run_audio(&AudioEffectInput {
            sample_rate: 48_000,
            channels: 2,
            interleaved: &samples,
            params: &[],
        })
        .expect_err("sample limit");
    assert_eq!(error.code(), "plugin.resource_limit");

    let byte_limited = WasmHost::new(EffectLimits {
        max_input_bytes: 4,
        ..EffectLimits::default()
    })
    .expect("byte-limited host");
    let mut byte_effect = byte_limited.load(&fixture.plugin).expect("load bytes");
    let error = byte_effect
        .run_audio(&AudioEffectInput {
            sample_rate: 48_000,
            channels: 2,
            interleaved: &samples,
            params: &[],
        })
        .expect_err("byte limit");
    assert_eq!(error.code(), "plugin.resource_limit");

    for invalid in [0usize, 64_000_001] {
        let error = WasmHost::new(EffectLimits {
            max_audio_samples: invalid,
            ..EffectLimits::default()
        })
        .expect_err("invalid max_audio_samples");
        assert_eq!(error.code(), "plugin.invalid_input");
    }
}

#[test]
fn rejects_invalid_audio_descriptors_nonfinite_output_and_guest_failures() {
    let manifest = common::v3_audio_manifest("com.example.audio-desc", Vec::new());
    let fixture = common::fixture_with_manifest(
        "audio-desc",
        manifest,
        common::AUDIO_DESCRIPTOR_WAT,
    );
    let mut effect = host().load(&fixture.plugin).expect("load audio plugin");
    let input = [0.25f32, -0.25, 0.5, -0.5];

    let run_mode = |effect: &mut ninocut_plugins::WasmEffect, mode: u8| {
        let params = [mode, 0, 0, 0];
        effect.run_audio(&AudioEffectInput {
            sample_rate: 48_000,
            channels: 2,
            interleaved: &input,
            params: &params,
        })
    };

    let output = run_mode(&mut effect, 0).expect("good descriptor");
    assert_samples(&output.interleaved, &input);

    for (mode, needle) in [(1, "channels"), (2, "frames"), (3, "length"), (4, "format"), (5, "non-finite")] {
        let error = run_mode(&mut effect, mode).expect_err("invalid descriptor or output");
        assert_eq!(error.code(), "plugin.abi", "mode {mode}: {error}");
        assert!(
            error.to_string().contains(needle),
            "mode {mode}: {error} lacks {needle}"
        );
        assert!(!effect.is_poisoned());
    }

    let error = run_mode(&mut effect, 6).expect_err("guest failure");
    assert_eq!(error.code(), "plugin.guest_failure");
    match error {
        HostError::GuestFailure { status, .. } => assert_eq!(status, 9),
        other => panic!("unexpected error: {other:?}"),
    }
}

#[test]
fn traps_and_fuel_exhaustion_poison_audio_instances() {
    let trap_fixture = common::fixture_with_manifest(
        "audio-trap",
        common::v3_audio_manifest("com.example.audio-trap", Vec::new()),
        common::AUDIO_TRAPPING_WAT,
    );
    let mut trapped = host().load(&trap_fixture.plugin).expect("load trapping audio");
    let input = [0.5f32];
    let error = trapped
        .run_audio(&AudioEffectInput {
            sample_rate: 48_000,
            channels: 1,
            interleaved: &input,
            params: &[],
        })
        .expect_err("trap must be isolated");
    assert_eq!(error.code(), "plugin.trap");
    assert!(trapped.is_poisoned());
    let error = trapped
        .run_audio(&AudioEffectInput {
            sample_rate: 48_000,
            channels: 1,
            interleaved: &input,
            params: &[],
        })
        .expect_err("poisoned audio instance refuses reuse");
    assert_eq!(error.code(), "plugin.poisoned");

    let fuel_host = WasmHost::new(EffectLimits {
        fuel: 100_000,
        fuel_per_audio_sample: 0,
        ..EffectLimits::default()
    })
    .expect("fuel-limited host");
    let loop_fixture = common::fixture_with_manifest(
        "audio-loop",
        common::v3_audio_manifest("com.example.audio-loop", Vec::new()),
        common::AUDIO_LOOPING_WAT,
    );
    let mut looping = fuel_host.load(&loop_fixture.plugin).expect("load looping audio");
    let error = looping
        .run_audio(&AudioEffectInput {
            sample_rate: 48_000,
            channels: 1,
            interleaved: &input,
            params: &[],
        })
        .expect_err("endless audio loop must exhaust fuel");
    assert_eq!(error.code(), "plugin.fuel_exhausted");
    match error {
        HostError::FuelExhausted { plugin, fuel } => {
            assert_eq!(plugin, "com.example.audio-loop");
            assert_eq!(fuel, 100_000);
        }
        other => panic!("unexpected error: {other:?}"),
    }
    assert!(looping.is_poisoned());
}

#[test]
fn explicit_fuel_limit_override_controls_audio_budget_and_exhaustion() {
    let loop_fixture = common::fixture_with_manifest(
        "audio-override-loop",
        common::v3_audio_manifest("com.example.audio-override-loop", Vec::new()),
        common::AUDIO_LOOPING_WAT,
    );
    let host = WasmHost::new(
        EffectLimits::default()
            .with_fuel_limit(1_000_000)
            .expect("lowered explicit audio limit"),
    )
    .expect("create lowered audio host");
    assert_eq!(host.limits().fuel, 1_000_000);
    assert_eq!(host.limits().max_fuel, 1_000_000);
    assert_eq!(host.limits().fuel_for_audio(1_000), 1_000_000);
    let input = [0.0f32; 8];
    for _ in 0..2 {
        let mut looping = host.load(&loop_fixture.plugin).expect("load looping audio");
        let error = looping
            .run_audio(&AudioEffectInput {
                sample_rate: 48_000,
                channels: 1,
                interleaved: &input,
                params: &[],
            })
            .expect_err("endless audio loop must exhaust the override budget");
        assert_eq!(error.code(), "plugin.fuel_exhausted");
        match error {
            HostError::FuelExhausted { plugin, fuel } => {
                assert_eq!(plugin, "com.example.audio-override-loop");
                assert_eq!(fuel, 1_000_000);
            }
            other => panic!("unexpected error: {other:?}"),
        }
    }
    let raised = EffectLimits::default()
        .with_fuel_limit(4_000_000_000)
        .expect("raised explicit audio limit");
    assert_eq!(raised.fuel_for_audio(1_000_000), 712_000_000);
}

#[test]
fn scales_audio_fuel_with_sample_count() {
    let fixture = common::fixture_with_manifest(
        "audio-finite-loop",
        common::v3_audio_manifest("com.example.audio-finite-loop", Vec::new()),
        common::AUDIO_FINITE_LOOP_WAT,
    );
    let host = WasmHost::new(EffectLimits {
        fuel: 10_000,
        fuel_per_audio_sample: 200,
        max_fuel: 50_000_000,
        ..EffectLimits::default()
    })
    .expect("create scaled audio fuel host");
    assert_eq!(host.limits().fuel_for_audio(1), 10_200);
    assert_eq!(host.limits().fuel_for_audio(4096), 10_000 + 4096 * 200);

    let small = [0.25f32];
    let mut small_effect = host.load(&fixture.plugin).expect("load small fixture");
    let error = small_effect
        .run_audio(&AudioEffectInput {
            sample_rate: 48_000,
            channels: 1,
            interleaved: &small,
            params: &[],
        })
        .expect_err("fixed loop exceeds the small audio budget");
    assert_eq!(error.code(), "plugin.fuel_exhausted");
    match error {
        HostError::FuelExhausted { plugin, fuel } => {
            assert_eq!(plugin, "com.example.audio-finite-loop");
            assert_eq!(fuel, 10_200);
        }
        other => panic!("unexpected error: {other:?}"),
    }

    let samples: Vec<f32> = (0..4096)
        .map(|index| ((index % 101) as f32 - 50.0) / 100.0)
        .collect();
    let run = |effect: &mut ninocut_plugins::WasmEffect| {
        effect
            .run_audio(&AudioEffectInput {
                sample_rate: 48_000,
                channels: 1,
                interleaved: &samples,
                params: &[],
            })
            .expect("scaled audio budget covers the fixed loop")
    };
    let mut large_effect = host.load(&fixture.plugin).expect("load large fixture");
    let first = run(&mut large_effect);
    assert_eq!(first.interleaved, samples);
    assert!(first.fuel_used > host.limits().fuel);
    assert!(first.fuel_used <= host.limits().fuel_for_audio(samples.len()));
    let mut second_effect = host.load(&fixture.plugin).expect("load second fixture");
    let second = run(&mut second_effect);
    assert_eq!(
        second.fuel_used, first.fuel_used,
        "fuel accounting is deterministic"
    );
}

#[test]
fn caps_scaled_audio_fuel_at_max_fuel() {
    let loop_fixture = common::fixture_with_manifest(
        "audio-fuel-cap",
        common::v3_audio_manifest("com.example.audio-loop-cap", Vec::new()),
        common::AUDIO_LOOPING_WAT,
    );
    let host = WasmHost::new(EffectLimits {
        fuel: 10_000,
        fuel_per_audio_sample: 1000,
        max_fuel: 50_000,
        ..EffectLimits::default()
    })
    .expect("create capped audio fuel host");
    assert_eq!(host.limits().fuel_for_audio(4096), 50_000);
    let samples = vec![0.0f32; 4096];
    let mut looping = host.load(&loop_fixture.plugin).expect("load looping audio");
    let error = looping
        .run_audio(&AudioEffectInput {
            sample_rate: 48_000,
            channels: 1,
            interleaved: &samples,
            params: &[],
        })
        .expect_err("endless audio loop must exhaust the capped budget");
    assert_eq!(error.code(), "plugin.fuel_exhausted");
    match error {
        HostError::FuelExhausted { plugin, fuel } => {
            assert_eq!(plugin, "com.example.audio-loop-cap");
            assert_eq!(fuel, 50_000);
        }
        other => panic!("unexpected error: {other:?}"),
    }
    assert!(looping.is_poisoned());
}

#[test]
fn audio_state_persists_resets_and_frees_in_reverse_order() {
    let mut manifest = common::v3_audio_manifest("com.example.audio-state", Vec::new());
    manifest.effect.state_bytes = 4;
    let fixture = common::fixture_with_manifest(
        "audio-state",
        manifest,
        common::AUDIO_STATE_WAT,
    );
    let mut effect = host().load(&fixture.plugin).expect("load audio state plugin");
    assert_eq!(effect.state_len(), 4);
    let input = [0.0f32, 0.0];
    let run = |effect: &mut ninocut_plugins::WasmEffect, params: &[u8]| {
        effect.run_audio(&AudioEffectInput {
            sample_rate: 48_000,
            channels: 2,
            interleaved: &input,
            params,
        })
    };

    let first = run(&mut effect, &[0]).expect("first audio run");
    assert_samples(&first.interleaved, &[1.0, 1.0]);
    // Context 96 at 4096 (ends 4192), params 1 at 4192 (ends 4196), input
    // 8 bytes at 4196 (ends 4204), state 4 at 4204 (ends 4208), guest output
    // 8 at 4208 (ends 4216); reverse free order output, state, input, params,
    // context.
    assert_eq!(
        effect.trace(),
        &[
            (1, 1),
            (3, 4),
            (4, 4204),
            (5, 0),
            (2, 4208),
            (2, 4204),
            (2, 4196),
            (2, 4192),
            (2, 4096),
        ]
    );

    let mark = effect.trace().len();
    let second = run(&mut effect, &[0]).expect("second audio run");
    assert_samples(&second.interleaved, &[2.0, 2.0]);
    let trace = &effect.trace()[mark..];
    assert_eq!(trace[0], (1, 0));
    assert_eq!(trace[1], (3, 4));
    assert_eq!(trace[3], (5, 1));

    effect.reset_state();
    let mark = effect.trace().len();
    let after_reset = run(&mut effect, &[0]).expect("audio run after reset");
    assert_samples(&after_reset.interleaved, &[1.0, 1.0]);
    let trace = &effect.trace()[mark..];
    assert_eq!(trace[0], (1, 1));
    assert_eq!(trace[3], (5, 0));

    let error = run(&mut effect, &[1]).expect_err("audio guest failure");
    assert_eq!(error.code(), "plugin.guest_failure");
    match error {
        HostError::GuestFailure { status, .. } => assert_eq!(status, 9),
        other => panic!("unexpected error: {other:?}"),
    }
    assert!(!effect.is_poisoned());
    let after_failure = run(&mut effect, &[0]).expect("audio run after failure");
    assert_samples(&after_failure.interleaved, &[2.0, 2.0]);

    let error = run(&mut effect, &[2]).expect_err("audio guest trap");
    assert_eq!(error.code(), "plugin.trap");
    assert!(effect.is_poisoned());
    let error = run(&mut effect, &[0]).expect_err("poisoned audio instance");
    assert_eq!(error.code(), "plugin.poisoned");
}
