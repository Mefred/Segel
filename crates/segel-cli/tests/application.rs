use std::{
    fs,
    io::Write,
    path::{Path, PathBuf},
    process::{Command, Output, Stdio},
};

use serde_json::{Value, json};

fn cli() -> Command {
    Command::new(env!("CARGO_BIN_EXE_segel"))
}

fn request(command: &str, path: &Path, body: &Value) -> Output {
    let mut child = cli()
        .arg(command)
        .arg(path)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    writeln!(child.stdin.take().unwrap(), "{body}").unwrap();
    child.wait_with_output().unwrap()
}

fn project(dir: &Path, caps: Value, source: &str) -> PathBuf {
    let manifest = dir.join("app.sgproject");
    fs::write(dir.join("app.sg"), source).unwrap();
    fs::write(
        &manifest,
        json!({
            "format": 1, "root": "app", "modules": [{"name": "app", "path": "app.sg"}],
            "capabilities": caps
        })
        .to_string(),
    )
    .unwrap();
    manifest
}

#[test]
fn grants_gate_application_operations_and_dependencies() {
    let dir = tempfile::tempdir().unwrap();
    let manifest = project(
        dir.path(),
        json!({"graphics": {"width": 2, "height": 2}}),
        "fn main() -> i32 = 0;",
    );
    let result = cli().arg("check").arg(manifest).output().unwrap();
    assert!(!result.status.success());
    assert!(
        String::from_utf8_lossy(&result.stderr).contains("graphics requires the window capability")
    );

    let manifest = project(
        dir.path(),
        json!({"timing": {"monotonic": true}}),
        "fn main() -> i32 effects(io) { if host::sleep_ms(1) { return 1; } return 0; }",
    );
    let result = cli()
        .args(["check", "--json"])
        .arg(&manifest)
        .output()
        .unwrap();
    assert!(!result.status.success());
    assert!(String::from_utf8_lossy(&result.stderr).contains("timing.sleep"));

    fs::write(
        dir.path().join("app.sg"),
        "fn clock() -> u64 = host::monotonic_ms(); fn main() -> i32 effects(io) = 0;",
    )
    .unwrap();
    let result = cli()
        .args(["check", "--json"])
        .arg(manifest)
        .output()
        .unwrap();
    assert!(!result.status.success());
    assert!(String::from_utf8_lossy(&result.stderr).contains("S0134"));
}

#[test]
fn framebuffer_headless_oracle_checks_frames_and_error_results() {
    let manifest = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../examples/framebuffer/framebuffer.sgproject");
    for optimized in [false, true] {
        let result = request(
            "test-ir",
            &manifest,
            &json!({
                "function": "app::main", "optimized": optimized,
                "cases": [
                    {"host": {"application": {"open_polls": 2, "poll_ms": 4}},
                     "expect_frames": ["db196fda29181325", "1d24a4a3e3497b25"],
                     "expect": {"status": "return", "value": {"type": "i32", "value": 0}}},
                    {"host": {"application": {"open_polls": 1, "fail_present": true}},
                     "expect_frames": [],
                     "expect": {"status": "return", "value": {"type": "i32", "value": 2}}}
                ]
            }),
        );
        assert!(result.status.success(), "{:?}", result);
        let body: Value = serde_json::from_slice(&result.stdout).unwrap();
        assert_eq!(body["passed"], true);
        assert_eq!(body["cases"][0]["host"]["application"]["time_ms"], 44);
    }
}

#[cfg(all(target_os = "linux", target_arch = "x86_64"))]
#[test]
fn timing_links_without_sdl_and_runs_natively() {
    let dir = tempfile::tempdir().unwrap();
    let manifest = project(
        dir.path(),
        json!({"timing": {"monotonic": true, "sleep": true}}),
        r#"
        pub fn main() -> i32 effects(io) {
            let start = host::monotonic_ms();
            if host::sleep_ms(1001) { return 1; }
            if !host::sleep_ms(3) { return 2; }
            if host::monotonic_ms() < start + 3 { return 3; }
            return 0;
        }
    "#,
    );
    let executable = dir.path().join("app");
    let result = cli()
        .arg("build")
        .arg(manifest)
        .arg("-o")
        .arg(&executable)
        .output()
        .unwrap();
    assert!(result.status.success(), "{:?}", result);
    let binary = fs::read(&executable).unwrap();
    assert!(!binary.windows(7).any(|bytes| bytes == b"libSDL3"));
    assert!(Command::new(executable).status().unwrap().success());
}
