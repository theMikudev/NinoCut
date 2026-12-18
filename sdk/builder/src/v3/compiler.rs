//! WAT generation for the v3 effect DSL (`ninocut.effect/v2` and
//! `ninocut.audio-effect/v1`).

use std::fmt::Write as _;

use super::ast::PassFormat;
use super::parser::parse_program;
use super::typecheck::{
    typecheck, typecheck_audio, BuiltinFn, InputRef, ParamLoad, TypedAudioProgram, TypedBuffer,
    TypedExpr, TypedExprKind, TypedFunction, TypedOutputDecl, TypedProgram, TypedStmt, TypedState,
    TypedTarget, VType, VarRef,
};
use super::wat_helpers::{AUDIO_WAT, CORE_WAT, MATH_WAT, RUNTIME_WAT};
use crate::compiler::CompiledShader;
use crate::dsl::DslError;
use crate::error::BuildError;
use crate::metadata::EffectMetadata;

const RESERVED_BYTES: usize = 64;

fn dsl_error(error: DslError) -> BuildError {
    BuildError::at(
        "invalid_dsl",
        "effect.ncut",
        Some(error.line),
        Some(error.column),
        error.message,
    )
}

/// Parses, type-checks, and compiles DSL v3 source into a `ninocut.effect/v2`
/// module for image manifests or a `ninocut.audio-effect/v1` module for audio
/// manifests.
pub fn compile_v3(source: &str, metadata: &EffectMetadata) -> Result<CompiledShader, BuildError> {
    if metadata.media.is_audio() {
        return compile_audio_v3(source, metadata);
    }
    let program = parse_program(source).map_err(dsl_error)?;
    let typed = typecheck(&program, metadata).map_err(dsl_error)?;
    let mut compiler = Compiler::new(&typed, metadata);
    let wat = compiler.generate();
    compile_wat(wat, typed.total_statements, typed.total_locals)
}

/// Parses, type-checks, and compiles an audio DSL v3 source into a
/// `ninocut.audio-effect/v1` module.
pub fn compile_audio_v3(source: &str, metadata: &EffectMetadata) -> Result<CompiledShader, BuildError> {
    let program = parse_program(source).map_err(dsl_error)?;
    let typed = typecheck_audio(&program, metadata).map_err(dsl_error)?;
    let mut compiler = Compiler::new_audio(&typed, metadata);
    let wat = compiler.generate();
    compile_wat(wat, typed.total_statements, typed.total_locals)
}

fn compile_wat(wat: String, statements: usize, locals: usize) -> Result<CompiledShader, BuildError> {
    let wasm = wat::parse_str(&wat).map_err(|error| {
        BuildError::at(
            "compile_error",
            "effect.ncut",
            None,
            None,
            format!("internal compiler error: generated WebAssembly is invalid: {error}"),
        )
    })?;
    Ok(CompiledShader {
        wat,
        wasm,
        statements,
        locals,
    })
}

fn align8(value: usize) -> usize {
    (value + 7) & !7
}

fn f32_literal(value: f32) -> String {
    if value == 0.0 {
        if value.is_sign_negative() {
            "-0.0".to_string()
        } else {
            "0.0".to_string()
        }
    } else {
        format!("{value:?}")
    }
}

fn channel_global(channel: u8) -> &'static str {
    match channel {
        0 => "$cur_r",
        1 => "$cur_g",
        2 => "$cur_b",
        _ => "$cur_a",
    }
}

fn format_bytes_per_pixel(format: PassFormat) -> usize {
    match format {
        PassFormat::Rgba8 => 4,
        PassFormat::Rgba32f => 16,
    }
}

fn format_code(format: PassFormat) -> i32 {
    match format {
        PassFormat::Rgba8 => 0,
        PassFormat::Rgba32f => 1,
    }
}

struct BufferLayout {
    base: usize,
    size: usize,
}

struct Layout {
    states: Vec<BufferLayout>,
    state_bytes: usize,
    buffers: Vec<BufferLayout>,
    buffer_bytes_end: usize,
    defaults_base: usize,
    heap_start: usize,
    default_bytes: Vec<u8>,
    param_offsets: Vec<usize>,
    param_sizes: Vec<usize>,
}

impl Layout {
    fn new(program: &TypedProgram, metadata: &EffectMetadata) -> Self {
        Self::from_decls(&program.buffers, &program.states, metadata)
    }

    fn from_decls(
        buffers_decl: &[TypedBuffer],
        states_decl: &[TypedState],
        metadata: &EffectMetadata,
    ) -> Self {
        let mut states = Vec::with_capacity(states_decl.len());
        let mut state_bytes = 0usize;
        for state in states_decl {
            states.push(BufferLayout {
                base: state_bytes,
                size: state.size,
            });
            state_bytes += state.size * 4;
        }
        let mut buffers = Vec::with_capacity(buffers_decl.len());
        let mut cursor = RESERVED_BYTES;
        for buffer in buffers_decl {
            buffers.push(BufferLayout {
                base: cursor,
                size: buffer.size,
            });
            cursor += buffer.size * 4;
        }
        let buffer_bytes_end = cursor;
        let defaults_base = align8(buffer_bytes_end);
        let default_bytes = metadata.default_params_bytes();
        let heap_start = align8(defaults_base + default_bytes.len());
        let mut param_offsets = Vec::with_capacity(metadata.params.len());
        let mut param_sizes = Vec::with_capacity(metadata.params.len());
        let mut offset = 0usize;
        for param in &metadata.params {
            let size = param.kind.encoded_size();
            param_offsets.push(offset);
            param_sizes.push(size);
            offset += size;
        }
        Self {
            states,
            state_bytes,
            buffers,
            buffer_bytes_end,
            defaults_base,
            heap_start,
            default_bytes,
            param_offsets,
            param_sizes,
        }
    }
}

fn wat_data_escape(bytes: &[u8]) -> String {
    let mut out = String::with_capacity(bytes.len() * 3);
    for byte in bytes {
        let _ = write!(out, "\\{byte:02x}");
    }
    out
}

#[derive(Clone, Copy)]
enum ProgramRef<'a> {
    Image(&'a TypedProgram),
    Audio(&'a TypedAudioProgram),
}

struct Compiler<'a> {
    program: ProgramRef<'a>,
    metadata: &'a EffectMetadata,
    layout: Layout,
    out: String,
    label_counter: usize,
}

impl<'a> Compiler<'a> {
    fn new(program: &'a TypedProgram, metadata: &'a EffectMetadata) -> Self {
        let layout = Layout::new(program, metadata);
        Self {
            program: ProgramRef::Image(program),
            metadata,
            layout,
            out: String::new(),
            label_counter: 0,
        }
    }

    fn new_audio(program: &'a TypedAudioProgram, metadata: &'a EffectMetadata) -> Self {
        let layout = Layout::from_decls(&program.buffers, &program.states, metadata);
        Self {
            program: ProgramRef::Audio(program),
            metadata,
            layout,
            out: String::new(),
            label_counter: 0,
        }
    }

    fn next_label(&mut self) -> usize {
        let label = self.label_counter;
        self.label_counter = self.label_counter.saturating_add(1);
        label
    }

    fn generate(&mut self) -> String {
        match self.program {
            ProgramRef::Image(program) => self.generate_image(program),
            ProgramRef::Audio(program) => self.generate_audio(program),
        }
    }

    fn emit_memory_and_data(&mut self, pages: usize) {
        self.out.push_str("(module\n");
        let _ = writeln!(self.out, "  (memory (export \"memory\") {pages})");
        if !self.layout.default_bytes.is_empty() {
            let _ = writeln!(
                self.out,
                "  (data (i32.const {}) \"{}\")",
                self.layout.defaults_base,
                wat_data_escape(&self.layout.default_bytes)
            );
        }
    }

    fn generate_image(&mut self, program: &'a TypedProgram) -> String {
        let minimum_bytes = self.layout.heap_start.max(65536);
        let pages = (minimum_bytes.saturating_add(65535)) / 65536;
        let pages = pages.max(1);
        self.emit_memory_and_data(pages);
        let heap_start = self.layout.heap_start;
        let _ = writeln!(self.out, "  (global $sp (mut i32) (i32.const {heap_start}))");
        self.out.push_str("  (global $top (mut i32) (i32.const 0))\n");
        self.out.push_str("  (global $ctx (mut i32) (i32.const 0))\n");
        self.out.push_str("  (global $width (mut i32) (i32.const 0))\n");
        self.out.push_str("  (global $height (mut i32) (i32.const 0))\n");
        self.out.push_str("  (global $out_w (mut i32) (i32.const 0))\n");
        self.out.push_str("  (global $out_h (mut i32) (i32.const 0))\n");
        self.out.push_str("  (global $origin_x (mut i32) (i32.const 0))\n");
        self.out.push_str("  (global $origin_y (mut i32) (i32.const 0))\n");
        self.out.push_str("  (global $src_ptr (mut i32) (i32.const 0))\n");
        self.out.push_str("  (global $src_w (mut i32) (i32.const 0))\n");
        self.out.push_str("  (global $src_h (mut i32) (i32.const 0))\n");
        self.out.push_str("  (global $params_ptr (mut i32) (i32.const 0))\n");
        self.out.push_str("  (global $params_len (mut i32) (i32.const 0))\n");
        self.out.push_str("  (global $inputs_ptr (mut i32) (i32.const 0))\n");
        self.out.push_str("  (global $input_count (mut i32) (i32.const 0))\n");
        self.out.push_str("  (global $state_ptr (mut i32) (i32.const 0))\n");
        self.out.push_str("  (global $state_len (mut i32) (i32.const 0))\n");
        self.out.push_str("  (global $x (mut i32) (i32.const 0))\n");
        self.out.push_str("  (global $y (mut i32) (i32.const 0))\n");
        for channel in ["$cur_r", "$cur_g", "$cur_b", "$cur_a"] {
            let _ = writeln!(self.out, "  (global {channel} (mut f32) (f32.const 0))");
        }
        let intermediate = program.passes.len().saturating_sub(1);
        for pass in 0..intermediate {
            let _ = writeln!(
                self.out,
                "  (global $pass{pass}_ptr (mut i32) (i32.const 0))"
            );
            let _ = writeln!(
                self.out,
                "  (global $pass{pass}_fmt (mut i32) (i32.const 0))"
            );
        }
        self.emit_allocator(heap_start);
        self.out.push_str(CORE_WAT);
        self.out.push_str(MATH_WAT);
        self.out.push_str(RUNTIME_WAT);
        let functions = program.functions.clone();
        self.emit_user_functions(&functions);
        self.emit_process_image(program);
        self.out.push_str(")\n");
        std::mem::take(&mut self.out)
    }

    fn generate_audio(&mut self, program: &'a TypedAudioProgram) -> String {
        let minimum_bytes = self.layout.heap_start.max(65536);
        let pages = (minimum_bytes.saturating_add(65535)) / 65536;
        let pages = pages.max(1);
        self.emit_memory_and_data(pages);
        let heap_start = self.layout.heap_start;
        let _ = writeln!(self.out, "  (global $sp (mut i32) (i32.const {heap_start}))");
        self.out.push_str("  (global $top (mut i32) (i32.const 0))\n");
        self.out.push_str("  (global $ctx (mut i32) (i32.const 0))\n");
        self.out.push_str("  (global $params_ptr (mut i32) (i32.const 0))\n");
        self.out.push_str("  (global $params_len (mut i32) (i32.const 0))\n");
        self.out.push_str("  (global $inputs_ptr (mut i32) (i32.const 0))\n");
        self.out.push_str("  (global $input_count (mut i32) (i32.const 0))\n");
        self.out.push_str("  (global $state_ptr (mut i32) (i32.const 0))\n");
        self.out.push_str("  (global $state_len (mut i32) (i32.const 0))\n");
        self.out.push_str("  (global $sample_rate (mut i32) (i32.const 0))\n");
        self.out.push_str("  (global $channels (mut i32) (i32.const 0))\n");
        self.out.push_str("  (global $frames (mut i32) (i32.const 0))\n");
        self.out.push_str("  (global $in_ptr (mut i32) (i32.const 0))\n");
        self.out.push_str("  (global $in_len (mut i32) (i32.const 0))\n");
        self.out.push_str("  (global $frame_idx (mut i32) (i32.const 0))\n");
        self.out.push_str("  (global $channel_idx (mut i32) (i32.const 0))\n");
        self.out.push_str("  (global $sample (mut f32) (f32.const 0))\n");
        self.out.push_str("  (global $out (mut f32) (f32.const 0))\n");
        self.emit_allocator(heap_start);
        self.out.push_str(CORE_WAT);
        self.out.push_str(MATH_WAT);
        self.out.push_str(RUNTIME_WAT);
        self.out.push_str(AUDIO_WAT);
        let functions = program.functions.clone();
        self.emit_user_functions(&functions);
        self.emit_process_audio(program);
        self.out.push_str(")\n");
        std::mem::take(&mut self.out)
    }

    fn emit_allocator(&mut self, heap_start: usize) {
        let min_ptr = heap_start + 8;
        let allocator = r#"  (func $alloc (export "alloc") (param $len i32) (result i32)
    (local $header i32)
    (local $ptr i32)
    (local $end i64)
    (local $pages i64)
    (local $current_pages i64)
    (local $grow i32)
    (block $done_pop
      (loop $pop
        (br_if $done_pop (i32.eqz (global.get $top)))
        (br_if $done_pop (i32.eqz (i32.load offset=4 (global.get $top))))
        (global.set $sp (global.get $top))
        (global.set $top (i32.load offset=0 (global.get $top)))
        (br $pop)
      )
    )
    (local.set $end
      (i64.add
        (i64.extend_i32_u (global.get $sp))
        (i64.add
          (i64.const 8)
          (i64.and
            (i64.add (i64.extend_i32_u (local.get $len)) (i64.const 7))
            (i64.const -8)))))
    (if (i64.gt_u (local.get $end) (i64.const 2147483640))
      (then (return (i32.const 0))))
    (local.set $current_pages (i64.extend_i32_u (memory.size)))
    (local.set $pages
      (i64.shr_u
        (i64.add (local.get $end) (i64.const 65535))
        (i64.const 16)))
    (if (i64.gt_u (local.get $pages) (local.get $current_pages))
      (then
        (local.set $grow
          (memory.grow
            (i32.wrap_i64
              (i64.sub (local.get $pages) (local.get $current_pages)))))
        (if (i32.eq (local.get $grow) (i32.const -1))
          (then (return (i32.const 0))))))
    (local.set $header (global.get $sp))
    (i32.store offset=0 (local.get $header) (global.get $top))
    (i32.store offset=4 (local.get $header) (i32.const 0))
    (local.set $ptr (i32.add (local.get $header) (i32.const 8)))
    (global.set $sp (i32.wrap_i64 (local.get $end)))
    (global.set $top (local.get $header))
    (local.get $ptr))
"#;
        let dealloc = r#"  (func $dealloc (export "dealloc") (param $ptr i32) (param $len i32)
    (local $header i32)
    (if (i32.lt_u (local.get $ptr) (i32.const MIN_PTR)) (then (return)))
    (if (i32.gt_u (local.get $ptr) (global.get $sp)) (then (return)))
    (local.set $header (i32.sub (local.get $ptr) (i32.const 8)))
    (if (i32.lt_u (local.get $header) (i32.const HEAP_START)) (then (return)))
    (if (i32.ge_u (local.get $header) (global.get $sp)) (then (return)))
    (i32.store offset=4 (local.get $header) (i32.const 1))
    (block $done_pop
      (loop $pop
        (br_if $done_pop (i32.eqz (global.get $top)))
        (br_if $done_pop (i32.eqz (i32.load offset=4 (global.get $top))))
        (global.set $sp (global.get $top))
        (global.set $top (i32.load offset=0 (global.get $top)))
        (br $pop)
      )
    ))
"#;
        self.out.push_str(allocator);
        self.out.push_str(
            &dealloc
                .replace("MIN_PTR", &min_ptr.to_string())
                .replace("HEAP_START", &heap_start.to_string()),
        );
    }

    fn emit_user_functions(&mut self, functions: &[TypedFunction]) {
        for (index, function) in functions.iter().enumerate() {
            let _ = write!(self.out, "  (func $uf{index}");
            for (param, _) in function.params.iter().enumerate() {
                let _ = write!(self.out, " (param $a{param} f32)");
            }
            let _ = write!(self.out, " (result {}) ", function.ret.wasm_type());
            self.emit_expr(&function.body, None);
            self.out.push_str(")\n");
        }
    }

    fn local_name(&self, pass: Option<usize>, id: usize) -> String {
        match pass {
            Some(pass) => format!("$l{pass}_{id}"),
            None => format!("$a{id}"),
        }
    }

    fn param_ptr_string(&self, param: usize, field_offset: usize, field_size: usize) -> String {
        let absolute = self.layout.param_offsets[param] + field_offset;
        let threshold = absolute + field_size;
        let default_address = self.layout.defaults_base + absolute;
        format!(
            "(if (result i32) (i32.ge_u (global.get $params_len) (i32.const {threshold})) (then (i32.add (global.get $params_ptr) (i32.const {absolute}))) (else (i32.const {default_address})))"
        )
    }

    fn complex_param_ptr_string(&self, param: usize) -> String {
        let size = self.layout.param_sizes[param];
        self.param_ptr_string(param, 0, size)
    }

    fn emit_expr(&mut self, expr: &TypedExpr, pass: Option<usize>) {
        match &expr.kind {
            TypedExprKind::Number(value) => {
                let _ = write!(self.out, "(f32.const {})", f32_literal(*value));
            }
            TypedExprKind::ReadVar(var) => match var {
                VarRef::Local(id) => {
                    let name = self.local_name(pass, *id);
                    let _ = write!(self.out, "(local.get {name})");
                }
                VarRef::Channel(channel) => {
                    let _ = write!(self.out, "(global.get {})", channel_global(*channel));
                }
                VarRef::X => {
                    self.out.push_str("(f32.convert_i32_u (global.get $x))");
                }
                VarRef::Y => {
                    self.out.push_str("(f32.convert_i32_u (global.get $y))");
                }
                VarRef::Width => {
                    self.out.push_str("(f32.convert_i32_u (global.get $width))");
                }
                VarRef::Height => {
                    self.out.push_str("(f32.convert_i32_u (global.get $height))");
                }
                VarRef::OutWidth => {
                    self.out.push_str("(f32.convert_i32_u (global.get $out_w))");
                }
                VarRef::OutHeight => {
                    self.out.push_str("(f32.convert_i32_u (global.get $out_h))");
                }
                VarRef::OriginX => {
                    self.out.push_str("(f32.convert_i32_s (global.get $origin_x))");
                }
                VarRef::OriginY => {
                    self.out.push_str("(f32.convert_i32_s (global.get $origin_y))");
                }
                VarRef::Frame => {
                    self.out
                        .push_str("(f32.convert_i64_u (i64.load offset=16 (global.get $ctx)))");
                }
                VarRef::Time => {
                    self.out
                        .push_str("(f32.demote_f64 (f64.load offset=24 (global.get $ctx)))");
                }
                VarRef::Duration => {
                    self.out
                        .push_str("(f32.demote_f64 (f64.load offset=32 (global.get $ctx)))");
                }
                VarRef::Fps => {
                    self.out.push_str("(if (result f32) (i32.eqz (i32.load offset=44 (global.get $ctx))) (then (f32.const 0)) (else (f32.div (f32.convert_i32_u (i32.load offset=40 (global.get $ctx))) (f32.convert_i32_u (i32.load offset=44 (global.get $ctx))))))");
                }
                VarRef::AudioSample => {
                    self.out.push_str("(global.get $sample)");
                }
                VarRef::AudioOut => {
                    self.out.push_str("(global.get $out)");
                }
                VarRef::AudioChannel => {
                    self.out
                        .push_str("(f32.convert_i32_u (global.get $channel_idx))");
                }
                VarRef::AudioChannels => {
                    self.out
                        .push_str("(f32.convert_i32_u (global.get $channels))");
                }
                VarRef::AudioIndex => {
                    self.out
                        .push_str("(f32.convert_i32_u (global.get $frame_idx))");
                }
                VarRef::AudioFrames => {
                    self.out
                        .push_str("(f32.convert_i32_u (global.get $frames))");
                }
                VarRef::AudioSampleRate => {
                    self.out
                        .push_str("(f32.convert_i32_u (global.get $sample_rate))");
                }
                VarRef::AudioTime => {
                    self.out.push_str("(f32.div (f32.convert_i32_u (global.get $frame_idx)) (f32.convert_i32_u (global.get $sample_rate)))");
                }
                VarRef::AudioDuration => {
                    self.out.push_str("(f32.div (f32.convert_i32_u (global.get $frames)) (f32.convert_i32_u (global.get $sample_rate)))");
                }
            },
            TypedExprKind::ParamField {
                param,
                field_offset,
                field_size,
                load,
            } => {
                let ptr = self.param_ptr_string(*param, *field_offset, *field_size);
                match load {
                    ParamLoad::F32 => {
                        let _ = write!(self.out, "(f32.load {ptr})");
                    }
                    ParamLoad::I32ToF32 => {
                        let _ = write!(self.out, "(f32.convert_i32_s (i32.load {ptr}))");
                    }
                    ParamLoad::U32ToF32 => {
                        let _ = write!(self.out, "(f32.convert_i32_u (i32.load {ptr}))");
                    }
                    ParamLoad::BoolF32 => {
                        let _ = write!(
                            self.out,
                            "(if (result f32) (i32.ne (i32.load {ptr}) (i32.const 0)) (then (f32.const 1)) (else (f32.const 0)))"
                        );
                    }
                    ParamLoad::Bool => {
                        let _ = write!(self.out, "(i32.ne (i32.load {ptr}) (i32.const 0))");
                    }
                }
            }
            TypedExprKind::ParamEnumIs {
                param,
                option_index,
            } => {
                let ptr = self.param_ptr_string(*param, 0, 4);
                let _ = write!(
                    self.out,
                    "(i32.eq (i32.load {ptr}) (i32.const {option_index}))"
                );
            }
            TypedExprKind::ParamCurveEval { param, t } => {
                let ptr = self.complex_param_ptr_string(*param);
                let _ = write!(self.out, "(call $curve_eval {ptr} ");
                self.emit_expr(t, pass);
                self.out.push(')');
            }
            TypedExprKind::ParamGradient { param, channel, t } => {
                let ptr = self.complex_param_ptr_string(*param);
                let _ = write!(
                    self.out,
                    "(call $gradient_channel {ptr} "
                );
                self.emit_expr(t, pass);
                let _ = write!(self.out, " (i32.const {channel}))");
            }
            TypedExprKind::ParamLut { param, channel, t } => {
                let ptr = self.complex_param_ptr_string(*param);
                self.out.push_str("(call $lut_channel ");
                self.out.push_str(&ptr);
                self.out.push(' ');
                self.emit_expr(t, pass);
                let _ = write!(self.out, " (i32.const {channel}))");
            }
            TypedExprKind::ParamMatrix { param, row, col } => {
                let ptr = self.complex_param_ptr_string(*param);
                let _ = write!(self.out, "(call $matrix_m {ptr} ");
                self.emit_expr(row, pass);
                self.out.push(' ');
                self.emit_expr(col, pass);
                self.out.push(')');
            }
            TypedExprKind::ParamPathCount { param } => {
                let ptr = self.complex_param_ptr_string(*param);
                let _ = write!(self.out, "(call $path_count {ptr})");
            }
            TypedExprKind::ParamPathCoord { param, axis, index } => {
                let ptr = self.complex_param_ptr_string(*param);
                let _ = write!(self.out, "(call $path_coord {ptr} ");
                self.emit_expr(index, pass);
                let _ = write!(self.out, " (i32.const {axis}))");
            }
            TypedExprKind::SampleLegacy { channel, dx, dy } => {
                self.out
                    .push_str("(call $sample_tex (global.get $src_ptr) (global.get $src_w) (global.get $src_h) (i32.const 0) (f32.add (f32.sub (f32.convert_i32_u (global.get $x)) (f32.convert_i32_s (global.get $origin_x))) ");
                self.emit_expr(dx, pass);
                self.out.push_str(") (f32.add (f32.sub (f32.convert_i32_u (global.get $y)) (f32.convert_i32_s (global.get $origin_y))) ");
                self.emit_expr(dy, pass);
                let _ = write!(
                    self.out,
                    ") (i32.const 0) (i32.const 0) (i32.const {channel}))"
                );
            }
            TypedExprKind::SampleInput {
                channel,
                input,
                x,
                y,
                filter,
                wrap,
            } => match input {
                InputRef::Source => {
                    self.out.push_str("(call $sample_tex (global.get $src_ptr) (global.get $src_w) (global.get $src_h) (i32.const 0) ");
                    self.emit_expr(x, pass);
                    self.out.push(' ');
                    self.emit_expr(y, pass);
                    self.out.push(' ');
                    self.emit_f32_to_i32(filter, pass);
                    self.out.push(' ');
                    self.emit_f32_to_i32(wrap, pass);
                    let _ = write!(self.out, " (i32.const {channel}))");
                }
                InputRef::Descriptor(desc) => {
                    let _ = write!(self.out, "(call $sample_desc (i32.const {desc}) ");
                    self.emit_expr(x, pass);
                    self.out.push(' ');
                    self.emit_expr(y, pass);
                    self.out.push(' ');
                    self.emit_f32_to_i32(filter, pass);
                    self.out.push(' ');
                    self.emit_f32_to_i32(wrap, pass);
                    let _ = write!(self.out, " (i32.const {channel}))");
                }
            },
            TypedExprKind::SampleTemporal {
                channel,
                desc_index,
                dx,
                dy,
            } => {
                let _ = write!(self.out, "(call $sample_desc (i32.const {desc_index}) (f32.add (f32.sub (f32.convert_i32_u (global.get $x)) (f32.convert_i32_s (global.get $origin_x))) ");
                self.emit_expr(dx, pass);
                self.out.push_str(") (f32.add (f32.sub (f32.convert_i32_u (global.get $y)) (f32.convert_i32_s (global.get $origin_y))) ");
                self.emit_expr(dy, pass);
                let _ = write!(
                    self.out,
                    ") (i32.const 0) (i32.const 0) (i32.const {channel}))"
                );
            }
            TypedExprKind::SamplePass {
                channel,
                pass: sampled_pass,
                dx,
                dy,
                filter,
                wrap,
            } => {
                let _ = write!(
                    self.out,
                    "(call $sample_tex (global.get $pass{sampled_pass}_ptr) (global.get $out_w) (global.get $out_h) (global.get $pass{sampled_pass}_fmt) (f32.add (f32.convert_i32_u (global.get $x)) "
                );
                self.emit_expr(dx, pass);
                self.out.push_str(") (f32.add (f32.convert_i32_u (global.get $y)) ");
                self.emit_expr(dy, pass);
                self.out.push_str(") ");
                self.emit_f32_to_i32(filter, pass);
                self.out.push(' ');
                self.emit_f32_to_i32(wrap, pass);
                let _ = write!(self.out, " (i32.const {channel}))");
            }
            TypedExprKind::InputAt { channel, frame } => {
                self.out.push_str("(call $input_at ");
                self.emit_expr(channel, pass);
                self.out.push(' ');
                self.emit_expr(frame, pass);
                self.out.push(')');
            }
            TypedExprKind::DataU8 { desc_index, index } => {
                let _ = write!(self.out, "(call $data_u8 (i32.const {desc_index}) ");
                self.emit_expr(index, pass);
                self.out.push(')');
            }
            TypedExprKind::DataF32 { desc_index, index } => {
                let _ = write!(self.out, "(call $data_f32 (i32.const {desc_index}) ");
                self.emit_expr(index, pass);
                self.out.push(')');
            }
            TypedExprKind::DataLen { desc_index } => {
                let _ = write!(self.out, "(call $data_len (i32.const {desc_index}))");
            }
            TypedExprKind::InputAvailable { input } => match input {
                InputRef::Source => self.out.push_str("(i32.const 1)"),
                InputRef::Descriptor(desc) => {
                    let _ = write!(self.out, "(call $input_available (i32.const {desc}))");
                }
            },
            TypedExprKind::InputWidth { input } => match input {
                InputRef::Source => {
                    self.out
                        .push_str("(f32.convert_i32_u (global.get $src_w))");
                }
                InputRef::Descriptor(desc) => {
                    let _ = write!(self.out, "(call $input_width (i32.const {desc}))");
                }
            },
            TypedExprKind::InputHeight { input } => match input {
                InputRef::Source => {
                    self.out
                        .push_str("(f32.convert_i32_u (global.get $src_h))");
                }
                InputRef::Descriptor(desc) => {
                    let _ = write!(self.out, "(call $input_height (i32.const {desc}))");
                }
            },
            TypedExprKind::BufferRead { buffer, index } => {
                let layout = &self.layout.buffers[*buffer];
                let _ = write!(
                    self.out,
                    "(call $buf_read (i32.const {}) (i32.const {}) ",
                    layout.base, layout.size
                );
                self.emit_expr(index, pass);
                self.out.push(')');
            }
            TypedExprKind::StateRead { state, index } => {
                let layout = &self.layout.states[*state];
                let _ = write!(
                    self.out,
                    "(call $buf_read (i32.add (global.get $state_ptr) (i32.const {})) (i32.const {}) ",
                    layout.base, layout.size
                );
                self.emit_expr(index, pass);
                self.out.push(')');
            }
            TypedExprKind::Math { func, args } => self.emit_math(*func, args, pass),
            TypedExprKind::UserCall { func, args } => {
                let _ = write!(self.out, "(call $uf{func}");
                for arg in args {
                    self.out.push(' ');
                    self.emit_expr(arg, pass);
                }
                self.out.push(')');
            }
            TypedExprKind::Unary { op, operand } => match op {
                super::ast::UnaryOp::Neg => {
                    self.out.push_str("(f32.neg ");
                    self.emit_expr(operand, pass);
                    self.out.push(')');
                }
                super::ast::UnaryOp::Not => {
                    self.out.push_str("(i32.eqz ");
                    self.emit_expr(operand, pass);
                    self.out.push(')');
                }
            },
            TypedExprKind::Binary { op, left, right } => {
                use super::ast::BinaryOp;
                match op {
                    BinaryOp::Rem => {
                        self.out.push_str("(call $rem ");
                        self.emit_expr(left, pass);
                        self.out.push(' ');
                        self.emit_expr(right, pass);
                        self.out.push(')');
                    }
                    BinaryOp::And | BinaryOp::Or => {
                        let instruction = if *op == BinaryOp::And {
                            "i32.and"
                        } else {
                            "i32.or"
                        };
                        let _ = write!(self.out, "({instruction} ");
                        self.emit_expr(left, pass);
                        self.out.push(' ');
                        self.emit_expr(right, pass);
                        self.out.push(')');
                    }
                    BinaryOp::Eq | BinaryOp::Ne => {
                        let base = if left.ty == VType::Float {
                            if *op == BinaryOp::Eq {
                                "f32.eq"
                            } else {
                                "f32.ne"
                            }
                        } else if *op == BinaryOp::Eq {
                            "i32.eq"
                        } else {
                            "i32.ne"
                        };
                        let _ = write!(self.out, "({base} ");
                        self.emit_expr(left, pass);
                        self.out.push(' ');
                        self.emit_expr(right, pass);
                        self.out.push(')');
                    }
                    _ => {
                        let instruction = match op {
                            BinaryOp::Add => "f32.add",
                            BinaryOp::Sub => "f32.sub",
                            BinaryOp::Mul => "f32.mul",
                            BinaryOp::Div => "f32.div",
                            BinaryOp::Lt => "f32.lt",
                            BinaryOp::Le => "f32.le",
                            BinaryOp::Gt => "f32.gt",
                            BinaryOp::Ge => "f32.ge",
                            _ => "f32.add",
                        };
                        let _ = write!(self.out, "({instruction} ");
                        self.emit_expr(left, pass);
                        self.out.push(' ');
                        self.emit_expr(right, pass);
                        self.out.push(')');
                    }
                }
            }
            TypedExprKind::Ternary {
                condition,
                then_expr,
                else_expr,
            } => {
                let ty = expr.ty.wasm_type();
                let _ = write!(self.out, "(if (result {ty}) ");
                self.emit_expr(condition, pass);
                self.out.push_str(" (then ");
                self.emit_expr(then_expr, pass);
                self.out.push_str(") (else ");
                self.emit_expr(else_expr, pass);
                self.out.push_str("))");
            }
        }
    }

    fn emit_f32_to_i32(&mut self, expr: &TypedExpr, pass: Option<usize>) {
        self.out.push_str("(i32.trunc_sat_f32_s ");
        self.emit_expr(expr, pass);
        self.out.push(')');
    }

    fn emit_instruction_call(&mut self, instruction: &str, args: &[TypedExpr], pass: Option<usize>) {
        let _ = write!(self.out, "({instruction}");
        for arg in args {
            self.out.push(' ');
            self.emit_expr(arg, pass);
        }
        self.out.push(')');
    }

    fn emit_math(&mut self, func: BuiltinFn, args: &[TypedExpr], pass: Option<usize>) {
        match func {
            BuiltinFn::Abs => self.emit_instruction_call("f32.abs", args, pass),
            BuiltinFn::Min => self.emit_instruction_call("f32.min", args, pass),
            BuiltinFn::Max => self.emit_instruction_call("f32.max", args, pass),
            BuiltinFn::Floor => self.emit_instruction_call("f32.floor", args, pass),
            BuiltinFn::Ceil => self.emit_instruction_call("f32.ceil", args, pass),
            BuiltinFn::Round => self.emit_instruction_call("f32.nearest", args, pass),
            BuiltinFn::Trunc => self.emit_instruction_call("f32.trunc", args, pass),
            BuiltinFn::Radians => {
                self.out.push_str("(f32.mul ");
                self.emit_expr(&args[0], pass);
                self.out.push_str(" (f32.const 0.017453292519943295))");
            }
            BuiltinFn::Degrees => {
                self.out.push_str("(f32.mul ");
                self.emit_expr(&args[0], pass);
                self.out.push_str(" (f32.const 57.29577951308232))");
            }
            BuiltinFn::Clamp => self.emit_instruction_call("call $m_clamp", args, pass),
            BuiltinFn::Mix => self.emit_instruction_call("call $m_mix", args, pass),
            BuiltinFn::Fract => self.emit_instruction_call("call $m_fract", args, pass),
            BuiltinFn::Sign => self.emit_instruction_call("call $m_sign", args, pass),
            BuiltinFn::Sqrt => self.emit_instruction_call("call $m_sqrt", args, pass),
            BuiltinFn::Pow => self.emit_instruction_call("call $m_pow", args, pass),
            BuiltinFn::Exp => self.emit_instruction_call("call $m_exp", args, pass),
            BuiltinFn::Exp2 => self.emit_instruction_call("call $m_exp2", args, pass),
            BuiltinFn::Log => self.emit_instruction_call("call $m_log", args, pass),
            BuiltinFn::Log2 => self.emit_instruction_call("call $m_log2", args, pass),
            BuiltinFn::Log10 => self.emit_instruction_call("call $m_log10", args, pass),
            BuiltinFn::Sin => self.emit_instruction_call("call $m_sin", args, pass),
            BuiltinFn::Cos => self.emit_instruction_call("call $m_cos", args, pass),
            BuiltinFn::Tan => self.emit_instruction_call("call $m_tan", args, pass),
            BuiltinFn::Asin => self.emit_instruction_call("call $m_asin", args, pass),
            BuiltinFn::Acos => self.emit_instruction_call("call $m_acos", args, pass),
            BuiltinFn::Atan => self.emit_instruction_call("call $m_atan", args, pass),
            BuiltinFn::Atan2 => self.emit_instruction_call("call $m_atan2", args, pass),
            BuiltinFn::Sinh => self.emit_instruction_call("call $m_sinh", args, pass),
            BuiltinFn::Cosh => self.emit_instruction_call("call $m_cosh", args, pass),
            BuiltinFn::Tanh => self.emit_instruction_call("call $m_tanh", args, pass),
            BuiltinFn::Hypot => self.emit_instruction_call("call $m_hypot", args, pass),
            BuiltinFn::Step => self.emit_instruction_call("call $m_step", args, pass),
            BuiltinFn::Smoothstep => self.emit_instruction_call("call $m_smoothstep", args, pass),
            BuiltinFn::Mod => self.emit_instruction_call("call $m_mod", args, pass),
            BuiltinFn::Hash1 => self.emit_instruction_call("call $hash1", args, pass),
            BuiltinFn::Hash2 => self.emit_instruction_call("call $hash2", args, pass),
            BuiltinFn::Hash3 => self.emit_instruction_call("call $hash3", args, pass),
            BuiltinFn::Noise1 => self.emit_instruction_call("call $noise1", args, pass),
            BuiltinFn::Noise2 => self.emit_instruction_call("call $noise2", args, pass),
            BuiltinFn::Noise3 => self.emit_instruction_call("call $noise3", args, pass),
            BuiltinFn::Fbm2 => self.emit_instruction_call("call $fbm2", args, pass),
            BuiltinFn::Fbm3 => self.emit_instruction_call("call $fbm3", args, pass),
            BuiltinFn::Worley2 => self.emit_instruction_call("call $worley2", args, pass),
        }
    }

    fn emit_stmt(&mut self, statement: &TypedStmt, pass: usize) {
        match statement {
            TypedStmt::Let { local, expr, .. } => {
                let name = self.local_name(Some(pass), *local);
                let _ = write!(self.out, "(local.set {name} ");
                self.emit_expr(expr, Some(pass));
                self.out.push_str(")\n");
            }
            TypedStmt::Assign { target, op, expr } => {
                self.emit_assignment(target, *op, expr, pass);
            }
            TypedStmt::If {
                cond,
                then_stmts,
                else_stmts,
            } => {
                self.out.push_str("(if ");
                self.emit_expr(cond, Some(pass));
                self.out.push_str(" (then\n");
                for child in then_stmts {
                    self.emit_stmt(child, pass);
                }
                self.out.push_str(")\n");
                if !else_stmts.is_empty() {
                    self.out.push_str("(else\n");
                    for child in else_stmts {
                        self.emit_stmt(child, pass);
                    }
                    self.out.push_str(")\n");
                }
                self.out.push_str(")\n");
            }
            TypedStmt::While { cond, body } => {
                let label = self.next_label();
                let _ = write!(
                    self.out,
                    "(block $brk{label}\n (loop $lp{label}\n  (br_if $brk{label} (i32.eqz "
                );
                self.emit_expr(cond, Some(pass));
                self.out.push_str("))\n");
                for child in body {
                    self.emit_stmt(child, pass);
                }
                let _ = write!(self.out, "  (br $lp{label})\n ))\n");
            }
            TypedStmt::For {
                init,
                cond,
                step,
                body,
            } => {
                self.emit_stmt(init, pass);
                let label = self.next_label();
                let _ = write!(
                    self.out,
                    "(block $brk{label}\n (loop $lp{label}\n  (br_if $brk{label} (i32.eqz "
                );
                self.emit_expr(cond, Some(pass));
                self.out.push_str("))\n");
                for child in body {
                    self.emit_stmt(child, pass);
                }
                self.emit_stmt(step, pass);
                let _ = write!(self.out, "  (br $lp{label})\n ))\n");
            }
        }
    }

    fn emit_assignment(
        &mut self,
        target: &TypedTarget,
        op: super::ast::AssignOp,
        value: &TypedExpr,
        pass: usize,
    ) {
        use super::ast::AssignOp;
        let op_instruction = match op {
            AssignOp::Set => None,
            AssignOp::Add => Some("f32.add"),
            AssignOp::Sub => Some("f32.sub"),
            AssignOp::Mul => Some("f32.mul"),
            AssignOp::Div => Some("f32.div"),
        };
        match target {
            TypedTarget::Local { id, .. } => {
                let name = self.local_name(Some(pass), *id);
                match op_instruction {
                    None => {
                        let _ = write!(self.out, "(local.set {name} ");
                        self.emit_expr(value, Some(pass));
                        self.out.push_str(")\n");
                    }
                    Some(instruction) => {
                        let _ = write!(self.out, "(local.set {name} ({instruction} (local.get {name}) ");
                        self.emit_expr(value, Some(pass));
                        self.out.push_str("))\n");
                    }
                }
            }
            TypedTarget::Channel(channel) => {
                let global = channel_global(*channel);
                match op_instruction {
                    None => {
                        let _ = write!(self.out, "(global.set {global} ");
                        self.emit_expr(value, Some(pass));
                        self.out.push_str(")\n");
                    }
                    Some(instruction) => {
                        let _ = write!(self.out, "(global.set {global} ({instruction} (global.get {global}) ");
                        self.emit_expr(value, Some(pass));
                        self.out.push_str("))\n");
                    }
                }
            }
            TypedTarget::AudioOut => match op_instruction {
                None => {
                    self.out.push_str("(global.set $out ");
                    self.emit_expr(value, Some(pass));
                    self.out.push_str(")\n");
                }
                Some(instruction) => {
                    let _ = write!(
                        self.out,
                        "(global.set $out ({instruction} (global.get $out) "
                    );
                    self.emit_expr(value, Some(pass));
                    self.out.push_str("))\n");
                }
            },
            TypedTarget::State { state, index } => {
                let layout = &self.layout.states[*state];
                let base = layout.base;
                let size = layout.size;
                match op_instruction {
                    None => {
                        let _ = write!(
                            self.out,
                            "(call $buf_write (i32.add (global.get $state_ptr) (i32.const {base})) (i32.const {size}) "
                        );
                        self.emit_expr(index, Some(pass));
                        self.out.push(' ');
                        self.emit_expr(value, Some(pass));
                        self.out.push_str(")\n");
                    }
                    Some(instruction) => {
                        let _ = write!(
                            self.out,
                            "(call $buf_write (i32.add (global.get $state_ptr) (i32.const {base})) (i32.const {size}) "
                        );
                        self.emit_expr(index, Some(pass));
                        let _ = write!(
                            self.out,
                            " ({instruction} (call $buf_read (i32.add (global.get $state_ptr) (i32.const {base})) (i32.const {size}) "
                        );
                        self.emit_expr(index, Some(pass));
                        self.out.push_str(") ");
                        self.emit_expr(value, Some(pass));
                        self.out.push_str("))\n");
                    }
                }
            }
            TypedTarget::Buffer { buffer, index } => {
                let layout = &self.layout.buffers[*buffer];
                let base = layout.base;
                let size = layout.size;
                match op_instruction {
                    None => {
                        let _ = write!(
                            self.out,
                            "(call $buf_write (i32.const {base}) (i32.const {size}) "
                        );
                        self.emit_expr(index, Some(pass));
                        self.out.push(' ');
                        self.emit_expr(value, Some(pass));
                        self.out.push_str(")\n");
                    }
                    Some(instruction) => {
                        let _ = write!(
                            self.out,
                            "(call $buf_write (i32.const {base}) (i32.const {size}) "
                        );
                        self.emit_expr(index, Some(pass));
                        let _ = write!(
                            self.out,
                            " ({instruction} (call $buf_read (i32.const {base}) (i32.const {size}) "
                        );
                        self.emit_expr(index, Some(pass));
                        self.out.push_str(") ");
                        self.emit_expr(value, Some(pass));
                        self.out.push_str("))\n");
                    }
                }
            }
        }
    }

    fn emit_output_eval(&mut self, output: &TypedOutputDecl) {
        self.emit_output_value(
            output.width.as_ref(),
            "(global.get $width)",
            "$out_w",
            false,
        );
        self.emit_output_value(
            output.height.as_ref(),
            "(global.get $height)",
            "$out_h",
            false,
        );
        self.emit_output_value(
            output.offset_x.as_ref(),
            "(i32.const 0)",
            "$origin_x",
            true,
        );
        self.emit_output_value(
            output.offset_y.as_ref(),
            "(i32.const 0)",
            "$origin_y",
            true,
        );
    }

    fn emit_output_value(
        &mut self,
        expr: Option<&TypedExpr>,
        default_expr: &str,
        global: &str,
        is_offset: bool,
    ) {
        let Some(expr) = expr else {
            let _ = writeln!(self.out, "    (global.set {global} {default_expr})");
            return;
        };
        self.out.push_str("    (local.set $dim_f ");
        self.emit_expr(expr, None);
        self.out.push_str(")\n");
        self.out.push_str(
            "    (if (i32.eqz (f32.eq (f32.sub (local.get $dim_f) (local.get $dim_f)) (f32.const 0))) (then (call $fail (i32.const 1)) (return (i32.const 0))))\n",
        );
        self.out
            .push_str("    (local.set $dim_f (call $round_out (local.get $dim_f)))\n");
        if is_offset {
            self.out.push_str(
                "    (if (i32.eqz (i32.and (f32.ge (local.get $dim_f) (f32.const -2147483648.0)) (f32.lt (local.get $dim_f) (f32.const 2147483648.0)))) (then (call $fail (i32.const 1)) (return (i32.const 0))))\n",
            );
        } else {
            self.out.push_str(
                "    (if (i32.eqz (i32.and (f32.ge (local.get $dim_f) (f32.const 1.0)) (f32.lt (local.get $dim_f) (f32.const 2147483648.0)))) (then (call $fail (i32.const 1)) (return (i32.const 0))))\n",
            );
        }
        let _ = writeln!(
            self.out,
            "    (global.set {global} (i32.trunc_sat_f32_s (local.get $dim_f)))"
        );
    }

    fn append_state_validation(&self, validation: &mut String, fail_1: &str, ctx_expr: &str) {
        let required = self.layout.state_bytes;
        let _ = writeln!(
            validation,
            "    (global.set $state_ptr (i32.load offset=64 {ctx_expr}))"
        );
        let _ = writeln!(
            validation,
            "    (global.set $state_len (i32.load offset=68 {ctx_expr}))"
        );
        validation.push_str("    (if (i32.eqz (global.get $state_ptr))");
        validation.push_str(fail_1);
        let _ = write!(
            validation,
            "    (if (i32.lt_u (global.get $state_len) (i32.const {required}))"
        );
        validation.push_str(fail_1);
        let _ = write!(
            validation,
            "    (if (i64.gt_u (i64.add (i64.extend_i32_u (global.get $state_ptr)) (i64.const {required})) (i64.mul (i64.extend_i32_u (memory.size)) (i64.const 65536)))"
        );
        validation.push_str(fail_1);
        for offset in [76usize, 80, 84, 88, 92] {
            let _ = write!(
                validation,
                "    (if (i32.ne (i32.load offset={offset} {ctx_expr}) (i32.const 0))"
            );
            validation.push_str(fail_1);
        }
    }

    fn emit_process_image(&mut self, program: &'a TypedProgram) {
        let last_index = program.passes.len().saturating_sub(1);
        self.out
            .push_str("  (func $process_v2 (export \"process_v2\") (param $ctx_ptr i32) (result i32)\n");
        self.out.push_str("    (local $out_ptr i32)\n");
        self.out.push_str("    (local $out_len i64)\n");
        self.out.push_str("    (local $pixels i64)\n");
        self.out.push_str("    (local $scratch i32)\n");
        self.out.push_str("    (local $dim_f f32)\n");
        self.out.push_str("    (local $sx i32)\n");
        self.out.push_str("    (local $sy i32)\n");
        for (pass_index, pass) in program.passes.iter().enumerate() {
            for (local_index, ty) in pass.local_types.iter().enumerate() {
                let _ = writeln!(
                    self.out,
                    "    (local $l{pass_index}_{local_index} {})",
                    ty.wasm_type()
                );
            }
        }

        // Context and source validation.
        let fail_1 = "      (then (call $fail (i32.const 1)) (return (i32.const 0))))\n";
        let mut validation = String::new();
        validation.push_str("    (if (i32.eqz (local.get $ctx_ptr))");
        validation.push_str(fail_1);
        validation.push_str("    (if (i32.ne (i32.load offset=0 (local.get $ctx_ptr)) (i32.const 2))");
        validation.push_str(fail_1);
        validation.push_str("    (if (i32.ne (i32.load offset=4 (local.get $ctx_ptr)) (i32.const 0))");
        validation.push_str(fail_1);
        validation.push_str("    (global.set $ctx (local.get $ctx_ptr))\n");
        validation.push_str("    (global.set $width (i32.load offset=8 (local.get $ctx_ptr)))\n");
        validation.push_str("    (global.set $height (i32.load offset=12 (local.get $ctx_ptr)))\n");
        validation.push_str("    (if (i32.eqz (global.get $width))");
        validation.push_str(fail_1);
        validation.push_str("    (if (i32.eqz (global.get $height))");
        validation.push_str(fail_1);
        validation.push_str("    (global.set $params_ptr (i32.load offset=48 (local.get $ctx_ptr)))\n");
        validation.push_str("    (global.set $params_len (i32.load offset=52 (local.get $ctx_ptr)))\n");
        validation.push_str("    (global.set $input_count (i32.load offset=56 (local.get $ctx_ptr)))\n");
        validation.push_str("    (global.set $inputs_ptr (i32.load offset=60 (local.get $ctx_ptr)))\n");
        validation.push_str("    (if (i32.gt_u (global.get $params_len) (i32.const 1048576))");
        validation.push_str(fail_1);
        validation.push_str("    (if (i32.and (i32.ne (global.get $params_len) (i32.const 0)) (i32.eqz (global.get $params_ptr)))");
        validation.push_str(fail_1);
        validation.push_str("    (if (i32.eqz (global.get $input_count))");
        validation.push_str(fail_1);
        validation.push_str("    (if (i32.eqz (global.get $inputs_ptr))");
        validation.push_str(fail_1);
        validation.push_str("    (if (i32.eqz (i32.and (i32.load offset=24 (global.get $inputs_ptr)) (i32.const 1)))");
        validation.push_str(fail_1);
        validation.push_str("    (if (i32.ne (i32.load offset=16 (global.get $inputs_ptr)) (i32.const 0))");
        validation.push_str(fail_1);
        validation.push_str("    (global.set $src_ptr (i32.load offset=0 (global.get $inputs_ptr)))\n");
        validation.push_str("    (global.set $src_w (i32.load offset=8 (global.get $inputs_ptr)))\n");
        validation.push_str("    (global.set $src_h (i32.load offset=12 (global.get $inputs_ptr)))\n");
        validation.push_str("    (if (i32.eqz (global.get $src_ptr))");
        validation.push_str(fail_1);
        validation.push_str("    (if (i32.eqz (global.get $src_w))");
        validation.push_str(fail_1);
        validation.push_str("    (if (i32.eqz (global.get $src_h))");
        validation.push_str(fail_1);
        validation.push_str("    (if (i32.ne (global.get $src_w) (global.get $width))");
        validation.push_str(fail_1);
        validation.push_str("    (if (i32.ne (global.get $src_h) (global.get $height))");
        validation.push_str(fail_1);
        validation.push_str("    (if (i64.ne (i64.extend_i32_u (i32.load offset=4 (global.get $inputs_ptr))) (i64.mul (i64.extend_i32_u (global.get $src_w)) (i64.shl (i64.extend_i32_u (global.get $src_h)) (i64.const 2))))");
        validation.push_str(fail_1);
        if !program.states.is_empty() {
            self.append_state_validation(&mut validation, fail_1, "(local.get $ctx_ptr)");
        }
        self.out.push_str(&validation);

        // Evaluate output dimensions and bounds once per invocation.
        self.emit_output_eval(&program.output_decl);

        // Zero buffers.
        if self.layout.buffer_bytes_end > RESERVED_BYTES {
            let end = self.layout.buffer_bytes_end;
            let _ = writeln!(
                self.out,
                "    (local.set $scratch (i32.const {RESERVED_BYTES}))\n    (block $zero_done (loop $zero_loop (br_if $zero_done (i32.ge_u (local.get $scratch) (i32.const {end}))) (i32.store (local.get $scratch) (i32.const 0)) (local.set $scratch (i32.add (local.get $scratch) (i32.const 4))) (br $zero_loop)))"
            );
        }

        // Pixel count and output allocation.
        let output_format = program.output;
        let output_bpp = format_bytes_per_pixel(output_format);
        let output_limit = i64::MAX / (output_bpp as i64);
        self.out.push_str("    (local.set $pixels (i64.mul (i64.extend_i32_u (global.get $out_w)) (i64.extend_i32_u (global.get $out_h))))\n");
        let _ = writeln!(
            self.out,
            "    (if (i64.gt_u (local.get $pixels) (i64.const {output_limit})) (then (call $fail (i32.const 1)) (return (i32.const 0))))\n    (local.set $out_len (i64.mul (local.get $pixels) (i64.const {output_bpp})))\n    (if (i64.gt_u (local.get $out_len) (i64.const 2147483647)) (then (call $fail (i32.const 2)) (return (i32.const 0))))\n    (local.set $out_ptr (call $alloc (i32.wrap_i64 (local.get $out_len))))\n    (if (i32.eqz (local.get $out_ptr)) (then (call $fail (i32.const 2)) (return (i32.const 0))))"
        );

        // Allocate intermediate pass buffers.
        for pass_index in 0..last_index {
            let bpp = format_bytes_per_pixel(program.passes[pass_index].format);
            let cleanup = self.pass_cleanup_code(program, pass_index);
            let pass_limit = i64::MAX / (bpp as i64);
            let _ = writeln!(
                self.out,
                "    (if (i64.gt_u (local.get $pixels) (i64.const {pass_limit})) (then {cleanup} (call $fail (i32.const 1)) (return (i32.const 0))))"
            );
            let _ = writeln!(
                self.out,
                "    (if (i64.gt_u (i64.mul (local.get $pixels) (i64.const {bpp})) (i64.const 2147483647)) (then {cleanup} (call $fail (i32.const 2)) (return (i32.const 0))))"
            );
            let _ = writeln!(
                self.out,
                "    (global.set $pass{pass_index}_ptr (call $alloc (i32.wrap_i64 (i64.mul (local.get $pixels) (i64.const {bpp})))))"
            );
            let _ = writeln!(
                self.out,
                "    (if (i32.eqz (global.get $pass{pass_index}_ptr)) (then {cleanup} (call $fail (i32.const 2)) (return (i32.const 0))))"
            );
            let _ = writeln!(
                self.out,
                "    (global.set $pass{pass_index}_fmt (i32.const {}))",
                format_code(program.passes[pass_index].format)
            );
        }

        // Render each pass.
        for pass_index in 0..program.passes.len() {
            let pass = &program.passes[pass_index];
            let is_final = pass.is_final;
            let pass_format = pass.format;
            let shift = if pass_format == PassFormat::Rgba8 { 2 } else { 4 };
            let pixel_loop = format!(
                r#"    (global.set $y (i32.const 0))
    (block $rows_done_{pass_index}
      (loop $row_{pass_index}
        (br_if $rows_done_{pass_index} (i32.ge_u (global.get $y) (global.get $out_h)))
        (global.set $x (i32.const 0))
        (block $pixels_done_{pass_index}
          (loop $pixel_{pass_index}
            (br_if $pixels_done_{pass_index} (i32.ge_u (global.get $x) (global.get $out_w)))
            (local.set $sx (i32.sub (global.get $x) (global.get $origin_x)))
            (local.set $sy (i32.sub (global.get $y) (global.get $origin_y)))
            (if (i32.and
                  (i32.and (i32.ge_s (local.get $sx) (i32.const 0)) (i32.lt_s (local.get $sx) (global.get $width)))
                  (i32.and (i32.ge_s (local.get $sy) (i32.const 0)) (i32.lt_s (local.get $sy) (global.get $height))))
              (then
                (local.set $scratch (i32.add (global.get $src_ptr) (i32.shl (i32.add (i32.mul (local.get $sy) (global.get $width)) (local.get $sx)) (i32.const 2))))
                (global.set $cur_r (f32.div (f32.convert_i32_u (i32.load8_u offset=0 (local.get $scratch))) (f32.const 255)))
                (global.set $cur_g (f32.div (f32.convert_i32_u (i32.load8_u offset=1 (local.get $scratch))) (f32.const 255)))
                (global.set $cur_b (f32.div (f32.convert_i32_u (i32.load8_u offset=2 (local.get $scratch))) (f32.const 255)))
                (global.set $cur_a (f32.div (f32.convert_i32_u (i32.load8_u offset=3 (local.get $scratch))) (f32.const 255))))
              (else
                (global.set $cur_r (f32.const 0))
                (global.set $cur_g (f32.const 0))
                (global.set $cur_b (f32.const 0))
                (global.set $cur_a (f32.const 0))))
"#
            );
            let _ = writeln!(self.out, "{pixel_loop}");
            let statements = pass.statements.clone();
            for statement in &statements {
                self.emit_stmt(statement, pass_index);
            }
            if is_final {
                let _ = writeln!(
                    self.out,
                    "            (local.set $scratch (i32.add (local.get $out_ptr) (i32.shl (i32.add (i32.mul (global.get $y) (global.get $out_w)) (global.get $x)) (i32.const {shift}))))"
                );
            } else {
                let _ = writeln!(
                    self.out,
                    "            (local.set $scratch (i32.add (global.get $pass{pass_index}_ptr) (i32.shl (i32.add (i32.mul (global.get $y) (global.get $out_w)) (global.get $x)) (i32.const {shift}))))"
                );
            }
            if pass_format == PassFormat::Rgba8 {
                self.out.push_str("            (call $store_rgba8 (local.get $scratch) (global.get $cur_r) (global.get $cur_g) (global.get $cur_b) (global.get $cur_a))\n");
            } else {
                self.out.push_str("            (f32.store offset=0 (local.get $scratch) (global.get $cur_r))\n            (f32.store offset=4 (local.get $scratch) (global.get $cur_g))\n            (f32.store offset=8 (local.get $scratch) (global.get $cur_b))\n            (f32.store offset=12 (local.get $scratch) (global.get $cur_a))\n");
            }
            let _ = writeln!(
                self.out,
                "            (global.set $x (i32.add (global.get $x) (i32.const 1)))\n            (br $pixel_{pass_index})))\n        (global.set $y (i32.add (global.get $y) (i32.const 1)))\n        (br $row_{pass_index})))"
            );
        }

        // Free intermediate pass buffers.
        for pass_index in (0..last_index).rev() {
            let bpp = format_bytes_per_pixel(program.passes[pass_index].format);
            let _ = writeln!(
                self.out,
                "    (call $dealloc (global.get $pass{pass_index}_ptr) (i32.wrap_i64 (i64.mul (local.get $pixels) (i64.const {bpp}))))"
            );
        }

        let out_format = format_code(output_format);
        let color_space = format_code(output_format);
        let _ = writeln!(
            self.out,
            "    (i32.store offset=0 (i32.const 0) (i32.const 0))\n    (i32.store offset=4 (i32.const 0) (local.get $out_ptr))\n    (i32.store offset=8 (i32.const 0) (i32.wrap_i64 (local.get $out_len)))\n    (i32.store offset=12 (i32.const 0) (global.get $out_w))\n    (i32.store offset=16 (i32.const 0) (global.get $out_h))\n    (i32.store offset=20 (i32.const 0) (i32.const {out_format}))\n    (i32.store offset=24 (i32.const 0) (global.get $origin_x))\n    (i32.store offset=28 (i32.const 0) (global.get $origin_y))\n    (i32.store offset=32 (i32.const 0) (i32.const {color_space}))\n    (i32.store offset=36 (i32.const 0) (i32.const 0))\n    (i32.const 0))\n"
        );
    }

    fn emit_process_audio(&mut self, program: &'a TypedAudioProgram) {
        self.out
            .push_str("  (func $process_audio (export \"process_audio\") (param $ctx_ptr i32) (result i32)\n");
        self.out.push_str("    (local $out_ptr i32)\n");
        self.out.push_str("    (local $out_len i64)\n");
        self.out.push_str("    (local $samples i64)\n");
        self.out.push_str("    (local $scratch i32)\n");
        for (local_index, ty) in program.local_types.iter().enumerate() {
            let _ = writeln!(
                self.out,
                "    (local $l0_{local_index} {})",
                ty.wasm_type()
            );
        }

        // Context validation: status 1 for any malformed context.
        let fail_1 = "      (then (call $fail (i32.const 1)) (return (i32.const 0))))\n";
        let mut validation = String::new();
        validation.push_str("    (if (i32.eqz (local.get $ctx_ptr))");
        validation.push_str(fail_1);
        validation.push_str("    (if (i32.gt_u (local.get $ctx_ptr) (i32.sub (i32.shl (memory.size) (i32.const 16)) (i32.const 96)))");
        validation.push_str(fail_1);
        validation.push_str("    (if (i32.ne (i32.load offset=0 (local.get $ctx_ptr)) (i32.const 1))");
        validation.push_str(fail_1);
        validation.push_str("    (if (i32.ne (i32.load offset=4 (local.get $ctx_ptr)) (i32.const 0))");
        validation.push_str(fail_1);
        validation.push_str("    (global.set $sample_rate (i32.load offset=8 (local.get $ctx_ptr)))\n");
        validation.push_str("    (if (i32.lt_u (global.get $sample_rate) (i32.const 8000))");
        validation.push_str(fail_1);
        validation.push_str("    (if (i32.gt_u (global.get $sample_rate) (i32.const 192000))");
        validation.push_str(fail_1);
        validation.push_str("    (global.set $channels (i32.load offset=12 (local.get $ctx_ptr)))\n");
        validation.push_str("    (if (i32.eqz (global.get $channels))");
        validation.push_str(fail_1);
        validation.push_str("    (if (i32.gt_u (global.get $channels) (i32.const 8))");
        validation.push_str(fail_1);
        validation.push_str("    (global.set $frames (i32.load offset=16 (local.get $ctx_ptr)))\n");
        validation.push_str("    (if (i32.eqz (global.get $frames))");
        validation.push_str(fail_1);
        validation.push_str("    (global.set $params_ptr (i32.load offset=20 (local.get $ctx_ptr)))\n");
        validation.push_str("    (global.set $params_len (i32.load offset=24 (local.get $ctx_ptr)))\n");
        validation.push_str("    (global.set $in_ptr (i32.load offset=28 (local.get $ctx_ptr)))\n");
        validation.push_str("    (global.set $in_len (i32.load offset=32 (local.get $ctx_ptr)))\n");
        validation.push_str("    (if (i32.gt_u (global.get $params_len) (i32.const 1048576))");
        validation.push_str(fail_1);
        validation.push_str("    (if (i32.and (i32.ne (global.get $params_len) (i32.const 0)) (i32.eqz (global.get $params_ptr)))");
        validation.push_str(fail_1);
        validation.push_str("    (if (i32.eqz (global.get $in_ptr))");
        validation.push_str(fail_1);
        validation.push_str("    (if (i64.ne (i64.extend_i32_u (global.get $in_len)) (i64.mul (i64.mul (i64.extend_i32_u (global.get $frames)) (i64.extend_i32_u (global.get $channels))) (i64.const 4)))");
        validation.push_str(fail_1);
        for offset in [36usize, 40, 44, 48, 52, 56, 60] {
            let _ = write!(
                validation,
                "    (if (i32.ne (i32.load offset={offset} (local.get $ctx_ptr)) (i32.const 0))"
            );
            validation.push_str(fail_1);
        }
        if !program.states.is_empty() {
            self.append_state_validation(&mut validation, fail_1, "(local.get $ctx_ptr)");
        }
        validation.push_str("    (global.set $ctx (local.get $ctx_ptr))\n");
        self.out.push_str(&validation);

        // Buffers are zeroed once per call, not per sample.
        if self.layout.buffer_bytes_end > RESERVED_BYTES {
            let end = self.layout.buffer_bytes_end;
            let _ = writeln!(
                self.out,
                "    (local.set $scratch (i32.const {RESERVED_BYTES}))\n    (block $zero_done (loop $zero_loop (br_if $zero_done (i32.ge_u (local.get $scratch) (i32.const {end}))) (i32.store (local.get $scratch) (i32.const 0)) (local.set $scratch (i32.add (local.get $scratch) (i32.const 4))) (br $zero_loop)))"
            );
        }

        // Allocate the interleaved output buffer (status 2 on overflow/alloc failure).
        self.out.push_str("    (local.set $samples (i64.mul (i64.extend_i32_u (global.get $frames)) (i64.extend_i32_u (global.get $channels))))\n");
        self.out.push_str("    (local.set $out_len (i64.mul (local.get $samples) (i64.const 4)))\n");
        self.out.push_str("    (if (i64.gt_u (local.get $out_len) (i64.const 2147483647)) (then (call $fail (i32.const 2)) (return (i32.const 0))))\n");
        self.out.push_str("    (local.set $out_ptr (call $alloc (i32.wrap_i64 (local.get $out_len))))\n");
        self.out.push_str("    (if (i32.eqz (local.get $out_ptr)) (then (call $fail (i32.const 2)) (return (i32.const 0))))\n");

        // Loop frames then channels; each sample starts with out = sample.
        self.out.push_str("    (global.set $frame_idx (i32.const 0))\n");
        self.out.push_str("    (block $frames_done\n      (loop $frame_loop\n");
        self.out.push_str("        (br_if $frames_done (i32.ge_u (global.get $frame_idx) (global.get $frames)))\n");
        self.out.push_str("        (global.set $channel_idx (i32.const 0))\n");
        self.out.push_str("        (block $channels_done\n          (loop $channel_loop\n");
        self.out.push_str("            (br_if $channels_done (i32.ge_u (global.get $channel_idx) (global.get $channels)))\n");
        self.out.push_str("            (local.set $scratch (i32.add (global.get $in_ptr) (i32.shl (i32.add (i32.mul (global.get $frame_idx) (global.get $channels)) (global.get $channel_idx)) (i32.const 2))))\n");
        self.out.push_str("            (global.set $sample (f32.load (local.get $scratch)))\n");
        self.out.push_str("            (global.set $out (global.get $sample))\n");
        let statements = program.statements.clone();
        for statement in &statements {
            self.emit_stmt(statement, 0);
        }
        self.out.push_str("            (local.set $scratch (i32.add (local.get $out_ptr) (i32.shl (i32.add (i32.mul (global.get $frame_idx) (global.get $channels)) (global.get $channel_idx)) (i32.const 2))))\n");
        self.out.push_str("            (f32.store (local.get $scratch) (global.get $out))\n");
        self.out.push_str("            (global.set $channel_idx (i32.add (global.get $channel_idx) (i32.const 1)))\n");
        self.out.push_str("            (br $channel_loop)))\n");
        self.out.push_str("        (global.set $frame_idx (i32.add (global.get $frame_idx) (i32.const 1)))\n");
        self.out.push_str("        (br $frame_loop)))\n");

        // Result descriptor at guest offset 0..32.
        self.out.push_str("    (i32.store offset=0 (i32.const 0) (i32.const 0))\n");
        self.out.push_str("    (i32.store offset=4 (i32.const 0) (local.get $out_ptr))\n");
        self.out.push_str("    (i32.store offset=8 (i32.const 0) (i32.wrap_i64 (local.get $out_len)))\n");
        self.out.push_str("    (i32.store offset=12 (i32.const 0) (global.get $channels))\n");
        self.out.push_str("    (i32.store offset=16 (i32.const 0) (global.get $frames))\n");
        self.out.push_str("    (i32.store offset=20 (i32.const 0) (i32.const 0))\n");
        self.out.push_str("    (i32.store offset=24 (i32.const 0) (i32.const 0))\n");
        self.out.push_str("    (i32.store offset=28 (i32.const 0) (i32.const 0))\n");
        self.out.push_str("    (i32.const 0))\n");
    }

    fn pass_cleanup_code(&self, program: &TypedProgram, current_pass: usize) -> String {
        let mut code = String::new();
        for pass_index in 0..current_pass {
            let bpp = format_bytes_per_pixel(program.passes[pass_index].format);
            let _ = write!(
                code,
                "(call $dealloc (global.get $pass{pass_index}_ptr) (i32.wrap_i64 (i64.mul (local.get $pixels) (i64.const {bpp})))) "
            );
        }
        code.push_str("(call $dealloc (local.get $out_ptr) (i32.wrap_i64 (local.get $out_len))) ");
        code
    }
}