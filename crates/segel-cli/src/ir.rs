use std::{
    collections::BTreeSet,
    ffi::OsString,
    fmt::Write as _,
    io::{self, Read},
    path::Path,
};

use segel_core::{Capabilities, Host, Parameter, Type, Value as CoreValue};
use segel_ir::{
    Instruction as Inst, IrFunction, MemoryBase, Module as IrModule, StructBase, Terminator,
    ValueType,
};
use segel_native::interpreter::{
    EnumPayload, EnumValue, ExecResult, ExecutionLimits, FieldValue, Fields, Input as Argument,
    Interpreter, Invocation, Mutation, ObservationOptions, Observations, RuntimeValue, SliceValue,
};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::{
    Input, USAGE,
    session::{
        MAX_REQUEST_BYTES,
        probe::{ApplicationSpec, IO_LIMIT, Streams},
    },
};

pub fn emit(arguments: &[OsString]) -> Result<(), u8> {
    let mut json_output = false;
    let mut optimize = false;
    let mut selected = None;
    let mut path = None;
    for arg in arguments {
        if arg == "--json" {
            json_output = true;
        } else if arg == "--opt" {
            optimize = true;
        } else if let Some(name) = arg.to_str().and_then(|arg| arg.strip_prefix("--function=")) {
            selected = Some(name);
        } else if path.replace(Path::new(arg)).is_some() {
            eprintln!("{USAGE}");
            return Err(2);
        }
    }
    let Some(path) = path else {
        eprintln!("{USAGE}");
        return Err(2);
    };
    let module = Input::read(path)?.check(false)?;
    let mut ir = segel_native::lower_to_ir(&module).map_err(|error| {
        eprintln!("{}: {error}", path.display());
        1
    })?;
    let diagnostics = optimize.then(|| {
        segel_ir::optimize::functions(&mut ir, |name| selected.is_none_or(|target| name == target))
    });
    let functions: Vec<_> = ir
        .functions
        .iter()
        .enumerate()
        .filter(|(_, function)| selected.is_none_or(|name| function.name == name))
        .collect();
    if let Some(name) = selected
        && functions.is_empty()
    {
        eprintln!("unknown function `{name}`");
        return Err(2);
    }
    if json_output {
        let entries: Vec<_> = functions.iter().map(|(index, function)| {
            json!({"id": index, "function": function, "optimization": diagnostics.as_ref().map(|reports| reports[*index])})
        }).collect();
        let mut output = json!({"version": 2, "entry": ir.entry, "structs": ir.structs, "enums": ir.enums,
                                "streams": ir.streams, "heap_limit": ir.heap_limit(), "functions": entries});
        if !ir.capabilities.is_empty() {
            output["capabilities"] = json!(ir.capabilities);
        }
        if !ir.wide_enums.is_empty() {
            output["wide_enums"] = json!(ir.wide_enums);
        }
        if let Some(heap_budget) = ir.heap_budget {
            output["heap_budget"] = json!(heap_budget);
        }
        if selected.is_some() {
            let (target, function) = functions[0];
            let callees: BTreeSet<_> = function
                .blocks
                .iter()
                .flat_map(|block| &block.instructions)
                .filter_map(Inst::called_function)
                .map(|callee| callee.0)
                .filter(|&callee| callee as usize != target)
                .collect();
            output["callees"] = Value::Array(callees.into_iter().map(|id| {
                let function = &ir.functions[id as usize];
                json!({"id": id, "name": function.name, "parameters": function.parameters, "result": function.result})
            }).collect());
        }
        println!("{output}");
    } else {
        let mut output = String::new();
        if let Some(entry) = ir.entry {
            writeln!(output, "entry @{}", entry.0).unwrap();
        }
        for (id, structure) in ir.structs.iter().enumerate() {
            let Some(structure) = structure else {
                continue;
            };
            let fields = structure
                .fields
                .iter()
                .map(|field| format!("{}: {:?} @{}", field.name, field.ty, field.offset))
                .collect::<Vec<_>>()
                .join(", ");
            writeln!(output, "struct #{id} {} {{ {fields} }}", structure.name).unwrap();
        }
        for (id, layout) in ir.enums.iter().enumerate() {
            let Some(layout) = layout else { continue };
            let variants = layout
                .variants
                .iter()
                .map(|variant| match variant.payload {
                    Some(ty) => format!("{}({ty:?})", variant.name),
                    None => variant.name.clone(),
                })
                .collect::<Vec<_>>()
                .join(", ");
            writeln!(output, "enum #{id} {} {{ {variants} }}", layout.name).unwrap();
        }
        for (index, function) in functions {
            if let Some(report) = diagnostics.as_ref().map(|reports| reports[index]) {
                if report.empty_drops_removed != 0 {
                    writeln!(
                        output,
                        "; {} empty drops removed",
                        report.empty_drops_removed
                    )
                    .unwrap();
                }
                writeln!(
                    output,
                    "; {} constants folded, {} guards removed, {} bounds checks removed",
                    report.constants_folded, report.guards_removed, report.bounds_checks_removed,
                )
                .unwrap();
            }
            write_function(&mut output, &ir, index, function);
        }
        print!("{output}");
    }
    Ok(())
}

fn write_function(out: &mut String, ir: &IrModule, index: usize, function: &IrFunction) {
    let parameters = function
        .parameters
        .iter()
        .enumerate()
        .map(|(index, ty)| format!("%{index}: {ty:?}"))
        .collect::<Vec<_>>()
        .join(", ");
    writeln!(
        out,
        "fn @{} {}({parameters}) -> {:?} {{",
        index, function.name, function.result
    )
    .unwrap();
    for (slot, ty) in function.locals.iter().enumerate() {
        writeln!(out, "  local l{slot}: {ty:?}").unwrap();
    }
    for (slot, array) in function.arrays.iter().enumerate() {
        writeln!(
            out,
            "  array a{slot}: [{:?}; {}]",
            array.element, array.length
        )
        .unwrap();
    }
    for (index, block) in function.blocks.iter().enumerate() {
        writeln!(out, "b{index}:").unwrap();
        for instruction in &block.instructions {
            out.push_str("  ");
            if let Some(dest) = instruction.destination() {
                let ty = match function.values[dest.0 as usize] {
                    ValueType::Scalar(ty) => format!("{ty:?}"),
                    ValueType::Address(view) => format!("address({view:?})"),
                    ValueType::View(view) => format!("view({view:?})"),
                    ValueType::Capability(stream) => format!("capability({stream:?})"),
                };
                write!(out, "%{}: {ty}", dest.0).unwrap();
                if let Inst::Overflow { overflow, .. } = *instruction {
                    write!(out, ", %{}: Bool", overflow.0).unwrap();
                }
                if let Inst::Allocate {
                    success: Some(success),
                    ..
                } = *instruction
                {
                    write!(out, ", %{}: Bool", success.0).unwrap();
                }
                out.push_str(" = ");
            }
            match *instruction {
                Inst::Constant { bits, .. } => writeln!(out, "const {bits}"),
                Inst::ReadLocal { slot, .. } => writeln!(out, "read l{slot}"),
                Inst::MoveLocal { slot, .. } => writeln!(out, "move l{slot}"),
                Inst::WriteLocal { slot, value } => writeln!(out, "write l{slot}, %{}", value.0),
                Inst::InitBoxSlot { slot } => writeln!(out, "init_box_slot l{slot}"),
                Inst::DropBoxSlot { slot } => writeln!(out, "drop_box_slot l{slot}"),
                Inst::DropBox { value } => writeln!(out, "drop_box %{}", value.0),
                Inst::AdoptBox { allocation, .. } => writeln!(out, "adopt_box %{}", allocation.0),
                Inst::OpenBox { owner, .. } => writeln!(out, "open_box %{}", owner.0),
                Inst::BorrowBox {
                    slot,
                    mutable,
                    ref path,
                    ..
                } => {
                    let mode = if mutable { "exclusive" } else { "shared" };
                    let place = field_place(StructBase::Local(slot), path);
                    writeln!(out, "borrow_box {mode} {place}")
                }
                Inst::EndBoxBorrow { view } => writeln!(out, "end_box_borrow %{}", view.0),
                Inst::Unary {
                    operator, input, ..
                } => writeln!(out, "{operator:?} %{}", input.0),
                Inst::Binary {
                    operator,
                    left,
                    right,
                    ..
                } => writeln!(out, "{operator:?} %{}, %{}", left.0, right.0),
                Inst::CheckedBinary {
                    operator,
                    left,
                    right,
                    span,
                    ..
                } => writeln!(
                    out,
                    "{operator:?}.checked %{}, %{} @{}..{}",
                    left.0, right.0, span.start, span.end
                ),
                Inst::Overflow {
                    operator,
                    left,
                    right,
                    ..
                } => writeln!(out, "{operator:?}.overflow %{}, %{}", left.0, right.0),
                Inst::FloatCast { input, bitcast, .. } => writeln!(
                    out,
                    "{} %{}",
                    if bitcast { "bit_cast" } else { "float_cast" },
                    input.0
                ),
                Inst::Convert { input, .. } => writeln!(out, "convert %{}", input.0),
                Inst::Select {
                    condition, yes, no, ..
                } => {
                    writeln!(out, "select %{}, %{}, %{}", condition.0, yes.0, no.0)
                }
                Inst::PackStruct { ref fields, .. } => {
                    let operands = fields
                        .iter()
                        .map(|value| format!("%{}", value.0))
                        .collect::<Vec<_>>()
                        .join(", ");
                    writeln!(out, "pack ({operands})")
                }
                Inst::ExtractField { base, field, .. } => {
                    writeln!(out, "field %{}.{}", base.0, field)
                }
                Inst::ReplaceField {
                    base, field, value, ..
                } => writeln!(out, "replace %{}.{}, %{}", base.0, field, value.0),
                Inst::ExchangeField {
                    slot, field, value, ..
                } => {
                    writeln!(out, "exchange_field local{slot}.{field}, %{}", value.0)
                }
                Inst::ReadField { base, ref path, .. } => {
                    writeln!(out, "read_field {}", field_place(base, path))
                }
                Inst::WriteField {
                    base,
                    ref path,
                    value,
                } => {
                    writeln!(out, "write_field {}, %{}", field_place(base, path), value.0)
                }
                Inst::PackVariant { tag, payload, .. } => match payload {
                    Some(payload) => writeln!(out, "variant {tag}, %{}", payload.0),
                    None => writeln!(out, "variant {tag}"),
                },
                Inst::EnumTag { input, .. } => writeln!(out, "tag %{}", input.0),
                Inst::VariantPayload { input, tag, .. } => {
                    writeln!(out, "payload %{}, {tag}", input.0)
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
                    let args = arguments
                        .iter()
                        .map(|arg| format!("%{}", arg.0))
                        .collect::<Vec<_>>()
                        .join(", ");
                    let name = &ir.functions[function.0 as usize].name;
                    if let Inst::CallInto { slot, .. } = *instruction {
                        writeln!(out, "call @{} {name}({args}) -> l{slot}", function.0)
                    } else {
                        writeln!(out, "call @{} {name}({args})", function.0)
                    }
                }
                Inst::StreamIo {
                    capability, buffer, ..
                } => {
                    writeln!(out, "stream %{}, %{}", capability.0, buffer.0)
                }
                Inst::Application {
                    operation,
                    argument,
                    buffer,
                    ..
                } => {
                    let operands: String = argument
                        .into_iter()
                        .chain(buffer)
                        .map(|value| format!(" %{}", value.0))
                        .collect();
                    writeln!(out, "application {operation:?}{operands}")
                }
                Inst::Allocate {
                    size,
                    span,
                    box_slice,
                    ..
                } => {
                    let op = if box_slice {
                        "allocate_box_slice"
                    } else {
                        "allocate"
                    };
                    writeln!(out, "{op} %{} @{}..{}", size.0, span.start, span.end)
                }
                Inst::Release { owner } => writeln!(out, "release %{}", owner.0),
                Inst::Guard {
                    condition,
                    kind,
                    span,
                } => writeln!(
                    out,
                    "guard %{}, {kind:?} @{}..{}",
                    condition.0, span.start, span.end
                ),
                Inst::Address {
                    base,
                    index,
                    span,
                    bounds_proven,
                    ..
                } => {
                    let operation = if bounds_proven {
                        "address.proven"
                    } else {
                        "address"
                    };
                    writeln!(
                        out,
                        "{operation} {}[%{}] @{}..{}",
                        memory_name(base),
                        index.0,
                        span.start,
                        span.end
                    )
                }
                Inst::Borrow {
                    base, range, span, ..
                } => {
                    let base = memory_name(base);
                    let range = range
                        .map(|(start, end)| format!("[%{}..%{}]", start.0, end.0))
                        .unwrap_or_default();
                    writeln!(out, "borrow {base}{range} @{}..{}", span.start, span.end)
                }
                Inst::ViewLength { view, .. } => writeln!(out, "length %{}", view.0),
                Inst::Load { address, order, .. } => writeln!(out, "load.{order:?} %{}", address.0),
                Inst::Store {
                    address,
                    value,
                    order,
                } => writeln!(out, "store.{order:?} %{}, %{}", address.0, value.0),
                Inst::ArrayEqual { left, right, .. } => writeln!(out, "equal a{left}, a{right}"),
                Inst::Fill { array, value } => writeln!(out, "fill a{array}, %{}", value.0),
                Inst::InitArray {
                    array,
                    ref elements,
                } => {
                    let args = elements
                        .iter()
                        .map(|arg| format!("%{}", arg.0))
                        .collect::<Vec<_>>()
                        .join(", ");
                    writeln!(out, "init a{array}, [{args}]")
                }
                Inst::InitBytes { array, ref bytes } => {
                    write!(out, "bytes a{array}, {} [", bytes.len()).unwrap();
                    for (index, byte) in bytes.iter().take(16).enumerate() {
                        if index != 0 {
                            out.push(' ');
                        }
                        write!(out, "{byte:02x}").unwrap();
                    }
                    if bytes.len() > 16 {
                        out.push_str(" …");
                    }
                    writeln!(out, "]")
                }
            }
            .unwrap();
        }
        match block.terminator {
            Terminator::Return { value } => writeln!(out, "  return %{}", value.0),
            Terminator::Jump { target } => writeln!(out, "  jump b{}", target.0),
            Terminator::Branch { condition, yes, no } => {
                writeln!(out, "  branch %{}, b{}, b{}", condition.0, yes.0, no.0)
            }
        }
        .unwrap();
    }
    out.push_str("}\n");
}

fn memory_name(base: MemoryBase) -> String {
    match base {
        MemoryBase::Array(slot) => format!("a{slot}"),
        MemoryBase::View(view) => format!("%{}", view.0),
    }
}

fn field_place(base: StructBase, path: &[usize]) -> String {
    let mut place = match base {
        StructBase::Local(slot) => format!("l{slot}"),
        StructBase::Address(value) => format!("%{}", value.0),
    };
    for field in path {
        write!(place, ".{field}").unwrap();
    }
    place
}

#[derive(Deserialize)]
pub(crate) struct Batch {
    function: String,
    cases: Vec<Case>,
    #[serde(default)]
    optimized: bool,
    #[serde(default)]
    first_failure: bool,
    observe: Option<ObservationOptions>,
    limits: Option<ExecutionLimits>,
}

#[derive(Deserialize)]
struct Case {
    #[serde(default)]
    args: Vec<Value>,
    expect: Option<ExecResult>,
    expect_mutated: Option<Vec<Mutation>>,
    host: Option<HostSpec>,
    expect_stdout: Option<Vec<u8>>,
    expect_frames: Option<Vec<String>>,
    expect_pcm: Option<Vec<String>>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct HostSpec {
    #[serde(default)]
    input: Vec<u8>,
    chunk: Option<usize>,
    #[serde(default)]
    stdout_closed: bool,
    application: Option<ApplicationSpec>,
}

impl HostSpec {
    fn provider(&self, caps: &Capabilities) -> Result<Streams<'_>, String> {
        let chunk = self.chunk.unwrap_or(IO_LIMIT);
        if self.input.len() > IO_LIMIT || !(1..=IO_LIMIT).contains(&chunk) {
            return Err(format!(
                "stream input and transfer limits are {IO_LIMIT} bytes"
            ));
        }
        let mut host = Streams::new(&self.input, chunk, self.stdout_closed);
        if let Some(spec) = &self.application {
            host.simulate(spec, caps)?;
        }
        Ok(host)
    }
}

#[derive(Serialize)]
struct CaseResult {
    result: ExecResult,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    mutated: Vec<Mutation>,
    #[serde(skip_serializing_if = "Option::is_none")]
    matched: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    observations: Option<Observations>,
    #[serde(skip_serializing_if = "Option::is_none")]
    host: Option<Value>,
}

impl CaseResult {
    fn passed(&self) -> bool {
        self.matched.unwrap_or_else(|| self.result.is_return())
    }
}

pub(crate) struct Engines {
    plain: Interpreter,
    optimized: std::cell::OnceCell<Interpreter>,
}

impl Engines {
    pub(crate) fn new(module: &segel_frontend::Module) -> Result<Self, String> {
        let ir = segel_native::lower_to_ir(module).map_err(|error| error.to_string())?;
        let plain = Interpreter::with_limits(ir, ExecutionLimits::default());
        Ok(Self {
            plain,
            optimized: std::cell::OnceCell::new(),
        })
    }

    pub(crate) fn refresh(
        &mut self,
        module: &segel_frontend::Module,
        indices: impl Iterator<Item = usize>,
        relocated: bool,
    ) -> Result<(), String> {
        for index in indices {
            let function = segel_ir::lower::lower_function(module, index)
                .ok_or("unknown revised function")?
                .map_err(|error| error.to_string())?;
            if let Some(engine) = self.optimized.get_mut() {
                let mut optimized = function.clone();
                segel_ir::optimize::optimize_function(&mut optimized);
                engine.replace_function(index, optimized)?;
            }
            self.plain.replace_function(index, function)?;
        }
        if relocated {
            self.plain.relocate_functions(&module.program().functions);
            if let Some(engine) = self.optimized.get_mut() {
                engine.relocate_functions(&module.program().functions);
            }
        }
        Ok(())
    }

    pub(crate) fn run(&self, batch: Batch) -> Result<(bool, Value), String> {
        if !(1..=256).contains(&batch.cases.len()) {
            return Err("a batch requires 1 to 256 cases".into());
        }
        if let Some(options) = batch.observe {
            options.validate()?;
        }
        let limits = batch.limits.unwrap_or_default();
        let ceiling = ExecutionLimits::default();
        if limits.fuel > ceiling.fuel
            || limits.max_depth > ceiling.max_depth
            || limits.memory_bytes > ceiling.memory_bytes
        {
            return Err(format!(
                "execution limits may use at most {} fuel, {} call frames, and {} bytes",
                ceiling.fuel, ceiling.max_depth, ceiling.memory_bytes
            ));
        }
        let (index, function) = self
            .plain
            .module()
            .functions
            .iter()
            .enumerate()
            .find(|(_, function)| function.name == batch.function)
            .ok_or_else(|| format!("unknown function `{}`", batch.function))?;
        let engine = if batch.optimized {
            self.optimized.get_or_init(|| {
                let mut ir = self.plain.module().clone();
                segel_ir::optimize::functions(&mut ir, |_| true);
                Interpreter::with_limits(ir, ExecutionLimits::default())
            })
        } else {
            &self.plain
        };
        let types = &function.parameters;
        let results = batch.cases.into_iter().map(|case| {
            let args = if case.args.len() != types.len() {
                Err(format!(
                    "expected {} arguments, got {}",
                    types.len(),
                    case.args.len()
                ))
            } else {
                types
                    .iter()
                    .zip(case.args)
                    .enumerate()
                    .map(|(index, (&parameter, value))| {
                        convert_arg(parameter, &value, engine.module())
                            .ok_or_else(|| format!("argument {index} does not fit {parameter:?}"))
                    })
                    .collect::<Result<Vec<_>, _>>()
            };
            let host = case
                .host
                .as_ref()
                .map(|host| host.provider(&engine.module().capabilities))
                .transpose();
            let (Invocation { result, mutated }, observations, host) =
                match args.and_then(|args| Ok((args, host?))) {
                    Ok((args, mut host)) => {
                        let (invocation, observations) = engine.invoke_bounded(
                            index,
                            args,
                            limits,
                            host.as_mut().map(|host| host as &mut dyn Host),
                            batch.observe,
                        );
                        (invocation, observations, host)
                    }
                    Err(error) => (
                        Invocation {
                            result: ExecResult::InvalidInvocation(error),
                            mutated: Vec::new(),
                        },
                        None,
                        None,
                    ),
                };
            let matched = if case.expect.is_some()
                || case.expect_mutated.is_some()
                || case.expect_stdout.is_some()
                || case.expect_frames.is_some()
                || case.expect_pcm.is_some()
            {
                Some(
                    case.expect
                        .map_or(result.is_return(), |expected| result == expected)
                        && case
                            .expect_mutated
                            .is_none_or(|expected| mutated == expected)
                        && case.expect_stdout.is_none_or(|expected| {
                            host.as_ref().is_some_and(|host| host.output() == expected)
                        })
                        && case.expect_frames.is_none_or(|expected| {
                            host.as_ref()
                                .and_then(Streams::frames)
                                .is_some_and(|frames| frames == expected)
                        })
                        && case.expect_pcm.is_none_or(|expected| {
                            host.as_ref()
                                .and_then(Streams::pcm)
                                .is_some_and(|pcm| pcm == expected)
                        }),
                )
            } else {
                None
            };
            CaseResult {
                matched,
                result,
                mutated,
                observations,
                host: host.as_ref().map(Streams::report),
            }
        });
        let (passed, mut report) = if batch.first_failure {
            let mut tested = 0;
            let mut failure = None;
            for case in results {
                tested += 1;
                if !case.passed() {
                    failure = Some(json!({"index": tested - 1, "case": case}));
                    break;
                }
            }
            let passed = failure.is_none();
            (
                passed,
                json!({"passed": passed, "tested": tested, "failure": failure}),
            )
        } else {
            let results: Vec<_> = results.collect();
            let passed = results.iter().all(CaseResult::passed);
            (passed, json!({"passed": passed, "cases": results}))
        };
        if batch.limits.is_some() {
            report["limits"] = json!(limits);
        }
        Ok((passed, report))
    }
}

fn convert_arg(parameter: Parameter, value: &Value, module: &segel_ir::Module) -> Option<Argument> {
    match parameter {
        Parameter::Scalar(ty @ Type::Struct(_)) => {
            aggregate_arg(ty, value, module).map(Argument::Aggregate)
        }
        Parameter::Scalar(ty @ Type::Enum(_)) => enum_arg(ty, value, module).map(Argument::Variant),
        Parameter::Scalar(ty) => scalar_arg(ty, value).map(Argument::Scalar),
        Parameter::View(view) => {
            let values = if let Some(items) = value.as_array() {
                items
                    .iter()
                    .map(|item| match view.element {
                        Type::Struct(_) => {
                            aggregate_arg(view.element, item, module).map(SliceValue::Aggregate)
                        }
                        Type::Enum(_) => {
                            enum_arg(view.element, item, module).map(SliceValue::Variant)
                        }
                        ty => scalar_arg(ty, item).map(SliceValue::Scalar),
                    })
                    .collect::<Option<Vec<_>>>()?
            } else if view.element == Type::U8 {
                let hex = value.get("hex")?.as_str()?;
                if !hex.is_ascii() || !hex.len().is_multiple_of(2) {
                    return None;
                }
                (0..hex.len())
                    .step_by(2)
                    .map(|index| {
                        u8::from_str_radix(&hex[index..index + 2], 16)
                            .ok()
                            .map(|byte| SliceValue::Scalar(RuntimeValue::U8(byte)))
                    })
                    .collect::<Option<Vec<_>>>()?
            } else {
                return None;
            };
            Some(Argument::Slice(values))
        }
        Parameter::Stream(stream) => serde_json::from_value(value.clone())
            .ok()
            .filter(|provided| *provided == stream)
            .map(Argument::Capability),
    }
}

fn enum_arg(ty: Type, value: &Value, module: &segel_ir::Module) -> Option<EnumValue> {
    let args = value.as_object()?;
    let variant = args.get("variant")?.as_str()?;
    let declaration = module
        .enum_type(ty)?
        .variants
        .iter()
        .find(|candidate| candidate.name == variant)?;
    let payload = match (declaration.payload, args.get("payload")) {
        (None, None) if args.len() == 1 => None,
        (Some(ty), Some(value)) if args.len() == 2 => Some(match ty {
            Type::Enum(_) => EnumPayload::Variant(Box::new(enum_arg(ty, value, module)?)),
            Type::Struct(_) => EnumPayload::Aggregate(aggregate_arg(ty, value, module)?),
            _ => EnumPayload::Scalar(scalar_arg(ty, value)?),
        }),
        _ => return None,
    };
    Some(EnumValue {
        variant: variant.to_owned(),
        payload,
    })
}

fn aggregate_arg(ty: Type, value: &Value, module: &segel_ir::Module) -> Option<Fields> {
    let fields = value.as_object()?;
    let layout = module.struct_type(ty)?;
    if fields.len() != layout.fields.len() {
        return None;
    }
    layout
        .fields
        .iter()
        .map(|field| {
            let raw = fields.get(&field.name)?;
            let value = match field.ty {
                Type::Struct(_) => FieldValue::Struct(aggregate_arg(field.ty, raw, module)?),
                Type::Enum(_) => FieldValue::Variant(enum_arg(field.ty, raw, module)?),
                ty => FieldValue::Scalar(scalar_arg(ty, raw)?),
            };
            Some((field.name.clone(), value))
        })
        .collect()
}

fn scalar_arg(ty: Type, value: &Value) -> Option<RuntimeValue> {
    let core = match ty {
        Type::Unit if value.is_null() => CoreValue::Unit,
        Type::Bool => CoreValue::Bool(value.as_bool()?),
        Type::F32 => CoreValue::F32(value.as_u64()?.try_into().ok()?),
        Type::F64 => CoreValue::F64(value.as_u64()?),
        _ => {
            let width = ty.width()?;
            let mask = u64::MAX >> (64 - width);
            let bits = if ty.signed() {
                let signed = i128::from(value.as_i64()?);
                let bound = 1_i128 << (width - 1);
                if !(-bound..bound).contains(&signed) {
                    return None;
                }
                signed as u64 & mask
            } else {
                value.as_u64()?
            };
            CoreValue::Int(ty, bits)
        }
    };
    RuntimeValue::from_core(&core)
}

pub fn test(arguments: &[OsString]) -> Result<(), u8> {
    let [path] = arguments else {
        eprintln!("{USAGE}");
        return Err(2);
    };
    let path = Path::new(path);
    let module = Input::read(path)?.check(false)?;
    let mut bytes = Vec::new();
    io::stdin()
        .take((MAX_REQUEST_BYTES + 1) as u64)
        .read_to_end(&mut bytes)
        .map_err(crate::session_failure)?;
    if bytes.len() > MAX_REQUEST_BYTES {
        eprintln!("IR test request is too large");
        return Err(2);
    }
    let batch = serde_json::from_slice(&bytes).map_err(|error| {
        eprintln!("invalid IR test request: {error}");
        2
    })?;
    let (passed, reply) = Engines::new(&module)
        .and_then(|engines| engines.run(batch))
        .map_err(|error| {
            eprintln!("{}: {error}", path.display());
            1
        })?;
    println!("{reply}");
    if passed { Ok(()) } else { Err(1) }
}
