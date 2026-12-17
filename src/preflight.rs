//! The release setup checked before anything builds: a release that would fail in its last job (after every
//! build) fails in the first, saying what to do. No network: the caller asks crates.io and GitHub, and hands the
//! answers over.
//!
//! The release workflow runs it as an error for a release and a warning for a dry run (the release PR), so a
//! missing step shows before the merge. What it can find: a publishable crate with no version on crates.io at all
//! (trusted publishing can't create a crate: an error), and a missing `release` (or `crates-io`) environment
//! (only ever a warning: GitHub creates a missing environment when a job first uses it, just without the
//! deployment rules that keep it to `main` and `v*`). Secrets can't be read with the workflow token, so a tap
//! token isn't checked.

/// How hard to report: the release workflow's `error` for a release, `warning` for a dry run.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Level {
    /// Exit 1 when there is a problem.
    Error,
    /// Only say it.
    Warning,
}

/// One environment the release uses, as GitHub answered.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Environment {
    /// It exists, with whatever rules it has.
    Present,
    /// It is missing: GitHub would create it without rules.
    Missing,
    /// It couldn't be read, for this reason.
    Unreadable(String),
}

/// What the check reads.
#[derive(Clone, Debug)]
pub struct Facts<'a> {
    /// The publishable crates' names, from `publish list`.
    pub publishable: &'a [String],
    /// The publishable crates crates.io has never seen, from `publish unpublished`.
    pub unpublished: &'a [String],
    /// Each environment used and what GitHub said of it: `release`, and `crates-io` when a crate is publishable.
    pub environments: &'a [(String, Environment)],
}

/// The answer: the lines to print, and whether the run fails.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
#[non_exhaustive]
pub struct Answer {
    /// `::error::` or `::warning::` lines, in the order the script printed them.
    pub lines: Vec<String>,
    /// The one line saying all is well, when nothing is wrong.
    pub ok: Option<String>,
    /// Whether the run fails: a problem at [`Level::Error`].
    pub failed: bool,
}

/// Decides from `facts` at `level`, as `preflight.sh error|warning` did.
pub fn decide(level: Level, facts: &Facts<'_>) -> Answer {
    let mut lines = Vec::new();
    let mut problems = 0;
    if !facts.unpublished.is_empty() {
        problems += 1;
        let at = if level == Level::Error { "error" } else { "warning" };
        lines.push(format!(
            "::{at}::crates never published: {} - publish them once with a token (`release-plan init`), add each one's trusted publisher, then re-run",
            facts.unpublished.join(" ")
        ));
    }
    for (name, state) in facts.environments {
        match state {
            Environment::Present => {}
            Environment::Missing => lines.push(format!(
                "::warning::environment '{name}' is missing; GitHub will create it with no deployment rules: run `release-plan init` (README \"First release\")"
            )),
            Environment::Unreadable(why) => lines.push(format!("::warning::could not check environment '{name}': {why}")),
        }
    }
    let ok = (problems == 0).then(|| {
        let envs: Vec<&str> = facts.environments.iter().map(|(name, _)| name.as_str()).collect();
        let published = if facts.publishable.is_empty() { "" } else { "; every publishable crate is on crates.io" };
        format!("release setup: ok ({}{published})", envs.join(" "))
    });
    Answer { lines, ok, failed: problems > 0 && level == Level::Error }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn facts<'a>(publishable: &'a [String], unpublished: &'a [String], environments: &'a [(String, Environment)]) -> Facts<'a> {
        Facts { publishable, unpublished, environments }
    }

    #[test]
    fn an_unpublished_crate_fails_a_release_and_only_warns_a_dry_run() {
        let unpublished = ["alpha".to_owned(), "beta".to_owned()];
        let envs = [("release".to_owned(), Environment::Present)];
        let error = decide(Level::Error, &facts(&[], &unpublished, &envs));
        assert!(error.failed);
        assert!(error.lines[0].starts_with("::error::crates never published: alpha beta - "), "{:?}", error.lines);
        assert_eq!(error.ok, None);
        let warning = decide(Level::Warning, &facts(&[], &unpublished, &envs));
        assert!(!warning.failed, "a dry run never fails on it");
        assert!(warning.lines[0].starts_with("::warning::"), "{:?}", warning.lines);
    }

    #[test]
    fn a_missing_environment_is_only_ever_a_warning() {
        let envs = [("release".to_owned(), Environment::Missing), ("crates-io".to_owned(), Environment::Unreadable("HTTP 500".to_owned()))];
        let answer = decide(Level::Error, &facts(&["alpha".to_owned()], &[], &envs));
        assert!(!answer.failed);
        assert_eq!(answer.lines.len(), 2);
        assert!(answer.lines[0].contains("environment 'release' is missing"), "{:?}", answer.lines);
        assert!(answer.lines[1].contains("could not check environment 'crates-io': HTTP 500"), "{:?}", answer.lines);
        assert_eq!(answer.ok.as_deref(), Some("release setup: ok (release crates-io; every publishable crate is on crates.io)"));
        let no_crates = decide(Level::Error, &facts(&[], &[], &[("release".to_owned(), Environment::Present)]));
        assert_eq!(no_crates.ok.as_deref(), Some("release setup: ok (release)"));
    }
}
