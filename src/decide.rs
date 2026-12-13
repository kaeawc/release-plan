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

/// What was found in the changelog the caller named.
#[derive(Debug)]
pub(crate) struct Changelog {
    pub(crate) name: String,
    pub(crate) has_entry: bool,
}

#[derive(Debug)]
pub(crate) struct Decision {
    mode: Mode,
    why: String,
    version: Version,
}

pub(crate) fn decide(version: &Version, event: &Event, changelog: Option<&Changelog>) -> anyhow::Result<Decision> {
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
    // A release can't be fixed forward, and a release pull request is the last place to say so before main.
    if let Some(c) = changelog
        && (mode == Mode::Release || matches!(event, Event::PullRequest { release: true, .. }))
    {
        ensure!(c.has_entry, "{} has no entry for {version}", c.name);
    }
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
        decide(&v(version), &event, None).ok().map(|d| d.mode)
    }

    /// The mode when the changelog does or doesn't have an entry for the version.
    fn with_changelog(version: &str, event: &Event, has_entry: bool) -> Option<Mode> {
        let changelog = Changelog { name: "CHANGELOG.md".into(), has_entry };
        decide(&v(version), event, Some(&changelog)).ok().map(|d| d.mode)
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
        let text = decide(&v("1.0.0"), &event, None).unwrap().to_string();
        assert_eq!(text.lines().filter(|l| l.starts_with("mode=")).collect::<Vec<_>>(), ["mode=dry-run"]);
    }

    #[test]
    fn a_release_needs_a_changelog_entry() {
        let tag = Event::Tag { name: "v1.1.0".into() };
        let push = |before: Option<&str>, tagged| Event::Push { before: before.map(v), tagged };
        assert_eq!(with_changelog("1.1.0", &tag, true), Some(Mode::Release));
        assert_eq!(with_changelog("1.1.0", &tag, false), None);
        assert_eq!(with_changelog("1.1.0", &push(Some("1.0.0"), false), true), Some(Mode::Release));
        assert_eq!(with_changelog("1.1.0", &push(Some("1.0.0"), false), false), None);
        assert_eq!(with_changelog("0.1.0", &push(None, false), true), Some(Mode::Release));
        assert_eq!(with_changelog("0.1.0", &push(None, false), false), None, "the first version too");
    }

    #[test]
    fn a_release_pull_request_needs_a_changelog_entry() {
        let pr = |release, path: Option<&str>| Event::PullRequest { release, build_change: path.map(Into::into) };
        assert_eq!(with_changelog("1.1.0", &pr(true, None), true), Some(Mode::DryRun));
        assert_eq!(with_changelog("1.1.0", &pr(true, None), false), None);
        assert_eq!(with_changelog("1.1.0", &pr(true, Some("ci/")), false), None, "on a release branch whatever it changes");
    }

    #[test]
    fn what_decides_skip_or_only_rehearses_a_build_needs_no_entry() {
        let push = |before: Option<&str>, tagged| Event::Push { before: before.map(v), tagged };
        let pr = |release, path: Option<&str>| Event::PullRequest { release, build_change: path.map(Into::into) };
        assert_eq!(with_changelog("1.0.0", &push(Some("1.0.0"), false), false), Some(Mode::Skip), "unchanged");
        assert_eq!(with_changelog("1.1.0", &push(Some("1.0.0"), true), false), Some(Mode::Skip), "already tagged");
        assert_eq!(with_changelog("1.0.0", &push(None, true), false), Some(Mode::Skip));
        assert_eq!(with_changelog("1.0.0", &pr(false, None), false), Some(Mode::Skip));
        assert_eq!(with_changelog("1.0.0", &pr(false, Some("Dockerfile")), false), Some(Mode::DryRun), "only a --build-path");
    }

    #[test]
    fn the_changelog_error_names_the_file_and_the_version_and_comes_last() {
        let changelog = Changelog { name: "docs/CHANGELOG.md".into(), has_entry: false };
        let tag = |name: &str| Event::Tag { name: name.into() };
        let err = decide(&v("1.1.0"), &tag("v1.1.0"), Some(&changelog)).unwrap_err();
        assert_eq!(err.to_string(), "docs/CHANGELOG.md has no entry for 1.1.0");
        let err = decide(&v("1.1.0"), &tag("v1.2.0"), Some(&changelog)).unwrap_err();
        assert!(err.to_string().contains("doesn't match the version"), "{err}");
        let down = Event::Push { before: Some(v("1.2.0")), tagged: false };
        let err = decide(&v("1.1.0"), &down, Some(&changelog)).unwrap_err();
        assert!(err.to_string().contains("went down"), "{err}");
    }
}
