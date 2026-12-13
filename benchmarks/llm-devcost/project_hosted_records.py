"""Offer matched fixed-record batching libraries in the hosted application trial."""

from pathlib import Path
import sys
import tempfile
from unittest.mock import patch

import project_hosted as hosted

RUST_RECORDS = """
pub enum RecordStop { Filled, Eof, Error(io::Error) }
pub enum RecordBoundary { Filled, Eof, Truncated, Error(io::Error) }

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

pub fn write_records(output: &mut impl io::Write, bytes: &[u8], width: usize, records: usize)
    -> io::Result<()> {
    assert!(width > 0 && records <= bytes.len() / width);
    output.write_all(&bytes[..records * width])
}

pub fn record_boundary(batch: RecordBatch) -> RecordBoundary {
    match batch.stop {
        RecordStop::Filled => RecordBoundary::Filled,
        RecordStop::Eof if batch.trailing != 0 => RecordBoundary::Truncated,
        RecordStop::Eof => RecordBoundary::Eof,
        RecordStop::Error(error) => RecordBoundary::Error(error),
    }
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


def focused_prompt(lane, task, numeric_reference, maintain=False):
    reference = prompt(lane, task, numeric_reference, maintain)
    for older_hint in (
        "The provided read_up_to fills the given buffer or returns how many bytes it read before EOF. ",
        "In root.rs, declare mod stream to use stream::read_up_to(&mut reader, &mut bytes) -> std::io::Result<usize>. ",
        "Import use stream::read_up_to; and use stream::write_all;. ",
        "read_up_to(input, &mut bytes) returns Result<usize, host::IoError>. ",
        "write_all(output, &bytes) returns Result<(), host::IoError>. ",
        "Use std::io::Write::write_all and i32::to_le_bytes. ",
    ):
        reference = reference.replace(older_hint, "")
    return reference + (
        " Import stream::write_records; call write_records(&mut writer, &encoded, 4, batch.records)."
        if lane == "rust-tools" else
        " Import use stream::write_records;. Call write_records(output, &encoded, 4, batch.records)."
    )


def framed_prompt(lane, task, numeric_reference, maintain=False):
    reference = focused_prompt(lane, task, numeric_reference, maintain)
    if lane == "rust-tools":
        return reference.replace("use stream::read_records and stream::RecordStop",
                                 "use stream::{read_records, record_boundary, RecordBoundary}").replace(
            "Match batch.stop on Filled, Eof, Error(_).",
            "Match record_boundary(batch) on RecordBoundary::Filled, Eof, Truncated, and Error(_).")
    return reference.replace("use stream::record_stop;", "use stream::record_boundary;").replace(
        "Match (record_stop(batch)) on .Filled, .Eof, .Error(_).",
        "Match (record_boundary(batch)) on .Filled, .Eof, .Truncated, and .Error(_).")


def main():
    profile = prompt
    for flag, variant in (("--focused-records", focused_prompt), ("--framed-records", framed_prompt)):
        if flag in sys.argv:
            sys.argv.remove(flag)
            profile = variant
    original_stream = hosted.STREAM
    paired_rust_stream = hosted.RUST_STREAM + RUST_RECORDS
    # Include this adapter's digest in the generated library identity so resume
    # rejects changes even when they affect only the Rust control or the prompt.
    paired_digest = hosted.authoring.sha256(Path(__file__))
    with tempfile.TemporaryDirectory(prefix="segel-hosted-records-") as directory:
        module = Path(directory) / "matched-record-stream.sg"
        module.write_text(
            f"// Paired library sha256: {paired_digest}, prompt: {profile.__name__}\n"
            + original_stream.read_text() + "\n"
            + original_stream.with_name("records.sg").read_text()
        )
        with patch.multiple(hosted, STREAM=module, RUST_STREAM=paired_rust_stream, prompt=profile):
            hosted.main()


if __name__ == "__main__":
    main()
