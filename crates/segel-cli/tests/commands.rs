use std::{path::Path, process::Command};

#[test]
fn evaluates_example() {
    let input = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../examples/sum.sg");
    let output = Command::new(env!("CARGO_BIN_EXE_segel"))
        .arg("eval")
        .arg(input)
        .output()
        .unwrap();
    assert!(output.status.success(), "{:?}", output.stderr);
    assert_eq!(output.stdout, b"115\n");
}
