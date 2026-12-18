use ninocut_plugin_builder::metadata::{parse_metadata, ParamValue};
use ninocut_plugin_builder::v3::compile_v3;
use wasmtime::{Engine, Instance, Linker, Memory, Module, Store, TypedFunc};

struct Harness {
    store: Store<()>,
    memory: Memory,
    alloc: TypedFunc<u32, u32>,
    dealloc: TypedFunc<(u32, u32), ()>,
    process: TypedFunc<u32, u32>,
}

#[derive(Debug, Clone)]
struct ContextSpec {
    sample_rate: u32,
    channels: u32,
    frames: u32,
    version: u32,
    flags: u32,
    reserved: u32,
    ctx_zero: bool,
    in_len_override: Option<u32>,
}

impl ContextSpec {
    fn new(sample_rate: u32, channels: u32, frames: u32) -> Self {
        Self {
            sample_rate,
            channels,
            frames,
            version: 1,
            flags: 0,
            reserved: 0,
            ctx_zero: false,
            in_len_override: None,
        }
    }
}

#[derive(Debug, Clone)]
struct Outcome {
    status: u32,
    out_ptr: u32,
    out_len: u32,
    channels: u32,
    frames: u32,
    format: u32,
    reserved_24: u32,
    reserved_28: u32,
    samples: Vec<f32>,
    ctx_ptr: u32,
}

impl Harness {
    fn new(wasm: &[u8]) -> Self {
        let engine = Engine::default();
        let module = Module::new(&engine, wasm).expect("module compiles");
        for import in module.imports() {
            panic!("unexpected import {}.{}", import.module(), import.name());
        }
        let mut store = Store::new(&engine, ());
        let linker = Linker::new(&engine);
        let instance: Instance = linker
            .instantiate(&mut store, &module)
            .expect("module instantiates without imports");
        let memory = instance
            .get_export(&mut store, "memory")
            .and_then(|export| export.into_memory())
            .expect("memory export");
        let alloc = instance
            .get_typed_func::<u32, u32>(&mut store, "alloc")
            .expect("alloc export");
        let dealloc = instance
            .get_typed_func::<(u32, u32), ()>(&mut store, "dealloc")
            .expect("dealloc export");
        let process = instance
            .get_typed_func::<u32, u32>(&mut store, "process_audio")
            .expect("process_audio export");
        Self {
            store,
            memory,
            alloc,
            dealloc,
            process,
        }
    }

    fn alloc_write(&mut self, bytes: &[u8]) -> (u32, u32) {
        let len = u32::try_from(bytes.len()).unwrap();
        if len == 0 {
            return (0, 0);
        }
        let pointer = self.alloc.call(&mut self.store, len).unwrap();
        assert_ne!(pointer, 0, "alloc failed for {len} bytes");
        self.memory
            .write(&mut self.store, pointer as usize, bytes)
            .unwrap();
        (pointer, len)
    }

    fn write(&mut self, pointer: u32, bytes: &[u8]) {
        self.memory
            .write(&mut self.store, pointer as usize, bytes)
            .unwrap();
    }

    fn read(&self, pointer: u32, len: usize) -> Vec<u8> {
        let mut out = vec![0u8; len];
        self.memory
            .read(&self.store, pointer as usize, &mut out)
            .unwrap();
        out
    }

    fn free(&mut self, pointer: u32, len: u32) {
        if pointer != 0 && len != 0 {
            self.dealloc.call(&mut self.store, (pointer, len)).unwrap();
        }
    }

    fn run(&mut self, input: &[f32], params: &[u8], spec: &ContextSpec) -> Outcome {
        let mut input_bytes = Vec::with_capacity(input.len() * 4);
        for sample in input {
            input_bytes.extend_from_slice(&sample.to_le_bytes());
        }
        let ctx_ptr = self.alloc.call(&mut self.store, 64).unwrap();
        assert_ne!(ctx_ptr, 0);
        let (in_ptr, in_len_actual) = self.alloc_write(&input_bytes);
        let (params_ptr, params_len) = self.alloc_write(params);
        let in_len = spec.in_len_override.unwrap_or(in_len_actual);

        let mut ctx = vec![0u8; 64];
        ctx[0..4].copy_from_slice(&spec.version.to_le_bytes());
        ctx[4..8].copy_from_slice(&spec.flags.to_le_bytes());
        ctx[8..12].copy_from_slice(&spec.sample_rate.to_le_bytes());
        ctx[12..16].copy_from_slice(&spec.channels.to_le_bytes());
        ctx[16..20].copy_from_slice(&spec.frames.to_le_bytes());
        ctx[20..24].copy_from_slice(&params_ptr.to_le_bytes());
        ctx[24..28].copy_from_slice(&params_len.to_le_bytes());
        ctx[28..32].copy_from_slice(&in_ptr.to_le_bytes());
        ctx[32..36].copy_from_slice(&in_len.to_le_bytes());
        for offset in [36usize, 40, 44, 48, 52, 56, 60] {
            ctx[offset..offset + 4].copy_from_slice(&spec.reserved.to_le_bytes());
        }
        self.write(ctx_ptr, &ctx);

        let descriptor_ptr = self
            .process
            .call(&mut self.store, if spec.ctx_zero { 0 } else { ctx_ptr })
            .expect("process_audio does not trap");
        let raw = self.read(descriptor_ptr, 32);
        let u32_at = |offset: usize| {
            u32::from_le_bytes(raw[offset..offset + 4].try_into().unwrap())
        };
        let status = u32_at(0);
        let out_ptr = u32_at(4);
        let out_len = u32_at(8);
        let channels = u32_at(12);
        let frames = u32_at(16);
        let format = u32_at(20);
        let reserved_24 = u32_at(24);
        let reserved_28 = u32_at(28);
        let mut samples = Vec::new();
        if status == 0 && out_ptr != 0 && out_len > 0 {
            let bytes = self.read(out_ptr, out_len as usize);
            assert_eq!(bytes.len() % 4, 0);
            for chunk in bytes.chunks_exact(4) {
                samples.push(f32::from_le_bytes(chunk.try_into().unwrap()));
            }
        }
        if status == 0 && out_ptr != 0 && out_len > 0 {
            self.free(out_ptr, out_len);
        }
        self.free(params_ptr, params_len);
        self.free(in_ptr, in_len_actual);
        self.free(ctx_ptr, 64);
        Outcome {
            status,
            out_ptr,
            out_len,
            channels,
            frames,
            format,
            reserved_24,
            reserved_28,
            samples,
            ctx_ptr,
        }
    }
}

fn metadata_json(media: &str, params_json: &str, extra_effect: &str) -> String {
    format!(
        r#"{{"schema":"ninocut.plugin/v3","id":"com.example.audio","name":"Audio","type":"effect","effect":{{"name":"Audio","media":"{media}","params":{params_json}{extra_effect}}}}}"#
    )
}

fn compile_audio(source: &str, params_json: &str, extra_effect: &str) -> Vec<u8> {
    let metadata = parse_metadata(&metadata_json("audio", params_json, extra_effect)).unwrap();
    compile_v3(source, &metadata).unwrap().wasm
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
        approx(*left, *right, 1e-5, &format!("sample {index}"));
    }
}

#[test]
fn audio_gain_params_and_presets_metadata() {
    let metadata = parse_metadata(&metadata_json(
        "audio",
        r#"[{"name":"gain","type":"float","default":0.5,"min":0.0,"max":4.0}]"#,
        r#","presets":[{"name":"loud","params":{"gain":2.0}}]"#,
    ))
    .unwrap();
    assert_eq!(metadata.media.as_str(), "audio");
    assert_eq!(metadata.presets[0].params["gain"], ParamValue::Float(2.0));

    let source = r#"
        audio {
            let gain = param("gain");
            out = out * gain;
        }
    "#;
    let first = compile_v3(source, &metadata).unwrap().wasm;
    let second = compile_v3(source, &metadata).unwrap().wasm;
    assert_eq!(first, second, "audio compilation is deterministic");

    let mut harness = Harness::new(&first);
    let input = [0.5f32, -0.25, 1.0, -1.0];
    let defaults = metadata.default_params_bytes();
    let spec = ContextSpec::new(48_000, 2, 2);
    let outcome = harness.run(&input, &defaults, &spec);
    assert_eq!(outcome.status, 0);
    assert_eq!(outcome.channels, 2);
    assert_eq!(outcome.frames, 2);
    assert_eq!(outcome.out_len, 16);
    assert_eq!(outcome.format, 0);
    assert_eq!(outcome.reserved_24, 0);
    assert_eq!(outcome.reserved_28, 0);
    assert_samples(&outcome.samples, &[0.25, -0.125, 0.5, -0.5]);

    let preset_blob = 2.0f32.to_le_bytes();
    let outcome = harness.run(&input, &preset_blob, &spec);
    assert_samples(&outcome.samples, &[1.0, -0.5, 2.0, -2.0]);

    let repeated = harness.run(&input, &defaults, &spec);
    assert_samples(&repeated.samples, &[0.25, -0.125, 0.5, -0.5]);
}

#[test]
fn audio_stereo_swap_and_input_at_bounds() {
    let source = r#"
        audio {
            let other = 1.0 - channel;
            let swapped = input_at(other, index);
            let outside = input_at(9.0, index) + input_at(channel, frames) + input_at(channel, -1.0);
            out = swapped + outside;
        }
    "#;
    let wasm = compile_audio(source, "[]", "");
    let mut harness = Harness::new(&wasm);
    let input = [0.1f32, 0.2, 0.3, 0.4, -0.5, 0.5];
    let outcome = harness.run(&input, &[], &ContextSpec::new(48_000, 2, 3));
    assert_eq!(outcome.status, 0);
    assert_samples(&outcome.samples, &[0.2, 0.1, 0.4, 0.3, 0.5, -0.5]);
}

#[test]
fn audio_builtins_report_context_values() {
    let source = r#"
        audio {
            out = channel * 0.1
                + channels * 0.01
                + index * 0.001
                + frames * 0.0001
                + sample_rate * 0.00001
                + time
                + duration * 10.0;
        }
    "#;
    let wasm = compile_audio(source, "[]", "");
    let mut harness = Harness::new(&wasm);
    let input = [0.0f32; 4];
    let outcome = harness.run(&input, &[], &ContextSpec::new(8000, 2, 2));
    assert_eq!(outcome.status, 0);
    let mut expected = Vec::new();
    for frame in 0..2u32 {
        for channel in 0..2u32 {
            let value = channel as f32 * 0.1
                + 2.0 * 0.01
                + frame as f32 * 0.001
                + 2.0 * 0.0001
                + 8000.0 * 0.00001
                + (frame as f32 / 8000.0)
                + (2.0 / 8000.0) * 10.0;
            expected.push(value);
        }
    }
    assert_samples(&outcome.samples, &expected);
}

#[test]
fn audio_buffers_are_zeroed_once_per_call() {
    let source = r#"
        buffer hits[2];
        audio {
            let before = hits[channel];
            hits[channel] = before + 1.0;
            out = before * 0.01;
        }
    "#;
    let wasm = compile_audio(source, "[]", "");
    let mut harness = Harness::new(&wasm);
    let input = [0.0f32; 6];
    let spec = ContextSpec::new(48_000, 2, 3);
    let first = harness.run(&input, &[], &spec);
    assert_eq!(first.status, 0);
    assert_samples(
        &first.samples,
        &[0.0, 0.0, 0.01, 0.01, 0.02, 0.02],
    );
    let second = harness.run(&input, &[], &spec);
    assert_samples(&second.samples, &first.samples);
}

#[test]
fn audio_math_functions_and_noise_are_deterministic() {
    let math_source = r#"
        fn shape(x) = sin(x) * 0.5 + cos(x) * 0.5;
        audio {
            out = shape(sample);
        }
    "#;
    let math_wasm = compile_audio(math_source, "[]", "");
    let mut math_harness = Harness::new(&math_wasm);
    let input = [0.0f32, 1.0, -0.5, 0.25];
    let outcome = math_harness.run(&input, &[], &ContextSpec::new(48_000, 1, 4));
    assert_eq!(outcome.status, 0);
    let expected: Vec<f32> = input
        .iter()
        .map(|sample| sample.sin() * 0.5 + sample.cos() * 0.5)
        .collect();
    assert_samples(&outcome.samples, &expected);

    let noise_source = r#"
        audio {
            let n = noise1(index + channel * 4.0, 2.0);
            let h = hash2(index, channel);
            out = sample + n * 0.01 + h * 0.01;
        }
    "#;
    let noise_wasm = compile_audio(noise_source, "[]", "");
    let input = [0.0f32, 0.25, 0.5, -0.25];
    let spec = ContextSpec::new(48_000, 2, 2);
    let first = Harness::new(&noise_wasm).run(&input, &[], &spec);
    let second = Harness::new(&noise_wasm).run(&input, &[], &spec);
    assert_eq!(first.status, 0);
    assert_eq!(first.samples, second.samples);
    assert!(first.samples.iter().all(|sample| sample.is_finite()));
    assert!(first.samples.iter().any(|sample| (*sample - 0.0).abs() > 1e-4));
}

#[test]
fn audio_rejects_image_only_builtins_and_invalid_combinations() {
    let audio_metadata =
        parse_metadata(&metadata_json("audio", "[]", "")).unwrap();
    let image_metadata =
        parse_metadata(&metadata_json("image", "[]", "")).unwrap();
    let audio_error = |source: &str| {
        let error = compile_v3(source, &audio_metadata).unwrap_err();
        assert_eq!(error.code, "invalid_dsl");
        error.message
    };

    for source in [
        "audio { out = r; }",
        "audio { r = 1.0; }",
        "audio { out = x; }",
        "audio { out = sample_r(0.0, 0.0); }",
        "audio { out = input_r(\"source\", 0.0, 0.0, 0.0, 0.0); }",
        "audio { out = pass_r(\"p\", 0.0, 0.0, 0.0, 0.0); }",
        "audio { out = data_len(\"extra\"); }",
    ] {
        let message = audio_error(source);
        assert!(
            message.contains("image-only"),
            "source {source} produced {message}"
        );
    }

    let message = audio_error("audio { sample = 1.0; }");
    assert!(message.contains("read-only"), "{message}");

    let message = audio_error("output rgba8;\naudio { out = sample; }");
    assert!(message.contains("output"), "{message}");
    let message = audio_error("audio { out = sample; }\nshader { r = r; }");
    assert!(message.contains("shader") || message.contains("pass"), "{message}");
    let message = audio_error("audio { out = sample; }\npass p { r = r; }");
    assert!(message.contains("pass"), "{message}");

    let error = compile_v3("shader { r = r; }", &audio_metadata).unwrap_err();
    assert_eq!(error.code, "invalid_dsl");
    assert!(error.message.contains("audio") && error.message.contains("block"));

    let error = compile_v3("audio { out = sample; }", &image_metadata).unwrap_err();
    assert_eq!(error.code, "invalid_dsl");
    assert!(error.message.contains("audio"));

    let error = compile_v3(
        "shader { r = input_at(0.0, 0.0); }",
        &image_metadata,
    )
    .unwrap_err();
    assert_eq!(error.code, "invalid_dsl");
    assert!(error.message.contains("input_at"));
    assert!(error.message.contains("audio"));
}

#[test]
fn audio_context_validation_and_alloc_failure_statuses() {
    let source = "audio { out = sample * 0.5; }";
    let wasm = compile_audio(source, "[]", "");
    let mut harness = Harness::new(&wasm);
    let input = [0.5f32; 4];
    let good = harness.run(&input, &[], &ContextSpec::new(48_000, 2, 2));
    assert_eq!(good.status, 0);
    assert_samples(&good.samples, &[0.25; 4]);

    let mut failing = vec![
        {
            let mut spec = ContextSpec::new(48_000, 2, 2);
            spec.version = 2;
            spec
        },
        {
            let mut spec = ContextSpec::new(48_000, 2, 2);
            spec.flags = 1;
            spec
        },
        ContextSpec::new(7_999, 2, 2),
        ContextSpec::new(192_001, 2, 2),
        ContextSpec::new(48_000, 0, 2),
        ContextSpec::new(48_000,9, 2),
        ContextSpec::new(48_000, 2, 0),
        {
            let mut spec = ContextSpec::new(48_000, 2, 2);
            spec.reserved = 1;
            spec
        },
        {
            let mut spec = ContextSpec::new(48_000, 2, 2);
            spec.ctx_zero = true;
            spec
        },
        {
            let mut spec = ContextSpec::new(48_000, 2, 2);
            spec.in_len_override = Some(3);
            spec
        },
    ];
    failing.push({
        let mut spec = ContextSpec::new(48_000, 2, 2);
        spec.sample_rate = 8_000;
        spec.channels = 2;
        spec.frames = 2;
        spec.in_len_override = Some(0);
        spec
    });
    for spec in failing {
        let outcome = harness.run(&input, &[], &spec);
        assert_eq!(outcome.status, 1, "spec {spec:?}");
        assert_eq!(outcome.out_ptr, 0);
        assert_eq!(outcome.out_len, 0);
        assert_eq!(outcome.channels, 0);
        assert_eq!(outcome.frames, 0);
        assert_eq!(outcome.format, 0);
        assert_eq!(outcome.reserved_24, 0);
        assert_eq!(outcome.reserved_28, 0);
        assert!(outcome.samples.is_empty());
    }

    let mut alloc_failure = ContextSpec::new(48_000, 1, 600_000_000);
    alloc_failure.in_len_override = Some(2_400_000_000);
    let outcome = harness.run(&[0.5], &[], &alloc_failure);
    assert_eq!(outcome.status, 2);
    assert_eq!((outcome.out_ptr, outcome.out_len, outcome.channels, outcome.frames), (0, 0, 0, 0));
    assert_eq!(outcome.format, 0);
}

#[test]
fn audio_guest_allocations_are_freed_before_return() {
    let source = "audio { out = sample; }";
    let wasm = compile_audio(source, "[]", "");
    let mut harness = Harness::new(&wasm);
    let input = [0.25f32, -0.5];
    let spec = ContextSpec::new(48_000, 1, 2);
    let first = harness.run(&input, &[], &spec);
    assert_eq!(first.status, 0);
    assert_samples(&first.samples, &input);
    let reused = harness.alloc.call(&mut harness.store, 64).unwrap();
    assert_eq!(reused, first.ctx_ptr);
    harness.free(reused, 64);
    let second = harness.run(&input, &[], &spec);
    assert_eq!(second.ctx_ptr, first.ctx_ptr);
    assert_samples(&second.samples, &first.samples);
}
