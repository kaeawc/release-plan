//! A model of releasing from green (tinkworks/rust-build#255, its fixes F1 to F6), driven through random sequences with
//! `pick`, `lock` and `bump::next_version` making every decision the workflow would.
//!
//! The world: `main` is a list of squash commits, each with its own CI run that is pending until it passes, fails or
//! (when it isn't the tip) is cancelled. Pull requests merge, some raising the version. Release runs are dispatched; a
//! run asks `lock`, then `pick`, takes the lock, checks C again under it with `pick`, builds, tags, publishes and opens
//! the bump pull request. Every job after the one that takes the lock asks `lock` first, and goes on only when it
//! answers `continue` for a lock that is there: the model never checks the owner itself, so a `lock` that lets another
//! run through breaks the invariants below. The tag is annotated with the run that made it, and that is the only way a
//! run, or `lock`, knows who tagged: pushing the tag and the tag job passing are two steps, and a job can fail or its
//! runner die between them. Any job can fail (its cleanup deletes the run's own lock only when `lock` would tell another
//! run to), its runner can die (no cleanup), and a person can re-run a failed job. Bump pull requests, one a release and
//! several open at once, merge in any order and at any time, written against `main` as it is then: its version from
//! `bump::next_version`, its files from `bump::manifest` and `bump::readme`. A person can close one unmerged. Not
//! modeled: changelog fragments, the pin child, more than one CI workflow.
//!
//! After every step: a release's C is the newest commit whose own CI passed, and the tip had finished; every tag is on a
//! commit whose own CI passed; only the lock's owner tags, publishes or bumps, and only one run is past the lock with
//! `lock`'s leave; no run comes to tag a version that has a tag, none is published by two runs, and tags only rise;
//! main's version and README pins never go down, main is above every release whose bump merged, and every bump passes
//! `scope`. After each sequence, in a hostile world (main stays red, no merges, no re-runs by hand) where the release
//! machinery itself is fair (its steps succeed, and dispatches happen), the lock is released, main is above every tag,
//! and every tag is published.

use semver::Version;

use crate::lock::{self, Action, Owner, RunStatus};
use crate::pick::{self, Commit, Limits, Mode, Status};
use crate::scope::{self, Change};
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
    /// `lock` let it go on at its last step past the lock.
    cleared: bool,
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
    /// The README's pin.
    pin: Version,
    ci: Status,
}

#[derive(Debug, Default)]
struct World {
    main: Vec<MainCommit>,
    now: i64,
    runs: Vec<Run>,
    lock: Option<Lock>,
    /// Each tag: its version, the commit it is on, and the run its annotation names.
    tags: Vec<(Version, usize, u64)>,
    /// The open bump pull requests: the releases they follow.
    bumps: Vec<Version>,
    bumped: Vec<Version>,
    /// Each version published, and the run that did.
    published: Vec<(Version, u64)>,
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
        let pin = self.main.last().map_or(Version::new(0, 3, 0), |c| c.pin.clone());
        self.commit_pinned(version, pin);
    }

    fn commit_pinned(&mut self, version: Version, pin: Version) {
        let sha = format!("{:040x}", self.main.len() + 1);
        self.main.push(MainCommit { sha, time: self.now, version, pin, ci: Status::Pending });
    }

    /// Makes run `i` active again, from `phase`.
    fn activate(&mut self, i: usize, phase: Phase) {
        self.runs[i].life = Life::Active;
        self.runs[i].phase = phase;
        self.runs[i].cleared = false;
    }

    fn tip(&self) -> &MainCommit {
        self.main.last().unwrap()
    }

    fn highest(&self) -> Option<Version> {
        self.tags.iter().map(|(v, _, _)| v.clone()).max()
    }

    /// The commit `version`'s tag is on, and the run it names.
    fn tag_of(&self, version: &Version) -> Option<(usize, u64)> {
        self.tags.iter().find(|(v, _, _)| v == version).map(|(_, at, run)| (*at, *run))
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
            return lock::Facts { run, owner: Owner::Nobody, status: None, tag: None, main_past: None };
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
            tag: Some(self.tag_fact(held)),
            main_past: Some(self.tip().version > *held),
        }
    }

    /// `version`'s tag as `lock` is told it. A hand-made tag names run 0, which no release run has.
    fn tag_fact(&self, version: &Version) -> lock::Tag {
        match self.tag_of(version) {
            None => lock::Tag::Missing,
            Some((_, 0)) => lock::Tag::Unnamed,
            Some((_, run)) => lock::Tag::Run(run),
        }
    }

    /// A job's cleanup: the run's own lock goes only when `lock` would tell another run to delete it. A tag that names
    /// this run keeps it, main past the version or not: the run may have pushed the tag and failed before its job passed,
    /// and its release isn't out until a re-run finishes it.
    fn cleanup(&mut self, i: usize) {
        let r = &self.runs[i];
        if let (true, Some(l)) = (r.phase.after_lock(), self.lock)
            && l.owner == r.id
        {
            let held = &self.main[l.c].version;
            if lock::cleanup_deletes(r.id, Some(self.tag_fact(held)), Some(self.tip().version > *held)).unwrap() {
                self.lock = None;
            }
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
        if r.phase.after_lock() {
            // The job asks `lock` with its own run id: `continue` for a lock that is there is its leave to go on.
            let facts = self.lock_facts(r.id);
            let answer = lock::decide(&facts).unwrap();
            let go = answer.action == Action::Continue && facts.owner != Owner::Nobody;
            self.runs[i].cleared = go;
            if !go {
                self.log.push(format!("run {} stops: lock says {} ({})", r.id, answer.action, answer.why));
                self.runs[i].life = Life::Done;
                set(self, Phase::Over);
                return true;
            }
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
                        self.activate(o, phase);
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
                        let c = self.main.iter().position(|m| Some(&m.sha) == pick.c.as_ref()).unwrap();
                        assert_ne!(self.tip().ci, Status::Pending, "PICK_WAITS: c{c} while the tip may still pass\n{}", self.trace());
                        let newer_green = self.main[c + 1..].iter().any(|m| m.ci == Status::Success);
                        assert!(!newer_green, "PICK_NEWEST: c{c} has a newer green commit\n{}", self.trace());
                        self.runs[i].c = Some(c);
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
                // A tag at C that names this run, which held the lock already, is done; otherwise C's line alone, picked
                // again against the tags as they are now. A tag that names another run is another release's.
                let ok = if r.resumed && self.tag_of(&self.main[c].version) == Some((c, r.id)) {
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
                // Two steps: the push, then the job passing. Between them the job can fail or its runner die, and its
                // re-run finds the tag that names its run.
                match self.tag_of(&version) {
                    Some((at, run)) if at == c && run == r.id => {
                        self.log.push(format!("run {}'s tag job passes", r.id));
                        set(self, Phase::Publish);
                    }
                    // The check under the lock refuses a version that has a tag, so no run gets here with another's.
                    Some((at, run)) => panic!(
                        "TAG_ONCE: run {} would tag v{version} at c{c}, tagged at c{at} by run {run} already\n{}",
                        r.id,
                        self.trace()
                    ),
                    None => {
                        self.effect(i, "tags");
                        assert_eq!(self.main[c].ci, Status::Success, "TAG_GREEN\n{}", self.trace());
                        self.tags.push((version.clone(), c, r.id));
                        self.log.push(format!("run {} tags v{version} at c{c}", r.id));
                    }
                }
            }
            Phase::Publish => {
                self.effect(i, "publishes");
                let version = self.main[r.c.unwrap()].version.clone();
                if !self.published.contains(&(version.clone(), r.id)) {
                    self.published.push((version, r.id));
                }
                set(self, Phase::Bump);
            }
            Phase::Bump => {
                self.effect(i, "bumps");
                // Written again, it is the same pull request.
                let released = self.main[r.c.unwrap()].version.clone();
                if !self.bumps.contains(&released) {
                    self.bumps.push(released);
                }
                self.runs[i].life = Life::Done;
                set(self, Phase::Over);
            }
            Phase::Over => unreachable!(),
        }
        true
    }

    /// Bump pull request `k` merges, written against `main` as it is now, and its diff has to pass `scope`.
    fn merge_bump(&mut self, k: usize) {
        let released = self.bumps.remove(k);
        let tip = self.tip().clone();
        let next = bump::next_version(&tip.version, &released).unwrap();
        let manifest = |v: &Version| format!("[package]\nname = \"my-tool\"\nversion = \"{v}\"\n");
        let readme = |v: &Version| format!("# my-tool\n\n    cargo install my-tool@{v}\n");
        let files = [
            ("Cargo.toml", manifest(&tip.version), bump::manifest(&manifest(&tip.version), &next).unwrap()),
            ("README.md", readme(&tip.pin), bump::readme(&readme(&tip.pin), "my-tool", &released).unwrap()),
        ];
        let changes: Vec<Change> = files
            .iter()
            .filter(|(_, old, new)| old != new)
            .map(|(path, old, new)| Change {
                status: 'M',
                path: (*path).into(),
                old_mode: "100644".into(),
                new_mode: "100644".into(),
                old: old.clone(),
                new: new.clone(),
            })
            .collect();
        if !changes.is_empty() {
            let why = scope::why_not(&changes, Some("my-tool"), None);
            assert_eq!(why, None, "BUMP_SCOPE: the bump after v{released}\n{}", self.trace());
        }
        let pin = files[1].2.rsplit('@').next().unwrap().trim();
        let pin = Version::parse(pin).unwrap();
        self.log.push(format!("bump after v{released} merges: main is {next}, its pins {pin}"));
        self.commit_pinned(next, pin);
        self.bumped.push(released);
    }

    fn check(&self) {
        let versions: Vec<&Version> = self.tags.iter().map(|(v, _, _)| v).collect();
        assert!(versions.windows(2).all(|w| w[0] < w[1]), "TAG_ORDER: {versions:?}\n{}", self.trace());
        for (v, c, _) in &self.tags {
            assert_eq!(self.main[*c].ci, Status::Success, "TAG_GREEN: v{v}\n{}", self.trace());
        }
        assert!(self.main.windows(2).all(|w| w[0].version <= w[1].version), "MAIN_MONOTONE\n{}", self.trace());
        assert!(self.main.windows(2).all(|w| w[0].pin <= w[1].pin), "PIN_MONOTONE\n{}", self.trace());
        for v in &self.bumped {
            assert!(self.tip().version > *v, "MAIN_ABOVE_RELEASED: v{v}\n{}", self.trace());
        }
        for (n, (v, run)) in self.published.iter().enumerate() {
            let twice = self.published[..n].iter().any(|(w, other)| w == v && other != run);
            assert!(!twice, "PUBLISH_ONCE: v{v} by a second run, {run}\n{}", self.trace());
        }
        // Only `lock`'s answer decides who is past it, so this is what fails if it lets a second run through.
        let past_lock = self.runs.iter().filter(|r| r.life == Life::Active && r.phase.after_lock() && r.cleared);
        assert!(past_lock.count() <= 1, "ONE_RELEASE\n{}", self.trace());
    }

    /// The lock is free, main is above every tag, and every tag is published: a tagged release is never left behind.
    fn goal(&self) -> bool {
        self.lock.is_none() && self.tags.iter().all(|(v, _, _)| *v < self.tip().version && self.published.iter().any(|(p, _)| p == v))
    }

    fn trace(&self) -> String {
        self.log.join("\n")
    }

    fn dispatch(&mut self) {
        let id = self.runs.len() as u64 + 1;
        self.log.push(format!("dispatch run {id}"));
        self.runs.push(Run { id, phase: Phase::Start, life: Life::Active, c: None, resumed: false, reruns: 1, cleared: false });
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
                let i = failed[rng.index(failed.len())];
                self.runs[i].reruns -= 1;
                self.activate(i, self.runs[i].phase.job_start());
                self.log.push(format!("a person re-runs run {}'s failed job ({:?})", self.runs[i].id, self.runs[i].phase));
            }
            18 => {
                if self.bumps.is_empty() {
                    return false;
                }
                self.merge_bump(rng.index(self.bumps.len()));
            }
            _ => {
                // Now and then a person closes a bump pull request without merging it.
                if self.bumps.is_empty() || rng.below(3) != 0 {
                    return false;
                }
                let released = self.bumps.remove(rng.index(self.bumps.len()));
                self.log.push(format!("the bump after v{released} is closed unmerged"));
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
            } else if !self.bumps.is_empty() {
                self.merge_bump(0);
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
        assert!(
            world.drain(),
            "seed {seed}: the lock is never freed, main stays at a released version, or a tag is never published\n{}",
            world.trace()
        );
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
    assert_eq!(w.tags, [(Version::new(0, 4, 0), 0, 1)]);
    assert!(w.lock.is_some(), "held until main is past the release");
    w.merge_bump(0);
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
    assert_eq!(w.tags, [(Version::new(0, 5, 0), 1, 2)]);
    w.merge_bump(0);
    w.dispatch();
    assert!(w.step(2), "a dispatch deletes the finished release's lock");
    assert!(w.lock.is_none());
    while w.runs[0].life == Life::Active {
        assert!(w.step(0));
        w.check();
    }
    assert_eq!(w.tags, [(Version::new(0, 5, 0), 1, 2)], "v0.4.0 is never tagged after v0.5.0");
    assert!(w.lock.is_none(), "the refused run deleted its own lock");
}

/// Found by the model once it counted publishes: a run that locked a C another run released meanwhile, and died in
/// its check. C's tag names the other run, so it is never taken for the dead run's own: with main past it, the next
/// dispatch deletes the lock; re-run by hand, the dead run refuses under the lock and publishes nothing.
#[test]
fn a_tag_another_run_made_is_not_taken_for_ours() {
    let stale = || {
        let mut w = World::new();
        w.dispatch();
        assert!(w.step(0) && w.step(0));
        assert_eq!(w.runs[0].phase, Phase::Lock, "picked c0, not locked yet");
        w.dispatch();
        while w.runs[1].life == Life::Active {
            assert!(w.step(1));
            w.check();
        }
        assert_eq!(w.tags, [(Version::new(0, 4, 0), 0, 2)]);
        w.merge_bump(0);
        w.main[1].ci = Status::Failure;
        w.dispatch();
        assert!(w.step(2), "a dispatch deletes the finished release's lock");
        assert!(w.lock.is_none());
        assert!(w.step(0) && w.lock.is_some_and(|l| l.owner == 1), "run 1 locks c0, released by run 2");
        w.runs[0].life = Life::Dead;
        w
    };
    let mut w = stale();
    w.dispatch();
    assert!(w.step(3));
    assert_eq!(w.runs[0].life, Life::Dead, "not re-run: the tag names run 2");
    assert!(w.lock.is_none(), "deleted: main is past v0.4.0");

    let mut w = stale();
    w.runs[0].life = Life::Failed;
    w.activate(0, Phase::Start);
    while w.runs[0].life == Life::Active {
        assert!(w.step(0));
        w.check();
    }
    assert_eq!(w.published, [(Version::new(0, 4, 0), 2)], "published once, by the run that tagged it");
    assert!(w.lock.is_none(), "the refused run deleted its own lock: main is past v0.4.0");
}

/// Runs `i` until it has pushed its tag, its tag job not passed yet.
fn up_to_the_tag_push(w: &mut World, i: usize) {
    while w.tags.is_empty() {
        assert!(w.step(i));
        w.check();
    }
    assert_eq!(w.runs[i].phase, Phase::Tag, "pushed, the job not passed");
}

/// Finishes the release once `lock` re-runs the owner, then checks it went out once and main moved past it.
fn finish(w: &mut World) {
    let id = w.runs.len();
    w.dispatch();
    assert!(w.step(id));
    assert_eq!(w.runs[0].life, Life::Active, "rerun-failed: the tag names run 1\n{}", w.trace());
    while w.runs[0].life == Life::Active {
        assert!(w.step(0));
        w.check();
    }
    assert_eq!(w.published, [(Version::new(0, 4, 0), 1)]);
    assert_eq!(w.bumps, [Version::new(0, 4, 0)]);
    assert!(w.drain(), "{}", w.trace());
    assert_eq!(w.tip().version, Version::new(0, 4, 1));
}

/// The tag job pushes the tag and fails before it passes (tinkworks/release-plan#49). Its cleanup keeps the lock: the
/// tag is there and main isn't past it. Deleted, v0.4.0 would stay tagged, never published or bumped, and every later
/// dispatch would refuse it as not above the highest tag.
#[test]
fn a_tag_job_that_fails_after_its_push_keeps_the_lock() {
    let mut w = World::new();
    w.dispatch();
    up_to_the_tag_push(&mut w, 0);
    w.runs[0].life = Life::Failed;
    w.cleanup(0);
    assert!(w.lock.is_some_and(|l| l.owner == 1), "kept: v0.4.0 is tagged and main isn't past it");
    finish(&mut w);
}

/// The tag job's runner dies after the push (tinkworks/release-plan#49): its re-run finds the tag that names its run,
/// and goes on instead of tagging again.
#[test]
fn a_tag_job_whose_runner_dies_after_its_push_finishes_on_a_rerun() {
    let mut w = World::new();
    w.dispatch();
    up_to_the_tag_push(&mut w, 0);
    w.runs[0].life = Life::Dead;
    finish(&mut w);
}

/// The publish job fails after the tag job passed, and meanwhile a pull request raised main past the version
/// (tinkworks/release-plan#49 review). Main being past isn't the release being out: the tag names the run, so its
/// cleanup keeps the lock, as `lock` would, and the next dispatch re-runs it. Deleted, v0.4.0 would stay tagged and never
/// published, and the next dispatch would release v0.5.0.
#[test]
fn a_tagged_release_whose_publish_fails_after_main_moved_on_keeps_the_lock() {
    let mut w = World::new();
    w.dispatch();
    up_to_the_tag_push(&mut w, 0);
    assert!(w.step(0));
    assert_eq!(w.runs[0].phase, Phase::Publish, "the tag job passed");
    w.commit(Version::new(0, 5, 0));
    w.runs[0].life = Life::Failed;
    w.cleanup(0);
    assert!(w.lock.is_some_and(|l| l.owner == 1), "kept: the tag names run 1, and v0.4.0 isn't published");
    w.dispatch();
    assert!(w.step(1));
    assert_eq!(w.runs[0].life, Life::Active, "rerun-failed: the tag names run 1\n{}", w.trace());
    while w.runs[0].life == Life::Active {
        assert!(w.step(0));
        w.check();
    }
    assert_eq!(w.published, [(Version::new(0, 4, 0), 1)]);
    assert!(w.drain(), "{}", w.trace());
}

/// A tag made by hand at the lock's C names no run: the owner's cleanup keeps the lock, main past it or not, and a
/// dispatch refuses rather than deleting it. A person finishes that release.
#[test]
fn a_hand_made_tag_keeps_the_lock_for_a_person() {
    for past in [false, true] {
        let mut w = World::new();
        w.dispatch();
        while w.runs[0].phase != Phase::Build {
            assert!(w.step(0));
        }
        w.tags.push((Version::new(0, 4, 0), 0, 0));
        if past {
            w.commit(Version::new(0, 5, 0));
        }
        w.runs[0].life = Life::Failed;
        w.cleanup(0);
        assert!(w.lock.is_some_and(|l| l.owner == 1), "kept: the tag names no run (past {past})");
        w.dispatch();
        assert!(w.step(1));
        assert_eq!(w.runs[1].life, Life::Done, "refused");
        assert_eq!(w.runs[0].life, Life::Failed, "not re-run");
        assert!(w.lock.is_some_and(|l| l.owner == 1), "not deleted (past {past})");
    }
}

/// Two bump pull requests open at once, the older release's merging last: README pins don't go down
/// (tinkworks/release-plan#48).
#[test]
fn an_older_bump_merging_last_keeps_the_newer_pins() {
    let mut w = World::new();
    let release = |w: &mut World, i: usize| {
        while w.runs[i].life == Life::Active {
            assert!(w.step(i));
            w.check();
        }
    };
    w.dispatch();
    release(&mut w, 0);
    w.commit(Version::new(0, 5, 0));
    w.main[1].ci = Status::Success;
    w.dispatch();
    release(&mut w, 1);
    assert_eq!(w.tags, [(Version::new(0, 4, 0), 0, 1), (Version::new(0, 5, 0), 1, 2)]);
    assert_eq!(w.bumps, [Version::new(0, 4, 0), Version::new(0, 5, 0)]);
    w.merge_bump(1);
    w.check();
    w.merge_bump(0);
    w.check();
    assert_eq!((w.tip().version.clone(), w.tip().pin.clone()), (Version::new(0, 5, 1), Version::new(0, 5, 0)));
}
