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
    // 1.1.0 was never released: the next push doesn't retry it, and says so.
    let unreleased = "why=the version is still 1.1.0, and there is no v1.1.0 tag here";
    let why = || release_plan(&root, &["push", "--before", "HEAD"]).1.lines().nth(1).map(str::to_owned);
    assert!(release_plan(&root, &["push", "--before", "HEAD"]).1.starts_with("mode=skip\n"));
    assert_eq!(why().as_deref(), Some(unreleased));
    git(&root, &["tag", "v1.1.0"]);
    assert_eq!(why().as_deref(), Some("why=the version is still 1.1.0"));
    assert!(release_plan(&root, &["push", "--before", "HEAD^"]).1.starts_with("mode=skip\n"));
    assert!(release_plan(&root, &["push", "--before", &"0".repeat(40)]).1.starts_with("mode=skip\n"));
    for missing in ["no-such-commit", ""] {
        assert_eq!(release_plan(&root, &["push", "--before", missing]), (Some(2), String::new()), "{missing:?}");
    }
}

#[test]
fn untagged_releases_what_no_push_raised() {
    let root = repo("untagged");
    git(&root, &["tag", "v-next"]);
    let first = |args: &[&str]| {
        let (code, out) = release_plan(&root, args);
        (code, out.lines().take(2).collect::<Vec<_>>().join(" "))
    };
    let push = ["push", "--untagged", "--before", "HEAD"];
    let pr = ["pr", "--untagged", "--branch", "fix", "--base", "HEAD"];
    assert_eq!(first(&push), (Some(0), "mode=release why=1.1.0 has no tag yet".into()));
    assert_eq!(first(&pr), (Some(0), "mode=dry-run why=merging this releases: 1.1.0 has no tag yet".into()));
    git(&root, &["tag", "v1.1.0"]);
    assert_eq!(first(&push), (Some(0), "mode=skip why=the version is still 1.1.0".into()));
    assert_eq!(first(&pr).1.split(' ').next(), Some("mode=skip"));
    // The push that lowers it fails, and so does every one after it until it is above all that is out. As text, v1.9.0
    // comes after v1.10.0, and with this setting git prints several tags to a line.
    git(&root, &["config", "column.ui", "always"]);
    git(&root, &["tag", "v1.9.0"]);
    git(&root, &["tag", "v1.10.0"]);
    set_version(&root, "1.9.4");
    set_version(&root, "1.9.5");
    assert_eq!(first(&["push", "--untagged", "--before", "HEAD^"]), (Some(2), String::new()));
    assert_eq!(first(&push), (Some(2), String::new()));
    assert_eq!(first(&pr), (Some(2), String::new()));
    // Without every tag it can't tell, even while the version stays the same.
    let shallow = root.with_file_name("untagged-shallow");
    let _ = std::fs::remove_dir_all(&shallow);
    git(&root, &["clone", "-q", "--depth=2", &format!("file://{}", root.display()), shallow.to_str().expect("UTF-8")]);
    for args in [push.as_slice(), pr.as_slice()] {
        assert_eq!(release_plan(&shallow, args), (Some(2), String::new()), "{args:?}");
    }
    assert_eq!(release_plan(&shallow, &["pr", "--branch", "fix", "--base", "HEAD"]).0, Some(0));
}

#[test]
fn the_root_can_be_below_the_top_of_the_repository() {
    let top = repo("below");
    let root = top.join("tool");
    std::fs::create_dir(&root).expect("mkdir");
    set_version(&root, "0.1.0");
    set_version(&root, "0.2.0");
    let (code, out) = release_plan(&root, &["push", "--before", "HEAD^"]);
    assert_eq!((code, out.lines().nth(1)), (Some(0), Some("why=the version went from 0.1.0 to 0.2.0")));
    std::fs::write(root.join("build.sh"), "true\n").expect("write");
    git(&root, &["add", "-A"]);
    git(&root, &["commit", "-qm", "build"]);
    for (path, want) in [("tool/build.sh", Some("mode=dry-run")), ("tool/Cargo.toml", Some("mode=skip")), ("build.sh", None)] {
        let (code, out) = release_plan(&root, &["pr", "--branch", "fix", "--base", "HEAD^", "--build-path", path]);
        assert_eq!((code, out.lines().next()), (Some(if want.is_some() { 0 } else { 2 }), want), "{path}");
    }
}

#[test]
fn a_version_is_the_first_only_if_the_manifest_before_had_none() {
    let root = repo("first");
    let commit = |manifest: Option<&str>| {
        let path = root.join("Cargo.toml");
        match manifest {
            Some(text) => std::fs::write(path, text).expect("write"),
            None => std::fs::remove_file(path).expect("remove"),
        }
        git(&root, &["add", "-A"]);
        git(&root, &["commit", "-qm", "manifest"]);
    };
    let first = "mode=release\nwhy=1.2.0 is the first version\n";
    for (before, want) in [
        (None, Some(first)),
        (Some("[workspace]\nmembers = []\n"), Some(first)),
        (Some("<<<<<<< HEAD\n[package]\nversion = \"1.2.0\"\n"), None),
        (Some("[package]\nversion = \"1.2\"\n"), None),
        (Some("[package]\nversion.workspace = true\n"), None),
    ] {
        commit(before);
        set_version(&root, "1.2.0");
        for args in [&["push", "--before", "HEAD^"][..], &["pr", "--branch", "fix", "--base", "HEAD^"]] {
            let (code, out) = release_plan(&root, args);
            match want {
                Some(_) if args[0] == "pr" => assert!(out.starts_with("mode=dry-run\n"), "{before:?}: {out}"),
                Some(want) => assert!(out.starts_with(want), "{before:?}: {out}"),
                None => assert_eq!((code, out), (Some(2), String::new()), "{before:?}"),
            }
        }
    }
    // The last one above can't be read. Once 1.2.0 is out that no longer matters.
    git(&root, &["tag", "v1.2.0"]);
    for args in [&["push", "--before", "HEAD^"][..], &["pr", "--branch", "fix", "--base", "HEAD^"]] {
        let (code, out) = release_plan(&root, args);
        assert_eq!((code, out.lines().next()), (Some(0), Some("mode=skip")), "{args:?}");
    }
}

#[test]
fn a_manual_run_needs_no_history() {
    let root = repo("manual");
    let want = "mode=dry-run\nwhy=started by hand\nversion=1.1.0\ntag=v1.1.0\nprerelease=false\n";
    assert_eq!(release_plan(&root, &["manual"]), (Some(0), want.into()));
    git(&root, &["tag", "v1.1.0"]);
    assert_eq!(release_plan(&root, &["manual"]), (Some(0), want.into()), "a version that is out can be rehearsed");
    // A `.git` that leads nowhere, or git would find this repository above the scratch one.
    std::fs::remove_dir_all(root.join(".git")).expect("remove");
    std::fs::write(root.join(".git"), "gitdir: nowhere\n").expect("write");
    assert_eq!(release_plan(&root, &["manual"]), (Some(0), want.into()));
    std::fs::remove_file(root.join("Cargo.toml")).expect("remove");
    assert_eq!(release_plan(&root, &["manual"]), (Some(2), String::new()), "no version");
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
    std::fs::create_dir(root.join("ci")).expect("mkdir");
    std::fs::write(root.join("ci/Dockerfile"), "FROM scratch\n").expect("write");
    git(&root, &["add", "-A"]);
    git(&root, &["commit", "-qm", "build"]);
    // The version stays 1.1.0; only Cargo.toml changes.
    std::fs::write(root.join("Cargo.toml"), "[package]\nversion = \"1.1.0\"\n# touched\n").expect("write");
    git(&root, &["commit", "-qam", "touch"]);
    let mode = |branch: &str, path: &str| {
        let (code, out) = release_plan(&root, &["pr", "--branch", branch, "--base", "HEAD^", "--build-path", path]);
        assert_eq!(code, Some(0));
        out.lines().next().unwrap_or_default().to_owned()
    };
    assert_eq!(mode("release/1.1.0", "ci/"), "mode=dry-run");
    assert_eq!(mode("fix", "Cargo.toml"), "mode=dry-run");
    assert_eq!(mode("fix", "ci/"), "mode=skip");
    assert_eq!(mode("release-notes", "ci/"), "mode=skip", "the prefix ends in a slash");
    // 1.1.0 was never released, and some workflows would release it on the merge.
    let why = |root: &Path, branch: &str, path: &str| {
        let out = release_plan(root, &["pr", "--branch", branch, "--base", "HEAD^", "--build-path", path]).1;
        out.lines().nth(1).unwrap_or_default().to_owned()
    };
    let plain = [
        ("fix", "ci/", "why=the pull request doesn't touch the release build"),
        ("fix", "Cargo.toml", "why=Cargo.toml changes how releases are built"),
        ("release/1.1.0", "ci/", "why=a release pull request"),
    ];
    for (branch, path, want) in plain {
        assert_eq!(why(&root, branch, path), format!("{want}, and there is no v1.1.0 tag here"));
    }
    // A shallow clone may just lack the tag, so nothing is said there.
    let shallow = root.with_file_name("pr-unreleased-shallow");
    let _ = std::fs::remove_dir_all(&shallow);
    git(&root, &["clone", "-q", "--depth=2", &format!("file://{}", root.display()), shallow.to_str().expect("UTF-8")]);
    git(&root, &["tag", "v1.1.0"]);
    for (branch, path, want) in plain {
        assert_eq!(why(&shallow, branch, path), want, "shallow");
        assert_eq!(why(&root, branch, path), want, "tagged");
    }
}

#[test]
fn a_build_path_is_a_whole_file_or_a_directory() {
    let root = repo("build-path");
    std::fs::create_dir(root.join("ci")).expect("mkdir");
    std::fs::write(root.join("ci/Dockerfile"), "FROM scratch\n").expect("write");
    git(&root, &["add", "-A"]);
    git(&root, &["commit", "-qm", "build"]);
    let pr = |paths: &[&str]| {
        let mut args = vec!["pr", "--branch", "fix", "--base", "HEAD^"];
        args.extend(paths.iter().flat_map(|p| ["--build-path", p]));
        let (code, out) = release_plan(&root, &args);
        (code, out.lines().next().unwrap_or_default().to_owned())
    };
    let decided = |mode: &str| (Some(0), format!("mode={mode}"));
    let error = (Some(2), String::new());
    assert_eq!(pr(&["ci/"]), decided("dry-run"));
    assert_eq!(pr(&["ci/Dockerfile"]), decided("dry-run"));
    assert_eq!(pr(&["Cargo.toml"]), decided("skip"), "there, and unchanged");
    for typo in ["ci/Docker", "ci", "c/", "Cargo.toml/", "./ci/", "ci/*", "/ci/", ""] {
        assert_eq!(pr(&[typo]), error, "{typo:?}");
        assert_eq!(pr(&["ci/", typo]), error, "{typo:?} beside one that matches");
    }
    git(&root, &["mv", "ci/Dockerfile", "Dockerfile"]);
    git(&root, &["commit", "-qm", "move"]);
    assert_eq!(pr(&["ci/"]), decided("dry-run"), "a file moved out of a build path changes it");
    git(&root, &["commit", "-q", "--allow-empty", "-m", "later"]);
    assert_eq!(pr(&["ci/"]), error, "gone before this pull request");
    std::fs::create_dir_all(root.join("ci")).expect("mkdir");
    std::fs::write(root.join("ci/a"), "a\n").expect("write");
    git(&root, &["add", "-A"]);
    git(&root, &["commit", "-qm", "back"]);
    git(&root, &["commit", "-q", "--allow-empty", "-m", "later"]);
    assert_eq!(pr(&["ci/", "Cargo.toml"]), decided("skip"), "a directory, unchanged");
}

#[test]
fn a_pull_request_that_raises_the_version_rehearses_whatever_its_branch() {
    let root = repo("pr-raised");
    let want =
        "mode=dry-run\nwhy=merging this releases: the version went from 1.0.0 to 1.1.0\nversion=1.1.0\ntag=v1.1.0\nprerelease=false\n";
    assert_eq!(release_plan(&root, &["pr", "--branch", "fix", "--base", "HEAD^"]), (Some(0), want.into()));
    git(&root, &["tag", "v1.1.0"]);
    assert!(release_plan(&root, &["pr", "--branch", "fix", "--base", "HEAD^"]).1.starts_with("mode=skip\n"), "already tagged");
}

#[test]
fn a_pull_request_that_lowers_the_version_fails_before_the_merge() {
    let root = repo("pr-lowered");
    set_version(&root, "0.9.0");
    assert_eq!(release_plan(&root, &["pr", "--branch", "fix", "--base", "HEAD^"]), (Some(2), String::new()));
    git(&root, &["tag", "v0.9.0"]);
    assert!(
        release_plan(&root, &["pr", "--branch", "fix", "--base", "HEAD^"]).1.starts_with("mode=skip\n"),
        "a revert to a released version"
    );
}

#[test]
fn a_stale_branch_is_compared_with_where_it_left_main() {
    let root = repo("pr-stale");
    std::fs::create_dir(root.join("ci")).expect("mkdir");
    std::fs::write(root.join("ci/Dockerfile"), "FROM scratch\n").expect("write");
    git(&root, &["add", "-A"]);
    git(&root, &["commit", "-qm", "build"]);
    git(&root, &["branch", "base"]);
    git(&root, &["checkout", "-q", "-b", "fix", "HEAD~2"]);
    std::fs::write(root.join("fix.txt"), "fix\n").expect("write");
    git(&root, &["add", "-A"]);
    git(&root, &["commit", "-qm", "fix"]);
    let args = ["pr", "--branch", "fix", "--base", "base", "--build-path", "ci/"];
    let (code, out) = release_plan(&root, &args);
    assert_eq!((code, out.lines().next()), (Some(0), Some("mode=skip")), "main's version bump and build file aren't the branch's");
}

/// GitHub checks out the pull request merged into main's tip, which can be newer than the event's base.
#[test]
fn on_a_merge_commit_the_first_parent_is_the_base() {
    let root = repo("pr-merge-commit");
    git(&root, &["checkout", "-q", "-b", "fix", "HEAD^"]);
    std::fs::write(root.join("fix.txt"), "fix\n").expect("write");
    git(&root, &["add", "-A"]);
    git(&root, &["commit", "-qm", "fix"]);
    git(&root, &["checkout", "-q", "--detach", "HEAD^"]);
    set_version(&root, "1.2.0");
    git(&root, &["merge", "-q", "--no-ff", "-m", "merge", "fix"]);
    let first_line = |base: &str| {
        let (code, out) = release_plan(&root, &["pr", "--branch", "fix", "--base", base]);
        assert_eq!(code, Some(0));
        out.lines().next().unwrap_or_default().to_owned()
    };
    assert_eq!(first_line("HEAD^1"), "mode=skip", "main raised the version, not the pull request");
    assert_eq!(first_line("v1.0.0"), "mode=dry-run", "an older base blames the pull request");
}

#[test]
fn a_pull_request_needs_a_base_it_shares_with_its_history() {
    let root = repo("pr-base");
    assert_eq!(release_plan(&root, &["pr", "--branch", "fix", "--base", "no-such-commit"]), (Some(2), String::new()));
    git(&root, &["branch", "base"]);
    git(&root, &["checkout", "-q", "--orphan", "other"]);
    git(&root, &["commit", "-q", "--allow-empty", "-m", "unrelated"]);
    assert_eq!(release_plan(&root, &["pr", "--branch", "fix", "--base", "base"]), (Some(2), String::new()));
}

#[test]
fn a_shallow_clone_decides_a_pull_request_only_while_the_version_is_unchanged() {
    let root = repo("pr-full");
    let shallow = root.with_file_name("pr-shallow");
    let _ = std::fs::remove_dir_all(&shallow);
    git(&root, &["clone", "-q", "--depth=2", &format!("file://{}", root.display()), shallow.to_str().expect("UTF-8")]);
    let (code, out) = release_plan(&shallow, &["pr", "--branch", "fix", "--base", "HEAD"]);
    assert_eq!((code, out.lines().next()), (Some(0), Some("mode=skip")));
    assert_eq!(release_plan(&shallow, &["pr", "--branch", "fix", "--base", "HEAD^"]), (Some(2), String::new()));
}

#[test]
fn versions_that_disagree_fail_the_check() {
    let root = repo("check");
    std::fs::create_dir(root.join("desktop")).expect("mkdir");
    std::fs::write(root.join("desktop/Cargo.toml"), "[package]\nversion = \"1.0.0\"\n").expect("write");
    assert_eq!(release_plan(&root, &["check"]), (Some(2), String::new()), "nothing to compare");
    let (code, out) = release_plan(&root, &["check", "desktop/Cargo.toml"]);
    assert_eq!((code, out.as_str()), (Some(1), "desktop/Cargo.toml has version 1.0.0, not 1.1.0\n"));
    assert_eq!(release_plan(&root, &["tag", "v1.0.0"]).0, Some(2));
    assert_eq!(release_plan(&root, &["check", "missing/Cargo.toml"]).0, Some(2));
    std::fs::write(root.join("desktop/Cargo.toml"), "[package]\nversion = \"1.1.0\"\n").expect("write");
    assert_eq!(release_plan(&root, &["check", "desktop/Cargo.toml"]), (Some(0), String::new()));
    let pinned = |pin: &str| {
        let text =
            format!("[workspace.package]\nversion = \"1.1.0\"\n[workspace.dependencies]\na = {{ path = \"a\", version = \"{pin}\" }}\n");
        std::fs::write(root.join("Cargo.toml"), text).expect("write");
        release_plan(&root, &["check"])
    };
    assert_eq!(pinned("=1.1.0"), (Some(0), String::new()));
    assert_eq!(pinned("1.1.0"), (Some(0), String::new()));
    assert_eq!(pinned("=1.0.0"), (Some(1), "Cargo.toml pins a to =1.0.0, not 1.1.0\n".into()));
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
    // The package's own name may come before the version.
    std::fs::write(&changelog, "## Tool 1.1.0\n- Second.\n").expect("write");
    assert_eq!(release_plan(&root, &["tag", "v1.1.0", "--changelog", "CHANGELOG.md"]), (Some(2), String::new()), "no name yet");
    let unnamed = std::fs::read_to_string(root.join("Cargo.toml")).expect("read");
    std::fs::write(root.join("Cargo.toml"), "[package]\nname = \"tool\"\nversion = \"1.1.0\"\n").expect("write");
    assert_eq!(release_plan(&root, &["tag", "v1.1.0", "--changelog", "CHANGELOG.md"]).0, Some(0));
    std::fs::write(root.join("Cargo.toml"), unnamed).expect("write");
    std::fs::write(&changelog, "## 1.0.0\n- First.\n").expect("write");
    assert_eq!(release_plan(&root, &["tag", "v1.1.0", "--changelog", "CHANGELOG.md"]), (Some(2), String::new()));
    let pr = |branch: &str, base: &str| release_plan(&root, &["pr", "--branch", branch, "--base", base, "--changelog", "CHANGELOG.md"]);
    assert_eq!(pr("release/1.1.0", "HEAD^"), (Some(2), String::new()));
    assert_eq!(pr("fix", "HEAD^"), (Some(2), String::new()), "merging it would release");
    assert_eq!(
        pr("fix", "HEAD"),
        (
            Some(0),
            "mode=skip\nwhy=the pull request doesn't touch the release build, and there is no v1.1.0 tag here\nversion=1.1.0\ntag=v1.1.0\nprerelease=false\n"
                .into()
        )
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
