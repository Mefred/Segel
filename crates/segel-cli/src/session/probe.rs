use segel_core::{IoError, Value};
use segel_frontend::Module;
use segel_model::{Host, Limits, evaluate_hosted};
use serde_json::{Value as Json, json};

pub(super) const IO_LIMIT: usize = 4096;

struct Streams<'a> {
    input: &'a [u8],
    output: Vec<u8>,
    chunk: usize,
    read_calls: usize,
    write_calls: usize,
    output_limit: bool,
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
        let count = bytes.len().min(self.chunk);
        if self.output.len() + count > IO_LIMIT {
            self.output_limit = true;
            return Err(IoError::Other);
        }
        self.output.extend_from_slice(&bytes[..count]);
        Ok(count)
    }
}

pub(super) fn run(module: &Module, input: &[u8], chunk: usize) -> Json {
    let mut streams = Streams {
        input,
        output: Vec::new(),
        chunk,
        read_calls: 0,
        write_calls: 0,
        output_limit: false,
    };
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
    json!({
        "outcome": outcome,
        "output": streams.output,
        "consumed": input.len() - streams.input.len(),
        "read_calls": streams.read_calls,
        "write_calls": streams.write_calls,
    })
}
