# release-plan

Decides what a push, tag or pull request would release, before anything builds.

## Map

- `src/decide.rs`: the decision, from an event to `release`, `dry-run` or `skip`. No git, files or clock.
- `src/changelog.rs`: whether a changelog has an entry for a version. No files.
- `src/manifest.rs`: versions in `Cargo.toml`.
- `src/main.rs`: commands; gathers the facts from git.

A wrong release can't be fixed forward. If a fact is missing, exit 2 and say which; never guess. Every rule in
`decide` has a test for the case on each side of it.

## Rules

- Work on a branch and open a pull request. Never push to `main`.
- A check answers in under a second. Work grows with the change or the named target, never with the
  size of the repository.
- Never report success for work that didn't happen: no match, no input or an unreadable file is an
  error with its own exit code.
- A new dependency needs a reason: `default-features = false`, only the features used, one version
  of every crate (`deny.toml`).
- No `unsafe`.
- Unit tests live in the module. `tests/cli.rs` runs the built binary. Tests write only under
  `CARGO_TARGET_TMPDIR`.
- A number in the README names the machine, the date and the command that reproduces it.

## Validate

```bash
cargo fmt --check && cargo lint && cargo t
```

CI also runs `cargo deny`, `lock-rules`, `repo-rules` (its rules are in `repo-rules.toml`), `cargo shear`,
actionlint, zizmor, shellcheck and typos. `ci` is the one check to require.

## Releasing

Merging a version change publishes it. Do it without asking once the version is ready and has proven its value:
[RELEASING.md](RELEASING.md), which is the same in every tool, says what that takes.

## Main is red

The run summary lists the merges it covers. Run the failed test alone at a commit in that range
until you find the one that broke it, then fix forward:

```bash
gh workflow run ci.yml -f job=rust -f ref=<full sha> -f test='test(=name)'
```

With [one-unit](https://github.com/kaeawc/one-unit) installed, one local command finds it, about 3 s a commit:

```bash
one-unit test release-plan::cli <name> --range <last green sha>..origin/main
```

## Next

rust-build's Release workflow runs the pinned release (its `scripts/release/plan.sh`). Left:

1. Take over the `plan` step of the release workflow every tool shares. That step releases any version without a tag,
   while `push` skips a version that the push didn't raise. The owner settles which is right first.
