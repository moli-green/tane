use std::env;
use std::fs;
use std::io::{self, BufRead, Read, Write};
use std::process;

#[derive(Debug, Clone)]
struct FormSpan {
    idx: usize,
    kind: String,
    name: String,
    start_byte: usize,
    end_byte: usize,
    start_line: usize,
    end_line: usize,
    hash: String,
}

fn short_hash(text: &str) -> String {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for b in text.as_bytes() {
        h ^= *b as u64;
        h = h.wrapping_mul(0x0000_0100_0000_01b3);
    }
    format!("{:04x}", (h ^ (h >> 32)) & 0xffff)
}

fn line_hash(line: &str) -> String {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for b in line.as_bytes() {
        h ^= *b as u64;
        h = h.wrapping_mul(0x0000_0100_0000_01b3);
    }
    format!("{:02x}", ((h ^ (h >> 32)) & 0xff))
}

fn json_escape(s: &str) -> String {
    s.replace('\\', "\\\\")
        .replace('"', "\\\"")
        .replace('\n', "\\n")
        .replace('\r', "\\r")
        .replace('\t', "\\t")
}

fn check_sexpr_balance(src: &str) -> Result<usize, String> {
    let bytes = src.as_bytes();
    let mut i = 0;
    let mut line = 1usize;
    let mut col = 1usize;
    let mut depth = 0i32;
    let mut top_forms = 0usize;
    let mut open_stack: Vec<(usize, usize)> = Vec::new();

    while i < bytes.len() {
        let b = bytes[i];
        if b == b';' {
            while i < bytes.len() && bytes[i] != b'\n' {
                i += 1;
            }
            continue;
        }
        if b == b'"' {
            let sline = line;
            let scol = col;
            i += 1;
            col += 1;
            let mut closed = false;
            while i < bytes.len() {
                let c = bytes[i];
                if c == b'\\' {
                    i += 2;
                    col += 2;
                    continue;
                }
                if c == b'"' {
                    i += 1;
                    col += 1;
                    closed = true;
                    break;
                }
                if c == b'\n' {
                    line += 1;
                    col = 1;
                } else {
                    col += 1;
                }
                i += 1;
            }
            if !closed {
                return Err(format!("unterminated string starting at {}:{}", sline, scol));
            }
            continue;
        }
        if b == b'(' {
            open_stack.push((line, col));
            depth += 1;
            i += 1;
            col += 1;
            continue;
        }
        if b == b')' {
            if depth == 0 {
                return Err(format!("unexpected ')' at {}:{}", line, col));
            }
            open_stack.pop();
            depth -= 1;
            if depth == 0 {
                top_forms += 1;
            }
            i += 1;
            col += 1;
            continue;
        }
        if b == b'\n' {
            line += 1;
            col = 1;
        } else {
            col += 1;
        }
        i += 1;
    }

    if let Some((ol, oc)) = open_stack.last() {
        return Err(format!(
            "unclosed '(' at {}:{} ({} unclosed total)",
            ol,
            oc,
            open_stack.len()
        ));
    }
    Ok(top_forms)
}

fn extract_head_and_name(form_text: &str) -> (String, String) {
    let inner = form_text.trim().strip_prefix('(').unwrap_or(form_text);
    let mut tokens = Vec::new();
    let bytes = inner.as_bytes();
    let mut i = 0;
    while i < bytes.len() && tokens.len() < 2 {
        while i < bytes.len() && bytes[i].is_ascii_whitespace() {
            i += 1;
        }
        if i >= bytes.len() {
            break;
        }
        if bytes[i] == b';' {
            while i < bytes.len() && bytes[i] != b'\n' {
                i += 1;
            }
            continue;
        }
        if bytes[i] == b'"' {
            let start = i;
            i += 1;
            while i < bytes.len() {
                if bytes[i] == b'\\' {
                    i += 2;
                    continue;
                }
                if bytes[i] == b'"' {
                    i += 1;
                    break;
                }
                i += 1;
            }
            tokens.push(inner[start..i.min(bytes.len())].to_string());
        } else {
            let start = i;
            while i < bytes.len()
                && !bytes[i].is_ascii_whitespace()
                && bytes[i] != b'('
                && bytes[i] != b')'
            {
                i += 1;
            }
            if i > start {
                tokens.push(inner[start..i].to_string());
            } else {
                break;
            }
        }
    }
    let kind = tokens.first().cloned().unwrap_or_else(|| "form".to_string());
    let name = tokens.get(1).cloned().unwrap_or_default();
    (kind, name)
}

fn scan_top_forms(src: &str) -> Vec<FormSpan> {
    let mut forms = Vec::new();
    let bytes = src.as_bytes();
    let mut i = 0;
    let mut line = 1usize;
    let mut depth = 0i32;
    let mut form_start_byte = 0usize;
    let mut form_start_line = 1usize;

    while i < bytes.len() {
        let b = bytes[i];
        if b == b';' {
            while i < bytes.len() && bytes[i] != b'\n' {
                i += 1;
            }
            continue;
        }
        if b == b'"' {
            i += 1;
            while i < bytes.len() {
                if bytes[i] == b'\\' {
                    i += 2;
                    continue;
                }
                if bytes[i] == b'"' {
                    i += 1;
                    break;
                }
                if bytes[i] == b'\n' {
                    line += 1;
                }
                i += 1;
            }
            continue;
        }
        if b == b'(' {
            if depth == 0 {
                form_start_byte = i;
                form_start_line = line;
            }
            depth += 1;
            i += 1;
            continue;
        }
        if b == b')' {
            if depth > 0 {
                depth -= 1;
                if depth == 0 {
                    let end_byte = i + 1;
                    let text = &src[form_start_byte..end_byte];
                    let (kind, name) = extract_head_and_name(text);
                    forms.push(FormSpan {
                        idx: forms.len(),
                        kind,
                        name,
                        start_byte: form_start_byte,
                        end_byte,
                        start_line: form_start_line,
                        end_line: line,
                        hash: short_hash(text),
                    });
                }
            }
            i += 1;
            continue;
        }
        if b == b'\n' {
            line += 1;
        }
        i += 1;
    }
    forms
}

fn parse_line_anchor(s: &str) -> Result<(usize, Option<&str>), String> {
    if let Some((l, h)) = s.split_once(':') {
        let line = l
            .parse::<usize>()
            .map_err(|_| format!("invalid line anchor '{}'", s))?;
        Ok((line, Some(h)))
    } else {
        let line = s
            .parse::<usize>()
            .map_err(|_| format!("invalid line number '{}'", s))?;
        Ok((line, None))
    }
}

struct Editor {
    path: String,
    disk_content: String,
    content: String,
    undo_stack: Vec<(String, String)>,
    redo_stack: Vec<(String, String)>,
    rev: usize,
}

impl Editor {
    fn open(path: String) -> Result<Self, String> {
        let content =
            fs::read_to_string(&path).map_err(|e| format!("could not open '{}': {}", path, e))?;
        Ok(Self {
            path,
            disk_content: content.clone(),
            content,
            undo_stack: Vec::new(),
            redo_stack: Vec::new(),
            rev: 0,
        })
    }

    fn forms(&self) -> Vec<FormSpan> {
        scan_top_forms(&self.content)
    }

    fn resolve_target(&self, selector: &str) -> Result<FormSpan, String> {
        let forms = self.forms();
        if let Some(num) = selector.strip_prefix('#') {
            let idx = num
                .parse::<usize>()
                .map_err(|_| format!("invalid form index '{}'", selector))?;
            return forms
                .into_iter()
                .nth(idx)
                .ok_or_else(|| format!("form index #{} out of range", idx));
        }
        if let Some(h) = selector.strip_prefix('@') {
            let matches: Vec<FormSpan> = forms.into_iter().filter(|f| f.hash == h).collect();
            return match matches.len() {
                0 => Err(format!(
                    "no form with hash '{}' (stale anchor? run 'outline')",
                    h
                )),
                1 => Ok(matches[0].clone()),
                _ => Err(format!("hash '{}' is ambiguous; use #idx", h)),
            };
        }
        if let Some((name_part, hash_part)) = selector.split_once('@') {
            let matches: Vec<FormSpan> = forms
                .into_iter()
                .filter(|f| f.name == name_part)
                .collect();
            if matches.is_empty() {
                return Err(format!("no top-level definition named '{}'", name_part));
            }
            for f in &matches {
                if f.hash == hash_part {
                    return Ok(f.clone());
                }
            }
            return Err(format!(
                "hash mismatch for '{}': expected @{}, current is @{} (L{}..{})",
                name_part, hash_part, matches[0].hash, matches[0].start_line, matches[0].end_line
            ));
        }
        let matches: Vec<FormSpan> = forms.into_iter().filter(|f| f.name == selector).collect();
        match matches.len() {
            0 => Err(format!("no top-level definition named '{}'", selector)),
            1 => Ok(matches[0].clone()),
            _ => Err(format!(
                "multiple definitions named '{}'; disambiguate with name@hash or #idx",
                selector
            )),
        }
    }

    fn print_outline(&self, json: bool) {
        let forms = self.forms();
        let line_count = self.content.lines().count();
        if json {
            let items: Vec<String> = forms
                .iter()
                .map(|f| {
                    format!(
                        "{{\"idx\":{},\"hash\":\"{}\",\"start_line\":{},\"end_line\":{},\"kind\":\"{}\",\"name\":\"{}\"}}",
                        f.idx,
                        f.hash,
                        f.start_line,
                        f.end_line,
                        json_escape(&f.kind),
                        json_escape(&f.name)
                    )
                })
                .collect();
            println!(
                "{{\"file\":\"{}\",\"lines\":{},\"rev\":{},\"forms\":[{}]}}",
                json_escape(&self.path),
                line_count,
                self.rev,
                items.join(",")
            );
            return;
        }
        let dirty = if self.content == self.disk_content {
            ""
        } else {
            " [modified]"
        };
        println!(
            "[outline] {} ({} lines, {} forms, rev={}){}",
            self.path,
            line_count,
            forms.len(),
            self.rev,
            dirty
        );
        for f in &forms {
            println!(
                "  #{:<3} [{}]  L{:<4}..{:<4} {:<10} {}",
                f.idx, f.hash, f.start_line, f.end_line, f.kind, f.name
            );
        }
    }

    fn cmd_show(&self, selector: &str, json: bool) -> Result<(), String> {
        let f = self.resolve_target(selector)?;
        let text = &self.content[f.start_byte..f.end_byte];
        if json {
            let lines: Vec<String> = text
                .lines()
                .enumerate()
                .map(|(offset, l)| {
                    format!(
                        "{{\"line\":{},\"hash\":\"{}\",\"text\":\"{}\"}}",
                        f.start_line + offset,
                        line_hash(l),
                        json_escape(l)
                    )
                })
                .collect();
            println!(
                "{{\"idx\":{},\"kind\":\"{}\",\"name\":\"{}\",\"hash\":\"{}\",\"start_line\":{},\"end_line\":{},\"lines\":[{}]}}",
                f.idx,
                json_escape(&f.kind),
                json_escape(&f.name),
                f.hash,
                f.start_line,
                f.end_line,
                lines.join(",")
            );
            return Ok(());
        }
        println!(
            "[show] #{} {} {} [{}] (L{}..{})",
            f.idx, f.kind, f.name, f.hash, f.start_line, f.end_line
        );
        for (offset, line) in text.lines().enumerate() {
            println!("{:>4}:{} | {}", f.start_line + offset, line_hash(line), line);
        }
        Ok(())
    }

    fn cmd_find(&self, needle: &str, json: bool) {
        let forms = self.forms();
        if json {
            let mut hits = Vec::new();
            for f in &forms {
                let text = &self.content[f.start_byte..f.end_byte];
                if text.contains(needle) {
                    let matched_lines: Vec<String> = text
                        .lines()
                        .enumerate()
                        .filter(|(_, l)| l.contains(needle))
                        .map(|(off, l)| {
                            format!(
                                "{{\"line\":{},\"hash\":\"{}\",\"text\":\"{}\"}}",
                                f.start_line + off,
                                line_hash(l),
                                json_escape(l.trim())
                            )
                        })
                        .collect();
                    hits.push(format!(
                        "{{\"idx\":{},\"hash\":\"{}\",\"kind\":\"{}\",\"name\":\"{}\",\"matches\":[{}]}}",
                        f.idx,
                        f.hash,
                        json_escape(&f.kind),
                        json_escape(&f.name),
                        matched_lines.join(",")
                    ));
                }
            }
            println!(
                "{{\"query\":\"{}\",\"count\":{},\"forms\":[{}]}}",
                json_escape(needle),
                hits.len(),
                hits.join(",")
            );
            return;
        }
        let mut hits = 0usize;
        for f in &forms {
            let text = &self.content[f.start_byte..f.end_byte];
            if text.contains(needle) {
                hits += 1;
                println!(
                    "  #{:<3} [{}]  L{}..{}  {} {}",
                    f.idx, f.hash, f.start_line, f.end_line, f.kind, f.name
                );
                for (offset, line) in text.lines().enumerate() {
                    if line.contains(needle) {
                        println!(
                            "       {:>4}:{} | {}",
                            f.start_line + offset,
                            line_hash(line),
                            line.trim()
                        );
                    }
                }
            }
        }
        println!("[find] '{}' matched {} form(s)", needle, hits);
    }

    fn apply_edit(&mut self, desc: String, new_content: String) -> Result<(), String> {
        check_sexpr_balance(&new_content)
            .map_err(|e| format!("edit rejected (unbalanced S-expr): {}", e))?;
        self.undo_stack.push((desc, self.content.clone()));
        self.redo_stack.clear();
        self.content = new_content;
        self.rev += 1;
        Ok(())
    }

    fn cmd_replace(&mut self, selector: &str, new_form: &str) -> Result<(), String> {
        let f = self.resolve_target(selector)?;
        let trimmed = new_form.trim();
        let count = check_sexpr_balance(trimmed)
            .map_err(|e| format!("replacement rejected: {}", e))?;
        if count != 1 {
            return Err(format!(
                "replacement must be exactly 1 balanced top-level S-expression, got {}",
                count
            ));
        }
        let mut next = String::with_capacity(self.content.len() + trimmed.len());
        next.push_str(&self.content[..f.start_byte]);
        next.push_str(trimmed);
        next.push_str(&self.content[f.end_byte..]);
        let new_hash = short_hash(trimmed);
        self.apply_edit(format!("replace {}@{}", f.name, f.hash), next)?;
        println!(
            "[ok] replaced {} [{} -> {}] (rev={})",
            f.name, f.hash, new_hash, self.rev
        );
        Ok(())
    }

    /// Scoped line-hash patch inside a single top-level S-expression definition!
    fn cmd_patch(
        &mut self,
        selector: &str,
        start_anchor: &str,
        end_anchor: Option<&str>,
        replacement: &str,
    ) -> Result<(), String> {
        let f = self.resolve_target(selector)?;
        let (s_line, s_hash) = parse_line_anchor(start_anchor)?;
        let (e_line, e_hash) = match end_anchor {
            Some(ea) => parse_line_anchor(ea)?,
            None => (s_line, s_hash),
        };
        if s_line < f.start_line || e_line > f.end_line || s_line > e_line {
            return Err(format!(
                "line range L{}..{} is outside {} (L{}..{})",
                s_line, e_line, f.name, f.start_line, f.end_line
            ));
        }

        let form_text = &self.content[f.start_byte..f.end_byte];
        let lines: Vec<&str> = form_text.lines().collect();
        let rel_start = s_line - f.start_line;
        let rel_end = e_line - f.start_line;

        if let Some(expected) = s_hash {
            let actual = line_hash(lines[rel_start]);
            if actual != expected {
                return Err(format!(
                    "line {} hash mismatch: expected {}, actual {} ('{}')",
                    s_line,
                    expected,
                    actual,
                    lines[rel_start].trim()
                ));
            }
        }
        if let Some(expected) = e_hash {
            let actual = line_hash(lines[rel_end]);
            if actual != expected {
                return Err(format!(
                    "line {} hash mismatch: expected {}, actual {} ('{}')",
                    e_line,
                    expected,
                    actual,
                    lines[rel_end].trim()
                ));
            }
        }

        let mut patched_lines: Vec<String> = Vec::new();
        for l in &lines[..rel_start] {
            patched_lines.push((*l).to_string());
        }
        let rep_trimmed = replacement.trim_end_matches('\n');
        if !rep_trimmed.is_empty() {
            for l in rep_trimmed.lines() {
                patched_lines.push(l.to_string());
            }
        }
        for l in &lines[rel_end + 1..] {
            patched_lines.push((*l).to_string());
        }
        let new_form = patched_lines.join("\n");

        let count = check_sexpr_balance(&new_form)
            .map_err(|e| format!("patch rejected (broke S-expr in '{}'): {}", f.name, e))?;
        if count != 1 {
            return Err(format!(
                "patch rejected: '{}' must remain 1 balanced top-level S-expression (got {})",
                f.name, count
            ));
        }

        let mut next = String::with_capacity(self.content.len() + new_form.len());
        next.push_str(&self.content[..f.start_byte]);
        next.push_str(&new_form);
        next.push_str(&self.content[f.end_byte..]);
        let new_hash = short_hash(&new_form);
        self.apply_edit(
            format!("patch {}@{} L{}..{}", f.name, f.hash, s_line, e_line),
            next,
        )?;
        println!(
            "[ok] patched {} L{}..{} [{} -> {}] (rev={})",
            f.name, s_line, e_line, f.hash, new_hash, self.rev
        );
        Ok(())
    }

    fn cmd_insert_after(&mut self, selector: &str, new_form: &str) -> Result<(), String> {
        let f = self.resolve_target(selector)?;
        let trimmed = new_form.trim();
        let count = check_sexpr_balance(trimmed)
            .map_err(|e| format!("insertion rejected: {}", e))?;
        if count == 0 {
            return Err("insertion must contain at least 1 balanced S-expression".to_string());
        }
        let mut next = String::with_capacity(self.content.len() + trimmed.len() + 4);
        next.push_str(&self.content[..f.end_byte]);
        next.push_str("\n\n");
        next.push_str(trimmed);
        next.push_str(&self.content[f.end_byte..]);
        let new_hash = short_hash(trimmed);
        self.apply_edit(format!("insert-after {}@{}", f.name, f.hash), next)?;
        println!(
            "[ok] inserted after {} [new={}] (rev={})",
            f.name, new_hash, self.rev
        );
        Ok(())
    }

    fn cmd_delete(&mut self, selector: &str) -> Result<(), String> {
        let f = self.resolve_target(selector)?;
        let mut end = f.end_byte;
        let bytes = self.content.as_bytes();
        while end < bytes.len() && (bytes[end] == b'\n' || bytes[end] == b'\r') {
            end += 1;
            if end < bytes.len() && bytes[end - 1] == b'\n' && bytes[end] != b'\n' {
                break;
            }
        }
        let mut next = String::with_capacity(self.content.len());
        next.push_str(&self.content[..f.start_byte]);
        next.push_str(&self.content[end..]);
        self.apply_edit(format!("delete {}@{}", f.name, f.hash), next)?;
        println!("[ok] deleted {} [{}] (rev={})", f.name, f.hash, self.rev);
        Ok(())
    }

    fn cmd_undo(&mut self) -> Result<(), String> {
        let Some((desc, prev)) = self.undo_stack.pop() else {
            return Err("nothing to undo".to_string());
        };
        self.redo_stack.push((desc.clone(), self.content.clone()));
        self.content = prev;
        self.rev += 1;
        println!("[undo] reverted '{}' (rev={})", desc, self.rev);
        Ok(())
    }

    fn cmd_redo(&mut self) -> Result<(), String> {
        let Some((desc, next)) = self.redo_stack.pop() else {
            return Err("nothing to redo".to_string());
        };
        self.undo_stack.push((desc.clone(), self.content.clone()));
        self.content = next;
        self.rev += 1;
        println!("[redo] reapplied '{}' (rev={})", desc, self.rev);
        Ok(())
    }

    fn cmd_history(&self) {
        if self.undo_stack.is_empty() {
            println!("[history] no edits yet (rev={})", self.rev);
            return;
        }
        println!("[history] {} edit(s) in undo stack:", self.undo_stack.len());
        for (i, (desc, _)) in self.undo_stack.iter().enumerate() {
            println!("  {}: {}", i + 1, desc);
        }
    }

    fn cmd_diff(&self) {
        if self.content == self.disk_content {
            println!("[diff] clean (matches disk)");
            return;
        }
        let old_forms = scan_top_forms(&self.disk_content);
        let new_forms = self.forms();
        println!(
            "[diff] {} -> {} forms (rev={})",
            old_forms.len(),
            new_forms.len(),
            self.rev
        );
        for nf in &new_forms {
            match old_forms
                .iter()
                .find(|of| of.name == nf.name && of.kind == nf.kind)
            {
                None => println!(
                    "  + {} {} [{}] (L{}..{})",
                    nf.kind, nf.name, nf.hash, nf.start_line, nf.end_line
                ),
                Some(of) if of.hash != nf.hash => println!(
                    "  ~ {} {} [{} -> {}] (L{}..{})",
                    nf.kind, nf.name, of.hash, nf.hash, nf.start_line, nf.end_line
                ),
                _ => {}
            }
        }
        for of in &old_forms {
            if !new_forms
                .iter()
                .any(|nf| nf.name == of.name && nf.kind == of.kind)
            {
                println!("  - {} {} [{}]", of.kind, of.name, of.hash);
            }
        }
    }

    fn cmd_save(&mut self) -> Result<(), String> {
        let count = check_sexpr_balance(&self.content)
            .map_err(|e| format!("save refused (unbalanced S-expr): {}", e))?;
        fs::write(&self.path, &self.content)
            .map_err(|e| format!("failed to write '{}': {}", self.path, e))?;
        self.disk_content = self.content.clone();
        println!(
            "[saved] {} ({} bytes, {} balanced top-level forms)",
            self.path,
            self.content.len(),
            count
        );
        Ok(())
    }
}

fn read_block_until_dot<R: BufRead>(reader: &mut R) -> io::Result<String> {
    let mut buf = String::new();
    let mut line = String::new();
    loop {
        line.clear();
        let n = reader.read_line(&mut line)?;
        if n == 0 {
            break;
        }
        if line.trim() == "." {
            break;
        }
        buf.push_str(&line);
    }
    Ok(buf)
}

fn read_all_stdin() -> Result<String, String> {
    let mut buf = String::new();
    io::stdin()
        .read_to_string(&mut buf)
        .map_err(|e| format!("failed to read stdin: {}", e))?;
    Ok(buf)
}

fn print_help() {
    println!(
        "tane-ed v0.2 commands (selector = name | name@hash | @hash | #idx):\n\
         \x20 outline | o                       List top-level S-expr definitions with hashes\n\
         \x20 show <sel> | s <sel>              Show definition with LINE:HASH anchors\n\
         \x20 find <text> | f <text>            Find definitions containing text\n\
         \x20 replace <sel>                     Replace whole definition (end with '.')\n\
         \x20 patch <sel> <L:H> [L2:H2]         Patch line(s) inside <sel> (end with '.')\n\
         \x20 insert-after <sel>                Insert new definition after <sel> (end with '.')\n\
         \x20 delete <sel>                      Delete definition\n\
         \x20 undo | redo | history             Multi-level undo/redo\n\
         \x20 diff | check | save (w) | quit    Inspect diff, check parens, save, exit"
    );
}

fn main() {
    let raw_args: Vec<String> = env::args().collect();
    let json = raw_args.iter().any(|a| a == "--json");
    let use_stdin = raw_args.iter().any(|a| a == "--stdin");
    let args: Vec<String> = raw_args
        .into_iter()
        .filter(|a| a != "--json" && a != "--stdin")
        .collect();

    if args.len() < 2 {
        eprintln!(
            "Usage:\n\
             \x20 tane-ed <file.tane>                                    (interactive REPL)\n\
             \x20 tane-ed <file.tane> outline|check [--json]\n\
             \x20 tane-ed <file.tane> show <sel> [--json]\n\
             \x20 tane-ed <file.tane> find <text> [--json]\n\
             \x20 tane-ed <file.tane> replace <sel> --stdin\n\
             \x20 tane-ed <file.tane> patch <sel> <L:H> [L2:H2] --stdin\n\
             \x20 tane-ed <file.tane> insert-after <sel> --stdin\n\
             \x20 tane-ed <file.tane> delete <sel>"
        );
        process::exit(2);
    }

    let mut ed = match Editor::open(args[1].clone()) {
        Ok(e) => e,
        Err(e) => {
            eprintln!("[error] {}", e);
            process::exit(1);
        }
    };

    // One-shot CLI mode
    if args.len() >= 3 {
        let res = match args[2].as_str() {
            "outline" | "o" => {
                ed.print_outline(json);
                Ok(())
            }
            "show" | "s" => {
                let Some(sel) = args.get(3) else {
                    eprintln!("[error] usage: tane-ed <file> show <selector>");
                    process::exit(2);
                };
                ed.cmd_show(sel, json)
            }
            "find" | "f" => {
                let Some(q) = args.get(3) else {
                    eprintln!("[error] usage: tane-ed <file> find <text>");
                    process::exit(2);
                };
                ed.cmd_find(q, json);
                Ok(())
            }
            "check" => match check_sexpr_balance(&ed.content) {
                Ok(n) => {
                    if json {
                        println!("{{\"ok\":true,\"forms\":{}}}", n);
                    } else {
                        println!("[ok] {} balanced top-level S-expressions", n);
                    }
                    Ok(())
                }
                Err(e) => Err(e),
            },
            "replace" | "r" => {
                let Some(sel) = args.get(3) else {
                    eprintln!("[error] usage: tane-ed <file> replace <sel> --stdin");
                    process::exit(2);
                };
                if !use_stdin {
                    Err("one-shot replace requires --stdin".to_string())
                } else {
                    read_all_stdin()
                        .and_then(|body| ed.cmd_replace(sel, &body))
                        .and_then(|_| ed.cmd_save())
                }
            }
            "patch" | "p" => {
                let (Some(sel), Some(start_a)) = (args.get(3), args.get(4)) else {
                    eprintln!("[error] usage: tane-ed <file> patch <sel> <L:H> [L2:H2] --stdin");
                    process::exit(2);
                };
                let end_a = args.get(5).map(|s| s.as_str());
                if !use_stdin {
                    Err("one-shot patch requires --stdin".to_string())
                } else {
                    read_all_stdin()
                        .and_then(|body| ed.cmd_patch(sel, start_a, end_a, &body))
                        .and_then(|_| ed.cmd_save())
                }
            }
            "insert-after" | "ia" => {
                let Some(sel) = args.get(3) else {
                    eprintln!("[error] usage: tane-ed <file> insert-after <sel> --stdin");
                    process::exit(2);
                };
                if !use_stdin {
                    Err("one-shot insert-after requires --stdin".to_string())
                } else {
                    read_all_stdin()
                        .and_then(|body| ed.cmd_insert_after(sel, &body))
                        .and_then(|_| ed.cmd_save())
                }
            }
            "delete" | "d" => {
                let Some(sel) = args.get(3) else {
                    eprintln!("[error] usage: tane-ed <file> delete <sel>");
                    process::exit(2);
                };
                ed.cmd_delete(sel).and_then(|_| ed.cmd_save())
            }
            other => Err(format!("unknown one-shot command '{}'", other)),
        };
        if let Err(e) = res {
            eprintln!("[error] {}", e);
            process::exit(1);
        }
        return;
    }

    // Interactive REPL mode
    ed.print_outline(json);
    let stdin = io::stdin();
    let mut reader = stdin.lock();
    let mut line = String::new();
    loop {
        line.clear();
        let _ = io::stdout().flush();
        let n = match reader.read_line(&mut line) {
            Ok(n) => n,
            Err(e) => {
                eprintln!("[error] read error: {}", e);
                break;
            }
        };
        if n == 0 {
            break;
        }
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') {
            continue;
        }
        let mut parts = trimmed.splitn(2, char::is_whitespace);
        let cmd = parts.next().unwrap_or("");
        let rest = parts.next().unwrap_or("").trim();

        let res = match cmd {
            "help" | "h" => {
                print_help();
                Ok(())
            }
            "outline" | "o" => {
                ed.print_outline(json);
                Ok(())
            }
            "show" | "s" => ed.cmd_show(rest, json),
            "find" | "f" => {
                ed.cmd_find(rest, json);
                Ok(())
            }
            "replace" | "r" => match read_block_until_dot(&mut reader) {
                Ok(body) => ed.cmd_replace(rest, &body),
                Err(e) => Err(format!("input error: {}", e)),
            },
            "patch" | "p" => {
                let p_args: Vec<&str> = rest.split_whitespace().collect();
                if p_args.len() < 2 || p_args.len() > 3 {
                    Err("usage: patch <sel> <L:H> [L2:H2]".to_string())
                } else {
                    let end_a = p_args.get(2).copied();
                    match read_block_until_dot(&mut reader) {
                        Ok(body) => ed.cmd_patch(p_args[0], p_args[1], end_a, &body),
                        Err(e) => Err(format!("input error: {}", e)),
                    }
                }
            }
            "insert-after" | "ia" => match read_block_until_dot(&mut reader) {
                Ok(body) => ed.cmd_insert_after(rest, &body),
                Err(e) => Err(format!("input error: {}", e)),
            },
            "delete" | "d" => ed.cmd_delete(rest),
            "undo" | "u" => ed.cmd_undo(),
            "redo" => ed.cmd_redo(),
            "history" => {
                ed.cmd_history();
                Ok(())
            }
            "diff" => {
                ed.cmd_diff();
                Ok(())
            }
            "check" => match check_sexpr_balance(&ed.content) {
                Ok(n) => {
                    println!("[ok] {} balanced top-level S-expressions", n);
                    Ok(())
                }
                Err(e) => Err(e),
            },
            "save" | "w" => ed.cmd_save(),
            "quit" | "q" => break,
            other => Err(format!("unknown command '{}' (type 'help')", other)),
        };

        if let Err(e) = res {
            eprintln!("[error] {}", e);
        }
    }
}
