use ninocut_plugin_builder::compiler::compile_shader;
use ninocut_plugin_builder::metadata::EffectParam;
use wasmtime::{Engine, Instance, Linker, Memory, Module, Store, TypedFunc};

struct Harness {
    store: Store<()>,
    memory: Memory,
    alloc: TypedFunc<u32, u32>,
    dealloc: TypedFunc<(u32, u32), ()>,
    process: TypedFunc<(u32, u32, u32, u32, u32, u32), u32>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct Rendered {
    width: u32,
    height: u32,
    rgba: Vec<u8>,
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
            .get_typed_func::<(u32, u32, u32, u32, u32, u32), u32>(&mut store, "process")
            .expect("process export");
        Self {
            store,
            memory,
            alloc,
            dealloc,
            process,
        }
    }

    fn memory_bytes(&self) -> usize {
        self.memory.data_size(&self.store)
    }

    fn run(&mut self, width: u32, height: u32, rgba: &[u8], params: &[u8]) -> Rendered {
        assert_eq!(rgba.len(), width as usize * height as usize * 4);
        let input_len = u32::try_from(rgba.len()).unwrap();
        let input_ptr = self.alloc.call(&mut self.store, input_len).unwrap();
        assert!(input_ptr >= 40, "heap must start after descriptor and header");
        self.memory
            .write(&mut self.store, input_ptr as usize, rgba)
            .unwrap();

        let (params_ptr, params_len) = if params.is_empty() {
            (0u32, 0u32)
        } else {
            let len = u32::try_from(params.len()).unwrap();
            let ptr = self.alloc.call(&mut self.store, len).unwrap();
            self.memory
                .write(&mut self.store, ptr as usize, params)
                .unwrap();
            (ptr, len)
        };

        let descriptor_ptr = self
            .process
            .call(
                &mut self.store,
                (input_ptr, input_len, width, height, params_ptr, params_len),
            )
            .expect("process does not trap");
        let mut raw = [0u8; 20];
        self.memory
            .read(&self.store, descriptor_ptr as usize, &mut raw)
            .unwrap();
        let status = u32::from_le_bytes([raw[0], raw[1], raw[2], raw[3]]);
        let out_ptr = u32::from_le_bytes([raw[4], raw[5], raw[6], raw[7]]);
        let out_len = u32::from_le_bytes([raw[8], raw[9], raw[10], raw[11]]);
        let out_width = u32::from_le_bytes([raw[12], raw[13], raw[14], raw[15]]);
        let out_height = u32::from_le_bytes([raw[16], raw[17], raw[18], raw[19]]);
        assert_eq!(status, 0, "process status must be success");
        assert_eq!(out_width, width);
        assert_eq!(out_height, height);
        assert_eq!(out_len, input_len);
        assert!(out_ptr >= 40);

        let mut output = vec![0u8; out_len as usize];
        self.memory
            .read(&self.store, out_ptr as usize, &mut output)
            .unwrap();

        // ADR 0017 host order: free output, params, input (reverse allocation order).
        self.dealloc.call(&mut self.store, (out_ptr, out_len)).unwrap();
        if params_len > 0 {
            self.dealloc
                .call(&mut self.store, (params_ptr, params_len))
                .unwrap();
        }
        self.dealloc
            .call(&mut self.store, (input_ptr, input_len))
            .unwrap();

        Rendered {
            width: out_width,
            height: out_height,
            rgba: output,
        }
    }
}

fn compile(source: &str, params: &[EffectParam]) -> Vec<u8> {
    compile_shader(source, params).unwrap().wasm
}

fn f32_blob(values: &[f32]) -> Vec<u8> {
    let mut bytes = Vec::with_capacity(values.len() * 4);
    for value in values {
        bytes.extend_from_slice(&value.to_le_bytes());
    }
    bytes
}

fn byte_from_channel(value: f32) -> u8 {
    let clamped = value.clamp(0.0, 1.0);
    ((clamped * 255.0 + 0.5) as i32).clamp(0, 255) as u8
}

fn param(name: &str, default: f32) -> EffectParam {
    EffectParam {
        name: name.to_string(),
        default,
        min: None,
        max: None,
        description: String::new(),
        kind: ninocut_plugin_builder::metadata::ParamKind::Float,
        default_value: ninocut_plugin_builder::metadata::ParamValue::Float(default),
        label: String::new(),
        group: String::new(),
        unit: String::new(),
        ui: String::new(),
        animatable: true,
        options: Vec::new(),
    }
}

#[test]
fn brightness_contrast_params_defaults_and_packed_overrides() {
    let params = vec![param("brightness", 0.0), param("contrast", 1.0)];
    let source = r#"
        shader {
            let brightness = param("brightness");
            let contrast = param("contrast");
            r = clamp((r - 0.5) * contrast + 0.5 + brightness, 0.0, 1.0);
            g = clamp((g - 0.5) * contrast + 0.5 + brightness, 0.0, 1.0);
            b = clamp((b - 0.5) * contrast + 0.5 + brightness, 0.0, 1.0);
        }
    "#;
    let wasm = compile(source, &params);
    let mut harness = Harness::new(&wasm);
    let input = [100u8, 150, 200, 255, 10, 20, 30, 40];

    let defaults = harness.run(2, 1, &input, &[]);
    assert_eq!(defaults.rgba, input, "default brightness/contrast is identity");

    let brightness = 0.25f32;
    let contrast = 1.5f32;
    let overridden = harness.run(2, 1, &input, &f32_blob(&[brightness, contrast]));
    let mut expected = Vec::new();
    for pixel in input.chunks_exact(4) {
        for &channel in &pixel[..3] {
            let value = f32::from(channel) / 255.0;
            let adjusted =
                ((value - 0.5) * contrast + 0.5 + brightness).clamp(0.0, 1.0);
            expected.push(byte_from_channel(adjusted));
        }
        expected.push(pixel[3]);
    }
    assert_eq!(overridden.rgba, expected);

    // A shorter blob falls back to the declared default for missing params.
    let partial = f32_blob(&[0.2f32]);
    let partial_out = harness.run(2, 1, &input, &partial);
    let mut partial_expected = Vec::new();
    for pixel in input.chunks_exact(4) {
        for &channel in &pixel[..3] {
            let value = f32::from(channel) / 255.0;
            let adjusted = ((value - 0.5) * 1.0 + 0.5 + 0.2f32).clamp(0.0, 1.0);
            partial_expected.push(byte_from_channel(adjusted));
        }
        partial_expected.push(pixel[3]);
    }
    assert_eq!(partial_out.rgba, partial_expected);

    let too_short = harness.run(2, 1, &input, &[0x01, 0x02]);
    assert_eq!(too_short.rgba, input);

    let saturation = harness.run(1, 1, &[250, 5, 128, 255], &f32_blob(&[1.0, 1.0]));
    assert_eq!(saturation.rgba, vec![255, 255, 255, 255]);
}

#[test]
fn threshold_ternary_and_logic() {
    let source = r#"
        shader {
            let lum = r * 0.299 + g * 0.587 + b * 0.114;
            r = lum > 0.5 ? 1.0 : 0.0;
            g = (g >= 0.2 && !(b < 0.1)) || a == 0.0 ? 1.0 : 0.0;
            b = lum <= 0.5 ? 0.25 : 0.75;
        }
    "#;
    let wasm = compile(source, &[]);
    let mut harness = Harness::new(&wasm);
    let input = [
        255u8, 0, 0, 255, 0, 255, 0, 255, 10, 10, 10, 0, 200, 100, 50, 255,
    ];
    let output = harness.run(2, 2, &input, &[]);
    let mut expected = Vec::new();
    for pixel in input.chunks_exact(4) {
        let r = f32::from(pixel[0]) / 255.0;
        let g = f32::from(pixel[1]) / 255.0;
        let b = f32::from(pixel[2]) / 255.0;
        let a = f32::from(pixel[3]) / 255.0;
        let lum = r * 0.299f32 + g * 0.587f32 + b * 0.114f32;
        let out_r = if lum > 0.5 { 1.0 } else { 0.0 };
        let condition = (g >= 0.2 && !(b < 0.1)) || a == 0.0;
        let out_g = if condition { 1.0 } else { 0.0 };
        let out_b = if lum <= 0.5 { 0.25 } else { 0.75 };
        expected.push(byte_from_channel(out_r));
        expected.push(byte_from_channel(out_g));
        expected.push(byte_from_channel(out_b));
        expected.push(byte_from_channel(a));
    }
    assert_eq!(output.rgba, expected);
    assert_eq!(&output.rgba[0..4], &[0, 0, 64, 255]);
    assert_eq!(&output.rgba[4..8], &[255, 0, 191, 255]);
    assert_eq!(&output.rgba[8..12], &[0, 255, 64, 0]);
}

#[test]
fn nan_inf_clamp_and_rounding_are_safe() {
    let source = r#"
        shader {
            let zero = 0.0;
            r = zero / zero;
            g = 1.0 / zero;
            b = 0.0 - 1.0 / zero;
            a = sqrt(0.0 - 1.0);
        }
    "#;
    let wasm = compile(source, &[]);
    let mut harness = Harness::new(&wasm);
    let output = harness.run(1, 1, &[12, 34, 56, 78], &[]);
    assert_eq!(output.rgba, vec![0, 255, 0, 0]);

    let rounding = r#"
        shader {
            let rnd = round(-0.5);
            r = 0.5;
            g = 0.999;
            b = 2.0 % 1.5;
            a = rnd;
        }
    "#;
    let wasm = compile(rounding, &[]);
    let mut harness = Harness::new(&wasm);
    let output = harness.run(1, 1, &[0, 0, 0, 255], &[]);
    assert_eq!(output.rgba, vec![128, 255, 128, 0]);

    let rem_zero = compile("shader { r = 1.0 % 0.0; g = -0.25; b = clamp(2.0, 0.0, 1.0); a = floor(1.9); }", &[]);
    let mut harness = Harness::new(&rem_zero);
    let output = harness.run(1, 1, &[0, 0, 0, 0], &[]);
    assert_eq!(output.rgba, vec![0, 0, 255, 255]);
}

#[test]
fn neighbor_sampling_averages_clamps_and_reads_original_input() {
    let source = r#"
        shader {
            let sum = sample_r(0.0, 0.0) + sample_r(1.0, 0.0) + sample_r(-1.0, 0.0) + sample_r(0.0, 1.0) + sample_r(0.0, -1.0);
            g = sum / 5.0;
            r = 0.0;
            b = sample_r(0.6, -0.6);
            a = sample_a(100.0, -100.0);
        }
    "#;
    let wasm = compile(source, &[]);
    let mut harness = Harness::new(&wasm);
    let width = 3u32;
    let height = 3u32;
    let mut input = Vec::new();
    for index in 0..9u32 {
        input.extend_from_slice(&[
            (10 + index * 10) as u8,
            (20 + index * 3) as u8,
            (30 + index * 2) as u8,
            (100 + index * 5) as u8,
        ]);
    }
    let output = harness.run(width, height, &input, &[]);
    let mut expected = Vec::new();
    let red_at = |x: i32, y: i32| -> u8 {
        let cx = x.clamp(0, width as i32 - 1) as usize;
        let cy = y.clamp(0, height as i32 - 1) as usize;
        input[(cy * width as usize + cx) * 4]
    };
    let alpha_at = |x: i32, y: i32| -> u8 {
        let cx = x.clamp(0, width as i32 - 1) as usize;
        let cy = y.clamp(0, height as i32 - 1) as usize;
        input[(cy * width as usize + cx) * 4 + 3]
    };
    for y in 0..height as i32 {
        for x in 0..width as i32 {
            let neighbors = [
                (x, y),
                (x + 1, y),
                (x - 1, y),
                (x, y + 1),
                (x, y - 1),
            ];
            let mut sum = 0.0f32;
            for (nx, ny) in neighbors {
                sum += f32::from(red_at(nx, ny)) / 255.0;
            }
            let g = byte_from_channel(sum / 5.0);
            let b = red_at(x + 1, y - 1);
            let a = alpha_at(width as i32 - 1, 0);
            expected.extend_from_slice(&[0, g, b, a]);
        }
    }
    assert_eq!(output.rgba, expected);
}

#[test]
fn dimensions_are_preserved_and_allocator_reused_across_frames() {
    let source = r#"
        shader {
            let value = sample_r(1.0, 0.0) * 0.5 + r * 0.5;
            r = value;
            g = value;
            b = value;
        }
    "#;
    let wasm = compile(source, &[]);
    let mut harness = Harness::new(&wasm);
    let input_3x2: Vec<u8> = (0..24).map(|value| (value * 9) as u8).collect();
    let first = harness.run(3, 2, &input_3x2, &[]);
    assert_eq!((first.width, first.height), (3, 2));
    let bytes_after_first_frame = harness.memory_bytes();
    for _ in 0..60 {
        let rendered = harness.run(3, 2, &input_3x2, &[]);
        assert_eq!(rendered, first);
    }
    assert_eq!(
        harness.memory_bytes(),
        bytes_after_first_frame,
        "allocator must reuse the same buffers without unbounded growth"
    );

    let input_1x1 = [10u8, 20, 30, 40];
    let small = harness.run(1, 1, &input_1x1, &[]);
    assert_eq!((small.width, small.height), (1, 1));
    assert_eq!(small.rgba[3], 40);

    let input_4x1 = [1u8, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15, 16];
    let wide = harness.run(4, 1, &input_4x1, &[]);
    assert_eq!((wide.width, wide.height), (4, 1));
    assert_eq!(wide.rgba.len(), 16);
}

#[test]
fn allocator_exports_support_out_of_order_frees_and_reuse() {
    let wasm = compile("shader { r = r; }", &[]);
    let mut harness = Harness::new(&wasm);
    let first = harness.alloc.call(&mut harness.store, 16).unwrap();
    let second = harness.alloc.call(&mut harness.store, 32).unwrap();
    assert!(second > first);
    // Free first allocation before the second (out of order); both must be reclaimed.
    harness.dealloc.call(&mut harness.store, (first, 16)).unwrap();
    harness.dealloc.call(&mut harness.store, (second, 32)).unwrap();
    let reused = harness.alloc.call(&mut harness.store, 16).unwrap();
    assert_eq!(reused, first);
    harness.dealloc.call(&mut harness.store, (reused, 16)).unwrap();
}
