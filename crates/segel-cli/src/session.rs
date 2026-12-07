use std::io::{self, BufRead, Read, Write};

use segel_frontend::{Diagnostic, MAX_SOURCE_BYTES, Module};
use serde::Deserialize;
use serde_json::{Value, json};

const PROTOCOL: u32 = 1;
pub(crate) const MAX_REQUEST_BYTES: usize = 8 * MAX_SOURCE_BYTES;
const MAX_EDITS: usize = 256;

#[derive(Deserialize)]
struct Request {
    protocol: u32,
    #[serde(flatten)]
    command: Command,
}

#[derive(Deserialize)]
#[serde(tag = "op", rename_all = "snake_case")]
enum Command {
    Open { source: String },
    Check { version: u64 },
    Symbols { version: u64 },
    Edit { version: u64, edits: Vec<Edit> },
}

#[derive(Deserialize)]
struct Edit {
    start: usize,
    end: usize,
    expected: String,
    replacement: String,
}

#[derive(Default)]
struct Session {
    version: u64,
    document: Option<Document>,
}

struct Document {
    source: String,
    checked: Result<Module, Diagnostic>,
}

pub(crate) fn serve(input: impl BufRead, output: impl Write) -> io::Result<()> {
    let mut session = Session::default();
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
                report["diagnostic"] = json!(diagnostic);
            }
        }
        report
    }

    fn request(&mut self, request: Request) -> Value {
        if request.protocol != PROTOCOL {
            return self.error("unsupported_protocol");
        }
        match request.command {
            Command::Open { source } => {
                if source.len() > MAX_SOURCE_BYTES {
                    return self.error("source_too_large");
                }
                if self
                    .document
                    .as_ref()
                    .is_some_and(|doc| doc.source == source)
                {
                    return self.report(false);
                }
                let Some(version) = self.version.checked_add(1) else {
                    return self.error("version_exhausted");
                };
                let checked = segel_frontend::check(&source);
                self.document = Some(Document { source, checked });
                self.version = version;
                self.report(false)
            }
            Command::Check { version } | Command::Symbols { version } => {
                if version != self.version {
                    return self.error("stale_version");
                }
                self.report(matches!(request.command, Command::Symbols { .. }))
            }
            Command::Edit { version, edits } => {
                if version != self.version {
                    return self.error("stale_version");
                }
                self.edit(edits)
            }
        }
    }

    fn edit(&mut self, mut edits: Vec<Edit>) -> Value {
        let Some(document) = &self.document else {
            return self.error("no_document");
        };
        if edits.len() > MAX_EDITS {
            return self.error("too_many_edits");
        }
        edits.sort_unstable_by_key(|edit| edit.start);
        let mut end = 0;
        let mut previous_start = None;
        let mut size = document.source.len();
        for edit in &edits {
            if edit.start < end || previous_start == Some(edit.start) {
                return self.error("overlapping_edits");
            }
            let Some(current) = document.source.get(edit.start..edit.end) else {
                return self.error("invalid_range");
            };
            if current != edit.expected {
                return self.error("text_mismatch");
            }
            size = size - current.len() + edit.replacement.len();
            end = edit.end;
            previous_start = Some(edit.start);
        }
        if size > MAX_SOURCE_BYTES {
            return self.error("source_too_large");
        }
        let mut source = String::with_capacity(size);
        end = 0;
        for edit in edits {
            source.push_str(&document.source[end..edit.start]);
            source.push_str(&edit.replacement);
            end = edit.end;
        }
        source.push_str(&document.source[end..]);
        if source == document.source {
            return self.report(false);
        }
        match segel_frontend::check(&source) {
            Ok(module) => {
                let Some(version) = self.version.checked_add(1) else {
                    return self.error("version_exhausted");
                };
                self.document = Some(Document {
                    source,
                    checked: Ok(module),
                });
                self.version = version;
                self.report(false)
            }
            Err(diagnostic) => {
                json!({"protocol": PROTOCOL, "version": self.version, "status": "rejected",
                "candidate_diagnostic": diagnostic})
            }
        }
    }
}
