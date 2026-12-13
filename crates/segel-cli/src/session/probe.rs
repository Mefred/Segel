use segel_core::{ApplicationOp, Capabilities, IoError, Value};
use segel_frontend::Module;
use segel_model::{Host, Limits, evaluate_hosted};
use serde::Deserialize;
use serde_json::{Value as Json, json};

pub(crate) const IO_LIMIT: usize = 4096;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct ApplicationSpec {
    #[serde(default)]
    open_polls: u32,
    #[serde(default)]
    poll_ms: u32,
    #[serde(default)]
    fail_present: bool,
}

struct Simulation {
    open_polls: u32,
    polls: u32,
    poll_ms: u32,
    time_ms: u64,
    fail_present: bool,
    frame_hashes: Vec<String>,
}

pub(crate) struct Streams<'a> {
    input: &'a [u8],
    input_len: usize,
    output: Vec<u8>,
    chunk: usize,
    read_calls: usize,
    write_calls: usize,
    output_limit: bool,
    stdout_closed: bool,
    application: Option<Simulation>,
}

impl<'a> Streams<'a> {
    pub(crate) fn new(input: &'a [u8], chunk: usize, stdout_closed: bool) -> Self {
        Self {
            input,
            input_len: input.len(),
            output: Vec::new(),
            chunk,
            read_calls: 0,
            write_calls: 0,
            output_limit: false,
            stdout_closed,
            application: None,
        }
    }

    pub(crate) fn output(&self) -> &[u8] {
        &self.output
    }

    pub(crate) fn report(&self) -> Json {
        let mut report = json!({
            "output": self.output,
            "consumed": self.input_len - self.input.len(),
            "read_calls": self.read_calls,
            "write_calls": self.write_calls,
            "output_limit": self.output_limit,
        });
        if let Some(app) = &self.application {
            report["application"] = json!({
                "polls": app.polls, "time_ms": app.time_ms, "frames": app.frame_hashes,
            });
        }
        report
    }

    pub(crate) fn simulate(
        &mut self,
        spec: &ApplicationSpec,
        grants: &Capabilities,
    ) -> Result<(), String> {
        if grants.is_empty() || spec.open_polls > 65_536 || spec.poll_ms > 1_000 {
            return Err("application simulation requires project grants, at most 65,536 open polls and at most 1,000 ms per poll".into());
        }
        self.application = Some(Simulation {
            open_polls: spec.open_polls,
            polls: 0,
            poll_ms: spec.poll_ms,
            time_ms: 0,
            fail_present: spec.fail_present,
            frame_hashes: Vec::new(),
        });
        Ok(())
    }

    pub(crate) fn frames(&self) -> Option<&[String]> {
        self.application
            .as_ref()
            .map(|app| app.frame_hashes.as_slice())
    }
}

impl Host for Streams<'_> {
    fn read(&mut self, capacity: usize) -> Result<Vec<u8>, IoError> {
        self.read_calls += 1;
        let count = capacity.min(self.chunk).min(self.input.len());
        let (head, tail) = self.input.split_at(count);
        self.input = tail;
        Ok(head.to_vec())
    }

    fn write(&mut self, bytes: &[u8]) -> Result<usize, IoError> {
        self.write_calls += 1;
        if self.stdout_closed {
            return Err(IoError::Closed);
        }
        let count = bytes.len().min(self.chunk);
        if self.output.len() + count > IO_LIMIT {
            self.output_limit = true;
            return Err(IoError::Other);
        }
        self.output.extend_from_slice(&bytes[..count]);
        Ok(count)
    }

    fn application(&mut self, op: ApplicationOp, value: u64, bytes: &[u8]) -> Option<u64> {
        let app = self.application.as_mut()?;
        Some(match op {
            ApplicationOp::Poll => {
                app.polls = app.polls.saturating_add(1);
                app.time_ms = app.time_ms.saturating_add(u64::from(app.poll_ms));
                u64::from(app.polls <= app.open_polls)
            }
            ApplicationOp::Present => {
                if app.fail_present || app.polls > app.open_polls || app.frame_hashes.len() == 256 {
                    0
                } else {
                    let hash = bytes.iter().fold(0xcbf29ce484222325_u64, |hash, byte| {
                        (hash ^ u64::from(*byte)).wrapping_mul(0x100000001b3)
                    });
                    app.frame_hashes.push(format!("{hash:016x}"));
                    1
                }
            }
            ApplicationOp::MonotonicMs => app.time_ms,
            ApplicationOp::SleepMs => {
                app.time_ms = app.time_ms.saturating_add(value);
                1
            }
        })
    }
}

pub(super) fn run(module: &Module, input: &[u8], chunk: usize) -> Json {
    let mut streams = Streams::new(input, chunk, false);
    let limits = Limits {
        fuel: 2_000_000,
        ..Limits::default()
    };
    let result = evaluate_hosted(
        module.program(),
        module.entry().expect("checked hosted entry"),
        module.streams(),
        &mut streams,
        limits,
    );
    let outcome = if streams.output_limit {
        json!({"status": "output_limit"})
    } else {
        match result {
            Ok(Value::Int(_, bits)) => json!({"status": "return", "value": bits as i32}),
            Ok(_) => unreachable!("checked hosted result"),
            Err(error) => json!({"status": "failure", "message": error.to_string()}),
        }
    };
    let mut report = streams.report();
    report.as_object_mut().unwrap().remove("output_limit");
    report["outcome"] = outcome;
    report
}
