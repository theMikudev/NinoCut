use ninocut_plugin_builder::metadata::{parse_metadata, EffectMetadata, ParamKind};
use ninocut_plugin_builder::v3::compile_v3;
use wasmtime::{Engine, Instance, Linker, Memory, Module, Store, TypedFunc};

#[derive(Debug, Clone)]
struct RunOptions {
    context_version: u32,
    context_flags: u32,
    source_format: u32,
    source_flags: u32,
    source_len_override: Option<u32>,
    allow_short_source: bool,
}

impl Default for RunOptions {
    fn default() -> Self {
        Self {
            context_version: 2,
            context_flags: 0,
            source_format: 0,
            source_flags: 1,
            source_len_override: None,
            allow_short_source: false,
        }
    }
}

struct Harness {
    store: Store<()>,
    memory: Memory,
    alloc: TypedFunc<u32, u32>,
    dealloc: TypedFunc<(u32, u32), ()>,
    process: TypedFunc<u32, u32>,
}

#[derive(Debug, Clone)]
struct ContextInput {
    frame_index: u64,
    time: f64,
    duration: f64,
    fps_num: u32,
    fps_den: u32,
}

impl Default for ContextInput {
    fn default() -> Self {
        Self {
            frame_index: 0,
            time: 0.0,
            duration: 1.0,
            fps_num: 30,
            fps_den: 1,
        }
    }
}

#[derive(Debug, Clone)]
struct ExtraInput {
    data: Vec<u8>,
    width: u32,
    height: u32,
    format: u32,
    role: u32,
    available: bool,
}

impl ExtraInput {
    fn image(name_data: &[u8], width: u32, height: u32, role: u32) -> Self {
        Self {
            data: name_data.to_vec(),
            width,
            height,
            format: 0,
            role,
            available: true,
        }
    }

    fn missing_image(width: u32, height: u32, role: u32) -> Self {
        Self {
            data: Vec::new(),
            width,
            height,
            format: 0,
            role,
            available: false,
        }
    }

    fn data(bytes: &[u8]) -> Self {
        Self {
            data: bytes.to_vec(),
            width: 0,
            height: 0,
            format: 0xFFFF_FFFF,
            role: 7,
            available: true,
        }
    }
}

#[derive(Debug, Clone)]
struct Outcome {
    status: u32,
    out_ptr: u32,
    out_len: u32,
    width: u32,
    height: u32,
    format: u32,
    bounds_x: i32,
    bounds_y: i32,
    color_space: u32,
    reserved: u32,
    bytes: Vec<u8>,
}

impl Outcome {
    fn floats(&self) -> Vec<[f32; 4]> {
        assert_eq!(self.format, 1);
        let mut out = Vec::new();
        for pixel in self.bytes.chunks_exact(16) {
            out.push([
                f32::from_le_bytes(pixel[0..4].try_into().unwrap()),
                f32::from_le_bytes(pixel[4..8].try_into().unwrap()),
                f32::from_le_bytes(pixel[8..12].try_into().unwrap()),
                f32::from_le_bytes(pixel[12..16].try_into().unwrap()),
            ]);
        }
        out
    }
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

    fn memory_bytes(&self) -> usize {
        self.memory.data_size(&self.store)
    }

    fn alloc_write(&mut self, bytes: &[u8]) -> (u32, u32) {
        let len = u32::try_from(bytes.len()).unwrap();
        if len == 0 {
            return (0, 0);
        }
        let ptr = self.alloc.call(&mut self.store, len).unwrap();
        assert_ne!(ptr, 0, "alloc failed for {len} bytes");
        self.memory
            .write(&mut self.store, ptr as usize, bytes)
            .unwrap();
        (ptr, len)
    }

    fn write(&mut self, ptr: u32, bytes: &[u8]) {
        self.memory
            .write(&mut self.store, ptr as usize, bytes)
            .unwrap();
    }

    fn read(&self, ptr: u32, len: usize) -> Vec<u8> {
        let mut out = vec![0u8; len];
        self.memory
            .read(&self.store, ptr as usize, &mut out)
            .unwrap();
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
        context: &ContextInput,
        extras: &[ExtraInput],
    ) -> Outcome {
        self.run_custom(
            width,
            height,
            source,
            params,
            context,
            extras,
            &RunOptions::default(),
        )
    }

    fn run_custom(
        &mut self,
        width: u32,
        height: u32,
        source: &[u8],
        params: &[u8],
        context: &ContextInput,
        extras: &[ExtraInput],
        options: &RunOptions,
    ) -> Outcome {
        if !options.allow_short_source {
            assert_eq!(source.len(), width as usize * height as usize * 4);
        }
        let ctx_ptr = self.alloc.call(&mut self.store, 96).unwrap();
        assert_ne!(ctx_ptr, 0);
        let (params_ptr, params_len) = if params.is_empty() {
            (0, 0)
        } else {
            let (ptr, len) = self.alloc_write(params);
            (ptr, len)
        };
        let (source_ptr, source_len) = self.alloc_write(source);
        let mut extra_allocs: Vec<(u32, u32)> = Vec::new();
        for extra in extras {
            if extra.available && !extra.data.is_empty() {
                extra_allocs.push(self.alloc_write(&extra.data));
            } else {
                extra_allocs.push((0, 0));
            }
        }
        let mut descriptors = Vec::new();
        let mut push_desc = |ptr: u32, len: u32, w: u32, h: u32, format: u32, role: u32, flags: u32| {
            descriptors.extend_from_slice(&ptr.to_le_bytes());
            descriptors.extend_from_slice(&len.to_le_bytes());
            descriptors.extend_from_slice(&w.to_le_bytes());
            descriptors.extend_from_slice(&h.to_le_bytes());
            descriptors.extend_from_slice(&format.to_le_bytes());
            descriptors.extend_from_slice(&role.to_le_bytes());
            descriptors.extend_from_slice(&flags.to_le_bytes());
            descriptors.extend_from_slice(&0u32.to_le_bytes());
        };
        push_desc(
            source_ptr,
            options.source_len_override.unwrap_or(source_len),
            width,
            height,
            options.source_format,
            0,
            options.source_flags,
        );
        for (extra, &(ptr, len)) in extras.iter().zip(extra_allocs.iter()) {
            if extra.available {
                push_desc(ptr, len, extra.width, extra.height, extra.format, extra.role, 1);
            } else {
                push_desc(0, 0, 0, 0, extra.format, extra.role, 0);
            }
        }
        let (inputs_ptr, inputs_len) = self.alloc_write(&descriptors);
        let input_count = u32::try_from(1 + extras.len()).unwrap();

        let mut ctx = vec![0u8; 96];
        ctx[0..4].copy_from_slice(&options.context_version.to_le_bytes());
        ctx[4..8].copy_from_slice(&options.context_flags.to_le_bytes());
        ctx[8..12].copy_from_slice(&width.to_le_bytes());
        ctx[12..16].copy_from_slice(&height.to_le_bytes());
        ctx[16..24].copy_from_slice(&context.frame_index.to_le_bytes());
        ctx[24..32].copy_from_slice(&context.time.to_le_bytes());
        ctx[32..40].copy_from_slice(&context.duration.to_le_bytes());
        ctx[40..44].copy_from_slice(&context.fps_num.to_le_bytes());
        ctx[44..48].copy_from_slice(&context.fps_den.to_le_bytes());
        ctx[48..52].copy_from_slice(&params_ptr.to_le_bytes());
        ctx[52..56].copy_from_slice(&params_len.to_le_bytes());
        ctx[56..60].copy_from_slice(&input_count.to_le_bytes());
        ctx[60..64].copy_from_slice(&inputs_ptr.to_le_bytes());
        self.write(ctx_ptr, &ctx);

        let descriptor_ptr = self
            .process
            .call(&mut self.store, ctx_ptr)
            .expect("process_v2 does not trap");
        let raw = self.read(descriptor_ptr, 40);
        let status = u32::from_le_bytes(raw[0..4].try_into().unwrap());
        let out_ptr = u32::from_le_bytes(raw[4..8].try_into().unwrap());
        let out_len = u32::from_le_bytes(raw[8..12].try_into().unwrap());
        let out_width = u32::from_le_bytes(raw[12..16].try_into().unwrap());
        let out_height = u32::from_le_bytes(raw[16..20].try_into().unwrap());
        let format = u32::from_le_bytes(raw[20..24].try_into().unwrap());
        let bounds_x = i32::from_le_bytes(raw[24..28].try_into().unwrap());
        let bounds_y = i32::from_le_bytes(raw[28..32].try_into().unwrap());
        let color_space = u32::from_le_bytes(raw[32..36].try_into().unwrap());
        let reserved = u32::from_le_bytes(raw[36..40].try_into().unwrap());
        let bytes = if status == 0 && out_ptr != 0 && out_len != 0 {
            self.read(out_ptr, out_len as usize)
        } else {
            Vec::new()
        };
        if status == 0 && out_ptr != 0 {
            self.free(out_ptr, out_len);
        }
        self.free(inputs_ptr, inputs_len);
        for (extra_ptr, extra_len) in extra_allocs.into_iter().rev() {
            self.free(extra_ptr, extra_len);
        }
        self.free(source_ptr, source_len);
        self.free(params_ptr, params_len);
        self.free(ctx_ptr, 96);
        Outcome {
            status,
            out_ptr,
            out_len,
            width: out_width,
            height: out_height,
            format,
            bounds_x,
            bounds_y,
            color_space,
            reserved,
            bytes,
        }
    }
}

fn metadata_json(params_json: &str, inputs_json: &str) -> String {
    format!(
        r#"{{"schema":"ninocut.plugin/v3","id":"com.example.test","name":"Test","type":"effect","effect":{{"name":"Test","media":"image","params":{params_json},"inputs":{inputs_json},"output":{{"formats":["rgba8","rgba32f"]}}}}}}"#
    )
}

fn compile(source: &str, params_json: &str, inputs_json: &str) -> Vec<u8> {
    let metadata = parse_metadata(&metadata_json(params_json, inputs_json)).unwrap();
    compile_v3(source, &metadata).unwrap().wasm
}

fn compile_meta(source: &str, metadata: &EffectMetadata) -> Vec<u8> {
    compile_v3(source, metadata).unwrap().wasm
}

fn source_pixels(width: u32, height: u32) -> Vec<u8> {
    let mut data = Vec::with_capacity(width as usize * height as usize * 4);
    for y in 0..height {
        for x in 0..width {
            data.extend_from_slice(&[
                ((x * 71 + y * 13) % 256) as u8,
                ((x * 29 + y * 97) % 256) as u8,
                ((x * 53 + y * 41) % 256) as u8,
                ((x + y * 5 + 40) % 256) as u8,
            ]);
        }
    }
    data
}

fn render_floats(
    wasm: &[u8],
    width: u32,
    height: u32,
    source: &[u8],
    params: &[u8],
) -> Vec<[f32; 4]> {
    let mut harness = Harness::new(wasm);
    let outcome = harness.run(
        width,
        height,
        source,
        params,
        &ContextInput::default(),
        &[],
    );
    assert_eq!(outcome.status, 0);
    assert_eq!(outcome.width, width);
    assert_eq!(outcome.height, height);
    assert_eq!(outcome.bounds_x, 0);
    assert_eq!(outcome.bounds_y, 0);
    assert_eq!(outcome.reserved, 0);
    assert_eq!(outcome.color_space, 1);
    outcome.floats()
}

fn approx(actual: f32, expected: f32, tolerance: f32, label: &str) {
    assert!(
        (actual - expected).abs() <= tolerance,
        "{label}: expected {expected}, got {actual}"
    );
}

fn float_param(name: &str, default: f32) -> String {
    format!(r#"{{"name":"{name}","type":"float","default":{default}}}"#)
}

fn put_f32(blob: &mut [u8], offset: usize, value: f32) {
    blob[offset..offset + 4].copy_from_slice(&value.to_le_bytes());
}

fn blob_f32(values: &[f32]) -> Vec<u8> {
    let mut bytes = Vec::new();
    for value in values {
        bytes.extend_from_slice(&value.to_le_bytes());
    }
    bytes
}

#[test]
fn v3_brightness_and_builds_are_deterministic() {
    let params_json = format!(
        "[{},{}]",
        float_param("brightness", 0.0),
        float_param("contrast", 1.0)
    );
    let source = r#"
        shader {
            let brightness = param("brightness");
            let contrast = param("contrast");
            r = clamp((r - 0.5) * contrast + 0.5 + brightness, 0.0, 1.0);
            g = clamp((g - 0.5) * contrast + 0.5 + brightness, 0.0, 1.0);
            b = clamp((b - 0.5) * contrast + 0.5 + brightness, 0.0, 1.0);
        }
    "#;
    let metadata = parse_metadata(&metadata_json(&params_json, "[]")).unwrap();
    let first = compile_v3(source, &metadata).unwrap();
    let second = compile_v3(source, &metadata).unwrap();
    assert_eq!(first.wat, second.wat);
    assert_eq!(first.wasm, second.wasm);
    assert_eq!(&first.wasm[..4], b"\0asm");
    assert_eq!(first.statements, 5);
    assert_eq!(first.locals, 2);

    let wasm = first.wasm;
    let input = [100u8, 150, 200, 255, 10, 20, 30, 40];
    let mut harness = Harness::new(&wasm);
    let defaults = harness.run(2, 1, &input, &[], &ContextInput::default(), &[]);
    assert_eq!(defaults.status, 0);
    assert_eq!(defaults.format, 0);
    assert_eq!(defaults.color_space, 0);
    assert_eq!(defaults.bytes, input);

    let override_blob = blob_f32(&[0.25, 1.5]);
    let overridden = harness.run(2, 1, &input, &override_blob, &ContextInput::default(), &[]);
    assert_eq!(overridden.status, 0);
    let mut expected = Vec::new();
    for pixel in input.chunks_exact(4) {
        for &channel in &pixel[..3] {
            let value = f32::from(channel) / 255.0;
            let adjusted = ((value - 0.5) * 1.5 + 0.5 + 0.25).clamp(0.0, 1.0);
            expected.push((adjusted * 255.0 + 0.5) as u8);
        }
        expected.push(pixel[3]);
    }
    assert_eq!(overridden.bytes, expected);

    let partial = blob_f32(&[0.2]);
    let partial_out = harness.run(2, 1, &input, &partial, &ContextInput::default(), &[]);
    assert_eq!(partial_out.status, 0);
    let mut partial_expected = Vec::new();
    for pixel in input.chunks_exact(4) {
        for &channel in &pixel[..3] {
            let value = f32::from(channel) / 255.0;
            let adjusted = (value + 0.2).clamp(0.0, 1.0);
            partial_expected.push((adjusted * 255.0 + 0.5) as u8);
        }
        partial_expected.push(pixel[3]);
    }
    assert_eq!(partial_out.bytes, partial_expected);
}

#[test]
fn v3_loop_condition_function_and_compound_ops() {
    let source = r#"
        fn square(a) = a * a;
        fn combine(a, b) = square(a) + b;
        output rgba32f;
        shader {
            let sum = 0.0;
            for (let i = 0.0; i < 5.0; i += 1.0) {
                sum += i;
            }
            let k = 0.0;
            while (k < 3.0) {
                k = k + 1.0;
            }
            let flag = sum > 9.0 && k == 3.0;
            r = combine(2.0, sum);
            g = flag ? k : 0.0;
            if (r > 10.0) {
                b = 7.0;
            } else {
                b = 1.0;
            }
            a = 1.0;
            a -= 0.25;
            a *= 2.0;
        }
    "#;
    let wasm = compile(source, "[]", "[]");
    let pixels = render_floats(&wasm, 1, 1, &[0, 0, 0, 255], &[]);
    let p = pixels[0];
    approx(p[0], 14.0, 1e-5, "r");
    approx(p[1], 3.0, 1e-5, "g");
    approx(p[2], 7.0, 1e-5, "b");
    approx(p[3], 1.5, 1e-5, "a");
}

#[test]
fn v3_typed_params_defaults_overrides_and_short_blob() {
    let params_json = r##"[
        {"name":"f","type":"float","default":1.5},
        {"name":"i","type":"int","default":7},
        {"name":"b","type":"bool","default":true},
        {"name":"e","type":"enum","default":"mid","options":["low","mid","high"]},
        {"name":"col","type":"color","default":"#ff800080"},
        {"name":"v2","type":"vec2","default":[1.0,2.0]},
        {"name":"v3","type":"vec3","default":[1.0,2.0,3.0]},
        {"name":"v4","type":"vec4","default":[1.0,2.0,3.0,4.0]},
        {"name":"c","type":"curve","default":[[0.0,0.0],[0.5,1.0],[1.0,0.0]]},
        {"name":"g","type":"gradient","default":[{"position":0.0,"color":"#000000"},{"position":1.0,"color":"#ffffff"}]},
        {"name":"l","type":"lut","default":"identity"},
        {"name":"m","type":"matrix","default":[1,2,3,4,5,6,7,8,9,10,11,12,13,14,15,16]},
        {"name":"p","type":"path","default":[[0.0,0.0],[2.0,3.0]]}
    ]"##;
    let metadata = parse_metadata(&metadata_json(params_json, "[]")).unwrap();
    let source = r#"
        output rgba32f;
        shader {
            if (x == 0.0) {
                r = param("f"); g = param("i"); b = param("b") ; a = param("e");
            } else if (x == 1.0) {
                r = param_r("col"); g = param_g("col"); b = param_b("col"); a = param_a("col");
            } else if (x == 2.0) {
                r = param_x("v2"); g = param_y("v2"); b = param_z("v3"); a = param_w("v4");
            } else if (x == 3.0) {
                r = curve_eval("c", 0.25); g = gradient_r("g", 0.5); b = lut_r("l", 0.5); a = param_enum_is("e", "mid") ? 1.0 : 0.0;
            } else if (x == 4.0) {
                r = matrix_m("m", 1.0, 2.0); g = path_count("p"); b = path_x("p", 1.0); a = path_y("p", 1.0);
            } else {
                r = param_enum("e"); g = param_bool("b") ? 2.0 : 3.0; b = param_int("i"); a = param("f") + param("b");
            }
        }
    "#;
    let wasm = compile_meta(source, &metadata);
    let input = [0u8; 24];
    let pixels = render_floats(&wasm, 6, 1, &input, &[]);
    // Default pixel values.
    approx(pixels[0][0], 1.5, 1e-6, "f");
    approx(pixels[0][1], 7.0, 1e-6, "i");
    approx(pixels[0][2], 1.0, 1e-6, "b");
    approx(pixels[0][3], 1.0, 1e-6, "enum index");
    approx(pixels[1][0], 1.0, 1e-6, "color r");
    approx(pixels[1][1], 128.0 / 255.0, 1e-6, "color g");
    approx(pixels[1][2], 0.0, 1e-6, "color b");
    approx(pixels[1][3], 128.0 / 255.0, 1e-6, "color a");
    approx(pixels[2][0], 1.0, 1e-6, "v2 x");
    approx(pixels[2][1], 2.0, 1e-6, "v2 y");
    approx(pixels[2][2], 3.0, 1e-6, "v3 z");
    approx(pixels[2][3], 4.0, 1e-6, "v4 w");
    approx(pixels[3][0], 0.5, 1e-5, "curve mid");
    approx(pixels[3][1], 0.5, 1e-5, "gradient mid");
    approx(pixels[3][2], 0.5, 1e-5, "lut mid");
    approx(pixels[3][3], 1.0, 1e-6, "enum_is");
    approx(pixels[4][0], 7.0, 1e-6, "matrix m[1][2]");
    approx(pixels[4][1], 2.0, 1e-6, "path count");
    approx(pixels[4][2], 2.0, 1e-6, "path x");
    approx(pixels[4][3], 3.0, 1e-6, "path y");
    approx(pixels[5][0], 1.0, 1e-6, "enum idx");
    approx(pixels[5][1], 2.0, 1e-6, "bool");
    approx(pixels[5][2], 7.0, 1e-6, "int");
    approx(pixels[5][3], 2.5, 1e-6, "f + b");

    // Override all parameters with a full packed blob.
    let mut blob = metadata.default_params_bytes();
    let find_offset = |name: &str| -> usize {
        let mut offset = 0usize;
        for param in &metadata.params {
            if param.name == name {
                return offset;
            }
            offset += param.kind.encoded_size();
        }
        panic!("missing param {name}");
    };
    let f_off = find_offset("f");
    put_f32(&mut blob, f_off, 2.5);
    let i_off = find_offset("i");
    blob[i_off..i_off + 4].copy_from_slice(&11i32.to_le_bytes());
    let b_off = find_offset("b");
    blob[b_off..b_off + 4].copy_from_slice(&0u32.to_le_bytes());
    let e_off = find_offset("e");
    blob[e_off..e_off + 4].copy_from_slice(&2u32.to_le_bytes());
    let col_off = find_offset("col");
    for (channel, value) in [0.25f32, 0.5, 0.75, 1.0].iter().enumerate() {
        put_f32(&mut blob, col_off + channel * 4, *value);
    }
    let v2_off = find_offset("v2");
    put_f32(&mut blob, v2_off, 9.0);
    put_f32(&mut blob, v2_off + 4, 8.0);
    let c_off = find_offset("c");
    blob[c_off..c_off + 4].copy_from_slice(&2u32.to_le_bytes());
    put_f32(&mut blob, c_off + 4, 0.0);
    put_f32(&mut blob, c_off + 8, 0.0);
    put_f32(&mut blob, c_off + 12, 1.0);
    put_f32(&mut blob, c_off + 16, 2.0);
    let g_off = find_offset("g");
    blob[g_off..g_off + 4].copy_from_slice(&2u32.to_le_bytes());
    put_f32(&mut blob, g_off + 4, 0.0);
    put_f32(&mut blob, g_off + 8, 0.0);
    put_f32(&mut blob, g_off + 12, 0.0);
    put_f32(&mut blob, g_off + 16, 0.0);
    put_f32(&mut blob, g_off + 20, 1.0);
    put_f32(&mut blob, g_off + 24, 1.0);
    put_f32(&mut blob, g_off + 28, 1.0);
    put_f32(&mut blob, g_off + 32, 1.0);
    put_f32(&mut blob, g_off + 36, 1.0);
    put_f32(&mut blob, g_off + 40, 1.0);
    let m_off = find_offset("m");
    put_f32(&mut blob, m_off + (1 * 4 + 2) * 4, 42.0);
    let p_off = find_offset("p");
    blob[p_off..p_off + 4].copy_from_slice(&2u32.to_le_bytes());
    put_f32(&mut blob, p_off + 4, 0.0);
    put_f32(&mut blob, p_off + 8, 0.0);
    put_f32(&mut blob, p_off + 12, 5.0);
    put_f32(&mut blob, p_off + 16, 6.0);
    let overridden = render_floats(&wasm, 6, 1, &input, &blob);
    approx(overridden[0][0], 2.5, 1e-6, "override f");
    approx(overridden[0][1], 11.0, 1e-6, "override i");
    approx(overridden[0][2], 0.0, 1e-6, "override b");
    approx(overridden[0][3], 2.0, 1e-6, "override enum");
    approx(overridden[1][0], 0.25, 1e-6, "override color r");
    approx(overridden[1][1], 0.5, 1e-6, "override color g");
    approx(overridden[2][0], 9.0, 1e-6, "override v2 x");
    approx(overridden[2][1], 8.0, 1e-6, "override v2 y");
    approx(overridden[3][0], 0.5, 1e-6, "override curve");
    approx(overridden[3][1], 0.5, 1e-6, "override gradient");
    approx(overridden[3][3], 0.0, 1e-6, "override enum_is");
    approx(overridden[4][0], 42.0, 1e-6, "override matrix");
    approx(overridden[4][1], 2.0, 1e-6, "override path count");
    approx(overridden[4][2], 5.0, 1e-6, "override path x");
    approx(overridden[4][3], 6.0, 1e-6, "override path y");
    approx(overridden[5][3], 2.5, 1e-6, "override f + b");

    // A short blob keeps defaults after the truncated slot.
    let short = blob_f32(&[3.5]);
    let short_pixels = render_floats(&wasm, 1, 1, &input[..4], &short);
    approx(short_pixels[0][0], 3.5, 1e-6, "short blob f");
    approx(short_pixels[0][1], 7.0, 1e-6, "short blob i default");
}

#[test]
fn v3_math_accuracy_and_domain_fallbacks() {
    let source = r#"
        output rgba32f;
        shader {
            r = sin(0.5) + cos(0.5) + tan(0.5) + atan2(1.0, 1.0);
            g = exp(1.0) + exp2(3.0) + log(2.0) + log2(8.0) + log10(100.0);
            b = pow(2.0, 10.0) + sqrt(9.0) + hypot(3.0, 4.0) + mod(-1.0, 3.0);
            a = asin(0.5) + acos(0.5) + atan(1.0) + sinh(0.5) + cosh(0.5) + tanh(0.5);
        }
    "#;
    let wasm = compile(source, "[]", "[]");
    let pixel = render_floats(&wasm, 1, 1, &[0, 0, 0, 255], &[])[0];
    let expected_r = 0.5f32.sin() + 0.5f32.cos() + 0.5f32.tan() + (1.0f32).atan2(1.0);
    let expected_g = 1.0f32.exp() + 8.0 + 2.0f32.ln() + 3.0 + 2.0;
    let expected_b = 1024.0 + 3.0 + 5.0 + 2.0; // mod(-1,3) = 2
    let expected_a = 0.5f32.asin() + 0.5f32.acos() + 1.0f32.atan() + 0.5f32.sinh() + 0.5f32.cosh() + 0.5f32.tanh();
    approx(pixel[0], expected_r, 1e-4, "trig sum");
    approx(pixel[1], expected_g, 1e-4, "exp/log sum");
    approx(pixel[2], expected_b, 0.01, "pow/sqrt sum");
    approx(pixel[3], expected_a, 1e-4, "inverse/hyperbolic sum");

    let fallback = r#"
        output rgba32f;
        shader {
            r = log(0.0) + log2(-1.0) + log10(0.0);
            g = sqrt(-4.0) + pow(-2.0, 0.5);
            b = pow(-2.0, 3.0) + mod(5.0, 0.0) + clamp(9.0, 0.0, 1.0);
            a = smoothstep(0.0, 1.0, 0.5) + step(2.0, 1.0) + sign(-3.0) + fract(1.25) + trunc(-1.9) + ceil(1.2) + floor(1.8) + round(1.5);
        }
    "#;
    let fallback_wasm = compile(fallback, "[]", "[]");
    let fallback_pixel = render_floats(&fallback_wasm, 1, 1, &[0, 0, 0, 255], &[])[0];
    assert!(fallback_pixel[0].is_finite());
    assert!(fallback_pixel[0] < -1e29);
    approx(fallback_pixel[1], 0.0, 1e-6, "sqrt/pow fallback");
    approx(fallback_pixel[2], -8.0 + 0.0 + 1.0, 0.01, "pow odd/fallback");
    assert!(fallback_pixel[3].is_finite());
}

#[test]
fn v3_noise_hash_deterministic_ranges_and_octave_clamp() {
    let source = r#"
        output rgba32f;
        shader {
            r = noise2(x * 0.1 + 0.25, y * 0.1 + 0.5, 7.0);
            g = fbm2(x * 0.1, y * 0.1, 3.0, 0.0);
            b = fbm2(x * 0.1, y * 0.1, 3.0, 100.0);
            a = worley2(x * 0.2, y * 0.2, 11.0);
            if (x == 0.0 && y == 0.0) {
                r = hash1(1.5);
                g = hash2(1.5, 2.5);
                b = hash3(1.5, 2.5, 3.5);
                a = noise3(0.25, 0.5, 0.75, 9.0);
            }
        }
    "#;
    let wasm = compile(source, "[]", "[]");
    let input = source_pixels(4, 4);
    let first = render_floats(&wasm, 4, 4, &input, &[]);
    let second = render_floats(&wasm, 4, 4, &input, &[]);
    assert_eq!(first, second);
    for pixel in &first {
        assert!(pixel[0] >= 0.0 && pixel[0] < 1.0, "hash/noise range {}", pixel[0]);
        assert!(pixel[1] >= 0.0 && pixel[1] < 1.0, "fbm range {}", pixel[1]);
        assert!(pixel[2] >= 0.0 && pixel[2] < 1.0, "fbm range {}", pixel[2]);
        assert!(pixel[3] >= 0.0 && pixel[3] < 2.0, "worley range {}", pixel[3]);
    }

    let clamp_source = r#"
        output rgba32f;
        shader {
            r = fbm2(0.3, 0.7, 5.0, 1.0);
            g = fbm2(0.3, 0.7, 5.0, 0.0);
            b = fbm2(0.3, 0.7, 5.0, 50.0) ;
            a = fbm2(0.3, 0.7, 5.0, 8.0);
        }
    "#;
    let clamp_wasm = compile(clamp_source, "[]", "[]");
    let clamp_pixel = render_floats(&clamp_wasm, 1, 1, &[0, 0, 0, 255], &[])[0];
    approx(clamp_pixel[0], clamp_pixel[1], 1e-6, "octaves 1 vs 0");
    approx(clamp_pixel[2], clamp_pixel[3], 1e-6, "octaves 50 vs 8");
}

#[test]
fn v3_buffers_histogram_bounds_and_zero_between_calls() {
    let source = r#"
        buffer hist[4];
        output rgba32f;
        shader {
            let rv = r;
            let idx = floor(rv * 4.0);
            hist[idx] += 1.0;
            let out_of_range = hist[-1.0] + hist[100.0];
            let total = hist[0] + hist[1] + hist[2] + hist[3] + out_of_range;
            r = total;
            g = hist[0];
            b = hist[idx];
            a = 1.0;
        }
    "#;
    let wasm = compile(source, "[]", "[]");
    let mut harness = Harness::new(&wasm);
    // Pixel red values 0.0, 0.25, 0.5, 0.75 map to bins 0,1,2,3.
    let input = [0u8, 0, 0, 255, 64, 0, 0, 255, 128, 0, 0, 255, 200, 0, 0, 255];
    let first = harness.run(4, 1, &input, &[], &ContextInput::default(), &[]);
    assert_eq!(first.status, 0);
    let pixels = first.floats();
    // Sequential per-pixel accumulation: totals are 1,2,3,4.
    approx(pixels[0][0], 1.0, 1e-6, "total pixel 0");
    approx(pixels[1][0], 2.0, 1e-6, "total pixel 1");
    approx(pixels[2][0], 3.0, 1e-6, "total pixel 2");
    approx(pixels[3][0], 4.0, 1e-6, "total pixel 3");
    approx(pixels[3][1], 1.0, 1e-6, "hist[0]");
    // Out-of-range writes are ignored.
    let mut harness2 = Harness::new(&wasm);
    let oob = r#"
        buffer b[2];
        output rgba32f;
        shader {
            b[-1.0] = 5.0;
            b[2.0] = 7.0;
            b[0.0] = 1.0;
            r = b[0.0];
            g = b[-1.0] + b[2.0] + b[1.0];
        }
    "#;
    let oob_wasm = compile(oob, "[]", "[]");
    let mut oob_harness = Harness::new(&oob_wasm);
    let out = oob_harness.run(1, 1, &[0, 0, 0, 255], &[], &ContextInput::default(), &[]);
    let out_pixels = out.floats();
    approx(out_pixels[0][0], 1.0, 1e-6, "in range buffer");
    approx(out_pixels[0][1], 0.0, 1e-6, "oob reads 0");

    // Buffers must be zeroed at each process_v2 call.
    let zero_source = r#"
        buffer acc[1];
        output rgba32f;
        shader {
            acc[0] = acc[0] + 1.0;
            r = acc[0];
        }
    "#;
    let zero_wasm = compile(zero_source, "[]", "[]");
    let mut zero_harness = Harness::new(&zero_wasm);
    let baseline = zero_harness.memory_bytes();
    for _ in 0..5 {
        let out = zero_harness.run(1, 1, &[10, 20, 30, 255], &[], &ContextInput::default(), &[]);
        assert_eq!(out.status, 0);
        approx(out.floats()[0][0], 1.0, 1e-6, "buffer zeroed");
    }
    assert_eq!(zero_harness.memory_bytes(), baseline);
    // Silence unused harness warning.
    let _ = &mut harness2;
}

#[test]
fn v3_rgba8_quantize_and_rgba32f_hdr() {
    let rgba8 = r#"
        output rgba8;
        shader {
            r = 1.5;
            g = -0.5;
            b = 0.5;
            a = 1.0;
        }
    "#;
    let wasm8 = compile(rgba8, "[]", "[]");
    let mut harness8 = Harness::new(&wasm8);
    let out = harness8.run(1, 1, &[0, 0, 0, 0], &[], &ContextInput::default(), &[]);
    assert_eq!(out.status, 0);
    assert_eq!(out.format, 0);
    assert_eq!(out.color_space, 0);
    assert_eq!(out.bytes, vec![255, 0, 128, 255]);

    let hdr = r#"
        output rgba32f;
        shader {
            r = 2.5;
            g = -0.75;
            b = 0.125;
            a = 4.0;
        }
    "#;
    let wasm_f = compile(hdr, "[]", "[]");
    let pixels = render_floats(&wasm_f, 1, 1, &[0, 0, 0, 0], &[]);
    approx(pixels[0][0], 2.5, 1e-6, "hdr r");
    approx(pixels[0][1], -0.75, 1e-6, "hdr g");
    approx(pixels[0][2], 0.125, 1e-6, "hdr b");
    approx(pixels[0][3], 4.0, 1e-6, "hdr a");
}
#[test]
fn v3_input_sampling_filters_and_wrap_modes() {
    let input: Vec<u8> = vec![
        10, 20, 30, 40, 100, 150, 200, 220, 250, 240, 220, 200,
    ];
    let wraps = r#"
        output rgba32f;
        shader {
            r = input_r("source", x * 0.6, 0.0, 0.0, 0.0);
            g = input_g("source", x - 1.0, 0.0, 0.0, 1.0);
            b = input_b("source", x - 1.0, 0.0, 0.0, 2.0);
            a = input_a("source", -1.0, 0.0, 0.0, 0.0);
        }
    "#;
    let pixels = render_floats(&compile(wraps, "[]", "[]"), 3, 1, &input, &[]);
    approx(pixels[0][0], 10.0 / 255.0, 1e-6, "nearest p0");
    approx(pixels[1][0], 100.0 / 255.0, 1e-6, "nearest p1");
    approx(pixels[2][0], 100.0 / 255.0, 1e-6, "nearest p1 clamped");
    approx(pixels[0][1], 240.0 / 255.0, 1e-6, "repeat -1 -> last");
    approx(pixels[1][1], 20.0 / 255.0, 1e-6, "repeat 0");
    approx(pixels[2][1], 150.0 / 255.0, 1e-6, "repeat 1");
    approx(pixels[0][2], 200.0 / 255.0, 1e-6, "mirror -1 -> 1");
    approx(pixels[1][2], 30.0 / 255.0, 1e-6, "mirror 0");
    approx(pixels[2][2], 200.0 / 255.0, 1e-6, "mirror 1");
    for pixel in &pixels {
        approx(pixel[3], 40.0 / 255.0, 1e-6, "clamp -1 -> 0");
    }

    let bilinear = r#"
        output rgba32f;
        shader {
            r = input_r("source", x * 0.75, 0.0, 1.0, 0.0);
            g = input_g("source", x * 0.75, 0.0, 1.0, 1.0);
        }
    "#;
    let bilinear_pixels = render_floats(&compile(bilinear, "[]", "[]"), 3, 1, &input, &[]);
    approx(bilinear_pixels[0][0], 10.0 / 255.0, 1e-6, "bilinear at 0");
    approx(bilinear_pixels[1][0], (10.0 + 90.0 * 0.75) / 255.0, 1e-6, "bilinear 0.75");
    approx(bilinear_pixels[2][0], (100.0 + 150.0 * 0.5) / 255.0, 1e-6, "bilinear 1.5");
    // At x=2 coordinate 1.5 wrapped with repeat is still 1.5 on a 3-wide
    // texture, so the green channel matches the clamped value above.
    approx(bilinear_pixels[1][1], (20.0 + 130.0 * 0.75) / 255.0, 1e-6, "bilinear repeat");

    let bicubic = r#"
        output rgba32f;
        shader {
            r = input_r("source", x * 0.5, 0.0, 2.0, 0.0);
        }
    "#;
    let cubic_pixels = render_floats(&compile(bicubic, "[]", "[]"), 3, 1, &input, &[]);
    approx(cubic_pixels[0][0], 10.0 / 255.0, 1e-5, "bicubic at 0");
    let expected_half = 45.625 / 255.0;
    approx(cubic_pixels[1][0], expected_half, 1e-4, "bicubic 0.5");
    approx(cubic_pixels[2][0], 100.0 / 255.0, 1e-5, "bicubic at 1");

    let legacy = r#"
        output rgba32f;
        shader {
            r = sample_r(1.0, 0.0);
            g = sample_g(0.0, 0.0);
            b = sample_b(-10.0, 0.0);
            a = sample_a(10.0, 0.0);
        }
    "#;
    let legacy_pixels = render_floats(&compile(legacy, "[]", "[]"), 3, 1, &input, &[]);
    approx(legacy_pixels[0][0], 100.0 / 255.0, 1e-6, "legacy sample right");
    approx(legacy_pixels[1][2], 30.0 / 255.0, 1e-6, "legacy clamp left");
    approx(legacy_pixels[2][3], 200.0 / 255.0, 1e-6, "legacy clamp right");
}

#[test]
fn v3_multi_input_sampling_and_missing_optional() {
    let inputs = r#"[
        {"name":"img","role":"image","required":true},
        {"name":"opt","role":"matte"}
    ]"#;
    let source_shader = r#"
        output rgba32f;
        shader {
            r = input_r("source", 0.0, 0.0, 0.0, 0.0);
            g = input_g("img", 0.0, 0.0, 0.0, 0.0);
            b = input_b("opt", 0.0, 0.0, 0.0, 0.0);
            a = input_a("img", 0.0, 0.0, 0.0, 0.0);
        }
    "#;
    let wasm = compile(source_shader, "[]", inputs);
    let mut harness = Harness::new(&wasm);
    let source = [255u8, 0, 0, 255];
    let available = ExtraInput::image(&[0, 255, 0, 255], 1, 1, 1);
    let missing = ExtraInput::missing_image(1, 1, 2);
    let out = harness.run(
        1,
        1,
        &source,
        &[],
        &ContextInput::default(),
        &[available.clone(), missing.clone()],
    );
    assert_eq!(out.status, 0);
    let p = out.floats()[0];
    approx(p[0], 1.0, 1e-6, "source sample");
    approx(p[1], 1.0, 1e-6, "image sample");
    approx(p[2], 0.0, 1e-6, "missing optional returns 0");
    approx(p[3], 1.0, 1e-6, "image alpha");

    let available_opt = ExtraInput::image(&[0, 0, 255, 255], 1, 1, 2);
    let out2 = harness.run(
        1,
        1,
        &source,
        &[],
        &ContextInput::default(),
        &[available, available_opt],
    );
    assert_eq!(out2.status, 0);
    approx(out2.floats()[0][2], 1.0, 1e-6, "matte sample blue");
}

#[test]
fn v3_input_query_builtins_report_availability_and_dimensions() {
    let inputs = r#"[
        {"name":"img","role":"image"},
        {"name":"opt","role":"matte"},
        {"name":"blob","role":"data"}
    ]"#;
    let shader = r#"
        output rgba32f;
        shader {
            r = 0.0;
            g = 0.0;
            b = 0.0;
            a = 0.0;
            if (x == 0.0) {
                r = input_available("source") ? 1.0 : 0.0;
                g = input_available("opt") ? 1.0 : 0.0;
                b = input_width("opt");
                a = input_height("opt");
            }
            if (x == 1.0) {
                r = input_available("img") ? 1.0 : 0.0;
                g = input_width("img");
                b = input_height("img");
                a = input_width("source") * 100.0 + input_height("source");
            }
            if (x == 2.0) {
                r = input_available("blob") ? 1.0 : 0.0;
                g = input_width("blob");
                b = input_height("blob");
                a = input_available("source") ? 1.0 : 0.0;
            }
            if (x == 3.0) {
                r = 1.0;
                if (input_available("opt")) {
                    r = 0.0;
                }
                if (input_available("source") && input_available("img")) {
                    g = 1.0;
                }
                b = input_width("source");
                a = input_height("source");
            }
        }
    "#;
    let wasm = compile(shader, "[]", inputs);
    let mut harness = Harness::new(&wasm);
    let source = [10u8; 16];
    let img = vec![0x22u8; 3 * 2 * 4];
    let missing_opt = ExtraInput::missing_image(9, 9, 2);
    let blob = ExtraInput::data(&[1u8, 2, 3, 4]);
    let out = harness.run(
        4,
        1,
        &source,
        &[],
        &ContextInput::default(),
        &[
            ExtraInput::image(&img, 3, 2, 1),
            missing_opt,
            blob.clone(),
        ],
    );
    assert_eq!(out.status, 0);
    let pixels = out.floats();
    assert_eq!(pixels[0], [1.0, 0.0, 0.0, 0.0]);
    assert_eq!(pixels[1], [1.0, 3.0, 2.0, 401.0]);
    assert_eq!(pixels[2], [0.0, 0.0, 0.0, 1.0]);
    assert_eq!(pixels[3], [1.0, 1.0, 4.0, 1.0]);

    let img2 = vec![0x33u8; 2 * 4 * 4];
    let opt = vec![0x44u8; 5 * 3 * 4];
    let out2 = harness.run(
        4,
        1,
        &source,
        &[],
        &ContextInput::default(),
        &[
            ExtraInput::image(&img2, 2, 4, 1),
            ExtraInput::image(&opt, 5, 3, 2),
            blob,
        ],
    );
    assert_eq!(out2.status, 0);
    let pixels2 = out2.floats();
    assert_eq!(pixels2[0], [1.0, 1.0, 5.0, 3.0]);
    assert_eq!(pixels2[1], [1.0, 2.0, 4.0, 401.0]);
    assert_eq!(pixels2[2], [0.0, 0.0, 0.0, 1.0]);
    assert_eq!(pixels2[3], [0.0, 1.0, 4.0, 1.0]);

    let metadata = parse_metadata(&metadata_json("[]", inputs)).unwrap();
    let unknown = compile_v3(
        "shader { r = input_width(\"missing\"); }",
        &metadata,
    )
    .unwrap_err();
    assert_eq!(unknown.code, "invalid_dsl");
    assert!(
        unknown.message.contains("unknown input `missing`"),
        "message: {}",
        unknown.message
    );
    let custom_metadata =
        metadata_with_output("[]", inputs, r#"["rgba8","rgba32f"]"#, "custom");
    let output_query = compile_v3(
        "output { width = input_width(\"source\"); } shader { r = r; }",
        &custom_metadata,
    )
    .unwrap_err();
    assert_eq!(output_query.code, "invalid_dsl");
    assert!(
        output_query
            .message
            .contains("cannot be used in `output` expressions"),
        "message: {}",
        output_query.message
    );
}

#[test]
fn v3_temporal_context_frames_fps_duration_and_data_inputs() {
    let inputs = r#"[
        {"name":"prev","role":"previous_frame"},
        {"name":"next","role":"next_frame"},
        {"name":"blob","role":"data"}
    ]"#;
    let shader = r#"
        output rgba32f;
        shader {
            r = prev_r(0.0, 0.0);
            g = next_g(0.0, 0.0);
            b = frame;
            a = time;
        }
    "#;
    let wasm = compile(shader, "[]", inputs);
    let mut harness = Harness::new(&wasm);
    let source = [0u8, 0, 0, 255];
    let prev = ExtraInput::image(&[255, 0, 0, 255], 1, 1, 5);
    let next = ExtraInput::image(&[0, 128, 0, 255], 1, 1, 6);
    let mut data_bytes = vec![1u8, 2, 3, 4];
    data_bytes.extend_from_slice(&42.0f32.to_le_bytes());
    data_bytes.push(5);
    let data = ExtraInput::data(&data_bytes);
    let context = ContextInput {
        frame_index: 10,
        time: 1.25,
        duration: 4.5,
        fps_num: 24,
        fps_den: 1,
    };
    let out = harness.run(
        1,
        1,
        &source,
        &[],
        &context,
        &[prev.clone(), next.clone(), data.clone()],
    );
    assert_eq!(out.status, 0);
    let p = out.floats()[0];
    approx(p[0], 1.0, 1e-5, "prev red");
    approx(p[1], 128.0 / 255.0, 1e-5, "next green");
    approx(p[2], 10.0, 1e-5, "frame");
    approx(p[3], 1.25, 1e-5, "time");

    let missing_prev = ExtraInput::missing_image(1, 1, 5);
    let out_missing = harness.run(
        1,
        1,
        &source,
        &[],
        &context,
        &[missing_prev, next, data.clone()],
    );
    assert_eq!(out_missing.status, 0);
    approx(out_missing.floats()[0][0], 0.0, 1e-6, "unavailable prev is 0");

    let context_shader = r#"
        output rgba32f;
        shader {
            r = fps;
            g = duration;
            b = width;
            a = height;
        }
    "#;
    let context_wasm = compile(context_shader, "[]", "[]");
    let mut context_harness = Harness::new(&context_wasm);
    let out_ctx = context_harness.run(
        2,
        1,
        &[0u8; 8],
        &[],
        &context,
        &[],
    );
    assert_eq!(out_ctx.status, 0);
    let pc = out_ctx.floats()[0];
    approx(pc[0], 24.0, 1e-5, "fps");
    approx(pc[1], 4.5, 1e-5, "duration");
    approx(pc[2], 2.0, 1e-5, "width");
    approx(pc[3], 1.0, 1e-5, "height");

    let data_shader = r#"
        output rgba32f;
        shader {
            if (x == 0.0) {
                r = data_len("blob");
                g = data_u8("blob", 0.0);
                b = data_f32("blob", 1.0);
                a = data_u8("blob", 8.0);
            } else {
                r = data_u8("blob", 99.0);
                g = data_f32("blob", 2.0);
                b = data_u8("blob", -1.0);
                a = data_f32("blob", 100.0);
            }
        }
    "#;
    let data_wasm = compile(data_shader, "[]", inputs);
    let mut data_harness = Harness::new(&data_wasm);
    let out_data = data_harness.run(
        2,
        1,
        &[0u8; 8],
        &[],
        &ContextInput::default(),
        &[
            ExtraInput::missing_image(1, 1, 5),
            ExtraInput::missing_image(1, 1, 6),
            data,
        ],
    );
    assert_eq!(out_data.status, 0);
    let pd = out_data.floats();
    approx(pd[0][0], 9.0, 1e-5, "data len");
    approx(pd[0][1], 1.0, 1e-5, "data_u8 0");
    approx(pd[0][2], 42.0, 1e-5, "data_f32 1");
    approx(pd[0][3], 5.0, 1e-5, "data_u8 8");
    for channel in &pd[1] {
        approx(*channel, 0.0, 1e-6, "data out of range");
    }
}

#[test]
fn v3_multipass_blur_hdr_and_pass_errors() {
    let source_shader = r#"
        output rgba32f;
        pass blur : rgba8 {
            let left = sample_r(-1.0, 0.0);
            let mid = r;
            let right = sample_r(1.0, 0.0);
            r = (left + mid + right) / 3.0;
            g = g;
            b = b;
        }
        pass hdr : rgba32f {
            let v = pass_r("blur", 0.0, 0.0, 0.0, 0.0);
            r = v * 2.0 + 0.5;
            g = v;
            b = v;
            a = 1.0;
        }
        shader {
            r = pass_r("hdr", 0.0, 0.0, 0.0, 0.0);
            g = pass_g("hdr", 0.0, 0.0, 0.0, 0.0);
            b = pass_r("blur", 0.0, 0.0, 0.0, 0.0);
            a = 1.0;
        }
    "#;
    let wasm = compile(source_shader, "[]", "[]");
    let input: Vec<u8> = vec![
        10, 0, 0, 255, 100, 0, 0, 255, 250, 0, 0, 255,
    ];
    let mut harness = Harness::new(&wasm);
    let baseline = harness.alloc.call(&mut harness.store, 16).unwrap();
    harness.dealloc.call(&mut harness.store, (baseline, 16)).unwrap();
    let before_pages = harness.memory_bytes();
    let out = harness.run(3, 1, &input, &[], &ContextInput::default(), &[]);
    assert_eq!(out.status, 0);
    assert_eq!(out.format, 1);
    assert_eq!(out.color_space, 1);
    let pixels = out.floats();
    let blur = [(10.0f32 + 10.0 + 100.0) / 3.0, (10.0 + 100.0 + 250.0) / 3.0, (100.0 + 250.0 + 250.0) / 3.0];
    for (index, pixel) in pixels.iter().enumerate() {
        let stored = ((blur[index] / 255.0) * 255.0 + 0.5) as u8 as f32 / 255.0;
        approx(pixel[0], stored * 2.0 + 0.5, 1e-5, "hdr pass r");
        approx(pixel[1], stored, 1e-5, "hdr pass g");
        approx(pixel[2], stored, 1e-5, "blur pass b");
        approx(pixel[3], 1.0, 1e-6, "alpha");
    }
    assert!(pixels[1][0] > 1.0, "hdr output is unclamped");
    // All guest pass buffers and output are freed; the allocator returns to baseline.
    let reused = harness.alloc.call(&mut harness.store, 16).unwrap();
    assert_eq!(reused, baseline, "guest allocations are reclaimed");
    harness.dealloc.call(&mut harness.store, (reused, 16)).unwrap();
    for _ in 0..10 {
        let repeated = harness.run(3, 1, &input, &[], &ContextInput::default(), &[]);
        assert_eq!(repeated.bytes, out.bytes);
    }
    assert_eq!(harness.memory_bytes(), before_pages, "no heap growth across frames");

    let final_sample = r#"
        pass a { r = r; }
        pass b { r = pass_r("a", 0.0, 0.0, 0.0, 0.0); }
        pass c { r = pass_r("c", 0.0, 0.0, 0.0, 0.0); }
    "#;
    let metadata = parse_metadata(&metadata_json("[]", "[]")).unwrap();
    let error = compile_v3(final_sample, &metadata).unwrap_err();
    assert_eq!(error.code, "invalid_dsl");
    assert!(error.message.contains("earlier named pass"), "message: {}", error.message);

    let missing_temporal = "shader { r = prev_r(0.0, 0.0); }";
    let error = compile_v3(missing_temporal, &metadata).unwrap_err();
    assert_eq!(error.code, "invalid_dsl");
    assert!(error.message.contains("previous_frame"), "message: {}", error.message);

    let recursive = "fn f(a) = g(a); fn g(a) = f(a); shader { r = f(1.0); }";
    let error = compile_v3(recursive, &metadata).unwrap_err();
    assert_eq!(error.code, "invalid_dsl");
    assert!(error.message.contains("recursive"), "message: {}", error.message);
}

#[test]
fn v3_output_descriptor_validation_and_failure_codes() {
    let shader = r#"
        output rgba8;
        shader { r = r; }
    "#;
    let wasm = compile(shader, "[]", "[]");
    let source = [1u8, 2, 3, 4];

    let mut bad_version = Harness::new(&wasm);
    let options = RunOptions {
        context_version: 1,
        ..RunOptions::default()
    };
    let out = bad_version.run_custom(1, 1, &source, &[], &ContextInput::default(), &[], &options);
    assert_eq!(out.status, 1);
    assert_eq!((out.out_ptr, out.out_len, out.width, out.height), (0, 0, 0, 0));
    assert_eq!((out.format, out.bounds_x, out.bounds_y, out.color_space, out.reserved), (0, 0, 0, 0, 0));

    let mut bad_flags = Harness::new(&wasm);
    let options = RunOptions {
        context_flags: 1,
        ..RunOptions::default()
    };
    let out = bad_flags.run_custom(1, 1, &source, &[], &ContextInput::default(), &[], &options);
    assert_eq!(out.status, 1);

    let mut bad_format = Harness::new(&wasm);
    let options = RunOptions {
        source_format: 1,
        ..RunOptions::default()
    };
    let out = bad_format.run_custom(1, 1, &source, &[], &ContextInput::default(), &[], &options);
    assert_eq!(out.status, 1);

    let mut bad_source_flags = Harness::new(&wasm);
    let options = RunOptions {
        source_flags: 0,
        ..RunOptions::default()
    };
    let out = bad_source_flags.run_custom(1, 1, &source, &[], &ContextInput::default(), &[], &options);
    assert_eq!(out.status, 1);

    let mut bad_len = Harness::new(&wasm);
    let options = RunOptions {
        source_len_override: Some(3),
        ..RunOptions::default()
    };
    let out = bad_len.run_custom(1, 1, &source, &[], &ContextInput::default(), &[], &options);
    assert_eq!(out.status, 1);

    // Output allocation failure returns status 2.
    let mut alloc_fail = Harness::new(&wasm);
    let options = RunOptions {
        source_len_override: Some(2_147_483_648),
        allow_short_source: true,
        ..RunOptions::default()
    };
    let out = alloc_fail.run_custom(
        32768,
        16384,
        &source,
        &[],
        &ContextInput::default(),
        &[],
        &options,
    );
    assert_eq!(out.status, 2);
    assert_eq!((out.out_ptr, out.out_len, out.format, out.color_space), (0, 0, 0, 0));

    // Invalid DSL diagnostics carry file, line, and column.
    let metadata = parse_metadata(&metadata_json("[]", "[]")).unwrap();
    let error = compile_v3("shader {\n  r = unknown;\n}", &metadata).unwrap_err();
    assert_eq!(error.code, "invalid_dsl");
    assert_eq!(error.file.as_deref(), Some("effect.ncut"));
    assert_eq!(error.line, Some(2));
    assert_eq!(error.column, Some(7));
}

#[test]
fn v3_allocator_exports_filter_bounds_and_reuse() {
    let source = r#"
        buffer scratch[4];
        output rgba8;
        pass tmp : rgba32f { r = r; }
        shader { r = pass_r("tmp", 0.0, 0.0, 0.0, 0.0); }
    "#;
    let wasm = compile(source, "[]", "[]");
    let mut harness = Harness::new(&wasm);
    let first = harness.alloc.call(&mut harness.store, 16).unwrap();
    let second = harness.alloc.call(&mut harness.store, 32).unwrap();
    assert!(second > first);
    assert!(first >= 8 + 64 + 16, "heap starts after buffers");
    harness.dealloc.call(&mut harness.store, (first, 16)).unwrap();
    harness.dealloc.call(&mut harness.store, (second, 32)).unwrap();
    let reused = harness.alloc.call(&mut harness.store, 16).unwrap();
    assert_eq!(reused, first);
    harness.dealloc.call(&mut harness.store, (reused, 16)).unwrap();

    let input = [10u8, 20, 30, 255];
    let out = harness.run(1, 1, &input, &[], &ContextInput::default(), &[]);
    assert_eq!(out.status, 0);
    assert_eq!(out.bytes, vec![10, 20, 30, 255]);
    let after = harness.alloc.call(&mut harness.store, 16).unwrap();
    assert_eq!(after, first, "pass and output allocations do not leak");
    harness.dealloc.call(&mut harness.store, (after, 16)).unwrap();
    let _ = ParamKind::Float;
}

fn metadata_with_output(
    params_json: &str,
    inputs_json: &str,
    formats_json: &str,
    dimensions: &str,
) -> EffectMetadata {
    let raw = format!(
        r#"{{"schema":"ninocut.plugin/v3","id":"com.example.customout","name":"Test","type":"effect","effect":{{"name":"Test","media":"image","params":{params_json},"inputs":{inputs_json},"output":{{"formats":{formats_json},"dimensions":"{dimensions}"}}}}}}"#
    );
    parse_metadata(&raw).unwrap()
}

fn compile_with_output(
    source: &str,
    params_json: &str,
    inputs_json: &str,
    formats_json: &str,
    dimensions: &str,
) -> Vec<u8> {
    let metadata = metadata_with_output(params_json, inputs_json, formats_json, dimensions);
    compile_v3(source, &metadata).unwrap().wasm
}

#[test]
fn v3_output_custom_dimensions_scaling_and_rgba8() {
    let params_json = format!(
        "[{}]",
        float_param("scale", 2.0)
    );
    let source = r#"
        output {
          format = rgba8;
          width = width * param("scale");
          height = height * 2.0;
        }
        shader { r = r; }
    "#;
    let wasm = compile_with_output(
        source,
        &params_json,
        "[]",
        r#"["rgba8"]"#,
        "custom",
    );
    let mut harness = Harness::new(&wasm);
    let input = [10u8, 20, 30, 40, 200, 150, 100, 50];
    let out = harness.run(2, 1, &input, &[], &ContextInput::default(), &[]);
    assert_eq!(out.status, 0);
    assert_eq!(out.width, 4);
    assert_eq!(out.height, 2);
    assert_eq!(out.out_len, 32);
    assert_eq!(out.format, 0);
    assert_eq!(out.color_space, 0);
    assert_eq!((out.bounds_x, out.bounds_y), (0, 0));
    assert_eq!(
        out.bytes,
        vec![
            10, 20, 30, 40, 200, 150, 100, 50, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
            0, 0, 0, 0, 0, 0, 0, 0, 0
        ]
    );

    let scale3 = blob_f32(&[3.0]);
    let scaled = harness.run(2, 1, &input, &scale3, &ContextInput::default(), &[]);
    assert_eq!(scaled.status, 0);
    assert_eq!(scaled.width, 6);
    assert_eq!(scaled.height, 2);
    assert_eq!(scaled.out_len, 48);
    assert_eq!(
        &scaled.bytes[..8],
        &[10u8, 20, 30, 40, 200, 150, 100, 50][..]
    );
    assert!(scaled.bytes[8..].iter().all(|byte| *byte == 0));
}

#[test]
fn v3_output_origin_offsets_and_rgba32f_initialization() {
    let source = r#"
        output {
          format = rgba32f;
          width = 4.0;
          height = 3.0;
          offset_x = -1.0;
          offset_y = 1.0;
        }
        shader { r = r; g = g; b = b; a = a; }
    "#;
    let wasm = compile_with_output(source, "[]", "[]", r#"["rgba32f"]"#, "custom");
    let input = [
        255u8, 0, 0, 255, 0, 255, 0, 255, 0, 0, 255, 255, 128, 128, 128, 255, 64, 32, 16, 255,
        0, 0, 0, 128,
    ];
    let mut harness = Harness::new(&wasm);
    let out = harness.run(3, 2, &input, &[], &ContextInput::default(), &[]);
    assert_eq!(out.status, 0);
    assert_eq!(out.width, 4);
    assert_eq!(out.height, 3);
    assert_eq!(out.out_len, 192);
    assert_eq!(out.format, 1);
    assert_eq!(out.color_space, 1);
    assert_eq!((out.bounds_x, out.bounds_y), (-1, 1));
    let pixels = out.floats();
    assert_eq!(pixels.len(), 12);
    for pixel in &pixels[..4] {
        assert_eq!(*pixel, [0.0, 0.0, 0.0, 0.0]);
    }
    approx(pixels[4][0], 0.0, 1e-6, "y1 x0 r");
    approx(pixels[4][1], 1.0, 1e-6, "y1 x0 g");
    approx(pixels[4][2], 0.0, 1e-6, "y1 x0 b");
    approx(pixels[4][3], 1.0, 1e-6, "y1 x0 a");
    approx(pixels[5][0], 0.0, 1e-6, "y1 x1 r");
    approx(pixels[5][1], 0.0, 1e-6, "y1 x1 g");
    approx(pixels[5][2], 1.0, 1e-6, "y1 x1 b");
    approx(pixels[5][3], 1.0, 1e-6, "y1 x1 a");
    assert_eq!(pixels[6], [0.0, 0.0, 0.0, 0.0]);
    assert_eq!(pixels[7], [0.0, 0.0, 0.0, 0.0]);
    approx(pixels[8][0], 64.0 / 255.0, 1e-6, "y2 x0 r");
    approx(pixels[8][1], 32.0 / 255.0, 1e-6, "y2 x0 g");
    approx(pixels[8][2], 16.0 / 255.0, 1e-6, "y2 x0 b");
    approx(pixels[8][3], 1.0, 1e-6, "y2 x0 a");
    approx(pixels[9][0], 0.0, 1e-6, "y2 x1 r");
    approx(pixels[9][1], 0.0, 1e-6, "y2 x1 g");
    approx(pixels[9][2], 0.0, 1e-6, "y2 x1 b");
    approx(pixels[9][3], 128.0 / 255.0, 1e-6, "y2 x1 a");
    assert_eq!(pixels[10], [0.0, 0.0, 0.0, 0.0]);
    assert_eq!(pixels[11], [0.0, 0.0, 0.0, 0.0]);

    let builtins = r#"
        output {
          format = rgba32f;
          width = 2.0;
          height = 1.0;
          offset_x = 3.0;
          offset_y = -4.0;
        }
        shader {
          r = out_width;
          g = out_height;
          b = origin_x;
          a = origin_y;
        }
    "#;
    let wasm_builtins =
        compile_with_output(builtins, "[]", "[]", r#"["rgba32f"]"#, "custom");
    let mut builtins_harness = Harness::new(&wasm_builtins);
    let builtins_out =
        builtins_harness.run(1, 1, &[1u8, 2, 3, 4], &[], &ContextInput::default(), &[]);
    assert_eq!(builtins_out.status, 0);
    assert_eq!((builtins_out.width, builtins_out.height), (2, 1));
    assert_eq!((builtins_out.bounds_x, builtins_out.bounds_y), (3, -4));
    for pixel in builtins_out.floats() {
        assert_eq!(pixel, [2.0, 1.0, 3.0, -4.0]);
    }
}

#[test]
fn v3_output_sample_input_and_pass_coordinate_mapping() {
    let inputs = r#"[{"name":"img","role":"image","required":true}]"#;
    let source = r#"
        output {
          format = rgba32f;
          width = 3.0;
          height = 1.0;
          offset_x = 1.0;
          offset_y = 0.0;
        }
        pass base : rgba32f {
          r = r + 0.1;
          g = g + 0.2;
          b = b + 0.3;
          a = a + 0.4;
        }
        shader {
          r = pass_r("base", 0.0, 0.0, 0.0, 0.0);
          g = sample_r(0.0, 0.0);
          b = input_r("img", x, 0.0, 0.0, 0.0);
          a = pass_r("base", 1.0, 0.0, 0.0, 0.0);
        }
    "#;
    let wasm = compile_with_output(source, "[]", inputs, r#"["rgba32f"]"#, "custom");
    let mut harness = Harness::new(&wasm);
    let input = [100u8, 0, 0, 255, 200, 0, 0, 255];
    let img = [20u8, 0, 0, 255, 240, 0, 0, 255];
    let extra = ExtraInput::image(&img, 2, 1, 1);
    let out = harness.run(2, 1, &input, &[], &ContextInput::default(), &[extra]);
    assert_eq!(out.status, 0);
    assert_eq!((out.width, out.height), (3, 1));
    assert_eq!((out.bounds_x, out.bounds_y), (1, 0));
    let pixels = out.floats();
    assert_eq!(pixels.len(), 3);
    approx(pixels[0][0], 0.1, 1e-5, "x0 base init oob");
    approx(pixels[0][1], 100.0 / 255.0, 1e-5, "x0 sample origin clamp");
    approx(pixels[0][2], 20.0 / 255.0, 1e-5, "x0 named input absolute");
    approx(
        pixels[0][3],
        100.0 / 255.0 + 0.1,
        1e-5,
        "x0 pass dx relative output",
    );
    approx(pixels[1][0], 100.0 / 255.0 + 0.1, 1e-5, "x1 base");
    approx(pixels[1][1], 100.0 / 255.0, 1e-5, "x1 sample");
    approx(pixels[1][2], 240.0 / 255.0, 1e-5, "x1 named input absolute");
    approx(
        pixels[1][3],
        200.0 / 255.0 + 0.1,
        1e-5,
        "x1 pass dx relative output",
    );
    approx(pixels[2][0], 200.0 / 255.0 + 0.1, 1e-5, "x2 base");
    approx(pixels[2][1], 200.0 / 255.0, 1e-5, "x2 sample");
    approx(pixels[2][2], 240.0 / 255.0, 1e-5, "x2 named input clamp");
    approx(
        pixels[2][3],
        200.0 / 255.0 + 0.1,
        1e-5,
        "x2 pass dx clamp",
    );
}

#[test]
fn v3_output_temporal_samples_use_origin_offset() {
    let inputs = r#"[{"name":"prev","role":"previous_frame"},{"name":"next","role":"next_frame"}]"#;
    let source = r#"
        output {
          format = rgba32f;
          width = 3.0;
          height = 1.0;
          offset_x = 1.0;
          offset_y = 0.0;
        }
        shader {
          r = prev_r(0.0, 0.0);
          g = next_g(0.0, 0.0);
          b = prev_r(-1.0, 0.0);
          a = next_g(1.0, 0.0);
        }
    "#;
    let wasm = compile_with_output(source, "[]", inputs, r#"["rgba32f"]"#, "custom");
    let mut harness = Harness::new(&wasm);
    let prev = ExtraInput::image(&[100u8, 0, 0, 255, 200, 0, 0, 255], 2, 1, 5);
    let next = ExtraInput::image(&[0u8, 90, 0, 255, 0, 180, 0, 255], 2, 1, 6);
    let out = harness.run(
        1,
        1,
        &[0u8, 0, 0, 255],
        &[],
        &ContextInput::default(),
        &[prev, next],
    );
    assert_eq!(out.status, 0);
    assert_eq!((out.bounds_x, out.bounds_y), (1, 0));
    let pixels = out.floats();
    approx(pixels[0][0], 100.0 / 255.0, 1e-5, "temporal x0 prev clamp");
    approx(pixels[0][1], 90.0 / 255.0, 1e-5, "temporal x0 next clamp");
    approx(pixels[0][2], 100.0 / 255.0, 1e-5, "temporal x0 dx");
    approx(pixels[0][3], 90.0 / 255.0, 1e-5, "temporal x0 next dx");
    approx(pixels[1][0], 100.0 / 255.0, 1e-5, "temporal x1 prev");
    approx(pixels[1][1], 90.0 / 255.0, 1e-5, "temporal x1 next");
    approx(pixels[1][2], 100.0 / 255.0, 1e-5, "temporal x1 prev dx");
    approx(pixels[1][3], 180.0 / 255.0, 1e-5, "temporal x1 next dx");
    approx(pixels[2][0], 200.0 / 255.0, 1e-5, "temporal x2 prev");
    approx(pixels[2][1], 180.0 / 255.0, 1e-5, "temporal x2 next");
    approx(pixels[2][2], 100.0 / 255.0, 1e-5, "temporal x2 prev dx");
    approx(pixels[2][3], 180.0 / 255.0, 1e-5, "temporal x2 next dx");
}

#[test]
fn v3_output_invalid_dimensions_overflow_and_rounding() {
    let formats = r#"["rgba8"]"#;
    let source = [0u8, 0, 0, 255];
    let cases = [
        ("output { width = 0.0; } shader { r = r; }", 1u32),
        ("output { width = -3.0; } shader { r = r; }", 1),
        ("output { width = 1.0 / 0.0; } shader { r = r; }", 1),
        ("output { height = 0.0 / 0.0; } shader { r = r; }", 1),
        ("output { offset_x = 0.0 / 0.0; } shader { r = r; }", 1),
        ("output { width = 3000000000.0; } shader { r = r; }", 1),
        ("output { offset_x = 3000000000.0; } shader { r = r; }", 1),
        (
            "output { width = 2000000000.0; height = 2000000000.0; } shader { r = r; }",
            1,
        ),
        (
            "output { width = 100000.0; height = 100000.0; } shader { r = r; }",
            2,
        ),
        ("output { width = 0.4; } shader { r = r; }", 1),
    ];
    for (program, expected_status) in cases {
        let wasm = compile_with_output(program, "[]", "[]", formats, "custom");
        let mut harness = Harness::new(&wasm);
        let out = harness.run(1, 1, &source, &[], &ContextInput::default(), &[]);
        assert_eq!(
            out.status, expected_status,
            "program {program} expected status {expected_status}"
        );
        assert_eq!(
            (out.out_ptr, out.out_len, out.width, out.height, out.format, out.bounds_x, out.bounds_y, out.color_space, out.reserved),
            (0, 0, 0, 0, 0, 0, 0, 0, 0),
            "failure descriptor must be cleared for {program}"
        );
    }

    let rounded = r#"
        output {
          format = rgba8;
          width = 3.6;
          height = 2.4;
          offset_x = 1.6;
          offset_y = -1.6;
        }
        shader { r = 0.5; g = 0.25; b = 0.75; a = 1.0; }
    "#;
    let wasm = compile_with_output(rounded, "[]", "[]", formats, "custom");
    let mut harness = Harness::new(&wasm);
    let out = harness.run(1, 1, &source, &[], &ContextInput::default(), &[]);
    assert_eq!(out.status, 0);
    assert_eq!((out.width, out.height), (4, 2));
    assert_eq!(out.out_len, 32);
    assert_eq!((out.bounds_x, out.bounds_y), (2, -2));
    assert_eq!(&out.bytes[..4], &[128u8, 64, 191, 255][..]);

    let half = "output { width = 0.5; } shader { r = r; }";
    let wasm_half = compile_with_output(half, "[]", "[]", formats, "custom");
    let mut half_harness = Harness::new(&wasm_half);
    let half_out = half_harness.run(1, 1, &source, &[], &ContextInput::default(), &[]);
    assert_eq!(half_out.status, 0);
    assert_eq!((half_out.width, half_out.height), (1, 1));
}

#[test]
fn v3_output_manifest_and_expression_validation() {
    let same = metadata_with_output("[]", "[]", r#"["rgba8","rgba32f"]"#, "same");
    for program in [
        "output { width = width * 2.0; } shader { r = r; }",
        "output { offset_x = 1.0; } shader { r = r; }",
        "output { offset_y = -2.0; } shader { r = r; }",
        "output { height = height + 1.0; } shader { r = r; }",
    ] {
        let error = compile_v3(program, &same).unwrap_err();
        assert_eq!(error.code, "invalid_dsl");
        assert!(
            error.message.contains("dimensions") && error.message.contains("custom"),
            "message: {}",
            error.message
        );
    }
    let default_block = r#"
        output {
          format = rgba8;
          width = width;
          height = height;
          offset_x = 0.0;
          offset_y = -0.0;
        }
        shader { r = r; }
    "#;
    let wasm = compile_v3(default_block, &same).unwrap().wasm;
    let mut harness = Harness::new(&wasm);
    let input = [10u8, 20, 30, 40, 50, 60, 70, 80];
    let out = harness.run(2, 1, &input, &[], &ContextInput::default(), &[]);
    assert_eq!(out.status, 0);
    assert_eq!((out.width, out.height), (2, 1));
    assert_eq!((out.bounds_x, out.bounds_y), (0, 0));
    assert_eq!(out.bytes, input.to_vec());

    let custom_rgba8 = metadata_with_output("[]", "[]", r#"["rgba8"]"#, "custom");
    let error = compile_v3(
        "output { format = rgba32f; width = width * 2.0; } shader { r = r; }",
        &custom_rgba8,
    )
    .unwrap_err();
    assert_eq!(error.code, "invalid_dsl");
    assert!(
        error.message.contains("rgba32f") && error.message.contains("formats"),
        "message: {}",
        error.message
    );
    let error = compile_v3("output rgba32f; shader { r = r; }", &custom_rgba8).unwrap_err();
    assert_eq!(error.code, "invalid_dsl");
    assert!(error.message.contains("rgba32f"), "message: {}", error.message);

    let custom_rgba32f = metadata_with_output("[]", "[]", r#"["rgba32f"]"#, "custom");
    let error = compile_v3(
        "output { width = width * 2.0; } shader { r = r; }",
        &custom_rgba32f,
    )
    .unwrap_err();
    assert_eq!(error.code, "invalid_dsl");
    assert!(error.message.contains("rgba8"), "message: {}", error.message);

    let legacy = compile_v3("output rgba8; shader { r = r; }", &custom_rgba8)
        .unwrap()
        .wasm;
    let mut legacy_harness = Harness::new(&legacy);
    let legacy_out = legacy_harness.run(2, 1, &input, &[], &ContextInput::default(), &[]);
    assert_eq!(legacy_out.status, 0);
    assert_eq!((legacy_out.width, legacy_out.height), (2, 1));
    assert_eq!((legacy_out.bounds_x, legacy_out.bounds_y), (0, 0));
    assert_eq!(legacy_out.bytes, input.to_vec());

    for (program, needle) in [
        (
            "output { width = x + 1.0; } shader { r = r; }",
            "`x`",
        ),
        (
            "output { height = r; } shader { r = r; }",
            "channel variable",
        ),
        (
            "output { width = out_width; } shader { r = r; }",
            "out_width",
        ),
        (
            "output { width = sample_r(0.0, 0.0); } shader { r = r; }",
            "sample_r",
        ),
        (
            "output { width = input_r(\"source\", 0.0, 0.0, 0.0, 0.0); } shader { r = r; }",
            "input_r",
        ),
        (
            "pass a { r = r; } output { width = pass_r(\"a\", 0.0, 0.0, 0.0, 0.0); } shader { r = r; }",
            "pass_r",
        ),
        (
            "buffer tmp[4]; output { width = tmp[0]; } shader { r = r; }",
            "buffer",
        ),
        (
            "fn bad(a) = x + a; output { width = bad(width); } shader { r = r; }",
            "bad",
        ),
        (
            "output { width = width > 1.0; } shader { r = r; }",
            "must be a float",
        ),
        (
            "output { foo = 1.0; } shader { r = r; }",
            "unknown",
        ),
        (
            "output { width = 1.0; width = 2.0; } shader { r = r; }",
            "duplicate",
        ),
    ] {
        let error = compile_v3(program, &custom_rgba8).unwrap_err();
        assert_eq!(error.code, "invalid_dsl", "program {program}");
        assert!(
            error.message.contains(needle) && error.message.contains("output"),
            "program {program}: message {} missing {needle}",
            error.message
        );
    }

    let params_json = r#"[{"name":"mode","type":"enum","default":"big","options":["small","big"]}]"#;
    let expression_program = r#"
        fn double(a) = a * 2.0;
        output {
          format = rgba8;
          width = (frame == 0.0 && param_enum_is("mode", "big")) ? double(width) : width;
          height = height + (time * 0.0) + (fps * 0.0) + (duration * 0.0);
        }
        shader { r = r; }
    "#;
    let wasm = compile_with_output(
        expression_program,
        params_json,
        "[]",
        r#"["rgba8"]"#,
        "custom",
    );
    let mut harness = Harness::new(&wasm);
    let out_frame0 = harness.run(2, 1, &input, &[], &ContextInput::default(), &[]);
    assert_eq!(out_frame0.status, 0);
    assert_eq!((out_frame0.width, out_frame0.height), (4, 1));
    let mut frame1 = ContextInput::default();
    frame1.frame_index = 1;
    let out_frame1 = harness.run(2, 1, &input, &[], &frame1, &[]);
    assert_eq!(out_frame1.status, 0);
    assert_eq!((out_frame1.width, out_frame1.height), (2, 1));
}