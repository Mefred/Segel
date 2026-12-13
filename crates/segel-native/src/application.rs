//! Emit the validated project configuration and link its host provider.

use std::{fmt::Write as _, fs, path::Path, process::Command};

use segel_core::{ApplicationOp, Capabilities, MAX_SLEEP_MS, physical_key};

use crate::Result;

fn pkg_config(argument: &str) -> Result<String> {
    let dependency =
        "window and audio capabilities require SDL3 >= 3.2 development files and pkg-config";
    let result = Command::new("pkg-config")
        .args([argument, "sdl3"])
        .output()
        .map_err(|error| format!("{dependency}: {error}"))?;
    if !result.status.success() {
        return Err(dependency.into());
    }
    Ok(String::from_utf8(result.stdout)?.trim().to_owned())
}

pub(crate) fn link(link: &mut Command, staging: &Path, caps: &Capabilities) -> Result<()> {
    let mut config = String::new();
    for (name, op) in [
        ("POLL", ApplicationOp::Poll),
        ("PRESENT", ApplicationOp::Present),
        ("MONOTONIC_MS", ApplicationOp::MonotonicMs),
        ("SLEEP_MS", ApplicationOp::SleepMs),
        ("HELD", ApplicationOp::Held),
        ("PRESSED", ApplicationOp::Pressed),
        ("RELEASED", ApplicationOp::Released),
        ("SUBMIT_PCM", ApplicationOp::SubmitPcm),
        ("QUEUED_PCM_FRAMES", ApplicationOp::QueuedPcmFrames),
        ("HELD_MASK", ApplicationOp::HeldMask),
    ] {
        writeln!(config, "#define OP_{name} {}", op as u32)?;
        if op.granted(caps) {
            writeln!(config, "#define SEGEL_{name} 1")?;
        }
    }
    writeln!(config, "#define MAX_SLEEP_MS {MAX_SLEEP_MS}")?;
    if let Some(window) = &caps.window {
        writeln!(config, "#define WINDOW_WIDTH {}", window.width)?;
        writeln!(config, "#define WINDOW_HEIGHT {}", window.height)?;
        writeln!(
            config,
            "#define WINDOW_RESIZABLE {}",
            u8::from(window.resizable)
        )?;
        config.push_str("static const char title[] = {");
        for byte in window.title.bytes() {
            write!(config, "{byte},")?;
        }
        config.push_str("0};\n");
    }
    if let Some(graphics) = caps.graphics {
        writeln!(config, "#define FRAME_WIDTH {}", graphics.width)?;
        writeln!(config, "#define FRAME_HEIGHT {}", graphics.height)?;
        writeln!(config, "#define FRAME_BYTES {}", graphics.bytes())?;
        writeln!(config, "#define FRAME_VSYNC {}", u8::from(graphics.vsync))?;
    }
    if let Some(input) = &caps.input {
        writeln!(config, "#define INPUT_ACTIONS {}", input.bindings.len())?;
        writeln!(
            config,
            "static const SDL_Scancode bindings[INPUT_ACTIONS][8] = {{"
        )?;
        for keys in input.bindings.values() {
            write!(config, "    {{")?;
            for key in keys {
                write!(
                    config,
                    "SDL_SCANCODE_{},",
                    physical_key(key).expect("checked physical key")
                )?;
            }
            writeln!(config, "}},")?;
        }
        writeln!(config, "}};")?;
        if !input.groups.is_empty() {
            writeln!(config, "#define INPUT_GROUPS {}", input.groups.len())?;
            writeln!(config, "static const uint8_t groups[INPUT_GROUPS][32] = {{")?;
            for members in input.groups.values() {
                write!(config, "    {{")?;
                for action in members {
                    write!(
                        config,
                        "{},",
                        1 + input.action(action).expect("checked input group")
                    )?;
                }
                writeln!(config, "}},")?;
            }
            writeln!(config, "}};")?;
        }
    }
    if let Some(audio) = caps.audio {
        writeln!(config, "#define AUDIO_RATE {}", audio.sample_rate)?;
        writeln!(config, "#define AUDIO_CHANNELS {}", audio.channels)?;
        writeln!(
            config,
            "#define AUDIO_FRAME_BYTES {}",
            audio.bytes_per_frame()
        )?;
        writeln!(
            config,
            "#define AUDIO_QUEUE_BYTES {}",
            u64::from(audio.queue_frames) * audio.bytes_per_frame()
        )?;
    }
    fs::write(staging.join("application_config.h"), config)?;
    let runtime = staging.join("application.c");
    fs::write(&runtime, include_bytes!("application.c"))?;
    link.args(["-O2", "-std=c11", "-Werror=implicit-function-declaration"])
        .arg(runtime);
    if caps.window.is_some() || caps.audio.is_some() {
        link.arg("-DSEGEL_SDL");
        pkg_config("--atleast-version=3.2")?;
        link.arg("-I").arg(pkg_config("--variable=includedir")?);
        link.arg("-L").arg(pkg_config("--variable=libdir")?);
        link.arg("-lSDL3");
    }
    Ok(())
}
