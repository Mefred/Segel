use std::{
    borrow::Cow,
    cell::OnceCell,
    collections::BTreeMap,
    io::{self, BufRead, Read, Write},
    path::PathBuf,
};

use segel_core::Span;
use segel_frontend::{BodyCandidate, Diagnostic, MAX_SOURCE_BYTES, Module, Symbol, named_body};

use crate::project::Project;
use serde::Deserialize;
use serde_json::{Value, json};

pub(crate) mod probe;

const PROTOCOL: u32 = 1;
pub(crate) const MAX_REQUEST_BYTES: usize = 8 * MAX_SOURCE_BYTES;
const MAX_EDITS: usize = 256;

/// Return a compact declaration without internal IDs, spans or layout offsets.
/// Charge each member while rendering so repeated large types stay bounded.
fn type_context(
    module: &Module,
    name: &str,
    ty: segel_core::Type,
    remaining: usize,
) -> Option<Value> {
    use segel_core::Type;
    use std::fmt::Write;

    let program = module.program();
    let mut declaration = String::new();
    let copyable = match ty {
        Type::Struct(id) => {
            let record = &program.structs[id as usize];
            let modifier = if module.is_sealed(id) {
                "sealed "
            } else if record.copyable || record.needs_drop {
                ""
            } else {
                "noncopy "
            };
            write!(declaration, "struct {modifier}{} ", record.name).ok()?;
            if let Some((data, length, mutable)) = module.prefix_view(id) {
                let permission = if mutable { "mut " } else { "" };
                if let Some(length) = length {
                    write!(declaration, "view({permission}{data}[..{length}]) ").ok()?;
                } else {
                    write!(declaration, "view(utf8 {data}) ").ok()?;
                }
            }
            declaration.push_str("{ ");
            for (i, field) in record.fields.iter().enumerate() {
                if i > 0 {
                    declaration.push_str(", ");
                }
                write!(
                    declaration,
                    "{}: {}",
                    field.name,
                    module.source_type(field.ty)
                )
                .ok()?;
                if declaration.len() > remaining {
                    return None;
                }
            }
            record.copyable
        }
        Type::Enum(id) => {
            let enumeration = &program.enums[id as usize];
            write!(declaration, "enum {} {{ ", enumeration.name).ok()?;
            for (i, variant) in enumeration.variants.iter().enumerate() {
                if i > 0 {
                    declaration.push_str(", ");
                }
                declaration.push_str(&variant.name);
                if let Some(payload) = variant.payload {
                    write!(declaration, "({})", module.source_type(payload)).ok()?;
                }
                if declaration.len() > remaining {
                    return None;
                }
            }
            enumeration.copyable
        }
        _ => return None,
    };
    declaration.push_str(" }");
    Some(
        json!({"name":name, "declaration":declaration, "copyable":copyable,
        "needs_drop":program.needs_drop(ty)}),
    )
}

fn project_context(module: &Module, mut context: Value) -> Value {
    use segel_core::ApplicationOp::*;
    let caps = module.capabilities();
    if !caps.is_empty() {
        let operations: Vec<_> = [
            (Poll, "host::poll() -> bool"),
            (Present, "host::present(&[u8]) -> bool"),
            (MonotonicMs, "host::monotonic_ms() -> u64"),
            (SleepMs, "host::sleep_ms(u32) -> bool"),
            (Held, "host::held(.action) -> bool"),
            (Pressed, "host::pressed(.action) -> bool"),
            (Released, "host::released(.action) -> bool"),
            (HeldMask, "host::held_mask(.group) -> u32"),
            (SubmitPcm, "host::submit_pcm(&[u8]) -> bool"),
            (QueuedPcmFrames, "host::queued_pcm_frames() -> u32"),
        ]
        .into_iter()
        .filter_map(|(op, signature)| op.granted(caps).then_some(signature))
        .collect();
        context["application"] =
            json!({"capabilities": caps, "operations": operations, "effect": "io"});
    }
    let program = module.program();
    if let Some(budget) = program.heap_budget {
        context["heap"] = json!({
            "live_byte_limit": budget,
            "allocation_byte_limit": program.heap_limit(),
        });
    }
    context
}

#[derive(Deserialize)]
struct Request {
    protocol: u32,
    #[serde(flatten)]
    command: Command,
}

#[derive(Deserialize)]
#[serde(tag = "op", rename_all = "snake_case")]
enum Command {
    Open {
        source: String,
    },
    Check {
        version: u64,
    },
    Symbols {
        version: u64,
    },
    ProjectSnapshot {
        version: u64,
    },
    BuildNative {
        version: u64,
        #[serde(default)]
        llvm_island: Option<String>,
        #[serde(default)]
        no_opt: bool,
    },
    Edit {
        version: u64,
        edits: Vec<Edit>,
    },
    EditProject {
        version: u64,
        edits: Vec<ProjectEdit>,
    },
    ReplaceBody {
        version: u64,
        #[serde(flatten)]
        edit: NamedBody,
    },
    ReplaceBodies {
        version: u64,
        bodies: Vec<NamedBody>,
    },
    Context {
        version: u64,
        names: Vec<String>,
        #[serde(default)]
        bodies: bool,
        #[serde(default)]
        callees: bool,
    },
    Find {
        version: u64,
        #[serde(default)]
        prefix: String,
    },
    TestIr {
        version: u64,
        #[serde(flatten)]
        batch: crate::ir::Batch,
    },
    ProbeStreams {
        version: u64,
        input: Vec<u8>,
        #[serde(default)]
        chunk: Option<usize>,
    },
}

#[derive(Deserialize)]
struct Edit {
    start: usize,
    end: usize,
    expected: String,
    replacement: String,
}

#[derive(Deserialize)]
struct ProjectEdit {
    module: String,
    #[serde(flatten)]
    edit: Edit,
}

#[derive(Deserialize)]
struct NamedBody {
    function: String,
    body: String,
    #[serde(default)]
    form: BodyForm,
}

#[derive(Default, Deserialize)]
#[serde(rename_all = "snake_case")]
enum BodyForm {
    #[default]
    Body,
    Expression,
    Statements,
}

impl BodyForm {
    fn replacement<'a>(&self, header: &str, input: &'a str) -> Option<Cow<'a, str>> {
        match self {
            Self::Body => named_body(header, input).map(Cow::Borrowed),
            Self::Expression => Some(Cow::Owned(format!("= {}\n;", input.trim()))),
            Self::Statements => Some(Cow::Owned(format!("{{\n{}\n}}", input.trim()))),
        }
    }
}

#[derive(Default)]
struct Session {
    version: u64,
    document: Option<Document>,
    native: Option<NativeBuild>,
}

struct NativeBuild {
    output: PathBuf,
    cache: segel_native::NativeCache,
}

enum Sources {
    Single(String),
    Project(Project),
}

impl Sources {
    fn check(&self) -> Result<Module, Diagnostic> {
        match self {
            Self::Single(source) => segel_frontend::check(source),
            Self::Project(project) => project.check(),
        }
    }

    fn location(&self, span: Span) -> (Option<&str>, &str, Span) {
        match self {
            Self::Single(source) => (None, source, span),
            Self::Project(project) => {
                let (module, source, span) = project.module_location(span);
                (Some(module), source, span)
            }
        }
    }

    fn function_text(&self, symbol: &Symbol) -> (Option<&str>, &str, &str, Span) {
        let (module, source, span) = self.location(symbol.body_span);
        let base = symbol.body_span.start - span.start;
        let header = &source[(symbol.declaration_start - base) as usize..span.start as usize];
        (
            module,
            header.trim_end(),
            &source[span.start as usize..span.end as usize],
            span,
        )
    }

    fn diagnostic(&self, diagnostic: &Diagnostic) -> Value {
        let (module, _, span) = self.location(diagnostic.span);
        let mut mapped = json!(Diagnostic {
            span,
            ..diagnostic.clone()
        });
        if let Some(module) = module {
            mapped["module"] = json!(module);
        }
        mapped
    }

    fn within_source_limit(&self) -> bool {
        match self {
            Self::Single(source) => source.len() <= MAX_SOURCE_BYTES,
            Self::Project(project) => project.within_source_limit(),
        }
    }
}

struct Document {
    sources: Sources,
    checked: Result<Module, Diagnostic>,
    symbol_index: OnceCell<Vec<usize>>,
    interpreter: OnceCell<Result<crate::ir::Engines, String>>,
}

impl Document {
    fn new(sources: Sources, checked: Result<Module, Diagnostic>) -> Self {
        Self {
            sources,
            checked,
            symbol_index: OnceCell::new(),
            interpreter: OnceCell::new(),
        }
    }

    fn name_index(&self, module: &Module) -> &[usize] {
        let symbols = module.symbols();
        self.symbol_index.get_or_init(|| {
            let mut index: Vec<_> = (0..symbols.len()).collect();
            index.sort_unstable_by(|&a, &b| symbols[a].name.cmp(&symbols[b].name));
            index
        })
    }

    fn function_index(&self, module: &Module, name: &str) -> Option<usize> {
        let symbols = module.symbols();
        let index = self.name_index(module);
        match index.binary_search_by(|&slot| symbols[slot].name.as_str().cmp(name)) {
            Ok(found) => Some(index[found]),
            // All instances share one source declaration. Direct IR tests
            // still require the concrete symbol for an unambiguous ABI.
            Err(start) => {
                let slot = *index.get(start)?;
                symbols[slot]
                    .name
                    .strip_prefix(name)?
                    .starts_with('$')
                    .then_some(slot)
            }
        }
    }
}

pub(crate) fn serve(input: impl BufRead, output: impl Write) -> io::Result<()> {
    serve_session(Session::default(), input, output)
}

pub(crate) fn serve_project(
    project: Project,
    native_output: Option<PathBuf>,
    input: impl BufRead,
    output: impl Write,
) -> io::Result<()> {
    let checked = project.check();
    let document = Document::new(Sources::Project(project), checked);
    serve_session(
        Session {
            version: 1,
            document: Some(document),
            native: native_output.map(|output| NativeBuild {
                output,
                cache: segel_native::NativeCache::default(),
            }),
        },
        input,
        output,
    )
}

fn serve_session(mut session: Session, input: impl BufRead, output: impl Write) -> io::Result<()> {
    serve_frames(input, output, |frame| match frame {
        Some(frame) => match serde_json::from_slice(frame) {
            Ok(request) => session.request(request),
            Err(_) => session.error("invalid_request"),
        },
        None => session.error("request_too_large"),
    })
}

pub(crate) fn serve_frames(
    mut input: impl BufRead,
    mut output: impl Write,
    mut respond: impl FnMut(Option<&[u8]>) -> Value,
) -> io::Result<()> {
    let mut frame = Vec::new();
    loop {
        frame.clear();
        let len = (&mut input)
            .take((MAX_REQUEST_BYTES + 1) as u64)
            .read_until(b'\n', &mut frame)?;
        if len == 0 {
            return Ok(());
        }
        let response = if len > MAX_REQUEST_BYTES {
            if frame.last() != Some(&b'\n') {
                input.skip_until(b'\n')?;
            }
            respond(None)
        } else {
            respond(Some(&frame))
        };
        serde_json::to_writer(&mut output, &response)?;
        output.write_all(b"\n")?;
        output.flush()?;
    }
}

impl Session {
    fn error(&self, code: &str) -> Value {
        json!({"protocol": PROTOCOL, "version": self.version, "status": "error", "code": code})
    }

    fn report(&self, symbols: bool) -> Value {
        let Some(document) = &self.document else {
            return self.error("no_document");
        };
        let mut report = json!({"protocol": PROTOCOL, "version": self.version, "status": "ok"});
        match &document.checked {
            Ok(module) => {
                report["valid"] = json!(true);
                if symbols {
                    report["symbols"] = json!(module.symbols());
                }
            }
            Err(diagnostic) => {
                report["valid"] = json!(false);
                report["diagnostic"] = document.sources.diagnostic(diagnostic);
            }
        }
        report
    }

    fn request(&mut self, request: Request) -> Value {
        if request.protocol != PROTOCOL {
            return self.error("unsupported_protocol");
        }
        if let Command::Open { source } = request.command {
            return self.open(source);
        }
        let version = match &request.command {
            Command::Check { version }
            | Command::Symbols { version }
            | Command::ProjectSnapshot { version }
            | Command::BuildNative { version, .. }
            | Command::Edit { version, .. }
            | Command::EditProject { version, .. }
            | Command::ReplaceBody { version, .. }
            | Command::ReplaceBodies { version, .. }
            | Command::Context { version, .. }
            | Command::Find { version, .. }
            | Command::ProbeStreams { version, .. }
            | Command::TestIr { version, .. } => *version,
            Command::Open { .. } => unreachable!(),
        };
        if version != self.version {
            return self.error("stale_version");
        }
        match request.command {
            Command::Check { .. } => self.report(false),
            Command::Symbols { .. } => self.report(true),
            Command::ProjectSnapshot { .. } => self.project_snapshot(),
            Command::BuildNative {
                llvm_island,
                no_opt,
                ..
            } => self.build_native(llvm_island, no_opt),
            Command::Context {
                names,
                bodies,
                callees,
                ..
            } => self.context(names, bodies, callees),
            Command::Find { prefix, .. } => self.find(&prefix),
            Command::TestIr { batch, .. } => self.test_ir(batch),
            Command::ProbeStreams { input, chunk, .. } => self.probe_streams(&input, chunk),
            Command::Edit { edits, .. } => self.edit(edits),
            Command::EditProject { edits, .. } => self.edit_project(edits),
            Command::ReplaceBody { edit, .. } => self.replace_body(&edit),
            Command::ReplaceBodies { bodies, .. } => self.replace_bodies(bodies),
            Command::Open { .. } => unreachable!(),
        }
    }

    fn find(&self, prefix: &str) -> Value {
        let Some(document) = &self.document else {
            return self.error("no_document");
        };
        let Ok(module) = &document.checked else {
            return self.report(false);
        };
        let symbols = module.symbols();
        let index = document.name_index(module);
        let start = index.partition_point(|&slot| symbols[slot].name.as_str() < prefix);
        let matches = &index[start..];
        let count = matches.partition_point(|&slot| symbols[slot].name.starts_with(prefix));
        let names: Vec<_> = matches[..count.min(32)]
            .iter()
            .map(|&slot| &symbols[slot].name)
            .collect();
        project_context(
            module,
            json!({"protocol": PROTOCOL, "version": self.version, "status": "ok",
               "functions": names, "function_count": count}),
        )
    }

    fn project_snapshot(&self) -> Value {
        let Some(document) = &self.document else {
            return self.error("no_document");
        };
        let Sources::Project(project) = &document.sources else {
            return self.error("project_required");
        };
        if document.checked.is_err() {
            return self.report(false);
        }
        json!({"protocol": PROTOCOL, "version": self.version, "status": "ok",
               "project": project.snapshot()})
    }

    fn build_native(&mut self, llvm_island: Option<String>, no_opt: bool) -> Value {
        use segel_native::{Backend, BuildOptions, Optimization};

        let Some(native) = &mut self.native else {
            return self.error("native_output_not_configured");
        };
        let Some(document) = &self.document else {
            return self.error("no_document");
        };
        let Ok(checked) = &document.checked else {
            return self.report(false);
        };
        let options = BuildOptions {
            backend: if llvm_island.is_some() || !cfg!(feature = "llvm") {
                Backend::Cranelift
            } else {
                Backend::Llvm
            },
            optimization: if no_opt {
                Optimization::None
            } else {
                Optimization::Speed
            },
            llvm_island,
            ..BuildOptions::default()
        };
        match native.cache.executable(checked, options, &native.output) {
            Ok(hits) => json!({"protocol": PROTOCOL, "version": self.version, "status": "ok",
                                "llvm_object_hits": hits}),
            Err(error) => {
                let mut reply = self.error("native_build_failed");
                reply["message"] = json!(error.to_string());
                reply
            }
        }
    }

    fn open(&mut self, source: String) -> Value {
        if source.len() > MAX_SOURCE_BYTES {
            return self.error("source_too_large");
        }
        if let Some(document) = &self.document {
            match &document.sources {
                Sources::Single(current) if *current == source => return self.report(false),
                Sources::Project(_) => return self.error("project_session"),
                _ => {}
            }
        }
        let Some(version) = self.version.checked_add(1) else {
            return self.error("version_exhausted");
        };
        let sources = Sources::Single(source);
        let checked = sources.check();
        self.document = Some(Document::new(sources, checked));
        self.version = version;
        self.report(false)
    }

    fn context(&self, names: Vec<String>, bodies: bool, callees: bool) -> Value {
        let Some(document) = &self.document else {
            return self.error("no_document");
        };
        if names.len() > 32 {
            return self.error("too_many_context_names");
        }
        let Ok(module) = &document.checked else {
            return self.report(false);
        };
        let symbols = module.symbols();
        let mut functions = Vec::with_capacity(names.len());
        let mut constants = Vec::new();
        let mut types = Vec::new();
        let mut bytes = 0;
        for name in names {
            let Some(found) = document.function_index(module, &name) else {
                if let Some(value) = module.constant(&name) {
                    bytes += name.len() + 64;
                    if bytes > 64 * 1024 {
                        return self.error("context_too_large");
                    }
                    constants.push(json!({"name": name, "value": value}));
                    continue;
                }
                if let Some(ty) = module.named_type(&name) {
                    let Some(summary) = type_context(module, &name, ty, 64 * 1024 - bytes) else {
                        return self.error("context_too_large");
                    };
                    bytes += summary.to_string().len();
                    if bytes > 64 * 1024 {
                        return self.error("context_too_large");
                    }
                    types.push(summary);
                    continue;
                }
                let mut reply = self.error("unknown_function");
                reply["name"] = json!(name);
                return reply;
            };
            let symbol = &symbols[found];
            let (module, header, body, span) = document.sources.function_text(symbol);
            bytes += header.len() + if bodies { body.len() } else { 0 };
            if bytes > 64 * 1024 {
                return self.error("context_too_large");
            }
            let mut function = json!({"name": name, "header": header, "body_span": span});
            if symbol.name != name {
                function["instance"] = json!(symbol.name);
            }
            if let Some(module) = module {
                function["module"] = json!(module);
            }
            if bodies {
                function["body"] = json!(body);
            }
            if callees {
                let mut dependencies = Vec::new();
                for &id in symbol.callees.iter().take(32) {
                    let callee = &symbols[id];
                    let (_, header, _, _) = document.sources.function_text(callee);
                    bytes += callee.name.len() + header.len();
                    if bytes > 64 * 1024 {
                        return self.error("context_too_large");
                    }
                    dependencies.push(json!({"name": callee.name, "header": header}));
                }
                function["callees"] = json!(dependencies);
                if dependencies.len() < symbol.callees.len() {
                    function["callees_truncated"] = json!(true);
                }
            }
            functions.push(function);
        }
        let mut reply = project_context(
            module,
            json!({"protocol": PROTOCOL, "version": self.version, "status": "ok", "functions": functions}),
        );
        if !types.is_empty() {
            reply["types"] = json!(types);
        }
        if !constants.is_empty() {
            reply["constants"] = json!(constants);
        }
        reply
    }

    fn edit(&mut self, edits: Vec<Edit>) -> Value {
        let Some(document) = &self.document else {
            return self.error("no_document");
        };
        let Sources::Single(source) = &document.sources else {
            return self.error("project_session");
        };
        let spans = edit_spans(&edits, 0);
        match edit_source(source, edits) {
            Ok(candidate) if candidate == *source => self.report(false),
            Ok(candidate) => self.apply(Sources::Single(candidate), spans, &[]),
            Err(code) => self.error(code),
        }
    }

    fn replace_body(&mut self, edit: &NamedBody) -> Value {
        let Some(document) = &self.document else {
            return self.error("no_document");
        };
        let Ok(module) = &document.checked else {
            return self.report(false);
        };
        let Some(index) = document.function_index(module, &edit.function) else {
            return self.error("unknown_function");
        };
        let original = module.symbols()[index].body_span;
        let (_, header, _, _) = document.sources.function_text(&module.symbols()[index]);
        let Some(body) = edit.form.replacement(header, &edit.body) else {
            return self.expected_named_body(&edit.function);
        };
        let (module_name, text, local) = document.sources.location(original);
        let start = local.start as usize;
        let end = local.end as usize;
        if text[start..end] == *body {
            return self.report(false);
        }
        let len = text.len() - (end - start) + body.len();
        if len > MAX_SOURCE_BYTES {
            return self.error("source_too_large");
        }
        let mut updated = String::with_capacity(len);
        updated.push_str(&text[..start]);
        updated.push_str(&body);
        updated.push_str(&text[end..]);
        let sources = match &document.sources {
            Sources::Single(_) => Sources::Single(updated),
            Sources::Project(project) => {
                let mut candidate = project.clone();
                *candidate
                    .module_text_mut(module_name.expect("project body has a module"))
                    .expect("checked project module exists") = updated.into();
                Sources::Project(candidate)
            }
        };
        let span = Span {
            start: original.start,
            end: original.start + body.len() as u32,
        };
        self.apply(sources, None, &[(index, span)])
    }

    fn replace_bodies(&mut self, bodies: Vec<NamedBody>) -> Value {
        let Some(document) = &self.document else {
            return self.error("no_document");
        };
        if !matches!(document.sources, Sources::Project(_)) {
            return self.error("no_project");
        }
        let Ok(module) = &document.checked else {
            return self.report(false);
        };
        if bodies.len() > MAX_EDITS {
            return self.error("too_many_edits");
        }
        let mut replacements = BTreeMap::new();
        for NamedBody {
            function,
            body,
            form,
        } in bodies
        {
            let Some(index) = document.function_index(module, &function) else {
                return self.error("unknown_function");
            };
            let symbol = &module.symbols()[index];
            let (module_name, header, expected, span) = document.sources.function_text(symbol);
            let Some(replacement) = form.replacement(header, &body) else {
                return self.expected_named_body(&function);
            };
            if replacement.len() > MAX_SOURCE_BYTES {
                return self.error("source_too_large");
            }
            let edit = ProjectEdit {
                module: module_name.expect("project function has a module").into(),
                edit: Edit {
                    start: span.start as usize,
                    end: span.end as usize,
                    expected: expected.into(),
                    replacement: replacement.into_owned(),
                },
            };
            if replacements
                .insert(symbol.body_span.start, (index, symbol.body_span, edit))
                .is_some()
            {
                return self.error("overlapping_edits");
            }
        }

        let mut offset = 0;
        let mut edits = Vec::with_capacity(replacements.len());
        let mut named = Vec::with_capacity(replacements.len());
        for (index, span, edit) in replacements.into_values() {
            if edit.edit.expected == edit.edit.replacement {
                continue;
            }
            let start = span
                .start
                .checked_add_signed(offset)
                .expect("ordered body adjustments");
            let end = start + edit.edit.replacement.len() as u32;
            named.push((index, Span { start, end }));
            offset += edit.edit.replacement.len() as i32 - edit.edit.expected.len() as i32;
            edits.push(edit);
        }
        self.apply_project_edits(edits, &named)
    }

    fn expected_named_body(&self, function: &str) -> Value {
        let mut reply = self.error("expected_named_body");
        reply["function"] = json!(function);
        reply["hint"] =
            json!("Supply a body or the complete function with its checked declaration.");
        reply
    }

    fn test_ir(&self, batch: crate::ir::Batch) -> Value {
        let Some(document) = &self.document else {
            return self.error("no_document");
        };
        let Ok(module) = &document.checked else {
            return self.report(false);
        };
        match document
            .interpreter
            .get_or_init(|| crate::ir::Engines::new(module))
        {
            Ok(engines) => match engines.run(batch) {
                Ok((_, mut reply)) => {
                    reply["protocol"] = json!(PROTOCOL);
                    reply["version"] = json!(self.version);
                    reply["status"] = json!("ok");
                    reply
                }
                Err(error) => {
                    let mut reply = self.error("invalid_ir_test");
                    reply["message"] = json!(error);
                    reply
                }
            },
            Err(error) => {
                let mut reply = self.error("ir_unavailable");
                reply["message"] = json!(error);
                reply
            }
        }
    }

    fn probe_streams(&self, input: &[u8], chunk: Option<usize>) -> Value {
        let Some(document) = &self.document else {
            return self.error("no_document");
        };
        let Ok(module) = &document.checked else {
            return self.report(false);
        };
        if module.streams().is_empty() {
            return self.error("no_stream_provider");
        }
        let chunk = chunk.unwrap_or(probe::IO_LIMIT);
        if input.len() > probe::IO_LIMIT || !(1..=probe::IO_LIMIT).contains(&chunk) {
            return self.error("probe_input_limit");
        }
        let result = probe::run(module, input, chunk);
        json!({"protocol": PROTOCOL, "version": self.version, "status": "ok", "probe": result})
    }

    fn edit_project(&mut self, edits: Vec<ProjectEdit>) -> Value {
        self.apply_project_edits(edits, &[])
    }

    fn apply_project_edits(&mut self, edits: Vec<ProjectEdit>, named: &[(usize, Span)]) -> Value {
        let Some(document) = &self.document else {
            return self.error("no_document");
        };
        let Sources::Project(project) = &document.sources else {
            return self.error("no_project");
        };
        if edits.len() > MAX_EDITS {
            return self.error("too_many_edits");
        }
        let mut grouped: BTreeMap<String, Vec<Edit>> = BTreeMap::new();
        for item in edits {
            grouped.entry(item.module).or_default().push(item.edit);
        }
        let mut candidate = project.clone();
        let mut changed = false;
        let mut spans = Some(Vec::new());
        for (name, edits) in grouped {
            if let Some(current) = &mut spans {
                if let Some(additional) = project
                    .module_offset(&name)
                    .and_then(|offset| edit_spans(&edits, offset))
                {
                    current.extend(additional);
                } else {
                    spans = None;
                }
            }
            let Some(source) = candidate.module_text_mut(&name) else {
                return self.error("unknown_module");
            };
            match edit_source(source, edits) {
                Ok(updated) if updated != **source => {
                    *source = updated.into();
                    changed = true;
                }
                Ok(_) => {}
                Err(code) => return self.error(code),
            }
        }
        if changed {
            self.apply(Sources::Project(candidate), spans, named)
        } else {
            self.report(false)
        }
    }

    fn apply(
        &mut self,
        sources: Sources,
        spans: Option<Vec<(Span, i32)>>,
        named: &[(usize, Span)],
    ) -> Value {
        let Some(version) = self.version.checked_add(1) else {
            return self.error("version_exhausted");
        };
        let rejected = |diagnostic: &Diagnostic| {
            json!({"protocol": PROTOCOL, "version": self.version, "status": "rejected",
                "candidate_diagnostic": sources.diagnostic(diagnostic)})
        };
        if sources.within_source_limit()
            && let Some(document) = &mut self.document
            && let Ok(module) = &mut document.checked
            && let Some(candidates) = if named.is_empty() {
                spans.and_then(|spans| body_candidates(module, &sources, &spans))
            } else {
                let mut offset = 0i32;
                named
                    .iter()
                    .map(|&(index, span)| {
                        let symbol = &module.symbols()[index];
                        let start = symbol.declaration_start.checked_add_signed(offset)?;
                        offset =
                            i32::try_from(i64::from(span.end) - i64::from(symbol.body_span.end))
                                .ok()?;
                        let (_, text, local) = sources.location(Span {
                            start,
                            end: span.end,
                        });
                        let source = text.get(local.start as usize..local.end as usize)?;
                        (source.len() == (span.end - start) as usize).then_some(BodyCandidate {
                            index,
                            declaration_start: start,
                            source,
                        })
                    })
                    .collect::<Option<Vec<_>>>()
            }
        {
            match module.recheck_bodies(&candidates) {
                Ok(Some(changes)) => {
                    let reply = json!({"protocol": PROTOCOL, "version": version, "status": "ok",
                        "valid": true, "rechecked_functions": candidates.len()});
                    if let Some(engine) = document.interpreter.get_mut() {
                        let refreshed = engine.as_mut().is_ok_and(|engine| {
                            engine
                                .refresh(
                                    module,
                                    candidates.iter().map(|candidate| candidate.index),
                                    changes.relocated,
                                )
                                .is_ok()
                        });
                        if !refreshed {
                            document.interpreter.take();
                        }
                    }
                    document.sources = sources;
                    self.version = version;
                    return reply;
                }
                Ok(None) => {}
                Err(error) => return rejected(&error),
            }
        }
        let checked = sources.check();
        let count = match &checked {
            Ok(module) => {
                // Adding or removing specializations can shift function IDs.
                // Each edit must still cover exactly one body at its new span.
                if named.iter().any(|&(_, span)| {
                    let symbols = module.symbols();
                    let index =
                        symbols.partition_point(|symbol| symbol.body_span.start < span.start);
                    symbols
                        .get(index)
                        .is_none_or(|symbol| symbol.body_span != span)
                }) {
                    return self.error("expected_single_body");
                }
                module.program().functions.len()
            }
            Err(error) => return rejected(error),
        };
        self.document = Some(Document::new(sources, checked));
        self.version = version;
        let mut reply = self.report(false);
        reply["rechecked_functions"] = json!(count);
        reply
    }
}

fn edit_spans(edits: &[Edit], offset: u32) -> Option<Vec<(Span, i32)>> {
    edits
        .iter()
        .filter(|edit| edit.expected != edit.replacement)
        .map(|edit| {
            let old_len = i32::try_from(edit.expected.len()).ok()?;
            let new_len = i32::try_from(edit.replacement.len()).ok()?;
            Some((
                Span {
                    start: offset.checked_add(u32::try_from(edit.start).ok()?)?,
                    end: offset.checked_add(u32::try_from(edit.end).ok()?)?,
                },
                new_len - old_len,
            ))
        })
        .collect()
}

fn body_candidates<'s>(
    module: &Module,
    sources: &'s Sources,
    spans: &[(Span, i32)],
) -> Option<Vec<BodyCandidate<'s>>> {
    let mut changed = BTreeMap::new();
    let symbols = module.symbols();
    for &(span, growth) in spans {
        let id = symbols
            .partition_point(|symbol| symbol.body_span.start < span.start)
            .checked_sub(1)?;
        if span.end >= symbols[id].body_span.end {
            return None;
        }
        *changed.entry(id).or_insert(0) += growth;
    }
    let mut offset = 0i32;
    changed
        .into_iter()
        .map(|(id, growth)| {
            let symbol = &symbols[id];
            let start = symbol.declaration_start.checked_add_signed(offset)?;
            offset = offset.checked_add(growth)?;
            let span = Span {
                start,
                end: symbol.body_span.end.checked_add_signed(offset)?,
            };
            let (_, text, local) = sources.location(span);
            let source = text.get(local.start as usize..local.end as usize)?;
            if Some(source.len()) != span.end.checked_sub(span.start).map(|width| width as usize) {
                return None;
            }
            Some(BodyCandidate {
                index: id,
                declaration_start: start,
                source,
            })
        })
        .collect()
}

fn edit_source(source: &str, mut edits: Vec<Edit>) -> Result<String, &'static str> {
    if edits.len() > MAX_EDITS {
        return Err("too_many_edits");
    }
    edits.sort_unstable_by_key(|edit| edit.start);
    let mut end = 0;
    let mut previous_start = None;
    let mut size = source.len();
    for edit in &edits {
        if edit.start < end || previous_start == Some(edit.start) {
            return Err("overlapping_edits");
        }
        let Some(current) = source.get(edit.start..edit.end) else {
            return Err("invalid_range");
        };
        if current != edit.expected {
            return Err("text_mismatch");
        }
        size = size - current.len() + edit.replacement.len();
        end = edit.end;
        previous_start = Some(edit.start);
    }
    if size > MAX_SOURCE_BYTES {
        return Err("source_too_large");
    }
    let mut candidate = String::with_capacity(size);
    end = 0;
    for edit in edits {
        candidate.push_str(&source[end..edit.start]);
        candidate.push_str(&edit.replacement);
        end = edit.end;
    }
    candidate.push_str(&source[end..]);
    Ok(candidate)
}
