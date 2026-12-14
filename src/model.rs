//! A model of releasing from green (tinkworks/rust-build#255, its fixes F1 to F6), driven through random sequences with
//! `pick`, `lock` and `bump::next_version` making every decision the workflow would.
//!
//! The world: `main` is a list of squash commits, each with its own CI run that is pending until it passes, fails or
//! (when it isn't the tip) is cancelled. Pull requests merge, some raising the version. Release runs are dispatched; a
//! run asks `lock`, then `pick`, takes the lock, checks C again under it with `pick`, builds, tags, publishes and opens
//! the bump pull request. Any job can fail (its cleanup deletes the run's own lock unless its tag exists), its runner
//! can die (no cleanup), and a person can re-run a failed job. The bump pull request merges at any time, its version
//! from `bump::next_version`. Not modeled: changelog fragments, the pin child, more than one CI workflow.
//!
//! After every step: every tag is on a commit whose own CI passed; only the lock's owner tags, publishes or bumps; no
//! version is tagged twice and tags only rise; main's version never goes down, and is above every release whose bump
//! merged. After each sequence, in a hostile world (main stays red, no merges, no re-runs by hand) where the release
//! machinery itself is fair (its steps succeed, and dispatches happen), the lock is released and main is above every tag.

use semver::Version;

use crate::lock::{self, Action, Owner, RunStatus};
use crate::pick::{self, Commit, Limits, Mode, Status};
use crate::{Error, bump};

/// xorshift64*: small, deterministic and good enough to explore.
pub(crate) struct Rng(u64);

impl Rng {
    pub(crate) fn new(seed: u64) -> Rng {
        Rng(seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) ^ 0x2545_F491_4F6C_DD1D | 1)
    }

    fn next(&mut self) -> u64 {
        self.0 ^= self.0 >> 12;
        self.0 ^= self.0 << 25;
        self.0 ^= self.0 >> 27;
        self.0.wrapping_mul(0x2545_F491_4F6C_DD1D)
    }

    /// A number below `n`.
    pub(crate) fn below(&mut self, n: u64) -> u64 {
        self.next() % n
    }

    /// An index below `n`.
    pub(crate) fn index(&mut self, n: usize) -> usize {
        usize::try_from(self.below(n as u64)).unwrap()
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Phase {
    /// The pick job: the lock decision, the pick, taking the lock and the check under it.
    Start,
    Pick,
    Lock,
    Check,
    Build,
    Tag,
    Publish,
    Bump,
    Over,
}

impl Phase {
    /// Where a re-run of the job this phase is in starts.
    fn job_start(self) -> Phase {
        match self {
            Phase::Start | Phase::Pick | Phase::Lock | Phase::Check => Phase::Start,
            other => other,
        }
    }

    fn after_lock(self) -> bool {
        matches!(self, Phase::Check | Phase::Build | Phase::Tag | Phase::Publish | Phase::Bump)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Life {
    Active,
    /// A job failed or was cancelled, and its cleanup ran.
    Failed,
    /// Its runner died: no cleanup. GitHub marks it failed in the end.
    Dead,
    Done,
}

#[derive(Clone, Debug)]
struct Run {
    id: u64,
    phase: Phase,
    life: Life,
    c: Option<usize>,
    resumed: bool,
    reruns: u32,
}

#[derive(Clone, Copy, Debug)]
struct Lock {
    owner: u64,
    c: usize,
}

#[derive(Clone, Debug)]
struct MainCommit {
    sha: String,
    time: i64,
    version: Version,
    ci: Status,
}

#[derive(Debug, Default)]
struct World {
    main: Vec<MainCommit>,
    now: i64,
    runs: Vec<Run>,
    lock: Option<Lock>,
    tags: Vec<(Version, usize)>,
    /// The open bump pull request: the release it follows.
    bump: Option<Version>,
    bumped: Vec<Version>,
    log: Vec<String>,
}

const LIMITS: Limits = Limits { commits: 10, hours: 24 };

impl World {
    fn new() -> World {
        let mut w = World::default();
        w.commit(Version::new(0, 4, 0));
        w.main[0].ci = Status::Success;
        w
    }

    fn commit(&mut self, version: Version) {
        let sha = format!("{:040x}", self.main.len() + 1);
        self.main.push(MainCommit { sha, time: self.now, version, ci: Status::Pending });
    }

    fn tip(&self) -> &MainCommit {
        self.main.last().unwrap()
    }

    fn highest(&self) -> Option<Version> {
        self.tags.iter().map(|(v, _)| v.clone()).max()
    }

    fn tagged_at(&self, c: usize) -> bool {
        self.tags.iter().any(|(v, at)| *at == c && *v == self.main[c].version)
    }

    fn tag_of(&self, version: &Version) -> Option<usize> {
        self.tags.iter().find(|(v, _)| v == version).map(|(_, at)| *at)
    }

    fn pick(&self, commits: &[Commit], require: Option<&str>) -> pick::Pick {
        let highest = self.highest();
        let facts = pick::Facts { commits, highest: highest.as_ref(), limits: LIMITS, override_reason: None, require };
        let version_at = |sha: &str| -> Result<Version, Error> { Ok(self.main.iter().find(|c| c.sha == sha).unwrap().version.clone()) };
        pick::decide(&facts, version_at).unwrap()
    }

    fn commits(&self) -> Vec<Commit> {
        self.main.iter().rev().map(|c| Commit { sha: c.sha.clone(), time: c.time, status: c.ci }).collect()
    }

    /// What `lock` is told about the lock, as the workflow reads it.
    fn lock_facts(&self, run: u64) -> lock::Facts {
        let Some(l) = self.lock else {
            return lock::Facts { run, owner: Owner::Nobody, status: None, tagged: None, main_past: None };
        };
        let owner = self.runs.iter().find(|r| r.id == l.owner).unwrap();
        let status = match owner.life {
            Life::Active => RunStatus::Running,
            Life::Failed | Life::Dead => RunStatus::Failure,
            Life::Done => RunStatus::Success,
        };
        let held = &self.main[l.c].version;
        lock::Facts {
            run,
            owner: Owner::Run(l.owner),
            status: Some(status),
            tagged: Some(self.tagged_at(l.c)),
            main_past: Some(self.tip().version > *held),
        }
    }

    /// A job's cleanup: the run's own lock goes, unless the tag of its C exists.
    fn cleanup(&mut self, i: usize) {
        let r = &self.runs[i];
        if let (true, Some(l)) = (r.phase.after_lock(), self.lock)
            && l.owner == r.id
            && !self.tagged_at(l.c)
        {
            self.lock = None;
        }
    }

    fn effect(&self, i: usize, what: &str) {
        let r = &self.runs[i];
        assert!(self.lock.is_some_and(|l| l.owner == r.id), "ONE_RELEASE: run {} {what} without the lock\n{}", r.id, self.trace());
    }

    /// One step of active run `i`. False if it has to wait.
    #[expect(clippy::too_many_lines, reason = "one arm a phase, in the order a run goes through them")]
    fn step(&mut self, i: usize) -> bool {
        let r = self.runs[i].clone();
        let set = |w: &mut World, phase: Phase| w.runs[i].phase = phase;
        if r.phase.after_lock() && self.lock.is_none_or(|l| l.owner != r.id) {
            self.log.push(format!("run {} stops: the lock isn't its own", r.id));
            self.runs[i].life = Life::Done;
            set(self, Phase::Over);
            return true;
        }
        match r.phase {
            Phase::Start => {
                self.runs[i].resumed = false;
                let answer = lock::decide(&self.lock_facts(r.id)).unwrap();
                self.log.push(format!("run {} lock: {} ({})", r.id, answer.action, answer.why));
                let owner = self.lock.map(|l| l.owner);
                let owner_index = owner.and_then(|o| self.runs.iter().position(|r| r.id == o));
                match answer.action {
                    Action::Continue if owner == Some(r.id) => {
                        self.runs[i].c = self.lock.map(|l| l.c);
                        self.runs[i].resumed = true;
                        set(self, Phase::Check);
                    }
                    Action::Continue => set(self, Phase::Pick),
                    Action::Delete => {
                        self.lock = None;
                        set(self, Phase::Pick);
                    }
                    Action::RerunFailed | Action::RerunBump => {
                        let o = owner_index.unwrap();
                        let phase = if answer.action == Action::RerunBump { Phase::Bump } else { self.runs[o].phase.job_start() };
                        self.runs[o].life = Life::Active;
                        self.runs[o].phase = phase;
                        self.runs[i].life = Life::Done;
                        set(self, Phase::Over);
                    }
                    Action::Refuse => {
                        self.runs[i].life = Life::Done;
                        set(self, Phase::Over);
                    }
                }
            }
            Phase::Pick => {
                let pick = self.pick(&self.commits(), None);
                self.log.push(format!("run {} pick: {} ({})", r.id, pick.mode, pick.why));
                match pick.mode {
                    Mode::Wait => return false,
                    Mode::Refuse => {
                        self.runs[i].life = Life::Done;
                        set(self, Phase::Over);
                    }
                    Mode::Release => {
                        let c = pick.c.unwrap();
                        self.runs[i].c = self.main.iter().position(|m| m.sha == c);
                        set(self, Phase::Lock);
                    }
                }
            }
            Phase::Lock => {
                if self.lock.is_some() {
                    self.log.push(format!("run {} lock: taken first by another", r.id));
                    self.runs[i].life = Life::Done;
                    set(self, Phase::Over);
                } else {
                    self.lock = Some(Lock { owner: r.id, c: r.c.unwrap() });
                    self.log.push(format!("run {} locks c{}", r.id, r.c.unwrap()));
                    set(self, Phase::Check);
                }
            }
            Phase::Check => {
                let c = r.c.unwrap();
                // Our own tag at C, in a run that held the lock already, is done; otherwise C's line alone, picked again
                // against the tags as they are now.
                let ok = if r.resumed && self.tagged_at(c) {
                    true
                } else {
                    let m = &self.main[c];
                    let line = [Commit { sha: m.sha.clone(), time: m.time, status: Status::Success }];
                    let pick = self.pick(&line, None);
                    self.log.push(format!("run {} check: {} ({})", r.id, pick.mode, pick.why));
                    pick.mode == Mode::Release
                };
                if ok {
                    set(self, Phase::Build);
                } else {
                    self.runs[i].life = Life::Failed;
                    self.cleanup(i);
                    self.runs[i].life = Life::Done;
                    set(self, Phase::Over);
                }
            }
            Phase::Build => set(self, Phase::Tag),
            Phase::Tag => {
                let c = r.c.unwrap();
                let version = self.main[c].version.clone();
                match self.tag_of(&version) {
                    Some(at) if at == c => set(self, Phase::Publish),
                    Some(_) => {
                        self.log.push(format!("run {} tag v{version} exists elsewhere: fails", r.id));
                        self.runs[i].life = Life::Failed;
                        self.cleanup(i);
                    }
                    None => {
                        self.effect(i, "tags");
                        assert_eq!(self.main[c].ci, Status::Success, "TAG_GREEN\n{}", self.trace());
                        self.tags.push((version.clone(), c));
                        self.log.push(format!("run {} tags v{version} at c{c}", r.id));
                        set(self, Phase::Publish);
                    }
                }
            }
            Phase::Publish => {
                self.effect(i, "publishes");
                set(self, Phase::Bump);
            }
            Phase::Bump => {
                self.effect(i, "bumps");
                self.bump = Some(self.main[r.c.unwrap()].version.clone());
                self.runs[i].life = Life::Done;
                set(self, Phase::Over);
            }
            Phase::Over => unreachable!(),
        }
        true
    }

    fn merge_bump(&mut self) {
        let released = self.bump.take().unwrap();
        let next = bump::next_version(&self.tip().version, &released).unwrap();
        self.log.push(format!("bump after v{released} merges: main is {next}"));
        self.commit(next);
        self.bumped.push(released);
    }

    fn check(&self) {
        let versions: Vec<&Version> = self.tags.iter().map(|(v, _)| v).collect();
        assert!(versions.windows(2).all(|w| w[0] < w[1]), "TAG_ORDER: {versions:?}\n{}", self.trace());
        for (v, c) in &self.tags {
            assert_eq!(self.main[*c].ci, Status::Success, "TAG_GREEN: v{v}\n{}", self.trace());
        }
        assert!(self.main.windows(2).all(|w| w[0].version <= w[1].version), "MAIN_MONOTONE\n{}", self.trace());
        for v in &self.bumped {
            assert!(self.tip().version > *v, "MAIN_ABOVE_RELEASED: v{v}\n{}", self.trace());
        }
        let past_lock =
            self.runs.iter().filter(|r| r.life == Life::Active && r.phase.after_lock() && self.lock.is_some_and(|l| l.owner == r.id));
        assert!(past_lock.count() <= 1, "ONE_RELEASE\n{}", self.trace());
    }

    fn goal(&self) -> bool {
        self.lock.is_none() && self.tags.iter().all(|(v, _)| *v < self.tip().version)
    }

    fn trace(&self) -> String {
        self.log.join("\n")
    }

    fn dispatch(&mut self) {
        let id = self.runs.len() as u64 + 1;
        self.log.push(format!("dispatch run {id}"));
        self.runs.push(Run { id, phase: Phase::Start, life: Life::Active, c: None, resumed: false, reruns: 1 });
    }

    /// One random event. False if it couldn't happen.
    fn event(&mut self, rng: &mut Rng) -> bool {
        match rng.below(20) {
            0..=2 => {
                let pending: Vec<usize> = (0..self.main.len()).filter(|c| self.main[*c].ci == Status::Pending).collect();
                if pending.is_empty() {
                    return false;
                }
                let c = pending[rng.index(pending.len())];
                let tip = c + 1 == self.main.len();
                self.main[c].ci = match rng.below(if tip { 2 } else { 3 }) {
                    0 => Status::Success,
                    1 => Status::Failure,
                    _ => Status::Cancelled,
                };
                self.log.push(format!("ci c{c}: {:?}", self.main[c].ci));
            }
            3 | 4 => {
                if self.main.len() > 24 {
                    return false;
                }
                let tip = self.tip().version.clone();
                let version = match rng.below(2) {
                    0 => tip.clone().max(Version::new(0, tip.minor + 1, 0)),
                    _ => tip,
                };
                self.log.push(format!("a pull request merges as c{} ({version})", self.main.len()));
                self.commit(version);
            }
            5 => self.now += i64::try_from(rng.below(12 * 3600)).unwrap(),
            6 => {
                if self.runs.len() >= 8 {
                    return false;
                }
                self.dispatch();
            }
            7..=15 => {
                let active: Vec<usize> = (0..self.runs.len()).filter(|i| self.runs[*i].life == Life::Active).collect();
                if active.is_empty() {
                    return false;
                }
                // Half the time the newest run, so that an older one stalls while a newer one releases.
                let i = if rng.below(2) == 0 { active[active.len() - 1] } else { active[rng.index(active.len())] };
                return self.step(i);
            }
            16 => {
                let active: Vec<usize> = (0..self.runs.len()).filter(|i| self.runs[*i].life == Life::Active).collect();
                if active.is_empty() {
                    return false;
                }
                let i = active[rng.index(active.len())];
                if rng.below(2) == 0 {
                    self.log.push(format!("run {} {:?}: a job fails", self.runs[i].id, self.runs[i].phase));
                    self.runs[i].life = Life::Failed;
                    self.cleanup(i);
                } else {
                    self.log.push(format!("run {} {:?}: its runner dies", self.runs[i].id, self.runs[i].phase));
                    self.runs[i].life = Life::Dead;
                }
            }
            17 => {
                let failed: Vec<usize> = (0..self.runs.len())
                    .filter(|i| matches!(self.runs[*i].life, Life::Failed | Life::Dead) && self.runs[*i].reruns > 0)
                    .collect();
                if failed.is_empty() {
                    return false;
                }
                let r = &mut self.runs[failed[rng.index(failed.len())]];
                r.reruns -= 1;
                r.life = Life::Active;
                r.phase = r.phase.job_start();
                self.log.push(format!("a person re-runs run {}'s failed job ({:?})", r.id, r.phase));
            }
            _ => {
                if self.bump.is_none() {
                    return false;
                }
                self.merge_bump();
            }
        }
        true
    }

    /// Hostile but fair: main stays red, nothing merges but the bump, nobody re-runs by hand; the machinery's steps
    /// succeed and dispatches happen. True once the lock is free and main is above every tag.
    fn drain(&mut self) -> bool {
        let mut dispatches = 0;
        for _ in 0..2000 {
            for c in &mut self.main {
                if c.ci == Status::Pending {
                    c.ci = Status::Failure;
                }
            }
            if self.goal() {
                return true;
            }
            if let Some(i) = self.runs.iter().position(|r| r.life == Life::Active) {
                assert!(self.step(i), "a run waits on a tip that isn't pending\n{}", self.trace());
            } else if self.bump.is_some() {
                self.merge_bump();
            } else if dispatches < 20 {
                dispatches += 1;
                self.dispatch();
            } else {
                return false;
            }
            self.check();
        }
        false
    }
}

/// Runs `seeds` random sequences of up to `events` events each, then drains each. Returns how many sequences tagged
/// two versions or more before the drain, and the events that happened.
fn explore(seeds: u64, events: u64) -> (usize, usize) {
    let (mut twice, mut steps) = (0, 0);
    for seed in 0..seeds {
        let mut rng = Rng::new(seed);
        let mut world = World::new();
        for _ in 0..rng.below(events) {
            if world.event(&mut rng) {
                steps += 1;
            }
            world.check();
        }
        twice += usize::from(world.tags.len() >= 2);
        assert!(world.drain(), "seed {seed}: the lock is never freed, or main stays at a released version\n{}", world.trace());
    }
    (twice, steps)
}

#[test]
fn random_sequences_keep_every_invariant_and_free_the_lock() {
    let (twice, steps) = explore(20_000, 200);
    // The sequences reach a second release, where most of the invariants bite.
    assert!(twice > 5000 && steps > 900_000, "{twice} sequences tagged twice, {steps} events");
}

#[test]
fn a_release_goes_out_and_main_moves_past_it() {
    let mut w = World::new();
    w.dispatch();
    while w.runs[0].life == Life::Active {
        assert!(w.step(0));
        w.check();
    }
    assert_eq!(w.tags, [(Version::new(0, 4, 0), 0)]);
    assert!(w.lock.is_some(), "held until main is past the release");
    w.merge_bump();
    assert_eq!(w.tip().version, Version::new(0, 4, 1));
    assert!(w.drain());
}

/// The model's counterexample 2 (F6): a run that picked before a newer release locks after it, and must not tag below it.
#[test]
fn a_stale_pick_is_refused_under_the_lock() {
    let mut w = World::new();
    w.dispatch();
    assert!(w.step(0) && w.step(0));
    assert_eq!(w.runs[0].phase, Phase::Lock, "picked c0, not locked yet");
    w.commit(Version::new(0, 5, 0));
    w.main[1].ci = Status::Success;
    w.dispatch();
    while w.runs[1].life == Life::Active {
        assert!(w.step(1));
        w.check();
    }
    assert_eq!(w.tags, [(Version::new(0, 5, 0), 1)]);
    w.merge_bump();
    w.dispatch();
    assert!(w.step(2), "a dispatch deletes the finished release's lock");
    assert!(w.lock.is_none());
    while w.runs[0].life == Life::Active {
        assert!(w.step(0));
        w.check();
    }
    assert_eq!(w.tags, [(Version::new(0, 5, 0), 1)], "v0.4.0 is never tagged after v0.5.0");
    assert!(w.lock.is_none(), "the refused run deleted its own lock");
}
