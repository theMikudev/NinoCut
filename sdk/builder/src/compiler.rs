//! WebAssembly text and binary generation for the effect DSL.

use crate::dsl::ast::{BinaryOp, UnaryOp};
use crate::dsl::parser::parse_shader;
use crate::dsl::typecheck::{
    typecheck, AssignTarget, BuiltinFn, TypedExpr, TypedExprKind, TypedShader, TypedStmt, VarRef,
};
use crate::dsl::DslError;
use crate::error::BuildError;
use crate::metadata::EffectParam;

/// Result of compiling one `.ncut` shader.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CompiledShader {
    pub wat: String,
    pub wasm: Vec<u8>,
    pub statements: usize,
    pub locals: usize,
}

/// Parses, type-checks, and compiles DSL source into a `ninocut.effect/v1` module.
pub fn compile_shader(source: &str, params: &[EffectParam]) -> Result<CompiledShader, BuildError> {
    let shader = parse_shader(source).map_err(dsl_error)?;
    let typed = typecheck(&shader, params).map_err(dsl_error)?;
    let wat = generate_wat(&typed);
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
        statements: typed.statements.len(),
        locals: typed.locals,
    })
}

fn dsl_error(error: DslError) -> BuildError {
    BuildError::at(
        "invalid_dsl",
        "effect.ncut",
        Some(error.line),
        Some(error.column),
        error.message,
    )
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

fn push_line(out: &mut String, line: &str) {
    out.push_str(line);
    out.push('\n');
}

/// Generates the WAT module for a type-checked shader.
#[must_use]
pub fn generate_wat(shader: &TypedShader) -> String {
    let mut out = String::new();
    push_line(&mut out, "(module");
    push_line(&mut out, "  (memory (export \"memory\") 1)");
    push_line(&mut out, "  (global $sp (mut i32) (i32.const 32))");
    push_line(&mut out, "  (global $top (mut i32) (i32.const 0))");
    out.push_str(ALLOCATOR_WAT);
    out.push_str(HELPER_WAT);
    out.push_str(PROCESS_HEADER);

    for index in 0..shader.locals {
        push_line(&mut out, &format!("    (local $l{index} f32)"));
    }

    out.push_str(PROCESS_VALIDATE);
    for statement in &shader.statements {
        emit_statement(&mut out, statement);
    }
    out.push_str(PROCESS_EPILOGUE);
    push_line(&mut out, ")");
    out
}

fn emit_statement(out: &mut String, statement: &TypedStmt) {
    match statement {
        TypedStmt::Let { local, expr } => {
            out.push_str(&format!("        (local.set $l{local} "));
            emit_expr(out, expr);
            push_line(out, ")");
        }
        TypedStmt::Assign { target, expr } => {
            let name = match target {
                AssignTarget::Local(local) => format!("$l{local}"),
                AssignTarget::Channel(channel) => channel_local(*channel).to_string(),
            };
            out.push_str(&format!("        (local.set {name} "));
            emit_expr(out, expr);
            push_line(out, ")");
        }
    }
}

fn channel_local(channel: u8) -> &'static str {
    match channel {
        0 => "$cur_r",
        1 => "$cur_g",
        2 => "$cur_b",
        _ => "$cur_a",
    }
}

fn emit_expr(out: &mut String, expr: &TypedExpr) {
    match &expr.kind {
        TypedExprKind::Number(value) => {
            out.push_str("(f32.const ");
            out.push_str(&f32_literal(*value));
            out.push(')');
        }
        TypedExprKind::ReadVar(var) => match var {
            VarRef::Channel(channel) => {
                out.push_str("(local.get ");
                out.push_str(channel_local(*channel));
                out.push(')');
            }
            VarRef::X => out.push_str("(f32.convert_i32_u (local.get $x))"),
            VarRef::Y => out.push_str("(f32.convert_i32_u (local.get $y))"),
            VarRef::Width => out.push_str("(f32.convert_i32_u (local.get $width))"),
            VarRef::Height => out.push_str("(f32.convert_i32_u (local.get $height))"),
            VarRef::Local(local) => {
                out.push_str(&format!("(local.get $l{local})"));
            }
        },
        TypedExprKind::Param { offset, default } => {
            let threshold = offset.saturating_add(4);
            out.push_str(&format!(
                "(if (result f32) (i32.ge_u (local.get $params_len) (i32.const {threshold})) (then (f32.load offset={offset} (local.get $params_ptr))) (else (f32.const {})))",
                f32_literal(*default)
            ));
        }
        TypedExprKind::Sample { channel, dx, dy } => {
            out.push_str("(call $sample (local.get $in_ptr) (local.get $width) (local.get $height) (local.get $x) (local.get $y) ");
            emit_expr(out, dx);
            out.push(' ');
            emit_expr(out, dy);
            out.push_str(&format!(" (i32.const {channel}))"));
        }
        TypedExprKind::Unary { op, operand } => match op {
            UnaryOp::Neg => {
                out.push_str("(f32.neg ");
                emit_expr(out, operand);
                out.push(')');
            }
            UnaryOp::Not => {
                out.push_str("(i32.eqz ");
                emit_expr(out, operand);
                out.push(')');
            }
        },
        TypedExprKind::Binary { op, left, right } => match op {
            BinaryOp::Rem => {
                out.push_str("(call $rem ");
                emit_expr(out, left);
                out.push(' ');
                emit_expr(out, right);
                out.push(')');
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
                    BinaryOp::Eq => "f32.eq",
                    BinaryOp::Ne => "f32.ne",
                    BinaryOp::And => "i32.and",
                    BinaryOp::Or => "i32.or",
                    BinaryOp::Rem => "call $rem",
                };
                out.push('(');
                out.push_str(instruction);
                out.push(' ');
                emit_expr(out, left);
                out.push(' ');
                emit_expr(out, right);
                out.push(')');
            }
        },
        TypedExprKind::Ternary {
            condition,
            then_expr,
            else_expr,
        } => {
            out.push_str("(if (result f32) ");
            emit_expr(out, condition);
            out.push_str(" (then ");
            emit_expr(out, then_expr);
            out.push_str(") (else ");
            emit_expr(out, else_expr);
            out.push_str("))");
        }
        TypedExprKind::Call { func, args } => emit_call(out, *func, args),
    }
}

fn emit_call(out: &mut String, func: BuiltinFn, args: &[TypedExpr]) {
    let direct = match func {
        BuiltinFn::Abs => Some("f32.abs"),
        BuiltinFn::Min => Some("f32.min"),
        BuiltinFn::Max => Some("f32.max"),
        BuiltinFn::Floor => Some("f32.floor"),
        BuiltinFn::Ceil => Some("f32.ceil"),
        BuiltinFn::Round => Some("f32.nearest"),
        BuiltinFn::Sqrt => Some("f32.sqrt"),
        BuiltinFn::Clamp | BuiltinFn::Mix => None,
    };
    if let Some(instruction) = direct {
        out.push('(');
        out.push_str(instruction);
        for arg in args {
            out.push(' ');
            emit_expr(out, arg);
        }
        out.push(')');
        return;
    }
    let helper = match func {
        BuiltinFn::Clamp => "$clamp",
        BuiltinFn::Mix => "$mix",
        _ => "$clamp",
    };
    out.push_str("(call ");
    out.push_str(helper);
    for arg in args {
        out.push(' ');
        emit_expr(out, arg);
    }
    out.push(')');
}

const ALLOCATOR_WAT: &str = r#"  (func $alloc (export "alloc") (param $len i32) (result i32)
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
  (func $dealloc (export "dealloc") (param $ptr i32) (param $len i32)
    (local $header i32)
    (if (i32.lt_u (local.get $ptr) (i32.const 40)) (then (return)))
    (if (i32.gt_u (local.get $ptr) (global.get $sp)) (then (return)))
    (local.set $header (i32.sub (local.get $ptr) (i32.const 8)))
    (if (i32.lt_u (local.get $header) (i32.const 32)) (then (return)))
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

const HELPER_WAT: &str = r#"  (func $mix (param $a f32) (param $b f32) (param $t f32) (result f32)
    (f32.add
      (local.get $a)
      (f32.mul (f32.sub (local.get $b) (local.get $a)) (local.get $t))))
  (func $clamp (param $x f32) (param $lo f32) (param $hi f32) (result f32)
    (f32.min (f32.max (local.get $x) (local.get $lo)) (local.get $hi)))
  (func $rem (param $a f32) (param $b f32) (result f32)
    (f32.sub
      (local.get $a)
      (f32.mul (f32.trunc (f32.div (local.get $a) (local.get $b))) (local.get $b))))
  (func $sample
    (param $in_ptr i32)
    (param $width i32)
    (param $height i32)
    (param $x i32)
    (param $y i32)
    (param $dx f32)
    (param $dy f32)
    (param $channel i32)
    (result f32)
    (local $sx i64)
    (local $sy i64)
    (local $w i64)
    (local $h i64)
    (local $offset i64)
    (local.set $w (i64.extend_i32_u (local.get $width)))
    (local.set $h (i64.extend_i32_u (local.get $height)))
    (local.set $sx
      (i64.add
        (i64.extend_i32_u (local.get $x))
        (i64.extend_i32_s
          (i32.trunc_sat_f32_s (f32.nearest (local.get $dx))))))
    (if (i64.lt_s (local.get $sx) (i64.const 0))
      (then (local.set $sx (i64.const 0))))
    (if (i64.ge_s (local.get $sx) (local.get $w))
      (then (local.set $sx (i64.sub (local.get $w) (i64.const 1)))))
    (local.set $sy
      (i64.add
        (i64.extend_i32_u (local.get $y))
        (i64.extend_i32_s
          (i32.trunc_sat_f32_s (f32.nearest (local.get $dy))))))
    (if (i64.lt_s (local.get $sy) (i64.const 0))
      (then (local.set $sy (i64.const 0))))
    (if (i64.ge_s (local.get $sy) (local.get $h))
      (then (local.set $sy (i64.sub (local.get $h) (i64.const 1)))))
    (local.set $offset
      (i64.shl
        (i64.add (i64.mul (local.get $sy) (local.get $w)) (local.get $sx))
        (i64.const 2)))
    (local.set $offset
      (i64.add
        (i64.add (local.get $offset) (i64.extend_i32_u (local.get $in_ptr)))
        (i64.extend_i32_u (local.get $channel))))
    (f32.div
      (f32.convert_i32_u
        (i32.load8_u (i32.wrap_i64 (local.get $offset))))
      (f32.const 255)))
  (func $to_byte (param $v f32) (result i32)
    (i32.trunc_sat_f32_s
      (f32.add
        (f32.mul
          (f32.min (f32.max (local.get $v) (f32.const 0)) (f32.const 1))
          (f32.const 255))
        (f32.const 0.5))))
  (func $store_pixel
    (param $ptr i32)
    (param $r f32)
    (param $g f32)
    (param $b f32)
    (param $a f32)
    (i32.store8 (local.get $ptr) (call $to_byte (local.get $r)))
    (i32.store8 (i32.add (local.get $ptr) (i32.const 1)) (call $to_byte (local.get $g)))
    (i32.store8 (i32.add (local.get $ptr) (i32.const 2)) (call $to_byte (local.get $b)))
    (i32.store8 (i32.add (local.get $ptr) (i32.const 3)) (call $to_byte (local.get $a))))
  (func $fail (param $status i32)
    (i32.store (i32.const 0) (local.get $status))
    (i32.store offset=4 (i32.const 0) (i32.const 0))
    (i32.store offset=8 (i32.const 0) (i32.const 0))
    (i32.store offset=12 (i32.const 0) (i32.const 0))
    (i32.store offset=16 (i32.const 0) (i32.const 0)))
"#;

const PROCESS_HEADER: &str = r#"  (func $process (export "process")
    (param $in_ptr i32)
    (param $in_len i32)
    (param $width i32)
    (param $height i32)
    (param $params_ptr i32)
    (param $params_len i32)
    (result i32)
    (local $out_ptr i32)
    (local $x i32)
    (local $y i32)
    (local $in_cursor i32)
    (local $out_cursor i32)
    (local $cur_r f32)
    (local $cur_g f32)
    (local $cur_b f32)
    (local $cur_a f32)
    (local $expected i64)
"#;

const PROCESS_VALIDATE: &str = r#"    (if (i32.eqz (local.get $width))
      (then (call $fail (i32.const 1)) (return (i32.const 0))))
    (if (i32.eqz (local.get $height))
      (then (call $fail (i32.const 1)) (return (i32.const 0))))
    (if (i32.gt_u (local.get $width) (i32.const 1073741823))
      (then (call $fail (i32.const 1)) (return (i32.const 0))))
    (if (i32.gt_u (local.get $height) (i32.const 1073741823))
      (then (call $fail (i32.const 1)) (return (i32.const 0))))
    (local.set $expected
      (i64.shl
        (i64.mul
          (i64.extend_i32_u (local.get $width))
          (i64.extend_i32_u (local.get $height)))
        (i64.const 2)))
    (if (i64.ne (local.get $expected) (i64.extend_i32_u (local.get $in_len)))
      (then (call $fail (i32.const 1)) (return (i32.const 0))))
    (local.set $out_ptr (call $alloc (local.get $in_len)))
    (if (i32.eqz (local.get $out_ptr))
      (then (call $fail (i32.const 2)) (return (i32.const 0))))
    (local.set $in_cursor (local.get $in_ptr))
    (local.set $out_cursor (local.get $out_ptr))
    (local.set $y (i32.const 0))
    (block $rows_done
      (loop $row
        (br_if $rows_done (i32.ge_u (local.get $y) (local.get $height)))
        (local.set $x (i32.const 0))
        (block $pixels_done
          (loop $pixel
            (br_if $pixels_done (i32.ge_u (local.get $x) (local.get $width)))
            (local.set $cur_r
              (f32.div
                (f32.convert_i32_u (i32.load8_u (local.get $in_cursor)))
                (f32.const 255)))
            (local.set $cur_g
              (f32.div
                (f32.convert_i32_u
                  (i32.load8_u (i32.add (local.get $in_cursor) (i32.const 1))))
                (f32.const 255)))
            (local.set $cur_b
              (f32.div
                (f32.convert_i32_u
                  (i32.load8_u (i32.add (local.get $in_cursor) (i32.const 2))))
                (f32.const 255)))
            (local.set $cur_a
              (f32.div
                (f32.convert_i32_u
                  (i32.load8_u (i32.add (local.get $in_cursor) (i32.const 3))))
                (f32.const 255)))
"#;

const PROCESS_EPILOGUE: &str = r#"            (call $store_pixel
              (local.get $out_cursor)
              (local.get $cur_r)
              (local.get $cur_g)
              (local.get $cur_b)
              (local.get $cur_a))
            (local.set $in_cursor (i32.add (local.get $in_cursor) (i32.const 4)))
            (local.set $out_cursor (i32.add (local.get $out_cursor) (i32.const 4)))
            (local.set $x (i32.add (local.get $x) (i32.const 1)))
            (br $pixel))
        )
        (local.set $y (i32.add (local.get $y) (i32.const 1)))
        (br $row))
    )
    (i32.store (i32.const 0) (i32.const 0))
    (i32.store offset=4 (i32.const 0) (local.get $out_ptr))
    (i32.store offset=8 (i32.const 0) (local.get $in_len))
    (i32.store offset=12 (i32.const 0) (local.get $width))
    (i32.store offset=16 (i32.const 0) (local.get $height))
    (i32.const 0))
"#;

#[cfg(test)]
mod tests {
    use super::compile_shader;
    use crate::metadata::EffectParam;
    use wasmtime::{Engine, ExternType, Module, ValType};

    fn no_params() -> Vec<EffectParam> {
        Vec::new()
    }

    fn module_of(source: &str) -> (Vec<u8>, Module) {
        let compiled = compile_shader(source, &no_params()).unwrap();
        let engine = Engine::default();
        let module = Module::new(&engine, &compiled.wasm).unwrap();
        (compiled.wasm, module)
    }

    fn assert_valtypes(actual: &[ValType], expected: &[ValType]) {
        assert_eq!(actual.len(), expected.len());
        for (actual_type, expected_type) in actual.iter().zip(expected.iter()) {
            assert!(
                expected_type.matches(actual_type),
                "expected {expected_type:?}, found {actual_type:?}"
            );
        }
    }

    #[test]
    fn exports_exact_abi_and_has_no_imports() {
        let (bytes, module) = module_of("shader { r = r * 1.0; }");
        assert_eq!(&bytes[..4], b"\0asm");
        assert_eq!(module.imports().count(), 0);

        let mut names: Vec<String> = module
            .exports()
            .map(|export| export.name().to_string())
            .collect();
        names.sort();
        assert_eq!(names, vec!["alloc", "dealloc", "memory", "process"]);

        for export in module.exports() {
            match export.name() {
                "memory" => assert!(matches!(export.ty(), ExternType::Memory(_))),
                "alloc" => {
                    let ExternType::Func(function) = export.ty() else {
                        panic!("alloc is not a function");
                    };
                    let params: Vec<ValType> = function.params().collect();
                    let results: Vec<ValType> = function.results().collect();
                    assert_valtypes(&params, &[ValType::I32]);
                    assert_valtypes(&results, &[ValType::I32]);
                }
                "dealloc" => {
                    let ExternType::Func(function) = export.ty() else {
                        panic!("dealloc is not a function");
                    };
                    let params: Vec<ValType> = function.params().collect();
                    let results: Vec<ValType> = function.results().collect();
                    assert_valtypes(&params, &[ValType::I32, ValType::I32]);
                    assert!(results.is_empty());
                }
                "process" => {
                    let ExternType::Func(function) = export.ty() else {
                        panic!("process is not a function");
                    };
                    let params: Vec<ValType> = function.params().collect();
                    let results: Vec<ValType> = function.results().collect();
                    assert_eq!(params.len(), 6);
                    for param in &params {
                        assert!(ValType::I32.matches(param));
                    }
                    assert_valtypes(&results, &[ValType::I32]);
                }
                other => panic!("unexpected export {other}"),
            }
        }
    }

    #[test]
    fn builds_are_byte_identical() {
        let source = "shader { let offset = 0.25; r = clamp(r + offset, 0.0, 1.0); g = sample_g(1.0, -1.0); }";
        let first = compile_shader(source, &no_params()).unwrap();
        let second = compile_shader(source, &no_params()).unwrap();
        assert_eq!(first.wat, second.wat);
        assert_eq!(first.wasm, second.wasm);
        assert_eq!(first.statements, 3);
        assert_eq!(first.locals, 1);
    }

    #[test]
    fn reports_dsl_error_file_and_position() {
        let error = compile_shader("shader {\n  r = unknown;\n}", &no_params()).unwrap_err();
        assert_eq!(error.code, "invalid_dsl");
        assert_eq!(error.file.as_deref(), Some("effect.ncut"));
        assert_eq!(error.line, Some(2));
        assert_eq!(error.column, Some(7));
    }

    #[test]
    fn compiles_params_into_runtime_loads() {
        let params = vec![EffectParam {
            name: "gain".to_string(),
            default: 0.5,
            min: Some(0.0),
            max: Some(1.0),
            description: String::new(),
            kind: crate::metadata::ParamKind::Float,
            default_value: crate::metadata::ParamValue::Float(0.5),
            label: String::new(),
            group: String::new(),
            unit: String::new(),
            ui: String::new(),
            animatable: true,
            options: Vec::new(),
        }];
        let compiled = compile_shader("shader { r = r * param(\"gain\"); }", &params).unwrap();
        assert!(compiled.wat.contains("f32.load offset=0"));
        assert!(compiled.wat.contains("f32.const 0.5"));
    }
}
