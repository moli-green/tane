use crate::diag::{Diagnostic, Span};

#[derive(Debug, Clone)]
pub enum SExprKind {
    Int(i64),
    Bool(bool),
    Str(String),
    Sym(String),
    List(Vec<SExpr>),
}

#[derive(Debug, Clone)]
pub struct SExpr {
    pub kind: SExprKind,
    pub span: Span,
}

#[derive(Debug, Clone)]
enum TokenKind {
    LParen,
    RParen,
    Int(i64),
    Str(String),
    Sym(String),
}

#[derive(Debug, Clone)]
struct Token {
    kind: TokenKind,
    span: Span,
}

fn lex(src: &str) -> Result<Vec<Token>, Diagnostic> {
    let mut tokens = Vec::new();
    let chars: Vec<char> = src.chars().collect();
    let mut i = 0;
    let mut line = 1;
    let mut col = 1;

    while i < chars.len() {
        let c = chars[i];
        if c == ' ' || c == '\t' || c == '\r' {
            i += 1;
            col += 1;
            continue;
        }
        if c == '\n' {
            i += 1;
            line += 1;
            col = 1;
            continue;
        }
        if c == ';' {
            while i < chars.len() && chars[i] != '\n' {
                i += 1;
                col += 1;
            }
            continue;
        }
        let span = Span::new(line, col);
        if c == '(' {
            tokens.push(Token {
                kind: TokenKind::LParen,
                span,
            });
            i += 1;
            col += 1;
            continue;
        }
        if c == ')' {
            tokens.push(Token {
                kind: TokenKind::RParen,
                span,
            });
            i += 1;
            col += 1;
            continue;
        }
        if c == '"' {
            i += 1;
            col += 1;
            let mut s = String::new();
            let mut closed = false;
            while i < chars.len() {
                let ch = chars[i];
                if ch == '"' {
                    i += 1;
                    col += 1;
                    closed = true;
                    break;
                }
                if ch == '\\' {
                    i += 1;
                    col += 1;
                    if i >= chars.len() {
                        return Err(Diagnostic::new("parse", span, "unterminated string escape"));
                    }
                    let esc = match chars[i] {
                        'n' => '\n',
                        'r' => '\r',
                        't' => '\t',
                        '\\' => '\\',
                        '"' => '"',
                        other => {
                            return Err(Diagnostic::new(
                                "parse",
                                Span::new(line, col),
                                format!("unknown string escape '\\{}'", other),
                            ));
                        }
                    };
                    s.push(esc);
                    i += 1;
                    col += 1;
                } else {
                    if ch == '\n' {
                        line += 1;
                        col = 1;
                    } else {
                        col += 1;
                    }
                    s.push(ch);
                    i += 1;
                }
            }
            if !closed {
                return Err(Diagnostic::new("parse", span, "unterminated string literal"));
            }
            tokens.push(Token {
                kind: TokenKind::Str(s),
                span,
            });
            continue;
        }

        // Atom (number or symbol)
        let start = i;
        while i < chars.len() {
            let ch = chars[i];
            if ch.is_whitespace() || ch == '(' || ch == ')' || ch == ';' || ch == '"' {
                break;
            }
            i += 1;
            col += 1;
        }
        let atom: String = chars[start..i].iter().collect();
        if let Ok(n) = atom.parse::<i64>() {
            tokens.push(Token {
                kind: TokenKind::Int(n),
                span,
            });
        } else {
            tokens.push(Token {
                kind: TokenKind::Sym(atom),
                span,
            });
        }
    }

    Ok(tokens)
}

pub fn parse_sexprs(src: &str) -> Result<Vec<SExpr>, Diagnostic> {
    let tokens = lex(src)?;
    let mut pos = 0;
    let mut forms = Vec::new();
    while pos < tokens.len() {
        forms.push(parse_one(&tokens, &mut pos)?);
    }
    Ok(forms)
}

fn parse_one(tokens: &[Token], pos: &mut usize) -> Result<SExpr, Diagnostic> {
    let tok = &tokens[*pos];
    match &tok.kind {
        TokenKind::LParen => {
            let span = tok.span;
            *pos += 1;
            let mut items = Vec::new();
            while *pos < tokens.len() {
                if matches!(tokens[*pos].kind, TokenKind::RParen) {
                    *pos += 1;
                    return Ok(SExpr {
                        kind: SExprKind::List(items),
                        span,
                    });
                }
                items.push(parse_one(tokens, pos)?);
            }
            Err(Diagnostic::new("parse", span, "unclosed '('"))
        }
        TokenKind::RParen => Err(Diagnostic::new("parse", tok.span, "unexpected ')'")),
        TokenKind::Int(n) => {
            *pos += 1;
            Ok(SExpr {
                kind: SExprKind::Int(*n),
                span: tok.span,
            })
        }
        TokenKind::Str(s) => {
            *pos += 1;
            Ok(SExpr {
                kind: SExprKind::Str(s.clone()),
                span: tok.span,
            })
        }
        TokenKind::Sym(s) => {
            *pos += 1;
            let kind = match s.as_str() {
                "true" => SExprKind::Bool(true),
                "false" => SExprKind::Bool(false),
                _ => SExprKind::Sym(s.clone()),
            };
            Ok(SExpr {
                kind,
                span: tok.span,
            })
        }
    }
}
