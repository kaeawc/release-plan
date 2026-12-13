# release-plan

Decides what a push, tag or pull request would release, before anything builds.

```console
$ release-plan push --before HEAD^
mode=release
why=the version went from 1.0.0 to 1.1.0
version=1.1.0
tag=v1.1.0
prerelease=false
```

## Install

```bash
cargo binstall release-plan            # a prebuilt binary
cargo install --locked release-plan    # from source
```

Or unpack `release-plan-<target>-v<version>.tar.gz` from the [releases](https://github.com/tinkworks/release-plan/releases):
Linux (x86-64 and ARM, static) and macOS (Apple silicon), each with a `.sha256`.

## Use

```bash
release-plan push --before "$BEFORE" >> "$GITHUB_OUTPUT"    # a push to main
release-plan tag "$TAG" >> "$GITHUB_OUTPUT"                 # a pushed tag
release-plan pr --branch "$HEAD_REF" --base HEAD^1 --build-path ci/Dockerfile --build-path scripts/release/
release-plan manual >> "$GITHUB_OUTPUT"                     # a workflow_dispatch run
release-plan push --before "$BEFORE" --changelog CHANGELOG.md   # refuse a release the changelog doesn't cover
release-plan check desktop/Cargo.toml                       # do all the versions agree?
```

The version is `workspace.package.version` in the root `Cargo.toml`, or `package.version`.

| Event | `release` | `dry-run` | `skip` |
| --- | --- | --- | --- |
| Push | The version went up, or with `--untagged` stayed the same, and has no tag | | Its tag exists, or without `--untagged` it didn't change |
| Tag | The tag is the version | | |
| Pull request | | Merging it would release, its branch starts with `release/`, or it changes a `--build-path` | Anything else |
| Manual run | | Always | |

A push releases a version only when it raised it. If that release failed, rerun the failed run: the next push skips the
version, and its `why` says that this clone has no tag for it. So does a pull request's that keeps that version, unless
the clone is shallow.

If your workflow releases any version that has no tag, whichever push raised it, pass `--untagged` to both `push` and
`pr`. Then a release that failed goes out with the next push, and a version that was there before the workflow with the
first one. A version without a tag below the highest one that has one is an error, so this isn't for a branch that
maintains an old version. Pass it only where:

- a version can safely be published again: one whose release failed after some of its crates went out has no tag either.
- every tag is there, not only every commit. A clone made without tags would release the same version on every push.
- `pr` runs on the merge commit, with `--base HEAD^1`. On the branch itself, one that fell behind has a version that main
  has left.

A pull request is compared with its merge base with `--base`, not the base's tip, and asks what the push to main would
decide once it is merged: a version that went up and has no tag rehearses, whatever the branch is called, and one that
went down to a version with no tag is an error now, before the merge.

In GitHub Actions, pass `--base HEAD^1`: `actions/checkout` checks out the pull request merged into main, and its first
parent is the main it was merged into. Don't pass `github.event.pull_request.base.sha`. It can be older, and then what
main gained since counts as the pull request's. If you check out the branch itself, pass `origin/main`.

A `--build-path` is a whole file, or a directory when it ends in `/`. It starts at the top of the repository, like
`.github/workflows/release.yml`, even when `--root` is below it. One that matches nothing in the checkout or in `--base`
is an error, so a typo can't hide a change. When a pull request removes a build path, update the workflow in it too.

`tag`, `push` and `pr` take `--changelog <PATH>`, relative to `--root`. A `release`, or a pull request that would
release or is on a release branch, then needs an entry for the version: a heading of any level for exactly that
version (`## [1.2.0] - 2026-12-12`, `# 1.2.0`, `### v1.2.0`; `1.2.0-rc.1` is another version, `## [Unreleased]` is none)
with something under it before the next release's heading or a heading with fewer `#`. Only the package's own name may
come first (`## mdBook 0.5.4`). Blank lines, other headings, link definitions, HTML comments and `---` aren't
something. A `skip`, or a `dry-run` only because of a `--build-path`, needs none, but the file must still be readable.
It isn't part of `check`, which runs on every pull request, including before a version's first release.

`check` compares the exact versions the workspace pins its own crates to (`[workspace.dependencies]` with a `path` and a
`version`), and any other manifests you name. With neither, there is nothing to check, and that is an error.

## Exit codes

| Code | Meaning |
| --- | --- |
| 0 | Decided, or the versions agree |
| 1 | `check`: the versions disagree |
| 2 | Can't decide: a tag that isn't the version, a version that went down, with `--untagged` one below a version that is out, an earlier `Cargo.toml` that can't be read (unless the version now is already tagged), no merge base for `pr`, a `--build-path` that matches nothing, a shallow clone, a `--changelog` with no entry for the version or that can't be read, a `check` with nothing to compare |

A push needs every tag, or a version that is already out would look new. `release-plan` refuses a shallow clone;
in `actions/checkout`, set `fetch-depth: 0`. A pull request needs them only if its version differs from its merge
base's, or with `--untagged`; otherwise `fetch-depth: 2` is enough for `--base HEAD^1`.

## Library

```toml
release-plan = { version = "0.3", default-features = false }
```

`decide` takes the facts and returns the mode and the reason, and `manifest::version` reads a `Cargo.toml`'s text.
Neither runs git nor reads files: gathering the facts is the caller's. Without the default features it needs only
`semver` and `toml`. [The docs](https://docs.rs/release-plan) have an example.

A manifest can be a stranger's: one over 1 MiB, with values nested more than 32 deep or with a version of more than 255
bytes is an error, for the command too. The TOML parser alone can run out of stack on 2 KB, which ends the process.

## Limits

- It decides and publishes nothing.

## License

MIT or Apache-2.0, at your option.
