//! Decides what a push, tag or pull request would release, before anything builds.

use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode};

use anyhow::{Context, bail, ensure};
use clap::{Parser, Subcommand};
use semver::Version;

use release_plan::{Changelog, Event, Policy, decide, manifest};

#[derive(Parser)]
#[command(
    name = "release-plan",
    version,
    about,
    after_help = "Exit codes: 0 decided or in agreement, 1 the versions disagree, 2 can't decide."
)]
struct Cli {
    /// The repository, whose root Cargo.toml holds the version.
    #[arg(long, short = 'C', default_value = ".")]
    root: PathBuf,
    #[command(subcommand)]
    command: Cmd,
}

#[derive(Subcommand)]
enum Cmd {
    /// A tag was pushed: release it if it matches the version.
    Tag {
        name: String,
        #[command(flatten)]
        changelog: ChangelogArg,
    },
    /// Commits were pushed to the main branch: release if they raised the version, or with `--untagged` if it has no tag.
    Push {
        /// The commit the branch was at before.
        #[arg(long)]
        before: String,
        #[command(flatten)]
        untagged: UntaggedArg,
        #[command(flatten)]
        changelog: ChangelogArg,
    },
    /// A pull request: rehearse the release if it is one, if merging it would release, or if it changes how releases are built.
    Pr {
        /// The pull request's branch.
        #[arg(long)]
        branch: String,
        /// The commit it would be merged into, compared at their merge base. On GitHub's merge commit
        /// that is `HEAD^1`; the event's `base.sha` can be older.
        #[arg(long)]
        base: String,
        /// A path that decides how releases are built, from the top of the repository even when `--root` is
        /// below it; a directory ends in `/` (repeatable). One that matches nothing is an error.
        #[arg(long = "build-path", value_name = "PATH")]
        build_paths: Vec<String>,
        #[arg(long, default_value = "release/")]
        release_prefix: String,
        #[command(flatten)]
        untagged: UntaggedArg,
        #[command(flatten)]
        changelog: ChangelogArg,
    },
    /// The workflow was started by hand: rehearse, whatever the version and the tags are.
    Manual,
    /// Check that the versions the workspace pins its own crates to, and those of these other manifests, are its own.
    Check { manifests: Vec<PathBuf> },
}

#[derive(clap::Args)]
struct UntaggedArg {
    /// A push releases any version without a tag, not only one that it raised. Needs every tag.
    #[arg(long = "untagged")]
    on: bool,
}

#[derive(clap::Args)]
struct ChangelogArg {
    /// Refuse a release, or a pull request that would release, whose changelog has no entry for the version.
    #[arg(long = "changelog", value_name = "PATH")]
    path: Option<PathBuf>,
}

fn main() -> ExitCode {
    match run(Cli::parse()) {
        Ok(code) => code,
        Err(e) => {
            eprintln!("release-plan: {e:#}");
            ExitCode::from(2)
        }
    }
}

fn run(cli: Cli) -> anyhow::Result<ExitCode> {
    let root = cli.root.as_path();
    let text = read(&root.join("Cargo.toml"))?;
    let version = manifest::version(&text).context("Cargo.toml")?;
    let (event, changelog) = match cli.command {
        Cmd::Check { manifests } => return check(root, &version, &text, &manifests),
        Cmd::Manual => (Event::Manual, ChangelogArg { path: None }),
        Cmd::Tag { name, changelog } => (Event::Tag { name }, changelog),
        Cmd::Push { before, untagged, changelog } => {
            ensure_all_tags(root)?;
            let policy = policy(root, &untagged)?;
            let (before, tagged) = compare_with(root, &before, &version)?;
            (Event::Push { before, tagged, policy }, changelog)
        }
        Cmd::Pr { branch, base, build_paths, release_prefix, untagged, changelog } => {
            let policy = policy(root, &untagged)?;
            // Not the base's tip: a branch that fell behind would look as if it undid what the base gained.
            let fork = git(root, &["merge-base", "--end-of-options", &base, "HEAD"])
                .with_context(|| format!("can't find the merge base of `{base}` and HEAD"))?;
            let fork = fork.trim();
            let (before, tagged) = compare_with(root, fork, &version)?;
            let changed = git(root, &["diff", "--name-only", "--no-renames", "-z", "--end-of-options", fork, "HEAD", "--"])?;
            let changed: Vec<&str> = changed.split_terminator('\0').collect();
            let build_change = changed.iter().find(|p| build_paths.iter().any(|b| covers(b, p))).map(|p| (*p).to_owned());
            // A typo would never match, and what it should rehearse would be skipped. One that changed is there.
            let mut unknown: Vec<&str> = build_paths.iter().map(String::as_str).collect();
            unknown.retain(|b| !changed.iter().any(|p| covers(b, p)));
            for rev in ["HEAD", &base] {
                drop_existing(root, rev, &mut unknown)?;
            }
            ensure!(
                unknown.is_empty(),
                "--build-path matches nothing in HEAD or `{base}`: {} (a directory ends in `/`)",
                unknown.join(", ")
            );
            (Event::PullRequest { release: branch.starts_with(&release_prefix), build_change, before, tagged, policy }, changelog)
        }
    };
    // Read whatever the event decides, so a file that can't be read is never hidden by a skip.
    let decision = match changelog.path {
        Some(path) => {
            let package = manifest::name(&text).context("Cargo.toml")?;
            let (name, text) = (path.display().to_string(), read(&root.join(&path))?);
            decide(&version, &event, Some(&Changelog { name: &name, text: &text, package: package.as_deref() }))?
        }
        None => decide(&version, &event, None)?,
    };
    print!("{decision}");
    Ok(ExitCode::SUCCESS)
}

/// Whether a `--build-path` covers this file: a whole path, or a directory ending in `/`.
fn covers(build_path: &str, file: &str) -> bool {
    if build_path.ends_with('/') { file.starts_with(build_path) } else { file == build_path }
}

/// Drops the build paths that cover something at `rev`.
fn drop_existing(root: &Path, rev: &str, build_paths: &mut Vec<&str>) -> anyhow::Result<()> {
    if build_paths.is_empty() {
        return Ok(());
    }
    let args = [&["ls-tree", "-z", "--full-tree", "--end-of-options", rev, "--"], build_paths.as_slice()].concat();
    let listed = git(root, &args)?;
    // `<mode> <type> <object>\t<path>`. A directory named without its `/` is listed, and never matches a change.
    let there: Vec<(&str, &str)> = listed.split_terminator('\0').filter_map(|l| l.split_once('\t')).collect();
    build_paths.retain(|b| !there.iter().any(|(kind, path)| covers(b, path) && (b.ends_with('/') || !kind.contains(" tree "))));
    Ok(())
}

fn check(root: &Path, version: &Version, text: &str, manifests: &[PathBuf]) -> anyhow::Result<ExitCode> {
    let pins = manifest::pins(text)?;
    ensure!(
        !pins.is_empty() || !manifests.is_empty(),
        "nothing to check: the workspace pins none of its own crates, and no manifest was named"
    );
    let want = [version.to_string(), format!("={version}")];
    let stale = pins.iter().filter(|(_, pin)| !want.contains(pin));
    let mut problems: Vec<String> = stale.map(|(name, pin)| format!("Cargo.toml pins {name} to {pin}, not {version}")).collect();
    for path in manifests {
        let other = manifest::version(&read(&root.join(path))?).with_context(|| format!("{}", path.display()))?;
        if other != *version {
            problems.push(format!("{} has version {other}, not {version}", path.display()));
        }
    }
    for p in &problems {
        println!("{p}");
    }
    Ok(if problems.is_empty() { ExitCode::SUCCESS } else { ExitCode::from(1) })
}

fn policy(root: &Path, untagged: &UntaggedArg) -> anyhow::Result<Policy> {
    if !untagged.on {
        return Ok(Policy::Raised);
    }
    // Here the tag decides even while the version stays the same.
    ensure_all_tags(root)?;
    let tags = git(root, &["tag", "--no-column", "--list", "v*"])?;
    Ok(Policy::Untagged { newest: tags.lines().filter_map(|t| Version::parse(t.strip_prefix('v')?).ok()).max() })
}

/// The version at `before`, and whether the current one has its tag. Without `--untagged`, which makes sure of the tags
/// itself, they matter only to a version that changed, so one that didn't may have them unknown.
fn compare_with(root: &Path, before: &str, version: &Version) -> anyhow::Result<(Option<Version>, Option<bool>)> {
    let found = version_at(root, before)?;
    if let Ok(Some(same)) = &found
        && same == version
    {
        // Without `--untagged`, only the reason mentions the tag here. A shallow clone may lack it, so don't call it missing there.
        let tagged = if ensure_all_tags(root).is_ok() { Some(tag_exists(root, version)?) } else { None };
        return Ok((found?, tagged));
    }
    ensure_all_tags(root)?;
    let tagged = tag_exists(root, version)?;
    // A version that is out is never released again, so what came before it doesn't matter.
    Ok((if tagged { found.unwrap_or(None) } else { found? }, Some(tagged)))
}

/// The version at `before`; `None` when there is nothing to compare with: the branch's first push
/// (GitHub sends zeros), or a commit from before the manifest had a version. The outer error is a
/// commit that isn't here, the inner one a manifest that is there but can't be read.
fn version_at(root: &Path, before: &str) -> anyhow::Result<anyhow::Result<Option<Version>>> {
    if !before.is_empty() && before.bytes().all(|b| b == b'0') {
        return Ok(Ok(None));
    }
    // Git says nothing more with --quiet, so neither does the error.
    git(root, &["rev-parse", "--verify", "--quiet", "--end-of-options", &format!("{before}^{{commit}}")])
        .ok()
        .with_context(|| format!("no commit `{before}` here"))?;
    if git(root, &["ls-tree", "--name-only", "--end-of-options", before, "./Cargo.toml"])?.is_empty() {
        return Ok(Ok(None));
    }
    let path = format!("{before}:./Cargo.toml");
    Ok(git(root, &["show", "--end-of-options", &path]).and_then(|text| Ok(manifest::find_version(&text)?)).context(path))
}

/// Without every tag, a version that is already out would look new and be released twice.
fn ensure_all_tags(root: &Path) -> anyhow::Result<()> {
    ensure!(
        git(root, &["rev-parse", "--is-shallow-repository"])?.trim() == "false",
        "a shallow clone may lack tags: fetch everything first"
    );
    Ok(())
}

fn tag_exists(root: &Path, version: &Version) -> anyhow::Result<bool> {
    let tag = format!("v{version}");
    Ok(git(root, &["tag", "--no-column", "--list", &tag])?.lines().any(|l| l == tag))
}

fn read(path: &Path) -> anyhow::Result<String> {
    std::fs::read_to_string(path).with_context(|| format!("read {}", path.display()))
}

fn git(root: &Path, args: &[&str]) -> anyhow::Result<String> {
    let out = Command::new("git").arg("-C").arg(root).args(args).output().context("start git")?;
    if !out.status.success() {
        bail!("git {}: {}", args[0], String::from_utf8_lossy(&out.stderr).trim());
    }
    Ok(String::from_utf8_lossy(&out.stdout).into_owned())
}
