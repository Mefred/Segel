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
        u64::from(self.width) * u64::from(self.height) * 4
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

impl Capabilities {
    pub const NONE: Self = Self {
        window: None,
        graphics: None,
        timing: None,
    };

    pub fn is_empty(&self) -> bool {
        self.window.is_none() && self.graphics.is_none() && self.timing.is_none()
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
}

impl ApplicationOp {
    pub fn named(name: &str) -> Option<Self> {
        match name {
            "poll" => Some(Self::Poll),
            "present" => Some(Self::Present),
            "monotonic_ms" => Some(Self::MonotonicMs),
            "sleep_ms" => Some(Self::SleepMs),
            _ => None,
        }
    }

    pub fn grant(self) -> &'static str {
        match self {
            Self::Poll => "window",
            Self::Present => "graphics",
            Self::MonotonicMs => "timing.monotonic",
            Self::SleepMs => "timing.sleep",
        }
    }

    pub fn granted(self, caps: &Capabilities) -> bool {
        match self {
            Self::Poll => caps.window.is_some(),
            Self::Present => caps.graphics.is_some(),
            Self::MonotonicMs => caps.timing.is_some_and(|timing| timing.monotonic),
            Self::SleepMs => caps.timing.is_some_and(|timing| timing.sleep),
        }
    }

    pub fn argument(self) -> Option<Type> {
        match self {
            Self::SleepMs => Some(Type::U32),
            _ => None,
        }
    }

    pub fn has_buffer(self) -> bool {
        self == Self::Present
    }

    pub fn result(self) -> Type {
        match self {
            Self::MonotonicMs => Type::U64,
            _ => Type::Bool,
        }
    }
}
