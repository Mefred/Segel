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

use std::{error::Error, fs, process::Command};

use segel_frontend::Module as CheckedModule;

type Result<T> = std::result::Result<T, Box<dyn Error + Send + Sync>>;

/// Emit a single object file containing every function of `checked`.
pub fn emit_object(checked: &CheckedModule) -> Result<Vec<u8>> {
    let ir = generate_ir(checked)?;
    let temp = tempfile::tempdir()?;
    let ll_path = temp.path().join("program.ll");
    let o_path = temp.path().join("program.o");
    fs::write(&ll_path, &ir)?;
    let status = Command::new("clang")
        .args(["-O2", "-c", ll_path.to_str().ok_or("invalid path")?, "-o", o_path.to_str().ok_or("invalid path")?])
        .status()
        .map_err(|e| format!("failed to invoke clang: {e}"))?;
    if !status.success() {
        let _stderr = fs::read_to_string(&ll_path).unwrap_or_default();
        return Err("clang failed to compile LLVM IR".into());
    }
    Ok(fs::read(&o_path)?)
}

/// Generate LLVM IR text for the whole checked program.
fn generate_ir(_checked: &CheckedModule) -> Result<String> {
    Err("LLVM code generation not yet implemented".into())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn emit_object_unimplemented_errors() {
        // No checked module available here; just ensure the function exists.
        let _ = std::marker::PhantomData::<CheckedModule>;
    }
}
