//! Optional LLVM object generation from verified Segel IR.

use std::{
    borrow::Cow,
    collections::{BTreeSet, HashSet},
    fmt::Write,
    io::Read,
    path::{Path, PathBuf},
    process::Command,
    time::SystemTime,
};

use segel_core::{
    Binary, ByteOrder, ENUM_PAYLOAD_OFFSET, Layout, Parameter, Span, StructType, Trap, Type, Unary,
};
use segel_frontend::Module as CheckedModule;
use segel_ir::{
    Instruction as Inst, IrFunction, MemoryBase, Module, OverflowOp, StructBase, Terminator, Value,
    ValueType,
    scalar::{ArithmeticCondition, arithmetic_checks},
};

use crate::{
    Backend, BuildOptions, Optimization, Result, lower_to_ir,
    shared::{Partition, direct_imports},
    symbol,
};

pub fn emit_object(checked: &CheckedModule) -> Result<Vec<u8>> {
    emit_object_from_ir(&lower_to_ir(checked)?, None)
}

pub fn emit_executable(checked: &CheckedModule, output: &Path) -> Result<()> {
    crate::executable_with_options(
        checked,
        BuildOptions {
            backend: Backend::Llvm,
            ..BuildOptions::default()
        },
        output,
    )
}

pub fn emit_object_from_ir(module: &Module, include: Option<&HashSet<usize>>) -> Result<Vec<u8>> {
    compile(
        &generate_ir_from_ir(module, include)?,
        Optimization::Speed,
        Command::new("clang"),
    )
}

pub(crate) fn emit_partition(
    module: &Module,
    included: impl Fn(usize) -> bool,
    partition: &Partition,
    optimization: Optimization,
    cache: Option<&mut ObjectCache>,
) -> Result<Vec<u8>> {
    let source = generate(module, included, &partition.imports, |index| {
        partition.exports.contains(&index)
    });
    match cache {
        Some(cache) => cache.compile(source, optimization),
        None => compile(&source, optimization, Command::new("clang")),
    }
}

#[derive(PartialEq, Eq)]
struct Clang {
    path: PathBuf,
    modified: SystemTime,
    bytes: u64,
    native_binary: bool,
}

impl Clang {
    fn resolve() -> Result<Self> {
        let path = std::env::var_os("PATH").ok_or("PATH is required to locate clang")?;
        for directory in std::env::split_paths(&path) {
            let Ok(path) = directory.join("clang").canonicalize() else {
                continue;
            };
            let metadata = std::fs::metadata(&path)?;
            if !metadata.is_file() {
                continue;
            }
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                if metadata.permissions().mode() & 0o111 == 0 {
                    continue;
                }
            }
            let mut magic = [0; 4];
            let native_binary =
                std::fs::File::open(&path)?.read_exact(&mut magic).is_ok() && &magic == b"\x7fELF";
            return Ok(Self {
                path,
                modified: metadata.modified()?,
                bytes: metadata.len(),
                native_binary,
            });
        }
        Err("cannot find clang on PATH".into())
    }
}

#[derive(Default)]
pub(crate) struct ObjectCache {
    unoptimized: Option<CachedObject>,
    optimized: Option<CachedObject>,
    hits: usize,
}

struct CachedObject {
    clang: Clang,
    source: String,
    object: Vec<u8>,
}

impl ObjectCache {
    pub(crate) fn hits(&self) -> usize {
        self.hits
    }

    fn compile(&mut self, source: String, optimization: Optimization) -> Result<Vec<u8>> {
        const MAX_ENTRY_BYTES: usize = 8 * 1024 * 1024;
        let slot = match optimization {
            Optimization::None => &mut self.unoptimized,
            Optimization::Speed => &mut self.optimized,
        };
        let clang = Clang::resolve()?;
        if let Some(entry) = slot
            && entry.clang == clang
            && entry.source == source
        {
            self.hits = self.hits.wrapping_add(1);
            return Ok(entry.object.clone());
        }
        let mut command = Command::new(&clang.path);
        command.env_clear().arg("--no-default-config");
        let object = compile(&source, optimization, command)?;
        *slot =
            (clang.native_binary && source.len() + object.len() <= MAX_ENTRY_BYTES).then(|| {
                CachedObject {
                    clang,
                    source,
                    object: object.clone(),
                }
            });
        Ok(object)
    }
}

fn compile(source: &str, optimization: Optimization, mut command: Command) -> Result<Vec<u8>> {
    let temp = tempfile::tempdir()?;
    let input = temp.path().join("program.ll");
    let output = temp.path().join("program.o");
    std::fs::write(&input, source)?;
    let clang = command
        .args([
            "--target=x86_64-unknown-linux-gnu",
            match optimization {
                Optimization::None => "-O0",
                Optimization::Speed => "-O2",
            },
            "-c",
        ])
        .arg(input)
        .arg("-o")
        .arg(&output)
        .output()
        .map_err(|error| format!("failed to invoke clang: {error}"))?;
    if !clang.status.success() {
        return Err(format!(
            "clang failed to compile LLVM IR:\n{}",
            String::from_utf8_lossy(&clang.stderr)
        )
        .into());
    }
    Ok(std::fs::read(output)?)
}

pub fn generate_ir_from_ir(module: &Module, include: Option<&HashSet<usize>>) -> Result<String> {
    module.verify()?;
    let included = |index: usize| include.is_none_or(|selected| selected.contains(&index));
    let imports = include.map_or_else(HashSet::new, |_| direct_imports(module, included));
    let entry = module.entry.map(|entry| entry.0 as usize);
    Ok(generate(module, included, &imports, |index| {
        include.is_some() || Some(index) == entry
    }))
}

fn generate(
    module: &Module,
    included: impl Fn(usize) -> bool,
    imports: &HashSet<usize>,
    exported: impl Fn(usize) -> bool,
) -> String {
    let mut out = String::from(
        "target triple = \"x86_64-unknown-linux-gnu\"\ndeclare void @__segel_trap(i32, i32, i32) noreturn\n",
    );
    let entry = module.entry.map(|entry| entry.0 as usize);
    let mut intrinsics = BTreeSet::new();
    for (index, function) in module.functions.iter().enumerate() {
        let define = included(index);
        if !define && !imports.contains(&index) {
            continue;
        }
        let name = symbol(index, entry);
        let result = abi_result(module, function.result);
        let mut params = Vec::new();
        if result == "void" {
            params.push(if define {
                "ptr %result".into()
            } else {
                "ptr".into()
            });
        }
        for (index, &parameter) in function.parameters.iter().enumerate() {
            match parameter {
                Parameter::Scalar(ty) if module.is_inline_enum(ty) => {
                    if define {
                        params.extend([format!("i64 %p{index}"), format!("i64 %t{index}")]);
                    } else {
                        params.extend(["i64".into(), "i64".into()]);
                    }
                }
                Parameter::Scalar(ty) if ty.is_float() => {
                    let ty = abi_scalar(ty);
                    params.push(if define {
                        format!("{ty} %arg{index}")
                    } else {
                        ty.into()
                    });
                }
                Parameter::Scalar(ty) => {
                    let ty = value_type(module, ty);
                    params.push(if define {
                        format!("{ty} %v{index}")
                    } else {
                        ty.into()
                    });
                }
                Parameter::View(_) => {
                    if define {
                        params.extend([format!("ptr %v{index}"), format!("i64 %l{index}")]);
                    } else {
                        params.extend(["ptr".into(), "i64".into()]);
                    }
                }
                Parameter::Stream(_) => {}
            }
        }
        let params = params.join(", ");
        if !define {
            writeln!(out, "declare {result} @{name}({params})").unwrap();
            continue;
        }
        let linkage = if exported(index) { "" } else { "internal " };
        writeln!(out, "define {linkage}{result} @{name}({params}) {{").unwrap();
        let mut emitter = Emitter {
            out: &mut out,
            function,
            ir: module,
            entry,
            intrinsics: &mut intrinsics,
            next_label: 0,
            observed_bits: crate::float::observed_bits(function),
            slice_owners: HashSet::new(),
        };
        emitter.body();
        out.push_str("}\n");
    }
    for intrinsic in intrinsics {
        writeln!(out, "{intrinsic}").unwrap();
    }
    out
}

fn abi_scalar(ty: Type) -> &'static str {
    match ty {
        Type::F32 => "float",
        Type::F64 => "double",
        _ => llvm_type(ty),
    }
}

fn abi_result(module: &Module, ty: Type) -> &'static str {
    if module.is_inline_enum(ty) {
        "{ i64, i64 }"
    } else if module.indirect_layout(ty).is_some() {
        "void"
    } else {
        abi_scalar(ty)
    }
}

fn value_type(module: &Module, ty: Type) -> &'static str {
    if module.indirect_layout(ty).is_some() {
        "ptr"
    } else {
        llvm_type(ty)
    }
}

fn llvm_type(ty: Type) -> &'static str {
    match ty {
        Type::Enum(_) => "i128",
        Type::Struct(_) => "i64",
        _ => llvm_int(Layout::scalar(ty).size),
    }
}

fn llvm_int(bytes: u32) -> &'static str {
    match bytes {
        1 => "i8",
        2 => "i16",
        4 => "i32",
        8 => "i64",
        16 => "i128",
        _ => unreachable!("verified scalar type"),
    }
}

struct Emitter<'a> {
    out: &'a mut String,
    function: &'a IrFunction,
    ir: &'a Module,
    entry: Option<usize>,
    intrinsics: &'a mut BTreeSet<String>,
    next_label: usize,
    observed_bits: Vec<bool>,
    slice_owners: HashSet<u32>,
}

macro_rules! emit {
    ($this:expr, $($args:tt)*) => {
        writeln!($this.out, $($args)*).unwrap()
    };
}

impl Emitter<'_> {
    fn ty(&self, value: Value) -> Type {
        match self.function.values[value.0 as usize] {
            ValueType::Scalar(ty) => ty,
            ValueType::Address(view) | ValueType::View(view) => view.element,
            ValueType::Capability(_) => unreachable!("erased capability"),
        }
    }

    fn fields(&self, value: Value) -> &StructType {
        self.ir
            .struct_type(self.ty(value))
            .expect("verified layout")
    }

    fn storage_type(&self, ty: Type) -> &'static str {
        llvm_int(self.ir.storage_size(ty))
    }

    fn element_type(&self, ty: Type) -> Cow<'static, str> {
        self.ir.indirect_layout(ty).map_or_else(
            || Cow::Borrowed(self.storage_type(ty)),
            |layout| Cow::Owned(format!("[{} x i8]", layout.size)),
        )
    }

    fn copy_aggregate(&mut self, ty: Type, destination: &str, source: &str) {
        let layout = self.ir.storage_layout(ty);
        self.intrinsics
            .insert("declare void @llvm.memcpy.p0.p0.i64(ptr, ptr, i64, i1 immarg)".into());
        emit!(
            self,
            "  call void @llvm.memcpy.p0.p0.i64(ptr align {} {destination}, ptr align {} {source}, i64 {}, i1 false)",
            layout.align,
            layout.align,
            layout.size
        );
    }

    fn load_bits(&mut self, dest: Value, ty: Type, address: &str, order: ByteOrder) {
        let dest = dest.0;
        let storage = self.storage_type(ty);
        let register = llvm_type(ty);
        let swap = order == ByteOrder::Big && storage != "i8";
        let loaded = if swap || register != storage {
            format!("%loaded{dest}")
        } else {
            format!("%v{dest}")
        };
        emit!(self, "  {loaded} = load {storage}, ptr {address}, align 1");
        if swap {
            self.swap(storage, &format!("%v{dest}"), &loaded);
        } else if register != storage {
            emit!(self, "  %v{dest} = zext {storage} {loaded} to {register}");
        }
    }

    fn store_at(&mut self, ty: Type, value: Value, address: &str, order: ByteOrder) {
        if self.ir.indirect_layout(ty).is_some() {
            self.copy_aggregate(ty, address, &format!("%v{}", value.0));
        } else {
            let storage = self.storage_type(ty);
            let mut bits = self.storage_operand(value, storage);
            if order == ByteOrder::Big && storage != "i8" {
                let swapped = format!("%swap{}", self.fresh());
                self.swap(storage, &swapped, &bits);
                bits = swapped;
            }
            emit!(self, "  store {storage} {bits}, ptr {address}, align 1");
        }
    }

    fn field_place(&mut self, base: StructBase, path: &[usize]) -> (Type, String) {
        let (ty, address) = match base {
            StructBase::Local(slot) => (self.function.locals[slot], format!("%local{slot}")),
            StructBase::Address(address) => (self.ty(address), format!("%v{}", address.0)),
        };
        let (ty, offset) = self.ir.field_path(ty, path).expect("verified field");
        (ty, self.field_address(&address, offset))
    }

    fn field_address(&mut self, address: &str, offset: u32) -> String {
        if offset == 0 {
            address.to_owned()
        } else {
            let field = format!("%field_ptr{}", self.fresh());
            emit!(
                self,
                "  {field} = getelementptr i8, ptr {address}, i64 {offset}"
            );
            field
        }
    }

    fn storage_operand(&mut self, value: Value, storage: &'static str) -> String {
        let ty = llvm_type(self.ty(value));
        if ty == storage {
            format!("%v{}", value.0)
        } else {
            let temp = self.fresh();
            emit!(
                self,
                "  %narrow{temp} = trunc {ty} %v{} to {storage}",
                value.0
            );
            format!("%narrow{temp}")
        }
    }

    fn packed_field(&mut self, label: &str, input: Value, shift: u32, ty: Type) -> String {
        let width = llvm_type(ty);
        let mut bits = format!("%v{}", input.0);
        if width != "i64" {
            emit!(self, "  %ext{label} = zext {width} {bits} to i64");
            bits = format!("%ext{label}");
        }
        if shift != 0 {
            emit!(self, "  %shift{label} = shl i64 {bits}, {shift}");
            bits = format!("%shift{label}");
        }
        bits
    }

    fn memory(&self, base: MemoryBase) -> (String, String, Type) {
        match base {
            MemoryBase::Array(slot) => {
                let layout = self.function.arrays[slot];
                (
                    format!("%array{slot}"),
                    layout.length.to_string(),
                    layout.element,
                )
            }
            MemoryBase::View(Value(view)) => (
                format!("%v{view}"),
                format!("%l{view}"),
                self.ty(Value(view)),
            ),
        }
    }

    fn fresh(&mut self) -> usize {
        let label = self.next_label;
        self.next_label += 1;
        label
    }

    fn split_enum(&mut self, label: usize, input: Value) {
        emit!(self, "  %payload{label} = trunc i128 %v{} to i64", input.0);
        self.enum_tag(&format!("%tag{label}"), input, &format!("split{label}"));
    }

    fn enum_tag(&mut self, name: &str, input: Value, label: &str) {
        if self.ir.is_inline_enum(self.ty(input)) {
            emit!(self, "  %wide_tag{label} = lshr i128 %v{}, 64", input.0);
            emit!(self, "  {name} = trunc i128 %wide_tag{label} to i64");
        } else {
            emit!(self, "  {name} = load i64, ptr %v{}, align 8", input.0);
        }
    }

    fn wide_variant_at(&mut self, layout: Layout, tag: u32, payload: Option<Value>, address: &str) {
        self.intrinsics
            .insert("declare void @llvm.memset.p0.i64(ptr, i8, i64, i1 immarg)".into());
        emit!(
            self,
            "  call void @llvm.memset.p0.i64(ptr align 8 {address}, i8 0, i64 {}, i1 false)",
            layout.size
        );
        emit!(self, "  store i64 {tag}, ptr {address}, align 8");
        if let Some(value) = payload {
            let ty = self.ty(value);
            let at = self.field_address(address, ENUM_PAYLOAD_OFFSET);
            if self.ir.is_inline_enum(ty) {
                emit!(self, "  store i128 %v{}, ptr {at}, align 8", value.0);
            } else {
                self.store_at(ty, value, &at, ByteOrder::Little);
            }
        }
    }

    fn project_wide_variant(
        &mut self,
        dest: Value,
        input: Value,
        tag: u32,
        move_site: Option<Span>,
    ) {
        let ty = self.ty(dest);
        let n = dest.0;
        self.enum_tag(&format!("%actual{n}"), input, "");
        emit!(
            self,
            "  %wide_variant_eq{n} = icmp eq i64 %actual{n}, {tag}"
        );
        let at = self.field_address(&format!("%v{}", input.0), ENUM_PAYLOAD_OFFSET);
        let address = if let Some(span) = move_site {
            self.guard(&format!("%wide_variant_eq{n}"), Trap::AssertionFalse, span);
            at
        } else {
            let layout = self.ir.storage_layout(ty);
            let zero = format!("@__segel_zeros_{}", layout.size);
            self.intrinsics.insert(format!(
                "{zero} = private unnamed_addr constant [{} x i8] zeroinitializer, align 8",
                layout.size
            ));
            let selected = format!("%selected{n}");
            emit!(
                self,
                "  {selected} = select i1 %wide_variant_eq{n}, ptr {at}, ptr {zero}"
            );
            selected
        };
        if self.ir.indirect_layout(ty).is_some() {
            self.copy_aggregate(ty, &format!("%v{n}"), &address);
        } else if self.ir.is_inline_enum(ty) {
            emit!(self, "  %v{n} = load i128, ptr {address}, align 8");
        } else {
            self.load_bits(dest, ty, &address, ByteOrder::Little);
        }
    }

    fn join_enum(&mut self, dest: Value, payload: &str, tag: &str) {
        let Value(dest) = dest;
        emit!(self, "  %wide_payload{dest} = zext i64 {payload} to i128");
        emit!(self, "  %wide_tag_join{dest} = zext i64 {tag} to i128");
        emit!(self, "  %upper{dest} = shl i128 %wide_tag_join{dest}, 64");
        emit!(
            self,
            "  %v{dest} = or i128 %wide_payload{dest}, %upper{dest}"
        );
    }

    fn join_call_result(&mut self, dest: Value) {
        let id = dest.0;
        emit!(
            self,
            "  %call_payload{id} = extractvalue {{ i64, i64 }} %pair{id}, 0"
        );
        emit!(
            self,
            "  %call_tag{id} = extractvalue {{ i64, i64 }} %pair{id}, 1"
        );
        self.join_enum(
            dest,
            &format!("%call_payload{id}"),
            &format!("%call_tag{id}"),
        );
    }

    fn body(&mut self) {
        let indirect_result = self.ir.indirect_layout(self.function.result);
        let direct_returns: BTreeSet<_> = if indirect_result.is_some() {
            self.function
                .blocks
                .iter()
                .filter_map(|block| {
                    block
                        .returned_constructor()?
                        .destination()
                        .map(|value| value.0)
                })
                .collect()
        } else {
            BTreeSet::new()
        };
        for (index, block) in self.function.blocks.iter().enumerate() {
            emit!(self, "b{index}:");
            if index == 0 {
                for (index, parameter) in self.function.parameters.iter().enumerate() {
                    if let Parameter::Scalar(ty) = *parameter
                        && ty.is_float()
                    {
                        emit!(
                            self,
                            "  %v{index} = bitcast {} %arg{index} to {}",
                            abi_scalar(ty),
                            llvm_type(ty)
                        );
                    }
                    if matches!(parameter, Parameter::Scalar(ty) if self.ir.is_inline_enum(*ty)) {
                        self.join_enum(
                            Value(index as u32),
                            &format!("%p{index}"),
                            &format!("%t{index}"),
                        );
                    }
                }
                for (slot, ty) in self.function.locals.iter().copied().enumerate() {
                    let (storage, align) = if let Some(layout) = self.ir.indirect_layout(ty) {
                        (self.element_type(ty), layout.align)
                    } else {
                        (Cow::Borrowed(llvm_type(ty)), Layout::scalar(ty).align)
                    };
                    let align = if self.ir.packed_struct(ty).is_some() {
                        8
                    } else {
                        align
                    };
                    emit!(self, "  %local{slot} = alloca {storage}, align {align}");
                }
                for (slot, array) in self.function.arrays.iter().enumerate() {
                    emit!(
                        self,
                        "  %array{slot} = alloca [{} x {}], align {}",
                        array.length,
                        self.element_type(array.element),
                        self.ir.storage_layout(array.element).align
                    );
                }
                for (dest, layout) in self.ir.aggregate_temporaries(self.function) {
                    if direct_returns.contains(&dest.0) {
                        continue;
                    }
                    emit!(
                        self,
                        "  %v{} = alloca [{} x i8], align {}",
                        dest.0,
                        layout.size,
                        layout.align
                    );
                }
                for instruction in self
                    .function
                    .blocks
                    .iter()
                    .flat_map(|block| &block.instructions)
                {
                    if let Inst::Allocate { dest, .. } | Inst::OpenBox { dest, .. } = instruction {
                        emit!(self, "  %owner{} = alloca ptr, align 8", dest.0);
                    }
                }
            }
            if let Some(layout) = indirect_result
                && let Some(constructor) = block.returned_constructor()
            {
                for instruction in &block.instructions[..block.instructions.len() - 1] {
                    self.instruction(instruction);
                }
                match *constructor {
                    Inst::PackStruct { dest, ref fields } => {
                        self.pack_struct_at(dest, fields, "%result")
                    }
                    Inst::PackVariant { tag, payload, .. } => {
                        self.wide_variant_at(layout, tag, payload, "%result")
                    }
                    _ => unreachable!("verified return constructor"),
                }
                emit!(self, "  ret void");
                continue;
            }
            for instruction in &block.instructions {
                self.instruction(instruction);
            }
            match block.terminator {
                Terminator::Return { value } => {
                    let ty = abi_result(self.ir, self.function.result);
                    if ty == "void" {
                        self.copy_aggregate(
                            self.function.result,
                            "%result",
                            &format!("%v{}", value.0),
                        );
                        emit!(self, "  ret void");
                    } else if self.ir.is_inline_enum(self.function.result) {
                        let label = self.fresh();
                        self.split_enum(label, value);
                        emit!(
                            self,
                            "  %ret_low{label} = insertvalue {ty} poison, i64 %payload{label}, 0"
                        );
                        emit!(
                            self,
                            "  %ret_pair{label} = insertvalue {ty} %ret_low{label}, i64 %tag{label}, 1"
                        );
                        emit!(self, "  ret {ty} %ret_pair{label}");
                    } else if self.function.result.is_float() {
                        emit!(
                            self,
                            "  %fret{index} = bitcast {} %v{} to {ty}",
                            llvm_type(self.function.result),
                            value.0
                        );
                        emit!(self, "  ret {ty} %fret{index}");
                    } else {
                        emit!(self, "  ret {ty} %v{}", value.0);
                    }
                }
                Terminator::Jump { target } => emit!(self, "  br label %b{}", target.0),
                Terminator::Branch {
                    condition: Value(condition),
                    yes,
                    no,
                } => {
                    emit!(self, "  %test{index} = icmp ne i8 %v{condition}, 0");
                    emit!(
                        self,
                        "  br i1 %test{index}, label %b{}, label %b{}",
                        yes.0,
                        no.0
                    );
                }
            }
        }
    }

    fn guard(&mut self, test: &str, kind: Trap, span: Span) {
        let span = span.shifted(self.function.span_offset.unwrap_or_default());
        let label = self.fresh();
        emit!(
            self,
            "  br i1 {test}, label %pass{label}, label %trap{label}"
        );
        emit!(self, "trap{label}:");
        emit!(
            self,
            "  call void @__segel_trap(i32 {}, i32 {}, i32 {})",
            kind.code(),
            span.start,
            span.end
        );
        emit!(self, "  unreachable");
        emit!(self, "pass{label}:");
    }

    fn arithmetic_condition(&mut self, condition: ArithmeticCondition<Value>) -> String {
        let label = self.fresh();
        let test = format!("%arith{label}");
        match condition {
            ArithmeticCondition::Nonzero(value) => {
                emit!(
                    self,
                    "  {test} = icmp ne {} %v{}, 0",
                    llvm_type(self.ty(value)),
                    value.0
                );
            }
            ArithmeticCondition::EitherDifferent((left, min), (right, neg_one)) => {
                let ty = llvm_type(self.ty(left));
                emit!(self, "  %left_ok{label} = icmp ne {ty} %v{}, {min}", left.0);
                emit!(
                    self,
                    "  %right_ok{label} = icmp ne {ty} %v{}, {neg_one}",
                    right.0
                );
                emit!(self, "  {test} = or i1 %left_ok{label}, %right_ok{label}");
            }
            ArithmeticCondition::Below(value, limit) => {
                emit!(self, "  {test} = icmp ult i64 %v{}, {limit}", value.0);
            }
        }
        test
    }

    fn pack_struct_at(&mut self, dest: Value, fields: &[Value], destination: &str) {
        let layout = self.ir.storage_layout(self.ty(dest));
        emit!(
            self,
            "  store [{} x i8] zeroinitializer, ptr {destination}, align {}",
            layout.size,
            layout.align
        );
        for (index, &value) in fields.iter().enumerate() {
            let field = &self.fields(dest).fields[index];
            let ty = field.ty;
            let offset = field.offset;
            let address = format!("%field{}_{index}", dest.0);
            emit!(
                self,
                "  {address} = getelementptr i8, ptr {destination}, i64 {offset}"
            );
            self.store_at(ty, value, &address, ByteOrder::Little);
        }
    }

    fn release_box(&mut self, bits: &str, element: segel_core::BoxElement) {
        self.intrinsics
            .insert("declare void @__segel_release(ptr, i64)".into());
        let label = self.fresh();
        emit!(self, "  %boxptr{label} = inttoptr i64 {bits} to ptr");
        let stride = self.ir.storage_size(element.ty());
        if element.is_slice() {
            emit!(
                self,
                "  %box_live{label} = icmp ne ptr %boxptr{label}, null"
            );
            emit!(
                self,
                "  br i1 %box_live{label}, label %drop_box{label}, label %dropped_box{label}"
            );
            emit!(self, "drop_box{label}:");
            emit!(
                self,
                "  %box_len{label} = load i64, ptr %boxptr{label}, align 8"
            );
            let bytes = self.slice_size(label, &format!("%box_len{label}"), stride);
            emit!(
                self,
                "  call void @__segel_release(ptr %boxptr{label}, i64 {bytes})"
            );
            emit!(self, "  br label %dropped_box{label}");
            emit!(self, "dropped_box{label}:");
            return;
        }
        emit!(
            self,
            "  call void @__segel_release(ptr %boxptr{label}, i64 {stride})"
        );
    }

    fn slice_size(&mut self, label: usize, length: &str, stride: u32) -> String {
        let header = segel_core::BOX_SLICE_HEADER;
        emit!(self, "  %slice_content{label} = mul i64 {length}, {stride}");
        emit!(
            self,
            "  %slice_bytes{label} = add i64 %slice_content{label}, {header}"
        );
        format!("%slice_bytes{label}")
    }

    fn box_view(&mut self, dest: u32, bits: &str, element: segel_core::BoxElement) -> String {
        if element.is_slice() {
            let header = element.header();
            emit!(self, "  %base{dest} = inttoptr i64 {bits} to ptr");
            emit!(self, "  %l{dest} = load i64, ptr %base{dest}, align 8");
            emit!(
                self,
                "  %v{dest} = getelementptr i8, ptr %base{dest}, i64 {header}"
            );
            format!("%base{dest}")
        } else {
            emit!(self, "  %v{dest} = inttoptr i64 {bits} to ptr");
            emit!(self, "  %l{dest} = add i64 1, 0");
            format!("%v{dest}")
        }
    }

    fn release_at(&mut self, address: &str, ty: Type) {
        if self.ir.indirect_layout(ty).is_some() {
            self.release_owned(address, ty);
        } else {
            let label = self.fresh();
            emit!(
                self,
                "  %drop_field{label} = load {}, ptr {address}, align 8",
                llvm_type(ty)
            );
            self.release_owned(&format!("%drop_field{label}"), ty);
        }
    }

    fn release_owned(&mut self, bits: &str, ty: Type) {
        if self.ir.indirect_struct(ty).is_some() {
            for (offset, field) in self.ir.owning_fields(ty) {
                let address = self.field_address(bits, offset);
                self.release_at(&address, field);
            }
        } else if self.ir.enum_type(ty).is_some() {
            let label = self.fresh();
            let inline = self.ir.is_inline_enum(ty);
            let payload = if inline {
                emit!(self, "  %drop_payload{label} = trunc i128 {bits} to i64");
                emit!(self, "  %drop_wide_tag{label} = lshr i128 {bits}, 64");
                emit!(
                    self,
                    "  %drop_tag{label} = trunc i128 %drop_wide_tag{label} to i64"
                );
                format!("%drop_payload{label}")
            } else {
                emit!(self, "  %drop_tag{label} = load i64, ptr {bits}, align 8");
                self.field_address(bits, ENUM_PAYLOAD_OFFSET)
            };
            let variants = self.ir.owning_variants(ty);
            emit!(
                self,
                "  switch i64 %drop_tag{label}, label %drop_done{label} ["
            );
            for (tag, _) in variants.clone() {
                emit!(self, "    i64 {tag}, label %drop_variant{label}_{tag}");
            }
            emit!(self, "  ]");
            for (tag, field) in variants {
                emit!(self, "drop_variant{label}_{tag}:");
                if inline {
                    self.release_owned(&payload, field);
                } else {
                    self.release_at(&payload, field);
                }
                emit!(self, "  br label %drop_done{label}");
            }
            emit!(self, "drop_done{label}:");
        } else if let Type::Boxed(element) = ty {
            self.release_box(bits, element);
        } else {
            unreachable!("verified owning value");
        }
    }

    fn clear_owner(&mut self, slot: usize, ty: Type) {
        if self.ir.indirect_layout(ty).is_some() {
            for (offset, field) in self.ir.owning_fields(ty) {
                let address = self.field_address(&format!("%local{slot}"), offset);
                if self.ir.indirect_layout(field).is_some() {
                    // A cleared wide variant has no active payload.
                    emit!(self, "  store i64 -1, ptr {address}, align 8");
                } else {
                    emit!(
                        self,
                        "  store {} 0, ptr {address}, align 8",
                        llvm_type(field)
                    );
                }
            }
        } else {
            emit!(self, "  store {} 0, ptr %local{slot}", llvm_type(ty));
        }
    }

    fn instruction(&mut self, instruction: &Inst) {
        match *instruction {
            Inst::Constant {
                dest: Value(dest),
                ty,
                bits,
            } => emit!(self, "  %v{dest} = or {} {bits}, 0", llvm_type(ty)),
            Inst::ReadLocal {
                dest: Value(dest),
                slot,
            }
            | Inst::MoveLocal {
                dest: Value(dest),
                slot,
            } => {
                let ty = self.function.locals[slot];
                if self.ir.indirect_layout(ty).is_some() {
                    self.copy_aggregate(ty, &format!("%v{dest}"), &format!("%local{slot}"));
                } else {
                    emit!(
                        self,
                        "  %v{dest} = load {}, ptr %local{slot}",
                        llvm_type(ty)
                    );
                }
                if matches!(instruction, Inst::MoveLocal { .. }) && self.ir.needs_drop(ty) {
                    self.clear_owner(slot, ty);
                }
            }
            Inst::WriteLocal { slot, value } => {
                let ty = self.ty(value);
                if self.ir.indirect_layout(ty).is_some() {
                    self.copy_aggregate(ty, &format!("%local{slot}"), &format!("%v{}", value.0));
                } else {
                    emit!(
                        self,
                        "  store {} %v{}, ptr %local{slot}",
                        llvm_type(ty),
                        value.0
                    );
                }
            }
            Inst::InitBoxSlot { slot } => {
                self.clear_owner(slot, self.function.locals[slot]);
            }
            Inst::DropBoxSlot { slot } => {
                let ty = self.function.locals[slot];
                let bits = if self.ir.indirect_layout(ty).is_some() {
                    format!("%local{slot}")
                } else {
                    let label = self.fresh();
                    emit!(
                        self,
                        "  %boxbits{label} = load {}, ptr %local{slot}",
                        llvm_type(ty)
                    );
                    format!("%boxbits{label}")
                };
                self.release_owned(&bits, ty);
                self.clear_owner(slot, ty);
            }
            Inst::DropBox { value } => {
                self.release_owned(&format!("%v{}", value.0), self.ty(value));
            }
            Inst::AdoptBox {
                dest: Value(dest),
                allocation: Value(allocation),
            } => {
                emit!(
                    self,
                    "  %owned{dest} = load ptr, ptr %owner{allocation}, align 8"
                );
                if matches!(self.ty(Value(dest)), Type::Boxed(element) if element.is_slice()) {
                    emit!(
                        self,
                        "  store i64 %l{allocation}, ptr %owned{dest}, align 8"
                    );
                }
                emit!(self, "  %v{dest} = ptrtoint ptr %owned{dest} to i64");
                emit!(self, "  store ptr null, ptr %owner{allocation}, align 8");
            }
            Inst::OpenBox {
                dest: Value(dest),
                owner: Value(owner),
            } => {
                let Type::Boxed(element) = self.ty(Value(owner)) else {
                    unreachable!("verified Box")
                };
                let base = self.box_view(dest, &format!("%v{owner}"), element);
                emit!(self, "  store ptr {base}, ptr %owner{dest}, align 8");
                let stride = self.ir.storage_size(element.ty());
                if element.is_slice() {
                    let label = self.fresh();
                    let bytes = self.slice_size(label, &format!("%l{dest}"), stride);
                    emit!(self, "  %bytes{dest} = add i64 {bytes}, 0");
                    self.slice_owners.insert(dest);
                } else if stride != 1 {
                    emit!(self, "  %bytes{dest} = add i64 {stride}, 0");
                }
            }
            Inst::BorrowBox {
                dest: Value(dest),
                slot,
                ref path,
                ..
            } => {
                let (element, offset) = self
                    .ir
                    .box_field(self.function.locals[slot], path)
                    .expect("verified Box");
                emit!(
                    self,
                    "  %loan_address{dest} = getelementptr i8, ptr %local{slot}, i64 {offset}"
                );
                emit!(
                    self,
                    "  %loan{dest} = load i64, ptr %loan_address{dest}, align 8"
                );
                self.box_view(dest, &format!("%loan{dest}"), element);
            }
            Inst::EndBoxBorrow { .. } => {}
            Inst::Unary {
                dest: Value(dest),
                operator,
                input,
            } => {
                let scalar = self.ty(input);
                let ty = llvm_type(scalar);
                let input = input.0;
                match operator {
                    Unary::Not => emit!(self, "  %v{dest} = xor i8 %v{input}, 1"),
                    Unary::BitNot => emit!(self, "  %v{dest} = xor {ty} %v{input}, -1"),
                    Unary::PopCount => {
                        self.intrinsics
                            .insert(format!("declare {ty} @llvm.ctpop.{ty}({ty})"));
                        emit!(
                            self,
                            "  %v{dest} = call {ty} @llvm.ctpop.{ty}({ty} %v{input})"
                        );
                    }
                    Unary::Neg | Unary::Abs => {
                        let sign = 1u64 << (scalar.numeric_width().unwrap() - 1);
                        if operator == Unary::Neg {
                            emit!(self, "  %v{dest} = xor {ty} %v{input}, {sign}");
                        } else {
                            emit!(self, "  %v{dest} = and {ty} %v{input}, {}", sign - 1);
                        }
                    }
                    Unary::Sqrt => {
                        let fp = abi_scalar(scalar);
                        let name = format!("llvm.sqrt.f{}", scalar.numeric_width().unwrap());
                        self.intrinsics
                            .insert(format!("declare {fp} @{name}({fp})"));
                        emit!(self, "  %fx{dest} = bitcast {ty} %v{input} to {fp}");
                        emit!(self, "  %fp{dest} = call {fp} @{name}({fp} %fx{dest})");
                        self.float_result(dest, scalar);
                    }
                }
            }
            Inst::Binary {
                dest,
                operator,
                left,
                right,
            } => self.binary(dest.0, operator, left, right),
            Inst::CheckedBinary {
                dest,
                operator,
                left,
                right,
                span,
            } => {
                for (condition, kind) in arithmetic_checks(operator, self.ty(left), left, right) {
                    let test = self.arithmetic_condition(condition);
                    self.guard(&test, kind, span);
                }
                self.binary(dest.0, operator, left, right);
            }
            Inst::Overflow {
                dest: Value(dest),
                overflow: Value(overflow),
                operator,
                left,
                right,
            } => {
                let signed = if self.ty(left).signed() { 's' } else { 'u' };
                let ty = llvm_type(self.ty(left));
                let op = match operator {
                    OverflowOp::Add => "add",
                    OverflowOp::Sub => "sub",
                    OverflowOp::Mul => "mul",
                };
                let name = format!("@llvm.{signed}{op}.with.overflow.{ty}");
                let pair = format!("{{{ty}, i1}}");
                self.intrinsics
                    .insert(format!("declare {pair} {name}({ty}, {ty})"));
                emit!(
                    self,
                    "  %pair{dest} = call {pair} {name}({ty} %v{}, {ty} %v{})",
                    left.0,
                    right.0
                );
                emit!(self, "  %v{dest} = extractvalue {pair} %pair{dest}, 0");
                emit!(
                    self,
                    "  %flag{overflow} = extractvalue {pair} %pair{dest}, 1"
                );
                emit!(self, "  %v{overflow} = zext i1 %flag{overflow} to i8");
            }
            Inst::FloatCast {
                dest,
                target,
                input,
                bitcast,
                span,
            } => self.float_cast(dest.0, target, input, bitcast, span),
            Inst::Convert {
                dest: Value(dest),
                target,
                input,
            } => {
                let source = self.ty(input);
                let input = input.0;
                let src = llvm_type(source);
                let dst = llvm_type(target);
                let op = match source.width().cmp(&target.width()) {
                    std::cmp::Ordering::Equal => {
                        emit!(self, "  %v{dest} = or {src} %v{input}, 0");
                        return;
                    }
                    std::cmp::Ordering::Greater => "trunc",
                    std::cmp::Ordering::Less if source.signed() => "sext",
                    std::cmp::Ordering::Less => "zext",
                };
                emit!(self, "  %v{dest} = {op} {src} %v{input} to {dst}");
            }
            Inst::Select {
                dest,
                condition,
                yes,
                no,
            } => {
                let (dest, condition) = (dest.0, condition.0);
                let ty = value_type(self.ir, self.ty(yes));
                emit!(self, "  %select{dest} = icmp ne i8 %v{condition}, 0");
                emit!(
                    self,
                    "  %v{dest} = select i1 %select{dest}, {ty} %v{}, {ty} %v{}",
                    yes.0,
                    no.0
                );
            }
            Inst::PackStruct { dest, ref fields } => {
                if self.ir.indirect_layout(self.ty(dest)).is_some() {
                    self.pack_struct_at(dest, fields, &format!("%v{}", dest.0));
                    return;
                }
                let mut packed = String::from("0");
                for (index, &value) in fields.iter().enumerate() {
                    let label = format!("{}_{}", dest.0, index);
                    let field = &self.fields(dest).fields[index];
                    let (shift, _) = segel_ir::field_bits(field);
                    let bits = self.packed_field(&label, value, shift, field.ty);
                    let merged = format!("%packed{label}");
                    emit!(self, "  {merged} = or i64 {packed}, {bits}");
                    packed = merged;
                }
                emit!(self, "  %v{} = or i64 {packed}, 0", dest.0);
            }
            Inst::ExtractField {
                dest: Value(dest),
                base,
                field,
            } => {
                let field = &self.fields(base).fields[field];
                if self.ir.indirect_layout(self.ty(base)).is_some() {
                    let ty = field.ty;
                    let offset = field.offset;
                    let indirect = self.ir.indirect_layout(ty).is_some();
                    let address = if indirect {
                        format!("%v{dest}")
                    } else {
                        format!("%field{dest}")
                    };
                    emit!(
                        self,
                        "  {address} = getelementptr i8, ptr %v{}, i64 {offset}",
                        base.0
                    );
                    if !indirect {
                        self.load_bits(Value(dest), ty, &address, ByteOrder::Little);
                    }
                    return;
                }
                let ty = llvm_type(field.ty);
                let (shift, _) = segel_ir::field_bits(field);
                if ty == "i64" {
                    emit!(self, "  %v{dest} = lshr i64 %v{}, {shift}", base.0);
                } else {
                    emit!(self, "  %field{dest} = lshr i64 %v{}, {shift}", base.0);
                    emit!(self, "  %v{dest} = trunc i64 %field{dest} to {ty}");
                }
            }
            Inst::ReplaceField {
                dest,
                base,
                field,
                value,
            } => {
                let field = &self.fields(base).fields[field];
                let ty = field.ty;
                let base_ty = self.ty(base);
                if self.ir.indirect_layout(base_ty).is_some() {
                    let offset = field.offset;
                    let destination = format!("%v{}", dest.0);
                    let address = format!("%replace{}", dest.0);
                    self.copy_aggregate(base_ty, &destination, &format!("%v{}", base.0));
                    emit!(
                        self,
                        "  {address} = getelementptr i8, ptr {destination}, i64 {offset}"
                    );
                    self.store_at(ty, value, &address, ByteOrder::Little);
                    return;
                }
                let (shift, mask) = segel_ir::field_bits(field);
                let bits = self.packed_field(&dest.0.to_string(), value, shift, ty);
                emit!(
                    self,
                    "  %retained{} = and i64 %v{}, {}",
                    dest.0,
                    base.0,
                    !(mask << shift)
                );
                emit!(self, "  %v{} = or i64 %retained{}, {bits}", dest.0, dest.0);
            }
            Inst::ExchangeField {
                dest,
                slot,
                field,
                value,
            } => {
                let (ty, address) = self.field_place(StructBase::Local(slot), &[field]);
                if self.ir.indirect_layout(ty).is_some() {
                    self.copy_aggregate(ty, &format!("%v{}", dest.0), &address);
                } else {
                    self.load_bits(dest, ty, &address, ByteOrder::Little);
                }
                self.store_at(ty, value, &address, ByteOrder::Little);
            }
            Inst::ReadField {
                dest,
                base,
                ref path,
            } => {
                let (ty, address) = self.field_place(base, path);
                if self.ir.indirect_layout(ty).is_some() {
                    self.copy_aggregate(ty, &format!("%v{}", dest.0), &address);
                } else {
                    self.load_bits(dest, ty, &address, ByteOrder::Little);
                }
            }
            Inst::WriteField {
                base,
                ref path,
                value,
            } => {
                let (ty, address) = self.field_place(base, path);
                self.store_at(ty, value, &address, ByteOrder::Little);
            }
            Inst::PackVariant { dest, tag, payload } => {
                if let Some(layout) = self.ir.indirect_layout(self.ty(dest)) {
                    self.wide_variant_at(layout, tag, payload, &format!("%v{}", dest.0));
                    return;
                }
                let bits = if let Some(value) = payload {
                    match llvm_type(self.ty(value)) {
                        "i128" => {
                            let name = format!("%nested{}", dest.0);
                            self.enum_tag(&name, value, &format!("pack{}", dest.0));
                            name
                        }
                        "i64" => format!("%v{}", value.0),
                        ty => {
                            emit!(self, "  %extend{} = zext {ty} %v{} to i64", dest.0, value.0);
                            format!("%extend{}", dest.0)
                        }
                    }
                } else {
                    "0".into()
                };
                self.join_enum(dest, &bits, &tag.to_string());
            }
            Inst::EnumTag { dest, input } => {
                self.enum_tag(&format!("%v{}", dest.0), input, &format!("tag{}", dest.0));
            }
            Inst::VariantPayload {
                dest,
                input,
                tag,
                move_site,
            } => {
                if !self.ir.is_inline_enum(self.ty(input)) {
                    self.project_wide_variant(dest, input, tag, move_site);
                    return;
                }
                let label = self.fresh();
                self.split_enum(label, input);
                emit!(
                    self,
                    "  %variant_eq{label} = icmp eq i64 %tag{label}, {tag}"
                );
                if let Some(span) = move_site {
                    self.guard(&format!("%variant_eq{label}"), Trap::AssertionFalse, span);
                }
                let ty = llvm_type(self.ty(dest));
                if ty == "i64" {
                    emit!(
                        self,
                        "  %v{} = select i1 %variant_eq{label}, i64 %payload{label}, i64 0",
                        dest.0
                    );
                } else {
                    emit!(
                        self,
                        "  %variant_bits{label} = select i1 %variant_eq{label}, i64 %payload{label}, i64 0"
                    );
                    if ty == "i128" {
                        self.join_enum(dest, "0", &format!("%variant_bits{label}"));
                    } else {
                        emit!(
                            self,
                            "  %v{} = trunc i64 %variant_bits{label} to {ty}",
                            dest.0
                        );
                    }
                }
            }
            Inst::Call {
                function,
                ref arguments,
                ..
            }
            | Inst::CallInto {
                function,
                ref arguments,
                ..
            } => {
                let mut args = Vec::with_capacity(arguments.len());
                let ty = self.ir.functions[function.0 as usize].result;
                let result = abi_result(self.ir, ty);
                let dest = match *instruction {
                    Inst::Call { dest, .. } => {
                        if result == "void" {
                            args.push(format!("ptr %v{}", dest.0));
                        }
                        Some(dest)
                    }
                    Inst::CallInto { slot, .. } => {
                        args.push(format!("ptr %local{slot}"));
                        None
                    }
                    _ => unreachable!(),
                };
                for &arg in arguments {
                    match self.function.values[arg.0 as usize] {
                        ValueType::View(_) => {
                            args.push(format!("ptr %v{}, i64 %l{}", arg.0, arg.0))
                        }
                        ValueType::Scalar(ty) if self.ir.is_inline_enum(ty) => {
                            let label = self.fresh();
                            self.split_enum(label, arg);
                            args.push(format!("i64 %payload{label}, i64 %tag{label}"));
                        }
                        ValueType::Scalar(ty) if ty.is_float() => {
                            let label = self.fresh();
                            let fp = abi_scalar(ty);
                            emit!(
                                self,
                                "  %farg{label} = bitcast {} %v{} to {fp}",
                                llvm_type(ty),
                                arg.0
                            );
                            args.push(format!("{fp} %farg{label}"));
                        }
                        ValueType::Capability(_) => {}
                        _ => {
                            args.push(format!("{} %v{}", value_type(self.ir, self.ty(arg)), arg.0))
                        }
                    }
                }
                let name = symbol(function.0 as usize, self.entry);
                let args = args.join(", ");
                if result == "void" {
                    emit!(self, "  call void @{name}({args})");
                } else {
                    let dest = dest.expect("verified register return");
                    if self.ir.is_inline_enum(ty) {
                        emit!(self, "  %pair{} = call {result} @{name}({args})", dest.0);
                        self.join_call_result(dest);
                    } else if ty.is_float() {
                        emit!(self, "  %callfp{} = call {result} @{name}({args})", dest.0);
                        emit!(
                            self,
                            "  %v{} = bitcast {result} %callfp{} to {}",
                            dest.0,
                            dest.0,
                            llvm_type(ty)
                        );
                    } else {
                        emit!(self, "  %v{} = call {result} @{name}({args})", dest.0);
                    }
                }
            }
            Inst::StreamIo {
                dest,
                capability,
                buffer,
            } => {
                let ValueType::Capability(stream) = self.function.values[capability.0 as usize]
                else {
                    unreachable!("verified stream capability");
                };
                let name = crate::shared::stream_symbol(stream);
                self.intrinsics
                    .insert(format!("declare {{ i64, i64 }} @{name}(ptr, i64)"));
                emit!(
                    self,
                    "  %pair{} = call {{ i64, i64 }} @{name}(ptr %v{}, i64 %l{})",
                    dest.0,
                    buffer.0,
                    buffer.0
                );
                self.join_call_result(dest);
            }
            Inst::Application {
                dest,
                operation,
                argument,
                buffer,
            } => {
                self.intrinsics
                    .insert("declare i64 @__segel_application(i32, i64, ptr, i64)".into());
                let argument = if let Some(argument) = argument {
                    emit!(
                        self,
                        "  %hostarg{} = zext i32 %v{} to i64",
                        dest.0,
                        argument.0
                    );
                    format!("%hostarg{}", dest.0)
                } else {
                    "0".into()
                };
                let (pointer, length) = buffer.map_or_else(
                    || ("null".to_owned(), "0".to_owned()),
                    |buffer| (format!("%v{}", buffer.0), format!("%l{}", buffer.0)),
                );
                let raw = if operation.result() == Type::U64 {
                    "v"
                } else {
                    "host"
                };
                emit!(
                    self,
                    "  %{raw}{} = call i64 @__segel_application(i32 {}, i64 {argument}, ptr {pointer}, i64 {length})",
                    dest.0,
                    operation as u32
                );
                if operation.result() != Type::U64 {
                    emit!(
                        self,
                        "  %v{} = trunc i64 %host{} to {}",
                        dest.0,
                        dest.0,
                        llvm_type(operation.result())
                    );
                }
            }
            Inst::Allocate {
                dest: Value(dest),
                size: Value(size),
                span,
                box_slice,
                success,
            } => {
                let stride = u64::from(self.ir.storage_size(self.ty(Value(dest))));
                self.intrinsics
                    .insert("declare ptr @__segel_alloc(i64)".into());
                let header = if box_slice {
                    segel_core::BOX_SLICE_HEADER
                } else {
                    0
                };
                if let Some(budget) = self.ir.heap_limit().checked_sub(header) {
                    emit!(
                        self,
                        "  %within{dest} = icmp ule i64 %v{size}, {}",
                        budget / stride
                    );
                } else {
                    emit!(self, "  %within{dest} = or i1 false, false");
                }
                if success.is_none() {
                    self.guard(
                        &format!("%within{dest}"),
                        segel_ir::ALLOCATION_FAILURE,
                        span,
                    );
                }
                let bytes = if box_slice {
                    let label = self.fresh();
                    let bytes = self.slice_size(label, &format!("%v{size}"), stride as u32);
                    emit!(self, "  %bytes{dest} = add i64 {bytes}, 0");
                    self.slice_owners.insert(dest);
                    format!("%bytes{dest}")
                } else if stride == 1 {
                    format!("%v{size}")
                } else {
                    emit!(self, "  %bytes{dest} = mul i64 %v{size}, {stride}");
                    format!("%bytes{dest}")
                };
                let pointer = if box_slice {
                    format!("%allocation{dest}")
                } else {
                    format!("%v{dest}")
                };
                if let Some(Value(success)) = success {
                    emit!(
                        self,
                        "  br i1 %within{dest}, label %allocate{dest}, label %limit{dest}"
                    );
                    emit!(self, "allocate{dest}:");
                    emit!(
                        self,
                        "  %raw_alloc{dest} = call ptr @__segel_alloc(i64 {bytes})"
                    );
                    emit!(self, "  br label %allocation_join{dest}");
                    emit!(self, "limit{dest}:");
                    emit!(self, "  br label %allocation_join{dest}");
                    emit!(self, "allocation_join{dest}:");
                    emit!(
                        self,
                        "  {pointer} = phi ptr [ %raw_alloc{dest}, %allocate{dest} ], [ null, %limit{dest} ]"
                    );
                    emit!(self, "  %allocated{dest} = icmp ne ptr {pointer}, null");
                    emit!(self, "  %v{success} = zext i1 %allocated{dest} to i8");
                } else {
                    emit!(self, "  {pointer} = call ptr @__segel_alloc(i64 {bytes})");
                    emit!(self, "  %allocated{dest} = icmp ne ptr {pointer}, null");
                    self.guard(
                        &format!("%allocated{dest}"),
                        segel_ir::ALLOCATION_FAILURE,
                        span,
                    );
                }
                emit!(self, "  store ptr {pointer}, ptr %owner{dest}, align 8");
                emit!(self, "  %l{dest} = add i64 %v{size}, 0");
                if box_slice {
                    emit!(
                        self,
                        "  %v{dest} = getelementptr i8, ptr {pointer}, i64 {header}"
                    );
                }
            }
            Inst::Release {
                owner: Value(owner),
            } => {
                self.intrinsics
                    .insert("declare void @__segel_release(ptr, i64)".into());
                let label = self.fresh();
                emit!(
                    self,
                    "  %active{label} = load ptr, ptr %owner{owner}, align 8"
                );
                let bytes = if !self.slice_owners.contains(&owner)
                    && self.ir.storage_size(self.ty(Value(owner))) == 1
                {
                    format!("%l{owner}")
                } else {
                    format!("%bytes{owner}")
                };
                emit!(
                    self,
                    "  call void @__segel_release(ptr %active{label}, i64 {bytes})"
                );
                emit!(self, "  store ptr null, ptr %owner{owner}, align 8");
            }
            Inst::Guard {
                condition: Value(condition),
                kind,
                span,
            } => {
                let test = self.next_label;
                emit!(self, "  %guard{test} = icmp ne i8 %v{condition}, 0");
                self.guard(&format!("%guard{test}"), kind, span);
            }
            Inst::Address {
                dest: Value(dest),
                base,
                index: Value(index),
                access,
                span,
                bounds_proven,
            } => {
                let (ptr, length, element) = self.memory(base);
                if !bounds_proven {
                    let count = self.ir.storage_size(access) / self.ir.storage_size(element);
                    if count == 1 {
                        emit!(self, "  %bounds{dest} = icmp ult i64 %v{index}, {length}");
                    } else {
                        emit!(self, "  %long{dest} = icmp uge i64 {length}, {count}");
                        emit!(self, "  %lim{dest} = sub i64 {length}, {count}");
                        emit!(self, "  %within{dest} = icmp ule i64 %v{index}, %lim{dest}");
                        emit!(self, "  %bounds{dest} = and i1 %long{dest}, %within{dest}");
                    }
                    self.guard(&format!("%bounds{dest}"), Trap::IndexOutOfBounds, span);
                }
                emit!(
                    self,
                    "  %v{dest} = getelementptr {}, ptr {ptr}, i64 %v{index}",
                    self.element_type(element)
                );
            }
            Inst::Borrow {
                dest: Value(dest),
                base,
                range,
                span,
                ..
            } => {
                let (ptr, length, element) = self.memory(base);
                if let Some((Value(start), Value(end))) = range {
                    emit!(self, "  %ordered{dest} = icmp ule i64 %v{start}, %v{end}");
                    emit!(self, "  %within{dest} = icmp ule i64 %v{end}, {length}");
                    emit!(
                        self,
                        "  %bounds{dest} = and i1 %ordered{dest}, %within{dest}"
                    );
                    self.guard(&format!("%bounds{dest}"), Trap::IndexOutOfBounds, span);
                    emit!(
                        self,
                        "  %v{dest} = getelementptr {}, ptr {ptr}, i64 %v{start}",
                        self.element_type(element)
                    );
                    emit!(self, "  %l{dest} = sub i64 %v{end}, %v{start}");
                } else {
                    emit!(self, "  %v{dest} = getelementptr i8, ptr {ptr}, i64 0");
                    emit!(self, "  %l{dest} = or i64 {length}, 0");
                }
            }
            Inst::ViewLength {
                dest: Value(dest),
                view: Value(view),
            } => {
                emit!(self, "  %v{dest} = or i64 %l{view}, 0");
            }
            Inst::Load {
                dest,
                address,
                order,
            } => {
                let ty = self.ty(address);
                let address = format!("%v{}", address.0);
                if self.ir.indirect_layout(ty).is_some() {
                    self.copy_aggregate(ty, &format!("%v{}", dest.0), &address);
                } else {
                    self.load_bits(dest, ty, &address, order);
                }
            }
            Inst::Store {
                address,
                value,
                order,
            } => {
                self.store_at(self.ty(address), value, &format!("%v{}", address.0), order);
            }
            Inst::ArrayEqual {
                dest: Value(dest),
                left,
                right,
            } => {
                let info = self.function.arrays[left];
                let bytes = u64::from(info.stride(self.ir)) * u64::from(info.length);
                self.intrinsics
                    .insert("declare i32 @memcmp(ptr, ptr, i64)".into());
                emit!(
                    self,
                    "  %diff{dest} = call i32 @memcmp(ptr %array{left}, ptr %array{right}, i64 {bytes})"
                );
                emit!(self, "  %equal{dest} = icmp eq i32 %diff{dest}, 0");
                emit!(self, "  %v{dest} = zext i1 %equal{dest} to i8");
            }
            Inst::Fill { array, value } => self.fill(array, value),
            Inst::InitArray {
                array,
                ref elements,
            } => {
                let info = self.function.arrays[array];
                let ty = self.element_type(info.element);
                let batch = self.fresh();
                for (index, &element) in elements.iter().enumerate() {
                    let address = format!("%init{batch}_{index}");
                    emit!(
                        self,
                        "  {address} = getelementptr {ty}, ptr %array{array}, i64 {index}"
                    );
                    self.store_at(info.element, element, &address, ByteOrder::Little);
                }
            }
            Inst::InitBytes { array, ref bytes } => {
                if !bytes.is_empty() {
                    let mut encoded = String::with_capacity(bytes.len() * 3);
                    for byte in bytes {
                        write!(encoded, "\\{byte:02X}").unwrap();
                    }
                    emit!(
                        self,
                        "  store [{} x i8] c\"{encoded}\", ptr %array{array}, align 1",
                        bytes.len()
                    );
                }
            }
        }
    }

    fn swap(&mut self, ty: &str, target: &str, input: &str) {
        self.intrinsics
            .insert(format!("declare {ty} @llvm.bswap.{ty}({ty})"));
        emit!(
            self,
            "  {target} = call {ty} @llvm.bswap.{ty}({ty} {input})"
        );
    }

    fn fill(&mut self, array: usize, value: Value) {
        let info = self.function.arrays[array];
        if info.length == 0 {
            return;
        }
        let n = self.fresh();
        let ty = self.element_type(info.element);
        emit!(self, "  br label %fill_start{n}");
        emit!(self, "fill_start{n}:");
        emit!(self, "  br label %fill{n}");
        emit!(self, "fill{n}:");
        emit!(
            self,
            "  %fill_i{n} = phi i64 [0, %fill_start{n}], [%fill_next{n}, %fill{n}]"
        );
        emit!(
            self,
            "  %fill_ptr{n} = getelementptr {ty}, ptr %array{array}, i64 %fill_i{n}"
        );
        self.store_at(
            info.element,
            value,
            &format!("%fill_ptr{n}"),
            ByteOrder::Little,
        );
        emit!(self, "  %fill_next{n} = add i64 %fill_i{n}, 1");
        emit!(
            self,
            "  %fill_done{n} = icmp eq i64 %fill_next{n}, {}",
            info.length
        );
        emit!(
            self,
            "  br i1 %fill_done{n}, label %fill_exit{n}, label %fill{n}"
        );
        emit!(self, "fill_exit{n}:");
    }

    fn float_result(&mut self, dest: u32, ty: Type) {
        let fp = abi_scalar(ty);
        let int = llvm_type(ty);
        let nan = segel_ir::scalar::canonical_nan(ty);
        emit!(self, "  %nan{dest} = fcmp uno {fp} %fp{dest}, %fp{dest}");
        emit!(self, "  %raw{dest} = bitcast {fp} %fp{dest} to {int}");
        emit!(
            self,
            "  %v{dest} = select i1 %nan{dest}, {int} {nan}, {int} %raw{dest}"
        );
    }

    fn float_binary(&mut self, dest: u32, op: Binary, left: Value, right: Value) {
        use Binary::*;
        let ty = self.ty(left);
        let fp = abi_scalar(ty);
        let int = llvm_type(ty);
        emit!(self, "  %fx{dest} = bitcast {int} %v{} to {fp}", left.0);
        emit!(self, "  %fy{dest} = bitcast {int} %v{} to {fp}", right.0);
        let opcode = match op {
            Eq => "fcmp oeq",
            Ne => "fcmp une",
            Lt => "fcmp olt",
            Le => "fcmp ole",
            Gt => "fcmp ogt",
            Ge => "fcmp oge",
            Add => "fadd",
            Sub => "fsub",
            Mul => "fmul",
            Div => "fdiv",
            _ => unreachable!("verified float operator"),
        };
        emit!(self, "  %fp{dest} = {opcode} {fp} %fx{dest}, %fy{dest}");
        if segel_ir::comparison(op) {
            emit!(self, "  %v{dest} = zext i1 %fp{dest} to i8");
        } else if self.observed_bits[dest as usize] {
            self.float_result(dest, ty);
        } else {
            emit!(self, "  %v{dest} = bitcast {fp} %fp{dest} to {int}");
        }
    }

    fn float_cast(&mut self, dest: u32, target: Type, input: Value, bitcast: bool, span: Span) {
        let source = self.ty(input);
        let int = llvm_type(source);
        let src = abi_scalar(source);
        let dst = abi_scalar(target);
        if bitcast {
            emit!(self, "  %v{dest} = or {int} %v{}, 0", input.0);
        } else if !source.is_float() {
            let op = if source.signed() { "sitofp" } else { "uitofp" };
            emit!(self, "  %fp{dest} = {op} {src} %v{} to {dst}", input.0);
            emit!(
                self,
                "  %v{dest} = bitcast {dst} %fp{dest} to {}",
                llvm_type(target)
            );
        } else {
            emit!(self, "  %fx{dest} = bitcast {int} %v{} to {src}", input.0);
            if target.is_float() {
                let op = if target == Type::F64 {
                    "fpext"
                } else {
                    "fptrunc"
                };
                emit!(self, "  %fp{dest} = {op} {src} %fx{dest} to {dst}");
                self.float_result(dest, target);
                return;
            }
            let (lo, inclusive, hi) = segel_ir::scalar::float_bounds(source, target);
            let cc = if inclusive { "oge" } else { "ogt" };
            emit!(
                self,
                "  %low{dest} = fcmp {cc} {src} %fx{dest}, bitcast ({int} {lo} to {src})"
            );
            emit!(
                self,
                "  %high{dest} = fcmp olt {src} %fx{dest}, bitcast ({int} {hi} to {src})"
            );
            emit!(self, "  %fits{dest} = and i1 %low{dest}, %high{dest}");
            self.guard(&format!("%fits{dest}"), Trap::ConversionOutOfRange, span);
            let op = if target.signed() { "fptosi" } else { "fptoui" };
            emit!(self, "  %v{dest} = {op} {src} %fx{dest} to {dst}");
        }
    }

    fn binary(&mut self, dest: u32, operator: Binary, left: Value, right: Value) {
        if self.ty(left).is_float() {
            return self.float_binary(dest, operator, left, right);
        }
        use Binary::*;
        if let Some(layout) = self.ir.indirect_layout(self.ty(left)) {
            self.intrinsics
                .insert("declare i32 @memcmp(ptr, ptr, i64)".into());
            emit!(
                self,
                "  %enum_cmp{dest} = call i32 @memcmp(ptr %v{}, ptr %v{}, i64 {})",
                left.0,
                right.0,
                layout.size
            );
            let op = if operator == Eq { "eq" } else { "ne" };
            emit!(self, "  %cmp{dest} = icmp {op} i32 %enum_cmp{dest}, 0");
            emit!(self, "  %v{dest} = zext i1 %cmp{dest} to i8");
            return;
        }
        let signed = self.ty(left).signed();
        let ty = llvm_type(self.ty(left));
        let a = left.0;
        let b = if matches!(operator, Shl | Shr) && ty != "i64" {
            emit!(
                self,
                "  %shift_count{dest} = trunc i64 %v{} to {ty}",
                right.0
            );
            format!("%shift_count{dest}")
        } else {
            format!("%v{}", right.0)
        };
        let op = match operator {
            WrappingAdd => "add",
            WrappingSub => "sub",
            WrappingMul => "mul",
            Div if signed => "sdiv",
            Div => "udiv",
            Rem if signed => "srem",
            Rem => "urem",
            And | BitAnd => "and",
            Or | BitOr => "or",
            BitXor => "xor",
            Shl => "shl",
            Shr if signed => "ashr",
            Shr => "lshr",
            Eq => "icmp eq",
            Ne => "icmp ne",
            Lt if signed => "icmp slt",
            Lt => "icmp ult",
            Le if signed => "icmp sle",
            Le => "icmp ule",
            Gt if signed => "icmp sgt",
            Gt => "icmp ugt",
            Ge if signed => "icmp sge",
            Ge => "icmp uge",
            RotateLeft | RotateRight => {
                let op = if operator == RotateLeft {
                    "fshl"
                } else {
                    "fshr"
                };
                let name = format!("@llvm.{op}.{ty}");
                self.intrinsics
                    .insert(format!("declare {ty} {name}({ty}, {ty}, {ty})"));
                emit!(
                    self,
                    "  %v{dest} = call {ty} {name}({ty} %v{a}, {ty} %v{a}, {ty} {b})"
                );
                return;
            }
            Add | Sub | Mul | SaturatingAdd | SaturatingSub | Min | Max => {
                unreachable!("verified IR")
            }
        };
        if segel_ir::comparison(operator) {
            emit!(self, "  %cmp{dest} = {op} {ty} %v{a}, {b}");
            emit!(self, "  %v{dest} = zext i1 %cmp{dest} to i8");
        } else {
            emit!(self, "  %v{dest} = {op} {ty} %v{a}, {b}");
        }
    }
}
