#![cfg(all(target_os = "linux", target_arch = "x86_64"))]

use std::{
    collections::VecDeque,
    io::{self, Write},
    process::{Command, Stdio},
};

use segel_core::{IoError, Stream, Type, Value};
use segel_frontend::{Module, ProjectSource, check_project_with_streams};
use segel_model::{Host, Limits, evaluate_hosted};
use segel_native::{
    Backend, BuildOptions, Optimization, executable_with_options,
    interpreter::{ExecResult, Input, Interpreter, RuntimeValue},
};

const STREAMS: [Stream; 2] = [Stream::Stdin, Stream::Stdout];

fn example() -> Module {
    let units = [
        ProjectSource {
            module: "app",
            source: include_str!("../../../examples/stream-project/main.sg"),
        },
        ProjectSource {
            module: "ascii",
            source: include_str!("../../../examples/stream-project/ascii.sg"),
        },
    ];
    check_project_with_streams(&units, "app", &STREAMS).unwrap()
}

#[test]
fn record_batches_preserve_complete_and_partial_input_on_each_stop() {
    let units = [
        ProjectSource {
            module: "app",
            source: r#"
                use records::read_records;
                use records::record_boundary;
                fn main(input: &mut host::Reader) -> i32 effects(io) {
                    var bytes = [0u8; 5];
                    let batch = read_records(input, &mut bytes, 2);
                    assert(bytes[0] == 97 && bytes[1] == 98 && bytes[4] == 0);
                    if batch.records == 2 || batch.trailing == 1 { assert(bytes[2] == 99); }
                    return match (record_boundary(batch)) {
                        .Filled => filled(batch.records, batch.trailing),
                        .Eof => clean(batch.records, batch.trailing),
                        .Truncated => partial(batch.records, batch.trailing, 1),
                        .Error(error) => retryable(error, batch.records, batch.trailing),
                    };
                }
                fn filled(records: usize, trailing: usize) -> i32 {
                    assert(records == 2 && trailing == 0);
                    return 0;
                }
                fn clean(records: usize, trailing: usize) -> i32 {
                    assert(records == 1 && trailing == 0);
                    return 3;
                }
                fn partial(records: usize, trailing: usize, status: i32) -> i32 {
                    assert(records == 1 && trailing == 1);
                    return status;
                }
                fn retryable(error: host::IoError, records: usize, trailing: usize) -> i32 {
                    assert(error == .WouldBlock);
                    return partial(records, trailing, 2);
                }
            "#,
        },
        ProjectSource {
            module: "records",
            source: include_str!("../../../stdlib/records.sg"),
        },
    ];
    let streams = [Stream::Stdin];
    let module = check_project_with_streams(&units, "app", &streams).unwrap();
    let entry = module.entry().unwrap();
    let ir = segel_native::lower_to_ir(&module).unwrap();
    for (prefix, last, status) in [
        (b"abc".as_slice(), Ok(b"d".to_vec()), 0),
        (b"abc".as_slice(), Ok(Vec::new()), 1),
        (b"abc".as_slice(), Err(IoError::WouldBlock), 2),
        (b"ab".as_slice(), Ok(Vec::new()), 3),
    ] {
        let script = || {
            Script(VecDeque::from([
                Event::Read(4, Err(IoError::Interrupted)),
                Event::Read(4, Ok(prefix.to_vec())),
                Event::Read(4 - prefix.len(), last.clone()),
            ]))
        };
        let mut host = script();
        assert_eq!(
            evaluate_hosted(
                module.program(),
                entry,
                &streams,
                &mut host,
                Limits::default()
            ),
            Ok(Value::Int(Type::I32, status as u64))
        );
        assert!(host.0.is_empty());
        for optimize in [false, true] {
            let mut ir = ir.clone();
            if optimize {
                segel_ir::optimize::functions(&mut ir, |_| true);
            }
            let interpreter = Interpreter::new(ir, 200_000, 32);
            let mut host = script();
            let (outcome, _) = interpreter.invoke_hosted(
                entry,
                vec![Input::Capability(Stream::Stdin)],
                &mut host,
                None,
            );
            assert_eq!(
                outcome.result,
                ExecResult::Return(RuntimeValue::I32(status))
            );
            assert!(host.0.is_empty());
        }
    }
    let directory = tempfile::tempdir().unwrap();
    let binary = directory.path().join("records");
    for profile in profiles(Some("records::read_records")) {
        executable_with_options(&module, profile, &binary).unwrap();
        for (input, status) in [
            (b"abc".as_slice(), 1),
            (b"abcd".as_slice(), 0),
            (b"ab".as_slice(), 3),
        ] {
            let mut child = Command::new(&binary).stdin(Stdio::piped()).spawn().unwrap();
            child.stdin.take().unwrap().write_all(input).unwrap();
            assert_eq!(child.wait().unwrap().code(), Some(status));
        }
    }
}

#[test]
fn invalid_record_prefix_traps_before_writing() {
    let units = [
        ProjectSource {
            module: "app",
            source: r#"
                use stream::write_records;
                fn main(input: &mut host::Reader, output: &mut host::Writer) -> i32 effects(io) {
                    let data = b"abc";
                    write_records(output, &data, 2, 0xffff_ffff_ffff_ffff);
                    return 0;
                }
            "#,
        },
        ProjectSource {
            module: "stream",
            source: include_str!("../../../stdlib/stream.sg"),
        },
    ];
    let streams = STREAMS;
    let module = check_project_with_streams(&units, "app", &streams).unwrap();
    let entry = module.entry().unwrap();
    let mut host = Script(VecDeque::new());
    assert!(
        evaluate_hosted(
            module.program(),
            entry,
            &streams,
            &mut host,
            Limits::default()
        )
        .is_err()
    );
    let ir = segel_native::lower_to_ir(&module).unwrap();
    let interpreter = Interpreter::new(ir, 2_000_000, 256);
    let (run, _) = interpreter.invoke_hosted(
        entry,
        streams.into_iter().map(Input::Capability).collect(),
        &mut host,
        None,
    );
    assert!(matches!(run.result, ExecResult::Trap { .. }));
    let directory = tempfile::tempdir().unwrap();
    let binary = directory.path().join("invalid-prefix");
    for profile in profiles(Some("stream::write_records")) {
        executable_with_options(&module, profile, &binary).unwrap();
        let output = Command::new(&binary).output().unwrap();
        assert_eq!(output.status.code(), Some(125));
        assert!(output.stdout.is_empty());
    }
}

#[test]
fn stream_helpers_preserve_partial_transfers_and_no_progress() {
    let source = r#"
        use stream::read_up_to;
        use stream::write_records;
        fn main(input: &mut host::Reader, output: &mut host::Writer) -> i32 effects(io) {
            var bytes = [0u8; 3];
            match (read_up_to(input, &mut bytes[0..0])) {
                .Ok(count) => { assert(count == 0); },
                .Err(_) => { return 1; },
            }
            match (read_up_to(input, &mut bytes)) {
                .Ok(count) => { assert(count == 2); },
                .Err(_) => { return 2; },
            }
            assert(bytes[2] == 0);
            match (write_records(output, &bytes, 2, 0)) {
                .Ok(_) => {},
                .Err(_) => { return 3; },
            }
            return match (write_records(output, &bytes, 2, 1)) {
                .Ok(_) => 0,
                .Err(error) => write_error(error),
            };
        }
        fn write_error(error: host::IoError) -> i32 {
            if (error == .WouldBlock) return 4;
            return 5;
        }
    "#;
    let units = [
        ProjectSource {
            module: "app",
            source,
        },
        ProjectSource {
            module: "stream",
            source: include_str!("../../../stdlib/stream.sg"),
        },
    ];
    let module = check_project_with_streams(&units, "app", &STREAMS).unwrap();
    let entry = module.entry().unwrap();
    for stops in [false, true] {
        let script = || {
            let mut events = VecDeque::from([
                Event::Read(3, Err(IoError::Interrupted)),
                Event::Read(3, Ok(vec![b'a'])),
                Event::Read(2, Ok(vec![b'b'])),
                Event::Read(1, Ok(Vec::new())),
                Event::Write(b"ab", Err(IoError::Interrupted)),
                Event::Write(b"ab", Ok(1)),
            ]);
            events.push_back(Event::Write(b"b", Ok(usize::from(!stops))));
            Script(events)
        };
        let expected = if stops { 4 } else { 0 };
        let mut host = script();
        assert_eq!(
            evaluate_hosted(
                module.program(),
                entry,
                &STREAMS,
                &mut host,
                Limits::default()
            ),
            Ok(Value::Int(Type::I32, expected as u64))
        );
        assert!(host.0.is_empty());
        let ir = segel_native::lower_to_ir(&module).unwrap();
        let interpreter = Interpreter::new(ir, 2_000_000, 256);
        let mut host = script();
        let (run, _) = interpreter.invoke_hosted(
            entry,
            STREAMS.into_iter().map(Input::Capability).collect(),
            &mut host,
            None,
        );
        assert_eq!(run.result, ExecResult::Return(RuntimeValue::I32(expected)));
        assert!(host.0.is_empty());
    }
    let directory = tempfile::tempdir().unwrap();
    let binary = directory.path().join("stream");
    for profile in profiles(Some("stream::write_all")) {
        executable_with_options(&module, profile, &binary).unwrap();
        let mut child = Command::new(&binary)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        child.stdin.take().unwrap().write_all(b"ab").unwrap();
        let output = child.wait_with_output().unwrap();
        assert!(output.status.success());
        assert_eq!(output.stdout, b"ab");
    }
}

fn profiles(island: Option<&str>) -> Vec<BuildOptions> {
    let mut modes = Vec::new();
    for optimization in [Optimization::None, Optimization::Speed] {
        modes.push(BuildOptions::new(optimization));
        modes.push(BuildOptions {
            use_ir_lowering: true,
            ..BuildOptions::new(optimization)
        });
        if cfg!(feature = "llvm") {
            modes.push(BuildOptions {
                backend: Backend::Llvm,
                ..BuildOptions::new(optimization)
            });
        }
    }
    if cfg!(feature = "llvm")
        && let Some(name) = island
    {
        let mut options = BuildOptions::default();
        options.function_backend.insert(name.into(), Backend::Llvm);
        modes.push(options);
    }
    modes
}

enum Event {
    Read(usize, Result<Vec<u8>, IoError>),
    Write(&'static [u8], Result<usize, IoError>),
}

struct Script(VecDeque<Event>);

impl Host for Script {
    fn read(&mut self, capacity: usize) -> Result<Vec<u8>, IoError> {
        let Event::Read(expected, reply) = self.0.pop_front().expect("unexpected read") else {
            panic!("read before pending write");
        };
        assert_eq!(capacity, expected);
        reply
    }

    fn write(&mut self, bytes: &[u8]) -> Result<usize, IoError> {
        let Event::Write(expected, reply) = self.0.pop_front().expect("unexpected write") else {
            panic!("write before pending read");
        };
        assert_eq!(bytes, expected);
        reply
    }
}

#[test]
fn hosted_transfers_accept_live_allocated_buffers() {
    let source = ProjectSource {
        module: "app",
        source: r#"
            fn main(input: &mut host::Reader, output: &mut host::Writer) -> i32 effects(io) {
                with core::alloc(4) as bytes {
                    match (host::read(input, bytes)) {
                        .Ok(used) => {
                            return match (host::write(output, &*bytes[0..used])) {
                                .Ok(written) => written as i32,
                                .Err(_) => 9,
                            };
                        },
                        .Err(_) => { return 8; },
                    }
                }
            }
        "#,
    };
    let module = check_project_with_streams(&[source], "app", &STREAMS).unwrap();
    let script = || {
        Script(VecDeque::from([
            Event::Read(4, Ok(vec![0, 0xff, 42])),
            Event::Write(&[0, 0xff, 42], Ok(3)),
        ]))
    };
    let entry = module.entry().unwrap();
    let mut host = script();
    assert_eq!(
        evaluate_hosted(
            module.program(),
            entry,
            &STREAMS,
            &mut host,
            Limits::default()
        ),
        Ok(Value::Int(Type::I32, 3))
    );
    assert!(host.0.is_empty());
    let engine = Interpreter::new(segel_native::lower_to_ir(&module).unwrap(), 50_000, 64);
    let mut host = script();
    let (invocation, _) = engine.invoke_hosted(
        entry,
        STREAMS.into_iter().map(Input::Capability).collect(),
        &mut host,
        Default::default(),
    );
    assert_eq!(invocation.result, ExecResult::Return(RuntimeValue::I32(3)));
    assert!(host.0.is_empty());
    let dir = tempfile::tempdir().unwrap();
    let exe = dir.path().join("heap-stream");
    for mode in profiles(None) {
        executable_with_options(&module, mode, &exe).unwrap();
        let mut child = Command::new(&exe)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        child
            .stdin
            .take()
            .unwrap()
            .write_all(&[0, 0xff, 42])
            .unwrap();
        let output = child.wait_with_output().unwrap();
        assert_eq!(output.status.code(), Some(3));
        assert_eq!(output.stdout, [0, 0xff, 42]);
        assert!(output.stderr.is_empty());
    }
}

#[test]
fn model_retries_interruptions_and_reborrows_the_unwritten_suffix() {
    let module = example();
    let script = || {
        Script(VecDeque::from([
            Event::Read(16384, Err(IoError::Interrupted)),
            Event::Read(16384, Ok(b"xY\xff".to_vec())),
            Event::Write(b"XY\xff", Err(IoError::Interrupted)),
            Event::Write(b"XY\xff", Ok(1)),
            Event::Write(b"Y\xff", Ok(2)),
            Event::Read(16384, Ok(Vec::new())),
        ]))
    };
    let mut host = script();
    let result = evaluate_hosted(
        module.program(),
        module.entry().unwrap(),
        &STREAMS,
        &mut host,
        Limits::default(),
    );
    assert_eq!(result, Ok(Value::Int(Type::I32, 0)));
    assert!(host.0.is_empty());
    let ir = segel_native::lower_to_ir(&module).unwrap();
    for optimized in [false, true] {
        let mut ir = ir.clone();
        if optimized {
            segel_ir::optimize::functions(&mut ir, |_| true);
        }
        let engine = Interpreter::new(ir, 2_000_000, 256);
        let mut host = script();
        let (result, _) = engine.invoke_hosted(
            module.entry().unwrap(),
            STREAMS.into_iter().map(Input::Capability).collect(),
            &mut host,
            None,
        );
        assert_eq!(result.result, ExecResult::Return(RuntimeValue::I32(0)));
        assert!(host.0.is_empty());
    }

    let mut denied = Script(VecDeque::new());
    assert!(
        evaluate_hosted(
            module.program(),
            module.entry().unwrap(),
            &[Stream::Stdin],
            &mut denied,
            Limits::default()
        )
        .is_err()
    );
    assert!(denied.0.is_empty());

    let mut no_progress = Script(VecDeque::from([
        Event::Read(16384, Ok(b"a".to_vec())),
        Event::Write(b"A", Ok(0)),
    ]));
    assert_eq!(
        evaluate_hosted(
            module.program(),
            module.entry().unwrap(),
            &STREAMS,
            &mut no_progress,
            Limits::default()
        ),
        Ok(Value::Int(Type::I32, 3)),
    );
}

#[test]
fn native_stream_project_and_closed_pipe_match_the_model() {
    let module = example();
    let directory = tempfile::tempdir().unwrap();
    let program = directory.path().join("filter");
    let input: Vec<u8> = (0..50_000).map(|index| (index % 251) as u8).collect();
    let expected: Vec<_> = input.iter().map(u8::to_ascii_uppercase).collect();
    for mode in profiles(Some("ascii::uppercase")) {
        executable_with_options(&module, mode.clone(), &program)
            .unwrap_or_else(|error| panic!("{mode:?}: {error}"));
        let mut child = Command::new(&program)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        let mut stdin = child.stdin.take().unwrap();
        let output = std::thread::scope(|scope| {
            let bytes = &input;
            scope.spawn(move || stdin.write_all(bytes).unwrap());
            child.wait_with_output().unwrap()
        });
        assert!(output.status.success());
        assert_eq!(output.stdout, expected);
        assert!(output.stderr.is_empty());

        let (send_reader, mut send_writer) = io::pipe().unwrap();
        send_writer.write_all(b"a").unwrap();
        drop(send_writer);
        let (receive_reader, receive_writer) = io::pipe().unwrap();
        drop(receive_reader);
        let closed = Command::new(&program)
            .stdin(send_reader)
            .stdout(receive_writer)
            .output()
            .unwrap();
        assert_eq!(closed.status.code(), Some(4));
        assert!(closed.stderr.is_empty());
    }
}

#[test]
fn a_bad_window_traps_and_an_empty_window_has_no_host_transfer() {
    let source = r#"
        fn main(output: &mut host::Writer) -> i32 effects(io) {
            let bytes = b"X";
            let empty = host::write(output, &bytes[1..1]);
            match (empty) { .Ok(count) => { assert(count == 0); }, .Err(_) => { return 2; }, }
            let invalid = host::write(output, &bytes[0..2]);
            return 0;
        }
    "#;
    let grants = [Stream::Stdout];
    let module = check_project_with_streams(
        &[ProjectSource {
            module: "app",
            source,
        }],
        "app",
        &grants,
    )
    .unwrap();
    let mut host = Script(VecDeque::new());
    let Err(segel_model::Failure::Trap { kind, span }) = evaluate_hosted(
        module.program(),
        module.entry().unwrap(),
        &grants,
        &mut host,
        Limits::default(),
    ) else {
        panic!("expected bounds trap");
    };
    assert_eq!(kind, segel_core::Trap::IndexOutOfBounds);
    assert_eq!(span.start as usize, source.find("&bytes[0..2]").unwrap());
    let ir = segel_native::lower_to_ir(&module).unwrap();
    let engine = Interpreter::new(ir, 2_000_000, 256);
    let (result, _) = engine.invoke_hosted(
        module.entry().unwrap(),
        vec![Input::Capability(Stream::Stdout)],
        &mut host,
        None,
    );
    assert_eq!(result.result, ExecResult::Trap { kind, span });
    let directory = tempfile::tempdir().unwrap();
    let program = directory.path().join("window");
    for mode in profiles(None) {
        executable_with_options(&module, mode.clone(), &program)
            .unwrap_or_else(|error| panic!("{mode:?}: {error}"));
        let output = Command::new(&program).output().unwrap();
        assert_eq!(output.status.code(), Some(125));
        assert!(output.stdout.is_empty());
        assert_eq!(&output.stderr[4..8], &(kind.code() as u32).to_le_bytes());
        assert_eq!(&output.stderr[8..12], &span.start.to_le_bytes());
        assert_eq!(&output.stderr[12..16], &span.end.to_le_bytes());
    }
}
