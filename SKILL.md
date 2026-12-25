# Tane Language Specification (v0.5)

**Tane** (種 = Seed) is a minimal, statically-typed S-expression language designed for human-AI collaboration and deterministic WASI WebAssembly simulation.

## 1. Syntax
- Pure S-expressions: `(op arg1 arg2 ...)`
- Line comments start with `;`
- Literals:
  - Integers: `42`, `-7` (`i64` by default)
  - Booleans: `true`, `false` (`bool`)
  - Strings: `"hello\n"` (`str`, used with `println` / `print`)
  - Unit: `()` (`unit`)

## 2. Types
- Primitives: `i64`, `bool`, `str`, `unit`, `array` (`i64` array), `bytes` (byte buffer)
- Array / Bytes / String operations (all bounds-checked):
  - `(array-new len init)` / `(array-len a)` / `(array-get a i)` / `(array-set! a i v)`
  - `(bytes-new len)` / `(bytes-len b)` / `(bytes-get b i)` / `(bytes-set! b i v)` / `(bytes-ptr b)`
  - `(str-len s)` / `(str-byte s i)`
- Records (product types):
  ```lisp
  (record Point (x i64) (y i64))
  ```
  - Construct: `(Point 10 20)`
  - Field access: `(.x p)` or `(.y p)`
- Enums (sum types / ADTs):
  ```lisp
  (enum Action
    (Stay)
    (Move i64 i64)
    (Hit i64))
  ```
  - Construct: `(Stay)`, `(Move 1 -2)`, `(Hit 50)`
  - Exhaustive pattern matching (all variants must be handled):
    ```lisp
    (match act
      ((Stay) 0)
      ((Move dx dy) (+ dx dy))
      ((Hit dmg) (- 0 dmg)))
    ```

## 3. Top-Level Declarations
- `(import "relative/path.tane")` — include declarations from another file
- `(import "relative/path.tane" as alias)` — namespaced import; reference symbols as `alias/name`
- `(global name Type init-literal)` — mutable Wasm global (use `0` for `array`/`bytes`/`record`)
- `(record Name (field Type) ...)`
- `(enum Name (Variant Type ...) ...)`
- `(fn name ((param Type) ...) ReturnType body...)`
- `(export-fn name ((param Type) ...) ReturnType body...)` — exported from `.wasm` for JS/host callers
- Entry point: `(fn main () i64 ...)` (returns exit code; `0` = success)

## 4. Expressions & Control Flow
- Local immutable bindings:
  `(let ((x 10) (y 20)) (+ x y))`
- Local mutable variables & loops:
  `(var count 0)`
  `(set! count (+ count 1))`
  `(while (< count 10) (set! count (+ count 1)))`
- Sequence block:
  `(do expr1 expr2 ... result)`
- Branching:
  `(if cond then-expr else-expr)` (both branches must have the same type)
  `(cond (test1 expr1) (test2 expr2) ... (else default-expr))` (multi-way branch; `match` is reserved for exhaustive `enum` matching)
- Operators:
  - Arithmetic (`i64 -> i64 -> i64`): `+`, `-`, `*`, `/`, `%`
  - Comparison (`i64 -> i64 -> bool`): `=`, `!=`, `<`, `<=`, `>`, `>=` (also `=`/`!=` on `bool`)
  - Logic (`bool -> bool -> bool`): `and`, `or`; unary: `(not b)`

## 5. Built-in WASI Capabilities (Deterministic in `tane sim`)
- `(rand-u64) -> i64`: Non-negative pseudo-random integer via WASI `random_get` (fixed-seed deterministic in `tane sim`)
- `(now-ms) -> i64`: Monotonic timestamp in milliseconds via WASI `clock_time_get` (virtual clock in `tane sim`)
- `(print s) -> unit` / `(println s) -> unit`: Write string to stdout via WASI `fd_write`
- `(print-i64 n) -> unit` / `(println-i64 n) -> unit`: Write integer to stdout via WASI `fd_write`
- `(assert cond "message") -> unit`: Traps with `ASSERTION FAILED: message` if `cond` is `false`

## 6. CLI Commands
- `tane check <file.tane> [--json]` — Type-check and verify match exhaustiveness
- `tane build <file.tane> [-o out.wasm]` — Emit standard WASI Preview 1 `.wasm`
- `tane run <file.tane>` — Run with real WASI clock and OS entropy
- `tane sim <file.tane> --seed <N>` — Run with deterministic virtual clock and seeded PRNG
- `tane test <file.tane> --seeds 1..100 [--json]` — Run across a seed range and catch any assertion failure
- `tane snapshot <file.tane> --seed <N> [--update]` — Record or verify a golden deterministic trace
