mod ast;
mod codegen;
mod diag;
mod runtime;

mod frame;
mod sexpr;
mod typecheck;

use std::collections::HashSet;
use std::env;
use std::fs;
use std::path::PathBuf;
use std::process;

use crate::diag::{Diagnostic, format_diagnostics};
use crate::runtime::HostMode;

const SPEC_MD: &str = include_str!("../SKILL.md");

fn print_usage() {
    eprintln!(
        "tane 0.2.0 — Statically-typed S-expression language for deterministic WASI simulation\n\n\
         Usage:\n\
         \x20 tane check    <file.tane> [--json]\n\
         \x20 tane build    <file.tane> [-o <out.wasm>] [--json]\n\
         \x20 tane run      <file.tane> [--json]\n\
         \x20 tane sim      <file.tane> [--seed <u64>] [--json]\n\
         \x20 tane test     <file.tane> [--seeds <start>..<end>] [--json]\n\
         \x20 tane snapshot <file.tane> [--seed <u64>] [--update]\n\
         \x20 tane frame    <file.tane> [--seed <u64>] [--type <cmd>]... [--keys <spec>] [--ticks <n>] [--png <out.png>] [--scale <n>] [--ascii] [--json]\n\
         \x20 tane spec"
    );
}

fn collect_local_defs(forms: &[sexpr::SExpr]) -> HashSet<String> {
    let mut defs = HashSet::new();
    for form in forms {
        if let sexpr::SExprKind::List(items) = &form.kind {
            if items.len() >= 2 {
                if let (
                    sexpr::SExprKind::Sym(head),
                    sexpr::SExprKind::Sym(name),
                ) = (&items[0].kind, &items[1].kind)
                {
                    match head.as_str() {
                        "fn" | "export-fn" | "global" | "record" => {
                            defs.insert(name.clone());
                        }
                        "enum" => {
                            defs.insert(name.clone());
                            for v in &items[2..] {
                                if let sexpr::SExprKind::List(vi) = &v.kind {
                                    if let Some(sexpr::SExpr {
                                        kind: sexpr::SExprKind::Sym(vname),
                                        ..
                                    }) = vi.first()
                                    {
                                        defs.insert(vname.clone());
                                    }
                                }
                            }
                        }
                        _ => {}
                    }
                }
            }
        }
    }
    defs
}

fn qualify_sexpr(
    expr: sexpr::SExpr,
    prefix: &str,
    defs: &HashSet<String>,
    shadowed: &HashSet<String>,
) -> sexpr::SExpr {
    let span = expr.span;
    match expr.kind {
        sexpr::SExprKind::Sym(s) => {
            if defs.contains(&s) && !shadowed.contains(&s) {
                sexpr::SExpr {
                    kind: sexpr::SExprKind::Sym(format!("{}/{}", prefix, s)),
                    span,
                }
            } else {
                sexpr::SExpr {
                    kind: sexpr::SExprKind::Sym(s),
                    span,
                }
            }
        }
        sexpr::SExprKind::List(items) => {
            if items.is_empty() {
                return sexpr::SExpr {
                    kind: sexpr::SExprKind::List(items),
                    span,
                };
            }
            let head: Option<String> = match &items[0].kind {
                sexpr::SExprKind::Sym(h) => Some(h.clone()),
                _ => None,
            };
            let head_ref = head.as_deref();
            let mut next_shadow = shadowed.clone();
            if matches!(head_ref, Some("fn") | Some("export-fn")) && items.len() >= 5 {
                if let sexpr::SExprKind::List(params) = &items[2].kind {
                    for p in params {
                        if let sexpr::SExprKind::List(pair) = &p.kind {
                            if let Some(sexpr::SExpr {
                                kind: sexpr::SExprKind::Sym(pname),
                                ..
                            }) = pair.first()
                            {
                                next_shadow.insert(pname.clone());
                            }
                        }
                    }
                }
            } else if head_ref == Some("let") && items.len() >= 3 {
                if let sexpr::SExprKind::List(binds) = &items[1].kind {
                    for b in binds {
                        if let sexpr::SExprKind::List(pair) = &b.kind {
                            if let Some(sexpr::SExpr {
                                kind: sexpr::SExprKind::Sym(bname),
                                ..
                            }) = pair.first()
                            {
                                next_shadow.insert(bname.clone());
                            }
                        }
                    }
                }
            }
            let new_items = items
                .into_iter()
                .enumerate()
                .map(|(i, it)| {
                    // Don't rename parameter names in (fn name ((p T) ...))
                    if matches!(head_ref, Some("fn") | Some("export-fn")) && i == 2 {
                        if let sexpr::SExprKind::List(params) = it.kind {
                            let new_params = params
                                .into_iter()
                                .map(|p| {
                                    if let sexpr::SExprKind::List(mut pair) = p.kind {
                                        if pair.len() == 2 {
                                            let pty = qualify_sexpr(
                                                pair.remove(1),
                                                prefix,
                                                defs,
                                                shadowed,
                                            );
                                            pair.push(pty);
                                        }
                                        sexpr::SExpr {
                                            kind: sexpr::SExprKind::List(pair),
                                            span: p.span,
                                        }
                                    } else {
                                        p
                                    }
                                })
                                .collect();
                            return sexpr::SExpr {
                                kind: sexpr::SExprKind::List(new_params),
                                span: it.span,
                            };
                        }
                    }
                    // Don't rename field names in (record Name (field Type) ...)
                    if head_ref == Some("record") && i >= 2 {
                        if let sexpr::SExprKind::List(mut pair) = it.kind {
                            if pair.len() == 2 {
                                let fty = qualify_sexpr(pair.remove(1), prefix, defs, shadowed);
                                pair.push(fty);
                            }
                            return sexpr::SExpr {
                                kind: sexpr::SExprKind::List(pair),
                                span: it.span,
                            };
                        }
                    }
                    let active_shadow = if matches!(head_ref, Some("fn") | Some("export-fn")) && i >= 4
                    {
                        &next_shadow
                    } else if head_ref == Some("let") && i >= 2 {
                        &next_shadow
                    } else {
                        shadowed
                    };
                    qualify_sexpr(it, prefix, defs, active_shadow)
                })
                .collect();
            sexpr::SExpr {
                kind: sexpr::SExprKind::List(new_items),
                span,
            }
        }
        other => sexpr::SExpr { kind: other, span },
    }
}

fn load_forms_recursive(
    path: &std::path::Path,
    prefix: Option<&str>,
    visited: &mut HashSet<(PathBuf, Option<String>)>,
    out: &mut Vec<sexpr::SExpr>,
) -> Result<(), Vec<Diagnostic>> {
    let canonical = fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
    let key = (canonical, prefix.map(|s| s.to_string()));
    if !visited.insert(key) {
        return Ok(());
    }
    let src = fs::read_to_string(path).map_err(|e| {
        vec![Diagnostic::new(
            "io",
            diag::Span::new(1, 1),
            format!("could not read '{}': {}", path.display(), e),
        )]
    })?;
    let forms = sexpr::parse_sexprs(&src).map_err(|d| vec![d])?;
    let base_dir = path.parent().unwrap_or_else(|| std::path::Path::new("."));
    let mut own_forms = Vec::new();
    for form in forms {
        if let sexpr::SExprKind::List(ref items) = form.kind {
            if let Some(sexpr::SExpr {
                kind: sexpr::SExprKind::Sym(head),
                ..
            }) = items.first()
            {
                if head == "import" {
                    if items.len() == 2 {
                        if let sexpr::SExprKind::Str(ref rel) = items[1].kind {
                            load_forms_recursive(&base_dir.join(rel), None, visited, out)?;
                            continue;
                        }
                        return Err(vec![Diagnostic::new(
                            "parse",
                            items[1].span,
                            "import path must be a string literal",
                        )]);
                    } else if items.len() == 4 {
                        let is_as = matches!(
                            &items[2].kind,
                            sexpr::SExprKind::Sym(s) if s == "as"
                        );
                        if !is_as {
                            return Err(vec![Diagnostic::new(
                                "parse",
                                items[2].span,
                                "import syntax: (import \"path.tane\") or (import \"path.tane\" as alias)",
                            )]);
                        }
                        let (sexpr::SExprKind::Str(rel), sexpr::SExprKind::Sym(alias)) =
                            (&items[1].kind, &items[3].kind)
                        else {
                            return Err(vec![Diagnostic::new(
                                "parse",
                                form.span,
                                "import syntax: (import \"path.tane\" as alias)",
                            )]);
                        };
                        load_forms_recursive(
                            &base_dir.join(rel),
                            Some(alias.as_str()),
                            visited,
                            out,
                        )?;
                        continue;
                    } else {
                        return Err(vec![Diagnostic::new(
                            "parse",
                            form.span,
                            "import syntax: (import \"path.tane\") or (import \"path.tane\" as alias)",
                        )]);
                    }
                }
            }
        }
        own_forms.push(form);
    }

    if let Some(pfx) = prefix {
        let defs = collect_local_defs(&own_forms);
        let empty_shadow = HashSet::new();
        for f in own_forms {
            out.push(qualify_sexpr(f, pfx, &defs, &empty_shadow));
        }
    } else {
        out.extend(own_forms);
    }
    Ok(())
}

fn compile_file(path: &str) -> Result<Vec<u8>, Vec<Diagnostic>> {
    let mut visited = HashSet::new();
    let mut forms = Vec::new();
    load_forms_recursive(std::path::Path::new(path), None, &mut visited, &mut forms)?;
    let program = ast::parse_program(&forms).map_err(|d| vec![d])?;
    let typed = typecheck::typecheck(&program)?;
    Ok(codegen::emit_wasm(&typed))
}

fn parse_seed_range(s: &str) -> Option<(u64, u64)> {
    let (a, b) = s.split_once("..")?;
    let start = a.parse::<u64>().ok()?;
    let end = b.parse::<u64>().ok()?;
    if start <= end {
        Some((start, end))
    } else {
        None
    }
}

fn json_escape(s: &str) -> String {
    s.replace('\\', "\\\\")
        .replace('"', "\\\"")
        .replace('\n', "\\n")
        .replace('\r', "\\r")
}

fn format_snapshot(seed: u64, rep: &runtime::RunReport) -> String {
    format!(
        "seed={}\nexit={}\nhash={:016x}\nrand_calls={}\nclock_calls={}\n---\n{}",
        seed, rep.exit_code, rep.output_hash, rep.rand_calls, rep.clock_calls, rep.stdout
    )
}

fn main() {
    let args: Vec<String> = env::args().collect();
    if args.len() < 2 {
        print_usage();
        process::exit(2);
    }

    let cmd = args[1].as_str();
    let json = args.iter().any(|a| a == "--json");

    match cmd {
        "spec" => {
            print!("{}", SPEC_MD);
        }
        "check" => {
            let Some(file) = args.get(2) else {
                print_usage();
                process::exit(2);
            };
            match compile_file(file) {
                Ok(_) => {
                    if json {
                        println!("{{\"ok\":true,\"diagnostics\":[]}}");
                    } else {
                        println!("ok: {}", file);
                    }
                }
                Err(diags) => {
                    eprintln!("{}", format_diagnostics(&diags, json));
                    process::exit(1);
                }
            }
        }
        "build" => {
            let Some(file) = args.get(2) else {
                print_usage();
                process::exit(2);
            };
            let out_path = if let Some(pos) = args.iter().position(|a| a == "-o") {
                args.get(pos + 1).cloned().unwrap_or_else(|| {
                    eprintln!("missing argument for -o");
                    process::exit(2);
                })
            } else {
                let mut p = PathBuf::from(file);
                p.set_extension("wasm");
                p.to_string_lossy().into_owned()
            };
            match compile_file(file) {
                Ok(wasm) => {
                    if let Err(e) = fs::write(&out_path, &wasm) {
                        eprintln!("failed to write '{}': {}", out_path, e);
                        process::exit(1);
                    }
                    if json {
                        println!(
                            "{{\"ok\":true,\"output\":\"{}\",\"bytes\":{}}}",
                            out_path,
                            wasm.len()
                        );
                    } else {
                        println!("built {} ({} bytes)", out_path, wasm.len());
                    }
                }
                Err(diags) => {
                    eprintln!("{}", format_diagnostics(&diags, json));
                    process::exit(1);
                }
            }
        }
        "run" => {
            let Some(file) = args.get(2) else {
                print_usage();
                process::exit(2);
            };
            let wasm = match compile_file(file) {
                Ok(w) => w,
                Err(diags) => {
                    eprintln!("{}", format_diagnostics(&diags, json));
                    process::exit(1);
                }
            };
            match runtime::run_wasm(&wasm, HostMode::Real, true) {
                Ok(rep) => {
                    if rep.exit_code != 0 {
                        process::exit(rep.exit_code as i32);
                    }
                }
                Err(fail) => {
                    eprintln!("runtime error: {}", fail.message);
                    process::exit(1);
                }
            }
        }
        "sim" => {
            let Some(file) = args.get(2) else {
                print_usage();
                process::exit(2);
            };
            let seed: u64 = if let Some(pos) = args.iter().position(|a| a == "--seed") {
                args.get(pos + 1)
                    .and_then(|s| s.parse::<u64>().ok())
                    .unwrap_or_else(|| {
                        eprintln!("invalid --seed value");
                        process::exit(2);
                    })
            } else {
                0
            };
            let wasm = match compile_file(file) {
                Ok(w) => w,
                Err(diags) => {
                    eprintln!("{}", format_diagnostics(&diags, json));
                    process::exit(1);
                }
            };
            match runtime::run_wasm(&wasm, HostMode::Deterministic { seed }, true) {
                Ok(rep) => {
                    eprintln!(
                        "[tane sim] seed={} exit={} rand_calls={} clock_calls={} hash={:016x}",
                        seed, rep.exit_code, rep.rand_calls, rep.clock_calls, rep.output_hash
                    );
                    if rep.exit_code != 0 {
                        process::exit(rep.exit_code as i32);
                    }
                }
                Err(fail) => {
                    eprintln!("[tane sim] seed={} FAILED: {}", seed, fail.message);
                    process::exit(1);
                }
            }
        }
        "test" => {
            let Some(file) = args.get(2) else {
                print_usage();
                process::exit(2);
            };
            let (start, end) = if let Some(pos) = args.iter().position(|a| a == "--seeds") {
                args.get(pos + 1)
                    .and_then(|s| parse_seed_range(s))
                    .unwrap_or_else(|| {
                        eprintln!("invalid --seeds range (expected start..end, e.g. 1..100)");
                        process::exit(2);
                    })
            } else {
                (1, 20)
            };
            let wasm = match compile_file(file) {
                Ok(w) => w,
                Err(diags) => {
                    eprintln!("{}", format_diagnostics(&diags, json));
                    process::exit(1);
                }
            };

            let mut passed: u64 = 0;
            let mut failures: Vec<(u64, String)> = Vec::new();
            let mut hashes: HashSet<u64> = HashSet::new();

            for seed in start..=end {
                match runtime::run_wasm(&wasm, HostMode::Deterministic { seed }, false) {
                    Ok(rep) if rep.exit_code == 0 => {
                        passed += 1;
                        hashes.insert(rep.output_hash);
                    }
                    Ok(rep) => {
                        failures.push((seed, format!("non-zero exit code {}", rep.exit_code)));
                    }
                    Err(fail) => {
                        failures.push((seed, fail.message));
                    }
                }
            }

            let total = end - start + 1;
            if json {
                let fail_json: Vec<String> = failures
                    .iter()
                    .map(|(s, m)| {
                        format!("{{\"seed\":{},\"reason\":\"{}\"}}", s, json_escape(m))
                    })
                    .collect();
                println!(
                    "{{\"ok\":{},\"total\":{},\"passed\":{},\"failed\":{},\"distinct_hashes\":{},\"failures\":[{}]}}",
                    failures.is_empty(),
                    total,
                    passed,
                    failures.len(),
                    hashes.len(),
                    fail_json.join(",")
                );
            } else if failures.is_empty() {
                println!(
                    "PASS: {}/{} seeds ({}..{}) ok ({} distinct trajectories)",
                    passed,
                    total,
                    start,
                    end,
                    hashes.len()
                );
            } else {
                eprintln!(
                    "FAIL: {}/{} seeds failed ({}..{})",
                    failures.len(),
                    total,
                    start,
                    end
                );
                for (seed, reason) in failures.iter().take(5) {
                    eprintln!("  seed {}: {}", seed, reason);
                }
                if let Some((first_seed, _)) = failures.first() {
                    eprintln!("Replay with: tane sim {} --seed {}", file, first_seed);
                }
            }

            if !failures.is_empty() {
                process::exit(1);
            }
        }
        "snapshot" => {
            let Some(file) = args.get(2) else {
                print_usage();
                process::exit(2);
            };
            let seed: u64 = if let Some(pos) = args.iter().position(|a| a == "--seed") {
                args.get(pos + 1)
                    .and_then(|s| s.parse::<u64>().ok())
                    .unwrap_or_else(|| {
                        eprintln!("invalid --seed value");
                        process::exit(2);
                    })
            } else {
                42
            };
            let update = args.iter().any(|a| a == "--update");
            let wasm = match compile_file(file) {
                Ok(w) => w,
                Err(diags) => {
                    eprintln!("{}", format_diagnostics(&diags, json));
                    process::exit(1);
                }
            };
            let rep = match runtime::run_wasm(&wasm, HostMode::Deterministic { seed }, false) {
                Ok(r) => r,
                Err(fail) => {
                    eprintln!("snapshot run failed (seed={}): {}", seed, fail.message);
                    process::exit(1);
                }
            };
            let actual = format_snapshot(seed, &rep);
            let snap_path = format!("{}.seed{}.snap", file, seed);
            if update {
                if let Err(e) = fs::write(&snap_path, &actual) {
                    eprintln!("failed to write snapshot '{}': {}", snap_path, e);
                    process::exit(1);
                }
                println!(
                    "updated snapshot {} (hash={:016x})",
                    snap_path, rep.output_hash
                );
            } else {
                let expected = match fs::read_to_string(&snap_path) {
                    Ok(s) => s,
                    Err(_) => {
                        eprintln!(
                            "missing snapshot '{}'. Run with --update to create it.",
                            snap_path
                        );
                        process::exit(1);
                    }
                };
                if actual == expected {
                    println!(
                        "snapshot ok: {} (hash={:016x})",
                        snap_path, rep.output_hash
                    );
                } else {
                    eprintln!("SNAPSHOT MISMATCH: {}", snap_path);
                    let exp_lines: Vec<&str> = expected.lines().collect();
                    let act_lines: Vec<&str> = actual.lines().collect();
                    let max_len = exp_lines.len().max(act_lines.len());
                    for i in 0..max_len {
                        let e = exp_lines.get(i).copied().unwrap_or("<EOF>");
                        let a = act_lines.get(i).copied().unwrap_or("<EOF>");
                        if e != a {
                            eprintln!("  first diff at line {}:", i + 1);
                            eprintln!("    expected: {}", e);
                            eprintln!("    actual:   {}", a);
                            break;
                        }
                    }
                    process::exit(1);
                }
            }
        }
        "frame" => {
            if args.len() < 3 {
                eprintln!("usage: tane frame <file.tane> [--seed N] [--type CMD]... [--keys SPEC] [--ticks N] [--png PATH] [--scale N] [--ascii] [--json]");
                process::exit(2);
            }
            let file_path = &args[2];
            let mut seed: u64 = 42;
            let mut type_cmds: Vec<String> = Vec::new();
            let mut key_steps: Vec<(i64, usize)> = Vec::new();
            let mut ticks: usize = 0;
            let mut png_path: Option<String> = None;
            let mut scale: usize = 2;
            let mut show_ascii = false;
            let mut json_out = false;

            let mut i = 3;
            while i < args.len() {
                match args[i].as_str() {
                    "--seed" => {
                        i += 1;
                        seed = args.get(i).and_then(|s| s.parse().ok()).unwrap_or(42);
                    }
                    "--type" => {
                        i += 1;
                        if let Some(s) = args.get(i) {
                            type_cmds.push(s.clone());
                        }
                    }
                    "--keys" => {
                        i += 1;
                        if let Some(s) = args.get(i) {
                            match frame::parse_key_steps(s) {
                                Ok(steps) => key_steps.extend(steps),
                                Err(e) => {
                                    eprintln!("error: {}", e);
                                    process::exit(2);
                                }
                            }
                        }
                    }
                    "--ticks" => {
                        i += 1;
                        ticks = args.get(i).and_then(|s| s.parse().ok()).unwrap_or(0);
                    }
                    "--png" => {
                        i += 1;
                        png_path = args.get(i).cloned();
                    }
                    "--scale" => {
                        i += 1;
                        scale = args.get(i).and_then(|s| s.parse().ok()).unwrap_or(2);
                    }
                    "--ascii" => show_ascii = true,
                    "--json" => json_out = true,
                    other => {
                        eprintln!("unknown flag '{}'", other);
                        process::exit(2);
                    }
                }
                i += 1;
            }

            let wasm = match compile_file(file_path) {
                Ok(w) => w,
                Err(diags) => {
                    eprint!("{}", diag::format_diagnostics(&diags, json_out));
                    process::exit(1);
                }
            };
            let cfg = frame::FrameConfig {
                seed,
                type_cmds,
                key_steps,
                ticks,
            };
            let res = match frame::capture_frame(&wasm, &cfg) {
                Ok(r) => r,
                Err(e) => {
                    eprintln!("frame capture error: {}", e);
                    process::exit(1);
                }
            };
            if let Some(ref p) = png_path {
                if let Err(e) = frame::write_png(std::path::Path::new(p), res.width, res.height, &res.rgba, scale) {
                    eprintln!("error: {}", e);
                    process::exit(1);
                }
            }
            let ascii = if show_ascii {
                Some(frame::render_ascii(res.width, res.height, &res.rgba, 80, 25))
            } else {
                None
            };
            if json_out {
                let png_json = png_path
                    .as_ref()
                    .map(|p| format!("\"{}\"", json_escape(p)))
                    .unwrap_or_else(|| "null".to_string());
                let asc_json = ascii
                    .as_ref()
                    .map(|a| format!("\"{}\"", json_escape(a)))
                    .unwrap_or_else(|| "null".to_string());
                println!(
                    "{{\"ok\":true,\"width\":{},\"height\":{},\"task_id\":{},\"seed\":{},\"fb_hash\":\"{:016x}\",\"png\":{},\"ascii\":{}}}",
                    res.width, res.height, res.task_id, seed, res.fb_hash, png_json, asc_json
                );
            } else {
                println!(
                    "[frame] {}x{} task={} seed={} fb_hash={:016x}{}",
                    res.width,
                    res.height,
                    res.task_id,
                    seed,
                    res.fb_hash,
                    png_path.as_ref().map(|p| format!(" png={}", p)).unwrap_or_default()
                );
                if let Some(a) = ascii {
                    print!("{}", a);
                }
            }
        }
        _ => {
            print_usage();
            process::exit(2);
        }
    }
}
