"""Offer matched fixed-record batching libraries in the hosted application trial."""

from pathlib import Path
import tempfile
from unittest.mock import patch

import project_hosted as hosted

RUST_RECORDS = """
pub enum RecordStop { Filled, Eof, Error(io::Error) }

pub struct RecordBatch {
    pub records: usize,
    pub trailing: usize,
    pub stop: RecordStop,
}

pub fn read_records(input: &mut impl Read, buffer: &mut [u8], width: usize) -> RecordBatch {
    assert!(width > 0 && buffer.len() >= width);
    let limit = buffer.len() - buffer.len() % width;
    let mut used = 0;
    let stop = loop {
        if used == limit {
            break RecordStop::Filled;
        }
        match input.read(&mut buffer[used..limit]) {
            Ok(0) => break RecordStop::Eof,
            Ok(count) => used += count,
            Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
            Err(error) => break RecordStop::Error(error),
        }
    };
    RecordBatch { records: used / width, trailing: used % width, stop }
}
"""
ORIGINAL_PROMPT = hosted.prompt


def prompt(lane, task, numeric_reference, maintain=False):
    common = (
        " A fixed-record reader is also provided. read_records(reader, buffer, width) fills the "
        "largest whole-record prefix in caller-owned scratch space. The result has records and "
        "trailing byte counts. Process the complete records before handling the stop reason or a "
        "partial record. Use fixed-size batches and write the encoded prefix in one call."
    )
    adapter = (
        " Declare mod stream; use stream::read_records and stream::RecordStop. Pass &mut reader and "
        "&mut buffer. Match batch.stop on Filled, Eof, Error(_)."
        if lane == "rust-tools" else
        " Import use stream::read_records; and use stream::record_stop;. Pass the reader and "
        "&mut buffer. Match (record_stop(batch)) on .Filled, .Eof, .Error(_)."
    )
    return ORIGINAL_PROMPT(lane, task, numeric_reference, maintain) + common + adapter


def main():
    original_stream = hosted.STREAM
    paired_rust_stream = hosted.RUST_STREAM + RUST_RECORDS
    # Include this adapter's digest in the generated library identity so resume
    # rejects changes even when they affect only the Rust control or the prompt.
    paired_digest = hosted.authoring.sha256(Path(__file__))
    with tempfile.TemporaryDirectory(prefix="segel-hosted-records-") as directory:
        module = Path(directory) / "matched-record-stream.sg"
        module.write_text(
            f"// Paired library and prompt sha256: {paired_digest}\n"
            + original_stream.read_text() + "\n"
            + original_stream.with_name("records.sg").read_text()
        )
        with patch.multiple(hosted, STREAM=module, RUST_STREAM=paired_rust_stream, prompt=prompt):
            hosted.main()


if __name__ == "__main__":
    main()
