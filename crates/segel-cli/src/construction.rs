use std::{
    collections::BTreeSet,
    fs::{self, File},
    io::{self, BufRead, Read, Write},
    path::Path,
};

use segel_frontend::{
    Module,
    construction::{Edit, Failure, Snapshot, Workspace},
};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::{
    ir::{Batch, Engines},
    session::{MAX_REQUEST_BYTES, serve_frames},
};

mod probe;

const PROTOCOL: u32 = 1;

#[derive(Deserialize)]
struct Request {
    protocol: u32,
    revision: u64,
    #[serde(flatten)]
    command: Command,
}

#[derive(Deserialize)]
#[serde(tag = "op", rename_all = "snake_case", deny_unknown_fields)]
enum Command {
    Open {
        snapshot: Snapshot,
    },
    Apply {
        edits: Vec<Edit>,
    },
    #[serde(alias = "inspect_record")]
    InspectStruct {
        #[serde(rename = "struct", alias = "record")]
        structure: u32,
    },
    Inspect {
        function: String,
    },
    Context {
        function: String,
        hole: String,
        after: Option<String>,
    },
    Relationships {
        function: String,
    },
    Probe {
        function: String,
        #[serde(default)]
        cases: Vec<probe::Case>,
        #[serde(default)]
        boundaries: bool,
    },
    TestIr {
        #[serde(flatten)]
        batch: Batch,
    },
    Validate,
    Snapshot,
}

#[derive(Serialize)]
#[serde(untagged)]
enum RequestError {
    Construction(Failure),
    Interpreter { code: &'static str, message: String },
}

impl From<Failure> for RequestError {
    fn from(error: Failure) -> Self {
        Self::Construction(error)
    }
}

struct CheckedInterpreter {
    module: Module,
    engines: Engines,
}

impl CheckedInterpreter {
    fn new(workspace: &Workspace) -> Result<Self, RequestError> {
        let module = workspace.validation_module()?;
        let engines = Engines::new(&module).map_err(|message| RequestError::Interpreter {
            code: "ir_unavailable",
            message,
        })?;
        Ok(Self { module, engines })
    }

    fn refresh(&mut self, workspace: &Workspace, changed: &BTreeSet<String>) -> bool {
        workspace
            .refresh_validation_bodies(&mut self.module, changed)
            .is_ok_and(|indices| {
                self.engines
                    .refresh(&self.module, indices.into_iter(), false)
                    .is_ok()
            })
    }
}

pub(crate) fn serve(input: impl BufRead, output: impl Write) -> io::Result<()> {
    let mut workspace = Workspace::default();
    let mut interpreter = None;
    serve_frames(input, output, |frame| {
        let response = match frame {
            Some(frame) => match serde_json::from_slice::<Request>(frame) {
                Ok(request) if request.protocol == PROTOCOL => {
                    dispatch(request, &mut workspace, &mut interpreter)
                        .map(|result| json!({"status": "ok", "result": result}))
                        .unwrap_or_else(|error| json!({"status": "error", "error": error}))
                }
                Ok(_) => transport_error("unsupported_protocol"),
                Err(_) => transport_error("invalid_request"),
            },
            None => transport_error("request_too_large"),
        };
        let mut response = response;
        response["protocol"] = json!(PROTOCOL);
        response["revision"] = json!(workspace.summary().revision);
        response
    })
}

fn transport_error(code: &str) -> Value {
    json!({"status": "error", "error": {"code": code}})
}

fn dispatch(
    request: Request,
    workspace: &mut Workspace,
    interpreter: &mut Option<CheckedInterpreter>,
) -> Result<Value, RequestError> {
    workspace.expect_revision(request.revision)?;
    Ok(match request.command {
        Command::Open { snapshot } => {
            let summary = workspace.open(request.revision, snapshot)?;
            *interpreter = None;
            json!(summary)
        }
        Command::Apply { edits } => {
            let changed: Option<BTreeSet<_>> = interpreter.as_ref().and_then(|_| {
                edits
                    .iter()
                    .map(|edit| match edit {
                        Edit::ReplaceBody { function, .. }
                        | Edit::Fill { function, .. }
                        | Edit::FillSource { function, .. } => Some(function.clone()),
                        Edit::Declare { .. } | Edit::DeclareStruct { .. } => None,
                    })
                    .collect()
            });
            let summary = workspace.apply(request.revision, edits)?;
            if summary.revision != request.revision
                && let Some(cached) = interpreter
                && !changed.is_some_and(|changed| cached.refresh(workspace, &changed))
            {
                *interpreter = None;
            }
            json!(summary)
        }
        Command::InspectStruct { structure } => json!(workspace.inspect_struct(structure)?),
        Command::Inspect { function } => json!(workspace.inspect(&function)?),
        Command::Context {
            function,
            hole,
            after,
        } => json!(workspace.context(&function, &hole, after.as_deref())?),
        Command::Relationships { function } => json!(workspace.relationships(&function)?),
        Command::Probe {
            function,
            cases,
            boundaries,
        } => probe::check(workspace, &function, cases, boundaries)?,
        Command::TestIr { batch } => {
            let cached = match interpreter {
                Some(cached) => cached,
                None => interpreter.insert(CheckedInterpreter::new(workspace)?),
            };
            let (_, result) =
                cached
                    .engines
                    .run(batch)
                    .map_err(|message| RequestError::Interpreter {
                        code: "invalid_ir_test",
                        message,
                    })?;
            result
        }
        Command::Validate => json!(workspace.summary()),
        Command::Snapshot => json!(workspace.snapshot()),
    })
}

pub(crate) fn load(path: &Path) -> Result<Module, u8> {
    let read = || -> Result<Vec<u8>, io::Error> {
        let mut bytes = Vec::new();
        File::open(path)?
            .take((MAX_REQUEST_BYTES + 1) as u64)
            .read_to_end(&mut bytes)?;
        if bytes.len() > MAX_REQUEST_BYTES {
            return Err(io::Error::other("construction snapshot exceeds 32 MiB"));
        }
        Ok(bytes)
    };
    let bytes = read().map_err(|error| {
        eprintln!("{}: {error}", path.display());
        2
    })?;
    let snapshot: Snapshot = serde_json::from_slice(&bytes).map_err(|error| {
        eprintln!("{}: {error}", path.display());
        2
    })?;
    Workspace::load(snapshot)
        .and_then(|workspace| workspace.closed_module())
        .map_err(|error| {
            eprintln!("{}", json!({"file": path, "error": error}));
            1
        })
}

pub(crate) fn conflicts_with_input(input: &Path, output: &Path) -> bool {
    match (fs::canonicalize(input), fs::canonicalize(output)) {
        (Ok(input), Ok(output)) => input == output,
        _ => false,
    }
}
