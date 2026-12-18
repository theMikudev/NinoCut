use ninocut_plugin_builder::metadata::{parse_metadata, EffectMetadata, MAX_STATE_BYTES};
use ninocut_plugin_builder::v3::compile_v3;
use wasmtime::{Engine, Instance, Linker, Memory, Module, Store, TypedFunc};

#[derive(Debug, Default)]
struct StateRunOptions {
    state_len_override: Option<u32>,
    state_ptr_zero: bool,
}

struct ImageHarness {
    store: Store<()>,
    memory: Memory,
    alloc: TypedFunc<u32, u32>,
    dealloc: TypedFunc<(u32, u32), ()>,
    process: TypedFunc<u32, u32>,
}

struct ImageOutcome {
    status: u32,
    bytes: Vec<u8>,
}

impl ImageOutcome {
    fn pixel(&self) -> [f32; 4] {
        assert_eq!(self.status, 0);
        assert!(self.bytes.len() >= 16);
        [
            f32::from_le_bytes(self.bytes[0..4].try_into().unwrap()),
            f32::from_le_bytes(self.bytes[4..8].try_into().unwrap()),
            f32::from_le_bytes(self.bytes[8..12].try_into().unwrap()),
            f32::from_le_bytes(self.bytes[12..16].try_into().unwrap()),
        ]
    }
}

impl ImageHarness {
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
            .get_typed_func::<u32, u32>(&mut store, "process_v2")
            .expect("process_v2 export");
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
        let ptr = self.alloc.call(&mut self.store, len).unwrap();
        assert_ne!(ptr, 0, "alloc failed for {len} bytes");
        self.memory.write(&mut self.store, ptr as usize, bytes).unwrap();
        (ptr, len)
    }

    fn read(&self, ptr: u32, len: usize) -> Vec<u8> {
        let mut out = vec![0u8; len];
        self.memory.read(&self.store, ptr as usize, &mut out).unwrap();
        out
    }

    fn free(&mut self, ptr: u32, len: u32) {
        if ptr != 0 && len != 0 {
            self.dealloc.call(&mut self.store, (ptr, len)).unwrap();
        }
    }

    fn run(
        &mut self,
        width: u32,
        height: u32,
        source: &[u8],
        params: &[u8],
        state: &mut Vec<u8>,
        fresh: &mut bool,
        options: &StateRunOptions,
    ) -> ImageOutcome {
        let context_len = 128u32;
        let ctx_ptr = self.alloc.call(&mut self.store, context_len).unwrap();
        assert_ne!(ctx_ptr, 0);
        let (params_ptr, params_len) = self.alloc_write(params);
        let (source_ptr, source_len) = self.alloc_write(source);
        let state_ptr = if state.is_empty() {
            0
        } else {
            let (ptr, _) = self.alloc_write(state);
            ptr
        };
        let context_state_ptr = if options.state_ptr_zero { 0 } else { state_ptr };
        let context_state_len = options
            .state_len_override
            .unwrap_or_else(|| u32::try_from(state.len()).unwrap());
        let flags = if *fresh && !state.is_empty() { 1u32 } else { 0 };

        let mut ctx = vec![0u8; context_len as usize];
        ctx[0..4].copy_from_slice(&2u32.to_le_bytes());
        ctx[8..12].copy_from_slice(&width.to_le_bytes());
        ctx[12..16].copy_from_slice(&height.to_le_bytes());
        ctx[16..24].copy_from_slice(&0u64.to_le_bytes());
        ctx[24..32].copy_from_slice(&0.0f64.to_le_bytes());
        ctx[32..40].copy_from_slice(&1.0f64.to_le_bytes());
        ctx[40..44].copy_from_slice(&30u32.to_le_bytes());
        ctx[44..48].copy_from_slice(&1u32.to_le_bytes());
        ctx[48..52].copy_from_slice(&params_ptr.to_le_bytes());
        ctx[52..56].copy_from_slice(&params_len.to_le_bytes());
        ctx[56..60].copy_from_slice(&1u32.to_le_bytes());
        let inputs_ptr = ctx_ptr + 96;
        ctx[60..64].copy_from_slice(&inputs_ptr.to_le_bytes());
        ctx[64..68].copy_from_slice(&context_state_ptr.to_le_bytes());
        ctx[68..72].copy_from_slice(&context_state_len.to_le_bytes());
        ctx[72..76].copy_from_slice(&flags.to_le_bytes());
        ctx[96..100].copy_from_slice(&source_ptr.to_le_bytes());
        ctx[100..104].copy_from_slice(&source_len.to_le_bytes());
        ctx[104..108].copy_from_slice(&width.to_le_bytes());
        ctx[108..112].copy_from_slice(&height.to_le_bytes());
        ctx[112..116].copy_from_slice(&0u32.to_le_bytes());
        ctx[116..120].copy_from_slice(&0u32.to_le_bytes());
        ctx[120..124].copy_from_slice(&1u32.to_le_bytes());
        ctx[124..128].copy_from_slice(&0u32.to_le_bytes());
        self.memory
            .write(&mut self.store, ctx_ptr as usize, &ctx)
            .unwrap();

        let descriptor_ptr = self.process.call(&mut self.store, ctx_ptr).unwrap();
        *fresh = false;
        let raw = self.read(descriptor_ptr, 40);
        let status = u32::from_le_bytes(raw[0..4].try_into().unwrap());
        let out_ptr = u32::from_le_bytes(raw[4..8].try_into().unwrap());
        let out_len = u32::from_le_bytes(raw[8..12].try_into().unwrap());
        let bytes = if status == 0 && out_ptr != 0 && out_len != 0 {
            let bytes = self.read(out_ptr, out_len as usize);
            if !state.is_empty()
                && state_ptr != 0
                && context_state_ptr != 0
                && options.state_len_override.is_none()
                && context_state_len as usize >= state.len()
            {
                let state_bytes = self.read(state_ptr, state.len());
                *state = state_bytes;
            }
            bytes
        } else {
            Vec::new()
        };
        if status == 0 && out_ptr != 0 && out_len != 0 {
            self.free(out_ptr, out_len);
        }
        if state_ptr != 0 {
            self.free(state_ptr, state.len() as u32);
        }
        self.free(source_ptr, source_len);
        self.free(params_ptr, params_len);
        self.free(ctx_ptr, context_len);
        ImageOutcome { status, bytes }
    }
}

struct AudioHarness {
    store: Store<()>,
    memory: Memory,
    alloc: TypedFunc<u32, u32>,
    dealloc: TypedFunc<(u32, u32), ()>,
    process: TypedFunc<u32, u32>,
}

struct AudioOutcome {
    status: u32,
    samples: Vec<f32>,
}

impl AudioHarness {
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
        let ptr = self.alloc.call(&mut self.store, len).unwrap();
        assert_ne!(ptr, 0, "alloc failed for {len} bytes");
        self.memory.write(&mut self.store, ptr as usize, bytes).unwrap();
        (ptr, len)
    }

    fn read(&self, ptr: u32, len: usize) -> Vec<u8> {
        let mut out = vec![0u8; len];
        self.memory.read(&self.store, ptr as usize, &mut out).unwrap();
        out
    }

    fn free(&mut self, ptr: u32, len: u32) {
        if ptr != 0 && len != 0 {
            self.dealloc.call(&mut self.store, (ptr, len)).unwrap();
        }
    }

    fn run(
        &mut self,
        input: &[f32],
        channels: u32,
        params: &[u8],
        state: &mut Vec<u8>,
        fresh: &mut bool,
        options: &StateRunOptions,
    ) -> AudioOutcome {
        let mut input_bytes = Vec::with_capacity(input.len() * 4);
        for sample in input {
            input_bytes.extend_from_slice(&sample.to_le_bytes());
        }
        let frames = u32::try_from(input.len() / channels as usize).unwrap();
        let ctx_ptr = self.alloc.call(&mut self.store, 96).unwrap();
        assert_ne!(ctx_ptr, 0);
        let (params_ptr, params_len) = self.alloc_write(params);
        let (input_ptr, input_len) = self.alloc_write(&input_bytes);
        let state_ptr = if state.is_empty() {
            0
        } else {
            let (ptr, _) = self.alloc_write(state);
            ptr
        };
        let context_state_ptr = if options.state_ptr_zero { 0 } else { state_ptr };
        let context_state_len = options
            .state_len_override
            .unwrap_or_else(|| u32::try_from(state.len()).unwrap());
        let flags = if *fresh && !state.is_empty() { 1u32 } else { 0 };

        let mut ctx = vec![0u8; 96];
        ctx[0..4].copy_from_slice(&1u32.to_le_bytes());
        ctx[8..12].copy_from_slice(&48_000u32.to_le_bytes());
        ctx[12..16].copy_from_slice(&channels.to_le_bytes());
        ctx[16..20].copy_from_slice(&frames.to_le_bytes());
        ctx[20..24].copy_from_slice(&params_ptr.to_le_bytes());
        ctx[24..28].copy_from_slice(&params_len.to_le_bytes());
        ctx[28..32].copy_from_slice(&input_ptr.to_le_bytes());
        ctx[32..36].copy_from_slice(&input_len.to_le_bytes());
        ctx[64..68].copy_from_slice(&context_state_ptr.to_le_bytes());
        ctx[68..72].copy_from_slice(&context_state_len.to_le_bytes());
        ctx[72..76].copy_from_slice(&flags.to_le_bytes());
        self.memory
            .write(&mut self.store, ctx_ptr as usize, &ctx)
            .unwrap();

        let descriptor_ptr = self.process.call(&mut self.store, ctx_ptr).unwrap();
        *fresh = false;
        let raw = self.read(descriptor_ptr, 32);
        let status = u32::from_le_bytes(raw[0..4].try_into().unwrap());
        let out_ptr = u32::from_le_bytes(raw[4..8].try_into().unwrap());
        let out_len = u32::from_le_bytes(raw[8..12].try_into().unwrap());
        let mut samples = Vec::new();
        if status == 0 && out_ptr != 0 && out_len != 0 {
            let bytes = self.read(out_ptr, out_len as usize);
            for chunk in bytes.chunks_exact(4) {
                samples.push(f32::from_le_bytes(chunk.try_into().unwrap()));
            }
            if !state.is_empty()
                && state_ptr != 0
                && context_state_ptr != 0
                && options.state_len_override.is_none()
                && context_state_len as usize >= state.len()
            {
                let state_bytes = self.read(state_ptr, state.len());
                *state = state_bytes;
            }
        }
        if status == 0 && out_ptr != 0 && out_len != 0 {
            self.free(out_ptr, out_len);
        }
        if state_ptr != 0 {
            self.free(state_ptr, state.len() as u32);
        }
        self.free(input_ptr, input_len);
        self.free(params_ptr, params_len);
        self.free(ctx_ptr, 96);
        AudioOutcome { status, samples }
    }
}

fn image_metadata(state_bytes: Option<u32>) -> String {
    let state = match state_bytes {
        Some(value) => format!(",\"state_bytes\":{value}"),
        None => String::new(),
    };
    format!(
        r#"{{"schema":"ninocut.plugin/v3","id":"com.example.state","name":"State","type":"effect","effect":{{"name":"State","media":"image","params":[]{state},"output":{{"formats":["rgba8","rgba32f"]}}}}}}"#
    )
}

fn audio_metadata(state_bytes: Option<u32>) -> String {
    let state = match state_bytes {
        Some(value) => format!(",\"state_bytes\":{value}"),
        None => String::new(),
    };
    format!(
        r#"{{"schema":"ninocut.plugin/v3","id":"com.example.audiostate","name":"Audio State","type":"effect","effect":{{"name":"Audio State","media":"audio","params":[]{state}}}}}"#
    )
}

fn image_manifest(state_bytes: Option<u32>) -> EffectMetadata {
    parse_metadata(&image_metadata(state_bytes)).expect("valid image metadata")
}

fn audio_manifest(state_bytes: Option<u32>) -> EffectMetadata {
    parse_metadata(&audio_metadata(state_bytes)).expect("valid audio metadata")
}

fn compile_image(source: &str, state_bytes: Option<u32>) -> Vec<u8> {
    let metadata = image_manifest(state_bytes);
    compile_v3(source, &metadata).expect("compile image state").wasm
}

fn compile_audio(source: &str, state_bytes: Option<u32>) -> Vec<u8> {
    let metadata = audio_manifest(state_bytes);
    compile_v3(source, &metadata).expect("compile audio state").wasm
}

fn approx(actual: f32, expected: f32, label: &str) {
    assert!(
        (actual - expected).abs() <= 1e-6,
        "{label}: expected {expected}, got {actual}"
    );
}

#[test]
fn metadata_validates_state_bytes_and_v2_rejects_it() {
    let metadata = image_manifest(None);
    assert_eq!(metadata.state_bytes, 0);
    let metadata = image_manifest(Some(MAX_STATE_BYTES));
    assert_eq!(metadata.state_bytes, MAX_STATE_BYTES);
    let metadata = audio_manifest(Some(16));
    assert_eq!(metadata.media.as_str(), "audio");
    assert_eq!(metadata.state_bytes, 16);

    let error = parse_metadata(&image_metadata(Some(MAX_STATE_BYTES + 1))).unwrap_err();
    assert_eq!(error.code, "invalid_metadata");
    assert!(error.message.contains("state_bytes"));
    let error = parse_metadata(&image_metadata(None).replace(
        "\"params\":[]",
        "\"params\":[],\"state_bytes\":-1",
    ))
    .unwrap_err();
    assert_eq!(error.code, "invalid_metadata");

    let v2 = r#"{"schema":"ninocut.plugin/v2","id":"com.example.v2","name":"V2","type":"effect","effect":{"name":"V2"}}"#;
    let metadata = parse_metadata(v2).expect("legacy metadata unchanged");
    assert_eq!(metadata.state_bytes, 0);
    let v2_state = r#"{"schema":"ninocut.plugin/v2","id":"com.example.v2","name":"V2","type":"effect","effect":{"name":"V2","state_bytes":4}}"#;
    let error = parse_metadata(v2_state).unwrap_err();
    assert_eq!(error.code, "invalid_metadata");
    assert!(error.message.contains("state_bytes"));
    let source = "state counter[1];\nshader { r = counter[0]; }";
    let error = compile_v3(source, &metadata).unwrap_err();
    assert_eq!(error.code, "invalid_dsl");
    assert!(error.message.contains("ninocut.plugin/v3"));
}

#[test]
fn image_state_counter_persists_across_calls_and_resets() {
    let source = r#"
        state counter[1];
        output rgba32f;
        shader {
            let value = counter[0];
            counter[0] = value + 1.0;
            r = value;
            g = value;
            b = value;
            a = 1.0;
        }
    "#;
    let wasm = compile_image(source, Some(4));
    let mut harness = ImageHarness::new(&wasm);
    let input = [0u8, 0, 0, 255];
    let mut state = vec![0u8; 4];
    let mut fresh = true;

    let first = harness.run(
        1,
        1,
        &input,
        &[],
        &mut state,
        &mut fresh,
        &StateRunOptions::default(),
    );
    assert_eq!(first.status, 0);
    assert_eq!(first.pixel(), [0.0, 0.0, 0.0, 1.0]);
    assert!(!fresh);
    approx(f32::from_le_bytes(state[0..4].try_into().unwrap()), 1.0, "state 1");

    let second = harness.run(
        1,
        1,
        &input,
        &[],
        &mut state,
        &mut fresh,
        &StateRunOptions::default(),
    );
    assert_eq!(second.pixel(), [1.0, 1.0, 1.0, 1.0]);
    approx(f32::from_le_bytes(state[0..4].try_into().unwrap()), 2.0, "state 2");

    state.fill(0);
    fresh = true;
    let after_reset = harness.run(
        1,
        1,
        &input,
        &[],
        &mut state,
        &mut fresh,
        &StateRunOptions::default(),
    );
    assert_eq!(after_reset.pixel(), [0.0, 0.0, 0.0, 1.0]);
    approx(f32::from_le_bytes(state[0..4].try_into().unwrap()), 1.0, "state reset");

    // The guest must not clear state even when the host marks it fresh.
    state = 5.0f32.to_le_bytes().to_vec();
    fresh = true;
    let nonzero_fresh = harness.run(
        1,
        1,
        &input,
        &[],
        &mut state,
        &mut fresh,
        &StateRunOptions::default(),
    );
    assert_eq!(nonzero_fresh.pixel(), [5.0, 5.0, 5.0, 1.0]);
    approx(f32::from_le_bytes(state[0..4].try_into().unwrap()), 6.0, "state nonzero fresh");
}

#[test]
fn state_and_buffer_coexist_with_different_lifetimes() {
    let source = r#"
        state acc[1];
        buffer temp[1];
        output rgba32f;
        shader {
            let state_value = acc[0];
            let buffer_value = temp[0];
            acc[0] = state_value + 1.0;
            temp[0] = buffer_value + 1.0;
            r = state_value;
            g = buffer_value;
            b = 0.0;
            a = 1.0;
        }
    "#;
    let wasm = compile_image(source, Some(4));
    let mut harness = ImageHarness::new(&wasm);
    let input = [0u8, 0, 0, 255];
    let mut state = vec![0u8; 4];
    let mut fresh = true;
    let first = harness.run(
        1,
        1,
        &input,
        &[],
        &mut state,
        &mut fresh,
        &StateRunOptions::default(),
    );
    assert_eq!(first.pixel(), [0.0, 0.0, 0.0, 1.0]);
    let second = harness.run(
        1,
        1,
        &input,
        &[],
        &mut state,
        &mut fresh,
        &StateRunOptions::default(),
    );
    assert_eq!(second.pixel(), [1.0, 0.0, 0.0, 1.0]);
    let third = harness.run(
        1,
        1,
        &input,
        &[],
        &mut state,
        &mut fresh,
        &StateRunOptions::default(),
    );
    assert_eq!(third.pixel(), [2.0, 0.0, 0.0, 1.0]);
    approx(f32::from_le_bytes(state[0..4].try_into().unwrap()), 3.0, "state 3");
}

#[test]
fn state_out_of_range_rules_match_buffers() {
    let source = r#"
        state arr[2];
        output rgba32f;
        shader {
            let bad_hi = arr[2.0];
            let bad_lo = arr[-1.0];
            let nan = 0.0 / 0.0;
            let bad_nan = arr[nan];
            arr[2.0] = 9.0;
            arr[2.0] += 3.0;
            arr[-1.0] = 9.0;
            let valid = arr[0.0];
            arr[0.0] = valid + 1.0;
            arr[1.0] = 5.0;
            r = bad_hi + bad_lo + bad_nan;
            g = arr[1.0];
            b = valid;
            a = 1.0;
        }
    "#;
    let wasm = compile_image(source, Some(8));
    let mut harness = ImageHarness::new(&wasm);
    let input = [0u8, 0, 0, 255];
    let mut state = vec![0u8; 8];
    let mut fresh = true;
    let first = harness.run(
        1,
        1,
        &input,
        &[],
        &mut state,
        &mut fresh,
        &StateRunOptions::default(),
    );
    assert_eq!(first.pixel(), [0.0, 5.0, 0.0, 1.0]);
    approx(f32::from_le_bytes(state[0..4].try_into().unwrap()), 1.0, "arr0");
    approx(f32::from_le_bytes(state[4..8].try_into().unwrap()), 5.0, "arr1");

    let second = harness.run(
        1,
        1,
        &input,
        &[],
        &mut state,
        &mut fresh,
        &StateRunOptions::default(),
    );
    assert_eq!(second.pixel(), [0.0, 5.0, 1.0, 1.0]);
    approx(f32::from_le_bytes(state[0..4].try_into().unwrap()), 2.0, "arr0 second");
    approx(f32::from_le_bytes(state[4..8].try_into().unwrap()), 5.0, "arr1 second");
}

#[test]
fn image_context_validation_rejects_bad_state_fields() {
    let source = r#"
        state counter[1];
        output rgba8;
        shader {
            counter[0] = counter[0] + 1.0;
            r = counter[0];
        }
    "#;
    let wasm = compile_image(source, Some(4));
    let mut harness = ImageHarness::new(&wasm);
    let input = [0u8, 0, 0, 255];
    let mut state = vec![0u8; 4];
    let mut fresh = true;
    let short = harness.run(
        1,
        1,
        &input,
        &[],
        &mut state,
        &mut fresh,
        &StateRunOptions {
            state_len_override: Some(3),
            state_ptr_zero: false,
        },
    );
    assert_eq!(short.status, 1);
    let missing = harness.run(
        1,
        1,
        &input,
        &[],
        &mut state,
        &mut fresh,
        &StateRunOptions {
            state_len_override: None,
            state_ptr_zero: true,
        },
    );
    assert_eq!(missing.status, 1);
    let ok = harness.run(
        1,
        1,
        &input,
        &[],
        &mut state,
        &mut fresh,
        &StateRunOptions::default(),
    );
    assert_eq!(ok.status, 0);
}

#[test]
fn audio_state_persists_across_calls_and_resets() {
    let source = r#"
        state accum[1];
        audio {
            let value = accum[0];
            accum[0] = value + 1.0;
            out = sample + value;
        }
    "#;
    let wasm = compile_audio(source, Some(4));
    let mut harness = AudioHarness::new(&wasm);
    let input = [0.0f32, 0.0];
    let mut state = vec![0u8; 4];
    let mut fresh = true;
    let first = harness.run(
        &input,
        1,
        &[],
        &mut state,
        &mut fresh,
        &StateRunOptions::default(),
    );
    assert_eq!(first.status, 0);
    assert_eq!(first.samples, vec![0.0, 1.0]);
    approx(f32::from_le_bytes(state[0..4].try_into().unwrap()), 2.0, "audio state");

    let second = harness.run(
        &input,
        1,
        &[],
        &mut state,
        &mut fresh,
        &StateRunOptions::default(),
    );
    assert_eq!(second.samples, vec![2.0, 3.0]);
    approx(f32::from_le_bytes(state[0..4].try_into().unwrap()), 4.0, "audio state 2");

    state.fill(0);
    fresh = true;
    let after_reset = harness.run(
        &input,
        1,
        &[],
        &mut state,
        &mut fresh,
        &StateRunOptions::default(),
    );
    assert_eq!(after_reset.samples, vec![0.0, 1.0]);

    let short = harness.run(
        &input,
        1,
        &[],
        &mut state,
        &mut fresh,
        &StateRunOptions {
            state_len_override: Some(0),
            state_ptr_zero: false,
        },
    );
    assert_eq!(short.status, 1);
    let missing = harness.run(
        &input,
        1,
        &[],
        &mut state,
        &mut fresh,
        &StateRunOptions {
            state_len_override: None,
            state_ptr_zero: true,
        },
    );
    assert_eq!(missing.status, 1);
}

#[test]
fn state_manifest_mismatches_and_declaration_limits_are_rejected() {
    let counter = "state counter[1];\nshader { r = counter[0]; }";
    let metadata = image_manifest(None);
    let error = compile_v3(counter, &metadata).unwrap_err();
    assert_eq!(error.code, "invalid_dsl");
    assert!(error.message.contains("state_bytes"));
    let error = compile_v3("shader { r = r; }", &image_manifest(Some(4))).unwrap_err();
    assert_eq!(error.code, "invalid_dsl");
    assert!(error.message.contains("state_bytes"));
    let error = compile_v3(counter, &image_manifest(Some(8))).unwrap_err();
    assert_eq!(error.code, "invalid_dsl");
    assert!(error.message.contains("state_bytes") && error.message.contains("4"));
    let audio_counter = "state counter[1];\naudio { out = counter[0]; }";
    let audio_error = compile_v3(audio_counter, &audio_manifest(None)).unwrap_err();
    assert_eq!(audio_error.code, "invalid_dsl");
    assert!(audio_error.message.contains("state_bytes"));
    let audio_extra = compile_v3("audio { out = sample; }", &audio_manifest(Some(4)))
        .unwrap_err();
    assert_eq!(audio_extra.code, "invalid_dsl");
    assert!(audio_extra.message.contains("state_bytes"));

    let error = compile_v3(
        "state a[1];\nstate a[2];\nshader { r = a[0]; }",
        &image_manifest(Some(12)),
    )
    .unwrap_err();
    assert!(error.message.contains("duplicate state"));
    let error = compile_v3(
        "state a[1];\nbuffer a[1];\nshader { r = a[0]; }",
        &image_manifest(Some(4)),
    )
    .unwrap_err();
    assert!(error.message.contains("conflicts"));
    let error = compile_v3("state a[0];\nshader { r = a[0]; }", &image_manifest(None))
        .unwrap_err();
    assert!(error.message.contains("1..=4096"));
    let error = compile_v3("state a[4097];\nshader { r = a[0]; }", &image_manifest(None))
        .unwrap_err();
    assert!(error.message.contains("1..=4096"));

    let mut many = String::new();
    for index in 0..33 {
        many.push_str(&format!("state s{index}[1];\n"));
    }
    many.push_str("shader { r = s0[0]; }");
    let error = compile_v3(&many, &image_manifest(Some(132))).unwrap_err();
    assert!(error.message.contains("at most 32"));

    let mut huge = String::new();
    for index in 0..17 {
        huge.push_str(&format!("state s{index}[4096];\n"));
    }
    huge.push_str("shader { r = s0[0]; }");
    let error = compile_v3(&huge, &image_manifest(Some(17 * 4096 * 4))).unwrap_err();
    assert!(error.message.contains("65536"));

    let error = compile_v3(
        "state a[1];\noutput { width = a[0]; }\nshader { r = r; }",
        &image_manifest(Some(4)),
    )
    .unwrap_err();
    assert!(error.message.contains("state reads"));
}
