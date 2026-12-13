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
cargo install --locked --git https://github.com/kaeawc/release-plan
```

## Use

```bash
release-plan push --before "$BEFORE" >> "$GITHUB_OUTPUT"    # a push to main
release-plan tag "$TAG" >> "$GITHUB_OUTPUT"                 # a pushed tag
release-plan pr --branch "$HEAD_REF" --base "$BASE" --build-path ci/Dockerfile --build-path scripts/release/
release-plan check desktop/Cargo.toml                       # do all the versions agree?
```

The version is `workspace.package.version` in the root `Cargo.toml`, or `package.version`.

| Event | `release` | `dry-run` | `skip` |
| --- | --- | --- | --- |
| Push | The version went up and has no tag | | It didn't change, or its tag exists |
| Tag | The tag is the version | | |
| Pull request | | Its branch starts with `release/`, or it changes a `--build-path` | Anything else |

`check` compares the exact versions the workspace pins its own crates to, and any other manifests you name.

## Exit codes

| Code | Meaning |
| --- | --- |
| 0 | Decided, or the versions agree |
| 1 | `check`: the versions disagree |
| 2 | Can't decide: a tag that isn't the version, a version that went down, a shallow clone |

A push needs every tag, or a version that is already out would look new. `release-plan` refuses a shallow clone;
in `actions/checkout`, set `fetch-depth: 0`.

## Limits

- It decides and publishes nothing.

## License

MIT or Apache-2.0, at your option.
