//! The decision itself: no git, no files, no clock.

use std::fmt;

use anyhow::{Context, ensure};
use semver::Version;

#[derive(Debug)]
pub(crate) enum Event {
    Tag {
        name: String,
    },
    Push {
        /// The version before the push, if there was one.
        before: Option<Version>,
        /// Whether the current version already has its tag.
        tagged: bool,
    },
    PullRequest {
        /// Its branch is a release branch.
        release: bool,
        /// A changed file that decides how releases are built.
        build_change: Option<String>,
    },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Mode {
    /// Build and publish.
    Release,
    /// Build, publish nothing.
    DryRun,
    /// Do nothing.
    Skip,
}

#[derive(Debug)]
pub(crate) struct Decision {
    mode: Mode,
    why: String,
    version: Version,
}

pub(crate) fn decide(version: &Version, event: &Event) -> anyhow::Result<Decision> {
    let (mode, why) = match event {
        Event::Tag { name } => {
            let tag = name.strip_prefix('v').and_then(|v| Version::parse(v).ok()).with_context(|| format!("tag `{name}` isn't vX.Y.Z"))?;
            ensure!(tag == *version, "tag {name} doesn't match the version, {version}");
            (Mode::Release, format!("tag {name} was pushed"))
        }
        Event::Push { before: Some(before), .. } if before == version => (Mode::Skip, format!("the version is still {version}")),
        Event::Push { tagged: true, .. } => (Mode::Skip, format!("v{version} already exists")),
        Event::Push { before: Some(before), .. } => {
            ensure!(before < version, "the version went down, {before} to {version}");
            (Mode::Release, format!("the version went from {before} to {version}"))
        }
        Event::Push { before: None, .. } => (Mode::Release, format!("{version} is the first version")),
        Event::PullRequest { release: true, .. } => (Mode::DryRun, "a release pull request".into()),
        Event::PullRequest { build_change: Some(path), .. } => (Mode::DryRun, format!("{path} changes how releases are built")),
        Event::PullRequest { .. } => (Mode::Skip, "the pull request doesn't touch the release build".into()),
    };
    Ok(Decision { mode, why, version: version.clone() })
}

/// `key=value` lines, ready for `$GITHUB_OUTPUT`.
impl fmt::Display for Decision {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let mode = match self.mode {
            Mode::Release => "release",
            Mode::DryRun => "dry-run",
            Mode::Skip => "skip",
        };
        writeln!(f, "mode={mode}")?;
        writeln!(f, "why={}", self.why.replace(['\r', '\n'], " "))?;
        writeln!(f, "version={}", self.version)?;
        writeln!(f, "tag=v{}", self.version)?;
        writeln!(f, "prerelease={}", !self.version.pre.is_empty())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn v(s: &str) -> Version {
        Version::parse(s).unwrap()
    }

    fn mode(version: &str, event: Event) -> Option<Mode> {
        decide(&v(version), &event).ok().map(|d| d.mode)
    }

    #[test]
    fn a_tag_releases_only_its_own_version() {
        let tag = |name: &str| Event::Tag { name: name.into() };
        assert_eq!(mode("1.2.3", tag("v1.2.3")), Some(Mode::Release));
        assert_eq!(mode("1.2.3-rc.1", tag("v1.2.3-rc.1")), Some(Mode::Release));
        for wrong in ["v1.2.4", "1.2.3", "v1.2", "v1.2.3-rc.1", "latest", "v01.2.3"] {
            assert_eq!(mode("1.2.3", tag(wrong)), None, "{wrong}");
        }
    }

    #[test]
    fn a_push_releases_a_higher_version_once() {
        let push = |before: Option<&str>, tagged| Event::Push { before: before.map(v), tagged };
        assert_eq!(mode("1.1.0", push(Some("1.0.0"), false)), Some(Mode::Release));
        assert_eq!(mode("0.1.0", push(None, false)), Some(Mode::Release));
        assert_eq!(mode("1.0.0", push(Some("1.0.0"), false)), Some(Mode::Skip));
        assert_eq!(mode("1.1.0", push(Some("1.0.0"), true)), Some(Mode::Skip));
        assert_eq!(mode("1.0.0", push(None, true)), Some(Mode::Skip));
        assert_eq!(mode("1.0.0", push(Some("1.1.0"), false)), None, "going down is a mistake");
        assert_eq!(mode("1.0.0", push(Some("1.1.0"), true)), Some(Mode::Skip), "a revert to a released version");
    }

    #[test]
    fn a_pull_request_never_releases() {
        let pr = |release, path: Option<&str>| Event::PullRequest { release, build_change: path.map(Into::into) };
        assert_eq!(mode("1.0.0", pr(true, None)), Some(Mode::DryRun));
        assert_eq!(mode("1.0.0", pr(false, Some("Dockerfile"))), Some(Mode::DryRun));
        assert_eq!(mode("1.0.0", pr(false, None)), Some(Mode::Skip));
    }

    #[test]
    fn a_file_name_cannot_add_an_output_line() {
        let event = Event::PullRequest { release: false, build_change: Some("ci/a\nmode=release".into()) };
        let text = decide(&v("1.0.0"), &event).unwrap().to_string();
        assert_eq!(text.lines().filter(|l| l.starts_with("mode=")).collect::<Vec<_>>(), ["mode=dry-run"]);
    }
}
