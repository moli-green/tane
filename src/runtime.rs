use std::io::{self, Write};
use std::time::{SystemTime, UNIX_EPOCH};

use wasmi::{Caller, Engine, Linker, Module, Store};

#[derive(Debug, Clone, Copy)]
pub enum HostMode {
    Real,
    Deterministic { seed: u64 },
}

pub struct RunReport {
    pub exit_code: i64,
    pub stdout: String,
    pub output_hash: u64,
    pub rand_calls: u64,
    pub clock_calls: u64,
}

#[derive(Debug)]
pub struct RunFailure {
    pub message: String,
    pub stdout: String,
}

pub(crate) struct HostState {
    mode: HostMode,
    echo_stdout: bool,
    prng: u64,
    virtual_clock_ns: u64,
    stdout_buf: Vec<u8>,
    pub(crate) rand_calls: u64,
    clock_calls: u64,
}

impl HostState {
    pub(crate) fn new(mode: HostMode, echo_stdout: bool) -> Self {
        let prng = match mode {
            HostMode::Deterministic { seed } => seed.wrapping_add(0x9E37_79B9_7F4A_7C15),
            HostMode::Real => {
                let nanos = SystemTime::now()
                    .duration_since(UNIX_EPOCH)
                    .map(|d| d.as_nanos() as u64)
                    .unwrap_or(0x1234_5678);
                nanos ^ 0xA076_1D64_78BD_642F
            }
        };
        Self {
            mode,
            echo_stdout,
            prng,
            virtual_clock_ns: 1_000_000_000, // 1000 ms epoch in deterministic sim
            stdout_buf: Vec::new(),
            rand_calls: 0,
            clock_calls: 0,
        }
    }

    pub(crate) fn next_u64(&mut self) -> u64 {
        self.prng = self.prng.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.prng;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }

    pub(crate) fn now_ns(&mut self) -> u64 {
        self.clock_calls += 1;
        match self.mode {
            HostMode::Deterministic { .. } => {
                let t = self.virtual_clock_ns;
                self.virtual_clock_ns = self.virtual_clock_ns.wrapping_add(1_000_000);
                t
            }
            HostMode::Real => SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .map(|d| d.as_nanos() as u64)
                .unwrap_or(0),
        }
    }
}

pub(crate) fn fnv1a_64(bytes: &[u8]) -> u64 {
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for &b in bytes {
        hash ^= b as u64;
        hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
    }
    hash
}

pub fn run_wasm(
    wasm_bytes: &[u8],
    mode: HostMode,
    echo_stdout: bool,
) -> Result<RunReport, RunFailure> {
    let engine = Engine::default();
    let module = Module::new(&engine, wasm_bytes).map_err(|e| RunFailure {
        message: format!("wasm load error: {e}"),
        stdout: String::new(),
    })?;
    let mut store = Store::new(&engine, HostState::new(mode, echo_stdout));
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
                let echo = caller.data().echo_stdout;
                let mut total: u32 = 0;
                for idx in 0..iovs_len {
                    let base = (iovs as usize) + (idx as usize) * 8;
                    let mut hdr = [0u8; 8];
                    if mem.read(&caller, base, &mut hdr).is_err() {
                        return 1;
                    }
                    let ptr = u32::from_le_bytes([hdr[0], hdr[1], hdr[2], hdr[3]]) as usize;
                    let len = u32::from_le_bytes([hdr[4], hdr[5], hdr[6], hdr[7]]) as usize;
                    let mut buf = vec![0u8; len];
                    if mem.read(&caller, ptr, &mut buf).is_err() {
                        return 1;
                    }
                    caller.data_mut().stdout_buf.extend_from_slice(&buf);
                    if echo {
                        let _ = io::stdout().write_all(&buf);
                    }
                    total = total.wrapping_add(len as u32);
                }
                if echo {
                    let _ = io::stdout().flush();
                }
                let _ = mem.write(&mut caller, nwritten_ptr as usize, &total.to_le_bytes());
                0
            },
        )
        .map_err(|e| RunFailure {
            message: format!("link fd_write error: {e}"),
            stdout: String::new(),
        })?;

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
        .map_err(|e| RunFailure {
            message: format!("link clock_time_get error: {e}"),
            stdout: String::new(),
        })?;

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
        .map_err(|e| RunFailure {
            message: format!("link random_get error: {e}"),
            stdout: String::new(),
        })?;

    let instance = linker
        .instantiate(&mut store, &module)
        .map_err(|e| RunFailure {
            message: format!("instantiate error: {e}"),
            stdout: String::new(),
        })?
        .start(&mut store)
        .map_err(|e| RunFailure {
            message: format!("start error: {e}"),
            stdout: String::new(),
        })?;

    let main_fn = instance
        .get_typed_func::<(), i64>(&store, "tane_main")
        .map_err(|e| RunFailure {
            message: format!("missing export tane_main: {e}"),
            stdout: String::new(),
        })?;

    match main_fn.call(&mut store, ()) {
        Ok(exit_code) => {
            let state = store.data();
            let output_hash = fnv1a_64(&state.stdout_buf);
            let stdout = String::from_utf8_lossy(&state.stdout_buf).into_owned();
            Ok(RunReport {
                exit_code,
                stdout,
                output_hash,
                rand_calls: state.rand_calls,
                clock_calls: state.clock_calls,
            })
        }
        Err(e) => {
            let stdout = String::from_utf8_lossy(&store.data().stdout_buf).into_owned();
            let assertion_line = stdout
                .lines()
                .rev()
                .find(|l| l.starts_with("ASSERTION FAILED: "))
                .map(|l| l.to_string());
            let message = assertion_line.unwrap_or_else(|| format!("runtime trap: {e}"));
            Err(RunFailure { message, stdout })
        }
    }
}
