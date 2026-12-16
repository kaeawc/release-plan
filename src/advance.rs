//! The branch at the newest green commit, for consumers that can follow only a branch tip: a deploy pipeline
//! that builds a branch, a dev image rebuilt from one, a contributor who wants the newest commit whose own CI
//! passed without searching `main` for it by hand. No git, files or clock.
//!
//! It is fast-forward only. The branch moves to C, the newest commit in the list whose own CI run passed, only
//! when C descends from the branch's current commit; it never moves backwards and never rewrites the branch. Run
//! again at the same C, it does nothing. What the branch must be protected to allow is the repository's setting:
//! only the release app may push, and only fast-forward.

use std::fmt;

use crate::Error;
use crate::pick::{Commit, Status};

/// What to do with the branch.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Action {
    /// The branch isn't there: make it at C.
    Create,
    /// Move it forward to C.
    Move,
    /// It is at C already.
    None,
    /// Leave it where it is.
    Refuse,
}

impl fmt::Display for Action {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Action::Create => "create",
            Action::Move => "move",
            Action::None => "none",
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
    /// The commit it moves to, if it moves.
    pub to: Option<String>,
    /// Why, for people.
    pub why: String,
}

impl fmt::Display for Answer {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        writeln!(f, "action={}", self.action)?;
        writeln!(f, "to={}", self.to.as_deref().unwrap_or_default())?;
        writeln!(f, "why={}", self.why.replace(['\r', '\n'], " "))
    }
}

fn short(sha: &str) -> &str {
    &sha[..sha.len().min(12)]
}

/// Decides what the branch at `branch_tip` does, given `commits`: main's first-parent commits, the tip first, each
/// with its own CI verdict. C is the newest one that passed, as `pick` finds it. `branch_tip` is the branch's
/// commit, `None` when there is no branch.
///
/// # Errors
///
/// When the list is empty, or a commit is listed twice.
pub fn decide(commits: &[Commit], branch_tip: Option<&str>) -> Result<Answer, Error> {
    let tip = commits.first().ok_or_else(|| Error("no commits: the list is empty".into()))?;
    for (n, c) in commits.iter().enumerate() {
        if commits[..n].iter().any(|o| o.sha == c.sha) {
            return Err(Error(format!("commit {} is listed twice", c.sha)));
        }
    }
    let answer = |action, to: Option<&str>, why: String| Answer { action, to: to.map(str::to_owned), why };
    let Some(c) = commits.iter().find(|c| c.status == Status::Success) else {
        return Ok(answer(Action::Refuse, None, format!("no commit down to {} has a green CI run of its own", short(&tip.sha))));
    };
    let Some(branch_tip) = branch_tip else {
        return Ok(answer(Action::Create, Some(&c.sha), format!("{} has no branch yet: make it at C {}", short(&c.sha), short(&c.sha))));
    };
    if branch_tip == c.sha {
        return Ok(answer(Action::None, Some(&c.sha), format!("the branch is at C {} already", short(&c.sha))));
    }
    let Some(at) = commits.iter().position(|o| o.sha == branch_tip) else {
        return Ok(answer(
            Action::Refuse,
            None,
            format!(
                "the branch is on {}, which isn't on main's history from {}: moving it could rewrite it",
                short(branch_tip),
                short(&tip.sha)
            ),
        ));
    };
    let Some(c_at) = commits.iter().position(|o| o.sha == c.sha) else { unreachable!("C is from commits") };
    if at < c_at {
        return Ok(answer(
            Action::Refuse,
            None,
            format!("the branch is on {}, newer than C {}: moving it would go backwards", short(branch_tip), short(&c.sha)),
        ));
    }
    Ok(answer(
        Action::Move,
        Some(&c.sha),
        format!("C is {}, {} commit(s) after the branch's {}", short(&c.sha), at - c_at, short(branch_tip)),
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::pick::Status::{Failure, Pending, Success};

    /// A list from its statuses, `n` in each SHA: newest first.
    fn commits(statuses: &[Status]) -> Vec<Commit> {
        statuses.iter().enumerate().map(|(n, s)| Commit { sha: format!("{n:040}"), time: 0, status: *s }).collect()
    }

    fn at(commits: &[Commit], n: usize) -> String {
        commits[n].sha.clone()
    }

    #[test]
    fn the_branch_moves_forward_to_c_and_nothing_else() {
        // The tip is pending, the next commit green: C is it.
        let list = commits(&[Pending, Success, Failure]);
        assert_eq!(decide(&list, None).unwrap().action, Action::Create);
        assert_eq!(decide(&list, Some(&at(&list, 2))).unwrap().action, Action::Move);
        assert_eq!(decide(&list, Some(&at(&list, 1))).unwrap().action, Action::None);
        // Ahead of C: never backwards.
        assert_eq!(decide(&list, Some(&at(&list, 0))).unwrap().action, Action::Refuse);
        // Not in the list at all: could be a rewrite.
        assert_eq!(decide(&list, Some(&"f".repeat(40))).unwrap().action, Action::Refuse);
        // No green one: nothing to move to.
        assert_eq!(decide(&commits(&[Failure, Pending]), Some(&at(&list, 2))).unwrap().action, Action::Refuse);
        assert_eq!(decide(&commits(&[]), None).unwrap_err().to_string(), "no commits: the list is empty");
        let twice = commits(&[Success, Success]);
        let mut list = twice.clone();
        list[1].sha = list[0].sha.clone();
        assert!(decide(&list, None).is_err());
    }
}
