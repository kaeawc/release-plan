//! The decision itself: no git, no files, no clock.

use std::fmt;

use anyhow::{Context, ensure};
use semver::Version;

/// Which versions a push to the main branch releases.
#[derive(Debug)]
pub(crate) enum Policy {
    /// One that the push raised.
    Raised,
    /// Any without a tag.
    Untagged {
        /// The highest version with a tag, if there is one.
        newest: Option<Version>,
    },
}

#[derive(Debug)]
pub(crate) enum Event {
    /// Somebody started the workflow by hand.
    Manual,
    Tag {
        name: String,
    },
    Push {
        /// The version before the push, if there was one.
        before: Option<Version>,
        /// Whether the current version already has its tag.
        tagged: bool,
        policy: Policy,
    },
    PullRequest {
        /// Its branch is a release branch.
        release: bool,
        /// A changed file that decides how releases are built.
        build_change: Option<String>,
        /// The version where it branched from the base, if there was one.
        before: Option<Version>,
        /// Whether the current version already has its tag. Also true when the version stays the same in
        /// a shallow clone, which may lack the tag: there it only adds to the reason.
        tagged: bool,
        policy: Policy,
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

/// Said of a version that stays the same.
fn unreleased(version: &Version, tagged: bool) -> String {
    if tagged { String::new() } else { format!(", and there is no v{version} tag here") }
}

/// What a push to the main branch decides; a pull request asks what its merge would.
fn push(version: &Version, before: Option<&Version>, tagged: bool, policy: &Policy) -> anyhow::Result<(Mode, String)> {
    let same = before == Some(version);
    if same && (tagged || matches!(policy, Policy::Raised)) {
        // A release that failed partway is finished by its own run, not by the next push.
        return Ok((Mode::Skip, format!("the version is still {version}{}", unreleased(version, tagged))));
    }
    if tagged {
        return Ok((Mode::Skip, format!("v{version} already exists")));
    }
    if let Some(before) = before {
        ensure!(before <= version, "the version went down, {before} to {version}");
    }
    // The push that lowered the version failed. The ones after it see no change, or a raise from there.
    if let Policy::Untagged { newest: Some(newest) } = policy {
        ensure!(newest < version, "{version} has no tag, but v{newest} is already out");
    }
    let why = match before {
        _ if same => format!("{version} has no tag yet"),
        Some(before) => format!("the version went from {before} to {version}"),
        None => format!("{version} is the first version"),
    };
    Ok((Mode::Release, why))
}

pub(crate) fn decide(version: &Version, event: &Event, changelog: Option<&Changelog>) -> anyhow::Result<Decision> {
    // Whether a release, now or once merged, needs its changelog entry.
    let mut releases = false;
    let (mode, why) = match event {
        // Publishing takes a tag or a push to main, never a button.
        Event::Manual => (Mode::DryRun, "started by hand".into()),
        Event::Tag { name } => {
            let tag = name.strip_prefix('v').and_then(|v| Version::parse(v).ok()).with_context(|| format!("tag `{name}` isn't vX.Y.Z"))?;
            ensure!(tag == *version, "tag {name} doesn't match the version, {version}");
            releases = true;
            (Mode::Release, format!("tag {name} was pushed"))
        }
        Event::Push { before, tagged, policy } => {
            let decided = push(version, before.as_ref(), *tagged, policy)?;
            releases = decided.0 == Mode::Release;
            decided
        }
        Event::PullRequest { release, build_change, before, tagged, policy } => {
            let (merged, why) = push(version, before.as_ref(), *tagged, policy)?;
            releases = merged == Mode::Release || *release;
            // Past the first arm, a version without a tag is the same as before. A workflow that
            // releases any version without one would release it on the merge.
            let unreleased = unreleased(version, *tagged);
            match build_change {
                _ if merged == Mode::Release => (Mode::DryRun, format!("merging this releases: {why}")),
                _ if *release => (Mode::DryRun, format!("a release pull request{unreleased}")),
                Some(path) => (Mode::DryRun, format!("{path} changes how releases are built{unreleased}")),
                None => (Mode::Skip, format!("the pull request doesn't touch the release build{unreleased}")),
            }
        }
    };
    // A release can't be fixed forward, and a pull request that releases is the last place to say so before main.
    if let Some(c) = changelog
        && releases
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

    fn push(before: Option<&str>, tagged: bool) -> Event {
        Event::Push { before: before.map(v), tagged, policy: Policy::Raised }
    }

    /// The same event where any version without a tag is released, and `newest` is the highest with one.
    fn untagged(event: Event, newest: Option<&str>) -> Event {
        let policy = Policy::Untagged { newest: newest.map(v) };
        match event {
            Event::Push { before, tagged, .. } => Event::Push { before, tagged, policy },
            Event::PullRequest { release, build_change, before, tagged, .. } => {
                Event::PullRequest { release, build_change, before, tagged, policy }
            }
            other => other,
        }
    }

    /// A pull request whose base had version `before`.
    fn pr(release: bool, path: Option<&str>, before: Option<&str>, tagged: bool) -> Event {
        Event::PullRequest { release, build_change: path.map(Into::into), before: before.map(v), tagged, policy: Policy::Raised }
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
    fn a_manual_run_only_rehearses() {
        assert_eq!(mode("1.0.0", Event::Manual), Some(Mode::DryRun));
        assert_eq!(mode("1.0.0-rc.1", Event::Manual), Some(Mode::DryRun));
    }

    #[test]
    fn only_a_prerelease_says_so() {
        for (version, want) in [("1.0.0", "false"), ("1.0.0-rc.1", "true"), ("1.0.0+build.1", "false")] {
            let printed = decide(&v(version), &push(None, false), None).unwrap().to_string();
            assert_eq!(printed.lines().last(), Some(format!("prerelease={want}").as_str()), "{version}");
        }
    }

    #[test]
    fn a_push_releases_a_higher_version_once() {
        assert_eq!(mode("1.1.0", push(Some("1.0.0"), false)), Some(Mode::Release));
        assert_eq!(mode("0.1.0", push(None, false)), Some(Mode::Release));
        assert_eq!(mode("1.0.0", push(Some("1.0.0"), false)), Some(Mode::Skip));
        assert_eq!(mode("1.1.0", push(Some("1.0.0"), true)), Some(Mode::Skip));
        assert_eq!(mode("1.0.0", push(None, true)), Some(Mode::Skip));
        assert_eq!(mode("1.0.0", push(Some("1.1.0"), false)), None, "going down is a mistake");
        assert_eq!(mode("1.0.0", push(Some("1.1.0"), true)), Some(Mode::Skip), "a revert to a released version");
    }

    #[test]
    fn untagged_releases_a_version_that_stayed_the_same_until_it_has_a_tag() {
        let still = |tagged, newest| untagged(push(Some("1.1.0"), tagged), newest);
        assert_eq!(mode("1.1.0", still(false, Some("1.0.0"))), Some(Mode::Release));
        assert_eq!(mode("1.1.0", still(false, Some("1.1.0-rc.1"))), Some(Mode::Release));
        assert_eq!(mode("1.1.0", still(false, None)), Some(Mode::Release), "nothing was ever released");
        assert_eq!(mode("1.1.0", still(true, Some("1.1.0"))), Some(Mode::Skip));
        assert_eq!(mode("1.1.0", still(true, Some("2.0.0"))), Some(Mode::Skip));
        assert_eq!(mode("1.1.0", still(false, Some("1.2.0"))), None, "an earlier push lowered it");
        let why = |newest| decide(&v("1.1.0"), &still(false, newest), None).map(|d| d.why).map_err(|e| e.to_string());
        assert_eq!(why(Some("1.0.0")), Ok("1.1.0 has no tag yet".into()));
        assert_eq!(why(Some("1.2.0")), Err("1.1.0 has no tag, but v1.2.0 is already out".into()));
    }

    #[test]
    fn untagged_changes_nothing_for_a_version_that_changed() {
        for (before, tagged) in
            [(Some("1.0.0"), false), (Some("1.0.0"), true), (Some("1.2.0"), false), (Some("1.2.0"), true), (None, false), (None, true)]
        {
            let want = mode("1.1.0", push(before, tagged));
            assert_eq!(mode("1.1.0", untagged(push(before, tagged), Some("1.0.0"))), want, "{before:?} {tagged}");
        }
    }

    #[test]
    fn untagged_never_goes_below_a_version_that_is_out() {
        // A push lowered 1.2.0 to 1.0.0 and failed. This one raises that, or the manifest had no version in between.
        for before in [Some("1.0.0"), None] {
            for (newest, want) in
                [("1.2.0", None), ("1.1.1-rc.1", None), ("1.1.0-rc.1", Some(Mode::Release)), ("1.0.9", Some(Mode::Release))]
            {
                assert_eq!(mode("1.1.0", untagged(push(before, false), Some(newest))), want, "{before:?} {newest}");
                let merge = untagged(pr(false, None, before, false), Some(newest));
                assert_eq!(mode("1.1.0", merge), want.map(|_| Mode::DryRun), "{before:?} {newest}");
            }
            assert_eq!(mode("1.1.0", untagged(push(before, true), Some("1.2.0"))), Some(Mode::Skip), "{before:?}");
        }
    }

    #[test]
    fn untagged_asks_the_same_of_a_merge() {
        let still = |release, path, tagged, newest| untagged(pr(release, path, Some("1.1.0"), tagged), newest);
        for (release, path) in [(false, None), (true, None), (false, Some("ci/"))] {
            let why = decide(&v("1.1.0"), &still(release, path, false, Some("1.0.0")), None).unwrap().why;
            assert_eq!(why, "merging this releases: 1.1.0 has no tag yet");
            assert_eq!(mode("1.1.0", still(release, path, false, Some("1.0.0"))), Some(Mode::DryRun));
            assert_eq!(mode("1.1.0", still(release, path, false, Some("1.2.0"))), None);
        }
        assert_eq!(mode("1.1.0", still(false, None, true, Some("1.1.0"))), Some(Mode::Skip));
        // Either way it releases, so it needs its entry.
        for (event, want) in [(still(false, None, false, None), Mode::DryRun), (untagged(push(Some("1.1.0"), false), None), Mode::Release)]
        {
            assert_eq!(with_changelog("1.1.0", &event, true), Some(want));
            assert_eq!(with_changelog("1.1.0", &event, false), None, "{event:?}");
        }
    }

    #[test]
    fn a_pull_request_rehearses_what_its_merge_would_release() {
        // Merging releases: a rehearsal, whatever the branch or the build paths.
        for (release, path) in [(false, None), (true, None), (false, Some("Dockerfile"))] {
            assert_eq!(mode("1.1.0", pr(release, path, Some("1.0.0"), false)), Some(Mode::DryRun));
        }
        assert_eq!(mode("0.1.0", pr(false, None, None, false)), Some(Mode::DryRun), "the first version");
        let why = decide(&v("1.1.0"), &pr(false, None, Some("1.0.0"), false), None).unwrap().why;
        assert_eq!(why, "merging this releases: the version went from 1.0.0 to 1.1.0");
        let why = decide(&v("0.1.0"), &pr(false, None, None, false), None).unwrap().why;
        assert_eq!(why, "merging this releases: 0.1.0 is the first version");
        // Merging would fail: so does the pull request, on any branch.
        assert_eq!(mode("1.0.0", pr(false, None, Some("1.1.0"), false)), None);
        assert_eq!(mode("1.0.0", pr(true, Some("ci/"), Some("1.1.0"), false)), None);
    }

    #[test]
    fn a_pull_request_whose_merge_skips_keeps_the_branch_and_build_path_rules() {
        // At 1.0.0: unchanged, or tagged whether raised, lowered or the first.
        for (before, tagged) in [(Some("1.0.0"), false), (Some("0.9.0"), true), (Some("1.1.0"), true), (None, true)] {
            assert_eq!(mode("1.0.0", pr(true, None, before, tagged)), Some(Mode::DryRun), "{before:?} {tagged}");
            assert_eq!(mode("1.0.0", pr(false, Some("Dockerfile"), before, tagged)), Some(Mode::DryRun), "{before:?} {tagged}");
            assert_eq!(mode("1.0.0", pr(false, None, before, tagged)), Some(Mode::Skip), "{before:?} {tagged}");
        }
        for (tagged, end) in [(true, ""), (false, ", and there is no v1.0.0 tag here")] {
            let why = |release, path| decide(&v("1.0.0"), &pr(release, path, Some("1.0.0"), tagged), None).unwrap().why;
            assert_eq!(why(true, None), format!("a release pull request{end}"));
            assert_eq!(why(false, Some("ci/a")), format!("ci/a changes how releases are built{end}"));
            assert_eq!(why(false, None), format!("the pull request doesn't touch the release build{end}"));
        }
    }

    #[test]
    fn a_file_name_cannot_add_an_output_line() {
        let event = pr(false, Some("ci/a\nmode=release"), Some("1.0.0"), false);
        let text = decide(&v("1.0.0"), &event, None).unwrap().to_string();
        assert_eq!(text.lines().filter(|l| l.starts_with("mode=")).collect::<Vec<_>>(), ["mode=dry-run"]);
    }

    #[test]
    fn a_release_needs_a_changelog_entry() {
        let tag = Event::Tag { name: "v1.1.0".into() };
        assert_eq!(with_changelog("1.1.0", &tag, true), Some(Mode::Release));
        assert_eq!(with_changelog("1.1.0", &tag, false), None);
        assert_eq!(with_changelog("1.1.0", &push(Some("1.0.0"), false), true), Some(Mode::Release));
        assert_eq!(with_changelog("1.1.0", &push(Some("1.0.0"), false), false), None);
        assert_eq!(with_changelog("0.1.0", &push(None, false), true), Some(Mode::Release));
        assert_eq!(with_changelog("0.1.0", &push(None, false), false), None, "the first version too");
    }

    #[test]
    fn a_pull_request_that_releases_needs_a_changelog_entry() {
        let raised = |release, path| pr(release, path, Some("1.0.0"), false);
        assert_eq!(with_changelog("1.1.0", &raised(true, None), true), Some(Mode::DryRun));
        assert_eq!(with_changelog("1.1.0", &raised(true, None), false), None);
        assert_eq!(with_changelog("1.1.0", &raised(true, Some("ci/")), false), None, "on a release branch whatever it changes");
        assert_eq!(with_changelog("1.1.0", &raised(false, None), true), Some(Mode::DryRun), "an ordinary branch");
        assert_eq!(with_changelog("1.1.0", &raised(false, None), false), None, "an ordinary branch");
        assert_eq!(with_changelog("0.1.0", &pr(false, None, None, false), false), None, "the first version");
        // On a release branch, whatever the merge would do.
        assert_eq!(with_changelog("1.0.0", &pr(true, None, Some("1.0.0"), false), false), None);
    }

    #[test]
    fn what_decides_skip_or_only_rehearses_a_build_needs_no_entry() {
        assert_eq!(with_changelog("1.0.0", &push(Some("1.0.0"), false), false), Some(Mode::Skip), "unchanged");
        assert_eq!(with_changelog("1.1.0", &push(Some("1.0.0"), true), false), Some(Mode::Skip), "already tagged");
        assert_eq!(with_changelog("1.0.0", &push(None, true), false), Some(Mode::Skip));
        assert_eq!(with_changelog("1.0.0", &pr(false, None, Some("1.0.0"), false), false), Some(Mode::Skip));
        assert_eq!(with_changelog("1.1.0", &pr(false, None, Some("1.0.0"), true), false), Some(Mode::Skip), "already tagged");
        let build = pr(false, Some("Dockerfile"), Some("1.0.0"), false);
        assert_eq!(with_changelog("1.0.0", &build, false), Some(Mode::DryRun), "only a --build-path");
        let tagged = pr(false, Some("Dockerfile"), Some("1.0.0"), true);
        assert_eq!(with_changelog("1.1.0", &tagged, false), Some(Mode::DryRun), "a --build-path, the version's tag exists");
    }

    #[test]
    fn the_changelog_error_names_the_file_and_the_version_and_comes_last() {
        let changelog = Changelog { name: "docs/CHANGELOG.md".into(), has_entry: false };
        let tag = |name: &str| Event::Tag { name: name.into() };
        let err = decide(&v("1.1.0"), &tag("v1.1.0"), Some(&changelog)).unwrap_err();
        assert_eq!(err.to_string(), "docs/CHANGELOG.md has no entry for 1.1.0");
        let err = decide(&v("1.1.0"), &tag("v1.2.0"), Some(&changelog)).unwrap_err();
        assert!(err.to_string().contains("doesn't match the version"), "{err}");
        let down = Event::Push { before: Some(v("1.2.0")), tagged: false, policy: Policy::Raised };
        let err = decide(&v("1.1.0"), &down, Some(&changelog)).unwrap_err();
        assert!(err.to_string().contains("went down"), "{err}");
    }
}
