use crate::diag::{Diagnostic, Span};
use crate::sexpr::{SExpr, SExprKind};

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Type {
    I64,
    Bool,
    Str,
    Unit,
    Array,
    Bytes,
    Named(String),
}

impl std::fmt::Display for Type {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Type::I64 => write!(f, "i64"),
            Type::Bool => write!(f, "bool"),
            Type::Str => write!(f, "str"),
            Type::Unit => write!(f, "unit"),
            Type::Array => write!(f, "array"),
            Type::Bytes => write!(f, "bytes"),
            Type::Named(s) => write!(f, "{}", s),
        }
    }
}

#[derive(Debug, Clone)]
pub struct GlobalDef {
    pub name: String,
    pub ty: Type,
    pub init: i64,
    pub span: Span,
}

#[derive(Debug, Clone)]
pub struct Program {
    pub globals: Vec<GlobalDef>,
    pub records: Vec<RecordDef>,
    pub enums: Vec<EnumDef>,
    pub functions: Vec<FnDef>,
}

#[derive(Debug, Clone)]
pub struct RecordDef {
    pub name: String,
    pub fields: Vec<(String, Type)>,
    pub span: Span,
}

#[derive(Debug, Clone)]
pub struct EnumDef {
    pub name: String,
    pub variants: Vec<VariantDef>,
    pub span: Span,
}

#[derive(Debug, Clone)]
pub struct VariantDef {
    pub name: String,
    pub fields: Vec<Type>,
    pub span: Span,
}

#[derive(Debug, Clone)]
pub struct FnDef {
    pub name: String,
    pub exported: bool,
    pub params: Vec<(String, Type)>,
    pub ret_ty: Type,
    pub body: Vec<Expr>,
    pub span: Span,
}

#[derive(Debug, Clone)]
pub struct MatchArm {
    pub variant: String,
    pub bindings: Vec<String>,
    pub body: Vec<Expr>,
    pub span: Span,
}

#[derive(Debug, Clone)]
pub struct Expr {
    pub kind: ExprKind,
    pub span: Span,
}

#[derive(Debug, Clone)]
pub enum ExprKind {
    Int(i64),
    Bool(bool),
    Str(String),
    Unit,
    Var(String),
    Let {
        bindings: Vec<(String, Expr)>,
        body: Vec<Expr>,
    },
    VarDecl {
        name: String,
        init: Box<Expr>,
    },
    Set {
        name: String,
        value: Box<Expr>,
    },
    Do(Vec<Expr>),
    If {
        cond: Box<Expr>,
        then_br: Box<Expr>,
        else_br: Box<Expr>,
    },
    While {
        cond: Box<Expr>,
        body: Vec<Expr>,
    },
    Match {
        scrutinee: Box<Expr>,
        arms: Vec<MatchArm>,
    },
    FieldAccess {
        field: String,
        target: Box<Expr>,
    },
    Call {
        callee: String,
        args: Vec<Expr>,
    },
}

fn expect_sym(expr: &SExpr, what: &str) -> Result<String, Diagnostic> {
    match &expr.kind {
        SExprKind::Sym(s) => Ok(s.clone()),
        _ => Err(Diagnostic::new(
            "parse",
            expr.span,
            format!("expected {} (symbol)", what),
        )),
    }
}

fn parse_type(expr: &SExpr) -> Result<Type, Diagnostic> {
    let s = expect_sym(expr, "type name")?;
    Ok(match s.as_str() {
        "i64" => Type::I64,
        "bool" => Type::Bool,
        "str" => Type::Str,
        "unit" => Type::Unit,
        "array" => Type::Array,
        "bytes" => Type::Bytes,
        _ => Type::Named(s),
    })
}

pub fn parse_program(forms: &[SExpr]) -> Result<Program, Diagnostic> {
    let mut globals = Vec::new();
    let mut records = Vec::new();
    let mut enums = Vec::new();
    let mut functions = Vec::new();

    for form in forms {
        let items = match &form.kind {
            SExprKind::List(items) if !items.is_empty() => items,
            _ => {
                return Err(Diagnostic::new(
                    "parse",
                    form.span,
                    "top-level form must be a non-empty list: (global ...), (record ...), (enum ...), (fn ...), or (export-fn ...)",
                ));
            }
        };
        let head = expect_sym(&items[0], "declaration keyword")?;
        match head.as_str() {
            "global" => globals.push(parse_global(items, form.span)?),
            "record" => records.push(parse_record(items, form.span)?),
            "enum" => enums.push(parse_enum(items, form.span)?),
            "fn" => functions.push(parse_fn(items, false, form.span)?),
            "export-fn" => functions.push(parse_fn(items, true, form.span)?),
            other => {
                return Err(Diagnostic::new(
                    "parse",
                    items[0].span,
                    format!("unknown top-level declaration '{}'", other),
                ));
            }
        }
    }

    Ok(Program {
        globals,
        records,
        enums,
        functions,
    })
}

fn parse_global(items: &[SExpr], span: Span) -> Result<GlobalDef, Diagnostic> {
    if items.len() != 4 {
        return Err(Diagnostic::new(
            "parse",
            span,
            "global syntax: (global name Type init-literal)",
        ));
    }
    let name = expect_sym(&items[1], "global name")?;
    let ty = parse_type(&items[2])?;
    let init = match &items[3].kind {
        SExprKind::Int(n) => *n,
        SExprKind::Bool(b) => {
            if *b {
                1
            } else {
                0
            }
        }
        _ => {
            return Err(Diagnostic::new(
                "parse",
                items[3].span,
                "global initializer must be an integer or boolean literal (use 0 for array/record)",
            ));
        }
    };
    Ok(GlobalDef {
        name,
        ty,
        init,
        span,
    })
}

fn parse_record(items: &[SExpr], span: Span) -> Result<RecordDef, Diagnostic> {
    if items.len() < 2 {
        return Err(Diagnostic::new(
            "parse",
            span,
            "record syntax: (record Name (field Type) ...)",
        ));
    }
    let name = expect_sym(&items[1], "record name")?;
    let mut fields = Vec::new();
    for field_expr in &items[2..] {
        let pair = match &field_expr.kind {
            SExprKind::List(p) if p.len() == 2 => p,
            _ => {
                return Err(Diagnostic::new(
                    "parse",
                    field_expr.span,
                    "record field must be (name Type)",
                ));
            }
        };
        let fname = expect_sym(&pair[0], "field name")?;
        let fty = parse_type(&pair[1])?;
        fields.push((fname, fty));
    }
    Ok(RecordDef { name, fields, span })
}

fn parse_enum(items: &[SExpr], span: Span) -> Result<EnumDef, Diagnostic> {
    if items.len() < 3 {
        return Err(Diagnostic::new(
            "parse",
            span,
            "enum syntax: (enum Name (Variant Type ...) ...)",
        ));
    }
    let name = expect_sym(&items[1], "enum name")?;
    let mut variants = Vec::new();
    for v_expr in &items[2..] {
        let v_items = match &v_expr.kind {
            SExprKind::List(v) if !v.is_empty() => v,
            _ => {
                return Err(Diagnostic::new(
                    "parse",
                    v_expr.span,
                    "enum variant must be (VariantName Type ...)",
                ));
            }
        };
        let vname = expect_sym(&v_items[0], "variant name")?;
        let mut fields = Vec::new();
        for f in &v_items[1..] {
            fields.push(parse_type(f)?);
        }
        variants.push(VariantDef {
            name: vname,
            fields,
            span: v_expr.span,
        });
    }
    Ok(EnumDef {
        name,
        variants,
        span,
    })
}

fn parse_fn(items: &[SExpr], exported: bool, span: Span) -> Result<FnDef, Diagnostic> {
    if items.len() < 5 {
        return Err(Diagnostic::new(
            "parse",
            span,
            "fn syntax: (fn name ((param Type) ...) ReturnType body...)",
        ));
    }
    let name = expect_sym(&items[1], "function name")?;
    let param_list = match &items[2].kind {
        SExprKind::List(p) => p,
        _ => {
            return Err(Diagnostic::new(
                "parse",
                items[2].span,
                "parameter list must be ((name Type) ...)",
            ));
        }
    };
    let mut params = Vec::new();
    for p_expr in param_list {
        let pair = match &p_expr.kind {
            SExprKind::List(p) if p.len() == 2 => p,
            _ => {
                return Err(Diagnostic::new(
                    "parse",
                    p_expr.span,
                    "parameter must be (name Type)",
                ));
            }
        };
        let pname = expect_sym(&pair[0], "parameter name")?;
        let pty = parse_type(&pair[1])?;
        params.push((pname, pty));
    }
    let ret_ty = parse_type(&items[3])?;
    let mut body = Vec::new();
    for e in &items[4..] {
        body.push(parse_expr(e)?);
    }
    Ok(FnDef {
        name,
        exported,
        params,
        ret_ty,
        body,
        span,
    })
}

fn parse_cond_body(exprs: &[SExpr], span: Span) -> Result<Expr, Diagnostic> {
    if exprs.len() == 1 {
        parse_expr(&exprs[0])
    } else {
        let mut parsed = Vec::with_capacity(exprs.len());
        for e in exprs {
            parsed.push(parse_expr(e)?);
        }
        Ok(Expr {
            kind: ExprKind::Do(parsed),
            span,
        })
    }
}

fn parse_expr(sexpr: &SExpr) -> Result<Expr, Diagnostic> {
    let span = sexpr.span;
    match &sexpr.kind {
        SExprKind::Int(n) => Ok(Expr {
            kind: ExprKind::Int(*n),
            span,
        }),
        SExprKind::Bool(b) => Ok(Expr {
            kind: ExprKind::Bool(*b),
            span,
        }),
        SExprKind::Str(s) => Ok(Expr {
            kind: ExprKind::Str(s.clone()),
            span,
        }),
        SExprKind::Sym(s) => Ok(Expr {
            kind: ExprKind::Var(s.clone()),
            span,
        }),
        SExprKind::List(items) => {
            if items.is_empty() {
                return Ok(Expr {
                    kind: ExprKind::Unit,
                    span,
                });
            }
            let head = expect_sym(&items[0], "operator or function name")?;
            match head.as_str() {
                "let" => {
                    if items.len() < 3 {
                        return Err(Diagnostic::new(
                            "parse",
                            span,
                            "let syntax: (let ((x expr) ...) body...)",
                        ));
                    }
                    let bind_list = match &items[1].kind {
                        SExprKind::List(b) => b,
                        _ => {
                            return Err(Diagnostic::new(
                                "parse",
                                items[1].span,
                                "let bindings must be ((name expr) ...)",
                            ));
                        }
                    };
                    let mut bindings = Vec::new();
                    for b in bind_list {
                        let pair = match &b.kind {
                            SExprKind::List(p) if p.len() == 2 => p,
                            _ => {
                                return Err(Diagnostic::new(
                                    "parse",
                                    b.span,
                                    "let binding must be (name expr)",
                                ));
                            }
                        };
                        let name = expect_sym(&pair[0], "binding name")?;
                        let val = parse_expr(&pair[1])?;
                        bindings.push((name, val));
                    }
                    let mut body = Vec::new();
                    for e in &items[2..] {
                        body.push(parse_expr(e)?);
                    }
                    Ok(Expr {
                        kind: ExprKind::Let { bindings, body },
                        span,
                    })
                }
                "var" => {
                    if items.len() != 3 {
                        return Err(Diagnostic::new(
                            "parse",
                            span,
                            "var syntax: (var name init-expr)",
                        ));
                    }
                    let name = expect_sym(&items[1], "variable name")?;
                    let init = Box::new(parse_expr(&items[2])?);
                    Ok(Expr {
                        kind: ExprKind::VarDecl { name, init },
                        span,
                    })
                }
                "set!" => {
                    if items.len() != 3 {
                        return Err(Diagnostic::new(
                            "parse",
                            span,
                            "set! syntax: (set! name value-expr)",
                        ));
                    }
                    let name = expect_sym(&items[1], "variable name")?;
                    let value = Box::new(parse_expr(&items[2])?);
                    Ok(Expr {
                        kind: ExprKind::Set { name, value },
                        span,
                    })
                }
                "do" => {
                    let mut exprs = Vec::new();
                    for e in &items[1..] {
                        exprs.push(parse_expr(e)?);
                    }
                    Ok(Expr {
                        kind: ExprKind::Do(exprs),
                        span,
                    })
                }
                "if" => {
                    if items.len() != 4 {
                        return Err(Diagnostic::new(
                            "parse",
                            span,
                            "if syntax: (if cond then-expr else-expr)",
                        ));
                    }
                    Ok(Expr {
                        kind: ExprKind::If {
                            cond: Box::new(parse_expr(&items[1])?),
                            then_br: Box::new(parse_expr(&items[2])?),
                            else_br: Box::new(parse_expr(&items[3])?),
                        },
                        span,
                    })
                }
                "cond" => {
                    if items.len() < 3 {
                        return Err(Diagnostic::new(
                            "parse",
                            span,
                            "cond syntax: (cond (test1 expr1) ... (else default-expr))",
                        ));
                    }
                    let last = &items[items.len() - 1];
                    let last_list = match &last.kind {
                        SExprKind::List(l) if l.len() >= 2 => l,
                        _ => {
                            return Err(Diagnostic::new(
                                "parse",
                                last.span,
                                "cond must end with (else expr...)",
                            ));
                        }
                    };
                    let else_kw = expect_sym(&last_list[0], "'else'")?;
                    if else_kw != "else" {
                        return Err(Diagnostic::new(
                            "parse",
                            last_list[0].span,
                            "last clause of cond must start with 'else'",
                        ));
                    }
                    let mut acc = parse_cond_body(&last_list[1..], last.span)?;
                    for clause in items[1..items.len() - 1].iter().rev() {
                        let cl = match &clause.kind {
                            SExprKind::List(l) if l.len() >= 2 => l,
                            _ => {
                                return Err(Diagnostic::new(
                                    "parse",
                                    clause.span,
                                    "cond clause must be (test expr...)",
                                ));
                            }
                        };
                        let cond_expr = parse_expr(&cl[0])?;
                        let then_expr = parse_cond_body(&cl[1..], clause.span)?;
                        acc = Expr {
                            kind: ExprKind::If {
                                cond: Box::new(cond_expr),
                                then_br: Box::new(then_expr),
                                else_br: Box::new(acc),
                            },
                            span: clause.span,
                        };
                    }
                    Ok(acc)
                }
                "while" => {
                    if items.len() < 3 {
                        return Err(Diagnostic::new(
                            "parse",
                            span,
                            "while syntax: (while cond body...)",
                        ));
                    }
                    let cond = Box::new(parse_expr(&items[1])?);
                    let mut body = Vec::new();
                    for e in &items[2..] {
                        body.push(parse_expr(e)?);
                    }
                    Ok(Expr {
                        kind: ExprKind::While { cond, body },
                        span,
                    })
                }
                "match" => {
                    if items.len() < 3 {
                        return Err(Diagnostic::new(
                            "parse",
                            span,
                            "match syntax: (match expr ((Variant a b) body...) ...)",
                        ));
                    }
                    let scrutinee = Box::new(parse_expr(&items[1])?);
                    let mut arms = Vec::new();
                    for arm_expr in &items[2..] {
                        let arm_items = match &arm_expr.kind {
                            SExprKind::List(a) if a.len() >= 2 => a,
                            _ => {
                                return Err(Diagnostic::new(
                                    "parse",
                                    arm_expr.span,
                                    "match arm must be ((Variant bindings...) body...)",
                                ));
                            }
                        };
                        let pat_items = match &arm_items[0].kind {
                            SExprKind::List(p) if !p.is_empty() => p,
                            _ => {
                                return Err(Diagnostic::new(
                                    "parse",
                                    arm_items[0].span,
                                    "match pattern must be (Variant bindings...)",
                                ));
                            }
                        };
                        let variant = expect_sym(&pat_items[0], "variant name")?;
                        let mut bindings = Vec::new();
                        for b in &pat_items[1..] {
                            bindings.push(expect_sym(b, "pattern binding")?);
                        }
                        let mut body = Vec::new();
                        for e in &arm_items[1..] {
                            body.push(parse_expr(e)?);
                        }
                        arms.push(MatchArm {
                            variant,
                            bindings,
                            body,
                            span: arm_expr.span,
                        });
                    }
                    Ok(Expr {
                        kind: ExprKind::Match { scrutinee, arms },
                        span,
                    })
                }
                s if s.starts_with('.') && s.len() > 1 => {
                    if items.len() != 2 {
                        return Err(Diagnostic::new(
                            "parse",
                            span,
                            format!("field access syntax: ({} record-expr)", s),
                        ));
                    }
                    Ok(Expr {
                        kind: ExprKind::FieldAccess {
                            field: s[1..].to_string(),
                            target: Box::new(parse_expr(&items[1])?),
                        },
                        span,
                    })
                }
                _ => {
                    let mut args = Vec::new();
                    for a in &items[1..] {
                        args.push(parse_expr(a)?);
                    }
                    Ok(Expr {
                        kind: ExprKind::Call { callee: head, args },
                        span,
                    })
                }
            }
        }
    }
}
