//! Untyped v3 effect DSL syntax tree.

/// Output/storage pixel format.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PassFormat {
    Rgba8,
    Rgba32f,
}

/// Parsed top-level program.
#[derive(Debug, Clone, PartialEq)]
pub struct Program {
    pub output: Option<OutputDecl>,
    pub states: Vec<StateDecl>,
    pub buffers: Vec<BufferDecl>,
    pub functions: Vec<FunctionDecl>,
    pub passes: Vec<PassDecl>,
    pub audio: Option<AudioDecl>,
}

/// Top-level `output format;` or `output { ... }` declaration.
#[derive(Debug, Clone, PartialEq)]
pub struct OutputDecl {
    pub format: PassFormat,
    pub width: Option<Expr>,
    pub height: Option<Expr>,
    pub offset_x: Option<Expr>,
    pub offset_y: Option<Expr>,
    pub line: usize,
    pub column: usize,
}

/// `audio { ... }` per-sample block for audio effect plugins.
#[derive(Debug, Clone, PartialEq)]
pub struct AudioDecl {
    pub statements: Vec<Stmt>,
    pub line: usize,
    pub column: usize,
}

/// `state NAME[SIZE];`
#[derive(Debug, Clone, PartialEq)]
pub struct StateDecl {
    pub name: String,
    pub size: usize,
    pub line: usize,
    pub column: usize,
}

/// `buffer NAME[SIZE];`
#[derive(Debug, Clone, PartialEq)]
pub struct BufferDecl {
    pub name: String,
    pub size: usize,
    pub line: usize,
    pub column: usize,
}

/// `fn NAME(a, b) = expr;`
#[derive(Debug, Clone, PartialEq)]
pub struct FunctionDecl {
    pub name: String,
    pub params: Vec<String>,
    pub body: Expr,
    pub line: usize,
    pub column: usize,
}

/// `pass NAME [: format] { ... }` or `shader { ... }`.
#[derive(Debug, Clone, PartialEq)]
pub struct PassDecl {
    pub name: Option<String>,
    pub format: Option<PassFormat>,
    pub statements: Vec<Stmt>,
    pub line: usize,
    pub column: usize,
}

/// A braced statement block.
#[derive(Debug, Clone, PartialEq)]
pub struct Block {
    pub statements: Vec<Stmt>,
    pub line: usize,
    pub column: usize,
}

/// Assignment operators.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AssignOp {
    Set,
    Add,
    Sub,
    Mul,
    Div,
}

/// Assignment destination syntax.
#[derive(Debug, Clone, PartialEq)]
pub enum AssignTarget {
    Name {
        name: String,
        line: usize,
        column: usize,
    },
    BufferIndex {
        name: String,
        line: usize,
        column: usize,
        index: Box<Expr>,
    },
}

/// Statement forms.
#[derive(Debug, Clone, PartialEq)]
pub enum Stmt {
    Let {
        name: String,
        name_line: usize,
        name_column: usize,
        expr: Expr,
        line: usize,
        column: usize,
    },
    Assign {
        target: AssignTarget,
        op: AssignOp,
        expr: Expr,
        line: usize,
        column: usize,
    },
    If {
        cond: Expr,
        then_block: Block,
        else_block: Option<Block>,
        line: usize,
        column: usize,
    },
    While {
        cond: Expr,
        body: Block,
        line: usize,
        column: usize,
    },
    For {
        init: Box<Stmt>,
        cond: Expr,
        step_target: String,
        step_target_line: usize,
        step_target_column: usize,
        step_op: AssignOp,
        step_expr: Expr,
        body: Block,
        line: usize,
        column: usize,
    },
}

/// One expression with its starting source position.
#[derive(Debug, Clone, PartialEq)]
pub struct Expr {
    pub kind: ExprKind,
    pub line: usize,
    pub column: usize,
}

/// Expression forms.
#[derive(Debug, Clone, PartialEq)]
pub enum ExprKind {
    Number(f32),
    String(String),
    Var(String),
    BufferIndex {
        name: String,
        index: Box<Expr>,
    },
    Call {
        name: String,
        args: Vec<Expr>,
    },
    Unary {
        op: UnaryOp,
        operand: Box<Expr>,
    },
    Binary {
        op: BinaryOp,
        left: Box<Expr>,
        right: Box<Expr>,
    },
    Ternary {
        condition: Box<Expr>,
        then_expr: Box<Expr>,
        else_expr: Box<Expr>,
    },
}

/// Unary operators.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UnaryOp {
    Neg,
    Not,
}

/// Binary operators.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BinaryOp {
    Add,
    Sub,
    Mul,
    Div,
    Rem,
    Lt,
    Le,
    Gt,
    Ge,
    Eq,
    Ne,
    And,
    Or,
}

impl BinaryOp {
    #[must_use]
    pub const fn symbol(self) -> &'static str {
        match self {
            Self::Add => "+",
            Self::Sub => "-",
            Self::Mul => "*",
            Self::Div => "/",
            Self::Rem => "%",
            Self::Lt => "<",
            Self::Le => "<=",
            Self::Gt => ">",
            Self::Ge => ">=",
            Self::Eq => "==",
            Self::Ne => "!=",
            Self::And => "&&",
            Self::Or => "||",
        }
    }

    #[must_use]
    pub const fn is_compound_arith(self) -> bool {
        matches!(self, Self::Add | Self::Sub | Self::Mul | Self::Div)
    }
}