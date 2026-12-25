use std::collections::HashMap;

use wasm_encoder::{
    BlockType, CodeSection, ConstExpr, DataSection, EntityType, ExportKind, ExportSection,
    Function, FunctionSection, GlobalSection, GlobalType, ImportSection, Instruction, MemArg,
    MemorySection, MemoryType, Module, TypeSection, ValType,
};

use crate::typecheck::{BuiltinOp, CallTarget, TypedExpr, TypedExprKind, TypedFn, TypedProgram};

const FN_FD_WRITE: u32 = 0;
const FN_CLOCK_TIME_GET: u32 = 1;
const FN_RANDOM_GET: u32 = 2;
const FN_ALLOC: u32 = 3;
const FN_WRITE_BYTES: u32 = 4;
const FN_PRINT_STR: u32 = 5;
const FN_PRINT_I64: u32 = 6;
const FN_RAND_U64: u32 = 7;
const FN_NOW_MS: u32 = 8;
const FN_ARRAY_NEW: u32 = 9;
const FN_ARRAY_GET: u32 = 10;
const FN_ARRAY_SET: u32 = 11;
const FN_BYTES_NEW: u32 = 12;
const FN_BYTES_GET: u32 = 13;
const FN_BYTES_SET: u32 = 14;
const FN_STR_BYTE: u32 = 15;
const USER_FN_BASE: u32 = 16;

const GLOBAL_HEAP_PTR: u32 = 0;
const GLOBAL_USER_BASE: u32 = 1;
const SCRATCH_NEWLINE: u32 = 16;
const SCRATCH_RAND: u32 = 32;
const SCRATCH_CLOCK: u32 = 40;
const SCRATCH_FMT_END: u32 = 120;
const DATA_START: u32 = 1024;

struct StringPool {
    map: HashMap<String, (u32, u32)>,
    bytes: Vec<u8>,
}

impl StringPool {
    fn new() -> Self {
        Self {
            map: HashMap::new(),
            bytes: Vec::new(),
        }
    }

    fn intern(&mut self, s: &str) -> (u32, u32) {
        if let Some(&entry) = self.map.get(s) {
            return entry;
        }
        let ptr = DATA_START + self.bytes.len() as u32;
        let raw = s.as_bytes();
        let len = raw.len() as u32;
        self.bytes.extend_from_slice(raw);
        self.map.insert(s.to_string(), (ptr, len));
        (ptr, len)
    }

    fn end_aligned(&self) -> u32 {
        let end = DATA_START + self.bytes.len() as u32;
        (end + 7) & !7
    }
}

fn mem_arg(offset: u64) -> MemArg {
    MemArg {
        offset,
        align: 0,
        memory_index: 0,
    }
}

pub fn emit_wasm(program: &TypedProgram) -> Vec<u8> {
    let mut strings = StringPool::new();
    let assert_prefix = strings.intern("ASSERTION FAILED: ");
    let oob_msg = strings.intern("ASSERTION FAILED: array index out of bounds");
    for f in &program.functions {
        collect_strings_seq(&f.body, &mut strings);
    }

    let mut module = Module::new();

    // 1. Types
    let mut types = TypeSection::new();
    // 0: fd_write (i32, i32, i32, i32) -> i32
    types.ty().function(
        [ValType::I32, ValType::I32, ValType::I32, ValType::I32],
        [ValType::I32],
    );
    // 1: clock_time_get (i32, i64, i32) -> i32
    types
        .ty()
        .function([ValType::I32, ValType::I64, ValType::I32], [ValType::I32]);
    // 2: random_get (i32, i32) -> i32
    types
        .ty()
        .function([ValType::I32, ValType::I32], [ValType::I32]);
    // 3: __alloc (i32) -> i32
    types.ty().function([ValType::I32], [ValType::I32]);
    // 4: __write_bytes (i32, i32) -> ()
    types.ty().function([ValType::I32, ValType::I32], []);
    // 5: __print_str / __print_i64 (i64, i32) -> ()
    types.ty().function([ValType::I64, ValType::I32], []);
    // 6: () -> i64  (__rand_u64, __now_ms)
    types.ty().function([], [ValType::I64]);
    // 7: () -> ()   (_start)
    types.ty().function([], []);
    // 8: (i64, i64) -> i64 (__array_new, __array_get)
    types
        .ty()
        .function([ValType::I64, ValType::I64], [ValType::I64]);
    // 9: (i64, i64, i64) -> i64 (__array_set, __bytes_set)
    types
        .ty()
        .function([ValType::I64, ValType::I64, ValType::I64], [ValType::I64]);
    // 10: (i64) -> i64 (__bytes_new)
    types.ty().function([ValType::I64], [ValType::I64]);

    let user_type_base: u32 = 11;
    for f in &program.functions {
        let params = vec![ValType::I64; f.params.len()];
        types.ty().function(params, [ValType::I64]);
    }
    module.section(&types);

    // 2. Imports (WASI Preview 1)
    let mut imports = ImportSection::new();
    imports.import("wasi_snapshot_preview1", "fd_write", EntityType::Function(0));
    imports.import(
        "wasi_snapshot_preview1",
        "clock_time_get",
        EntityType::Function(1),
    );
    imports.import(
        "wasi_snapshot_preview1",
        "random_get",
        EntityType::Function(2),
    );
    module.section(&imports);

    // 3. Function declarations
    let mut funcs = FunctionSection::new();
    funcs.function(3); // __alloc
    funcs.function(4); // __write_bytes
    funcs.function(5); // __print_str
    funcs.function(5); // __print_i64
    funcs.function(6); // __rand_u64
    funcs.function(6); // __now_ms
    funcs.function(8); // __array_new
    funcs.function(8); // __array_get
    funcs.function(9); // __array_set
    funcs.function(10); // __bytes_new
    funcs.function(8); // __bytes_get
    funcs.function(9); // __bytes_set
    funcs.function(8); // __str_byte
    for i in 0..program.functions.len() {
        funcs.function(user_type_base + i as u32);
    }
    let start_fn_idx = USER_FN_BASE + program.functions.len() as u32;
    funcs.function(7); // _start
    module.section(&funcs);

    // 4. Memory (16 pages = 1 MiB initial, growable)
    let mut mems = MemorySection::new();
    mems.memory(MemoryType {
        minimum: 16,
        maximum: Some(1024),
        memory64: false,
        shared: false,
        page_size_log2: None,
    });
    module.section(&mems);

    // 5. Globals (HEAP_PTR + user globals)
    let mut globals = GlobalSection::new();
    globals.global(
        GlobalType {
            val_type: ValType::I32,
            mutable: true,
            shared: false,
        },
        &ConstExpr::i32_const(strings.end_aligned() as i32),
    );
    for g in &program.globals {
        globals.global(
            GlobalType {
                val_type: ValType::I64,
                mutable: true,
                shared: false,
            },
            &ConstExpr::i64_const(g.init),
        );
    }
    module.section(&globals);

    // 6. Exports
    let mut exports = ExportSection::new();
    exports.export("memory", ExportKind::Memory, 0);
    exports.export("_start", ExportKind::Func, start_fn_idx);
    exports.export(
        "tane_main",
        ExportKind::Func,
        USER_FN_BASE + program.main_idx as u32,
    );
    for (i, f) in program.functions.iter().enumerate() {
        if f.exported {
            exports.export(&f.name, ExportKind::Func, USER_FN_BASE + i as u32);
        }
    }
    module.section(&exports);

    // 7. Code section
    let mut code = CodeSection::new();
    code.function(&emit_alloc_fn());
    code.function(&emit_write_bytes_fn());
    code.function(&emit_print_str_fn());
    code.function(&emit_print_i64_fn());
    code.function(&emit_rand_u64_fn());
    code.function(&emit_now_ms_fn());
    code.function(&emit_array_new_fn(oob_msg));
    code.function(&emit_array_get_fn(oob_msg));
    code.function(&emit_array_set_fn(oob_msg));
    code.function(&emit_bytes_new_fn(oob_msg));
    code.function(&emit_bytes_get_fn(oob_msg));
    code.function(&emit_bytes_set_fn(oob_msg));
    code.function(&emit_str_byte_fn(oob_msg));

    for f in &program.functions {
        code.function(&emit_user_fn(f, &strings, assert_prefix));
    }

    // _start: calls main() and drops result
    let mut start_fn = Function::new([]);
    start_fn.instruction(&Instruction::Call(USER_FN_BASE + program.main_idx as u32));
    start_fn.instruction(&Instruction::Drop);
    start_fn.instruction(&Instruction::End);
    code.function(&start_fn);

    module.section(&code);

    // 8. Data section
    let mut data = DataSection::new();
    data.active(0, &ConstExpr::i32_const(SCRATCH_NEWLINE as i32), [b'\n']);
    if !strings.bytes.is_empty() {
        data.active(
            0,
            &ConstExpr::i32_const(DATA_START as i32),
            strings.bytes.iter().copied(),
        );
    }
    module.section(&data);

    module.finish()
}

fn collect_strings_seq(exprs: &[TypedExpr], pool: &mut StringPool) {
    for e in exprs {
        collect_strings_expr(e, pool);
    }
}

fn collect_strings_expr(expr: &TypedExpr, pool: &mut StringPool) {
    match &expr.kind {
        TypedExprKind::Str(s) => {
            pool.intern(s);
        }
        TypedExprKind::Let { bindings, body } => {
            for (_, v) in bindings {
                collect_strings_expr(v, pool);
            }
            collect_strings_seq(body, pool);
        }
        TypedExprKind::VarDecl { init, .. } => collect_strings_expr(init, pool),
        TypedExprKind::Set { value, .. } => collect_strings_expr(value, pool),
        TypedExprKind::GlobalSet { value, .. } => collect_strings_expr(value, pool),
        TypedExprKind::Do(es) => collect_strings_seq(es, pool),
        TypedExprKind::If {
            cond,
            then_br,
            else_br,
        } => {
            collect_strings_expr(cond, pool);
            collect_strings_expr(then_br, pool);
            collect_strings_expr(else_br, pool);
        }
        TypedExprKind::While { cond, body } => {
            collect_strings_expr(cond, pool);
            collect_strings_seq(body, pool);
        }
        TypedExprKind::Match { scrutinee, arms } => {
            collect_strings_expr(scrutinee, pool);
            for a in arms {
                collect_strings_seq(&a.body, pool);
            }
        }
        TypedExprKind::FieldAccess { target, .. } => collect_strings_expr(target, pool),
        TypedExprKind::Call { args, .. } => collect_strings_seq(args, pool),
        TypedExprKind::Int(_)
        | TypedExprKind::Bool(_)
        | TypedExprKind::Unit
        | TypedExprKind::Var(_)
        | TypedExprKind::GlobalGet(_) => {}
    }
}

fn emit_alloc_fn() -> Function {
    // param 0: size (i32)
    // local 1: ptr (i32), local 2: next (i32)
    let mut f = Function::new([(2, ValType::I32)]);
    f.instruction(&Instruction::GlobalGet(GLOBAL_HEAP_PTR));
    f.instruction(&Instruction::LocalTee(1));
    f.instruction(&Instruction::LocalGet(0));
    f.instruction(&Instruction::I32Add);
    // Align next to 8 bytes
    f.instruction(&Instruction::I32Const(7));
    f.instruction(&Instruction::I32Add);
    f.instruction(&Instruction::I32Const(-8));
    f.instruction(&Instruction::I32And);
    f.instruction(&Instruction::LocalSet(2));
    // Grow memory in a loop until next <= memory.size * 65536; trap cleanly if OOM (-1)
    f.instruction(&Instruction::Block(BlockType::Empty));
    f.instruction(&Instruction::Loop(BlockType::Empty));
    f.instruction(&Instruction::LocalGet(2));
    f.instruction(&Instruction::MemorySize(0));
    f.instruction(&Instruction::I32Const(16));
    f.instruction(&Instruction::I32Shl);
    f.instruction(&Instruction::I32LeU);
    f.instruction(&Instruction::BrIf(1));
    f.instruction(&Instruction::I32Const(16));
    f.instruction(&Instruction::MemoryGrow(0));
    f.instruction(&Instruction::I32Const(-1));
    f.instruction(&Instruction::I32Eq);
    f.instruction(&Instruction::If(BlockType::Empty));
    f.instruction(&Instruction::Unreachable);
    f.instruction(&Instruction::End);
    f.instruction(&Instruction::Br(0));
    f.instruction(&Instruction::End);
    f.instruction(&Instruction::End);
    f.instruction(&Instruction::LocalGet(2));
    f.instruction(&Instruction::GlobalSet(GLOBAL_HEAP_PTR));
    f.instruction(&Instruction::LocalGet(1));
    f.instruction(&Instruction::End);
    f
}

fn emit_write_bytes_fn() -> Function {
    // param 0: ptr (i32), param 1: len (i32)
    let mut f = Function::new([]);
    f.instruction(&Instruction::I32Const(0));
    f.instruction(&Instruction::LocalGet(0));
    f.instruction(&Instruction::I32Store(mem_arg(0)));
    f.instruction(&Instruction::I32Const(4));
    f.instruction(&Instruction::LocalGet(1));
    f.instruction(&Instruction::I32Store(mem_arg(0)));
    f.instruction(&Instruction::I32Const(1)); // stdout fd
    f.instruction(&Instruction::I32Const(0)); // iovs ptr
    f.instruction(&Instruction::I32Const(1)); // iovs len
    f.instruction(&Instruction::I32Const(8)); // nwritten ptr
    f.instruction(&Instruction::Call(FN_FD_WRITE));
    f.instruction(&Instruction::Drop);
    f.instruction(&Instruction::End);
    f
}

fn emit_print_str_fn() -> Function {
    // param 0: packed (i64), param 1: newline (i32)
    let mut f = Function::new([]);
    // ptr = (packed >> 32) as i32
    f.instruction(&Instruction::LocalGet(0));
    f.instruction(&Instruction::I64Const(32));
    f.instruction(&Instruction::I64ShrU);
    f.instruction(&Instruction::I32WrapI64);
    // len = packed as i32
    f.instruction(&Instruction::LocalGet(0));
    f.instruction(&Instruction::I32WrapI64);
    f.instruction(&Instruction::Call(FN_WRITE_BYTES));
    f.instruction(&Instruction::LocalGet(1));
    f.instruction(&Instruction::If(BlockType::Empty));
    f.instruction(&Instruction::I32Const(SCRATCH_NEWLINE as i32));
    f.instruction(&Instruction::I32Const(1));
    f.instruction(&Instruction::Call(FN_WRITE_BYTES));
    f.instruction(&Instruction::End);
    f.instruction(&Instruction::End);
    f
}

fn emit_print_i64_fn() -> Function {
    // param 0: val (i64), param 1: newline (i32)
    // local 2: pos (i32), local 3: neg (i32), local 4: uval (i64)
    let mut f = Function::new([(2, ValType::I32), (1, ValType::I64)]);
    // pos = SCRATCH_FMT_END
    f.instruction(&Instruction::I32Const(SCRATCH_FMT_END as i32));
    f.instruction(&Instruction::LocalSet(2));

    // Optional newline at end
    f.instruction(&Instruction::LocalGet(1));
    f.instruction(&Instruction::If(BlockType::Empty));
    f.instruction(&Instruction::LocalGet(2));
    f.instruction(&Instruction::I32Const(1));
    f.instruction(&Instruction::I32Sub);
    f.instruction(&Instruction::LocalTee(2));
    f.instruction(&Instruction::I32Const(b'\n' as i32));
    f.instruction(&Instruction::I32Store8(mem_arg(0)));
    f.instruction(&Instruction::End);

    // Check negative
    f.instruction(&Instruction::LocalGet(0));
    f.instruction(&Instruction::I64Const(0));
    f.instruction(&Instruction::I64LtS);
    f.instruction(&Instruction::If(BlockType::Empty));
    f.instruction(&Instruction::I32Const(1));
    f.instruction(&Instruction::LocalSet(3));
    f.instruction(&Instruction::I64Const(0));
    f.instruction(&Instruction::LocalGet(0));
    f.instruction(&Instruction::I64Sub);
    f.instruction(&Instruction::LocalSet(4));
    f.instruction(&Instruction::Else);
    f.instruction(&Instruction::I32Const(0));
    f.instruction(&Instruction::LocalSet(3));
    f.instruction(&Instruction::LocalGet(0));
    f.instruction(&Instruction::LocalSet(4));
    f.instruction(&Instruction::End);

    // Zero case vs digit loop
    f.instruction(&Instruction::LocalGet(4));
    f.instruction(&Instruction::I64Eqz);
    f.instruction(&Instruction::If(BlockType::Empty));
    f.instruction(&Instruction::LocalGet(2));
    f.instruction(&Instruction::I32Const(1));
    f.instruction(&Instruction::I32Sub);
    f.instruction(&Instruction::LocalTee(2));
    f.instruction(&Instruction::I32Const(b'0' as i32));
    f.instruction(&Instruction::I32Store8(mem_arg(0)));
    f.instruction(&Instruction::Else);
    f.instruction(&Instruction::Block(BlockType::Empty));
    f.instruction(&Instruction::Loop(BlockType::Empty));
    f.instruction(&Instruction::LocalGet(4));
    f.instruction(&Instruction::I64Eqz);
    f.instruction(&Instruction::BrIf(1));
    f.instruction(&Instruction::LocalGet(2));
    f.instruction(&Instruction::I32Const(1));
    f.instruction(&Instruction::I32Sub);
    f.instruction(&Instruction::LocalTee(2));
    f.instruction(&Instruction::LocalGet(4));
    f.instruction(&Instruction::I64Const(10));
    f.instruction(&Instruction::I64RemU);
    f.instruction(&Instruction::I32WrapI64);
    f.instruction(&Instruction::I32Const(b'0' as i32));
    f.instruction(&Instruction::I32Add);
    f.instruction(&Instruction::I32Store8(mem_arg(0)));
    f.instruction(&Instruction::LocalGet(4));
    f.instruction(&Instruction::I64Const(10));
    f.instruction(&Instruction::I64DivU);
    f.instruction(&Instruction::LocalSet(4));
    f.instruction(&Instruction::Br(0));
    f.instruction(&Instruction::End);
    f.instruction(&Instruction::End);
    f.instruction(&Instruction::End);

    // Minus sign if negative
    f.instruction(&Instruction::LocalGet(3));
    f.instruction(&Instruction::If(BlockType::Empty));
    f.instruction(&Instruction::LocalGet(2));
    f.instruction(&Instruction::I32Const(1));
    f.instruction(&Instruction::I32Sub);
    f.instruction(&Instruction::LocalTee(2));
    f.instruction(&Instruction::I32Const(b'-' as i32));
    f.instruction(&Instruction::I32Store8(mem_arg(0)));
    f.instruction(&Instruction::End);

    // __write_bytes(pos, SCRATCH_FMT_END - pos)
    f.instruction(&Instruction::LocalGet(2));
    f.instruction(&Instruction::I32Const(SCRATCH_FMT_END as i32));
    f.instruction(&Instruction::LocalGet(2));
    f.instruction(&Instruction::I32Sub);
    f.instruction(&Instruction::Call(FN_WRITE_BYTES));
    f.instruction(&Instruction::End);
    f
}

fn emit_rand_u64_fn() -> Function {
    let mut f = Function::new([]);
    f.instruction(&Instruction::I32Const(SCRATCH_RAND as i32));
    f.instruction(&Instruction::I32Const(8));
    f.instruction(&Instruction::Call(FN_RANDOM_GET));
    f.instruction(&Instruction::Drop);
    f.instruction(&Instruction::I32Const(SCRATCH_RAND as i32));
    f.instruction(&Instruction::I64Load(mem_arg(0)));
    f.instruction(&Instruction::I64Const(i64::MAX));
    f.instruction(&Instruction::I64And);
    f.instruction(&Instruction::End);
    f
}

fn emit_now_ms_fn() -> Function {
    let mut f = Function::new([]);
    f.instruction(&Instruction::I32Const(1)); // monotonic clock
    f.instruction(&Instruction::I64Const(0));
    f.instruction(&Instruction::I32Const(SCRATCH_CLOCK as i32));
    f.instruction(&Instruction::Call(FN_CLOCK_TIME_GET));
    f.instruction(&Instruction::Drop);
    f.instruction(&Instruction::I32Const(SCRATCH_CLOCK as i32));
    f.instruction(&Instruction::I64Load(mem_arg(0)));
    f.instruction(&Instruction::I64Const(1_000_000));
    f.instruction(&Instruction::I64DivU);
    f.instruction(&Instruction::End);
    f
}

fn emit_oob_trap(f: &mut Function, oob_msg: (u32, u32)) {
    let packed = ((oob_msg.0 as u64) << 32) | (oob_msg.1 as u64);
    f.instruction(&Instruction::I64Const(packed as i64));
    f.instruction(&Instruction::I32Const(1));
    f.instruction(&Instruction::Call(FN_PRINT_STR));
    f.instruction(&Instruction::Unreachable);
}

fn emit_array_new_fn(oob_msg: (u32, u32)) -> Function {
    // param 0: len (i64), param 1: init (i64)
    // local 2: ptr (i32), local 3: i (i64)
    let mut f = Function::new([(1, ValType::I32), (1, ValType::I64)]);
    // Check len >= 0
    f.instruction(&Instruction::LocalGet(0));
    f.instruction(&Instruction::I64Const(0));
    f.instruction(&Instruction::I64LtS);
    f.instruction(&Instruction::If(BlockType::Empty));
    emit_oob_trap(&mut f, oob_msg);
    f.instruction(&Instruction::End);
    // bytes = (len + 1) * 8
    f.instruction(&Instruction::LocalGet(0));
    f.instruction(&Instruction::I64Const(1));
    f.instruction(&Instruction::I64Add);
    f.instruction(&Instruction::I64Const(8));
    f.instruction(&Instruction::I64Mul);
    f.instruction(&Instruction::I32WrapI64);
    f.instruction(&Instruction::Call(FN_ALLOC));
    f.instruction(&Instruction::LocalTee(2));
    // Store len at offset 0
    f.instruction(&Instruction::LocalGet(0));
    f.instruction(&Instruction::I64Store(mem_arg(0)));
    // Fill loop: i = 0; while i < len { mem[ptr + (i+1)*8] = init; i++ }
    f.instruction(&Instruction::I64Const(0));
    f.instruction(&Instruction::LocalSet(3));
    f.instruction(&Instruction::Block(BlockType::Empty));
    f.instruction(&Instruction::Loop(BlockType::Empty));
    f.instruction(&Instruction::LocalGet(3));
    f.instruction(&Instruction::LocalGet(0));
    f.instruction(&Instruction::I64GeS);
    f.instruction(&Instruction::BrIf(1));
    f.instruction(&Instruction::LocalGet(2));
    f.instruction(&Instruction::LocalGet(3));
    f.instruction(&Instruction::I64Const(1));
    f.instruction(&Instruction::I64Add);
    f.instruction(&Instruction::I64Const(8));
    f.instruction(&Instruction::I64Mul);
    f.instruction(&Instruction::I32WrapI64);
    f.instruction(&Instruction::I32Add);
    f.instruction(&Instruction::LocalGet(1));
    f.instruction(&Instruction::I64Store(mem_arg(0)));
    f.instruction(&Instruction::LocalGet(3));
    f.instruction(&Instruction::I64Const(1));
    f.instruction(&Instruction::I64Add);
    f.instruction(&Instruction::LocalSet(3));
    f.instruction(&Instruction::Br(0));
    f.instruction(&Instruction::End);
    f.instruction(&Instruction::End);
    f.instruction(&Instruction::LocalGet(2));
    f.instruction(&Instruction::I64ExtendI32U);
    f.instruction(&Instruction::End);
    f
}

fn emit_array_get_fn(oob_msg: (u32, u32)) -> Function {
    // param 0: arr (i64), param 1: idx (i64)
    let mut f = Function::new([]);
    // Check arr != 0, idx >= 0, idx < len
    f.instruction(&Instruction::LocalGet(0));
    f.instruction(&Instruction::I64Eqz);
    f.instruction(&Instruction::If(BlockType::Empty));
    emit_oob_trap(&mut f, oob_msg);
    f.instruction(&Instruction::End);
    f.instruction(&Instruction::LocalGet(1));
    f.instruction(&Instruction::I64Const(0));
    f.instruction(&Instruction::I64LtS);
    f.instruction(&Instruction::LocalGet(1));
    f.instruction(&Instruction::LocalGet(0));
    f.instruction(&Instruction::I32WrapI64);
    f.instruction(&Instruction::I64Load(mem_arg(0)));
    f.instruction(&Instruction::I64GeS);
    f.instruction(&Instruction::I32Or);
    f.instruction(&Instruction::If(BlockType::Empty));
    emit_oob_trap(&mut f, oob_msg);
    f.instruction(&Instruction::End);
    // Load at arr + (idx + 1) * 8
    f.instruction(&Instruction::LocalGet(0));
    f.instruction(&Instruction::I32WrapI64);
    f.instruction(&Instruction::LocalGet(1));
    f.instruction(&Instruction::I64Const(1));
    f.instruction(&Instruction::I64Add);
    f.instruction(&Instruction::I64Const(8));
    f.instruction(&Instruction::I64Mul);
    f.instruction(&Instruction::I32WrapI64);
    f.instruction(&Instruction::I32Add);
    f.instruction(&Instruction::I64Load(mem_arg(0)));
    f.instruction(&Instruction::End);
    f
}

fn emit_array_set_fn(oob_msg: (u32, u32)) -> Function {
    // param 0: arr (i64), param 1: idx (i64), param 2: val (i64)
    let mut f = Function::new([]);
    f.instruction(&Instruction::LocalGet(0));
    f.instruction(&Instruction::I64Eqz);
    f.instruction(&Instruction::If(BlockType::Empty));
    emit_oob_trap(&mut f, oob_msg);
    f.instruction(&Instruction::End);
    f.instruction(&Instruction::LocalGet(1));
    f.instruction(&Instruction::I64Const(0));
    f.instruction(&Instruction::I64LtS);
    f.instruction(&Instruction::LocalGet(1));
    f.instruction(&Instruction::LocalGet(0));
    f.instruction(&Instruction::I32WrapI64);
    f.instruction(&Instruction::I64Load(mem_arg(0)));
    f.instruction(&Instruction::I64GeS);
    f.instruction(&Instruction::I32Or);
    f.instruction(&Instruction::If(BlockType::Empty));
    emit_oob_trap(&mut f, oob_msg);
    f.instruction(&Instruction::End);
    // Store at arr + (idx + 1) * 8
    f.instruction(&Instruction::LocalGet(0));
    f.instruction(&Instruction::I32WrapI64);
    f.instruction(&Instruction::LocalGet(1));
    f.instruction(&Instruction::I64Const(1));
    f.instruction(&Instruction::I64Add);
    f.instruction(&Instruction::I64Const(8));
    f.instruction(&Instruction::I64Mul);
    f.instruction(&Instruction::I32WrapI64);
    f.instruction(&Instruction::I32Add);
    f.instruction(&Instruction::LocalGet(2));
    f.instruction(&Instruction::I64Store(mem_arg(0)));
    f.instruction(&Instruction::I64Const(0));
    f.instruction(&Instruction::End);
    f
}

fn emit_bytes_new_fn(oob_msg: (u32, u32)) -> Function {
    // param 0: len (i64)
    // local 1: ptr (i32)
    let mut f = Function::new([(1, ValType::I32)]);
    f.instruction(&Instruction::LocalGet(0));
    f.instruction(&Instruction::I64Const(0));
    f.instruction(&Instruction::I64LtS);
    f.instruction(&Instruction::If(BlockType::Empty));
    emit_oob_trap(&mut f, oob_msg);
    f.instruction(&Instruction::End);
    // Wasm fresh memory is already zero-initialized; allocate len + 8 bytes
    f.instruction(&Instruction::LocalGet(0));
    f.instruction(&Instruction::I64Const(8));
    f.instruction(&Instruction::I64Add);
    f.instruction(&Instruction::I32WrapI64);
    f.instruction(&Instruction::Call(FN_ALLOC));
    f.instruction(&Instruction::LocalTee(1));
    f.instruction(&Instruction::LocalGet(0));
    f.instruction(&Instruction::I64Store(mem_arg(0)));
    f.instruction(&Instruction::LocalGet(1));
    f.instruction(&Instruction::I64ExtendI32U);
    f.instruction(&Instruction::End);
    f
}

fn emit_bytes_get_fn(oob_msg: (u32, u32)) -> Function {
    // param 0: b (i64), param 1: idx (i64) -> u8 as i64
    let mut f = Function::new([]);
    f.instruction(&Instruction::LocalGet(0));
    f.instruction(&Instruction::I64Eqz);
    f.instruction(&Instruction::If(BlockType::Empty));
    emit_oob_trap(&mut f, oob_msg);
    f.instruction(&Instruction::End);
    f.instruction(&Instruction::LocalGet(1));
    f.instruction(&Instruction::I64Const(0));
    f.instruction(&Instruction::I64LtS);
    f.instruction(&Instruction::LocalGet(1));
    f.instruction(&Instruction::LocalGet(0));
    f.instruction(&Instruction::I32WrapI64);
    f.instruction(&Instruction::I64Load(mem_arg(0)));
    f.instruction(&Instruction::I64GeS);
    f.instruction(&Instruction::I32Or);
    f.instruction(&Instruction::If(BlockType::Empty));
    emit_oob_trap(&mut f, oob_msg);
    f.instruction(&Instruction::End);
    f.instruction(&Instruction::LocalGet(0));
    f.instruction(&Instruction::I32WrapI64);
    f.instruction(&Instruction::LocalGet(1));
    f.instruction(&Instruction::I32WrapI64);
    f.instruction(&Instruction::I32Add);
    f.instruction(&Instruction::I64Load8U(mem_arg(8)));
    f.instruction(&Instruction::End);
    f
}

fn emit_bytes_set_fn(oob_msg: (u32, u32)) -> Function {
    // param 0: b (i64), param 1: idx (i64), param 2: val (i64)
    let mut f = Function::new([]);
    f.instruction(&Instruction::LocalGet(0));
    f.instruction(&Instruction::I64Eqz);
    f.instruction(&Instruction::If(BlockType::Empty));
    emit_oob_trap(&mut f, oob_msg);
    f.instruction(&Instruction::End);
    f.instruction(&Instruction::LocalGet(1));
    f.instruction(&Instruction::I64Const(0));
    f.instruction(&Instruction::I64LtS);
    f.instruction(&Instruction::LocalGet(1));
    f.instruction(&Instruction::LocalGet(0));
    f.instruction(&Instruction::I32WrapI64);
    f.instruction(&Instruction::I64Load(mem_arg(0)));
    f.instruction(&Instruction::I64GeS);
    f.instruction(&Instruction::I32Or);
    f.instruction(&Instruction::If(BlockType::Empty));
    emit_oob_trap(&mut f, oob_msg);
    f.instruction(&Instruction::End);
    f.instruction(&Instruction::LocalGet(0));
    f.instruction(&Instruction::I32WrapI64);
    f.instruction(&Instruction::LocalGet(1));
    f.instruction(&Instruction::I32WrapI64);
    f.instruction(&Instruction::I32Add);
    f.instruction(&Instruction::LocalGet(2));
    f.instruction(&Instruction::I64Store8(mem_arg(8)));
    f.instruction(&Instruction::I64Const(0));
    f.instruction(&Instruction::End);
    f
}

fn emit_str_byte_fn(oob_msg: (u32, u32)) -> Function {
    // param 0: packed str (ptr<<32 | len), param 1: idx (i64)
    let mut f = Function::new([]);
    f.instruction(&Instruction::LocalGet(1));
    f.instruction(&Instruction::I64Const(0));
    f.instruction(&Instruction::I64LtS);
    f.instruction(&Instruction::LocalGet(1));
    f.instruction(&Instruction::LocalGet(0));
    f.instruction(&Instruction::I64Const(0xffff_ffff));
    f.instruction(&Instruction::I64And);
    f.instruction(&Instruction::I64GeS);
    f.instruction(&Instruction::I32Or);
    f.instruction(&Instruction::If(BlockType::Empty));
    emit_oob_trap(&mut f, oob_msg);
    f.instruction(&Instruction::End);
    f.instruction(&Instruction::LocalGet(0));
    f.instruction(&Instruction::I64Const(32));
    f.instruction(&Instruction::I64ShrU);
    f.instruction(&Instruction::I32WrapI64);
    f.instruction(&Instruction::LocalGet(1));
    f.instruction(&Instruction::I32WrapI64);
    f.instruction(&Instruction::I32Add);
    f.instruction(&Instruction::I64Load8U(mem_arg(0)));
    f.instruction(&Instruction::End);
    f
}

struct FnEmitter<'a> {
    strings: &'a StringPool,
    assert_prefix: (u32, u32),
    scopes: Vec<HashMap<String, u32>>,
    next_local: u32,
    extra_locals: u32,
    instrs: Vec<Instruction<'static>>,
}

impl<'a> FnEmitter<'a> {
    fn alloc_local(&mut self) -> u32 {
        let idx = self.next_local;
        self.next_local += 1;
        self.extra_locals += 1;
        idx
    }

    fn push_scope(&mut self) {
        self.scopes.push(HashMap::new());
    }

    fn pop_scope(&mut self) {
        self.scopes.pop();
    }

    fn bind_var(&mut self, name: &str) -> u32 {
        let idx = self.alloc_local();
        if let Some(top) = self.scopes.last_mut() {
            top.insert(name.to_string(), idx);
        }
        idx
    }

    fn lookup_var(&self, name: &str) -> u32 {
        for frame in self.scopes.iter().rev() {
            if let Some(&idx) = frame.get(name) {
                return idx;
            }
        }
        panic!("unbound variable '{}' during codegen", name);
    }

    fn emit_seq(&mut self, exprs: &[TypedExpr]) {
        if exprs.is_empty() {
            self.instrs.push(Instruction::I64Const(0));
            return;
        }
        for (idx, e) in exprs.iter().enumerate() {
            self.emit_expr(e);
            if idx + 1 < exprs.len() {
                self.instrs.push(Instruction::Drop);
            }
        }
    }

    fn emit_expr(&mut self, expr: &TypedExpr) {
        match &expr.kind {
            TypedExprKind::Int(n) => self.instrs.push(Instruction::I64Const(*n)),
            TypedExprKind::Bool(b) => self.instrs.push(Instruction::I64Const(if *b { 1 } else { 0 })),
            TypedExprKind::Unit => self.instrs.push(Instruction::I64Const(0)),
            TypedExprKind::Str(s) => {
                let (ptr, len) = self.strings.map[s];
                let packed = ((ptr as u64) << 32) | (len as u64);
                self.instrs.push(Instruction::I64Const(packed as i64));
            }
            TypedExprKind::Var(name) => {
                let idx = self.lookup_var(name);
                self.instrs.push(Instruction::LocalGet(idx));
            }
            TypedExprKind::GlobalGet(gidx) => {
                self.instrs
                    .push(Instruction::GlobalGet(GLOBAL_USER_BASE + *gidx as u32));
            }
            TypedExprKind::Let { bindings, body } => {
                self.push_scope();
                for (name, val) in bindings {
                    self.emit_expr(val);
                    let idx = self.bind_var(name);
                    self.instrs.push(Instruction::LocalSet(idx));
                }
                self.emit_seq(body);
                self.pop_scope();
            }
            TypedExprKind::VarDecl { name, init } => {
                self.emit_expr(init);
                let idx = self.bind_var(name);
                self.instrs.push(Instruction::LocalSet(idx));
                self.instrs.push(Instruction::I64Const(0));
            }
            TypedExprKind::Set { name, value } => {
                self.emit_expr(value);
                let idx = self.lookup_var(name);
                self.instrs.push(Instruction::LocalSet(idx));
                self.instrs.push(Instruction::I64Const(0));
            }
            TypedExprKind::GlobalSet { global_idx, value } => {
                self.emit_expr(value);
                self.instrs
                    .push(Instruction::GlobalSet(GLOBAL_USER_BASE + *global_idx as u32));
                self.instrs.push(Instruction::I64Const(0));
            }
            TypedExprKind::Do(es) => {
                self.push_scope();
                self.emit_seq(es);
                self.pop_scope();
            }
            TypedExprKind::If {
                cond,
                then_br,
                else_br,
            } => {
                self.emit_expr(cond);
                self.instrs.push(Instruction::I32WrapI64);
                self.instrs
                    .push(Instruction::If(BlockType::Result(ValType::I64)));
                self.emit_expr(then_br);
                self.instrs.push(Instruction::Else);
                self.emit_expr(else_br);
                self.instrs.push(Instruction::End);
            }
            TypedExprKind::While { cond, body } => {
                self.instrs.push(Instruction::Block(BlockType::Empty));
                self.instrs.push(Instruction::Loop(BlockType::Empty));
                self.emit_expr(cond);
                self.instrs.push(Instruction::I64Eqz);
                self.instrs.push(Instruction::BrIf(1));
                self.push_scope();
                for e in body {
                    self.emit_expr(e);
                    self.instrs.push(Instruction::Drop);
                }
                self.pop_scope();
                self.instrs.push(Instruction::Br(0));
                self.instrs.push(Instruction::End);
                self.instrs.push(Instruction::End);
                self.instrs.push(Instruction::I64Const(0));
            }
            TypedExprKind::FieldAccess { field_idx, target } => {
                self.emit_expr(target);
                self.instrs.push(Instruction::I32WrapI64);
                self.instrs
                    .push(Instruction::I64Load(mem_arg((*field_idx as u64) * 8)));
            }
            TypedExprKind::Match { scrutinee, arms } => {
                let scrut_local = self.alloc_local();
                let tag_local = self.alloc_local();
                self.emit_expr(scrutinee);
                self.instrs.push(Instruction::LocalTee(scrut_local));
                self.instrs.push(Instruction::I32WrapI64);
                self.instrs.push(Instruction::I64Load(mem_arg(0)));
                self.instrs.push(Instruction::LocalSet(tag_local));

                for arm in arms {
                    self.instrs.push(Instruction::LocalGet(tag_local));
                    self.instrs.push(Instruction::I64Const(arm.tag));
                    self.instrs.push(Instruction::I64Eq);
                    self.instrs
                        .push(Instruction::If(BlockType::Result(ValType::I64)));
                    self.push_scope();
                    for (idx, bname) in arm.bindings.iter().enumerate() {
                        let b_local = self.bind_var(bname);
                        self.instrs.push(Instruction::LocalGet(scrut_local));
                        self.instrs.push(Instruction::I32WrapI64);
                        self.instrs
                            .push(Instruction::I64Load(mem_arg(((idx + 1) as u64) * 8)));
                        self.instrs.push(Instruction::LocalSet(b_local));
                    }
                    self.emit_seq(&arm.body);
                    self.pop_scope();
                    self.instrs.push(Instruction::Else);
                }
                self.instrs.push(Instruction::Unreachable);
                for _ in arms {
                    self.instrs.push(Instruction::End);
                }
            }
            TypedExprKind::Call { target, args } => match target {
                CallTarget::UserFn(fn_idx) => {
                    for a in args {
                        self.emit_expr(a);
                    }
                    self.instrs
                        .push(Instruction::Call(USER_FN_BASE + *fn_idx as u32));
                }
                CallTarget::RecordCtor { field_count } => {
                    let ptr_local = self.alloc_local();
                    let size = (*field_count).max(1) as i32 * 8;
                    self.instrs.push(Instruction::I32Const(size));
                    self.instrs.push(Instruction::Call(FN_ALLOC));
                    self.instrs.push(Instruction::I64ExtendI32U);
                    self.instrs.push(Instruction::LocalSet(ptr_local));
                    for (i, a) in args.iter().enumerate() {
                        self.instrs.push(Instruction::LocalGet(ptr_local));
                        self.instrs.push(Instruction::I32WrapI64);
                        self.emit_expr(a);
                        self.instrs.push(Instruction::I64Store(mem_arg((i as u64) * 8)));
                    }
                    self.instrs.push(Instruction::LocalGet(ptr_local));
                }
                CallTarget::EnumCtor { tag, field_count } => {
                    let ptr_local = self.alloc_local();
                    let size = (*field_count + 1) as i32 * 8;
                    self.instrs.push(Instruction::I32Const(size));
                    self.instrs.push(Instruction::Call(FN_ALLOC));
                    self.instrs.push(Instruction::I64ExtendI32U);
                    self.instrs.push(Instruction::LocalSet(ptr_local));
                    // Store tag at offset 0
                    self.instrs.push(Instruction::LocalGet(ptr_local));
                    self.instrs.push(Instruction::I32WrapI64);
                    self.instrs.push(Instruction::I64Const(*tag));
                    self.instrs.push(Instruction::I64Store(mem_arg(0)));
                    // Store payload fields at offset 8*(i+1)
                    for (i, a) in args.iter().enumerate() {
                        self.instrs.push(Instruction::LocalGet(ptr_local));
                        self.instrs.push(Instruction::I32WrapI64);
                        self.emit_expr(a);
                        self.instrs
                            .push(Instruction::I64Store(mem_arg(((i + 1) as u64) * 8)));
                    }
                    self.instrs.push(Instruction::LocalGet(ptr_local));
                }
                CallTarget::Builtin(op) => self.emit_builtin(op, args),
            },
        }
    }

    fn emit_builtin(&mut self, op: &BuiltinOp, args: &[TypedExpr]) {
        match op {
            BuiltinOp::Add => {
                self.emit_expr(&args[0]);
                self.emit_expr(&args[1]);
                self.instrs.push(Instruction::I64Add);
            }
            BuiltinOp::Sub => {
                self.emit_expr(&args[0]);
                self.emit_expr(&args[1]);
                self.instrs.push(Instruction::I64Sub);
            }
            BuiltinOp::Mul => {
                self.emit_expr(&args[0]);
                self.emit_expr(&args[1]);
                self.instrs.push(Instruction::I64Mul);
            }
            BuiltinOp::Div => {
                self.emit_expr(&args[0]);
                self.emit_expr(&args[1]);
                self.instrs.push(Instruction::I64DivS);
            }
            BuiltinOp::Mod => {
                self.emit_expr(&args[0]);
                self.emit_expr(&args[1]);
                self.instrs.push(Instruction::I64RemS);
            }
            BuiltinOp::Eq => {
                self.emit_expr(&args[0]);
                self.emit_expr(&args[1]);
                self.instrs.push(Instruction::I64Eq);
                self.instrs.push(Instruction::I64ExtendI32U);
            }
            BuiltinOp::Ne => {
                self.emit_expr(&args[0]);
                self.emit_expr(&args[1]);
                self.instrs.push(Instruction::I64Ne);
                self.instrs.push(Instruction::I64ExtendI32U);
            }
            BuiltinOp::Lt => {
                self.emit_expr(&args[0]);
                self.emit_expr(&args[1]);
                self.instrs.push(Instruction::I64LtS);
                self.instrs.push(Instruction::I64ExtendI32U);
            }
            BuiltinOp::Le => {
                self.emit_expr(&args[0]);
                self.emit_expr(&args[1]);
                self.instrs.push(Instruction::I64LeS);
                self.instrs.push(Instruction::I64ExtendI32U);
            }
            BuiltinOp::Gt => {
                self.emit_expr(&args[0]);
                self.emit_expr(&args[1]);
                self.instrs.push(Instruction::I64GtS);
                self.instrs.push(Instruction::I64ExtendI32U);
            }
            BuiltinOp::Ge => {
                self.emit_expr(&args[0]);
                self.emit_expr(&args[1]);
                self.instrs.push(Instruction::I64GeS);
                self.instrs.push(Instruction::I64ExtendI32U);
            }
            BuiltinOp::And => {
                self.emit_expr(&args[0]);
                self.instrs.push(Instruction::I32WrapI64);
                self.instrs
                    .push(Instruction::If(BlockType::Result(ValType::I64)));
                self.emit_expr(&args[1]);
                self.instrs.push(Instruction::Else);
                self.instrs.push(Instruction::I64Const(0));
                self.instrs.push(Instruction::End);
            }
            BuiltinOp::Or => {
                self.emit_expr(&args[0]);
                self.instrs.push(Instruction::I32WrapI64);
                self.instrs
                    .push(Instruction::If(BlockType::Result(ValType::I64)));
                self.instrs.push(Instruction::I64Const(1));
                self.instrs.push(Instruction::Else);
                self.emit_expr(&args[1]);
                self.instrs.push(Instruction::End);
            }
            BuiltinOp::Not => {
                self.emit_expr(&args[0]);
                self.instrs.push(Instruction::I64Eqz);
                self.instrs.push(Instruction::I64ExtendI32U);
            }
            BuiltinOp::RandU64 => {
                self.instrs.push(Instruction::Call(FN_RAND_U64));
            }
            BuiltinOp::NowMs => {
                self.instrs.push(Instruction::Call(FN_NOW_MS));
            }
            BuiltinOp::Print => {
                self.emit_expr(&args[0]);
                self.instrs.push(Instruction::I32Const(0));
                self.instrs.push(Instruction::Call(FN_PRINT_STR));
                self.instrs.push(Instruction::I64Const(0));
            }
            BuiltinOp::Println => {
                self.emit_expr(&args[0]);
                self.instrs.push(Instruction::I32Const(1));
                self.instrs.push(Instruction::Call(FN_PRINT_STR));
                self.instrs.push(Instruction::I64Const(0));
            }
            BuiltinOp::PrintI64 => {
                self.emit_expr(&args[0]);
                self.instrs.push(Instruction::I32Const(0));
                self.instrs.push(Instruction::Call(FN_PRINT_I64));
                self.instrs.push(Instruction::I64Const(0));
            }
            BuiltinOp::PrintlnI64 => {
                self.emit_expr(&args[0]);
                self.instrs.push(Instruction::I32Const(1));
                self.instrs.push(Instruction::Call(FN_PRINT_I64));
                self.instrs.push(Instruction::I64Const(0));
            }
            BuiltinOp::Assert => {
                self.emit_expr(&args[0]);
                self.instrs.push(Instruction::I64Eqz);
                self.instrs.push(Instruction::If(BlockType::Empty));
                let packed_prefix =
                    ((self.assert_prefix.0 as u64) << 32) | (self.assert_prefix.1 as u64);
                self.instrs.push(Instruction::I64Const(packed_prefix as i64));
                self.instrs.push(Instruction::I32Const(0));
                self.instrs.push(Instruction::Call(FN_PRINT_STR));
                self.emit_expr(&args[1]);
                self.instrs.push(Instruction::I32Const(1));
                self.instrs.push(Instruction::Call(FN_PRINT_STR));
                self.instrs.push(Instruction::Unreachable);
                self.instrs.push(Instruction::End);
                self.instrs.push(Instruction::I64Const(0));
            }
            BuiltinOp::ArrayNew => {
                self.emit_expr(&args[0]);
                self.emit_expr(&args[1]);
                self.instrs.push(Instruction::Call(FN_ARRAY_NEW));
            }
            BuiltinOp::ArrayLen => {
                self.emit_expr(&args[0]);
                self.instrs.push(Instruction::I32WrapI64);
                self.instrs.push(Instruction::I64Load(mem_arg(0)));
            }
            BuiltinOp::ArrayGet => {
                self.emit_expr(&args[0]);
                self.emit_expr(&args[1]);
                self.instrs.push(Instruction::Call(FN_ARRAY_GET));
            }
            BuiltinOp::ArraySet => {
                self.emit_expr(&args[0]);
                self.emit_expr(&args[1]);
                self.emit_expr(&args[2]);
                self.instrs.push(Instruction::Call(FN_ARRAY_SET));
            }
            BuiltinOp::BytesNew => {
                self.emit_expr(&args[0]);
                self.instrs.push(Instruction::Call(FN_BYTES_NEW));
            }
            BuiltinOp::BytesLen => {
                self.emit_expr(&args[0]);
                self.instrs.push(Instruction::I32WrapI64);
                self.instrs.push(Instruction::I64Load(mem_arg(0)));
            }
            BuiltinOp::BytesGet => {
                self.emit_expr(&args[0]);
                self.emit_expr(&args[1]);
                self.instrs.push(Instruction::Call(FN_BYTES_GET));
            }
            BuiltinOp::BytesSet => {
                self.emit_expr(&args[0]);
                self.emit_expr(&args[1]);
                self.emit_expr(&args[2]);
                self.instrs.push(Instruction::Call(FN_BYTES_SET));
            }
            BuiltinOp::BytesPtr => {
                self.emit_expr(&args[0]);
                self.instrs.push(Instruction::I64Const(8));
                self.instrs.push(Instruction::I64Add);
            }
            BuiltinOp::StrLen => {
                self.emit_expr(&args[0]);
                self.instrs.push(Instruction::I64Const(0xffff_ffff));
                self.instrs.push(Instruction::I64And);
            }
            BuiltinOp::StrByte => {
                self.emit_expr(&args[0]);
                self.emit_expr(&args[1]);
                self.instrs.push(Instruction::Call(FN_STR_BYTE));
            }
        }
    }
}

fn emit_user_fn(f: &TypedFn, strings: &StringPool, assert_prefix: (u32, u32)) -> Function {
    let mut param_map = HashMap::new();
    for (i, (pname, _)) in f.params.iter().enumerate() {
        param_map.insert(pname.clone(), i as u32);
    }
    let mut emitter = FnEmitter {
        strings,
        assert_prefix,
        scopes: vec![param_map],
        next_local: f.params.len() as u32,
        extra_locals: 0,
        instrs: Vec::new(),
    };
    emitter.emit_seq(&f.body);
    emitter.instrs.push(Instruction::End);

    let locals = if emitter.extra_locals > 0 {
        vec![(emitter.extra_locals, ValType::I64)]
    } else {
        vec![]
    };
    let mut func = Function::new(locals);
    for ins in &emitter.instrs {
        func.instruction(ins);
    }
    func
}
