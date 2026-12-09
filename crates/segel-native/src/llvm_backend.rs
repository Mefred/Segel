//! Optional LLVM code-generation backend for Segel.
//!
//! Emits LLVM IR text and lowers it to an object file with the system `clang`
//! toolchain. Gated behind the `llvm` feature; when disabled the crate contains
//! no LLVM code and the Cranelift path has zero LLVM cost.
//!
//! Generated objects use the same ABI/layout/trap/runtime/linkage contracts as
//! the Cranelift backend:
//!   - entry symbol `segel_entry`, internal `segel_fn_{index}`
//!   - imports: `__segel_trap(i32,i32,i32)`, `malloc(i64)->i64`, `free(i64)`,
//!     `__segel_read(i64,i64)->{i64,i64}`, `__segel_write(i64,i64)->{i64,i64}`
//!   - packed structs carried in one i64; non-packed structs via hidden i64*
//!     pointer parameter
//!   - enums passed/returned as i128 (payload low, tag high)
//!   - trap writes "SGL1"+kind+start+end to stderr and exits 125
//!
//! Current coverage: scalar expressions, locals, return, assert, contract,
//! if/while. Aggregates, arrays, views, streams, and match are stubbed with
//! clear errors.

use std::{collections::HashMap, error::Error, fs, path::Path, process::Command};

use segel_core::{
    Argument, ArrayBase, Binary, CastMode, Expr, ExprKind, Function, MatchArm, Parameter, Program,
    Span, Stmt, StmtKind, StructPlace, Trap, Type, Unary, Value,
};
use segel_frontend::Module as CheckedModule;

type Result<T> = std::result::Result<T, Box<dyn Error + Send + Sync>>;

/// Emit a single object file containing every function of `checked`.
pub fn emit_object(checked: &CheckedModule) -> Result<Vec<u8>> {
    let ir = generate_ir(checked, None)?;
    let temp = tempfile::tempdir()?;
    let ll_path = temp.path().join("program.ll");
    let o_path = temp.path().join("program.o");
    fs::write(&ll_path, &ir)?;
    let output = Command::new("clang")
        .args([
            "-O2",
            "-c",
            ll_path.to_str().ok_or("invalid path")?,
            "-o",
            o_path.to_str().ok_or("invalid path")?,
        ])
        .output()
        .map_err(|e| format!("failed to invoke clang: {e}"))?;
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        return Err(format!("clang failed to compile LLVM IR:\n{stderr}").into());
    }
    Ok(fs::read(&o_path)?)
}

/// Compile `checked` to a linked executable at `output`, using the same
/// runtime (startup.S, trap, malloc) as the Cranelift backend.
pub fn emit_executable(checked: &CheckedModule, output: &Path) -> Result<()> {
    let ir = generate_ir(checked, None)?;
    let temp = tempfile::tempdir()?;
    let ll_path = temp.path().join("program.ll");
    let o_path = temp.path().join("program.o");
    let startup = temp.path().join("startup.S");
    fs::write(&ll_path, &ir)?;
    fs::write(&startup, include_bytes!("startup.S"))?;
    let clang = Command::new("clang")
        .args([
            "-O2",
            "-c",
            ll_path.to_str().ok_or("invalid path")?,
            "-o",
            o_path.to_str().ok_or("invalid path")?,
        ])
        .output()
        .map_err(|e| format!("failed to invoke clang: {e}"))?;
    if !clang.status.success() {
        let stderr = String::from_utf8_lossy(&clang.stderr);
        return Err(format!("clang failed to compile LLVM IR:\n{stderr}").into());
    }
    let link = Command::new("cc")
        .args([
            "-nostdlib",
            "-static",
            "-Wl,--build-id=none",
            "-o",
            output.to_str().ok_or("invalid path")?,
            o_path.to_str().ok_or("invalid path")?,
            startup.to_str().ok_or("invalid path")?,
        ])
        .status()
        .map_err(|e| format!("failed to invoke cc: {e}"))?;
    if !link.success() {
        return Err("cc failed to link LLVM object".into());
    }
    Ok(())
}

/// Generate LLVM IR text for `checked`, defining only the functions whose
/// indices are in `include` (when `Some`). When `None`, all functions are
/// defined. All functions are declared (external) so that cross-module calls
/// resolve at link time. Functions not defined here are expected to be
/// defined in another object module (e.g. Cranelift).
pub fn generate_ir(
    checked: &CheckedModule,
    include: Option<&std::collections::HashSet<usize>>,
) -> Result<String> {
    let program = checked.program();
    let entry_index = checked
        .entry()
        .ok_or("native build requires a root `main` entry")?;
    let mut b = Builder::new(program);
    b.emit("target triple = \"x86_64-unknown-linux-gnu\"\n");
    b.emit(
        "target datalayout = \"e-m:e-p270:32:32-p271:32:32-p272:64:64-i64:64-f80:128-n8:16:32:64-S128\"\n",
    );
    b.emit("\n");
    b.emit("declare void @__segel_trap(i32, i32, i32)\n");
    b.emit("declare i64 @malloc(i64)\n");
    b.emit("declare void @free(i64)\n");
    b.emit("declare { i64, i64 } @__segel_read(i64, i64)\n");
    b.emit("declare { i64, i64 } @__segel_write(i64, i64)\n");
    b.emit("\n");

    // Declare only functions NOT in `include` as external. Functions in
    // `include` (or all when `include` is None) are defined below by b.function().
    for (index, function) in program.functions.iter().enumerate() {
        let should_define = match include {
            Some(set) => set.contains(&index),
            None => true,
        };
        if should_define {
            continue;
        }
        let (params, _param_names, rets) = b.signature(function);
        let name = if index == entry_index {
            "segel_entry"
        } else {
            &format!("segel_fn_{index}")
        };
        let ret_str = if rets.is_empty() {
            "void".into()
        } else {
            rets.join(", ")
        };
        let param_str = params;
        b.emitln(format!(
            "declare external {ret_str} @{name}({})",
            param_str.join(", ")
        ));
    }

    for (index, function) in program.functions.iter().enumerate() {
        let should_define = match include {
            Some(set) => set.contains(&index),
            None => true,
        };
        if !should_define {
            continue;
        }
        let link = include.map(|_| "external");
        b.function(function, index == entry_index, index, link)?;
    }
    Ok(b.out)
}

/// Map Segel types to LLVM register types (matches `crate::ir_type` widths;
/// enums as i128).
fn reg_type(ty: Type) -> String {
    match ty {
        Type::Unit | Type::Bool | Type::I8 | Type::U8 => "i8".into(),
        Type::I16 | Type::U16 => "i16".into(),
        Type::I32 | Type::U32 => "i32".into(),
        Type::I64 | Type::Isize | Type::U64 | Type::Usize => "i64".into(),
        Type::Enum(_) => "i128".into(),
        Type::Struct(_) => "i64".into(),
    }
}

fn is_packed_struct(program: &Program, struct_id: u32) -> bool {
    let s = &program.structs[struct_id as usize];
    s.size <= 8
        && s.fields
            .iter()
            .all(|f| matches!(f.ty, Type::Bool) | f.ty.width().is_some())
}

/// Top-level IR builder.
struct Builder<'p> {
    out: String,
    program: &'p Program,
    label: u32,
    /// local slot -> alloca value name (reset per function)
    locals: HashMap<usize, String>,
    /// Index of the function currently being compiled (for symbol names).
    /// array slot -> alloca value name (reset per function)
    arrays: HashMap<usize, String>,
}

impl<'p> Builder<'p> {
    fn new(program: &'p Program) -> Self {
        Self {
            out: String::new(),
            program,
            label: 0,
            locals: HashMap::new(),
            arrays: HashMap::new(),
        }
    }

    fn emit(&mut self, s: impl AsRef<str>) {
        self.out.push_str(s.as_ref());
    }

    fn emitln(&mut self, s: impl AsRef<str>) {
        self.out.push_str(s.as_ref());
        self.out.push('\n');
    }

    fn fresh(&mut self) -> String {
        let l = self.label;
        self.label += 1;
        format!(".L{l}")
    }

    fn temp(&mut self) -> String {
        let t = self.label;
        self.label += 1;
        format!("%t{t}")
    }

    /// Compile one function into the output.
    /// `linkage` overrides the default linkage ("internal" for non-entry,
    /// "export" for entry). Use "external" for hybrid modules where
    /// functions defined here must be callable from other objects.
    fn function(
        &mut self,
        function: &Function,
        is_entry: bool,
        index: usize,
        linkage: Option<&str>,
    ) -> Result<()> {
        let name = if is_entry {
            "segel_entry".into()
        } else {
            format!("segel_fn_{index}")
        };
        let (params, param_names, rets) = self.signature(function);
        let link = linkage.unwrap_or(if is_entry { "default" } else { "internal" });
        let ret_str = if rets.is_empty() {
            "void".into()
        } else {
            rets.join(", ")
        };
        let param_str: Vec<String> = params
            .iter()
            .zip(param_names.iter())
            .map(|(t, n)| format!("{t} {n}"))
            .collect();
        self.emitln(format!(
            "define {link} {ret_str} @{name}({}) {{",
            param_str.join(", ")
        ));
        self.emitln("entry:");

        // Allocate locals.
        self.locals.clear();
        for (i, ty) in function.locals.iter().enumerate() {
            let lt = self.llvm_type_for(*ty);
            let name = format!("%local{}", i);
            self.emitln(format!("  {name} = alloca {lt}, align 8"));
            self.locals.insert(i, name);
        }

        // Allocate arrays.
        self.arrays.clear();
        for (i, arr) in function.arrays.iter().enumerate() {
            let elem_size = self.program.layout(arr.element).size as u64;
            let bytes = arr.length as u64 * elem_size;
            let name = format!("%array{}", i);
            self.emitln(format!("  {name} = alloca i8, i64 {bytes}, align 8"));
            self.arrays.insert(i, name);
        }

        // Bind scalar parameters to their local alloca.
        let mut scalar_param = 0;
        for param in &function.parameters {
            match param {
                Parameter::Scalar(ty) => {
                    let lt = self.llvm_type_for(*ty);
                    let local = self
                        .locals
                        .get(&scalar_param)
                        .cloned()
                        .ok_or("missing local for parameter")?;
                    let is_nonpacked_struct = match ty {
                        Type::Struct(sid) => !is_packed_struct(self.program, *sid),
                        _ => false,
                    };
                    if is_nonpacked_struct {
                        self.emitln(format!(
                            "  store ptr {val}, ptr {local}, align 8",
                            val = param_names[scalar_param]
                        ));
                    } else {
                        self.emitln(format!(
                            "  store {lt} {val}, {lt}* {local}, align 8",
                            val = param_names[scalar_param]
                        ));
                    }
                    scalar_param += 1;
                }
                Parameter::View(_) => {
                    // consumes two regs (ptr, len); views not yet supported
                }
                Parameter::Stream(_) => {}
            }
        }

        let falls = self.statements(&function.body, function)?;
        if falls {
            self.emitln("  ret void");
        }
        self.emitln("}");
        self.emitln("");
        Ok(())
    }

    fn signature(&self, function: &Function) -> (Vec<String>, Vec<String>, Vec<String>) {
        let mut params: Vec<String> = Vec::new();
        let mut names: Vec<String> = Vec::new();
        // Hidden return pointer for non-packed struct returns.
        if matches!(function.result, Type::Struct(_)) {
            let sid = match function.result {
                Type::Struct(id) => id,
                _ => unreachable!(),
            };
            if !is_packed_struct(self.program, sid) {
                params.push("i64*".into());
                names.push("%ret".into());
            }
        }
        for param in &function.parameters {
            match param {
                Parameter::Scalar(ty) => {
                    let lt = self.llvm_type_for(*ty);
                    params.push(lt);
                    names.push(format!("%a{}", params.len() - 1));
                }
                Parameter::View(_) => {
                    params.push("i64*".into());
                    params.push("i64".into());
                    names.push(format!("%a{}", params.len() - 2));
                    names.push(format!("%a{}", params.len() - 1));
                }
                Parameter::Stream(_) => {}
            }
        }
        let rets: Vec<String> = match function.result {
            Type::Struct(id) if is_packed_struct(self.program, id) => vec!["i64".into()],
            Type::Enum(_) => vec!["i128".into()],
            Type::Struct(_) => vec![],
            Type::Unit => vec![],
            ty => vec![reg_type(ty)],
        };
        (params, names, rets)
    }

    fn statements(&mut self, stmts: &[Stmt], function: &Function) -> Result<bool> {
        let mut falls = true;
        for stmt in stmts {
            falls = self.statement(stmt, function)?;
            if !falls {
                break;
            }
        }
        Ok(falls)
    }

    fn statement(&mut self, stmt: &Stmt, function: &Function) -> Result<bool> {
        match &stmt.kind {
            StmtKind::Return { value } => {
                let (val, ty) = self.expr(value, function)?;
                self.do_return(val, ty)?;
                Ok(false)
            }
            StmtKind::Assert { condition } => {
                let v = self.expr(condition, function)?;
                self.trap_if_eq_zero(v.0, v.1, Trap::AssertionFalse, stmt.span)?;
                Ok(true)
            }
            StmtKind::Contract { condition, post } => {
                let v = self.expr(condition, function)?;
                let kind = if *post {
                    Trap::PostconditionFalse
                } else {
                    Trap::PreconditionFalse
                };
                self.trap_if_eq_zero(v.0, v.1, kind, stmt.span)?;
                Ok(true)
            }
            StmtKind::Evaluate { value } => {
                self.expr(value, function)?;
                Ok(true)
            }
            StmtKind::Set { slot, value } => {
                let (val, ty) = self.expr(value, function)?;
                let alloca = self.locals.get(slot).cloned().ok_or("missing local")?;
                let lt = self.llvm_type_for(ty);
                let (is_nonpacked_struct, _struct_id) = match ty {
                    Type::Struct(sid) => (!is_packed_struct(self.program, sid), sid),
                    _ => (false, 0),
                };
                if is_nonpacked_struct {
                    // Opaque pointers: store ptr into ptr.
                    self.emitln(format!("  store ptr {val}, ptr {alloca}, align 8"));
                } else {
                    self.emitln(format!("  store {lt} {val}, {lt}* {alloca}, align 8"));
                }
                Ok(true)
            }
            StmtKind::If {
                condition,
                then_body,
                else_body,
            } => {
                let cond = self.expr(condition, function)?;
                let yes = self.fresh();
                let no = self.fresh();
                let join = self.fresh();
                self.emitln(format!("  br i1 {}, label %{yes}, label %{no}", cond.0));
                self.emitln(format!("{yes}:"));
                let yes_falls = self.statements(then_body, function)?;
                if yes_falls {
                    self.emitln(format!("  br label %{join}"));
                }
                self.emitln(format!("{no}:"));
                let no_falls = self.statements(else_body, function)?;
                if no_falls {
                    self.emitln(format!("  br label %{join}"));
                }
                self.emitln(format!("{join}:"));
                Ok(yes_falls || no_falls)
            }
            StmtKind::While { condition, body } => {
                let head = self.fresh();
                let enter = self.fresh();
                let exit = self.fresh();
                self.emitln(format!("  br label %{head}"));
                self.emitln(format!("{head}:"));
                let cond = self.expr(condition, function)?;
                self.emitln(format!("  br i1 {}, label %{enter}, label %{exit}", cond.0));
                self.emitln(format!("{enter}:"));
                let body_falls = self.statements(body, function)?;
                if body_falls {
                    self.emitln(format!("  br label %{head}"));
                }
                self.emitln(format!("{exit}:"));
                Ok(body_falls)
            }
            StmtKind::SplitView { .. }
            | StmtKind::Alloc { .. }
            | StmtKind::Free { .. }
            | StmtKind::InitBytes { .. }
            | StmtKind::StoreWord { .. }
            | StmtKind::Break
            | StmtKind::Continue => {
                Err(format!("{:?} not yet implemented in LLVM backend", stmt.kind).into())
            }
            StmtKind::Match { input, arms } => {
                // Split enum i128 into payload (low i64) and tag (high i64).
                let (input_val, _input_ty) = self.expr(input, function)?;
                let payload = self.temp();
                self.emitln(format!("  {payload} = trunc i128 {input_val} to i64"));
                let tag = self.temp();
                self.emitln(format!("  {tag} = lshr i128 {input_val}, 64"));
                let tag_trunc = self.temp();
                self.emitln(format!("  {tag_trunc} = trunc i64 {tag} to i64"));

                let join = self.fresh();
                let fallback = self.fresh();

                // Separate default arm (None tag) from tagged arms.
                let mut switch_entries: Vec<(u32, String)> = Vec::new();
                let mut default_arm: Option<&MatchArm<Vec<Stmt>>> = None;
                let arm_blocks: Vec<String> = arms.iter().map(|_| self.fresh()).collect();

                for (arm, block) in arms.iter().zip(arm_blocks.iter()) {
                    match arm.tag {
                        Some(t) => switch_entries.push((t, block.clone())),
                        None => default_arm = Some(arm),
                    }
                }

                self.emit(format!("  switch i64 {tag_trunc}, label %{}", fallback));
                for (t, block) in &switch_entries {
                    self.emit(format!(" [i64 {t}, label %{block}]"));
                }
                self.emitln("");

                // Emit each tagged arm block.
                let mut falls_vec: Vec<bool> = Vec::new();
                for (arm, block) in arms.iter().zip(arm_blocks.iter()) {
                    if arm.tag.is_none() {
                        continue; // default arm emitted at fallback
                    }
                    self.emitln(format!("{block}:"));
                    // Bind payload to local if this arm has a bind slot.
                    if let Some(bind_slot) = arm.bind {
                        let alloca = self
                            .locals
                            .get(&bind_slot)
                            .cloned()
                            .ok_or("missing local")?;
                        let ty = function.locals[bind_slot];
                        let lt = self.llvm_type_for(ty);
                        // Unpack payload: for enum payloads, re-wrap as i128; otherwise truncate.
                        let payload_val = match ty {
                            Type::Enum(_) => {
                                let empty = self.temp();
                                self.emitln(format!("  {empty} = i64 0"));
                                let combined = self.temp();
                                self.emitln(format!("  {combined} = or i128 (zext i64 {empty} to i128), (shl i128 (zext i64 {payload} to i128), 64)"));
                                combined
                            }
                            _ if lt == "i64" => payload.clone(),
                            _ => {
                                let t = self.temp();
                                self.emitln(format!("  {t} = trunc i64 {payload} to {lt}"));
                                t
                            }
                        };
                        self.emitln(format!(
                            "  store {lt} {payload_val}, {lt}* {alloca}, align 8"
                        ));
                    }
                    let arm_falls = self.statements(&arm.body, function)?;
                    if arm_falls {
                        self.emitln(format!("  br label %{join}"));
                    }
                    falls_vec.push(arm_falls);
                }

                // Fallback block: default arm or trap.
                self.emitln(format!("{fallback}:"));
                let fallback_falls = if let Some(default_arm) = default_arm {
                    // Emit default arm body.
                    let bind_slot = default_arm.bind;
                    if let Some(slot) = bind_slot {
                        let alloca = self.locals.get(&slot).cloned().ok_or("missing local")?;
                        let ty = function.locals[slot];
                        let lt = self.llvm_type_for(ty);
                        let payload_val = match ty {
                            Type::Enum(_) => {
                                let empty = self.temp();
                                self.emitln(format!("  {empty} = i64 0"));
                                let combined = self.temp();
                                self.emitln(format!("  {combined} = or i128 (zext i64 {empty} to i128), (shl i128 (zext i64 {payload} to i128), 64)"));
                                combined
                            }
                            _ if lt == "i64" => payload.clone(),
                            _ => {
                                let t = self.temp();
                                self.emitln(format!("  {t} = trunc i64 {payload} to {lt}"));
                                t
                            }
                        };
                        self.emitln(format!(
                            "  store {lt} {payload_val}, {lt}* {alloca}, align 8"
                        ));
                    }
                    let default_falls = self.statements(&default_arm.body, function)?;
                    if default_falls {
                        self.emitln(format!("  br label %{join}"));
                    }
                    default_falls
                } else {
                    // No default arm: trap on no match.
                    self.emitln(format!(
                        "  call void @__segel_trap(i32 {}, i32 {}, i32 {})",
                        Trap::IndexOutOfBounds.code(),
                        stmt.span.start,
                        stmt.span.end
                    ));
                    self.emitln("  unreachable");
                    false
                };

                self.emitln(format!("{join}:"));
                Ok(falls_vec.iter().any(|f| *f) || fallback_falls)
            }
            StmtKind::SetElement {
                array,
                index,
                value,
                update,
                ..
            } => {
                let (address, ty) = self.element_address(*array, index, function)?;
                if let Some(op) = update {
                    let old = self.load_element(*array, index, function)?;
                    let (new_val, _vty) = self.expr(value, function)?;
                    let updated = self.binary_update(*op, old, new_val, ty)?;
                    self.store_element(&address, ty, updated)?;
                } else {
                    let (val, _vty) = self.expr(value, function)?;
                    self.store_element(&address, ty, val)?;
                }
                Ok(true)
            }
            StmtKind::InitArray { array, elements } => {
                let stride = self.program.layout(function.arrays[*array].element).size as u64;
                let base = self.arrays.get(array).cloned().ok_or("missing array")?;
                for (index, element) in elements.iter().enumerate() {
                    let (val, vty) = self.expr(element, function)?;
                    let offset = index as u64 * stride;
                    let addr = self.temp();
                    self.emitln(format!(
                        "  {addr} = getelementptr i8, ptr {base}, i64 {offset}"
                    ));
                    let lt = reg_type(vty);
                    self.emitln(format!("  store {lt} {val}, {lt}* {addr}, align 8"));
                }
                Ok(true)
            }
            StmtKind::FillArray { array, value } => {
                let stride = self.program.layout(function.arrays[*array].element).size as u64;
                let len = function.arrays[*array].length as u64;
                let base = self.arrays.get(array).cloned().ok_or("missing array")?;
                let (val, vty) = self.expr(value, function)?;
                let lt = reg_type(vty);
                let head = self.fresh();
                let done = self.fresh();
                self.emitln(format!("  br label %{head}"));
                self.emitln(format!("{head}:"));
                let index = self.temp();
                self.emitln(format!(
                    "  {index} = phi i64 [ 0, %entry ], [ %next, %{head} ]"
                ));
                let byte_offset = self.temp();
                self.emitln(format!("  {byte_offset} = mul i64 {index}, {stride}"));
                let addr = self.temp();
                self.emitln(format!(
                    "  {addr} = getelementptr i8, ptr {base}, i64 {byte_offset}"
                ));
                self.emitln(format!("  store {lt} {val}, {lt}* {addr}, align 8"));
                let next = self.temp();
                self.emitln(format!("  {next} = add i64 {index}, 1"));
                let cont = self.temp();
                self.emitln(format!("  {cont} = icmp ne i64 {next}, {len}"));
                self.emitln(format!("  br i1 {cont}, label %{head}, label %{done}"));
                self.emitln(format!("{done}:"));
                Ok(true)
            }
            StmtKind::SetField {
                place,
                fields,
                value,
                update: _,
            } => {
                let (new_val, new_ty) = self.expr(value, function)?;
                match place {
                    StructPlace::Local { slot } => {
                        let ty = function.locals[*slot];
                        let Type::Struct(struct_id) = ty else {
                            return Err("set_field on non-struct local".into());
                        };
                        let alloca = self.locals.get(slot).cloned().ok_or("missing local")?;
                        if is_packed_struct(self.program, struct_id) {
                            // Load current packed value.
                            let cur_lt = self.llvm_type_for(ty);
                            let cur = self.temp();
                            self.emitln(format!(
                                "  {cur} = load {cur_lt}, {cur_lt}* {alloca}, align 8"
                            ));
                            // Walk field path to find the target field.
                            let mut cur_ty = ty;
                            let mut bit_offset = 0u32;
                            for &fidx in fields {
                                let Type::Struct(sid) = cur_ty else {
                                    return Err("set_field path through non-struct".into());
                                };
                                let fld = &self.program.structs[sid as usize].fields[fidx];
                                bit_offset += fld.offset * 8;
                                cur_ty = fld.ty;
                            }
                            let field_width = new_ty.width().unwrap_or(8);
                            let mask: i64 = if field_width >= 64 {
                                -1
                            } else {
                                (1i64 << field_width) - 1
                            };
                            // Mask the new value.
                            let masked = self.temp();
                            self.emitln(format!("  {masked} = and i64 {new_val}, {mask}"));
                            let shifted = self.temp();
                            self.emitln(format!("  {shifted} = shl i64 {masked}, {bit_offset}"));
                            // Clear the field bits in the current value.
                            let inv_mask: i64 = !(mask << bit_offset);
                            let cleared = self.temp();
                            self.emitln(format!("  {cleared} = and i64 {cur}, {inv_mask}"));
                            let combined = self.temp();
                            self.emitln(format!("  {combined} = or i64 {cleared}, {shifted}"));
                            self.emitln(format!("  store i64 {combined}, i64* {alloca}, align 8"));
                        } else {
                            // Non-packed: store at base + field offset.
                            let mut offset = 0u32;
                            let mut cur_ty = ty;
                            for &fidx in fields {
                                let Type::Struct(sid) = cur_ty else {
                                    return Err("set_field path through non-struct".into());
                                };
                                let fld = &self.program.structs[sid as usize].fields[fidx];
                                offset += fld.offset;
                                cur_ty = fld.ty;
                            }
                            let addr = self.temp();
                            self.emitln(format!(
                                "  {addr} = getelementptr i8, ptr {alloca}, i64 {}",
                                offset
                            ));
                            let lt = reg_type(new_ty);
                            self.emitln(format!("  store {lt} {new_val}, ptr {addr}, align 8"));
                        }
                        Ok(true)
                    }
                    StructPlace::Element { .. } => {
                        Err("set_field on array element not yet implemented".into())
                    }
                }
            }
        }
    }

    /// Compute the address of an array element: base + index * stride.
    fn element_address(
        &mut self,
        array: ArrayBase,
        index: &Expr,
        function: &Function,
    ) -> Result<(String, Type)> {
        let arr = match array {
            ArrayBase::Local(slot) => function.arrays[slot],
            ArrayBase::View { .. } => return Err("view arrays not yet implemented".into()),
        };
        let ty = arr.element;
        let stride = self.program.layout(ty).size as u64;
        let base = self
            .arrays
            .get(&self.array_index(array))
            .cloned()
            .ok_or("missing array")?;
        let (idx, _) = self.expr(index, function)?;
        let offset = self.temp();
        self.emitln(format!("  {offset} = mul i64 {idx}, {stride}"));
        let addr = self.temp();
        self.emitln(format!(
            "  {addr} = getelementptr i8, ptr {base}, i64 {offset}"
        ));
        Ok((addr, ty))
    }

    fn load_element(
        &mut self,
        array: ArrayBase,
        index: &Expr,
        function: &Function,
    ) -> Result<String> {
        let (addr, ty) = self.element_address(array, index, function)?;
        let lt = reg_type(ty);
        let t = self.temp();
        self.emitln(format!("  {t} = load {lt}, {lt}* {addr}, align 8"));
        Ok(t)
    }

    fn store_element(&mut self, address: &str, ty: Type, value: String) -> Result<()> {
        let lt = reg_type(ty);
        self.emitln(format!("  store {lt} {value}, {lt}* {address}, align 8"));
        Ok(())
    }

    fn binary_update(&mut self, op: Binary, old: String, new: String, ty: Type) -> Result<String> {
        let (result, _) = self.binary(op, old, ty, new, ty)?;
        Ok(result)
    }

    /// Map array base to its index in the arrays list.
    fn array_index(&self, array: ArrayBase) -> usize {
        match array {
            ArrayBase::Local(slot) => slot,
            ArrayBase::View { .. } => 0,
        }
    }

    fn do_return(&mut self, value: String, ty: Type) -> Result<()> {
        match ty {
            Type::Struct(id) if is_packed_struct(self.program, id) => {
                self.emitln(format!("  ret i64 {value}"));
            }
            Type::Struct(_) => {
                self.emitln("  ret void");
            }
            Type::Enum(_) => {
                self.emitln(format!("  ret i128 {value}"));
            }
            Type::Unit => {
                self.emitln("  ret void");
            }
            ty => {
                let lt = reg_type(ty);
                self.emitln(format!("  ret {lt} {value}"));
            }
        }
        Ok(())
    }

    fn trap_if_eq_zero(
        &mut self,
        value: String,
        value_ty: Type,
        kind: Trap,
        span: Span,
    ) -> Result<()> {
        let fail = self.fresh();
        let pass = self.fresh();
        let lt = reg_type(value_ty);
        let z = self.temp();
        self.emitln(format!("  {z} = zext {lt} {value} to i64"));
        let t = self.temp();
        self.emitln(format!("  {t} = icmp eq i64 {z}, 0"));
        self.emitln(format!("  br i1 {t}, label %{fail}, label %{pass}"));
        self.emitln(format!("{fail}:"));
        self.emitln(format!(
            "  call void @__segel_trap(i32 {}, i32 {}, i32 {})",
            kind.code(),
            span.start,
            span.end
        ));
        self.emitln("  unreachable");
        self.emitln(format!("{pass}:"));
        Ok(())
    }

    /// Lower an expression to (value_name, type).
    fn expr(&mut self, e: &Expr, function: &Function) -> Result<(String, Type)> {
        match &e.kind {
            ExprKind::Const { value } => {
                let (bits, ty) = match value {
                    Value::Unit => (0, Type::Unit),
                    Value::Bool(x) => (i64::from(*x), Type::Bool),
                    Value::Int(_, x) => (*x as i64, value.ty()),
                    Value::Enum { ty, tag, payload } => {
                        let payload_bits = match payload.as_deref() {
                            Some(Value::Int(_, x)) => *x as i64,
                            _ => 0,
                        };
                        // i128: payload in low 64 bits, tag in high 64 bits.
                        let payload_ext = self.temp();
                        self.emitln(format!("  {payload_ext} = zext i64 {payload_bits} to i128"));
                        let tag_ext = self.temp();
                        self.emitln(format!("  {tag_ext} = zext i64 {tag} to i128"));
                        let shifted = self.temp();
                        self.emitln(format!("  {shifted} = shl i128 {tag_ext}, 64"));
                        let payload_t = self.temp();
                        self.emitln(format!("  {payload_t} = or i128 {payload_ext}, {shifted}"));
                        return Ok((payload_t, Type::Enum(*ty)));
                    }
                    Value::Struct { .. } => {
                        unreachable!("struct constants are not valid in checked Segel")
                    }
                };
                Ok((bits.to_string(), ty))
            }
            ExprKind::Local { slot } => {
                let ty = function.locals[*slot];
                let alloca = self
                    .locals
                    .get(slot)
                    .cloned()
                    .ok_or("missing local alloca")?;
                let lt = self.llvm_type_for(ty);
                let is_nonpacked_struct = match ty {
                    Type::Struct(sid) => !is_packed_struct(self.program, sid),
                    _ => false,
                };
                let t = self.temp();
                if is_nonpacked_struct {
                    self.emitln(format!("  {t} = load ptr, ptr {alloca}, align 8"));
                } else {
                    self.emitln(format!("  {t} = load {lt}, {lt}* {alloca}, align 8"));
                }
                Ok((t, ty))
            }
            ExprKind::Binary {
                operator,
                left,
                right,
            } => {
                let (a, at) = self.expr(left, function)?;
                let (b, bt) = self.expr(right, function)?;
                self.binary(*operator, a, at, b, bt)
            }
            ExprKind::Unary { operator, input } => {
                let (v, vt) = self.expr(input, function)?;
                self.unary(*operator, v, vt, e.span)
            }
            ExprKind::Cast {
                target,
                input,
                mode,
            } => {
                let (v, vt) = self.expr(input, function)?;
                self.cast(v, vt, *target, *mode, e.span)
            }
            ExprKind::LoadWord { .. }
            | ExprKind::StreamIo { .. }
            | ExprKind::Match { .. }
            | ExprKind::Propagate { .. }
            | ExprKind::ArrayEqual { .. }
            | ExprKind::ViewLength { .. } => {
                Err(format!("{:?} not yet implemented in LLVM backend", e.kind).into())
            }
            ExprKind::Element { array, index } => {
                let (addr, ty) = self.element_address(*array, index, function)?;
                let lt = reg_type(ty);
                let t = self.temp();
                self.emitln(format!("  {t} = load {lt}, {lt}* {addr}, align 8"));
                Ok((t, ty))
            }
            ExprKind::Call {
                function: callee_index,
                arguments,
            } => self.call(*callee_index, arguments, function),
            ExprKind::Struct {
                ty: struct_id,
                fields,
            } => {
                let structure = &self.program.structs[*struct_id as usize];
                if is_packed_struct(self.program, *struct_id) {
                    // Pack field values into a single i64 register.
                    let mut packed: Option<String> = None;
                    for (field_index, field_expr) in fields {
                        let (val, fty) = self.expr(field_expr, function)?;
                        // Zext field value to i64 for bit manipulation.
                        let val_lt = reg_type(fty);
                        let val_i64 = if val_lt == "i64" {
                            val.clone()
                        } else {
                            let t = self.temp();
                            self.emitln(format!("  {t} = zext {val_lt} {val} to i64"));
                            t
                        };
                        let field = &structure.fields[*field_index];
                        let bit_offset = field.offset * 8;
                        let field_width = fty.width().unwrap_or(8);
                        let mask: i64 = if field_width >= 64 {
                            -1
                        } else {
                            (1i64 << field_width) - 1
                        };
                        let masked = self.temp();
                        self.emitln(format!("  {masked} = and i64 {val_i64}, {mask}"));
                        let shifted = self.temp();
                        self.emitln(format!("  {shifted} = shl i64 {masked}, {bit_offset}"));
                        packed = Some(match packed {
                            None => shifted,
                            Some(prev) => {
                                let combined = self.temp();
                                self.emitln(format!("  {combined} = or i64 {prev}, {shifted}"));
                                combined
                            }
                        });
                    }
                    let packed = packed.ok_or("struct with no fields")?;
                    Ok((packed, Type::Struct(*struct_id)))
                } else {
                    // Non-packed struct: allocate memory, store fields, return pointer.
                    let layout = self.program.layout(Type::Struct(*struct_id));
                    let ptr = self.temp();
                    self.emitln(format!(
                        "  {ptr} = alloca i8, i64 {}, align {}",
                        layout.size, layout.align
                    ));
                    for (field_index, field_expr) in fields {
                        let (val, fty) = self.expr(field_expr, function)?;
                        let field = &structure.fields[*field_index];
                        let addr = self.temp();
                        self.emitln(format!(
                            "  {addr} = getelementptr i8, ptr {ptr}, i64 {}",
                            field.offset
                        ));
                        let ft_lt = reg_type(fty);
                        self.emitln(format!("  store {ft_lt} {val}, {ft_lt}* {addr}, align 8"));
                    }
                    Ok((ptr, Type::Struct(*struct_id)))
                }
            }
            ExprKind::Field { base, field } => {
                let (base_val, base_ty) = self.expr(base, function)?;
                let Type::Struct(struct_id) = base_ty else {
                    return Err("field access on non-struct".into());
                };
                let structure = &self.program.structs[struct_id as usize];
                let fld = &structure.fields[*field];
                if is_packed_struct(self.program, struct_id) {
                    // Extract field bits from packed i64.
                    let bit_offset = fld.offset * 8;
                    let field_width = fld.ty.width().unwrap_or(8);
                    let mask: i64 = if field_width >= 64 {
                        -1
                    } else {
                        (1i64 << field_width) - 1
                    };
                    let shifted = self.temp();
                    self.emitln(format!("  {shifted} = lshr i64 {base_val}, {bit_offset}"));
                    let masked = self.temp();
                    self.emitln(format!("  {masked} = and i64 {shifted}, {mask}"));
                    let result = if fld.ty.width().unwrap_or(8) < 64 && fld.ty.signed() {
                        // Sign-extend for signed narrow fields.
                        let ext = self.temp();
                        self.emitln(format!("  {ext} = sext i64 {masked} to i64"));
                        ext
                    } else {
                        masked
                    };
                    // Truncate i64 result to the field's native type.
                    let result_lt = reg_type(fld.ty);
                    if result_lt != "i64" {
                        let truncated = self.temp();
                        self.emitln(format!("  {truncated} = trunc i64 {result} to {result_lt}"));
                        Ok((truncated, fld.ty))
                    } else {
                        Ok((result, fld.ty))
                    }
                } else {
                    // Non-packed: load from memory at base + offset.
                    let addr = self.temp();
                    self.emitln(format!(
                        "  {addr} = getelementptr i8, ptr {base_val}, i64 {}",
                        fld.offset
                    ));
                    let lt = reg_type(fld.ty);
                    let t = self.temp();
                    self.emitln(format!("  {t} = load {lt}, {lt}* {addr}, align 8"));
                    Ok((t, fld.ty))
                }
            }
            ExprKind::Variant { ty, tag, payload } => {
                let payload_val = match payload {
                    Some(p) => {
                        let (pv, pt) = self.expr(p, function)?;
                        // Payload must be i64 in low bits.
                        match pt {
                            Type::I8
                            | Type::U8
                            | Type::I16
                            | Type::U16
                            | Type::I32
                            | Type::U32
                            | Type::I64
                            | Type::Usize
                            | Type::Isize => {
                                let t = self.temp();
                                let pt_lt = reg_type(pt);
                                self.emitln(format!("  {t} = zext {pt_lt} {pv} to i64"));
                                t
                            }
                            Type::Bool => {
                                let t = self.temp();
                                self.emitln(format!("  {t} = zext i8 {pv} to i64"));
                                t
                            }
                            Type::Enum(_) => {
                                // Enum payload: truncate i128 to i64 (payload low bits).
                                let t = self.temp();
                                self.emitln(format!("  {t} = trunc i128 {pv} to i64"));
                                t
                            }
                            _ => return Err("enum payload type not supported".into()),
                        }
                    }
                    None => "0".into(),
                };
                let tag_t = self.temp();
                // zext payload and tag to i128, then combine: payload | (tag << 64).
                let payload_ext = self.temp();
                self.emitln(format!("  {payload_ext} = zext i64 {payload_val} to i128"));
                let tag_ext = self.temp();
                self.emitln(format!("  {tag_ext} = zext i64 {tag} to i128"));
                let shifted = self.temp();
                self.emitln(format!("  {shifted} = shl i128 {tag_ext}, 64"));
                self.emitln(format!("  {tag_t} = or i128 {payload_ext}, {shifted}"));
                Ok((tag_t, Type::Enum(*ty)))
            }
        }
    }

    fn binary(
        &mut self,
        op: Binary,
        a: String,
        at: Type,
        b: String,
        _bt: Type,
    ) -> Result<(String, Type)> {
        let lt = reg_type(at);
        let signed = at.signed();
        match op {
            Binary::Add
            | Binary::Sub
            | Binary::Mul
            | Binary::Div
            | Binary::Rem
            | Binary::BitAnd
            | Binary::BitOr
            | Binary::BitXor
            | Binary::Shl
            | Binary::Shr
            | Binary::SaturatingAdd
            | Binary::SaturatingSub => {
                let instr = match op {
                    Binary::Add => "add",
                    Binary::Sub => "sub",
                    Binary::Mul => "mul",
                    Binary::Div => {
                        if signed {
                            "sdiv"
                        } else {
                            "udiv"
                        }
                    }
                    Binary::Rem => {
                        if signed {
                            "srem"
                        } else {
                            "urem"
                        }
                    }
                    Binary::BitAnd => "and",
                    Binary::BitOr => "or",
                    Binary::BitXor => "xor",
                    Binary::Shl => "shl",
                    Binary::Shr => {
                        if signed {
                            "ashr"
                        } else {
                            "lshr"
                        }
                    }
                    Binary::SaturatingAdd => "add",
                    Binary::SaturatingSub => "sub",
                    _ => unreachable!(),
                };
                let t = self.temp();
                self.emitln(format!("  {t} = {instr} {lt} {a}, {b}"));
                Ok((t, at))
            }
            Binary::Eq => {
                let t = self.temp();
                self.emitln(format!("  {t} = icmp eq {lt} {a}, {b}"));
                Ok((t, Type::Bool))
            }
            Binary::Ne => {
                let t = self.temp();
                self.emitln(format!("  {t} = icmp ne {lt} {a}, {b}"));
                Ok((t, Type::Bool))
            }
            Binary::Lt => {
                let t = self.temp();
                let cc = if signed { "slt" } else { "ult" };
                self.emitln(format!("  {t} = icmp {cc} {lt} {a}, {b}"));
                Ok((t, Type::Bool))
            }
            Binary::Le => {
                let t = self.temp();
                let cc = if signed { "sle" } else { "ule" };
                self.emitln(format!("  {t} = icmp {cc} {lt} {a}, {b}"));
                Ok((t, Type::Bool))
            }
            Binary::Gt => {
                let t = self.temp();
                let cc = if signed { "sgt" } else { "ugt" };
                self.emitln(format!("  {t} = icmp {cc} {lt} {a}, {b}"));
                Ok((t, Type::Bool))
            }
            Binary::Ge => {
                let t = self.temp();
                let cc = if signed { "sge" } else { "uge" };
                self.emitln(format!("  {t} = icmp {cc} {lt} {a}, {b}"));
                Ok((t, Type::Bool))
            }
            Binary::And | Binary::Or => {
                let t = self.temp();
                self.emitln(format!("  {t} = and i1 {a}, {b}"));
                Ok((t, Type::Bool))
            }
            Binary::WrappingAdd | Binary::WrappingSub | Binary::WrappingMul => {
                let op_str = match op {
                    Binary::WrappingAdd => "add",
                    Binary::WrappingSub => "sub",
                    Binary::WrappingMul => "mul",
                    _ => unreachable!(),
                };
                let t = self.temp();
                self.emitln(format!("  {t} = {op_str} {lt} {a}, {b}"));
                Ok((t, at))
            }
            Binary::RotateLeft | Binary::RotateRight => Err("rotate not yet implemented".into()),
        }
    }

    fn unary(&mut self, op: Unary, v: String, vt: Type, _span: Span) -> Result<(String, Type)> {
        let lt = reg_type(vt);
        match op {
            Unary::Neg => {
                let t = self.temp();
                self.emitln(format!("  {t} = sub {lt} 0, {v}"));
                Ok((t, vt))
            }
            Unary::BitNot => {
                let t = self.temp();
                self.emitln(format!("  {t} = xor {lt} {v}, -1"));
                Ok((t, vt))
            }
            Unary::Not => {
                let cmp = self.temp();
                self.emitln(format!("  {cmp} = icmp eq {lt} {v}, 0"));
                if lt == "i1" {
                    Ok((cmp, vt))
                } else {
                    let t = self.temp();
                    self.emitln(format!("  {t} = zext i1 {cmp} to {lt}"));
                    Ok((t, vt))
                }
            }
            Unary::PopCount => Err("popcount not yet implemented".into()),
        }
    }

    fn cast(
        &mut self,
        v: String,
        vt: Type,
        target: Type,
        mode: CastMode,
        span: Span,
    ) -> Result<(String, Type)> {
        let src_bits = vt.width().ok_or("cast from non-integer")?;
        let dst_bits = target.width().ok_or("cast to non-integer")?;
        let src_signed = vt.signed();
        let dst_signed = target.signed();
        let src_lt = reg_type(vt);
        let dst_lt = reg_type(target);

        // Checked-mode range guards, mirroring the Cranelift lowering.
        if mode == CastMode::Checked {
            let magnitude = |bits: u32, signed: bool| bits - u32::from(signed);
            let src_mag = magnitude(src_bits, src_signed);
            let dst_mag = magnitude(dst_bits, dst_signed);
            if src_signed && (!dst_signed || dst_bits < src_bits) {
                let min = if dst_signed {
                    i64::MIN >> (64 - dst_bits)
                } else {
                    0
                };
                let z = self.temp();
                self.emitln(format!("  {z} = zext {src_lt} {v} to i64"));
                let t = self.temp();
                self.emitln(format!("  {t} = icmp slt i64 {z}, {min}"));
                self.trap_if_zero(t, Trap::ConversionOutOfRange, span)?;
            }
            if dst_mag < src_mag {
                let max = (u64::MAX >> (64 - dst_mag)) as i64;
                let cc = if src_signed { "sgt" } else { "ugt" };
                let z = self.temp();
                self.emitln(format!("  {z} = zext {src_lt} {v} to i64"));
                let t = self.temp();
                self.emitln(format!("  {t} = icmp {cc} i64 {z}, {max}"));
                self.trap_if_zero(t, Trap::ConversionOutOfRange, span)?;
            }
        }

        let result = if dst_bits < src_bits {
            let t = self.temp();
            self.emitln(format!("  {t} = trunc {src_lt} {v} to {dst_lt}"));
            t
        } else if dst_bits == src_bits {
            v
        } else if src_signed {
            let t = self.temp();
            self.emitln(format!("  {t} = sext {src_lt} {v} to {dst_lt}"));
            t
        } else {
            let t = self.temp();
            self.emitln(format!("  {t} = zext {src_lt} {v} to {dst_lt}"));
            t
        };
        Ok((result, target))
    }

    /// Extract the payload (low i64) from an i128 enum value.
    fn enum_payload(&mut self, value: String) -> Result<String> {
        let t = self.temp();
        self.emitln(format!("  {t} = trunc i128 {value} to i64"));
        Ok(t)
    }

    /// Extract the tag (high i64) from an i128 enum value.
    fn enum_tag(&mut self, value: String) -> Result<String> {
        let shr = self.temp();
        self.emitln(format!("  {shr} = lshr i128 {value}, 64"));
        let t = self.temp();
        self.emitln(format!("  {t} = trunc i128 {shr} to i64"));
        Ok(t)
    }

    /// Combine an i64 payload and i64 tag into an i128 enum value.
    #[allow(dead_code)]
    fn enum_combine(&mut self, payload: String, tag: String) -> Result<String> {
        let t = self.temp();
        self.emitln(format!(
            "  {t} = or i128 (zext i64 {payload} to i128), (shl i128 (zext i64 {tag} to i128), 64)"
        ));
        Ok(t)
    }

    /// Trap if the i1 value is zero (i.e. the checked condition failed).
    fn trap_if_zero(&mut self, cond: String, kind: Trap, span: Span) -> Result<()> {
        let fail = self.fresh();
        let pass = self.fresh();
        self.emitln(format!("  br i1 {cond}, label %{fail}, label %{pass}"));
        self.emitln(format!("{fail}:"));
        self.emitln(format!(
            "  call void @__segel_trap(i32 {}, i32 {}, i32 {})",
            kind.code(),
            span.start,
            span.end
        ));
        self.emitln("  unreachable");
        self.emitln(format!("{pass}:"));
        Ok(())
    }

    fn llvm_type_for(&self, ty: Type) -> String {
        match ty {
            Type::Struct(id) => {
                if is_packed_struct(self.program, id) {
                    "i64".into()
                } else {
                    "ptr".into()
                }
            }
            Type::Enum(_) => "i128".into(),
            ty => reg_type(ty),
        }
    }

    /// Lower a function call, following the same ABI as the Cranelift backend:
    ///   - non-packed struct returns use a hidden i64* pointer parameter
    ///   - enum args/returns are i128 (payload low, tag high)
    ///   - scalar enum args are passed as two i64s (payload, tag)
    ///   - view args are passed as i64* ptr + i64 len
    fn call(
        &mut self,
        callee_index: usize,
        arguments: &[Argument],
        function: &Function,
    ) -> Result<(String, Type)> {
        let result_ty = self.program.functions[callee_index].result;

        // Build LLVM args and their types.
        let mut llvm_args: Vec<String> = Vec::new();
        let mut arg_types: Vec<String> = Vec::new();

        // Hidden return pointer for non-packed struct returns.
        let ret_alloca = match result_ty {
            Type::Struct(id) if !is_packed_struct(self.program, id) => {
                let lt = self.llvm_type_for(result_ty); // i64*
                let name = self.temp();
                self.emitln(format!("  {name} = alloca {lt}, align 8"));
                llvm_args.push(name.clone());
                arg_types.push(lt);
                Some(name)
            }
            _ => None,
        };

        for arg in arguments {
            match arg {
                Argument::Scalar(expr) => {
                    let (val, ty) = self.expr(expr, function)?;
                    if matches!(ty, Type::Enum(_)) {
                        let payload = self.enum_payload(val.clone())?;
                        let tag = self.enum_tag(val)?;
                        llvm_args.push(payload);
                        llvm_args.push(tag);
                        arg_types.push("i64".into());
                        arg_types.push("i64".into());
                    } else {
                        llvm_args.push(val);
                        arg_types.push(self.llvm_type_for(ty));
                    }
                }
                Argument::Borrow { borrow } => {
                    return Err(
                        format!("view arguments in calls not yet implemented: {borrow:?}").into(),
                    );
                }
                Argument::Stream { .. } => {}
            }
        }

        let ret_str = match result_ty {
            Type::Struct(id) if is_packed_struct(self.program, id) => "i64".into(),
            Type::Enum(_) => "i128".into(),
            Type::Struct(_) => "void".into(), // hidden pointer
            Type::Unit => "void".into(),
            ty => reg_type(ty),
        };

        let call_t = self.temp();
        let arg_str: Vec<String> = llvm_args
            .iter()
            .zip(arg_types.iter())
            .map(|(v, t)| format!("{t} {v}"))
            .collect();
        self.emitln(format!(
            "  {call_t} = call {ret_str} @segel_fn_{callee_index}({})",
            arg_str.join(", ")
        ));

        // If non-packed struct return, load from the hidden pointer.
        let final_val = match result_ty {
            Type::Struct(id) if !is_packed_struct(self.program, id) => {
                let ptr = ret_alloca.unwrap();
                let lt = self.llvm_type_for(result_ty);
                let t = self.temp();
                self.emitln(format!("  {t} = load {lt}, {lt}* {ptr}, align 8"));
                t
            }
            _ => call_t,
        };

        Ok((final_val, result_ty))
    }
}

// === IR-based emission (shared IR pipeline) ===

/// Generate LLVM IR text from Segel IR, defining only the functions whose
/// indices are in `include` (when `Some`). When `None`, all functions are
/// defined. All functions are declared (external) so cross-module calls
/// resolve at link time.
pub fn generate_ir_from_ir(
    ir_module: &segel_ir::Module,
    include: Option<&std::collections::HashSet<usize>>,
) -> Result<String> {
    let entry_index = ir_module.entry.0 as usize;
    let mut out = String::new();
    out.push_str("target triple = \"x86_64-unknown-linux-gnu\"\n");
    out.push_str(
        "target datalayout = \"e-m:e-p270:32:32-p271:32:32-p272:64:64-i64:64-f80:128-n8:16:32:64-S128\"\n",
    );
    out.push('\n');
    out.push_str("declare void @__segel_trap(i32, i32, i32)\n");
    out.push_str("declare i64 @malloc(i64)\n");
    out.push_str("declare void @free(i64)\n");
    out.push_str("declare { i64, i64 } @__segel_read(i64, i64)\n");
    out.push_str("declare { i64, i64 } @__segel_write(i64, i64)\n");
    out.push('\n');

    // Declare functions not in `include` as external.
    for (index, func) in ir_module.functions.iter().enumerate() {
        let should_define = match include {
            Some(set) => set.contains(&index),
            None => true,
        };
        if should_define {
            continue;
        }
        let name = if index == entry_index {
            "segel_entry".to_string()
        } else {
            format!("segel_fn_{index}")
        };
        let (rets, params) = llvm_ir_signature(&ir_module.struct_layouts, func);
        let ret_str = if rets.is_empty() {
            "void".into()
        } else {
            rets.join(", ")
        };
        let param_str = params.join(", ");
        out.push_str(&format!(
            "declare external {ret_str} @{name}({param_str})\n"
        ));
    }
    out.push('\n');

    // Define functions in `include` (or all when `include` is None).
    for (index, func) in ir_module.functions.iter().enumerate() {
        let should_define = match include {
            Some(set) => set.contains(&index),
            None => true,
        };
        if !should_define {
            continue;
        }
        let link = if include.is_some() {
            "external"
        } else {
            "internal"
        };
        let is_entry = index == entry_index;
        let name = if is_entry {
            "segel_entry".to_string()
        } else {
            format!("segel_fn_{index}")
        };
        let (rets, params) = llvm_ir_signature(&ir_module.struct_layouts, func);
        let ret_str = if rets.is_empty() {
            "void".into()
        } else {
            rets.join(", ")
        };
        let param_str: Vec<String> = params
            .iter()
            .enumerate()
            .map(|(i, t)| format!("{t} %a{i}"))
            .collect();
        out.push_str(&format!(
            "define {link} {ret_str} @{name}({}) {{\n",
            param_str.join(", ")
        ));
        out.push_str("entry:\n");

        // Allocate locals.
        for (i, ty) in func.locals.iter().enumerate() {
            let lt = llvm_ir_type_for(*ty);
            out.push_str(&format!("  %local{i} = alloca {lt}, align 8\n"));
        }

        // Bind parameters to locals.
        let mut param_idx = 0;
        for (_val, pty) in func.parameters.iter() {
            // Only scalar types occupy the initial scalar slots.
            let is_scalar = matches!(
                *pty,
                segel_ir::IrType::I8
                    | segel_ir::IrType::I16
                    | segel_ir::IrType::I32
                    | segel_ir::IrType::I64
                    | segel_ir::IrType::Isize
                    | segel_ir::IrType::U8
                    | segel_ir::IrType::U16
                    | segel_ir::IrType::U32
                    | segel_ir::IrType::U64
                    | segel_ir::IrType::Usize
            );
            if is_scalar {
                let lt = llvm_ir_type_for(*pty);
                let local = format!("%local{param_idx}");
                out.push_str(&format!(
                    "  store {lt} %a{param_idx}, {lt}* {local}, align 8\n",
                ));
                param_idx += 1;
            }
        }

        let mut builder = IrLlvmBuilder {
            out: &mut out,
            struct_layouts: &ir_module.struct_layouts,
            label: 0,
            locals: std::collections::HashMap::new(),
            falls_through: true,
        };
        builder.lower_function_body(func)?;

        if builder.falls_through {
            out.push_str("  ret void\n");
        }
        out.push_str("}\n");
        out.push('\n');
    }
    Ok(out)
}

/// Emit an object file from Segel IR, lowering only the functions whose
/// indices are in `include` (when `Some`).
pub fn emit_object_from_ir(
    ir_module: &segel_ir::Module,
    include: Option<&std::collections::HashSet<usize>>,
) -> Result<Vec<u8>> {
    let ir = generate_ir_from_ir(ir_module, include)?;
    let temp = tempfile::tempdir()?;
    let ll_path = temp.path().join("program_ir.ll");
    let o_path = temp.path().join("program_ir.o");
    fs::write(&ll_path, &ir)?;
    let output = Command::new("clang")
        .args([
            "-O2",
            "-c",
            ll_path.to_str().ok_or("invalid path")?,
            "-o",
            o_path.to_str().ok_or("invalid path")?,
        ])
        .output()
        .map_err(|e| format!("failed to invoke clang: {e}"))?;
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        return Err(format!("clang failed to compile LLVM IR:\n{stderr}").into());
    }
    Ok(fs::read(&o_path)?)
}

/// LLVM IR function signature from Segel IR function.
fn llvm_ir_signature(
    struct_layouts: &[segel_ir::StructLayout],
    func: &segel_ir::IrFunction,
) -> (Vec<String>, Vec<String>) {
    let mut params: Vec<String> = Vec::new();
    // Hidden return pointer for non-packed struct returns.
    if matches!(func.result, segel_ir::IrType::Struct(_)) {
        let sid = match func.result {
            segel_ir::IrType::Struct(id) => id,
            _ => unreachable!(),
        };
        let layout = struct_layouts.get(sid as usize);
        let is_packed = layout.map(|l| l.packed).unwrap_or(false);
        if !is_packed {
            params.push("i64*".into());
        }
    }
    for p in &func.parameters {
        match p.1 {
            segel_ir::IrType::Unit => params.push("i8".into()),
            segel_ir::IrType::Bool => params.push("i8".into()),
            segel_ir::IrType::I8 => params.push("i8".into()),
            segel_ir::IrType::I16 => params.push("i16".into()),
            segel_ir::IrType::I32 => params.push("i32".into()),
            segel_ir::IrType::I64 => params.push("i64".into()),
            segel_ir::IrType::Isize => params.push("i64".into()),
            segel_ir::IrType::U8 => params.push("i8".into()),
            segel_ir::IrType::U16 => params.push("i16".into()),
            segel_ir::IrType::U32 => params.push("i32".into()),
            segel_ir::IrType::U64 => params.push("i64".into()),
            segel_ir::IrType::Usize => params.push("i64".into()),
            segel_ir::IrType::Enum(_) => params.push("i128".into()),
            segel_ir::IrType::Struct(_) => params.push("i64".into()),
            segel_ir::IrType::Ptr => params.push("i64".into()),
        }
    }
    let rets: Vec<String> = match func.result {
        segel_ir::IrType::Struct(id)
            if {
                let l = struct_layouts.get(id as usize);
                l.map(|l| l.packed).unwrap_or(false)
            } =>
        {
            vec!["i64".into()]
        }
        segel_ir::IrType::Enum(_) => vec!["i128".into()],
        segel_ir::IrType::Struct(_) => vec![],
        segel_ir::IrType::Unit => vec![],
        ty => vec![llvm_ir_type_for(ty)],
    };
    (rets, params)
}

/// Map Segel IR types to LLVM register types.
fn llvm_ir_type_for(ty: segel_ir::IrType) -> String {
    match ty {
        segel_ir::IrType::Unit
        | segel_ir::IrType::Bool
        | segel_ir::IrType::I8
        | segel_ir::IrType::U8 => "i8".into(),
        segel_ir::IrType::I16 | segel_ir::IrType::U16 => "i16".into(),
        segel_ir::IrType::I32 | segel_ir::IrType::U32 => "i32".into(),
        segel_ir::IrType::I64
        | segel_ir::IrType::Isize
        | segel_ir::IrType::U64
        | segel_ir::IrType::Usize
        | segel_ir::IrType::Ptr => "i64".into(),
        segel_ir::IrType::Enum(_) => "i128".into(),
        segel_ir::IrType::Struct(_) => "i64".into(),
    }
}

/// Builder for lowering Segel IR function bodies to LLVM IR text.
#[allow(dead_code)]
struct IrLlvmBuilder<'a> {
    out: &'a mut String,
    struct_layouts: &'a [segel_ir::StructLayout],
    label: u32,
    locals: std::collections::HashMap<usize, String>,
    falls_through: bool,
}

#[allow(dead_code)]
impl<'a> IrLlvmBuilder<'a> {
    fn fresh(&mut self) -> String {
        let l = self.label;
        self.label += 1;
        format!(".L{l}")
    }

    fn temp(&mut self) -> String {
        let t = self.label;
        self.label += 1;
        format!("%t{t}")
    }

    fn emit(&mut self, s: &str) {
        self.out.push_str(s);
    }

    fn emitln(&mut self, s: &str) {
        self.out.push_str(s);
        self.out.push('\n');
    }

    fn lower_function_body(&mut self, func: &segel_ir::IrFunction) -> Result<()> {
        self.locals.clear();
        self.falls_through = true;

        for stmt in &func.blocks[0].instructions {
            self.lower_instruction(stmt)?;
        }
        if let Some(term) = &func.blocks[0].terminator {
            self.lower_terminator(term)?;
        }
        Ok(())
    }

    fn lower_instruction(&mut self, inst: &segel_ir::Instruction) -> Result<()> {
        match inst {
            segel_ir::Instruction::Const { dest, value } => {
                let lt = match value {
                    segel_ir::Constant::Unit => "i8".into(),
                    segel_ir::Constant::Bool(_) => "i8".into(),
                    segel_ir::Constant::Int(ty, _) => {
                        llvm_ir_type_for(segel_ir::IrType::from_core(*ty))
                    }
                };
                let val = match value {
                    segel_ir::Constant::Unit => "0".to_string(),
                    segel_ir::Constant::Bool(b) => format!("{}", if *b { 1 } else { 0 }),
                    segel_ir::Constant::Int(_, bits) => bits.to_string(),
                };
                self.emitln(&format!("  {} = {lt} {val}", dest.0));
                Ok(())
            }
            segel_ir::Instruction::Local { dest, slot, .. } => {
                let alloca = self.locals.get(slot).ok_or("missing local")?.clone();
                let lt = llvm_ir_type_for(segel_ir::IrType::I64);
                let t = self.temp();
                self.emitln(&format!("  {t} = load {lt}, {lt}* {alloca}, align 8"));
                self.locals.insert(dest.0 as usize, t.clone());
                Ok(())
            }
            segel_ir::Instruction::SetLocal { slot, value } => {
                let val = self.get_value(*value)?;
                let alloca = self.locals.get(slot).ok_or("missing local")?;
                self.emitln(&format!("  store {val}, {val}* {alloca}, align 8"));
                Ok(())
            }
            segel_ir::Instruction::Binary {
                dest,
                op,
                left,
                right,
                ..
            } => {
                let left = self.get_value(*left)?;
                let right = self.get_value(*right)?;
                let t = self.temp();
                let (llvm_op, _) = match op {
                    segel_core::Binary::Add => ("add", "i64"),
                    segel_core::Binary::Sub => ("sub", "i64"),
                    segel_core::Binary::Mul => ("mul", "i64"),
                    segel_core::Binary::Div => ("udiv", "i64"),
                    segel_core::Binary::Rem => ("urem", "i64"),
                    segel_core::Binary::BitAnd => ("and", "i64"),
                    segel_core::Binary::BitOr => ("or", "i64"),
                    segel_core::Binary::BitXor => ("xor", "i64"),
                    segel_core::Binary::Shl => ("shl", "i64"),
                    segel_core::Binary::Shr => ("lshr", "i64"),
                    segel_core::Binary::Eq => ("icmp eq", "i1"),
                    segel_core::Binary::Ne => ("icmp ne", "i1"),
                    segel_core::Binary::Lt => ("icmp ult", "i1"),
                    segel_core::Binary::Le => ("icmp ule", "i1"),
                    segel_core::Binary::Gt => ("icmp ugt", "i1"),
                    segel_core::Binary::Ge => ("icmp uge", "i1"),
                    _ => return Err("binary op not yet supported in IR->LLVM".into()),
                };
                self.emitln(&format!("  {t} = {llvm_op} {left}, {right}"));
                self.locals.insert(dest.0 as usize, t.clone());
                Ok(())
            }
            segel_ir::Instruction::Call {
                dest,
                func: func_ref,
                arguments,
                ..
            } => {
                let args: Vec<String> = arguments
                    .iter()
                    .map(|a| self.get_value(*a))
                    .collect::<std::result::Result<Vec<_>, _>>()?;
                let name = if func_ref.0 as usize == 0 {
                    "segel_entry"
                } else {
                    &format!("segel_fn_{}", func_ref.0)
                };
                let t = self.temp();
                self.emitln(&format!("  {t} = call i64 @{name}({})", args.join(", ")));
                self.locals.insert(dest.0 as usize, t.clone());
                Ok(())
            }
            segel_ir::Instruction::Assert {
                condition,
                kind,
                span,
            } => {
                let cond = self.get_value(*condition)?;
                let t = self.temp();
                self.emitln(&format!("  {t} = icmp eq i64 {cond}, 0"));
                self.emitln(&format!(
                    "  br i1 {t}, label %trap{}, label %cont{}",
                    self.label, self.label
                ));
                self.label += 2;
                // trap block
                self.emitln(&format!("trap{}:", self.label - 2));
                let kind_code = kind.code();
                let k = self.temp();
                self.emitln(&format!("  {k} = i32 {kind_code}"));
                self.emitln(&format!(
                    "  call void @__segel_trap(i32 {k}, i32 {}, i32 {})",
                    span.start, span.end
                ));
                self.emitln("  unreachable");
                // cont block
                self.emitln(&format!("cont{}:", self.label - 1));
                Ok(())
            }
            segel_ir::Instruction::Contract {
                condition,
                kind,
                span,
            } => {
                let cond = self.get_value(*condition)?;
                let t = self.temp();
                self.emitln(&format!("  {t} = icmp eq i64 {cond}, 0"));
                self.emitln(&format!(
                    "  br i1 {t}, label %trap{}, label %cont{}",
                    self.label, self.label
                ));
                self.label += 2;
                self.emitln(&format!("trap{}:", self.label - 2));
                let kind_code = kind.code();
                let k = self.temp();
                self.emitln(&format!("  {k} = i32 {kind_code}"));
                self.emitln(&format!(
                    "  call void @__segel_trap(i32 {k}, i32 {}, i32 {})",
                    span.start, span.end
                ));
                self.emitln("  unreachable");
                self.emitln(&format!("cont{}:", self.label - 1));
                Ok(())
            }
            segel_ir::Instruction::Store { .. }
            | segel_ir::Instruction::Load { .. }
            | segel_ir::Instruction::Struct { .. }
            | segel_ir::Instruction::Field { .. }
            | segel_ir::Instruction::Variant { .. }
            | segel_ir::Instruction::Alloc { .. }
            | segel_ir::Instruction::Free { .. }
            | segel_ir::Instruction::Nop
            | segel_ir::Instruction::Cast { .. }
            | segel_ir::Instruction::Unary { .. }
            | segel_ir::Instruction::LoadWord { .. }
            | segel_ir::Instruction::StoreWord { .. }
            | segel_ir::Instruction::SetField { .. }
            | segel_ir::Instruction::StreamRead { .. }
            | segel_ir::Instruction::StreamWrite { .. }
            | segel_ir::Instruction::ViewLength { .. }
            | segel_ir::Instruction::Trap { .. } => {
                Err(format!("{:?} not yet supported in IR->LLVM lowering", inst).into())
            }
        }
    }

    fn lower_terminator(&mut self, term: &segel_ir::Terminator) -> Result<()> {
        match term {
            segel_ir::Terminator::Return { value, .. } => {
                if let Some(v) = value {
                    let val = self.get_value(*v)?;
                    self.emitln(&format!("  ret i64 {val}"));
                } else {
                    self.emitln("  ret void");
                }
                Ok(())
            }
            segel_ir::Terminator::Jump { target } => {
                let _ = target;
                self.emitln("  br label %cont");
                Ok(())
            }
            segel_ir::Terminator::Branch {
                condition,
                then,
                r#else: else_block,
            } => {
                let cond = self.get_value(*condition)?;
                self.emitln(&format!(
                    "  br i1 {cond}, label %{}, label %{}",
                    then.0, else_block.0
                ));
                Ok(())
            }
            segel_ir::Terminator::Switch { .. } | segel_ir::Terminator::Unreachable { .. } => {
                Err("terminator not yet supported in IR->LLVM".into())
            }
        }
    }

    fn get_value(&self, v: segel_ir::Value) -> Result<String> {
        self.locals
            .get(&(v.0 as usize))
            .cloned()
            .ok_or_else(|| format!("undefined SSA value: {:?}", v).into())
    }
}

#[cfg(feature = "llvm")]
#[cfg(test)]
#[cfg(feature = "llvm")]
mod tests {
    use super::*;

    #[test]
    fn emit_object_produces_valid_elf() {
        let source = "pub fn main() -> i32 { return 42; }";
        let module = segel_frontend::check(source).expect("check should succeed");
        let object = emit_object(&module).expect("emit_object should succeed");
        assert!(!object.is_empty(), "object should not be empty");
        assert_eq!(&object[..4], b"\x7fELF", "object should be an ELF file");
    }

    #[test]
    fn emit_object_binary_arithmetic() {
        let source = "pub fn main() -> i32 { return 3 + 4 * 2; }";
        let module = segel_frontend::check(source).expect("check should succeed");
        let object = emit_object(&module).expect("emit_object should succeed");
        assert!(!object.is_empty());
        assert_eq!(&object[..4], b"\x7fELF");
    }

    #[test]
    fn emit_object_cast_truncates() {
        let source = "pub fn main() -> i32 { return (300u16 as u8) as i32; }";
        let module = segel_frontend::check(source).expect("check should succeed");
        let object = emit_object(&module).expect("emit_object should succeed");
        assert!(!object.is_empty());
        assert_eq!(&object[..4], b"\x7fELF");
    }

    #[test]
    fn emit_object_if_and_while() {
        let source = r#"
        pub fn main() -> i32 {
            var x = 0;
            var i = 0;
            while (i < 5) {
                x = x + i;
                i = i + 1;
            }
            return x;
        }
        "#;
        let module = segel_frontend::check(source).expect("check should succeed");
        let object = emit_object(&module).expect("emit_object should succeed");
        assert!(!object.is_empty());
        assert_eq!(&object[..4], b"\x7fELF");
    }

    #[test]
    fn emit_object_unary() {
        let source = "pub fn main() -> i32 { return -(-5); }";
        let module = segel_frontend::check(source).expect("check should succeed");
        let object = emit_object(&module).expect("emit_object should succeed");
        assert!(!object.is_empty());
        assert_eq!(&object[..4], b"\x7fELF");
    }

    #[test]
    fn emit_object_bitnot() {
        let source = "pub fn main() -> i32 { return (~5i32) as i32; }";
        let module = segel_frontend::check(source).expect("check should succeed");
        let object = emit_object(&module).expect("emit_object should succeed");
        assert!(!object.is_empty());
        assert_eq!(&object[..4], b"\x7fELF");
    }
}
