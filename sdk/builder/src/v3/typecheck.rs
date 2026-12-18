//! Type checking and lowering for the v3 effect DSL.

use std::collections::BTreeMap;

use super::ast::{
    AssignOp, AssignTarget, BinaryOp, Block, Expr, ExprKind, Program, Stmt, UnaryOp,
};
use super::ast::PassFormat;
use crate::dsl::DslError;
use crate::metadata::{
    EffectMetadata, EffectMedia, InputRole, OutputDimensions, OutputFormat, ParamKind,
};

pub const MAX_LOCALS_PER_PASS: usize = 256;
pub const MAX_BUFFERS: usize = 32;
pub const MAX_STATES: usize = 32;
pub const MAX_BUFFER_SIZE: usize = 4096;
pub const MAX_TOTAL_BUFFER_FLOATS: usize = 65536;
pub const MAX_TOTAL_STATE_FLOATS: usize = 65536;
pub const MAX_FUNCTIONS: usize = 32;
pub const MAX_PASSES: usize = 8;

/// Value type in the v3 DSL.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum VType {
    Float,
    Bool,
}

impl VType {
    #[must_use]
    pub const fn name(self) -> &'static str {
        match self {
            Self::Float => "float",
            Self::Bool => "bool",
        }
    }

    #[must_use]
    pub const fn wasm_type(self) -> &'static str {
        match self {
            Self::Float => "f32",
            Self::Bool => "i32",
        }
    }
}

/// Fully typed v3 audio program.
#[derive(Debug, Clone, PartialEq)]
pub struct TypedAudioProgram {
    pub states: Vec<TypedState>,
    pub buffers: Vec<TypedBuffer>,
    pub functions: Vec<TypedFunction>,
    pub statements: Vec<TypedStmt>,
    pub local_types: Vec<VType>,
    pub total_statements: usize,
    pub total_locals: usize,
}

/// Fully typed v3 program.
#[derive(Debug, Clone, PartialEq)]
pub struct TypedProgram {
    pub output: PassFormat,
    pub output_decl: TypedOutputDecl,
    pub states: Vec<TypedState>,
    pub buffers: Vec<TypedBuffer>,
    pub functions: Vec<TypedFunction>,
    pub passes: Vec<TypedPass>,
    pub total_statements: usize,
    pub total_locals: usize,
}

/// Type-checked top-level output declaration.
#[derive(Debug, Clone, PartialEq)]
pub struct TypedOutputDecl {
    pub format: PassFormat,
    pub width: Option<TypedExpr>,
    pub height: Option<TypedExpr>,
    pub offset_x: Option<TypedExpr>,
    pub offset_y: Option<TypedExpr>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct TypedBuffer {
    pub name: String,
    pub size: usize,
}

#[derive(Debug, Clone, PartialEq)]
pub struct TypedState {
    pub name: String,
    pub size: usize,
}

#[derive(Debug, Clone, PartialEq)]
pub struct TypedFunction {
    pub name: String,
    pub params: Vec<String>,
    pub body: TypedExpr,
    pub ret: VType,
}

#[derive(Debug, Clone, PartialEq)]
pub struct TypedPass {
    pub name: Option<String>,
    pub format: PassFormat,
    pub statements: Vec<TypedStmt>,
    pub local_types: Vec<VType>,
    pub is_final: bool,
    pub statement_count: usize,
}

/// Typed statement.
#[derive(Debug, Clone, PartialEq)]
pub enum TypedStmt {
    Let {
        local: usize,
        ty: VType,
        expr: TypedExpr,
    },
    Assign {
        target: TypedTarget,
        op: AssignOp,
        expr: TypedExpr,
    },
    If {
        cond: TypedExpr,
        then_stmts: Vec<TypedStmt>,
        else_stmts: Vec<TypedStmt>,
    },
    While {
        cond: TypedExpr,
        body: Vec<TypedStmt>,
    },
    For {
        init: Box<TypedStmt>,
        cond: TypedExpr,
        step: Box<TypedStmt>,
        body: Vec<TypedStmt>,
    },
}

/// Typed assignment destination.
#[derive(Debug, Clone, PartialEq)]
pub enum TypedTarget {
    Local { id: usize, ty: VType },
    Channel(u8),
    AudioOut,
    Buffer { buffer: usize, index: TypedExpr },
    State { state: usize, index: TypedExpr },
}

/// Typed expression with its type.
#[derive(Debug, Clone, PartialEq)]
pub struct TypedExpr {
    pub kind: TypedExprKind,
    pub ty: VType,
}

/// Typed variable reference.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum VarRef {
    Channel(u8),
    X,
    Y,
    Width,
    Height,
    OutWidth,
    OutHeight,
    OriginX,
    OriginY,
    Frame,
    Time,
    Fps,
    Duration,
    Local(usize),
    AudioSample,
    AudioOut,
    AudioChannel,
    AudioChannels,
    AudioIndex,
    AudioFrames,
    AudioSampleRate,
    AudioTime,
    AudioDuration,
}

/// Parameter field load conversion.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ParamLoad {
    F32,
    I32ToF32,
    U32ToF32,
    BoolF32,
    Bool,
}

/// Resolved input reference for `input_*`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InputRef {
    Source,
    Descriptor(usize),
}

/// Math and noise built-in functions.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BuiltinFn {
    Abs,
    Min,
    Max,
    Clamp,
    Mix,
    Floor,
    Ceil,
    Round,
    Trunc,
    Fract,
    Sign,
    Sqrt,
    Pow,
    Exp,
    Exp2,
    Log,
    Log2,
    Log10,
    Sin,
    Cos,
    Tan,
    Asin,
    Acos,
    Atan,
    Atan2,
    Sinh,
    Cosh,
    Tanh,
    Hypot,
    Step,
    Smoothstep,
    Radians,
    Degrees,
    Mod,
    Hash1,
    Hash2,
    Hash3,
    Noise1,
    Noise2,
    Noise3,
    Fbm2,
    Fbm3,
    Worley2,
}

impl BuiltinFn {
    #[must_use]
    pub const fn arity(self) -> usize {
        match self {
            Self::Abs
            | Self::Floor
            | Self::Ceil
            | Self::Round
            | Self::Trunc
            | Self::Fract
            | Self::Sign
            | Self::Sqrt
            | Self::Exp
            | Self::Exp2
            | Self::Log
            | Self::Log2
            | Self::Log10
            | Self::Sin
            | Self::Cos
            | Self::Tan
            | Self::Asin
            | Self::Acos
            | Self::Atan
            | Self::Sinh
            | Self::Cosh
            | Self::Tanh
            | Self::Radians
            | Self::Degrees
            | Self::Hash1 => 1,
            Self::Min
            | Self::Max
            | Self::Pow
            | Self::Atan2
            | Self::Hypot
            | Self::Step
            | Self::Mod
            | Self::Hash2
            | Self::Noise1 => 2,
            Self::Clamp
            | Self::Mix
            | Self::Smoothstep
            | Self::Hash3
            | Self::Noise2
            | Self::Worley2 => 3,
            Self::Fbm2 | Self::Noise3 => 4,
            Self::Fbm3 => 5,
        }
    }
}

/// Typed expression forms.
#[derive(Debug, Clone, PartialEq)]
pub enum TypedExprKind {
    Number(f32),
    ReadVar(VarRef),
    ParamField {
        param: usize,
        field_offset: usize,
        field_size: usize,
        load: ParamLoad,
    },
    ParamEnumIs {
        param: usize,
        option_index: u32,
    },
    ParamCurveEval {
        param: usize,
        t: Box<TypedExpr>,
    },
    ParamGradient {
        param: usize,
        channel: u8,
        t: Box<TypedExpr>,
    },
    ParamLut {
        param: usize,
        channel: u8,
        t: Box<TypedExpr>,
    },
    ParamMatrix {
        param: usize,
        row: Box<TypedExpr>,
        col: Box<TypedExpr>,
    },
    ParamPathCount {
        param: usize,
    },
    ParamPathCoord {
        param: usize,
        axis: u8,
        index: Box<TypedExpr>,
    },
    SampleLegacy {
        channel: u8,
        dx: Box<TypedExpr>,
        dy: Box<TypedExpr>,
    },
    SampleInput {
        channel: u8,
        input: InputRef,
        x: Box<TypedExpr>,
        y: Box<TypedExpr>,
        filter: Box<TypedExpr>,
        wrap: Box<TypedExpr>,
    },
    SampleTemporal {
        channel: u8,
        desc_index: usize,
        dx: Box<TypedExpr>,
        dy: Box<TypedExpr>,
    },
    SamplePass {
        channel: u8,
        pass: usize,
        dx: Box<TypedExpr>,
        dy: Box<TypedExpr>,
        filter: Box<TypedExpr>,
        wrap: Box<TypedExpr>,
    },
    InputAt {
        channel: Box<TypedExpr>,
        frame: Box<TypedExpr>,
    },
    DataU8 {
        desc_index: usize,
        index: Box<TypedExpr>,
    },
    DataF32 {
        desc_index: usize,
        index: Box<TypedExpr>,
    },
    DataLen {
        desc_index: usize,
    },
    InputAvailable {
        input: InputRef,
    },
    InputWidth {
        input: InputRef,
    },
    InputHeight {
        input: InputRef,
    },
    BufferRead {
        buffer: usize,
        index: Box<TypedExpr>,
    },
    StateRead {
        state: usize,
        index: Box<TypedExpr>,
    },
    Math {
        func: BuiltinFn,
        args: Vec<TypedExpr>,
    },
    UserCall {
        func: usize,
        args: Vec<TypedExpr>,
    },
    Unary {
        op: UnaryOp,
        operand: Box<TypedExpr>,
    },
    Binary {
        op: BinaryOp,
        left: Box<TypedExpr>,
        right: Box<TypedExpr>,
    },
    Ternary {
        condition: Box<TypedExpr>,
        then_expr: Box<TypedExpr>,
        else_expr: Box<TypedExpr>,
    },
}

#[derive(Debug, Clone, Copy)]
struct FunctionSig {
    param_count: usize,
    ret: Option<VType>,
    output_safe: bool,
}

fn typecheck_state_declarations(
    program: &Program,
    metadata: &EffectMetadata,
    buffers: &[TypedBuffer],
) -> Result<Vec<TypedState>, DslError> {
    if !metadata.is_v3() {
        if let Some(first) = program.states.first() {
            return Err(DslError::new(
                "`state` declarations require plugin schema `ninocut.plugin/v3`",
                first.line,
                first.column,
            ));
        }
        if metadata.state_bytes != 0 {
            return Err(DslError::new(
                "manifest effect.state_bytes requires plugin schema `ninocut.plugin/v3`",
                1,
                1,
            ));
        }
        return Ok(Vec::new());
    }
    if program.states.len() > MAX_STATES {
        let decl = &program.states[MAX_STATES];
        return Err(DslError::new(
            format!(
                "program declares {} state arrays; at most {MAX_STATES} are allowed",
                program.states.len()
            ),
            decl.line,
            decl.column,
        ));
    }
    let mut states: Vec<TypedState> = Vec::with_capacity(program.states.len());
    let mut total_state_floats: usize = 0;
    for decl in &program.states {
        if decl.name.is_empty() {
            return Err(DslError::new(
                "state name must not be empty",
                decl.line,
                decl.column,
            ));
        }
        if states.iter().any(|existing| existing.name == decl.name) {
            return Err(DslError::new(
                format!("duplicate state `{}`", decl.name),
                decl.line,
                decl.column,
            ));
        }
        if buffers.iter().any(|buffer| buffer.name == decl.name) {
            return Err(DslError::new(
                format!(
                    "state `{}` conflicts with a buffer of the same name",
                    decl.name
                ),
                decl.line,
                decl.column,
            ));
        }
        if decl.size == 0 || decl.size > MAX_BUFFER_SIZE {
            return Err(DslError::new(
                format!(
                    "state `{}` size must be in 1..={MAX_BUFFER_SIZE}",
                    decl.name
                ),
                decl.line,
                decl.column,
            ));
        }
        total_state_floats = total_state_floats.saturating_add(decl.size);
        if total_state_floats > MAX_TOTAL_STATE_FLOATS {
            return Err(DslError::new(
                format!("total state size exceeds {MAX_TOTAL_STATE_FLOATS} floats"),
                decl.line,
                decl.column,
            ));
        }
        states.push(TypedState {
            name: decl.name.clone(),
            size: decl.size,
        });
    }
    let expected_bytes = total_state_floats.saturating_mul(4);
    let manifest_bytes = metadata.state_bytes as usize;
    if manifest_bytes != expected_bytes {
        let (line, column) = program
            .states
            .first()
            .map(|decl| (decl.line, decl.column))
            .unwrap_or((1, 1));
        let message = if total_state_floats == 0 {
            format!(
                "manifest effect.state_bytes is {} but the program declares no `state` arrays (expected 0)",
                metadata.state_bytes
            )
        } else if metadata.state_bytes == 0 {
            format!(
                "manifest effect.state_bytes is missing (0) but the program declares {expected_bytes} state bytes (4 * {total_state_floats} state floats)"
            )
        } else {
            format!(
                "manifest effect.state_bytes ({}) does not match the program's {expected_bytes} state bytes (4 * {total_state_floats} state floats)",
                metadata.state_bytes
            )
        };
        return Err(DslError::new(message, line, column));
    }
    Ok(states)
}

/// Type-checks and lowers a parsed v3 program using the manifest metadata.
pub fn typecheck(program: &Program, metadata: &EffectMetadata) -> Result<TypedProgram, DslError> {
    if metadata.media.is_audio() {
        return Err(DslError::new(
            "audio effect manifests require a top-level `audio { ... }` block, not image `pass`/`shader` DSL",
            1,
            1,
        ));
    }
    if let Some(audio) = &program.audio {
        return Err(DslError::new(
            "`audio` block requires an audio effect manifest (`effect.media = \"audio\"`)",
            audio.line,
            audio.column,
        ));
    }
    if program.passes.is_empty() {
        return Err(DslError::new(
            "program must declare at least one `pass` or `shader` block",
            1,
            1,
        ));
    }
    if program.passes.len() > MAX_PASSES {
        return Err(DslError::new(
            format!(
                "program declares {} passes; at most {MAX_PASSES} are allowed",
                program.passes.len()
            ),
            program.passes[MAX_PASSES].line,
            program.passes[MAX_PASSES].column,
        ));
    }
    if program.buffers.len() > MAX_BUFFERS {
        let decl = &program.buffers[MAX_BUFFERS];
        return Err(DslError::new(
            format!("program declares {} buffers; at most {MAX_BUFFERS} are allowed", program.buffers.len()),
            decl.line,
            decl.column,
        ));
    }
    let mut buffers: Vec<TypedBuffer> = Vec::with_capacity(program.buffers.len());
    let mut total_buffer_floats: usize = 0;
    for decl in &program.buffers {
        if decl.name.is_empty() {
            return Err(DslError::new("buffer name must not be empty", decl.line, decl.column));
        }
        if buffers.iter().any(|existing| existing.name == decl.name) {
            return Err(DslError::new(
                format!("duplicate buffer `{}`", decl.name),
                decl.line,
                decl.column,
            ));
        }
        if decl.size == 0 || decl.size > MAX_BUFFER_SIZE {
            return Err(DslError::new(
                format!("buffer `{}` size must be in 1..={MAX_BUFFER_SIZE}", decl.name),
                decl.line,
                decl.column,
            ));
        }
        total_buffer_floats = total_buffer_floats.saturating_add(decl.size);
        if total_buffer_floats > MAX_TOTAL_BUFFER_FLOATS {
            return Err(DslError::new(
                format!("total buffer size exceeds {MAX_TOTAL_BUFFER_FLOATS} floats"),
                decl.line,
                decl.column,
            ));
        }
        buffers.push(TypedBuffer {
            name: decl.name.clone(),
            size: decl.size,
        });
    }
    let typed_states = typecheck_state_declarations(program, metadata, &buffers)?;

    if program.functions.len() > MAX_FUNCTIONS {
        let decl = &program.functions[MAX_FUNCTIONS];
        return Err(DslError::new(
            format!(
                "program declares {} functions; at most {MAX_FUNCTIONS} are allowed",
                program.functions.len()
            ),
            decl.line,
            decl.column,
        ));
    }
    let mut function_map: BTreeMap<String, usize> = BTreeMap::new();
    for (index, decl) in program.functions.iter().enumerate() {
        if is_reserved_function_name(&decl.name) {
            return Err(DslError::new(
                format!("function name `{}` is reserved for a built-in", decl.name),
                decl.line,
                decl.column,
            ));
        }
        if function_map.insert(decl.name.clone(), index).is_some() {
            return Err(DslError::new(
                format!("duplicate function `{}`", decl.name),
                decl.line,
                decl.column,
            ));
        }
        if decl.params.len() > 64 {
            return Err(DslError::new(
                format!("function `{}` declares more than 64 parameters", decl.name),
                decl.line,
                decl.column,
            ));
        }
        let mut seen_params: Vec<&str> = Vec::new();
        for param in &decl.params {
            if seen_params.iter().any(|existing| *existing == param.as_str()) {
                return Err(DslError::new(
                    format!("function `{}` has duplicate parameter `{param}`", decl.name),
                    decl.line,
                    decl.column,
                ));
            }
            seen_params.push(param.as_str());
        }
    }

    // Build direct call graph and detect recursion before checking bodies.
    let mut graph: Vec<Vec<(usize, usize, usize)>> = vec![Vec::new(); program.functions.len()];
    for (index, decl) in program.functions.iter().enumerate() {
        collect_user_calls(&decl.body, &function_map, &mut graph[index]);
    }
    let mut states = vec![0u8; program.functions.len()];
    let mut order = Vec::with_capacity(program.functions.len());
    for index in 0..program.functions.len() {
        if states[index] == 0 {
            visit_function(
                index,
                &graph,
                &mut states,
                &mut order,
                &program.functions,
            )?;
        }
    }

    let mut sigs: Vec<FunctionSig> = program
        .functions
        .iter()
        .map(|decl| FunctionSig {
            param_count: decl.params.len(),
            ret: None,
            output_safe: false,
        })
        .collect();
    let mut typed_functions: Vec<Option<TypedFunction>> = vec![None; program.functions.len()];
    let empty_pass_names: BTreeMap<String, usize> = BTreeMap::new();
    for index in order {
        let decl = &program.functions[index];
        let params = decl.params.clone();
        let body = {
            let sigs_snapshot = sigs.clone();
            let mut checker = Checker::new(
                metadata,
                &buffers,
                &typed_states,
                &function_map,
                &sigs_snapshot,
                &empty_pass_names,
                None,
                true,
            );
            checker.begin_function(&params)?;
            let checked = checker.check_expr(&decl.body)?;
            (checked, checker.typed_local_types_for_function(&params))
        };
        let (checked, _) = body;
        sigs[index].ret = Some(checked.ty);
        let output_safe = typed_expr_output_safe(&checked, &sigs);
        sigs[index].output_safe = output_safe;
        typed_functions[index] = Some(TypedFunction {
            name: decl.name.clone(),
            params,
            body: checked.clone(),
            ret: checked.ty,
        });
        let _ = checked;
    }
    let functions: Vec<TypedFunction> = typed_functions
        .into_iter()
        .map(|function| function.ok_or_else(|| DslError::new("internal typecheck error", 1, 1)))
        .collect::<Result<Vec<_>, _>>()?;

    let mut pass_names: BTreeMap<String, usize> = BTreeMap::new();
    for (index, pass) in program.passes.iter().enumerate() {
        if let Some(name) = &pass.name {
            if pass_names.insert(name.clone(), index).is_some() {
                return Err(DslError::new(
                    format!("duplicate pass name `{name}`"),
                    pass.line,
                    pass.column,
                ));
            }
        }
    }

    let output_format = program
        .output
        .as_ref()
        .map(|decl| decl.format)
        .unwrap_or(PassFormat::Rgba8);
    if !metadata
        .output
        .formats
        .contains(&to_metadata_output_format(output_format))
    {
        let (line, column) = program
            .output
            .as_ref()
            .map(|decl| (decl.line, decl.column))
            .unwrap_or((1, 1));
        return Err(DslError::new(
            format!(
                "`output` format `{}` is not declared in effect.output.formats in marketplace.json",
                pass_format_name(output_format)
            ),
            line,
            column,
        ));
    }
    let output_decl = match &program.output {
        Some(decl) => {
            let mut checker = Checker::new_output(
                metadata,
                &buffers,
                &typed_states,
                &function_map,
                &sigs,
                &empty_pass_names,
            );
            let width = match &decl.width {
                Some(expr) => Some(checker.check_output_expr(expr, "width")?),
                None => None,
            };
            let height = match &decl.height {
                Some(expr) => Some(checker.check_output_expr(expr, "height")?),
                None => None,
            };
            let offset_x = match &decl.offset_x {
                Some(expr) => Some(checker.check_output_expr(expr, "offset_x")?),
                None => None,
            };
            let offset_y = match &decl.offset_y {
                Some(expr) => Some(checker.check_output_expr(expr, "offset_y")?),
                None => None,
            };
            let mut custom_position: Option<(usize, usize)> = None;
            if let Some(expr) = &decl.width {
                if !is_source_width_expr(expr) && custom_position.is_none() {
                    custom_position = Some((expr.line, expr.column));
                }
            }
            if let Some(expr) = &decl.height {
                if !is_source_height_expr(expr) && custom_position.is_none() {
                    custom_position = Some((expr.line, expr.column));
                }
            }
            if let Some(expr) = &decl.offset_x {
                if !is_zero_literal_expr(expr) && custom_position.is_none() {
                    custom_position = Some((expr.line, expr.column));
                }
            }
            if let Some(expr) = &decl.offset_y {
                if !is_zero_literal_expr(expr) && custom_position.is_none() {
                    custom_position = Some((expr.line, expr.column));
                }
            }
            if let Some((line, column)) = custom_position {
                if metadata.output.dimensions != OutputDimensions::Custom {
                    return Err(DslError::new(
                        "`output` block with custom dimensions or bounds requires `effect.output.dimensions = \"custom\"` in marketplace.json",
                        line,
                        column,
                    ));
                }
            }
            TypedOutputDecl {
                format: output_format,
                width,
                height,
                offset_x,
                offset_y,
            }
        }
        None => TypedOutputDecl {
            format: output_format,
            width: None,
            height: None,
            offset_x: None,
            offset_y: None,
        },
    };
    let mut typed_passes: Vec<TypedPass> = Vec::with_capacity(program.passes.len());
    let last_index = program.passes.len().saturating_sub(1);
    let mut total_statements = 0usize;
    let mut total_locals = 0usize;
    for (index, pass) in program.passes.iter().enumerate() {
        let format = if index == last_index {
            output_format
        } else {
            pass.format.unwrap_or(PassFormat::Rgba8)
        };
        let mut checker = Checker::new(
            metadata,
            &buffers,
            &typed_states,
            &function_map,
            &sigs,
            &pass_names,
            Some(index),
            false,
        );
        let statements = checker.check_block_body(&pass.statements)?;
        let statement_count = checker.statement_count;
        let local_types = checker.local_types;
        total_statements = total_statements.saturating_add(statement_count);
        total_locals = total_locals.saturating_add(local_types.len());
        typed_passes.push(TypedPass {
            name: pass.name.clone(),
            format,
            statements,
            local_types,
            is_final: index == last_index,
            statement_count,
        });
    }

    Ok(TypedProgram {
        output: output_format,
        output_decl,
        states: typed_states,
        buffers,
        functions,
        passes: typed_passes,
        total_statements,
        total_locals,
    })
}

/// Type-checks and lowers an audio DSL program (`audio { ... }`).
pub fn typecheck_audio(
    program: &Program,
    metadata: &EffectMetadata,
) -> Result<TypedAudioProgram, DslError> {
    if metadata.media != EffectMedia::Audio {
        let (line, column) = program
            .audio
            .as_ref()
            .map(|audio| (audio.line, audio.column))
            .unwrap_or((1, 1));
        return Err(DslError::new(
            "audio DSL requires an audio effect manifest (`effect.media = \"audio\"`)",
            line,
            column,
        ));
    }
    let Some(audio) = &program.audio else {
        return Err(DslError::new(
            "audio program must declare a top-level `audio { ... }` block",
            1,
            1,
        ));
    };
    if program.output.is_some() {
        return Err(DslError::new(
            "`audio` block cannot be combined with `output`",
            audio.line,
            audio.column,
        ));
    }
    if let Some(pass) = program.passes.first() {
        return Err(DslError::new(
            "`audio` block cannot be combined with `pass` or `shader`",
            pass.line,
            pass.column,
        ));
    }
    if program.buffers.len() > MAX_BUFFERS {
        let decl = &program.buffers[MAX_BUFFERS];
        return Err(DslError::new(
            format!(
                "program declares {} buffers; at most {MAX_BUFFERS} are allowed",
                program.buffers.len()
            ),
            decl.line,
            decl.column,
        ));
    }
    let mut buffers: Vec<TypedBuffer> = Vec::with_capacity(program.buffers.len());
    let mut total_buffer_floats: usize = 0;
    for decl in &program.buffers {
        if decl.name.is_empty() {
            return Err(DslError::new(
                "buffer name must not be empty",
                decl.line,
                decl.column,
            ));
        }
        if buffers.iter().any(|existing| existing.name == decl.name) {
            return Err(DslError::new(
                format!("duplicate buffer `{}`", decl.name),
                decl.line,
                decl.column,
            ));
        }
        if decl.size == 0 || decl.size > MAX_BUFFER_SIZE {
            return Err(DslError::new(
                format!("buffer `{}` size must be in 1..={MAX_BUFFER_SIZE}", decl.name),
                decl.line,
                decl.column,
            ));
        }
        total_buffer_floats = total_buffer_floats.saturating_add(decl.size);
        if total_buffer_floats > MAX_TOTAL_BUFFER_FLOATS {
            return Err(DslError::new(
                format!("total buffer size exceeds {MAX_TOTAL_BUFFER_FLOATS} floats"),
                decl.line,
                decl.column,
            ));
        }
        buffers.push(TypedBuffer {
            name: decl.name.clone(),
            size: decl.size,
        });
    }
    let typed_states = typecheck_state_declarations(program, metadata, &buffers)?;

    if program.functions.len() > MAX_FUNCTIONS {
        let decl = &program.functions[MAX_FUNCTIONS];
        return Err(DslError::new(
            format!(
                "program declares {} functions; at most {MAX_FUNCTIONS} are allowed",
                program.functions.len()
            ),
            decl.line,
            decl.column,
        ));
    }
    let mut function_map: BTreeMap<String, usize> = BTreeMap::new();
    for (index, decl) in program.functions.iter().enumerate() {
        if is_reserved_function_name(&decl.name) {
            return Err(DslError::new(
                format!("function name `{}` is reserved for a built-in", decl.name),
                decl.line,
                decl.column,
            ));
        }
        if function_map.insert(decl.name.clone(), index).is_some() {
            return Err(DslError::new(
                format!("duplicate function `{}`", decl.name),
                decl.line,
                decl.column,
            ));
        }
        if decl.params.len() > 64 {
            return Err(DslError::new(
                format!("function `{}` declares more than 64 parameters", decl.name),
                decl.line,
                decl.column,
            ));
        }
        let mut seen_params: Vec<&str> = Vec::new();
        for param in &decl.params {
            if seen_params.iter().any(|existing| *existing == param.as_str()) {
                return Err(DslError::new(
                    format!("function `{}` has duplicate parameter `{param}`", decl.name),
                    decl.line,
                    decl.column,
                ));
            }
            seen_params.push(param.as_str());
        }
    }

    let mut graph: Vec<Vec<(usize, usize, usize)>> = vec![Vec::new(); program.functions.len()];
    for (index, decl) in program.functions.iter().enumerate() {
        collect_user_calls(&decl.body, &function_map, &mut graph[index]);
    }
    let mut states = vec![0u8; program.functions.len()];
    let mut order = Vec::with_capacity(program.functions.len());
    for index in 0..program.functions.len() {
        if states[index] == 0 {
            visit_function(
                index,
                &graph,
                &mut states,
                &mut order,
                &program.functions,
            )?;
        }
    }

    let mut sigs: Vec<FunctionSig> = program
        .functions
        .iter()
        .map(|decl| FunctionSig {
            param_count: decl.params.len(),
            ret: None,
            output_safe: false,
        })
        .collect();
    let mut typed_functions: Vec<Option<TypedFunction>> = vec![None; program.functions.len()];
    let empty_pass_names: BTreeMap<String, usize> = BTreeMap::new();
    for index in order {
        let decl = &program.functions[index];
        let params = decl.params.clone();
        let sigs_snapshot = sigs.clone();
        let mut checker = Checker::new_audio(
            metadata,
            &buffers,
            &typed_states,
            &function_map,
            &sigs_snapshot,
            &empty_pass_names,
            None,
            true,
        );
        checker.begin_function(&params)?;
        let checked = checker.check_expr(&decl.body)?;
        sigs[index].ret = Some(checked.ty);
        typed_functions[index] = Some(TypedFunction {
            name: decl.name.clone(),
            params,
            body: checked.clone(),
            ret: checked.ty,
        });
    }
    let functions: Vec<TypedFunction> = typed_functions
        .into_iter()
        .map(|function| function.ok_or_else(|| DslError::new("internal typecheck error", 1, 1)))
        .collect::<Result<Vec<_>, _>>()?;

    let mut checker = Checker::new_audio(
        metadata,
        &buffers,
        &typed_states,
        &function_map,
        &sigs,
        &empty_pass_names,
        None,
        false,
    );
    let statements = checker.check_block_body(&audio.statements)?;
    let statement_count = checker.statement_count;
    let local_types = checker.local_types;
    let total_locals = local_types.len();
    Ok(TypedAudioProgram {
        states: typed_states,
        buffers,
        functions,
        statements,
        local_types,
        total_statements: statement_count,
        total_locals,
    })
}

fn visit_function(
    index: usize,
    graph: &[Vec<(usize, usize, usize)>],
    states: &mut [u8],
    order: &mut Vec<usize>,
    decls: &[super::ast::FunctionDecl],
) -> Result<(), DslError> {
    states[index] = 1;
    for &(callee, line, column) in &graph[index] {
        if states[callee] == 1 {
            return Err(DslError::new(
                format!(
                    "recursive call to function `{}` is not allowed",
                    decls[callee].name
                ),
                line,
                column,
            ));
        }
        if states[callee] == 0 {
            visit_function(callee, graph, states, order, decls)?;
        }
    }
    states[index] = 2;
    order.push(index);
    Ok(())
}

fn collect_user_calls(
    expr: &Expr,
    function_map: &BTreeMap<String, usize>,
    out: &mut Vec<(usize, usize, usize)>,
) {
    match &expr.kind {
        ExprKind::Call { name, args } => {
            if let Some(&index) = function_map.get(name) {
                out.push((index, expr.line, expr.column));
            }
            for arg in args {
                collect_user_calls(arg, function_map, out);
            }
        }
        ExprKind::Unary { operand, .. } => collect_user_calls(operand, function_map, out),
        ExprKind::Binary { left, right, .. } => {
            collect_user_calls(left, function_map, out);
            collect_user_calls(right, function_map, out);
        }
        ExprKind::Ternary {
            condition,
            then_expr,
            else_expr,
        } => {
            collect_user_calls(condition, function_map, out);
            collect_user_calls(then_expr, function_map, out);
            collect_user_calls(else_expr, function_map, out);
        }
        ExprKind::BufferIndex { index, .. } => {
            collect_user_calls(index, function_map, out);
        }
        ExprKind::Number(_) | ExprKind::String(_) | ExprKind::Var(_) => {}
    }
}

fn builtin_math(name: &str) -> Option<BuiltinFn> {
    Some(match name {
        "abs" => BuiltinFn::Abs,
        "min" => BuiltinFn::Min,
        "max" => BuiltinFn::Max,
        "clamp" => BuiltinFn::Clamp,
        "mix" => BuiltinFn::Mix,
        "floor" => BuiltinFn::Floor,
        "ceil" => BuiltinFn::Ceil,
        "round" => BuiltinFn::Round,
        "trunc" => BuiltinFn::Trunc,
        "fract" => BuiltinFn::Fract,
        "sign" => BuiltinFn::Sign,
        "sqrt" => BuiltinFn::Sqrt,
        "pow" => BuiltinFn::Pow,
        "exp" => BuiltinFn::Exp,
        "exp2" => BuiltinFn::Exp2,
        "log" => BuiltinFn::Log,
        "log2" => BuiltinFn::Log2,
        "log10" => BuiltinFn::Log10,
        "sin" => BuiltinFn::Sin,
        "cos" => BuiltinFn::Cos,
        "tan" => BuiltinFn::Tan,
        "asin" => BuiltinFn::Asin,
        "acos" => BuiltinFn::Acos,
        "atan" => BuiltinFn::Atan,
        "atan2" => BuiltinFn::Atan2,
        "sinh" => BuiltinFn::Sinh,
        "cosh" => BuiltinFn::Cosh,
        "tanh" => BuiltinFn::Tanh,
        "hypot" => BuiltinFn::Hypot,
        "step" => BuiltinFn::Step,
        "smoothstep" => BuiltinFn::Smoothstep,
        "radians" => BuiltinFn::Radians,
        "degrees" => BuiltinFn::Degrees,
        "mod" => BuiltinFn::Mod,
        "hash1" => BuiltinFn::Hash1,
        "hash2" => BuiltinFn::Hash2,
        "hash3" => BuiltinFn::Hash3,
        "noise1" => BuiltinFn::Noise1,
        "noise2" => BuiltinFn::Noise2,
        "noise3" => BuiltinFn::Noise3,
        "fbm2" => BuiltinFn::Fbm2,
        "fbm3" => BuiltinFn::Fbm3,
        "worley2" => BuiltinFn::Worley2,
        _ => return None,
    })
}

fn is_channel(name: &str) -> Option<u8> {
    match name {
        "r" => Some(0),
        "g" => Some(1),
        "b" => Some(2),
        "a" => Some(3),
        _ => None,
    }
}

fn builtin_var(name: &str) -> Option<VarRef> {
    if let Some(channel) = is_channel(name) {
        return Some(VarRef::Channel(channel));
    }
    Some(match name {
        "x" => VarRef::X,
        "y" => VarRef::Y,
        "width" => VarRef::Width,
        "height" => VarRef::Height,
        "out_width" => VarRef::OutWidth,
        "out_height" => VarRef::OutHeight,
        "origin_x" => VarRef::OriginX,
        "origin_y" => VarRef::OriginY,
        "frame" => VarRef::Frame,
        "time" => VarRef::Time,
        "fps" => VarRef::Fps,
        "duration" => VarRef::Duration,
        _ => return None,
    })
}

fn audio_builtin_var(name: &str) -> Option<VarRef> {
    Some(match name {
        "sample" => VarRef::AudioSample,
        "out" => VarRef::AudioOut,
        "channel" => VarRef::AudioChannel,
        "channels" => VarRef::AudioChannels,
        "index" => VarRef::AudioIndex,
        "frames" => VarRef::AudioFrames,
        "sample_rate" => VarRef::AudioSampleRate,
        "time" => VarRef::AudioTime,
        "duration" => VarRef::AudioDuration,
        _ => return None,
    })
}

fn is_image_only_var(name: &str) -> bool {
    matches!(
        name,
        "r" | "g"
            | "b"
            | "a"
            | "x"
            | "y"
            | "width"
            | "height"
            | "out_width"
            | "out_height"
            | "origin_x"
            | "origin_y"
            | "frame"
            | "fps"
    )
}

fn is_image_only_function(name: &str) -> bool {
    sample_channel(name).is_some()
        || input_channel(name).is_some()
        || temporal_channel(name).is_some()
        || pass_channel(name).is_some()
        || matches!(
            name,
            "data_u8"
                | "data_f32"
                | "data_len"
                | "input_available"
                | "input_width"
                | "input_height"
        )
}

fn is_reserved_function_name(name: &str) -> bool {
    if builtin_math(name).is_some() {
        return true;
    }
    matches!(
        name,
        "input_at"
            | "param"
            | "param_bool"
            | "param_int"
            | "param_enum"
            | "param_enum_is"
            | "param_x"
            | "param_y"
            | "param_z"
            | "param_w"
            | "param_r"
            | "param_g"
            | "param_b"
            | "param_a"
            | "curve_eval"
            | "gradient_r"
            | "gradient_g"
            | "gradient_b"
            | "gradient_a"
            | "lut_r"
            | "lut_g"
            | "lut_b"
            | "lut_a"
            | "matrix_m"
            | "path_count"
            | "path_x"
            | "path_y"
            | "sample_r"
            | "sample_g"
            | "sample_b"
            | "sample_a"
            | "input_r"
            | "input_g"
            | "input_b"
            | "input_a"
            | "prev_r"
            | "prev_g"
            | "prev_b"
            | "prev_a"
            | "next_r"
            | "next_g"
            | "next_b"
            | "next_a"
            | "pass_r"
            | "pass_g"
            | "pass_b"
            | "pass_a"
            | "data_u8"
            | "data_f32"
            | "data_len"
            | "input_available"
            | "input_width"
            | "input_height"
    )
}

struct Checker<'a> {
    metadata: &'a EffectMetadata,
    buffers: &'a [TypedBuffer],
    state_arrays: &'a [TypedState],
    function_map: &'a BTreeMap<String, usize>,
    function_sigs: &'a [FunctionSig],
    pass_names: &'a BTreeMap<String, usize>,
    pass_index: Option<usize>,
    scopes: Vec<BTreeMap<String, (usize, VType)>>,
    local_types: Vec<VType>,
    next_local: usize,
    is_function: bool,
    audio: bool,
    output_mode: bool,
    statement_count: usize,
}

impl<'a> Checker<'a> {
    fn new(
        metadata: &'a EffectMetadata,
        buffers: &'a [TypedBuffer],
        state_arrays: &'a [TypedState],
        function_map: &'a BTreeMap<String, usize>,
        function_sigs: &'a [FunctionSig],
        pass_names: &'a BTreeMap<String, usize>,
        pass_index: Option<usize>,
        is_function: bool,
    ) -> Self {
        Self::new_mode(
            metadata,
            buffers,
            state_arrays,
            function_map,
            function_sigs,
            pass_names,
            pass_index,
            is_function,
            false,
            false,
        )
    }

    fn new_output(
        metadata: &'a EffectMetadata,
        buffers: &'a [TypedBuffer],
        state_arrays: &'a [TypedState],
        function_map: &'a BTreeMap<String, usize>,
        function_sigs: &'a [FunctionSig],
        pass_names: &'a BTreeMap<String, usize>,
    ) -> Self {
        Self::new_mode(
            metadata,
            buffers,
            state_arrays,
            function_map,
            function_sigs,
            pass_names,
            None,
            false,
            false,
            true,
        )
    }

    #[allow(clippy::too_many_arguments)]
    fn new_audio(
        metadata: &'a EffectMetadata,
        buffers: &'a [TypedBuffer],
        state_arrays: &'a [TypedState],
        function_map: &'a BTreeMap<String, usize>,
        function_sigs: &'a [FunctionSig],
        pass_names: &'a BTreeMap<String, usize>,
        pass_index: Option<usize>,
        is_function: bool,
    ) -> Self {
        Self::new_mode(
            metadata,
            buffers,
            state_arrays,
            function_map,
            function_sigs,
            pass_names,
            pass_index,
            is_function,
            true,
            false,
        )
    }

    #[allow(clippy::too_many_arguments)]
    fn new_mode(
        metadata: &'a EffectMetadata,
        buffers: &'a [TypedBuffer],
        state_arrays: &'a [TypedState],
        function_map: &'a BTreeMap<String, usize>,
        function_sigs: &'a [FunctionSig],
        pass_names: &'a BTreeMap<String, usize>,
        pass_index: Option<usize>,
        is_function: bool,
        audio: bool,
        output_mode: bool,
    ) -> Self {
        Self {
            metadata,
            buffers,
            state_arrays,
            function_map,
            function_sigs,
            pass_names,
            pass_index,
            scopes: vec![BTreeMap::new()],
            local_types: Vec::new(),
            next_local: 0,
            is_function,
            audio,
            output_mode,
            statement_count: 0,
        }
    }

    fn check_output_expr(&mut self, expr: &Expr, field: &str) -> Result<TypedExpr, DslError> {
        let checked = self.check_expr(expr)?;
        if checked.ty != VType::Float {
            return Err(DslError::new(
                format!(
                    "`output` {field} expression must be a float, found {}",
                    checked.ty.name()
                ),
                expr.line,
                expr.column,
            ));
        }
        Ok(checked)
    }

    fn begin_function(&mut self, params: &[String]) -> Result<(), DslError> {
        self.scopes.clear();
        self.scopes.push(BTreeMap::new());
        for (index, name) in params.iter().enumerate() {
            if let Some(scope) = self.scopes.last_mut() {
                scope.insert(name.clone(), (index, VType::Float));
            }
            if self.local_types.len() <= index {
                self.local_types.push(VType::Float);
            }
        }
        self.next_local = params.len();
        Ok(())
    }

    fn typed_local_types_for_function(&self, params: &[String]) -> Vec<VType> {
        let mut types = vec![VType::Float; params.len()];
        types.truncate(self.local_types.len().max(params.len()));
        types
    }

    fn push_scope(&mut self) {
        self.scopes.push(BTreeMap::new());
    }

    fn pop_scope(&mut self) {
        self.scopes.pop();
    }

    fn lookup_local(&self, name: &str) -> Option<(usize, VType)> {
        for scope in self.scopes.iter().rev() {
            if let Some(found) = scope.get(name) {
                return Some(*found);
            }
        }
        None
    }

    fn buffer_index(&self, name: &str) -> Option<usize> {
        self.buffers
            .iter()
            .position(|buffer| buffer.name == name)
    }

    fn state_index(&self, name: &str) -> Option<usize> {
        self.state_arrays
            .iter()
            .position(|state| state.name == name)
    }

    fn param_index(&self, name: &str, line: usize, column: usize) -> Result<usize, DslError> {
        self.metadata
            .params
            .iter()
            .position(|param| param.name == name)
            .ok_or_else(|| {
                DslError::new(
                    format!(
                        "unknown parameter `{name}`; declare it in effect.params in marketplace.json"
                    ),
                    line,
                    column,
                )
            })
    }

    fn check_block_body(&mut self, statements: &[Stmt]) -> Result<Vec<TypedStmt>, DslError> {
        self.push_scope();
        let mut typed = Vec::with_capacity(statements.len());
        for statement in statements {
            match self.check_statement(statement) {
                Ok(statement) => typed.push(statement),
                Err(error) => {
                    self.pop_scope();
                    return Err(error);
                }
            }
        }
        self.pop_scope();
        Ok(typed)
    }

    fn check_block_new_scope(&mut self, block: &Block) -> Result<Vec<TypedStmt>, DslError> {
        self.push_scope();
        let mut typed = Vec::with_capacity(block.statements.len());
        for statement in &block.statements {
            match self.check_statement(statement) {
                Ok(statement) => typed.push(statement),
                Err(error) => {
                    self.pop_scope();
                    return Err(error);
                }
            }
        }
        self.pop_scope();
        Ok(typed)
    }

    fn check_statement(&mut self, statement: &Stmt) -> Result<TypedStmt, DslError> {
        self.statement_count = self.statement_count.saturating_add(1);
        match statement {
            Stmt::Let {
                name,
                name_line,
                name_column,
                expr,
                ..
            } => {
                let is_builtin = if self.audio {
                    audio_builtin_var(name).is_some()
                } else {
                    builtin_var(name).is_some()
                };
                if !self.is_function && is_builtin {
                    return Err(DslError::new(
                        format!("cannot declare local `{name}`: name is a built-in variable"),
                        *name_line,
                        *name_column,
                    ));
                }
                if self.buffer_index(name).is_some() {
                    return Err(DslError::new(
                        format!("cannot declare local `{name}`: name is a buffer"),
                        *name_line,
                        *name_column,
                    ));
                }
                if self.state_index(name).is_some() {
                    return Err(DslError::new(
                        format!("cannot declare local `{name}`: name is a state array"),
                        *name_line,
                        *name_column,
                    ));
                }
                if let Some(scope) = self.scopes.last() {
                    if scope.contains_key(name) {
                        return Err(DslError::new(
                            format!("local `{name}` is already declared in this block"),
                            *name_line,
                            *name_column,
                        ));
                    }
                }
                if self.local_types.len() >= MAX_LOCALS_PER_PASS && !self.is_function {
                    return Err(DslError::new(
                        format!("pass has more than {MAX_LOCALS_PER_PASS} locals"),
                        *name_line,
                        *name_column,
                    ));
                }
                let checked = self.check_expr(expr)?;
                let local = self.next_local;
                self.next_local = self.next_local.saturating_add(1);
                if self.local_types.len() <= local {
                    self.local_types.resize(local + 1, checked.ty);
                } else if let Some(slot) = self.local_types.get_mut(local) {
                    *slot = checked.ty;
                }
                if let Some(scope) = self.scopes.last_mut() {
                    scope.insert(name.clone(), (local, checked.ty));
                }
                let ty = checked.ty;
                Ok(TypedStmt::Let {
                    local,
                    ty,
                    expr: checked,
                })
            }
            Stmt::Assign {
                target,
                op,
                expr,
                line,
                column,
            } => {
                let typed_target = match target {
                    AssignTarget::Name {
                        name,
                        line: target_line,
                        column: target_column,
                    } => self.resolve_name_target(name, *target_line, *target_column)?,
                    AssignTarget::BufferIndex {
                        name,
                        line: target_line,
                        column: target_column,
                        index,
                    } => {
                        let checked_index = self.check_expr(index)?;
                        if let Some(buffer) = self.buffer_index(name) {
                            if checked_index.ty != VType::Float {
                                return Err(DslError::new(
                                    format!(
                                        "buffer index must be a float, found {}",
                                        checked_index.ty.name()
                                    ),
                                    index.line,
                                    index.column,
                                ));
                            }
                            TypedTarget::Buffer {
                                buffer,
                                index: checked_index,
                            }
                        } else if let Some(state) = self.state_index(name) {
                            if checked_index.ty != VType::Float {
                                return Err(DslError::new(
                                    format!(
                                        "state index must be a float, found {}",
                                        checked_index.ty.name()
                                    ),
                                    index.line,
                                    index.column,
                                ));
                            }
                            TypedTarget::State {
                                state,
                                index: checked_index,
                            }
                        } else {
                            return Err(DslError::new(
                                format!("unknown buffer `{name}`"),
                                *target_line,
                                *target_column,
                            ));
                        }
                    }
                };
                let value = self.check_expr(expr)?;
                self.validate_assignment(&typed_target, *op, &value, *line, *column)?;
                Ok(TypedStmt::Assign {
                    target: typed_target,
                    op: *op,
                    expr: value,
                })
            }
            Stmt::If {
                cond,
                then_block,
                else_block,
                ..
            } => {
                let checked_cond = self.check_expr(cond)?;
                if checked_cond.ty != VType::Bool {
                    return Err(DslError::new(
                        format!(
                            "`if` condition must be a bool, found {}",
                            checked_cond.ty.name()
                        ),
                        cond.line,
                        cond.column,
                    ));
                }
                let then_stmts = self.check_block_new_scope(then_block)?;
                let else_stmts = match else_block {
                    Some(block) => self.check_block_new_scope(block)?,
                    None => Vec::new(),
                };
                Ok(TypedStmt::If {
                    cond: checked_cond,
                    then_stmts,
                    else_stmts,
                })
            }
            Stmt::While { cond, body, .. } => {
                let checked_cond = self.check_expr(cond)?;
                if checked_cond.ty != VType::Bool {
                    return Err(DslError::new(
                        format!(
                            "`while` condition must be a bool, found {}",
                            checked_cond.ty.name()
                        ),
                        cond.line,
                        cond.column,
                    ));
                }
                let body = self.check_block_new_scope(body)?;
                Ok(TypedStmt::While {
                    cond: checked_cond,
                    body,
                })
            }
            Stmt::For {
                init,
                cond,
                step_target,
                step_target_line,
                step_target_column,
                step_op,
                step_expr,
                body,
                line,
                column,
            } => {
                self.push_scope();
                let result = (|| -> Result<TypedStmt, DslError> {
                    let typed_init = self.check_statement(init)?;
                    let checked_cond = self.check_expr(cond)?;
                    if checked_cond.ty != VType::Bool {
                        return Err(DslError::new(
                            format!(
                                "`for` condition must be a bool, found {}",
                                checked_cond.ty.name()
                            ),
                            cond.line,
                            cond.column,
                        ));
                    }
                    let step_target_typed = self.resolve_name_target(
                        step_target,
                        *step_target_line,
                        *step_target_column,
                    )?;
                    let checked_step = self.check_expr(step_expr)?;
                    self.validate_assignment(
                        &step_target_typed,
                        *step_op,
                        &checked_step,
                        *line,
                        *column,
                    )?;
                    let step = TypedStmt::Assign {
                        target: step_target_typed,
                        op: *step_op,
                        expr: checked_step,
                    };
                    self.statement_count = self.statement_count.saturating_add(1);
                    let typed_body = self.check_block_new_scope(body)?;
                    Ok(TypedStmt::For {
                        init: Box::new(typed_init),
                        cond: checked_cond,
                        step: Box::new(step),
                        body: typed_body,
                    })
                })();
                self.pop_scope();
                result
            }
        }
    }

    fn resolve_name_target(
        &self,
        name: &str,
        line: usize,
        column: usize,
    ) -> Result<TypedTarget, DslError> {
        if self.audio {
            if name == "out" {
                return Ok(TypedTarget::AudioOut);
            }
            if audio_builtin_var(name).is_some() {
                return Err(DslError::new(
                    format!("cannot assign to read-only built-in `{name}`"),
                    line,
                    column,
                ));
            }
            if let Some((id, ty)) = self.lookup_local(name) {
                return Ok(TypedTarget::Local { id, ty });
            }
            if is_image_only_var(name) {
                return Err(DslError::new(
                    format!(
                        "`{name}` is an image-only built-in variable and is not available in audio effects"
                    ),
                    line,
                    column,
                ));
            }
        } else {
            if let Some(channel) = is_channel(name) {
                return Ok(TypedTarget::Channel(channel));
            }
            if let Some((id, ty)) = self.lookup_local(name) {
                return Ok(TypedTarget::Local { id, ty });
            }
            if let Some(var) = builtin_var(name) {
                let _ = var;
                return Err(DslError::new(
                    format!("cannot assign to read-only built-in `{name}`"),
                    line,
                    column,
                ));
            }
        }
        if self.buffer_index(name).is_some() {
            return Err(DslError::new(
                format!("cannot assign to buffer `{name}`; use `{name}[index]`"),
                line,
                column,
            ));
        }
        if self.state_index(name).is_some() {
            return Err(DslError::new(
                format!("cannot assign to state array `{name}`; use `{name}[index]`"),
                line,
                column,
            ));
        }
        Err(DslError::new(
            format!("unknown variable `{name}`; declare it with `let` before assigning"),
            line,
            column,
        ))
    }

    fn validate_assignment(
        &self,
        target: &TypedTarget,
        op: AssignOp,
        value: &TypedExpr,
        line: usize,
        column: usize,
    ) -> Result<(), DslError> {
        match target {
            TypedTarget::Local { ty, .. } => {
                if op == AssignOp::Set {
                    if value.ty != *ty {
                        return Err(DslError::new(
                            format!(
                                "cannot assign {} value to {} local",
                                value.ty.name(),
                                ty.name()
                            ),
                            line,
                            column,
                        ));
                    }
                } else if *ty != VType::Float || value.ty != VType::Float {
                    return Err(DslError::new(
                        "compound assignment requires float operands",
                        line,
                        column,
                    ));
                }
            }
            TypedTarget::Channel(_)
            | TypedTarget::AudioOut
            | TypedTarget::Buffer { .. }
            | TypedTarget::State { .. } => {
                if value.ty != VType::Float {
                    return Err(DslError::new(
                        format!(
                            "assignment value must be a float, found {}",
                            value.ty.name()
                        ),
                        line,
                        column,
                    ));
                }
            }
        }
        Ok(())
    }

    fn check_expr(&mut self, expr: &Expr) -> Result<TypedExpr, DslError> {
        match &expr.kind {
            ExprKind::Number(value) => Ok(TypedExpr {
                kind: TypedExprKind::Number(*value),
                ty: VType::Float,
            }),
            ExprKind::String(_) => Err(DslError::new(
                "string literal is only allowed as a builtin argument",
                expr.line,
                expr.column,
            )),
            ExprKind::Var(name) => {
                if self.output_mode {
                    if matches!(name.as_str(), "x" | "y") {
                        return Err(DslError::new(
                            format!("`{name}` cannot be used in `output` expressions"),
                            expr.line,
                            expr.column,
                        ));
                    }
                    if is_channel(name).is_some() {
                        return Err(DslError::new(
                            format!(
                                "channel variable `{name}` cannot be used in `output` expressions"
                            ),
                            expr.line,
                            expr.column,
                        ));
                    }
                    if matches!(
                        name.as_str(),
                        "out_width" | "out_height" | "origin_x" | "origin_y"
                    ) {
                        return Err(DslError::new(
                            format!("`{name}` cannot be used in `output` expressions"),
                            expr.line,
                            expr.column,
                        ));
                    }
                    if let Some(var) = builtin_var(name) {
                        return Ok(TypedExpr {
                            kind: TypedExprKind::ReadVar(var),
                            ty: VType::Float,
                        });
                    }
                    if audio_builtin_var(name).is_some() {
                        return Err(DslError::new(
                            format!("`{name}` is only available in audio effects"),
                            expr.line,
                            expr.column,
                        ));
                    }
                    return Err(DslError::new(
                        format!("unknown variable `{name}` in `output` expression"),
                        expr.line,
                        expr.column,
                    ));
                }
                if let Some((id, ty)) = self.lookup_local(name) {
                    return Ok(TypedExpr {
                        kind: TypedExprKind::ReadVar(VarRef::Local(id)),
                        ty,
                    });
                }
                if self.audio {
                    if let Some(var) = audio_builtin_var(name) {
                        return Ok(TypedExpr {
                            kind: TypedExprKind::ReadVar(var),
                            ty: VType::Float,
                        });
                    }
                    if is_image_only_var(name) {
                        return Err(DslError::new(
                            format!(
                                "`{name}` is an image-only built-in variable and is not available in audio effects"
                            ),
                            expr.line,
                            expr.column,
                        ));
                    }
                } else {
                    if let Some(var) = builtin_var(name) {
                        return Ok(TypedExpr {
                            kind: TypedExprKind::ReadVar(var),
                            ty: VType::Float,
                        });
                    }
                    if audio_builtin_var(name).is_some() {
                        return Err(DslError::new(
                            format!("`{name}` is only available in audio effects"),
                            expr.line,
                            expr.column,
                        ));
                    }
                }
                Err(DslError::new(
                    format!("unknown variable `{name}`"),
                    expr.line,
                    expr.column,
                ))
            }
            ExprKind::BufferIndex { name, index } => {
                if self.output_mode {
                    if self.state_index(name).is_some() {
                        return Err(DslError::new(
                            "state reads cannot be used in `output` expressions",
                            expr.line,
                            expr.column,
                        ));
                    }
                    return Err(DslError::new(
                        "buffer reads cannot be used in `output` expressions",
                        expr.line,
                        expr.column,
                    ));
                }
                let checked_index = self.check_expr(index)?;
                if let Some(buffer) = self.buffer_index(name) {
                    if checked_index.ty != VType::Float {
                        return Err(DslError::new(
                            format!(
                                "buffer index must be a float, found {}",
                                checked_index.ty.name()
                            ),
                            index.line,
                            index.column,
                        ));
                    }
                    return Ok(TypedExpr {
                        kind: TypedExprKind::BufferRead {
                            buffer,
                            index: Box::new(checked_index),
                        },
                        ty: VType::Float,
                    });
                }
                if let Some(state) = self.state_index(name) {
                    if checked_index.ty != VType::Float {
                        return Err(DslError::new(
                            format!(
                                "state index must be a float, found {}",
                                checked_index.ty.name()
                            ),
                            index.line,
                            index.column,
                        ));
                    }
                    return Ok(TypedExpr {
                        kind: TypedExprKind::StateRead {
                            state,
                            index: Box::new(checked_index),
                        },
                        ty: VType::Float,
                    });
                }
                Err(DslError::new(
                    format!("unknown buffer `{name}`"),
                    expr.line,
                    expr.column,
                ))
            }
            ExprKind::Unary { op, operand } => {
                let checked = self.check_expr(operand)?;
                let ty = match op {
                    UnaryOp::Neg => {
                        if checked.ty != VType::Float {
                            return Err(DslError::new(
                                format!(
                                    "unary `-` requires a float, found {}",
                                    checked.ty.name()
                                ),
                                expr.line,
                                expr.column,
                            ));
                        }
                        VType::Float
                    }
                    UnaryOp::Not => {
                        if checked.ty != VType::Bool {
                            return Err(DslError::new(
                                format!(
                                    "unary `!` requires a bool, found {}",
                                    checked.ty.name()
                                ),
                                expr.line,
                                expr.column,
                            ));
                        }
                        VType::Bool
                    }
                };
                Ok(TypedExpr {
                    kind: TypedExprKind::Unary {
                        op: *op,
                        operand: Box::new(checked),
                    },
                    ty,
                })
            }
            ExprKind::Binary { op, left, right } => {
                let checked_left = self.check_expr(left)?;
                let checked_right = self.check_expr(right)?;
                let ty = match op {
                    BinaryOp::Add
                    | BinaryOp::Sub
                    | BinaryOp::Mul
                    | BinaryOp::Div
                    | BinaryOp::Rem => {
                        if checked_left.ty != VType::Float || checked_right.ty != VType::Float {
                            return Err(DslError::new(
                                format!(
                                    "operator `{}` requires float operands, found {} and {}",
                                    op.symbol(),
                                    checked_left.ty.name(),
                                    checked_right.ty.name()
                                ),
                                expr.line,
                                expr.column,
                            ));
                        }
                        VType::Float
                    }
                    BinaryOp::Lt | BinaryOp::Le | BinaryOp::Gt | BinaryOp::Ge => {
                        if checked_left.ty != VType::Float || checked_right.ty != VType::Float {
                            return Err(DslError::new(
                                format!(
                                    "operator `{}` requires float operands, found {} and {}",
                                    op.symbol(),
                                    checked_left.ty.name(),
                                    checked_right.ty.name()
                                ),
                                expr.line,
                                expr.column,
                            ));
                        }
                        VType::Bool
                    }
                    BinaryOp::Eq | BinaryOp::Ne => {
                        if checked_left.ty != checked_right.ty {
                            return Err(DslError::new(
                                format!(
                                    "operator `{}` requires matching operand types, found {} and {}",
                                    op.symbol(),
                                    checked_left.ty.name(),
                                    checked_right.ty.name()
                                ),
                                expr.line,
                                expr.column,
                            ));
                        }
                        VType::Bool
                    }
                    BinaryOp::And | BinaryOp::Or => {
                        if checked_left.ty != VType::Bool || checked_right.ty != VType::Bool {
                            return Err(DslError::new(
                                format!(
                                    "operator `{}` requires bool operands, found {} and {}",
                                    op.symbol(),
                                    checked_left.ty.name(),
                                    checked_right.ty.name()
                                ),
                                expr.line,
                                expr.column,
                            ));
                        }
                        VType::Bool
                    }
                };
                Ok(TypedExpr {
                    kind: TypedExprKind::Binary {
                        op: *op,
                        left: Box::new(checked_left),
                        right: Box::new(checked_right),
                    },
                    ty,
                })
            }
            ExprKind::Ternary {
                condition,
                then_expr,
                else_expr,
            } => {
                let checked_condition = self.check_expr(condition)?;
                if checked_condition.ty != VType::Bool {
                    return Err(DslError::new(
                        format!(
                            "ternary condition must be a bool, found {}",
                            checked_condition.ty.name()
                        ),
                        condition.line,
                        condition.column,
                    ));
                }
                let checked_then = self.check_expr(then_expr)?;
                let checked_else = self.check_expr(else_expr)?;
                if checked_then.ty != checked_else.ty {
                    return Err(DslError::new(
                        format!(
                            "ternary branches must have the same type, found {} and {}",
                            checked_then.ty.name(),
                            checked_else.ty.name()
                        ),
                        expr.line,
                        expr.column,
                    ));
                }
                let ty = checked_then.ty;
                Ok(TypedExpr {
                    kind: TypedExprKind::Ternary {
                        condition: Box::new(checked_condition),
                        then_expr: Box::new(checked_then),
                        else_expr: Box::new(checked_else),
                    },
                    ty,
                })
            }
            ExprKind::Call { name, args } => self.check_call(name, args, expr.line, expr.column),
        }
    }

    fn expect_string_arg(&self, name: &str, args: &[Expr], index: usize) -> Result<String, DslError> {
        let Some(arg) = args.get(index) else {
            return Err(DslError::new(
                format!("`{name}` expects a string literal argument"),
                1,
                1,
            ));
        };
        match &arg.kind {
            ExprKind::String(value) => Ok(value.clone()),
            _ => Err(DslError::new(
                format!(
                    "`{name}` argument {} must be a string literal",
                    index + 1
                ),
                arg.line,
                arg.column,
            )),
        }
    }

    fn expect_float_arg(&mut self, name: &str, args: &[Expr], index: usize) -> Result<TypedExpr, DslError> {
        let Some(arg) = args.get(index) else {
            return Err(DslError::new(
                format!("`{name}` is missing argument {}", index + 1),
                1,
                1,
            ));
        };
        let checked = self.check_expr(arg)?;
        if checked.ty != VType::Float {
            return Err(DslError::new(
                format!(
                    "`{name}` argument {} must be a float, found {}",
                    index + 1,
                    checked.ty.name()
                ),
                arg.line,
                arg.column,
            ));
        }
        Ok(checked)
    }

    fn expect_arity(
        &self,
        name: &str,
        args: &[Expr],
        expected: usize,
        line: usize,
        column: usize,
    ) -> Result<(), DslError> {
        if args.len() != expected {
            return Err(DslError::new(
                format!(
                    "`{name}` expects {expected} argument{}, found {}",
                    if expected == 1 { "" } else { "s" },
                    args.len()
                ),
                line,
                column,
            ));
        }
        Ok(())
    }

    fn check_call(
        &mut self,
        name: &str,
        args: &[Expr],
        line: usize,
        column: usize,
    ) -> Result<TypedExpr, DslError> {
        if self.output_mode && is_output_disallowed_call(name) {
            return Err(DslError::new(
                format!("`{name}` cannot be used in `output` expressions"),
                line,
                column,
            ));
        }
        if name == "input_at" {
            if !self.audio {
                return Err(DslError::new(
                    "`input_at` is only available in audio effects",
                    line,
                    column,
                ));
            }
            self.expect_arity(name, args, 2, line, column)?;
            let channel = self.expect_float_arg(name, args, 0)?;
            let frame = self.expect_float_arg(name, args, 1)?;
            return Ok(TypedExpr {
                kind: TypedExprKind::InputAt {
                    channel: Box::new(channel),
                    frame: Box::new(frame),
                },
                ty: VType::Float,
            });
        }
        if self.audio && is_image_only_function(name) {
            return Err(DslError::new(
                format!(
                    "`{name}` is an image-only built-in function and is not available in audio effects"
                ),
                line,
                column,
            ));
        }
        if matches!(name, "input_available" | "input_width" | "input_height") {
            self.expect_arity(name, args, 1, line, column)?;
            let input_name = self.expect_string_arg(name, args, 0)?;
            let input = if input_name == "source" {
                InputRef::Source
            } else if let Some((input_index, _)) = self.find_input(&input_name) {
                InputRef::Descriptor(input_index + 1)
            } else {
                return Err(DslError::new(
                    format!("unknown input `{input_name}` in `{name}`"),
                    line,
                    column,
                ));
            };
            let (kind, ty) = match name {
                "input_available" => (TypedExprKind::InputAvailable { input }, VType::Bool),
                "input_width" => (TypedExprKind::InputWidth { input }, VType::Float),
                _ => (TypedExprKind::InputHeight { input }, VType::Float),
            };
            return Ok(TypedExpr { kind, ty });
        }
        if let Some(channel) = sample_channel(name) {
            self.expect_arity(name, args, 2, line, column)?;
            let dx = self.expect_float_arg(name, args, 0)?;
            let dy = self.expect_float_arg(name, args, 1)?;
            return Ok(TypedExpr {
                kind: TypedExprKind::SampleLegacy {
                    channel,
                    dx: Box::new(dx),
                    dy: Box::new(dy),
                },
                ty: VType::Float,
            });
        }
        if let Some(channel) = input_channel(name) {
            self.expect_arity(name, args, 5, line, column)?;
            let input_name = self.expect_string_arg(name, args, 0)?;
            let x = self.expect_float_arg(name, args, 1)?;
            let y = self.expect_float_arg(name, args, 2)?;
            let filter = self.expect_float_arg(name, args, 3)?;
            let wrap = self.expect_float_arg(name, args, 4)?;
            let input = if input_name == "source" {
                InputRef::Source
            } else if let Some((input_index, input)) = self.find_input(&input_name) {
                if !input.role.is_image() {
                    return Err(DslError::new(
                        format!(
                            "`{name}` cannot sample input `{input_name}` with role `{}`",
                            input.role.name()
                        ),
                        line,
                        column,
                    ));
                }
                InputRef::Descriptor(input_index + 1)
            } else {
                return Err(DslError::new(
                    format!("unknown input `{input_name}` in `{name}`"),
                    line,
                    column,
                ));
            };
            return Ok(TypedExpr {
                kind: TypedExprKind::SampleInput {
                    channel,
                    input,
                    x: Box::new(x),
                    y: Box::new(y),
                    filter: Box::new(filter),
                    wrap: Box::new(wrap),
                },
                ty: VType::Float,
            });
        }
        if let Some((channel, is_prev)) = temporal_channel(name) {
            self.expect_arity(name, args, 2, line, column)?;
            let dx = self.expect_float_arg(name, args, 0)?;
            let dy = self.expect_float_arg(name, args, 1)?;
            let role = if is_prev {
                InputRole::PreviousFrame
            } else {
                InputRole::NextFrame
            };
            let Some((input_index, _)) = self
                .metadata
                .inputs
                .iter()
                .enumerate()
                .find(|(_, input)| input.role == role)
            else {
                return Err(DslError::new(
                    format!(
                        "`{name}` requires a `{}` input to be declared in marketplace.json",
                        role.name()
                    ),
                    line,
                    column,
                ));
            };
            return Ok(TypedExpr {
                kind: TypedExprKind::SampleTemporal {
                    channel,
                    desc_index: input_index + 1,
                    dx: Box::new(dx),
                    dy: Box::new(dy),
                },
                ty: VType::Float,
            });
        }
        if let Some(channel) = pass_channel(name) {
            self.expect_arity(name, args, 5, line, column)?;
            let pass_name = self.expect_string_arg(name, args, 0)?;
            let dx = self.expect_float_arg(name, args, 1)?;
            let dy = self.expect_float_arg(name, args, 2)?;
            let filter = self.expect_float_arg(name, args, 3)?;
            let wrap = self.expect_float_arg(name, args, 4)?;
            if self.is_function {
                return Err(DslError::new(
                    format!("`{name}` cannot be used inside a function"),
                    line,
                    column,
                ));
            }
            let Some(&pass_index) = self.pass_names.get(&pass_name) else {
                return Err(DslError::new(
                    format!("unknown pass `{pass_name}` in `{name}`"),
                    line,
                    column,
                ));
            };
            let Some(current) = self.pass_index else {
                return Err(DslError::new(
                    format!("`{name}` cannot be used inside a function"),
                    line,
                    column,
                ));
            };
            if pass_index >= current {
                return Err(DslError::new(
                    format!(
                        "`{name}` can only sample an earlier named pass, not `{pass_name}`"
                    ),
                    line,
                    column,
                ));
            }
            return Ok(TypedExpr {
                kind: TypedExprKind::SamplePass {
                    channel,
                    pass: pass_index,
                    dx: Box::new(dx),
                    dy: Box::new(dy),
                    filter: Box::new(filter),
                    wrap: Box::new(wrap),
                },
                ty: VType::Float,
            });
        }
        if let Some((_channel, alias)) = param_component_fn(name) {
            self.expect_arity(name, args, 1, line, column)?;
            let param_name = self.expect_string_arg(name, args, 0)?;
            let param_index = self.param_index(&param_name, line, column)?;
            let param = &self.metadata.params[param_index];
            let component = match alias {
                ParamComponentAlias::Axis(index) => index,
                ParamComponentAlias::ColorChannel(index) => index,
            };
            let valid = match alias {
                ParamComponentAlias::ColorChannel(_) => param.kind == ParamKind::Color,
                ParamComponentAlias::Axis(_) => matches!(
                    param.kind,
                    ParamKind::Color | ParamKind::Vec2 | ParamKind::Vec3 | ParamKind::Vec4
                ),
            };
            if !valid {
                return Err(DslError::new(
                    format!(
                        "`{name}` requires a compatible colour or vector parameter, found `{}`",
                        param.kind.name()
                    ),
                    line,
                    column,
                ));
            }
            let dimension = match param.kind {
                ParamKind::Vec2 => 2,
                ParamKind::Vec3 => 3,
                _ => 4,
            };
            if component >= dimension {
                return Err(DslError::new(
                    format!(
                        "`{name}` component {} is not available on `{}` parameter `{param_name}`",
                        component + 1,
                        param.kind.name()
                    ),
                    line,
                    column,
                ));
            }
            return Ok(TypedExpr {
                kind: TypedExprKind::ParamField {
                    param: param_index,
                    field_offset: component * 4,
                    field_size: 4,
                    load: ParamLoad::F32,
                },
                ty: VType::Float,
            });
        }
        match name {
            "param" => {
                self.expect_arity(name, args, 1, line, column)?;
                let param_name = self.expect_string_arg(name, args, 0)?;
                let param_index = self.param_index(&param_name, line, column)?;
                let param = &self.metadata.params[param_index];
                let load = match param.kind {
                    ParamKind::Float => ParamLoad::F32,
                    ParamKind::Int => ParamLoad::I32ToF32,
                    ParamKind::Bool => ParamLoad::BoolF32,
                    ParamKind::Enum => ParamLoad::U32ToF32,
                    other => {
                        return Err(DslError::new(
                            format!(
                                "`param` only supports float, int, bool, and enum parameters; `{param_name}` is `{}`",
                                other.name()
                            ),
                            line,
                            column,
                        ));
                    }
                };
                return Ok(TypedExpr {
                    kind: TypedExprKind::ParamField {
                        param: param_index,
                        field_offset: 0,
                        field_size: 4,
                        load,
                    },
                    ty: VType::Float,
                });
            }
            "param_bool" => {
                self.expect_arity(name, args, 1, line, column)?;
                let param_name = self.expect_string_arg(name, args, 0)?;
                let param_index = self.param_index(&param_name, line, column)?;
                if self.metadata.params[param_index].kind != ParamKind::Bool {
                    return Err(DslError::new(
                        format!("`param_bool` requires a bool parameter, `{param_name}` is not"),
                        line,
                        column,
                    ));
                }
                return Ok(TypedExpr {
                    kind: TypedExprKind::ParamField {
                        param: param_index,
                        field_offset: 0,
                        field_size: 4,
                        load: ParamLoad::Bool,
                    },
                    ty: VType::Bool,
                });
            }
            "param_int" => {
                self.expect_arity(name, args, 1, line, column)?;
                let param_name = self.expect_string_arg(name, args, 0)?;
                let param_index = self.param_index(&param_name, line, column)?;
                if self.metadata.params[param_index].kind != ParamKind::Int {
                    return Err(DslError::new(
                        format!("`param_int` requires an int parameter, `{param_name}` is not"),
                        line,
                        column,
                    ));
                }
                return Ok(TypedExpr {
                    kind: TypedExprKind::ParamField {
                        param: param_index,
                        field_offset: 0,
                        field_size: 4,
                        load: ParamLoad::I32ToF32,
                    },
                    ty: VType::Float,
                });
            }
            "param_enum" => {
                self.expect_arity(name, args, 1, line, column)?;
                let param_name = self.expect_string_arg(name, args, 0)?;
                let param_index = self.param_index(&param_name, line, column)?;
                if self.metadata.params[param_index].kind != ParamKind::Enum {
                    return Err(DslError::new(
                        format!("`param_enum` requires an enum parameter, `{param_name}` is not"),
                        line,
                        column,
                    ));
                }
                return Ok(TypedExpr {
                    kind: TypedExprKind::ParamField {
                        param: param_index,
                        field_offset: 0,
                        field_size: 4,
                        load: ParamLoad::U32ToF32,
                    },
                    ty: VType::Float,
                });
            }
            "param_enum_is" => {
                self.expect_arity(name, args, 2, line, column)?;
                let param_name = self.expect_string_arg(name, args, 0)?;
                let option = self.expect_string_arg(name, args, 1)?;
                let param_index = self.param_index(&param_name, line, column)?;
                let param = &self.metadata.params[param_index];
                if param.kind != ParamKind::Enum {
                    return Err(DslError::new(
                        format!("`param_enum_is` requires an enum parameter, `{param_name}` is not"),
                        line,
                        column,
                    ));
                }
                let Some(option_index) = param.options.iter().position(|candidate| *candidate == option) else {
                    return Err(DslError::new(
                        format!("unknown option `{option}` for enum parameter `{param_name}`"),
                        line,
                        column,
                    ));
                };
                return Ok(TypedExpr {
                    kind: TypedExprKind::ParamEnumIs {
                        param: param_index,
                        option_index: option_index as u32,
                    },
                    ty: VType::Bool,
                });
            }
            "curve_eval" => {
                self.expect_arity(name, args, 2, line, column)?;
                let param_name = self.expect_string_arg(name, args, 0)?;
                let t = self.expect_float_arg(name, args, 1)?;
                let param_index = self.param_index(&param_name, line, column)?;
                if self.metadata.params[param_index].kind != ParamKind::Curve {
                    return Err(DslError::new(
                        format!("`curve_eval` requires a curve parameter, `{param_name}` is not"),
                        line,
                        column,
                    ));
                }
                return Ok(TypedExpr {
                    kind: TypedExprKind::ParamCurveEval {
                        param: param_index,
                        t: Box::new(t),
                    },
                    ty: VType::Float,
                });
            }
            "gradient_r" | "gradient_g" | "gradient_b" | "gradient_a" => {
                let channel = match name {
                    "gradient_r" => 0,
                    "gradient_g" => 1,
                    "gradient_b" => 2,
                    _ => 3,
                };
                self.expect_arity(name, args, 2, line, column)?;
                let param_name = self.expect_string_arg(name, args, 0)?;
                let t = self.expect_float_arg(name, args, 1)?;
                let param_index = self.param_index(&param_name, line, column)?;
                if self.metadata.params[param_index].kind != ParamKind::Gradient {
                    return Err(DslError::new(
                        format!("`{name}` requires a gradient parameter, `{param_name}` is not"),
                        line,
                        column,
                    ));
                }
                return Ok(TypedExpr {
                    kind: TypedExprKind::ParamGradient {
                        param: param_index,
                        channel,
                        t: Box::new(t),
                    },
                    ty: VType::Float,
                });
            }
            "lut_r" | "lut_g" | "lut_b" | "lut_a" => {
                let channel = match name {
                    "lut_r" => 0,
                    "lut_g" => 1,
                    "lut_b" => 2,
                    _ => 3,
                };
                self.expect_arity(name, args, 2, line, column)?;
                let param_name = self.expect_string_arg(name, args, 0)?;
                let t = self.expect_float_arg(name, args, 1)?;
                let param_index = self.param_index(&param_name, line, column)?;
                if self.metadata.params[param_index].kind != ParamKind::Lut {
                    return Err(DslError::new(
                        format!("`{name}` requires a lut parameter, `{param_name}` is not"),
                        line,
                        column,
                    ));
                }
                return Ok(TypedExpr {
                    kind: TypedExprKind::ParamLut {
                        param: param_index,
                        channel,
                        t: Box::new(t),
                    },
                    ty: VType::Float,
                });
            }
            "matrix_m" => {
                self.expect_arity(name, args, 3, line, column)?;
                let param_name = self.expect_string_arg(name, args, 0)?;
                let row = self.expect_float_arg(name, args, 1)?;
                let col = self.expect_float_arg(name, args, 2)?;
                let param_index = self.param_index(&param_name, line, column)?;
                if self.metadata.params[param_index].kind != ParamKind::Matrix {
                    return Err(DslError::new(
                        format!("`matrix_m` requires a matrix parameter, `{param_name}` is not"),
                        line,
                        column,
                    ));
                }
                return Ok(TypedExpr {
                    kind: TypedExprKind::ParamMatrix {
                        param: param_index,
                        row: Box::new(row),
                        col: Box::new(col),
                    },
                    ty: VType::Float,
                });
            }
            "path_count" => {
                self.expect_arity(name, args, 1, line, column)?;
                let param_name = self.expect_string_arg(name, args, 0)?;
                let param_index = self.param_index(&param_name, line, column)?;
                if self.metadata.params[param_index].kind != ParamKind::Path {
                    return Err(DslError::new(
                        format!("`path_count` requires a path parameter, `{param_name}` is not"),
                        line,
                        column,
                    ));
                }
                return Ok(TypedExpr {
                    kind: TypedExprKind::ParamPathCount {
                        param: param_index,
                    },
                    ty: VType::Float,
                });
            }
            "path_x" | "path_y" => {
                let axis = if name == "path_x" { 0u8 } else { 1u8 };
                self.expect_arity(name, args, 2, line, column)?;
                let param_name = self.expect_string_arg(name, args, 0)?;
                let index = self.expect_float_arg(name, args, 1)?;
                let param_index = self.param_index(&param_name, line, column)?;
                if self.metadata.params[param_index].kind != ParamKind::Path {
                    return Err(DslError::new(
                        format!("`{name}` requires a path parameter, `{param_name}` is not"),
                        line,
                        column,
                    ));
                }
                return Ok(TypedExpr {
                    kind: TypedExprKind::ParamPathCoord {
                        param: param_index,
                        axis,
                        index: Box::new(index),
                    },
                    ty: VType::Float,
                });
            }
            "data_u8" | "data_f32" => {
                self.expect_arity(name, args, 2, line, column)?;
                let input_name = self.expect_string_arg(name, args, 0)?;
                let index = self.expect_float_arg(name, args, 1)?;
                let Some((input_index, input)) = self.find_input(&input_name) else {
                    return Err(DslError::new(
                        format!("unknown input `{input_name}` in `{name}`"),
                        line,
                        column,
                    ));
                };
                if input.role != InputRole::Data {
                    return Err(DslError::new(
                        format!("`{name}` requires a data-role input, `{input_name}` is not"),
                        line,
                        column,
                    ));
                }
                let kind = if name == "data_u8" {
                    TypedExprKind::DataU8 {
                        desc_index: input_index + 1,
                        index: Box::new(index),
                    }
                } else {
                    TypedExprKind::DataF32 {
                        desc_index: input_index + 1,
                        index: Box::new(index),
                    }
                };
                return Ok(TypedExpr { kind, ty: VType::Float });
            }
            "data_len" => {
                self.expect_arity(name, args, 1, line, column)?;
                let input_name = self.expect_string_arg(name, args, 0)?;
                let Some((input_index, input)) = self.find_input(&input_name) else {
                    return Err(DslError::new(
                        format!("unknown input `{input_name}` in `{name}`"),
                        line,
                        column,
                    ));
                };
                if input.role != InputRole::Data {
                    return Err(DslError::new(
                        format!("`data_len` requires a data-role input, `{input_name}` is not"),
                        line,
                        column,
                    ));
                }
                return Ok(TypedExpr {
                    kind: TypedExprKind::DataLen {
                        desc_index: input_index + 1,
                    },
                    ty: VType::Float,
                });
            }
            _ => {}
        }

        if let Some(func) = builtin_math(name) {
            let expected = func.arity();
            self.expect_arity(name, args, expected, line, column)?;
            let mut typed_args = Vec::with_capacity(args.len());
            for index in 0..args.len() {
                typed_args.push(self.expect_float_arg(name, args, index)?);
            }
            return Ok(TypedExpr {
                kind: TypedExprKind::Math {
                    func,
                    args: typed_args,
                },
                ty: VType::Float,
            });
        }

        if let Some(&function_index) = self.function_map.get(name) {
            let sig = self
                .function_sigs
                .get(function_index)
                .copied()
                .ok_or_else(|| DslError::new("internal function signature error", line, column))?;
            self.expect_arity(name, args, sig.param_count, line, column)?;
            let mut typed_args = Vec::with_capacity(args.len());
            for index in 0..args.len() {
                typed_args.push(self.expect_float_arg(name, args, index)?);
            }
            let Some(ret) = sig.ret else {
                return Err(DslError::new(
                    format!("function `{name}` has an unresolved return type"),
                    line,
                    column,
                ));
            };
            if self.output_mode && !sig.output_safe {
                return Err(DslError::new(
                    format!(
                        "function `{name}` cannot be used in `output` expressions because it references pass pixel, sample, or input state"
                    ),
                    line,
                    column,
                ));
            }
            return Ok(TypedExpr {
                kind: TypedExprKind::UserCall {
                    func: function_index,
                    args: typed_args,
                },
                ty: ret,
            });
        }

        Err(DslError::new(
            format!("unknown function `{name}`"),
            line,
            column,
        ))
    }

    fn find_input(&self, name: &str) -> Option<(usize, &crate::metadata::EffectInput)> {
        self.metadata
            .inputs
            .iter()
            .enumerate()
            .find(|(_, input)| input.name == name)
    }
}

#[derive(Clone, Copy)]
enum ParamComponentAlias {
    Axis(usize),
    ColorChannel(usize),
}

fn param_component_fn(name: &str) -> Option<(u8, ParamComponentAlias)> {
    Some((
        0,
        match name {
            "param_x" => ParamComponentAlias::Axis(0),
            "param_y" => ParamComponentAlias::Axis(1),
            "param_z" => ParamComponentAlias::Axis(2),
            "param_w" => ParamComponentAlias::Axis(3),
            "param_r" => ParamComponentAlias::ColorChannel(0),
            "param_g" => ParamComponentAlias::ColorChannel(1),
            "param_b" => ParamComponentAlias::ColorChannel(2),
            "param_a" => ParamComponentAlias::ColorChannel(3),
            _ => return None,
        },
    ))
}

fn sample_channel(name: &str) -> Option<u8> {
    match name {
        "sample_r" => Some(0),
        "sample_g" => Some(1),
        "sample_b" => Some(2),
        "sample_a" => Some(3),
        _ => None,
    }
}

fn input_channel(name: &str) -> Option<u8> {
    match name {
        "input_r" => Some(0),
        "input_g" => Some(1),
        "input_b" => Some(2),
        "input_a" => Some(3),
        _ => None,
    }
}

fn temporal_channel(name: &str) -> Option<(u8, bool)> {
    Some(match name {
        "prev_r" => (0, true),
        "prev_g" => (1, true),
        "prev_b" => (2, true),
        "prev_a" => (3, true),
        "next_r" => (0, false),
        "next_g" => (1, false),
        "next_b" => (2, false),
        "next_a" => (3, false),
        _ => return None,
    })
}

fn pass_channel(name: &str) -> Option<u8> {
    match name {
        "pass_r" => Some(0),
        "pass_g" => Some(1),
        "pass_b" => Some(2),
        "pass_a" => Some(3),
        _ => None,
    }
}

fn to_metadata_output_format(format: PassFormat) -> OutputFormat {
    match format {
        PassFormat::Rgba8 => OutputFormat::Rgba8,
        PassFormat::Rgba32f => OutputFormat::Rgba32f,
    }
}

fn pass_format_name(format: PassFormat) -> &'static str {
    match format {
        PassFormat::Rgba8 => "rgba8",
        PassFormat::Rgba32f => "rgba32f",
    }
}

fn is_source_width_expr(expr: &Expr) -> bool {
    matches!(&expr.kind, ExprKind::Var(name) if name == "width")
}

fn is_source_height_expr(expr: &Expr) -> bool {
    matches!(&expr.kind, ExprKind::Var(name) if name == "height")
}

fn is_zero_literal_expr(expr: &Expr) -> bool {
    match &expr.kind {
        ExprKind::Number(value) => *value == 0.0,
        ExprKind::Unary {
            op: UnaryOp::Neg,
            operand,
        } => is_zero_literal_expr(operand),
        _ => false,
    }
}

fn is_output_disallowed_call(name: &str) -> bool {
    sample_channel(name).is_some()
        || input_channel(name).is_some()
        || temporal_channel(name).is_some()
        || pass_channel(name).is_some()
        || matches!(
            name,
            "input_at"
                | "data_u8"
                | "data_f32"
                | "data_len"
                | "input_available"
                | "input_width"
                | "input_height"
        )
}

fn typed_expr_output_safe(expr: &TypedExpr, sigs: &[FunctionSig]) -> bool {
    match &expr.kind {
        TypedExprKind::Number(_) => true,
        TypedExprKind::ReadVar(var) => matches!(
            var,
            VarRef::Width
                | VarRef::Height
                | VarRef::Frame
                | VarRef::Time
                | VarRef::Fps
                | VarRef::Duration
                | VarRef::Local(_)
        ),
        TypedExprKind::ParamField { .. }
        | TypedExprKind::ParamEnumIs { .. }
        | TypedExprKind::ParamPathCount { .. } => true,
        TypedExprKind::ParamCurveEval { t, .. }
        | TypedExprKind::ParamGradient { t, .. }
        | TypedExprKind::ParamLut { t, .. }
        | TypedExprKind::ParamPathCoord { index: t, .. } => typed_expr_output_safe(t, sigs),
        TypedExprKind::ParamMatrix { row, col, .. } => {
            typed_expr_output_safe(row, sigs) && typed_expr_output_safe(col, sigs)
        }
        TypedExprKind::Math { args, .. } => {
            args.iter().all(|arg| typed_expr_output_safe(arg, sigs))
        }
        TypedExprKind::UserCall { func, args } => {
            sigs.get(*func).is_some_and(|sig| sig.output_safe)
                && args.iter().all(|arg| typed_expr_output_safe(arg, sigs))
        }
        TypedExprKind::Unary { operand, .. } => typed_expr_output_safe(operand, sigs),
        TypedExprKind::Binary { left, right, .. } => {
            typed_expr_output_safe(left, sigs) && typed_expr_output_safe(right, sigs)
        }
        TypedExprKind::Ternary {
            condition,
            then_expr,
            else_expr,
        } => {
            typed_expr_output_safe(condition, sigs)
                && typed_expr_output_safe(then_expr, sigs)
                && typed_expr_output_safe(else_expr, sigs)
        }
        TypedExprKind::SampleLegacy { .. }
        | TypedExprKind::SampleInput { .. }
        | TypedExprKind::SampleTemporal { .. }
        | TypedExprKind::SamplePass { .. }
        | TypedExprKind::InputAt { .. }
        | TypedExprKind::DataU8 { .. }
        | TypedExprKind::DataF32 { .. }
        | TypedExprKind::DataLen { .. }
        | TypedExprKind::InputAvailable { .. }
        | TypedExprKind::InputWidth { .. }
        | TypedExprKind::InputHeight { .. }
        | TypedExprKind::BufferRead { .. }
        | TypedExprKind::StateRead { .. } => false,
    }
}