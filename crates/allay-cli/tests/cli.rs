//! End-to-end tests of the `allay` binary.

use std::process::{Command, Output};

fn allay(args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_allay"))
        .args(args)
        .output()
        .expect("failed to run allay")
}

#[test]
fn prints_version() {
    let out = allay(&["--version"]);
    assert!(out.status.success());
    assert_eq!(
        String::from_utf8_lossy(&out.stdout),
        format!("allay {}\n", env!("CARGO_PKG_VERSION"))
    );
}

#[test]
fn rejects_unknown_arguments() {
    let out = allay(&["--nope"]);
    assert_eq!(out.status.code(), Some(2));
    assert!(String::from_utf8_lossy(&out.stderr).contains("Usage:"));
}
