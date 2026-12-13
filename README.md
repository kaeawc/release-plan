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
cargo binstall release-plan                                              # a prebuilt binary
cargo install --locked --git https://github.com/kaeawc/release-plan      # from source
```

Or take `release-plan-<target>-v<version>.tar.gz` from the [releases](https://github.com/kaeawc/release-plan/releases):
Linux (x86-64 and ARM, static) and macOS (Apple silicon), each with a `.sha256`.

## Use

```bash
release-plan push --before "$BEFORE" >> "$GITHUB_OUTPUT"    # a push to main
release-plan tag "$TAG" >> "$GITHUB_OUTPUT"                 # a pushed tag
release-plan pr --branch "$HEAD_REF" --base "$BASE" --build-path ci/Dockerfile --build-path scripts/release/
release-plan push --before "$BEFORE" --changelog CHANGELOG.md   # refuse a release the changelog doesn't cover
release-plan check desktop/Cargo.toml                       # do all the versions agree?
```

The version is `workspace.package.version` in the root `Cargo.toml`, or `package.version`.

| Event | `release` | `dry-run` | `skip` |
| --- | --- | --- | --- |
| Push | The version went up and has no tag | | It didn't change, or its tag exists |
| Tag | The tag is the version | | |
| Pull request | | Its branch starts with `release/`, or it changes a `--build-path` | Anything else |

`tag`, `push` and `pr` take `--changelog <PATH>`, relative to `--root`. A `release`, or a pull request on a release
branch, then needs an entry for the version: a `## ` heading for exactly that version (`## [1.2.0] - 2026-12-12`,
`## 1.2.0`, `## v1.2.0`; `1.2.0-rc.1` is another version, `## [Unreleased]` is none) with a line under it that isn't
blank, a deeper heading or a link definition. A `skip`, or a `dry-run` only because of a `--build-path`, needs none, but
the file must still be readable. It isn't part of `check`, which runs on every pull request, including before a
version's first release.

`check` compares the exact versions the workspace pins its own crates to, and any other manifests you name.

## Exit codes

| Code | Meaning |
| --- | --- |
| 0 | Decided, or the versions agree |
| 1 | `check`: the versions disagree |
| 2 | Can't decide: a tag that isn't the version, a version that went down, a shallow clone, a `--changelog` with no entry for the version or that can't be read |

A push needs every tag, or a version that is already out would look new. `release-plan` refuses a shallow clone;
in `actions/checkout`, set `fetch-depth: 0`.

## Limits

- It decides and publishes nothing.

## License

MIT or Apache-2.0, at your option.
