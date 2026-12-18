//! Bounded observations from a single interpreter invocation.

use std::collections::{BTreeMap, VecDeque};

use segel_core::Type;
use serde::{Deserialize, Serialize};

use super::{EnumValue, Fields, Frame, Module, RuntimeValue, decode_fields, decode_frame_variant};

const MAX_TRACE_EVENTS: usize = 256;
const MAX_SCALAR_RETURNS: usize = 32;
const MAX_COVERAGE_BLOCKS: usize = 4096;
const MAX_INSPECTED_LOCALS: usize = 128;

#[derive(Clone, Copy, Debug, Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct ObservationOptions {
    pub trace_limit: usize,
    pub coverage: bool,
    pub locals_on_failure: bool,
    pub return_limit: usize,
}

impl ObservationOptions {
    pub fn validate(&self) -> Result<(), String> {
        if self.trace_limit > MAX_TRACE_EVENTS {
            return Err(format!("trace_limit must be at most {MAX_TRACE_EVENTS}"));
        }
        if self.return_limit > MAX_SCALAR_RETURNS {
            return Err(format!("return_limit must be at most {MAX_SCALAR_RETURNS}"));
        }
        Ok(())
    }
}

#[derive(Debug, Default, Serialize)]
pub struct Observations {
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub trace: Vec<TraceEntry>,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub trace_truncated: bool,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub coverage: Vec<BlockCoverage>,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub coverage_truncated: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub failure: Option<FailureFrame>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub returns: Vec<ScalarReturn>,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub returns_truncated: bool,
}

#[derive(Debug, Serialize)]
pub struct ScalarReturn {
    pub function: String,
    pub value: RuntimeValue,
}

#[derive(Debug, Serialize)]
pub struct Location {
    pub function: String,
    pub block: usize,
    pub instruction: usize,
}

#[derive(Debug, Serialize)]
pub struct TraceEntry {
    #[serde(flatten)]
    pub location: Location,
    #[serde(flatten)]
    pub event: TraceEvent,
}

#[derive(Debug, Serialize)]
#[serde(tag = "event", rename_all = "snake_case")]
pub enum TraceEvent {
    Enter,
    Call { callee: String },
    Return,
    Failure,
}

pub(super) enum Event {
    Enter,
    Call(usize),
    Return,
    Failure,
}

struct TraceRecord {
    function: usize,
    block: usize,
    instruction: usize,
    event: Event,
}

#[derive(Debug, Serialize)]
pub struct BlockCoverage {
    pub function: String,
    pub block: usize,
    pub visits: u64,
}

#[derive(Debug, Serialize)]
pub struct FailureFrame {
    #[serde(flatten)]
    pub location: Location,
    pub locals: Vec<Local>,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub locals_truncated: bool,
}

#[derive(Debug, Serialize)]
pub struct Local {
    pub slot: usize,
    pub value: LocalValue,
}

#[derive(Debug, Serialize)]
#[serde(untagged)]
pub enum LocalValue {
    Scalar(RuntimeValue),
    Struct {
        name: String,
        fields: Fields,
    },
    Enum {
        name: String,
        #[serde(flatten)]
        variant: EnumValue,
    },
}

#[derive(Default)]
pub(super) struct Observer {
    options: ObservationOptions,
    trace: VecDeque<TraceRecord>,
    trace_truncated: bool,
    coverage: BTreeMap<(usize, usize), u64>,
    coverage_truncated: bool,
    initialized: Vec<Vec<bool>>,
    failure: Option<FailureFrame>,
    returns: Vec<(usize, RuntimeValue)>,
    returns_truncated: bool,
}

impl Observer {
    pub fn new(options: ObservationOptions) -> Self {
        Self {
            options,
            ..Self::default()
        }
    }

    pub fn push(&mut self, locals: usize) {
        if self.options.locals_on_failure {
            self.initialized
                .push(vec![false; locals.min(MAX_INSPECTED_LOCALS)]);
        }
    }

    pub fn pop(&mut self) {
        if self.options.locals_on_failure {
            self.initialized.pop();
        }
    }

    pub fn write_local(&mut self, slot: usize) {
        if self.options.locals_on_failure
            && let Some(init) = self.initialized.last_mut().unwrap().get_mut(slot)
        {
            *init = true;
        }
    }

    pub fn move_local(&mut self, slot: usize) {
        if self.options.locals_on_failure
            && let Some(init) = self.initialized.last_mut().unwrap().get_mut(slot)
        {
            *init = false;
        }
    }

    pub fn enter(&mut self, frame: &Frame) {
        if self.options.coverage {
            let key = (frame.function, frame.block);
            if let Some(visits) = self.coverage.get_mut(&key) {
                *visits += 1;
            } else if self.coverage.len() < MAX_COVERAGE_BLOCKS {
                self.coverage.insert(key, 1);
            } else {
                self.coverage_truncated = true;
            }
        }
        self.trace(frame, 0, Event::Enter);
    }

    pub fn trace(&mut self, frame: &Frame, instruction: usize, event: Event) {
        if self.options.trace_limit != 0 {
            if self.trace.len() == self.options.trace_limit {
                self.trace.pop_front();
                self.trace_truncated = true;
            }
            self.trace.push_back(TraceRecord {
                function: frame.function,
                block: frame.block,
                instruction,
                event,
            });
        }
    }

    pub fn returned(&mut self, function: usize, ty: Type, bits: u64) {
        if self.options.return_limit != 0 && (ty == Type::Bool || ty.numeric_width().is_some()) {
            if self.returns.len() < self.options.return_limit {
                self.returns
                    .push((function, RuntimeValue::from_bits(ty, bits)));
            } else {
                self.returns_truncated = true;
            }
        }
    }

    pub fn failure(&mut self, frame: &Frame, module: &Module, instruction: usize, memory: &[u8]) {
        self.trace(frame, instruction, Event::Failure);
        if self.options.locals_on_failure {
            let code = &module.functions[frame.function];
            let initialized = self.initialized.last().unwrap();
            let locals = initialized
                .iter()
                .enumerate()
                .filter(|(slot, initialized)| {
                    **initialized && !module.needs_drop(code.locals[*slot])
                })
                .map(|(slot, _)| {
                    let ty = code.locals[slot];
                    let bits = frame.locals[slot];
                    let value = match ty {
                        Type::Enum(_) => LocalValue::Enum {
                            name: module.enum_type(ty).unwrap().name.clone(),
                            variant: decode_frame_variant(
                                module,
                                ty,
                                bits,
                                if module.is_inline_enum(ty) {
                                    frame.local_tags[slot]
                                } else {
                                    0
                                },
                                memory,
                            ),
                        },
                        Type::Struct(_) => {
                            let layout = module.struct_type(ty).unwrap();
                            let word = bits.to_le_bytes();
                            let bytes = if module.indirect_struct(ty).is_some() {
                                &memory[bits as usize..bits as usize + layout.size as usize]
                            } else {
                                &word[..layout.size as usize]
                            };
                            LocalValue::Struct {
                                name: layout.name.clone(),
                                fields: decode_fields(module, ty, bytes),
                            }
                        }
                        _ => LocalValue::Scalar(RuntimeValue::from_bits(ty, bits)),
                    };
                    Local { slot, value }
                })
                .collect();
            self.failure = Some(FailureFrame {
                location: location(frame, module, instruction),
                locals,
                locals_truncated: initialized.len() < code.locals.len(),
            });
        }
    }

    pub fn finish(self, module: &Module) -> Observations {
        Observations {
            trace: self
                .trace
                .into_iter()
                .map(|record| TraceEntry {
                    location: Location {
                        function: module.functions[record.function].name.clone(),
                        block: record.block,
                        instruction: record.instruction,
                    },
                    event: match record.event {
                        Event::Enter => TraceEvent::Enter,
                        Event::Call(id) => TraceEvent::Call {
                            callee: module.functions[id].name.clone(),
                        },
                        Event::Return => TraceEvent::Return,
                        Event::Failure => TraceEvent::Failure,
                    },
                })
                .collect(),
            trace_truncated: self.trace_truncated,
            coverage: self
                .coverage
                .into_iter()
                .map(|((function, block), visits)| BlockCoverage {
                    function: module.functions[function].name.clone(),
                    block,
                    visits,
                })
                .collect(),
            coverage_truncated: self.coverage_truncated,
            failure: self.failure,
            returns: self
                .returns
                .into_iter()
                .map(|(id, value)| ScalarReturn {
                    function: module.functions[id].name.clone(),
                    value,
                })
                .collect(),
            returns_truncated: self.returns_truncated,
        }
    }
}

fn location(frame: &Frame, module: &Module, instruction: usize) -> Location {
    Location {
        function: module.functions[frame.function].name.clone(),
        block: frame.block,
        instruction,
    }
}
