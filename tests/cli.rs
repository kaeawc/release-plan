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

fn release_plan_with_stdin(root: &Path, args: &[&str], stdin: &str) -> (Option<i32>, String) {
    use std::io::Write as _;
    let mut child = Command::new(env!("CARGO_BIN_EXE_release-plan"))
        .arg("-C")
        .arg(root)
        .args(args)
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::null())
        .spawn()
        .expect("run release-plan");
    child.stdin.take().expect("stdin").write_all(stdin.as_bytes()).expect("write stdin");
    let out = child.wait_with_output().expect("wait");
    (out.status.code(), String::from_utf8_lossy(&out.stdout).into_owned())
}

fn head(root: &Path, rev: &str) -> String {
    let out = Command::new("git").arg("-C").arg(root).args(["rev-parse", rev]).output().expect("git");
    String::from_utf8_lossy(&out.stdout).trim().to_owned()
}

#[test]
fn pick_tags_the_newest_commit_whose_own_run_passed() {
    let root = repo("pick");
    let (tip, c) = (head(&root, "HEAD"), head(&root, "HEAD^"));
    let list = format!("{tip} 7200 failure\n{c} 3600 success\n");
    let want = format!(
        "mode=release\nwhy={} is the newest commit whose own CI run passed, 1 behind the tip\nc={c}\nversion=1.0.0\ntag=v1.0.0\nbehind=1\nhours=1\nleft-out={tip}\n",
        &c[..12]
    );
    assert_eq!(release_plan_with_stdin(&root, &["pick", "--commits", "-", "--highest", "none"], &list), (Some(0), want.clone()));
    std::fs::write(root.join("commits.txt"), &list).expect("write");
    assert_eq!(release_plan(&root, &["pick", "--commits", "commits.txt", "--highest", "0.9.0"]).1, want);
    // The version is read at C, not at the tip: 1.0.0 is tagged, so it isn't above the highest tag.
    let (code, out) = release_plan(&root, &["pick", "--commits", "commits.txt", "--highest", "v1.0.0"]);
    assert_eq!(
        (code, out.lines().take(2).collect::<Vec<_>>()),
        (Some(0), vec!["mode=refuse", "why=1.0.0 isn't above the highest tag, v1.0.0: main must carry the next version"])
    );
    let pending = format!("{tip} 7200 pending\n{c} 3600 success\n");
    assert!(release_plan_with_stdin(&root, &["pick", "--commits", "-", "--highest", "none"], &pending).1.starts_with("mode=wait\n"));
    // GitHub's own words, as `lock` reads them: not finished waits, any conclusion but success and cancelled fails.
    for status in ["queued", "in_progress", "waiting", "requested"] {
        let list = format!("{tip} 7200 {status}\n{c} 3600 success\n");
        assert!(
            release_plan_with_stdin(&root, &["pick", "--commits", "-", "--highest", "none"], &list).1.starts_with("mode=wait\n"),
            "{status}"
        );
    }
    for status in ["startup_failure", "timed_out", "action_required", "neutral", "skipped", "stale"] {
        let list = format!("{tip} 7200 {status}\n{c} 3600 success\n");
        assert_eq!(
            release_plan_with_stdin(&root, &["pick", "--commits", "-", "--highest", "none"], &list),
            (Some(0), want.clone()),
            "{status}"
        );
    }
    let cancelled = format!("{tip} 7200 cancelled\n{c} 3600 success\n");
    assert_eq!(release_plan_with_stdin(&root, &["pick", "--commits", "-", "--highest", "none"], &cancelled), (Some(0), want.clone()));
    // What can't be right is an error.
    for (list, highest) in [
        ("", "none"),
        (&*format!("{tip} 1 done\n"), "none"),
        (&*format!("{tip} 1 completed\n"), "none"),
        (&*list, "latest"),
        (&*format!("{} 1 success\n", "f".repeat(40)), "none"),
    ] {
        assert_eq!(
            release_plan_with_stdin(&root, &["pick", "--commits", "-", "--highest", highest], list),
            (Some(2), String::new()),
            "{list:?}"
        );
    }
    assert_eq!(release_plan(&root, &["pick", "--commits", "missing.txt", "--highest", "none"]).0, Some(2));
    assert_eq!(release_plan_with_stdin(&root, &["pick", "--commits", "-", "--highest", "none", "--require", "HEAD"], &list).0, Some(2));
    let (code, out) = release_plan_with_stdin(&root, &["pick", "--commits", "-", "--highest", "none", "--require", &tip], &list);
    assert_eq!((code, out.lines().next()), (Some(0), Some("mode=refuse")), "the fix isn't in C");
}

#[test]
fn lock_decides_from_flags() {
    let root = repo("lock");
    let lock = |args: &[&str]| release_plan(&root, &[&["lock", "--run", "7"], args].concat());
    assert_eq!(lock(&["--owner", "none"]), (Some(0), "action=continue\nwhy=no release holds the lock\n".into()));
    assert_eq!(lock(&["--owner", "7"]).1.lines().next(), Some("action=continue"));
    assert_eq!(lock(&["--owner", "unknown"]).1.lines().next(), Some("action=refuse"));
    let other = |status: &str, tag_run: &str, past: &str| {
        lock(&["--owner", "3", "--owner-status", status, "--tag-run", tag_run, "--main-past", past]).1.lines().next().map(str::to_owned)
    };
    assert_eq!(other("running", "3", "true").as_deref(), Some("action=refuse"));
    assert_eq!(other("cancelled", "none", "false").as_deref(), Some("action=delete"));
    assert_eq!(other("cancelled", "3", "true").as_deref(), Some("action=rerun-failed"));
    assert_eq!(other("success", "3", "false").as_deref(), Some("action=rerun-bump"));
    assert_eq!(other("success", "3", "true").as_deref(), Some("action=delete"));
    // The tag names another run, or none: a person finishes it, unless main is past another run's.
    for status in ["success", "failure"] {
        assert_eq!(other(status, "5", "false").as_deref(), Some("action=refuse"), "{status}");
        assert_eq!(other(status, "5", "true").as_deref(), Some("action=delete"), "{status}");
        assert_eq!(other(status, "unknown", "true").as_deref(), Some("action=refuse"), "{status}");
    }
    // `--held` compares with main's version in Cargo.toml, 1.1.0.
    for (held, want) in [("1.0.0", "action=delete"), ("1.1.0", "action=rerun-bump")] {
        let (code, out) = lock(&["--owner", "3", "--owner-status", "success", "--tag-run", "3", "--held", held]);
        assert_eq!((code, out.lines().next()), (Some(0), Some(want)), "{held}");
    }
    // A fact the case needs, missing or wrong, is an error.
    assert_eq!(lock(&["--owner", "3", "--owner-status", "success", "--tag-run", "3"]), (Some(2), String::new()));
    assert_eq!(lock(&["--owner", "3", "--owner-status", "success"]), (Some(2), String::new()));
    assert_eq!(lock(&["--owner", "3"]), (Some(2), String::new()));
    assert_eq!(lock(&["--owner", "someone"]).0, Some(2));
    assert_eq!(lock(&["--owner", "3", "--owner-status", "done"]).0, Some(2));
    for bad in ["true", "", "-1", "run 3"] {
        assert_eq!(lock(&["--owner", "3", "--owner-status", "success", "--tag-run", bad, "--main-past", "true"]).0, Some(2), "{bad:?}");
    }
    assert_eq!(lock(&["--owner", "3", "--owner-status", "success", "--tagged", "true", "--main-past", "true"]).0, Some(2), "gone");
    // Every status and conclusion GitHub gives a run: not finished, or finished other than with success.
    for status in ["queued", "in_progress", "waiting", "requested", "pending"] {
        assert_eq!(other(status, "3", "true").as_deref(), Some("action=refuse"), "{status}");
    }
    for status in ["timed_out", "startup_failure", "neutral", "skipped", "stale", "action_required"] {
        assert_eq!(other(status, "none", "false").as_deref(), Some("action=delete"), "{status}");
        assert_eq!(other(status, "3", "true").as_deref(), Some("action=rerun-failed"), "{status}");
    }
    let (code, out) = lock(&["--owner", "3", "--owner-status", "unknown", "--tag-run", "3", "--main-past", "true"]);
    assert_eq!((code, out.lines().next()), (Some(0), Some("action=refuse")), "an owner that can't be read");
}

const MANIFEST: &str =
    "[package]\nname = \"my-tool\"\nversion = \"{}\"\nedition = \"2024\"\n\n[dependencies]\nclap = { version = \"4\" }\n";
const LOCK: &str = "version = 4\n\n[[package]]\nname = \"clap\"\nversion = \"4.5.0\"\nsource = \"registry+https://github.com/rust-lang/crates.io-index\"\n\n[[package]]\nname = \"my-tool\"\nversion = \"{}\"\ndependencies = [\n \"clap\",\n]\n";
const README: &str = "# my-tool\n\n    cargo binstall my-tool@{}\n\nAnswers in under a second.\n";

fn tool(name: &str, version: &str, pin: &str) -> PathBuf {
    let root = Path::new(env!("CARGO_TARGET_TMPDIR")).join(name);
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(root.join("src")).expect("mkdir");
    git(&root, &["init", "-q"]);
    for (path, text) in [
        ("Cargo.toml", MANIFEST.replace("{}", version)),
        ("Cargo.lock", LOCK.replace("{}", version)),
        ("README.md", README.replace("{}", pin)),
    ] {
        std::fs::write(root.join(path), text).expect("write");
    }
    std::fs::write(root.join("src/main.rs"), "fn main() {}\n").expect("write");
    git(&root, &["add", "-A"]);
    git(&root, &["commit", "-qm", "base"]);
    root
}

#[test]
fn bump_writes_the_next_version_and_scope_passes_it() {
    let root = tool("bump", "0.4.0", "0.3.0");
    assert_eq!(
        release_plan(&root, &["bump", "--released", "0.4.0"]),
        (Some(0), "version=0.4.1\nchanged=Cargo.toml Cargo.lock README.md\n".into())
    );
    let read = |path: &str| std::fs::read_to_string(root.join(path)).expect("read");
    assert_eq!(read("Cargo.toml"), MANIFEST.replace("{}", "0.4.1"));
    assert_eq!(read("Cargo.lock"), LOCK.replace("{}", "0.4.1"));
    assert_eq!(read("README.md"), README.replace("{}", "0.4.0"));
    // Again: nothing more to do.
    assert_eq!(release_plan(&root, &["bump", "--released", "0.4.0"]), (Some(0), "version=0.4.1\nchanged=\n".into()));
    git(&root, &["commit", "-qam", "bump"]);
    assert_eq!(
        release_plan(&root, &["scope", "--base", "HEAD^", "--head", "HEAD"]),
        (Some(0), "only=true\nwhy=only versions move\n".into())
    );
    std::fs::write(root.join("src/main.rs"), "fn main() { evil() }\n").expect("write");
    git(&root, &["commit", "-qam", "more"]);
    let want = "only=false\nwhy=src/main.rs: a change that isn't a version\n";
    assert_eq!(release_plan(&root, &["scope", "--base", "HEAD~2", "--head", "HEAD"]), (Some(0), want.into()));
    assert_eq!(
        release_plan(&root, &["scope", "--base", "HEAD", "--head", "HEAD"]),
        (Some(0), "only=false\nwhy=it changes nothing\n".into())
    );
    assert_eq!(release_plan(&root, &["scope", "--base", "no-such-commit", "--head", "HEAD"]), (Some(2), String::new()));
}

#[test]
fn bump_keeps_a_version_main_raised_and_refuses_what_it_cant_write() {
    let root = tool("bump-raised", "0.5.0", "0.3.0");
    assert_eq!(release_plan(&root, &["bump", "--released", "0.4.0"]), (Some(0), "version=0.5.0\nchanged=README.md\n".into()));
    assert_eq!(release_plan(&root, &["bump", "--released", "0.4.0-rc.1"]), (Some(2), String::new()));
    // A version that isn't on a line of its own is left as it is, and nothing is written.
    std::fs::write(root.join("Cargo.toml"), "package = { name = \"my-tool\", version = \"0.5.0\" }\n").expect("write");
    let readme = std::fs::read_to_string(root.join("README.md")).expect("read");
    assert_eq!(release_plan(&root, &["bump", "--released", "0.5.0"]), (Some(2), String::new()));
    assert_eq!(std::fs::read_to_string(root.join("README.md")).expect("read"), readme);
}

/// An older release's bump, written after a newer one's merged: tinkworks/release-plan#48.
#[test]
fn bump_never_lowers_a_readme_pin() {
    let root = tool("bump-pins", "0.5.1", "0.5.0");
    assert_eq!(release_plan(&root, &["bump", "--released", "0.4.0"]), (Some(0), "version=0.5.1\nchanged=\n".into()));
    assert_eq!(std::fs::read_to_string(root.join("README.md")).expect("read"), README.replace("{}", "0.5.0"));
}

/// ci-setup's `index.js` reads binary.json to choose which binary to download: tinkworks/release-plan#48.
#[test]
fn scope_takes_binary_json_only_as_the_copy_given() {
    let root = tool("scope-binary", "0.4.0", "0.3.0");
    let write = |text: &str, message: &str| {
        std::fs::write(root.join("binary.json"), text).expect("write");
        git(&root, &["add", "-A"]);
        git(&root, &["commit", "-qm", message]);
    };
    let scope = |extra: &[&str]| release_plan(&root, &[&["scope", "--base", "HEAD^", "--head", "HEAD"], extra].concat());
    write("{\"version\": \"0.4.0\"}\n", "the release's binary.json");
    git(&root, &["tag", "v0.4.0"]);
    assert_eq!(scope(&["--binary-json", "v0.4.0:binary.json"]), (Some(0), "only=true\nwhy=only versions move\n".into()));
    let unchecked = "only=false\nwhy=binary.json: changed, and no copy was given that it must equal\n";
    assert_eq!(scope(&[]), (Some(0), unchecked.into()));
    write("{\"version\": \"0.4.0\", \"url\": \"https://example.invalid\"}\n", "another binary");
    assert_eq!(
        scope(&["--binary-json", "v0.4.0:binary.json"]),
        (Some(0), "only=false\nwhy=binary.json: not the copy it must equal\n".into())
    );
    // A copy that can't be read is an error, even when the diff doesn't need it.
    for bad in ["v0.4.0", "v0.4.0:missing.json", "no-such-tag:binary.json"] {
        assert_eq!(scope(&["--binary-json", bad]), (Some(2), String::new()), "{bad}");
    }
    assert_eq!(scope(&["--binary-json=-p:binary.json"]), (Some(2), String::new()), "never an option for git");
}

/// Compared byte for byte: read lossily, a byte that isn't UTF-8 would equal the copy's U+FFFD (tinkworks/release-plan#49).
#[test]
fn scope_compares_binary_json_and_versions_exactly() {
    let root = tool("scope-bytes", "0.4.0", "0.3.0");
    let write = |path: &str, bytes: &[u8], message: &str| {
        std::fs::write(root.join(path), bytes).expect("write");
        git(&root, &["add", "-A"]);
        git(&root, &["commit", "-qm", message]);
    };
    let scope = |extra: &[&str]| release_plan(&root, &[&["scope", "--base", "HEAD^", "--head", "HEAD"], extra].concat());
    write("binary.json", "{\"url\": \"\u{FFFD}\"}\n".as_bytes(), "the release's binary.json");
    git(&root, &["tag", "v0.4.0"]);
    assert_eq!(scope(&["--binary-json", "v0.4.0:binary.json"]).1.lines().next(), Some("only=true"));
    write("binary.json", b"{\"url\": \"\xff\"}\n", "a byte that isn't UTF-8");
    assert_eq!(scope(&["--binary-json", "v0.4.0:binary.json"]), (Some(0), "only=false\nwhy=binary.json: not UTF-8\n".into()));
    git(&root, &["tag", "bad"]);
    assert_eq!(scope(&["--binary-json", "bad:binary.json"]), (Some(2), String::new()), "a copy that isn't UTF-8");
    write("README.md", b"# my-tool \xfe\n", "base");
    write("README.md", b"# my-tool \xff\n", "another byte");
    assert_eq!(scope(&[]), (Some(0), "only=false\nwhy=README.md: not UTF-8\n".into()));
}

#[cfg(unix)]
#[test]
fn scope_refuses_a_symlink_and_a_mode_change() {
    let root = tool("scope-modes", "0.4.0", "0.3.0");
    std::os::unix::fs::symlink("src/main.rs", root.join("CHANGELOG.md")).expect("symlink");
    git(&root, &["add", "-A"]);
    git(&root, &["commit", "-qm", "link"]);
    let (code, out) = release_plan(&root, &["scope", "--base", "HEAD^", "--head", "HEAD"]);
    assert_eq!((code, out.as_str()), (Some(0), "only=false\nwhy=CHANGELOG.md: a symbolic link\n"));
    git(&root, &["update-index", "--chmod=+x", "README.md"]);
    git(&root, &["commit", "-qm", "mode"]);
    let (code, out) = release_plan(&root, &["scope", "--base", "HEAD^", "--head", "HEAD"]);
    assert_eq!((code, out.as_str()), (Some(0), "only=false\nwhy=README.md: its mode changes, 100644 to 100755\n"));
}

/// Runs the binary in `root`; returns its exit code, stdout and stderr.
fn release_plan_err(root: &Path, args: &[&str]) -> (Option<i32>, String, String) {
    let out = Command::new(env!("CARGO_BIN_EXE_release-plan")).arg("-C").arg(root).args(args).output().expect("run release-plan");
    (out.status.code(), String::from_utf8_lossy(&out.stdout).into_owned(), String::from_utf8_lossy(&out.stderr).into_owned())
}

/// changelog.sh's own end-to-end test (rust-build `apps/rb/tests/e2e.rs`), on the binary.
#[test]
fn changelog_cut_folds_fragments_in_by_kind_and_deletes_them() {
    let root = Path::new(env!("CARGO_TARGET_TMPDIR")).join("changelog-fragments");
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(root.join("changelog.d")).expect("mkdir");
    let write = |path: &str, text: &str| std::fs::write(root.join(path), text).expect("write");
    let run = |args: &[&str]| release_plan_err(&root, args);
    assert_eq!(run(&["changelog", "check"]).0, Some(0), "an empty changelog.d is fine");
    assert_eq!(run(&["changelog", "section", "0.1.0"]).0, Some(2), "no CHANGELOG.md");
    write("CHANGELOG.md", "# Changelog\n\n## [Unreleased]\n\n### Fixed\n\n- the thing\n\n## [0.1.0] - 2026-01-01\n\n- first\n");
    write("changelog.d/README.md", "not a fragment\n");
    write("changelog.d/b-retry.fixed.md", "- retry \\[no longer\\] panics\n");
    write("changelog.d/a-cache.fixed.md", "- cache\n  keeps its entries\n");
    write("changelog.d/zz-api.added.md", "- a new API\n");
    assert_eq!(run(&["changelog", "check"]), (Some(0), String::new(), String::new()));
    assert_eq!(run(&["changelog", "cut", "0.2.0", "2026-12-12"]), (Some(0), String::new(), String::new()));
    let section = "### Added\n\n- a new API\n\n### Fixed\n\n- the thing\n- cache\n  keeps its entries\n- retry \\[no longer\\] panics\n";
    assert_eq!(run(&["changelog", "section", "0.2.0"]), (Some(0), section.into(), String::new()));
    assert_eq!(run(&["changelog", "section", "0.1.0"]).1, "- first\n");
    assert_eq!(run(&["changelog", "section", "9.9.9"]), (Some(0), String::new(), String::new()), "no such version");
    let left: Vec<_> = std::fs::read_dir(root.join("changelog.d")).expect("read").map(|e| e.expect("entry").file_name()).collect();
    assert_eq!(left, ["README.md"], "the fragments are folded in and deleted");

    // Nothing left to cut, and 0.2.0 is out.
    let (code, _, err) = run(&["changelog", "cut", "0.3.0", "2026-12-13"]);
    assert!(code == Some(1) && err.contains("nothing under '## [Unreleased]'"), "{err}");
    let (code, _, err) = run(&["changelog", "cut", "0.2.0", "2026-12-13"]);
    assert!(code == Some(1) && err.contains("already has a [0.2.0] section"), "{err}");

    // A bad fragment, or anything else in the directory, fails the check and stops the cut, which then changes nothing.
    let before = std::fs::read_to_string(root.join("CHANGELOG.md")).expect("read");
    write("changelog.d/x.misc.md", "- x\n");
    write("changelog.d/y.fixed.md", "prose\n");
    std::fs::create_dir(root.join("changelog.d/sub")).expect("mkdir");
    let (code, _, err) = run(&["changelog", "check"]);
    let want = "release-plan: changelog.d/x.misc.md: name it <slug>.<kind>.md, kind one of: added changed deprecated removed fixed security\n\
                release-plan: changelog.d/y.fixed.md: write '- ' bullets (continuation lines indented), nothing else\n\
                release-plan: changelog.d/sub: only changelog.d/<slug>.<kind>.md files belong here\n";
    assert_eq!((code, err.as_str()), (Some(1), want));
    let (code, _, err) = run(&["changelog", "cut", "0.3.0", "2026-12-14"]);
    assert_eq!((code, err.as_str()), (Some(1), want));
    assert_eq!(std::fs::read_to_string(root.join("CHANGELOG.md")).expect("read"), before);
    assert!(root.join("changelog.d/x.misc.md").exists());
    std::fs::remove_dir_all(root.join("changelog.d")).expect("rm");
    assert_eq!(run(&["changelog", "check"]).0, Some(2), "no changelog.d");
}

/// The commands there were before `changelog`, unchanged, and `changelog`'s own.
#[test]
fn the_commands_are_listed() {
    let root = Path::new(env!("CARGO_TARGET_TMPDIR"));
    let commands = |args: &[&str]| -> Vec<String> {
        let help = release_plan(root, args).1;
        let list = help.split("Commands:\n").nth(1).expect("a command list").to_owned();
        list.lines().take_while(|l| l.starts_with("  ")).filter_map(|l| l.split_whitespace().next()).map(str::to_owned).collect()
    };
    let top = ["tag", "push", "pr", "manual", "check", "pick", "lock", "bump", "scope", "changelog", "help"];
    assert_eq!(commands(&["--help"]), top);
    assert_eq!(commands(&["changelog", "--help"]), ["check", "cut", "section", "help"]);
}
