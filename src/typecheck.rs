use std::collections::{HashMap, HashSet};

use crate::ast::{EnumDef, Expr, ExprKind, FnDef, GlobalDef, Program, RecordDef, Type};
use crate::diag::{Diagnostic, Span};

#[derive(Debug, Clone)]
pub struct TypedProgram {
    pub globals: Vec<GlobalDef>,
    #[allow(dead_code)]
    pub records: Vec<RecordDef>,
    #[allow(dead_code)]
    pub enums: Vec<EnumDef>,
    pub functions: Vec<TypedFn>,
    pub main_idx: usize,
}

#[derive(Debug, Clone)]
pub struct TypedFn {
    pub name: String,
    pub exported: bool,
    pub params: Vec<(String, Type)>,
    #[allow(dead_code)]
    pub ret_ty: Type,
    pub body: Vec<TypedExpr>,
}

#[derive(Debug, Clone)]
pub struct TypedExpr {
    pub kind: TypedExprKind,
    pub ty: Type,
}

#[derive(Debug, Clone)]
pub enum BuiltinOp {
    Add,
    Sub,
    Mul,
    Div,
    Mod,
    Eq,
    Ne,
    Lt,
    Le,
    Gt,
    Ge,
    And,
    Or,
    Not,
    RandU64,
    NowMs,
    Print,
    Println,
    PrintI64,
    PrintlnI64,
    Assert,
    ArrayNew,
    ArrayLen,
    ArrayGet,
    ArraySet,
    BytesNew,
    BytesLen,
    BytesGet,
    BytesSet,
    BytesPtr,
    StrLen,
    StrByte,
}

#[derive(Debug, Clone)]
pub enum CallTarget {
    Builtin(BuiltinOp),
    UserFn(usize),
    RecordCtor { field_count: usize },
    EnumCtor { tag: i64, field_count: usize },
}

#[derive(Debug, Clone)]
pub struct TypedMatchArm {
    pub tag: i64,
    pub bindings: Vec<String>,
    pub body: Vec<TypedExpr>,
}

#[derive(Debug, Clone)]
pub enum TypedExprKind {
    Int(i64),
    Bool(bool),
    Str(String),
    Unit,
    Var(String),
    GlobalGet(usize),
    Let {
        bindings: Vec<(String, TypedExpr)>,
        body: Vec<TypedExpr>,
    },
    VarDecl {
        name: String,
        init: Box<TypedExpr>,
    },
    Set {
        name: String,
        value: Box<TypedExpr>,
    },
    GlobalSet {
        global_idx: usize,
        value: Box<TypedExpr>,
    },
    Do(Vec<TypedExpr>),
    If {
        cond: Box<TypedExpr>,
        then_br: Box<TypedExpr>,
        else_br: Box<TypedExpr>,
    },
    While {
        cond: Box<TypedExpr>,
        body: Vec<TypedExpr>,
    },
    Match {
        scrutinee: Box<TypedExpr>,
        arms: Vec<TypedMatchArm>,
    },
    FieldAccess {
        field_idx: usize,
        target: Box<TypedExpr>,
    },
    Call {
        target: CallTarget,
        args: Vec<TypedExpr>,
    },
}

struct Env<'a> {
    globals: HashMap<String, (usize, &'a GlobalDef)>,
    records: HashMap<String, (usize, &'a RecordDef)>,
    enums: HashMap<String, (usize, &'a EnumDef)>,
    variants: HashMap<String, (usize, usize, String)>, // variant_name -> (enum_idx, tag, enum_name)
    functions: HashMap<String, (usize, &'a FnDef)>,
    diags: Vec<Diagnostic>,
}

#[derive(Clone)]
struct VarInfo {
    ty: Type,
    mutable: bool,
}

struct Scopes {
    frames: Vec<HashMap<String, VarInfo>>,
}

impl Scopes {
    fn new() -> Self {
        Self {
            frames: vec![HashMap::new()],
        }
    }
    fn push(&mut self) {
        self.frames.push(HashMap::new());
    }
    fn pop(&mut self) {
        self.frames.pop();
    }
    fn insert(&mut self, name: String, ty: Type, mutable: bool) {
        if let Some(top) = self.frames.last_mut() {
            top.insert(name, VarInfo { ty, mutable });
        }
    }
    fn lookup(&self, name: &str) -> Option<&VarInfo> {
        for frame in self.frames.iter().rev() {
            if let Some(info) = frame.get(name) {
                return Some(info);
            }
        }
        None
    }
}

impl<'a> Env<'a> {
    fn check_type_exists(&mut self, ty: &Type, span: Span) {
        if let Type::Named(name) = ty {
            if !self.records.contains_key(name) && !self.enums.contains_key(name) {
                self.diags.push(Diagnostic::new(
                    "type",
                    span,
                    format!("unknown type '{}'", name),
                ));
            }
        }
    }

    fn check_seq(&mut self, exprs: &[Expr], scopes: &mut Scopes) -> Vec<TypedExpr> {
        let mut out = Vec::with_capacity(exprs.len());
        for e in exprs {
            out.push(self.check_expr(e, scopes));
        }
        out
    }

    fn check_expr(&mut self, expr: &Expr, scopes: &mut Scopes) -> TypedExpr {
        let span = expr.span;
        match &expr.kind {
            ExprKind::Int(n) => TypedExpr {
                kind: TypedExprKind::Int(*n),
                ty: Type::I64,
            },
            ExprKind::Bool(b) => TypedExpr {
                kind: TypedExprKind::Bool(*b),
                ty: Type::Bool,
            },
            ExprKind::Str(s) => TypedExpr {
                kind: TypedExprKind::Str(s.clone()),
                ty: Type::Str,
            },
            ExprKind::Unit => TypedExpr {
                kind: TypedExprKind::Unit,
                ty: Type::Unit,
            },
            ExprKind::Var(name) => {
                if let Some(info) = scopes.lookup(name) {
                    TypedExpr {
                        kind: TypedExprKind::Var(name.clone()),
                        ty: info.ty.clone(),
                    }
                } else if let Some((gidx, gdef)) = self.globals.get(name).copied() {
                    TypedExpr {
                        kind: TypedExprKind::GlobalGet(gidx),
                        ty: gdef.ty.clone(),
                    }
                } else {
                    self.diags.push(Diagnostic::new(
                        "type",
                        span,
                        format!("undefined variable '{}'", name),
                    ));
                    TypedExpr {
                        kind: TypedExprKind::Unit,
                        ty: Type::Unit,
                    }
                }
            }
            ExprKind::Let { bindings, body } => {
                scopes.push();
                let mut t_binds = Vec::new();
                for (name, val) in bindings {
                    let tv = self.check_expr(val, scopes);
                    scopes.insert(name.clone(), tv.ty.clone(), false);
                    t_binds.push((name.clone(), tv));
                }
                let t_body = self.check_seq(body, scopes);
                scopes.pop();
                let ty = t_body.last().map(|e| e.ty.clone()).unwrap_or(Type::Unit);
                TypedExpr {
                    kind: TypedExprKind::Let {
                        bindings: t_binds,
                        body: t_body,
                    },
                    ty,
                }
            }
            ExprKind::VarDecl { name, init } => {
                let t_init = self.check_expr(init, scopes);
                scopes.insert(name.clone(), t_init.ty.clone(), true);
                TypedExpr {
                    kind: TypedExprKind::VarDecl {
                        name: name.clone(),
                        init: Box::new(t_init),
                    },
                    ty: Type::Unit,
                }
            }
            ExprKind::Set { name, value } => {
                let t_val = self.check_expr(value, scopes);
                if let Some(info) = scopes.lookup(name).cloned() {
                    if !info.mutable {
                        self.diags.push(Diagnostic::new(
                            "type",
                            span,
                            format!(
                                "cannot set! immutable binding '{}' (declare with 'var' to mutate)",
                                name
                            ),
                        ));
                    } else if info.ty != t_val.ty {
                        self.diags.push(Diagnostic::new(
                            "type",
                            span,
                            format!(
                                "type mismatch in set! '{}': expected {}, got {}",
                                name, info.ty, t_val.ty
                            ),
                        ));
                    }
                    TypedExpr {
                        kind: TypedExprKind::Set {
                            name: name.clone(),
                            value: Box::new(t_val),
                        },
                        ty: Type::Unit,
                    }
                } else if let Some((gidx, gdef)) = self.globals.get(name).copied() {
                    if gdef.ty != t_val.ty {
                        self.diags.push(Diagnostic::new(
                            "type",
                            span,
                            format!(
                                "type mismatch in set! global '{}': expected {}, got {}",
                                name, gdef.ty, t_val.ty
                            ),
                        ));
                    }
                    TypedExpr {
                        kind: TypedExprKind::GlobalSet {
                            global_idx: gidx,
                            value: Box::new(t_val),
                        },
                        ty: Type::Unit,
                    }
                } else {
                    self.diags.push(Diagnostic::new(
                        "type",
                        span,
                        format!("cannot set! undefined variable '{}'", name),
                    ));
                    TypedExpr {
                        kind: TypedExprKind::Set {
                            name: name.clone(),
                            value: Box::new(t_val),
                        },
                        ty: Type::Unit,
                    }
                }
            }
            ExprKind::Do(exprs) => {
                scopes.push();
                let t_exprs = self.check_seq(exprs, scopes);
                scopes.pop();
                let ty = t_exprs.last().map(|e| e.ty.clone()).unwrap_or(Type::Unit);
                TypedExpr {
                    kind: TypedExprKind::Do(t_exprs),
                    ty,
                }
            }
            ExprKind::If {
                cond,
                then_br,
                else_br,
            } => {
                let tc = self.check_expr(cond, scopes);
                if tc.ty != Type::Bool {
                    self.diags.push(Diagnostic::new(
                        "type",
                        cond.span,
                        format!("if condition must be bool, got {}", tc.ty),
                    ));
                }
                let tt = self.check_expr(then_br, scopes);
                let te = self.check_expr(else_br, scopes);
                if tt.ty != te.ty {
                    self.diags.push(Diagnostic::new(
                        "type",
                        span,
                        format!(
                            "if branches have incompatible types: then is {}, else is {}",
                            tt.ty, te.ty
                        ),
                    ));
                }
                let ty = tt.ty.clone();
                TypedExpr {
                    kind: TypedExprKind::If {
                        cond: Box::new(tc),
                        then_br: Box::new(tt),
                        else_br: Box::new(te),
                    },
                    ty,
                }
            }
            ExprKind::While { cond, body } => {
                let tc = self.check_expr(cond, scopes);
                if tc.ty != Type::Bool {
                    self.diags.push(Diagnostic::new(
                        "type",
                        cond.span,
                        format!("while condition must be bool, got {}", tc.ty),
                    ));
                }
                scopes.push();
                let t_body = self.check_seq(body, scopes);
                scopes.pop();
                TypedExpr {
                    kind: TypedExprKind::While {
                        cond: Box::new(tc),
                        body: t_body,
                    },
                    ty: Type::Unit,
                }
            }
            ExprKind::FieldAccess { field, target } => {
                let tt = self.check_expr(target, scopes);
                match &tt.ty {
                    Type::Named(rec_name) => {
                        if let Some((_, rec_def)) = self.records.get(rec_name).copied() {
                            if let Some((idx, (_, fty))) = rec_def
                                .fields
                                .iter()
                                .enumerate()
                                .find(|(_, (fnm, _))| fnm == field)
                            {
                                return TypedExpr {
                                    kind: TypedExprKind::FieldAccess {
                                        field_idx: idx,
                                        target: Box::new(tt),
                                    },
                                    ty: fty.clone(),
                                };
                            } else {
                                self.diags.push(Diagnostic::new(
                                    "type",
                                    span,
                                    format!("record '{}' has no field '{}'", rec_name, field),
                                ));
                            }
                        } else {
                            self.diags.push(Diagnostic::new(
                                "type",
                                span,
                                format!("field access '.{}' requires a record, got {}", field, tt.ty),
                            ));
                        }
                    }
                    _ => {
                        self.diags.push(Diagnostic::new(
                            "type",
                            span,
                            format!("field access '.{}' requires a record, got {}", field, tt.ty),
                        ));
                    }
                }
                TypedExpr {
                    kind: TypedExprKind::Unit,
                    ty: Type::Unit,
                }
            }
            ExprKind::Match { scrutinee, arms } => {
                let ts = self.check_expr(scrutinee, scopes);
                let enum_def = match &ts.ty {
                    Type::Named(ename) => self.enums.get(ename).map(|(_, d)| *d),
                    _ => None,
                };
                let Some(enum_def) = enum_def else {
                    self.diags.push(Diagnostic::new(
                        "type",
                        scrutinee.span,
                        format!("match scrutinee must be an enum type, got {}", ts.ty),
                    ));
                    return TypedExpr {
                        kind: TypedExprKind::Unit,
                        ty: Type::Unit,
                    };
                };

                let mut seen: HashSet<String> = HashSet::new();
                let mut result_ty: Option<Type> = None;
                let mut t_arms = Vec::new();

                for arm in arms {
                    if !seen.insert(arm.variant.clone()) {
                        self.diags.push(Diagnostic::new(
                            "type",
                            arm.span,
                            format!("duplicate match arm for variant '{}'", arm.variant),
                        ));
                        continue;
                    }
                    let Some((tag, vdef)) = enum_def
                        .variants
                        .iter()
                        .enumerate()
                        .find(|(_, v)| v.name == arm.variant)
                    else {
                        self.diags.push(Diagnostic::new(
                            "type",
                            arm.span,
                            format!(
                                "enum '{}' has no variant '{}'",
                                enum_def.name, arm.variant
                            ),
                        ));
                        continue;
                    };
                    if arm.bindings.len() != vdef.fields.len() {
                        self.diags.push(Diagnostic::new(
                            "type",
                            arm.span,
                            format!(
                                "variant '{}' expects {} bindings, got {}",
                                vdef.name,
                                vdef.fields.len(),
                                arm.bindings.len()
                            ),
                        ));
                        continue;
                    }
                    scopes.push();
                    for (bname, bty) in arm.bindings.iter().zip(vdef.fields.iter()) {
                        scopes.insert(bname.clone(), bty.clone(), false);
                    }
                    let t_body = self.check_seq(&arm.body, scopes);
                    scopes.pop();
                    let arm_ty = t_body.last().map(|e| e.ty.clone()).unwrap_or(Type::Unit);
                    if let Some(expected) = &result_ty {
                        if *expected != arm_ty {
                            self.diags.push(Diagnostic::new(
                                "type",
                                arm.span,
                                format!(
                                    "match arm '{}' returns {}, expected {}",
                                    arm.variant, arm_ty, expected
                                ),
                            ));
                        }
                    } else {
                        result_ty = Some(arm_ty);
                    }
                    t_arms.push(TypedMatchArm {
                        tag: tag as i64,
                        bindings: arm.bindings.clone(),
                        body: t_body,
                    });
                }

                // Exhaustiveness check
                let missing: Vec<&str> = enum_def
                    .variants
                    .iter()
                    .filter(|v| !seen.contains(&v.name))
                    .map(|v| v.name.as_str())
                    .collect();
                if !missing.is_empty() {
                    self.diags.push(Diagnostic::new(
                        "type",
                        span,
                        format!(
                            "non-exhaustive match on enum '{}': missing variant(s): {}",
                            enum_def.name,
                            missing.join(", ")
                        ),
                    ));
                }

                TypedExpr {
                    kind: TypedExprKind::Match {
                        scrutinee: Box::new(ts),
                        arms: t_arms,
                    },
                    ty: result_ty.unwrap_or(Type::Unit),
                }
            }
            ExprKind::Call { callee, args } => {
                let t_args: Vec<TypedExpr> =
                    args.iter().map(|a| self.check_expr(a, scopes)).collect();
                self.check_call(callee, args, t_args, span)
            }
        }
    }

    fn check_call(
        &mut self,
        callee: &str,
        raw_args: &[Expr],
        t_args: Vec<TypedExpr>,
        span: Span,
    ) -> TypedExpr {
        // Built-in binary arithmetic
        let bin_i64 = match callee {
            "+" => Some(BuiltinOp::Add),
            "-" => Some(BuiltinOp::Sub),
            "*" => Some(BuiltinOp::Mul),
            "/" => Some(BuiltinOp::Div),
            "%" => Some(BuiltinOp::Mod),
            _ => None,
        };
        if let Some(op) = bin_i64 {
            self.check_arity_and_types(callee, raw_args, &t_args, &[Type::I64, Type::I64], span);
            return TypedExpr {
                kind: TypedExprKind::Call {
                    target: CallTarget::Builtin(op),
                    args: t_args,
                },
                ty: Type::I64,
            };
        }

        // Comparisons on i64
        let cmp_i64 = match callee {
            "<" => Some(BuiltinOp::Lt),
            "<=" => Some(BuiltinOp::Le),
            ">" => Some(BuiltinOp::Gt),
            ">=" => Some(BuiltinOp::Ge),
            _ => None,
        };
        if let Some(op) = cmp_i64 {
            self.check_arity_and_types(callee, raw_args, &t_args, &[Type::I64, Type::I64], span);
            return TypedExpr {
                kind: TypedExprKind::Call {
                    target: CallTarget::Builtin(op),
                    args: t_args,
                },
                ty: Type::Bool,
            };
        }

        // Equality on i64 or bool
        if callee == "=" || callee == "!=" {
            let op = if callee == "=" {
                BuiltinOp::Eq
            } else {
                BuiltinOp::Ne
            };
            if t_args.len() != 2 {
                self.diags.push(Diagnostic::new(
                    "type",
                    span,
                    format!("'{}' expects 2 arguments, got {}", callee, t_args.len()),
                ));
            } else if t_args[0].ty != t_args[1].ty
                || !matches!(t_args[0].ty, Type::I64 | Type::Bool)
            {
                self.diags.push(Diagnostic::new(
                    "type",
                    span,
                    format!(
                        "'{}' requires two i64 or two bool arguments, got {} and {}",
                        callee, t_args[0].ty, t_args[1].ty
                    ),
                ));
            }
            return TypedExpr {
                kind: TypedExprKind::Call {
                    target: CallTarget::Builtin(op),
                    args: t_args,
                },
                ty: Type::Bool,
            };
        }

        // Logic
        if callee == "and" || callee == "or" {
            let op = if callee == "and" {
                BuiltinOp::And
            } else {
                BuiltinOp::Or
            };
            self.check_arity_and_types(callee, raw_args, &t_args, &[Type::Bool, Type::Bool], span);
            return TypedExpr {
                kind: TypedExprKind::Call {
                    target: CallTarget::Builtin(op),
                    args: t_args,
                },
                ty: Type::Bool,
            };
        }
        if callee == "not" {
            self.check_arity_and_types(callee, raw_args, &t_args, &[Type::Bool], span);
            return TypedExpr {
                kind: TypedExprKind::Call {
                    target: CallTarget::Builtin(BuiltinOp::Not),
                    args: t_args,
                },
                ty: Type::Bool,
            };
        }

        // WASI built-ins
        match callee {
            "rand-u64" => {
                self.check_arity_and_types(callee, raw_args, &t_args, &[], span);
                return TypedExpr {
                    kind: TypedExprKind::Call {
                        target: CallTarget::Builtin(BuiltinOp::RandU64),
                        args: t_args,
                    },
                    ty: Type::I64,
                };
            }
            "now-ms" => {
                self.check_arity_and_types(callee, raw_args, &t_args, &[], span);
                return TypedExpr {
                    kind: TypedExprKind::Call {
                        target: CallTarget::Builtin(BuiltinOp::NowMs),
                        args: t_args,
                    },
                    ty: Type::I64,
                };
            }
            "print" | "println" => {
                let op = if callee == "print" {
                    BuiltinOp::Print
                } else {
                    BuiltinOp::Println
                };
                self.check_arity_and_types(callee, raw_args, &t_args, &[Type::Str], span);
                return TypedExpr {
                    kind: TypedExprKind::Call {
                        target: CallTarget::Builtin(op),
                        args: t_args,
                    },
                    ty: Type::Unit,
                };
            }
            "print-i64" | "println-i64" => {
                let op = if callee == "print-i64" {
                    BuiltinOp::PrintI64
                } else {
                    BuiltinOp::PrintlnI64
                };
                self.check_arity_and_types(callee, raw_args, &t_args, &[Type::I64], span);
                return TypedExpr {
                    kind: TypedExprKind::Call {
                        target: CallTarget::Builtin(op),
                        args: t_args,
                    },
                    ty: Type::Unit,
                };
            }
            "assert" => {
                self.check_arity_and_types(
                    callee,
                    raw_args,
                    &t_args,
                    &[Type::Bool, Type::Str],
                    span,
                );
                return TypedExpr {
                    kind: TypedExprKind::Call {
                        target: CallTarget::Builtin(BuiltinOp::Assert),
                        args: t_args,
                    },
                    ty: Type::Unit,
                };
            }
            "array-new" => {
                self.check_arity_and_types(callee, raw_args, &t_args, &[Type::I64, Type::I64], span);
                return TypedExpr {
                    kind: TypedExprKind::Call {
                        target: CallTarget::Builtin(BuiltinOp::ArrayNew),
                        args: t_args,
                    },
                    ty: Type::Array,
                };
            }
            "array-len" => {
                self.check_arity_and_types(callee, raw_args, &t_args, &[Type::Array], span);
                return TypedExpr {
                    kind: TypedExprKind::Call {
                        target: CallTarget::Builtin(BuiltinOp::ArrayLen),
                        args: t_args,
                    },
                    ty: Type::I64,
                };
            }
            "array-get" => {
                self.check_arity_and_types(
                    callee,
                    raw_args,
                    &t_args,
                    &[Type::Array, Type::I64],
                    span,
                );
                return TypedExpr {
                    kind: TypedExprKind::Call {
                        target: CallTarget::Builtin(BuiltinOp::ArrayGet),
                        args: t_args,
                    },
                    ty: Type::I64,
                };
            }
            "array-set!" => {
                self.check_arity_and_types(
                    callee,
                    raw_args,
                    &t_args,
                    &[Type::Array, Type::I64, Type::I64],
                    span,
                );
                return TypedExpr {
                    kind: TypedExprKind::Call {
                        target: CallTarget::Builtin(BuiltinOp::ArraySet),
                        args: t_args,
                    },
                    ty: Type::Unit,
                };
            }
            "bytes-new" => {
                self.check_arity_and_types(callee, raw_args, &t_args, &[Type::I64], span);
                return TypedExpr {
                    kind: TypedExprKind::Call {
                        target: CallTarget::Builtin(BuiltinOp::BytesNew),
                        args: t_args,
                    },
                    ty: Type::Bytes,
                };
            }
            "bytes-len" => {
                self.check_arity_and_types(callee, raw_args, &t_args, &[Type::Bytes], span);
                return TypedExpr {
                    kind: TypedExprKind::Call {
                        target: CallTarget::Builtin(BuiltinOp::BytesLen),
                        args: t_args,
                    },
                    ty: Type::I64,
                };
            }
            "bytes-get" => {
                self.check_arity_and_types(
                    callee,
                    raw_args,
                    &t_args,
                    &[Type::Bytes, Type::I64],
                    span,
                );
                return TypedExpr {
                    kind: TypedExprKind::Call {
                        target: CallTarget::Builtin(BuiltinOp::BytesGet),
                        args: t_args,
                    },
                    ty: Type::I64,
                };
            }
            "bytes-set!" => {
                self.check_arity_and_types(
                    callee,
                    raw_args,
                    &t_args,
                    &[Type::Bytes, Type::I64, Type::I64],
                    span,
                );
                return TypedExpr {
                    kind: TypedExprKind::Call {
                        target: CallTarget::Builtin(BuiltinOp::BytesSet),
                        args: t_args,
                    },
                    ty: Type::Unit,
                };
            }
            "bytes-ptr" => {
                self.check_arity_and_types(callee, raw_args, &t_args, &[Type::Bytes], span);
                return TypedExpr {
                    kind: TypedExprKind::Call {
                        target: CallTarget::Builtin(BuiltinOp::BytesPtr),
                        args: t_args,
                    },
                    ty: Type::I64,
                };
            }
            "str-len" => {
                self.check_arity_and_types(callee, raw_args, &t_args, &[Type::Str], span);
                return TypedExpr {
                    kind: TypedExprKind::Call {
                        target: CallTarget::Builtin(BuiltinOp::StrLen),
                        args: t_args,
                    },
                    ty: Type::I64,
                };
            }
            "str-byte" => {
                self.check_arity_and_types(
                    callee,
                    raw_args,
                    &t_args,
                    &[Type::Str, Type::I64],
                    span,
                );
                return TypedExpr {
                    kind: TypedExprKind::Call {
                        target: CallTarget::Builtin(BuiltinOp::StrByte),
                        args: t_args,
                    },
                    ty: Type::I64,
                };
            }
            _ => {}
        }

        // Record constructor
        if let Some((_, rec_def)) = self.records.get(callee).copied() {
            let expected: Vec<Type> = rec_def.fields.iter().map(|(_, t)| t.clone()).collect();
            self.check_arity_and_types(callee, raw_args, &t_args, &expected, span);
            return TypedExpr {
                kind: TypedExprKind::Call {
                    target: CallTarget::RecordCtor {
                        field_count: expected.len(),
                    },
                    args: t_args,
                },
                ty: Type::Named(rec_def.name.clone()),
            };
        }

        // Enum variant constructor
        if let Some((_, tag, enum_name)) = self.variants.get(callee).cloned() {
            let enum_def = self.enums[&enum_name].1;
            let expected = enum_def.variants[tag].fields.clone();
            self.check_arity_and_types(callee, raw_args, &t_args, &expected, span);
            return TypedExpr {
                kind: TypedExprKind::Call {
                    target: CallTarget::EnumCtor {
                        tag: tag as i64,
                        field_count: expected.len(),
                    },
                    args: t_args,
                },
                ty: Type::Named(enum_name),
            };
        }

        // User function
        if let Some((fn_idx, fn_def)) = self.functions.get(callee).copied() {
            let expected: Vec<Type> = fn_def.params.iter().map(|(_, t)| t.clone()).collect();
            self.check_arity_and_types(callee, raw_args, &t_args, &expected, span);
            return TypedExpr {
                kind: TypedExprKind::Call {
                    target: CallTarget::UserFn(fn_idx),
                    args: t_args,
                },
                ty: fn_def.ret_ty.clone(),
            };
        }

        self.diags.push(Diagnostic::new(
            "type",
            span,
            format!("undefined function or constructor '{}'", callee),
        ));
        TypedExpr {
            kind: TypedExprKind::Unit,
            ty: Type::Unit,
        }
    }

    fn check_arity_and_types(
        &mut self,
        callee: &str,
        raw_args: &[Expr],
        t_args: &[TypedExpr],
        expected: &[Type],
        span: Span,
    ) {
        if t_args.len() != expected.len() {
            self.diags.push(Diagnostic::new(
                "type",
                span,
                format!(
                    "'{}' expects {} argument(s), got {}",
                    callee,
                    expected.len(),
                    t_args.len()
                ),
            ));
            return;
        }
        for (idx, (arg, exp)) in t_args.iter().zip(expected.iter()).enumerate() {
            if arg.ty != *exp {
                self.diags.push(Diagnostic::new(
                    "type",
                    raw_args[idx].span,
                    format!(
                        "argument {} of '{}': expected {}, got {}",
                        idx + 1,
                        callee,
                        exp,
                        arg.ty
                    ),
                ));
            }
        }
    }
}

pub fn typecheck(program: &Program) -> Result<TypedProgram, Vec<Diagnostic>> {
    let mut env = Env {
        globals: HashMap::new(),
        records: HashMap::new(),
        enums: HashMap::new(),
        variants: HashMap::new(),
        functions: HashMap::new(),
        diags: Vec::new(),
    };

    for (idx, g) in program.globals.iter().enumerate() {
        if env.globals.insert(g.name.clone(), (idx, g)).is_some() {
            env.diags.push(Diagnostic::new(
                "type",
                g.span,
                format!("duplicate global '{}'", g.name),
            ));
        }
    }

    for (idx, r) in program.records.iter().enumerate() {
        if env.records.insert(r.name.clone(), (idx, r)).is_some() {
            env.diags.push(Diagnostic::new(
                "type",
                r.span,
                format!("duplicate record '{}'", r.name),
            ));
        }
    }

    for (e_idx, e) in program.enums.iter().enumerate() {
        if env.records.contains_key(&e.name) || env.enums.insert(e.name.clone(), (e_idx, e)).is_some()
        {
            env.diags.push(Diagnostic::new(
                "type",
                e.span,
                format!("duplicate type '{}'", e.name),
            ));
        }
        for (tag, v) in e.variants.iter().enumerate() {
            if env
                .variants
                .insert(v.name.clone(), (e_idx, tag, e.name.clone()))
                .is_some()
            {
                env.diags.push(Diagnostic::new(
                    "type",
                    v.span,
                    format!("duplicate enum variant name '{}'", v.name),
                ));
            }
        }
    }

    for (idx, f) in program.functions.iter().enumerate() {
        if env.functions.insert(f.name.clone(), (idx, f)).is_some() {
            env.diags.push(Diagnostic::new(
                "type",
                f.span,
                format!("duplicate function '{}'", f.name),
            ));
        }
    }

    // Validate types referenced in declarations
    for g in &program.globals {
        env.check_type_exists(&g.ty, g.span);
    }
    for r in &program.records {
        for (_, fty) in &r.fields {
            env.check_type_exists(fty, r.span);
        }
    }
    for e in &program.enums {
        for v in &e.variants {
            for fty in &v.fields {
                env.check_type_exists(fty, v.span);
            }
        }
    }

    let mut typed_fns = Vec::new();
    for f in &program.functions {
        let mut scopes = Scopes::new();
        for (pname, pty) in &f.params {
            env.check_type_exists(pty, f.span);
            scopes.insert(pname.clone(), pty.clone(), false);
        }
        env.check_type_exists(&f.ret_ty, f.span);
        let t_body = env.check_seq(&f.body, &mut scopes);
        let body_ty = t_body.last().map(|e| e.ty.clone()).unwrap_or(Type::Unit);
        if body_ty != f.ret_ty {
            env.diags.push(Diagnostic::new(
                "type",
                f.span,
                format!(
                    "function '{}' declared return type {}, but body evaluates to {}",
                    f.name, f.ret_ty, body_ty
                ),
            ));
        }
        typed_fns.push(TypedFn {
            name: f.name.clone(),
            exported: f.exported,
            params: f.params.clone(),
            ret_ty: f.ret_ty.clone(),
            body: t_body,
        });
    }

    let main_idx = match env.functions.get("main") {
        Some((idx, f)) => {
            if !f.params.is_empty() || f.ret_ty != Type::I64 {
                env.diags.push(Diagnostic::new(
                    "type",
                    f.span,
                    "entry point 'main' must have signature (fn main () i64 ...)",
                ));
            }
            *idx
        }
        None => {
            env.diags.push(Diagnostic::new(
                "type",
                Span::new(1, 1),
                "missing entry point function 'main' with signature (fn main () i64 ...)",
            ));
            0
        }
    };

    if !env.diags.is_empty() {
        return Err(env.diags);
    }

    Ok(TypedProgram {
        globals: program.globals.clone(),
        records: program.records.clone(),
        enums: program.enums.clone(),
        functions: typed_fns,
        main_idx,
    })
}
