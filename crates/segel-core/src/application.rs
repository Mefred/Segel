use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use crate::Type;

pub const MAX_SLEEP_MS: u64 = 1_000;

/// Project-owned grants for the manual application host. Existing streams
/// retain their separate typed entry parameters and ABI.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Capabilities {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub window: Option<Window>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub graphics: Option<Framebuffer>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub input: Option<Input>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub audio: Option<Audio>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub timing: Option<Timing>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Window {
    pub title: String,
    pub width: u32,
    pub height: u32,
    #[serde(default)]
    pub resizable: bool,
}

/// One tightly packed RGBA8 surface, scaled with nearest-neighbor sampling.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Framebuffer {
    pub width: u32,
    pub height: u32,
    #[serde(default)]
    pub vsync: bool,
}

impl Framebuffer {
    /// Validated manifests and verified IR bound both dimensions to 1024.
    pub fn bytes(self) -> u64 {
        (u64::from(self.width) * u64::from(self.height)).saturating_mul(4)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Timing {
    #[serde(default)]
    pub monotonic: bool,
    #[serde(default)]
    pub sleep: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Input {
    pub keyboard: bool,
    pub bindings: BTreeMap<String, Vec<String>>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub groups: BTreeMap<String, Vec<String>>,
}

/// Resolve a supported physical key to the corresponding SDL scancode suffix.
/// Symbols emitted by the linker never include manifest text verbatim.
pub fn physical_key(key: &str) -> Option<&str> {
    match key.as_bytes() {
        [b'K', b'e', b'y', b'A'..=b'Z'] => return Some(&key[3..]),
        [b'D', b'i', b'g', b'i', b't', b'0'..=b'9'] => return Some(&key[5..]),
        _ => {}
    }
    match key {
        "ArrowLeft" => Some("LEFT"),
        "ArrowRight" => Some("RIGHT"),
        "ArrowUp" => Some("UP"),
        "ArrowDown" => Some("DOWN"),
        "Space" => Some("SPACE"),
        "Escape" => Some("ESCAPE"),
        "Enter" => Some("RETURN"),
        "Tab" => Some("TAB"),
        "Backspace" => Some("BACKSPACE"),
        "ShiftLeft" => Some("LSHIFT"),
        "ShiftRight" => Some("RSHIFT"),
        _ => None,
    }
}

impl Input {
    pub fn action(&self, name: &str) -> Option<u32> {
        self.bindings
            .keys()
            .position(|key| key == name)
            .map(|index| index as u32)
    }

    pub fn group(&self, name: &str) -> Option<u32> {
        self.groups
            .keys()
            .position(|key| key == name)
            .map(|index| index as u32)
    }
}

fn valid_input_name(name: &str) -> bool {
    name.len() <= 32
        && name
            .bytes()
            .next()
            .is_some_and(|c| c.is_ascii_alphabetic() || c == b'_')
        && name.bytes().all(|c| c.is_ascii_alphanumeric() || c == b'_')
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Audio {
    pub sample_rate: u32,
    pub channels: u32,
    pub queue_frames: u32,
}

impl Audio {
    pub fn bytes_per_frame(self) -> u64 {
        u64::from(self.channels) * 2
    }

    pub fn valid_submission(self, len: u64) -> bool {
        len <= u64::from(self.queue_frames) * self.bytes_per_frame()
            && len.is_multiple_of(self.bytes_per_frame())
    }
}

impl Capabilities {
    pub const NONE: Self = Self {
        window: None,
        graphics: None,
        input: None,
        audio: None,
        timing: None,
    };

    pub fn is_empty(&self) -> bool {
        self.window.is_none()
            && self.graphics.is_none()
            && self.timing.is_none()
            && self.input.is_none()
            && self.audio.is_none()
    }

    pub fn validate(&self) -> Result<(), &'static str> {
        if let Some(window) = &self.window
            && (window.title.is_empty()
                || window.title.len() > 256
                || window.title.chars().any(char::is_control)
                || !(1..=8192).contains(&window.width)
                || !(1..=8192).contains(&window.height))
        {
            return Err(
                "window requires a 1–256 byte title without control characters and dimensions 1–8192",
            );
        }
        if let Some(graphics) = self.graphics {
            if self.window.is_none() {
                return Err("graphics requires the window capability");
            }
            if !(1..=1024).contains(&graphics.width) || !(1..=1024).contains(&graphics.height) {
                return Err("framebuffer dimensions must be 1–1024");
            }
        }
        if let Some(input) = &self.input {
            if self.window.is_none() || !input.keyboard {
                return Err("input requires the window capability and keyboard enabled");
            }
            if !(1..=32).contains(&input.bindings.len()) {
                return Err("keyboard input requires 1–32 named bindings");
            }
            for (name, keys) in &input.bindings {
                if !valid_input_name(name) {
                    return Err("an input action must be a 1–32 byte identifier");
                }
                if !(1..=8).contains(&keys.len())
                    || keys
                        .iter()
                        .enumerate()
                        .any(|(i, key)| physical_key(key).is_none() || keys[..i].contains(key))
                {
                    return Err("an input action needs 1–8 distinct supported physical keys");
                }
            }
            if input.groups.len() > 16 {
                return Err("keyboard input supports at most 16 action groups");
            }
            for (name, actions) in &input.groups {
                if !valid_input_name(name) || input.bindings.contains_key(name) {
                    return Err("an input group needs a distinct 1–32 byte identifier");
                }
                if !(1..=32).contains(&actions.len())
                    || actions.iter().enumerate().any(|(i, action)| {
                        !input.bindings.contains_key(action) || actions[..i].contains(action)
                    })
                {
                    return Err("an input group needs 1–32 distinct declared actions");
                }
            }
        }
        if let Some(audio) = self.audio
            && (!(8_000..=96_000).contains(&audio.sample_rate)
                || !matches!(audio.channels, 1 | 2)
                || !(1..=audio.sample_rate).contains(&audio.queue_frames))
        {
            return Err(
                "audio requires 8000–96000 Hz, 1 or 2 channels, and a queue of at most one second",
            );
        }
        if self
            .timing
            .is_some_and(|timing| !timing.monotonic && !timing.sleep)
        {
            return Err("timing requires monotonic or sleep to be enabled");
        }
        Ok(())
    }
}

/// Stable operation identifiers for the narrow native application ABI.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[repr(u32)]
pub enum ApplicationOp {
    Poll = 0,
    Present = 1,
    MonotonicMs = 2,
    SleepMs = 3,
    Held = 4,
    Pressed = 5,
    Released = 6,
    SubmitPcm = 7,
    QueuedPcmFrames = 8,
    HeldMask = 9,
}

impl ApplicationOp {
    pub fn named(name: &str) -> Option<Self> {
        match name {
            "poll" => Some(Self::Poll),
            "present" => Some(Self::Present),
            "monotonic_ms" => Some(Self::MonotonicMs),
            "sleep_ms" => Some(Self::SleepMs),
            "held" => Some(Self::Held),
            "pressed" => Some(Self::Pressed),
            "released" => Some(Self::Released),
            "submit_pcm" => Some(Self::SubmitPcm),
            "queued_pcm_frames" => Some(Self::QueuedPcmFrames),
            "held_mask" => Some(Self::HeldMask),
            _ => None,
        }
    }

    pub fn grant(self) -> &'static str {
        match self {
            Self::Poll => "window",
            Self::Present => "graphics",
            Self::MonotonicMs => "timing.monotonic",
            Self::SleepMs => "timing.sleep",
            Self::Held | Self::Pressed | Self::Released => "input",
            Self::HeldMask => "input.groups",
            Self::SubmitPcm | Self::QueuedPcmFrames => "audio",
        }
    }

    pub fn granted(self, caps: &Capabilities) -> bool {
        match self {
            Self::Poll => caps.window.is_some(),
            Self::Present => caps.graphics.is_some(),
            Self::MonotonicMs => caps.timing.is_some_and(|timing| timing.monotonic),
            Self::SleepMs => caps.timing.is_some_and(|timing| timing.sleep),
            Self::Held | Self::Pressed | Self::Released => caps.input.is_some(),
            Self::HeldMask => caps
                .input
                .as_ref()
                .is_some_and(|input| !input.groups.is_empty()),
            Self::SubmitPcm | Self::QueuedPcmFrames => caps.audio.is_some(),
        }
    }

    pub fn argument(self) -> Option<Type> {
        match self {
            Self::SleepMs | Self::Held | Self::Pressed | Self::Released | Self::HeldMask => {
                Some(Type::U32)
            }
            _ => None,
        }
    }

    pub fn has_buffer(self) -> bool {
        matches!(self, Self::Present | Self::SubmitPcm)
    }

    pub fn takes_input_name(self) -> bool {
        matches!(
            self,
            Self::Held | Self::Pressed | Self::Released | Self::HeldMask
        )
    }

    pub fn result(self) -> Type {
        match self {
            Self::MonotonicMs => Type::U64,
            Self::QueuedPcmFrames | Self::HeldMask => Type::U32,
            _ => Type::Bool,
        }
    }
}
