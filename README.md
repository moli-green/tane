# Tane (種)

**Tane** is a minimal, statically-typed S-expression language compiling to standard **WASI Preview 1 WebAssembly**, designed for human–AI collaboration, deterministic simulation, and fast AI-in-the-loop verification.

## Design Philosophy
- **1-page specification**: The entire language fits in [`SKILL.md`](SKILL.md) (~80 lines) so AI agents can read and write accurate code on the first try.
- **Simple static safety**: Records, algebraic data types (`enum`) with exhaustive `match`, `cond`, bounds-checked `array` and `bytes`, modules (`import`), and runtime `(assert cond "msg")`.
- **Deterministic WASI simulation**: The exact same `.wasm` binary runs with real OS entropy/clock (`tane run`), in the browser, or under a seeded deterministic WASI host (`tane sim`, `tane test --seeds 1..100`, `tane snapshot`).
- **Headless visual inspection (`tane frame`)**: Render `320×200` TaneOS framebuffers directly to PNG or ASCII with scripted keyboard inputs and a deterministic framebuffer hash — no browser or HTTP server required.

## Repository Layout
- `SKILL.md` — 1-page AI-facing language specification (v0.5)
- `src/` — Rust compiler (`wasm-encoder`), deterministic WASI runtime (`wasmi`), headless PNG/ASCII framebuffer renderer (`frame.rs`), and S-expression editor (`src/bin/tane-ed.rs`)
- `std/` — Minimal standard library (`std/str.tane`)
- `examples/` — Standalone deterministic simulation (`rover_sim.tane`)
- `shooter/` — Standalone 3.7 KB browser WebAssembly space shooter
- `os/` — **TaneOS v0.5**: 320×200 RGBA framebuffer mini-OS with bitmap font, retro Web Audio synth, interactive shell, and 6 built-in apps (`os/web/index.html`):
  - `run shooter` — Arcade space shooter
  - `run mesh` — LoRa-style mesh flooding simulator
  - `run rogue` — Seeded procedural roguelike with raycast FOV
  - `run eco` — Grass–Rabbit–Wolf reaction-diffusion ecosystem
  - `run plat` — Horizontal-scrolling platformer with coyote time
  - `run danmaku` — Horizontal bullet-hell shooter (mouse + keyboard, auto-shot, focus laser, bomb, 3-phase boss)
- `os/tests/` — Headless AI playtesters & balance tests (`rogue_balance.tane`, `eco_stability.tane`, `danmaku_playtest.tane`)
- `games/` — **BLACKBOX** (`blackbox.tane`): Scientific discovery / active learning game for AI agents (Levels 1–5: hidden formulas, state machines, 1D/2-step cellular automata, and noisy oracles)

## Quick Start

```sh
# Build the Tane compiler & runtime
cargo build --release

# Run deterministic multi-seed tests
./target/release/tane test examples/rover_sim.tane --seeds 1..100
./target/release/tane sim os/main.tane --seed 42
./target/release/tane sim os/tests/danmaku_playtest.tane --seed 42

# Headless framebuffer capture (no browser required)
./target/release/tane frame os/main.tane --seed 42 --type "run plat" --ticks 5 --png /tmp/plat.png --ascii

# Build & play TaneOS in the browser
./target/release/tane build os/main.tane -o os/web/taneos.wasm
python3 -m http.server 8080 --directory os/web
# Open http://localhost:8080 and type `help` or `run danmaku`
```

## License
MIT — see [LICENSE](LICENSE).
