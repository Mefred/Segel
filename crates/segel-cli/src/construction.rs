use std::{
    fs::{self, File},
    io::{self, BufRead, Read, Write},
    path::Path,
};

use segel_frontend::{
    Module,
    construction::{Edit, Failure, Snapshot, Workspace},
};
use serde::Deserialize;
use serde_json::{Value, json};

use crate::session::{MAX_REQUEST_BYTES, serve_frames};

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
    Validate,
    Snapshot,
}

pub(crate) fn serve(input: impl BufRead, output: impl Write) -> io::Result<()> {
    let mut workspace = Workspace::default();
    serve_frames(input, output, |frame| {
        let response = match frame {
            Some(frame) => match serde_json::from_slice::<Request>(frame) {
                Ok(request) if request.protocol == PROTOCOL => dispatch(request, &mut workspace)
                    .map(|result| json!({"status": "ok", "result": result}))
                    .unwrap_or_else(|error| json!({"status": "error", "error": error})),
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

fn dispatch(request: Request, workspace: &mut Workspace) -> Result<Value, Failure> {
    workspace.expect_revision(request.revision)?;
    Ok(match request.command {
        Command::Open { snapshot } => json!(workspace.open(request.revision, snapshot)?),
        Command::Apply { edits } => json!(workspace.apply(request.revision, edits)?),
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
