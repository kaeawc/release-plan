//! What a dispatched release does about the lock, the branch `release-in-progress`, before it picks. No git, files or
//! clock.
//!
//! The lock is a commit of its own, a child of C whose message names the run that made it. A run deletes only its own
//! lock (compare-and-set). The release tag is annotated, and its message names the run that made it too: whether a run
//! tagged is read from the tag, never from the run, since a tag push and its job passing are two steps on GitHub. A run
//! that finished with no tag for its version leaves a lock nobody needs; one whose tag names it and that failed has a
//! release to finish; one whose release is out holds it until `main` carries a version above that release. A tag that
//! names no run needs a person; one that names another run than the lock's too, until `main` is past it.

use std::fmt;

use crate::Error;

/// Who holds the lock.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Owner {
    /// Nobody: there is no lock.
    Nobody,
    /// The release run with this id.
    Run(u64),
    /// The branch is there, but its commit isn't a lock that names a run.
    Unknown,
}

/// The tag of the version at the lock's C: whether it exists, and the run its annotation names.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tag {
    /// There is no tag for that version.
    Missing,
    /// The tag names the release run with this id.
    Run(u64),
    /// The tag is there, but names no run: lightweight, or made by hand.
    Unnamed,
}

/// The state of the run that holds the lock.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RunStatus {
    /// Queued, waiting or in progress: not finished, even if its runner is gone.
    Running,
    /// Finished, and every job passed.
    Success,
    /// Finished, any way but success: failed, cancelled, timed out, skipped and the rest.
    Failure,
    /// It can't be read.
    Unknown,
}

/// GitHub's run statuses that mean it hasn't finished.
pub(crate) const RUNNING: [&str; 6] = ["running", "queued", "in_progress", "waiting", "requested", "pending"];
/// GitHub's conclusions of a run that finished other than with success.
pub(crate) const FAILED: [&str; 8] =
    ["failure", "cancelled", "timed_out", "startup_failure", "neutral", "skipped", "stale", "action_required"];

impl std::str::FromStr for RunStatus {
    type Err = Error;

    /// A GitHub run's status, or its conclusion once it is `completed`; `unknown` when it can't be read.
    fn from_str(s: &str) -> Result<Self, Error> {
        Ok(match s {
            "success" => RunStatus::Success,
            "unknown" => RunStatus::Unknown,
            s if RUNNING.contains(&s) => RunStatus::Running,
            s if FAILED.contains(&s) => RunStatus::Failure,
            other => {
                return Err(Error(format!(
                    "run status `{other}` isn't one of GitHub's ({}, success, {}) or unknown",
                    RUNNING.join(", "),
                    FAILED.join(", ")
                )));
            }
        })
    }
}

/// What `lock` decides from. What a case doesn't need may be `None`; one that it needs is an error.
#[derive(Clone, Copy, Debug)]
pub struct Facts {
    /// This run's id.
    pub run: u64,
    /// Who holds the lock.
    pub owner: Owner,
    /// The owner run's state.
    pub status: Option<RunStatus>,
    /// The tag of the version at the lock's C, and the run it names.
    pub tag: Option<Tag>,
    /// Whether `main`'s version is above that version.
    pub main_past: Option<bool>,
}

/// What to do.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Action {
    /// Go on: there is no lock, so pick and take it; or this run holds it, so C is the lock's parent.
    Continue,
    /// Delete the lock, compare-and-set on the commit read, then go on as if there were none.
    Delete,
    /// Re-run the owner's failed jobs, and release nothing in this run.
    RerunFailed,
    /// Re-run the owner's bump job, and release nothing in this run.
    RerunBump,
    /// Release nothing.
    Refuse,
}

impl fmt::Display for Action {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Action::Continue => "continue",
            Action::Delete => "delete",
            Action::RerunFailed => "rerun-failed",
            Action::RerunBump => "rerun-bump",
            Action::Refuse => "refuse",
        })
    }
}

/// The answer. Displayed, it is `action=` and `why=` lines.
#[derive(Clone, Debug)]
#[non_exhaustive]
pub struct Answer {
    /// What to do.
    pub action: Action,
    /// Why, for people.
    pub why: String,
}

impl fmt::Display for Answer {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        writeln!(f, "action={}", self.action)?;
        writeln!(f, "why={}", self.why.replace(['\r', '\n'], " "))
    }
}

/// Decides what to do about the lock.
///
/// # Errors
///
/// When a fact the case needs is `None`.
pub fn decide(facts: &Facts) -> Result<Answer, Error> {
    fn need<T>(fact: Option<T>, name: &str) -> Result<T, Error> {
        fact.ok_or_else(|| Error(format!("another run holds the lock: {name} is needed")))
    }
    let answer = |action, why: String| Ok(Answer { action, why });
    let owner = match facts.owner {
        Owner::Nobody => return answer(Action::Continue, "no release holds the lock".into()),
        Owner::Unknown => {
            return answer(Action::Refuse, "release-in-progress isn't a lock that names its run: delete it by hand".into());
        }
        Owner::Run(id) if id == facts.run => return answer(Action::Continue, "this run holds the lock already: C stays".into()),
        Owner::Run(id) => id,
    };
    finished(owner, need(facts.status, "--owner-status")?, facts.tag, facts.main_past)
}

/// Whether a job's cleanup deletes its own run's lock, the run having failed. It does what `lock` answers any other
/// run that asks about it, so the two never disagree: deleted only when its version has no tag, or the tag names
/// another run and `main` is past it. A tag that names this run is a release to finish (`rerun-failed`), and one that
/// names no run needs a person.
///
/// # Errors
///
/// When a fact the case needs is `None`.
pub fn cleanup_deletes(run: u64, tag: Option<Tag>, main_past: Option<bool>) -> Result<bool, Error> {
    Ok(finished(run, RunStatus::Failure, tag, main_past)?.action == Action::Delete)
}

/// What to do about the lock run `owner` holds, in state `status`, asked by a run other than `owner`.
fn finished(owner: u64, status: RunStatus, tag: Option<Tag>, main_past: Option<bool>) -> Result<Answer, Error> {
    fn need<T>(fact: Option<T>, name: &str) -> Result<T, Error> {
        fact.ok_or_else(|| Error(format!("another run holds the lock: {name} is needed")))
    }
    let answer = |action, why: String| Ok(Answer { action, why });
    match status {
        // A runner that died leaves its run in progress for a while; that is never taken for finished.
        RunStatus::Running => return answer(Action::Refuse, format!("release run {owner} holds the lock and hasn't finished")),
        RunStatus::Unknown => {
            let why = format!(
                "release run {owner} holds the lock and can't be read: if it is gone, finish its release by hand if it is tagged, then delete the lock"
            );
            return answer(Action::Refuse, why);
        }
        RunStatus::Success | RunStatus::Failure => {}
    }
    let past = || need(main_past, "--main-past");
    match need(tag, "--tag-run")? {
        Tag::Missing => answer(Action::Delete, format!("release run {owner} finished, and its version has no tag")),
        Tag::Unnamed => answer(
            Action::Refuse,
            format!(
                "release run {owner} holds the lock, and its version's tag names no run: finish that release by hand, then delete the lock"
            ),
        ),
        Tag::Run(tagger) if tagger != owner && past()? => answer(
            Action::Delete,
            format!("release run {tagger} put out the version release run {owner} locked, and main carries a version above it"),
        ),
        Tag::Run(tagger) if tagger != owner => answer(
            Action::Refuse,
            format!(
                "release run {owner} holds the lock, but run {tagger} made its version's tag: finish that release by hand, then delete the lock"
            ),
        ),
        Tag::Run(_) if status == RunStatus::Failure => {
            answer(Action::RerunFailed, format!("release run {owner} tagged its version and then failed: finish it first"))
        }
        Tag::Run(_) if past()? => {
            answer(Action::Delete, format!("release run {owner}'s version is out, and main carries a version above it"))
        }
        Tag::Run(_) => answer(
            Action::RerunBump,
            format!("release run {owner}'s version is out, and main doesn't carry a version above it yet: merge its bump"),
        ),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn facts(owner: Owner, status: Option<RunStatus>, tag: Option<Tag>, main_past: Option<bool>) -> Facts {
        Facts { run: 7, owner, status, tag, main_past }
    }

    /// Run 3, the owner in these tests, made the tag.
    const OURS: Option<Tag> = Some(Tag::Run(3));
    const NONE: Option<Tag> = Some(Tag::Missing);

    fn action(f: Facts) -> Option<Action> {
        decide(&f).ok().map(|a| a.action)
    }

    use RunStatus::{Failure, Running, Success, Unknown};

    #[test]
    fn no_lock_or_our_own_goes_on() {
        assert_eq!(action(facts(Owner::Nobody, None, None, None)), Some(Action::Continue));
        assert_eq!(action(facts(Owner::Run(7), None, None, None)), Some(Action::Continue));
        assert_eq!(action(facts(Owner::Unknown, None, None, None)), Some(Action::Refuse));
    }

    #[test]
    fn a_run_that_hasnt_finished_is_never_taken_for_finished() {
        for tagged in [None, NONE, OURS, Some(Tag::Run(5)), Some(Tag::Unnamed)] {
            assert_eq!(action(facts(Owner::Run(3), Some(Running), tagged, Some(true))), Some(Action::Refuse));
            assert_eq!(action(facts(Owner::Run(3), Some(Unknown), tagged, Some(true))), Some(Action::Refuse));
        }
    }

    #[test]
    fn a_finished_run_without_a_tag_loses_its_lock() {
        for status in [Success, Failure] {
            for past in [None, Some(false), Some(true)] {
                assert_eq!(action(facts(Owner::Run(3), Some(status), NONE, past)), Some(Action::Delete));
            }
        }
    }

    #[test]
    fn a_tagged_release_is_finished_before_another() {
        for past in [None, Some(false), Some(true)] {
            assert_eq!(action(facts(Owner::Run(3), Some(Failure), OURS, past)), Some(Action::RerunFailed));
        }
        assert_eq!(action(facts(Owner::Run(3), Some(Success), OURS, Some(false))), Some(Action::RerunBump));
        assert_eq!(action(facts(Owner::Run(3), Some(Success), OURS, Some(true))), Some(Action::Delete));
    }

    /// A tag the owner didn't make, by the annotation it carries, is never finished as the owner's.
    #[test]
    fn a_tag_that_names_another_run_or_none_needs_a_person() {
        for status in [Success, Failure] {
            assert_eq!(action(facts(Owner::Run(3), Some(status), Some(Tag::Run(5)), Some(false))), Some(Action::Refuse));
            assert_eq!(action(facts(Owner::Run(3), Some(status), Some(Tag::Run(5)), Some(true))), Some(Action::Delete));
            for past in [None, Some(false), Some(true)] {
                assert_eq!(action(facts(Owner::Run(3), Some(status), Some(Tag::Unnamed), past)), Some(Action::Refuse));
            }
        }
        // A tag that names this run, not the owner, is another run's too.
        assert_eq!(action(facts(Owner::Run(3), Some(Failure), Some(Tag::Run(7)), Some(false))), Some(Action::Refuse));
    }

    /// A failed run's cleanup deletes its own lock exactly when `lock` tells another run to: never while a tag names it.
    #[test]
    fn cleanup_agrees_with_what_another_run_is_told() {
        for tag in [Tag::Missing, Tag::Unnamed, Tag::Run(3), Tag::Run(5)] {
            for past in [Some(false), Some(true)] {
                let told = action(facts(Owner::Run(3), Some(Failure), Some(tag), past));
                assert_eq!(cleanup_deletes(3, Some(tag), past).ok(), told.map(|a| a == Action::Delete), "{tag:?} {past:?}");
            }
        }
        assert_eq!(cleanup_deletes(3, Some(Tag::Run(3)), Some(true)).ok(), Some(false), "own tag, main past: kept");
        assert_eq!(cleanup_deletes(3, Some(Tag::Unnamed), Some(true)).ok(), Some(false), "hand-made tag: kept");
        assert_eq!(cleanup_deletes(3, Some(Tag::Missing), None).ok(), Some(true));
        assert!(cleanup_deletes(3, None, Some(true)).unwrap_err().to_string().contains("--tag-run"));
    }

    #[test]
    fn a_missing_fact_is_an_error_naming_it() {
        let err = |f| decide(&f).unwrap_err().to_string();
        assert!(err(facts(Owner::Run(3), None, OURS, Some(true))).contains("--owner-status"));
        assert!(err(facts(Owner::Run(3), Some(Success), None, Some(true))).contains("--tag-run"));
        assert!(err(facts(Owner::Run(3), Some(Success), OURS, None)).contains("--main-past"));
        assert!(err(facts(Owner::Run(3), Some(Failure), Some(Tag::Run(5)), None)).contains("--main-past"));
    }

    #[test]
    fn every_github_status_and_conclusion_is_read() {
        for s in ["running", "queued", "in_progress", "waiting", "requested", "pending"] {
            assert_eq!(s.parse::<RunStatus>().unwrap(), Running, "{s}");
        }
        assert_eq!("success".parse::<RunStatus>().unwrap(), Success);
        for s in ["failure", "cancelled", "timed_out", "startup_failure", "neutral", "skipped", "stale", "action_required"] {
            assert_eq!(s.parse::<RunStatus>().unwrap(), Failure, "{s}");
        }
        assert_eq!("unknown".parse::<RunStatus>().unwrap(), Unknown);
        for s in ["", "completed", "Success", "done", " success"] {
            assert!(s.parse::<RunStatus>().is_err(), "{s:?}");
        }
    }

    #[test]
    fn the_answer_is_two_lines() {
        let text = decide(&facts(Owner::Run(3), Some(Success), NONE, None)).unwrap().to_string();
        assert_eq!(text, "action=delete\nwhy=release run 3 finished, and its version has no tag\n");
    }
}
