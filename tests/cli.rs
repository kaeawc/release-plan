//! Runs the built binary on throwaway git repositories.

use std::path::{Path, PathBuf};
use std::process::Command;

fn git(root: &Path, args: &[&str]) {
    let id = ["-c", "user.name=t", "-c", "user.email=t@example.invalid", "-c", "commit.gpgsign=false", "-c", "tag.gpgsign=false"];
    assert!(Command::new("git").args(id).args(args).current_dir(root).status().expect("git").success(), "{args:?}");
}

fn release_plan(root: &Path, args: &[&str]) -> (Option<i32>, String) {
    let out = Command::new(env!("CARGO_BIN_EXE_release-plan")).arg("-C").arg(root).args(args).output().expect("run release-plan");
    (out.status.code(), String::from_utf8_lossy(&out.stdout).into_owned())
}

fn set_version(root: &Path, version: &str) {
    std::fs::write(root.join("Cargo.toml"), format!("[package]\nversion = \"{version}\"\n")).expect("write");
    git(root, &["add", "-A"]);
    git(root, &["commit", "-qm", version]);
}

/// Two commits: 1.0.0, tagged, then 1.1.0.
fn repo(name: &str) -> PathBuf {
    let root = Path::new(env!("CARGO_TARGET_TMPDIR")).join(name);
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(&root).expect("mkdir");
    git(&root, &["init", "-q"]);
    set_version(&root, "1.0.0");
    git(&root, &["tag", "v1.0.0"]);
    set_version(&root, "1.1.0");
    root
}

#[test]
fn a_push_is_decided_from_the_history_and_the_tags() {
    let root = repo("push");
    let want = "mode=release\nwhy=the version went from 1.0.0 to 1.1.0\nversion=1.1.0\ntag=v1.1.0\nprerelease=false\n";
    assert_eq!(release_plan(&root, &["push", "--before", "HEAD^"]), (Some(0), want.into()));
    assert!(release_plan(&root, &["push", "--before", "HEAD"]).1.starts_with("mode=skip\n"));
    git(&root, &["tag", "v1.1.0"]);
    assert!(release_plan(&root, &["push", "--before", "HEAD^"]).1.starts_with("mode=skip\n"));
    assert!(release_plan(&root, &["push", "--before", &"0".repeat(40)]).1.starts_with("mode=skip\n"));
    assert_eq!(release_plan(&root, &["push", "--before", "no-such-commit"]), (Some(2), String::new()));
}

#[test]
fn a_shallow_clone_cannot_decide_a_push() {
    let root = repo("full");
    let shallow = root.with_file_name("shallow");
    let _ = std::fs::remove_dir_all(&shallow);
    git(&root, &["clone", "-q", "--depth=1", &format!("file://{}", root.display()), shallow.to_str().expect("UTF-8")]);
    assert_eq!(release_plan(&shallow, &["push", "--before", "HEAD"]), (Some(2), String::new()));
}

#[test]
fn a_pull_request_rehearses_only_release_changes() {
    let root = repo("pr");
    let mode = |branch: &str, path: &str| {
        let (code, out) = release_plan(&root, &["pr", "--branch", branch, "--base", "HEAD^", "--build-path", path]);
        assert_eq!(code, Some(0));
        out.lines().next().unwrap_or_default().to_owned()
    };
    assert_eq!(mode("release/1.1.0", "ci/"), "mode=dry-run");
    assert_eq!(mode("fix", "Cargo.toml"), "mode=dry-run");
    assert_eq!(mode("fix", "ci/"), "mode=skip");
}

#[test]
fn versions_that_disagree_fail_the_check() {
    let root = repo("check");
    std::fs::create_dir(root.join("desktop")).expect("mkdir");
    std::fs::write(root.join("desktop/Cargo.toml"), "[package]\nversion = \"1.0.0\"\n").expect("write");
    assert_eq!(release_plan(&root, &["check"]), (Some(0), String::new()));
    let (code, out) = release_plan(&root, &["check", "desktop/Cargo.toml"]);
    assert_eq!((code, out.as_str()), (Some(1), "desktop/Cargo.toml has version 1.0.0, not 1.1.0\n"));
    assert_eq!(release_plan(&root, &["tag", "v1.0.0"]).0, Some(2));
    assert_eq!(release_plan(&root, &["check", "missing/Cargo.toml"]).0, Some(2));
}

#[test]
fn a_release_needs_the_changelog_to_have_its_entry() {
    let root = repo("changelog");
    let push = |extra: &[&str]| release_plan(&root, &[&["push", "--before", "HEAD^"], extra].concat());
    let changelog = root.join("CHANGELOG.md");
    assert_eq!(push(&[]).0, Some(0), "without the flag nothing changes");
    std::fs::write(&changelog, "# Changelog\n\n## [1.0.0]\n\n- First.\n\n## [1.1.0]\n").expect("write");
    assert_eq!(push(&["--changelog", "CHANGELOG.md"]), (Some(2), String::new()));
    std::fs::write(&changelog, "# Changelog\n\n## [1.1.0] - 2026-12-12\n\n- Second.\n").expect("write");
    let (code, out) = push(&["--changelog", "CHANGELOG.md"]);
    assert_eq!((code, out.lines().next()), (Some(0), Some("mode=release")));
    assert_eq!(release_plan(&root, &["tag", "v1.1.0", "--changelog", "CHANGELOG.md"]).0, Some(0));
    std::fs::write(&changelog, "## 1.0.0\n- First.\n").expect("write");
    assert_eq!(release_plan(&root, &["tag", "v1.1.0", "--changelog", "CHANGELOG.md"]), (Some(2), String::new()));
    let pr = |branch: &str| release_plan(&root, &["pr", "--branch", branch, "--base", "HEAD^", "--changelog", "CHANGELOG.md"]);
    assert_eq!(pr("release/1.1.0"), (Some(2), String::new()));
    assert_eq!(
        pr("fix"),
        (Some(0), "mode=skip\nwhy=the pull request doesn't touch the release build\nversion=1.1.0\ntag=v1.1.0\nprerelease=false\n".into())
    );
}

#[test]
fn a_changelog_that_cannot_be_read_is_an_error_even_when_the_event_skips() {
    let root = repo("changelog-missing");
    let args = ["push", "--before", "HEAD", "--changelog", "CHANGELOG.md"];
    assert_eq!(release_plan(&root, &args), (Some(2), String::new()), "a skip");
    assert_eq!(release_plan(&root, &["pr", "--branch", "fix", "--base", "HEAD^", "--changelog", "CHANGELOG.md"]).0, Some(2));
    assert_eq!(release_plan(&root, &["push", "--before", "HEAD"]).0, Some(0));
}
