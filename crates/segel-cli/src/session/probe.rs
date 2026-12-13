use std::collections::{HashSet, VecDeque};

use segel_core::{
    ApplicationInput, ApplicationOp, Audio, Capabilities, IoError, Value, physical_key,
};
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
    #[serde(default)]
    keys: Vec<KeyEvent>,
    #[serde(default)]
    fail_audio: bool,
}

#[derive(Clone, Deserialize)]
#[serde(deny_unknown_fields)]
struct KeyEvent {
    poll: u32,
    change: KeyChange,
}

#[derive(Clone, Deserialize)]
#[serde(rename_all = "snake_case")]
enum KeyChange {
    Down(String),
    Up(String),
    FocusLost,
}

struct InputSimulation {
    config: ApplicationInput,
    groups: Vec<Vec<u32>>,
    events: VecDeque<KeyEvent>,
    down: HashSet<String>,
    held: u64,
    pressed: u64,
    released: u64,
}

impl InputSimulation {
    fn update(&mut self) {
        let mut next = 0;
        for (id, keys) in self.config.bindings.values().enumerate() {
            if keys.iter().any(|key| self.down.contains(key)) {
                next |= 1 << id;
            }
        }
        self.pressed |= next & !self.held;
        self.released |= self.held & !next;
        self.held = next;
    }

    fn poll(&mut self, poll: u32, open: bool) {
        self.pressed = 0;
        self.released = 0;
        while self.events.front().is_some_and(|event| event.poll == poll) {
            match self.events.pop_front().unwrap().change {
                KeyChange::Down(key) => {
                    self.down.insert(key);
                }
                KeyChange::Up(key) => {
                    self.down.remove(&key);
                }
                KeyChange::FocusLost => self.down.clear(),
            }
            self.update();
        }
        if !open {
            self.down.clear();
            self.update();
        }
    }
}

struct AudioSimulation {
    config: Audio,
    queued: u64,
    remainder: u64,
    fail: bool,
    hashes: Vec<String>,
}

struct Simulation {
    open_polls: u32,
    polls: u32,
    poll_ms: u32,
    time_ms: u64,
    fail_present: bool,
    frame_hashes: Vec<String>,
    input: Option<InputSimulation>,
    audio: Option<AudioSimulation>,
}

impl Simulation {
    fn advance(&mut self, ms: u64) {
        self.time_ms = self.time_ms.saturating_add(ms);
        if let Some(audio) = self.audio.as_mut() {
            let consumed = audio.remainder + ms * u64::from(audio.config.sample_rate);
            audio.remainder = consumed % 1_000;
            audio.queued = audio.queued.saturating_sub(consumed / 1_000);
        }
    }
}

fn checksum(bytes: &[u8]) -> String {
    let hash = bytes.iter().fold(0xcbf29ce484222325_u64, |hash, byte| {
        (hash ^ u64::from(*byte)).wrapping_mul(0x100000001b3)
    });
    format!("{hash:016x}")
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
            if let Some(audio) = &app.audio {
                report["application"]["pcm"] =
                    json!({"hashes": audio.hashes, "queued_frames": audio.queued});
            }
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
        if (!spec.keys.is_empty() && grants.input.is_none()) || spec.keys.len() > 4_096 {
            return Err("scripted input requires an input grant and at most 4,096 events".into());
        }
        if spec
            .keys
            .windows(2)
            .any(|events| events[0].poll > events[1].poll)
            || spec.keys.iter().any(|event| {
                event.poll == 0
                    || event.poll > spec.open_polls + 1
                    || match &event.change {
                        KeyChange::Down(key) | KeyChange::Up(key) => physical_key(key).is_none(),
                        KeyChange::FocusLost => false,
                    }
            })
        {
            return Err("key events require valid physical keys and nondecreasing poll numbers starting at 1".into());
        }
        self.application = Some(Simulation {
            open_polls: spec.open_polls,
            polls: 0,
            poll_ms: spec.poll_ms,
            time_ms: 0,
            fail_present: spec.fail_present,
            frame_hashes: Vec::new(),
            input: grants.input.as_ref().map(|config| InputSimulation {
                config: config.clone(),
                groups: config
                    .groups
                    .values()
                    .map(|group| {
                        group
                            .iter()
                            .map(|action| config.action(action).expect("checked input group"))
                            .collect()
                    })
                    .collect(),
                events: spec.keys.iter().cloned().collect(),
                down: HashSet::new(),
                held: 0,
                pressed: 0,
                released: 0,
            }),
            audio: grants.audio.map(|config| AudioSimulation {
                config,
                queued: 0,
                remainder: 0,
                fail: spec.fail_audio,
                hashes: Vec::new(),
            }),
        });
        Ok(())
    }

    pub(crate) fn frames(&self) -> Option<&[String]> {
        self.application
            .as_ref()
            .map(|app| app.frame_hashes.as_slice())
    }

    pub(crate) fn pcm(&self) -> Option<&[String]> {
        Some(&self.application.as_ref()?.audio.as_ref()?.hashes)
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
                app.advance(u64::from(app.poll_ms));
                let open = app.polls <= app.open_polls;
                if let Some(input) = app.input.as_mut() {
                    input.poll(app.polls, open);
                }
                u64::from(open)
            }
            ApplicationOp::Present => {
                if app.fail_present || app.polls > app.open_polls || app.frame_hashes.len() == 256 {
                    0
                } else {
                    app.frame_hashes.push(checksum(bytes));
                    1
                }
            }
            ApplicationOp::MonotonicMs => app.time_ms,
            ApplicationOp::SleepMs => {
                app.advance(value);
                1
            }
            ApplicationOp::Held => (app.input.as_ref()?.held >> value) & 1,
            ApplicationOp::Pressed => (app.input.as_ref()?.pressed >> value) & 1,
            ApplicationOp::Released => (app.input.as_ref()?.released >> value) & 1,
            ApplicationOp::HeldMask => {
                let input = app.input.as_ref()?;
                input.groups[value as usize]
                    .iter()
                    .enumerate()
                    .fold(0, |mask, (bit, action)| {
                        mask | (((input.held >> action) & 1) << bit)
                    })
            }
            ApplicationOp::SubmitPcm => {
                let audio = app.audio.as_mut()?;
                let frames = bytes.len() as u64 / audio.config.bytes_per_frame();
                if audio.fail
                    || audio.queued + frames > u64::from(audio.config.queue_frames)
                    || (!bytes.is_empty() && audio.hashes.len() == 256)
                {
                    0
                } else {
                    if !bytes.is_empty() {
                        audio.hashes.push(checksum(bytes));
                        audio.queued += frames;
                    }
                    1
                }
            }
            ApplicationOp::QueuedPcmFrames => {
                let audio = app.audio.as_ref()?;
                if audio.fail {
                    u64::from(u32::MAX)
                } else {
                    audio.queued
                }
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
