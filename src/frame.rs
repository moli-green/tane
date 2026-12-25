use std::fs;
use std::path::Path;

use wasmi::{Caller, Engine, Linker, Module, Store};

use crate::runtime::{fnv1a_64, HostMode, HostState};

pub struct FrameConfig {
    pub seed: u64,
    pub type_cmds: Vec<String>,
    pub key_steps: Vec<(i64, usize)>,
    pub ticks: usize,
}

pub struct FrameResult {
    pub width: usize,
    pub height: usize,
    pub task_id: i64,
    pub fb_hash: u64,
    pub rgba: Vec<u8>,
}

pub fn parse_key_steps(spec: &str) -> Result<Vec<(i64, usize)>, String> {
    let mut out = Vec::new();
    for part in spec.split(',') {
        let p = part.trim();
        if p.is_empty() {
            continue;
        }
        let (keys_str, count) = if let Some((k, c)) = p.split_once(':') {
            let n = c
                .parse::<usize>()
                .map_err(|_| format!("invalid repeat count in '{}'", p))?;
            (k, n)
        } else {
            (p, 1)
        };
        let mut mask: i64 = 0;
        for tok in keys_str.split('+') {
            match tok.trim().to_ascii_lowercase().as_str() {
                "left" | "a" => mask |= 1,
                "right" | "d" => mask |= 2,
                "fire" | "space" | "z" => mask |= 4,
                "r" | "restart" => mask |= 8,
                "up" | "w" => mask |= 16,
                "down" | "s" => mask |= 32,
                "bomb" | "x" => mask |= 64,
                "focus" | "shift" => mask |= 128,
                "none" | "wait" | "0" => {}
                other => return Err(format!("unknown key token '{}'", other)),
            }
        }
        out.push((mask, count));
    }
    Ok(out)
}

pub fn capture_frame(wasm_bytes: &[u8], cfg: &FrameConfig) -> Result<FrameResult, String> {
    let engine = Engine::default();
    let module = Module::new(&engine, wasm_bytes).map_err(|e| format!("wasm load error: {e}"))?;
    let mut store = Store::new(
        &engine,
        HostState::new(HostMode::Deterministic { seed: cfg.seed }, false),
    );
    let mut linker = <Linker<HostState>>::new(&engine);

    linker
        .func_wrap(
            "wasi_snapshot_preview1",
            "fd_write",
            |mut caller: Caller<'_, HostState>,
             _fd: i32,
             iovs: i32,
             iovs_len: i32,
             nwritten_ptr: i32|
             -> i32 {
                let Some(mem) = caller.get_export("memory").and_then(|e| e.into_memory()) else {
                    return 1;
                };
                let mut total: u32 = 0;
                for idx in 0..iovs_len {
                    let base = (iovs as usize) + (idx as usize) * 8;
                    let mut hdr = [0u8; 8];
                    if mem.read(&caller, base, &mut hdr).is_err() {
                        return 1;
                    }
                    let len = u32::from_le_bytes([hdr[4], hdr[5], hdr[6], hdr[7]]);
                    total = total.wrapping_add(len);
                }
                let _ = mem.write(&mut caller, nwritten_ptr as usize, &total.to_le_bytes());
                0
            },
        )
        .map_err(|e| format!("link fd_write error: {e}"))?;

    linker
        .func_wrap(
            "wasi_snapshot_preview1",
            "clock_time_get",
            |mut caller: Caller<'_, HostState>, _id: i32, _precision: i64, time_ptr: i32| -> i32 {
                let Some(mem) = caller.get_export("memory").and_then(|e| e.into_memory()) else {
                    return 1;
                };
                let now = caller.data_mut().now_ns();
                if mem
                    .write(&mut caller, time_ptr as usize, &now.to_le_bytes())
                    .is_err()
                {
                    return 1;
                }
                0
            },
        )
        .map_err(|e| format!("link clock_time_get error: {e}"))?;

    linker
        .func_wrap(
            "wasi_snapshot_preview1",
            "random_get",
            |mut caller: Caller<'_, HostState>, buf_ptr: i32, buf_len: i32| -> i32 {
                let Some(mem) = caller.get_export("memory").and_then(|e| e.into_memory()) else {
                    return 1;
                };
                caller.data_mut().rand_calls += 1;
                let mut out = vec![0u8; buf_len.max(0) as usize];
                let mut i = 0;
                while i < out.len() {
                    let word = caller.data_mut().next_u64().to_le_bytes();
                    let take = (out.len() - i).min(8);
                    out[i..i + take].copy_from_slice(&word[..take]);
                    i += take;
                }
                if mem.write(&mut caller, buf_ptr as usize, &out).is_err() {
                    return 1;
                }
                0
            },
        )
        .map_err(|e| format!("link random_get error: {e}"))?;

    let instance = linker
        .instantiate(&mut store, &module)
        .map_err(|e| format!("instantiate error: {e}"))?
        .start(&mut store)
        .map_err(|e| format!("start error: {e}"))?;

    let os_init = instance
        .get_typed_func::<(), i64>(&store, "os-init")
        .map_err(|e| format!("missing export os-init: {e}"))?;
    let os_key_char = instance
        .get_typed_func::<i64, i64>(&store, "os-key-char")
        .map_err(|e| format!("missing export os-key-char: {e}"))?;
    let os_step = instance
        .get_typed_func::<i64, i64>(&store, "os-step")
        .map_err(|e| format!("missing export os-step: {e}"))?;
    let os_render = instance
        .get_typed_func::<(), i64>(&store, "os-render")
        .map_err(|e| format!("missing export os-render: {e}"))?;
    let os_fb_ptr = instance
        .get_typed_func::<(), i64>(&store, "os-fb-ptr")
        .map_err(|e| format!("missing export os-fb-ptr: {e}"))?;
    let os_fb_width = instance
        .get_typed_func::<(), i64>(&store, "os-fb-width")
        .map_err(|e| format!("missing export os-fb-width: {e}"))?;
    let os_fb_height = instance
        .get_typed_func::<(), i64>(&store, "os-fb-height")
        .map_err(|e| format!("missing export os-fb-height: {e}"))?;
    let os_task = instance
        .get_typed_func::<(), i64>(&store, "os-task")
        .map_err(|e| format!("missing export os-task: {e}"))?;

    os_init
        .call(&mut store, ())
        .map_err(|e| format!("os-init trap: {e}"))?;

    for cmd in &cfg.type_cmds {
        for b in cmd.as_bytes() {
            os_key_char
                .call(&mut store, *b as i64)
                .map_err(|e| format!("os-key-char trap: {e}"))?;
        }
        os_key_char
            .call(&mut store, 13)
            .map_err(|e| format!("os-key-char(enter) trap: {e}"))?;
    }

    for &(mask, count) in &cfg.key_steps {
        for _ in 0..count {
            os_step
                .call(&mut store, mask)
                .map_err(|e| format!("os-step trap: {e}"))?;
        }
    }

    for _ in 0..cfg.ticks {
        os_step
            .call(&mut store, 0)
            .map_err(|e| format!("os-step trap: {e}"))?;
    }

    os_render
        .call(&mut store, ())
        .map_err(|e| format!("os-render trap: {e}"))?;

    let fb_ptr = os_fb_ptr
        .call(&mut store, ())
        .map_err(|e| format!("os-fb-ptr trap: {e}"))? as usize;
    let width = os_fb_width
        .call(&mut store, ())
        .map_err(|e| format!("os-fb-width trap: {e}"))? as usize;
    let height = os_fb_height
        .call(&mut store, ())
        .map_err(|e| format!("os-fb-height trap: {e}"))? as usize;
    let task_id = os_task
        .call(&mut store, ())
        .map_err(|e| format!("os-task trap: {e}"))?;

    let mem = instance
        .get_memory(&store, "memory")
        .ok_or_else(|| "missing wasm memory export".to_string())?;
    let mut rgba = vec![0u8; width * height * 4];
    mem.read(&store, fb_ptr, &mut rgba)
        .map_err(|e| format!("failed to read framebuffer: {e}"))?;

    let fb_hash = fnv1a_64(&rgba);
    Ok(FrameResult {
        width,
        height,
        task_id,
        fb_hash,
        rgba,
    })
}

pub fn render_ascii(width: usize, height: usize, rgba: &[u8], cols: usize, rows: usize) -> String {
    const PALETTE: &[u8] = b" .:-=+*#%@";
    let mut out = String::with_capacity((cols + 1) * rows);
    for r in 0..rows {
        let y0 = r * height / rows;
        let y1 = ((r + 1) * height / rows).max(y0 + 1).min(height);
        for c in 0..cols {
            let x0 = c * width / cols;
            let x1 = ((c + 1) * width / cols).max(x0 + 1).min(width);
            let mut sum: u64 = 0;
            let mut cnt: u64 = 0;
            for y in y0..y1 {
                for x in x0..x1 {
                    let idx = (y * width + x) * 4;
                    let rr = rgba[idx] as u64;
                    let gg = rgba[idx + 1] as u64;
                    let bb = rgba[idx + 2] as u64;
                    sum += (rr * 299 + gg * 587 + bb * 114) / 1000;
                    cnt += 1;
                }
            }
            let lum = if cnt > 0 { sum / cnt } else { 0 };
            let p_idx = ((lum as usize) * (PALETTE.len() - 1)) / 255;
            out.push(PALETTE[p_idx] as char);
        }
        out.push('\n');
    }
    out
}

fn crc32(data: &[u8]) -> u32 {
    let mut crc: u32 = 0xffff_ffff;
    for &b in data {
        crc ^= b as u32;
        for _ in 0..8 {
            let mask = (crc & 1).wrapping_neg();
            crc = (crc >> 1) ^ (0xedb8_8320 & mask);
        }
    }
    !crc
}

fn adler32(data: &[u8]) -> u32 {
    let mut a: u32 = 1;
    let mut b: u32 = 0;
    for &byte in data {
        a = (a + byte as u32) % 65521;
        b = (b + a) % 65521;
    }
    (b << 16) | a
}

fn push_png_chunk(out: &mut Vec<u8>, chunk_type: &[u8; 4], payload: &[u8]) {
    out.extend_from_slice(&(payload.len() as u32).to_be_bytes());
    let start = out.len();
    out.extend_from_slice(chunk_type);
    out.extend_from_slice(payload);
    let crc = crc32(&out[start..]);
    out.extend_from_slice(&crc.to_be_bytes());
}

/// Minimal zero-dependency PNG writer (RGB24, uncompressed zlib stored blocks, nearest-neighbor upscale).
pub fn write_png(
    path: &Path,
    width: usize,
    height: usize,
    rgba: &[u8],
    scale: usize,
) -> Result<(), String> {
    let sc = scale.max(1);
    let w = width * sc;
    let h = height * sc;

    let mut scanlines = Vec::with_capacity(h * (1 + w * 3));
    for y in 0..h {
        scanlines.push(0); // filter type 0 (None)
        let sy = y / sc;
        for x in 0..w {
            let sx = x / sc;
            let idx = (sy * width + sx) * 4;
            scanlines.push(rgba[idx]);
            scanlines.push(rgba[idx + 1]);
            scanlines.push(rgba[idx + 2]);
        }
    }

    // Wrap scanlines in valid zlib stored blocks (max 65535 bytes per block)
    let mut zlib = Vec::with_capacity(scanlines.len() + (scanlines.len() / 65535 + 1) * 5 + 6);
    zlib.push(0x78);
    zlib.push(0x01);
    let mut pos = 0;
    while pos < scanlines.len() {
        let take = (scanlines.len() - pos).min(65535);
        let is_last = pos + take >= scanlines.len();
        zlib.push(if is_last { 0x01 } else { 0x00 });
        let len = take as u16;
        zlib.extend_from_slice(&len.to_le_bytes());
        zlib.extend_from_slice(&(!len).to_le_bytes());
        zlib.extend_from_slice(&scanlines[pos..pos + take]);
        pos += take;
    }
    zlib.extend_from_slice(&adler32(&scanlines).to_be_bytes());

    let mut png = Vec::with_capacity(zlib.len() + 64);
    png.extend_from_slice(&[137, 80, 78, 71, 13, 10, 26, 10]);

    let mut ihdr = Vec::with_capacity(13);
    ihdr.extend_from_slice(&(w as u32).to_be_bytes());
    ihdr.extend_from_slice(&(h as u32).to_be_bytes());
    ihdr.push(8); // bit depth
    ihdr.push(2); // color type: RGB
    ihdr.push(0); // compression
    ihdr.push(0); // filter
    ihdr.push(0); // interlace
    push_png_chunk(&mut png, b"IHDR", &ihdr);
    push_png_chunk(&mut png, b"IDAT", &zlib);
    push_png_chunk(&mut png, b"IEND", &[]);

    fs::write(path, &png).map_err(|e| format!("failed to write png '{}': {}", path.display(), e))
}
