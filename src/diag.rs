use std::fmt;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Span {
    pub line: usize,
    pub col: usize,
}

impl Span {
    pub fn new(line: usize, col: usize) -> Self {
        Self { line, col }
    }
}

#[derive(Debug, Clone)]
pub struct Diagnostic {
    pub phase: &'static str,
    pub span: Span,
    pub message: String,
}

impl Diagnostic {
    pub fn new(phase: &'static str, span: Span, message: impl Into<String>) -> Self {
        Self {
            phase,
            span,
            message: message.into(),
        }
    }

    pub fn to_json(&self) -> String {
        let escaped = self
            .message
            .replace('\\', "\\\\")
            .replace('"', "\\\"")
            .replace('\n', "\\n");
        format!(
            "{{\"phase\":\"{}\",\"line\":{},\"col\":{},\"message\":\"{}\"}}",
            self.phase, self.span.line, self.span.col, escaped
        )
    }
}

impl fmt::Display for Diagnostic {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "[{}] {}:{}: {}",
            self.phase, self.span.line, self.span.col, self.message
        )
    }
}

pub fn format_diagnostics(diags: &[Diagnostic], json: bool) -> String {
    if json {
        let items: Vec<String> = diags.iter().map(|d| d.to_json()).collect();
        format!("[{}]", items.join(","))
    } else {
        diags
            .iter()
            .map(|d| d.to_string())
            .collect::<Vec<_>>()
            .join("\n")
    }
}
