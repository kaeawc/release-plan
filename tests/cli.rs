//! Runs the built binary the way CI does.

use std::process::Command;

#[test]
fn prints_its_version() {
    let out = Command::new(env!("CARGO_BIN_EXE_release-plan")).arg("--version").output().expect("run release-plan");
    assert!(out.status.success());
    assert_eq!(String::from_utf8_lossy(&out.stdout).trim(), concat!("release-plan ", env!("CARGO_PKG_VERSION")));
}
