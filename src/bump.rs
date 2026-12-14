//! The bump pull request after a release: the version `main` moves to, and that version written into `Cargo.toml`,
//! `Cargo.lock` and the README's pins. No git, no files.
//!
//! Versions are read from the parsed TOML. The text is edited only on the version's own line, and every edit is then
//! checked as [`crate::scope`] checks a bump pull request: what it can't write as a bump is an error.

use semver::Version;
use toml::Value;

use crate::{Error, manifest, scope};

/// The version `main` moves to after `released` is out: the higher of `main`'s and the next patch of `released`, so a
/// version that `main` raised after the release is kept. It is never `released` or below it.
///
/// # Errors
///
/// When `released` isn't an X.Y.Z version, or its patch can't go up.
pub fn next_version(main: &Version, released: &Version) -> Result<Version, Error> {
    if !scope::is_release(&released.to_string()) {
        return Err(Error(format!("only X.Y.Z releases are bumped, not {released}: raise main's version by hand")));
    }
    let patch = released.patch.checked_add(1).ok_or_else(|| Error(format!("{released}'s patch can't go up")))?;
    Ok(main.clone().max(Version::new(released.major, released.minor, patch)))
}

/// Replaces a `key = "<value>"` line's value with `new`, keeping its quotes, spacing and comment. With `only`, only a
/// line whose value is exactly that.
fn set_value(line: &str, key: &str, only: Option<&str>, new: &str) -> Option<String> {
    let rest = line.trim_start().strip_prefix(key)?;
    let rest = rest.trim_start().strip_prefix('=')?.trim_start();
    let quote = rest.chars().next().filter(|c| *c == '"' || *c == '\'')?;
    let value_start = line.len() - rest.len() + 1;
    let value_len = line[value_start..].find(quote)?;
    let value = &line[value_start..value_start + value_len];
    if only.is_some_and(|only| only != value) {
        return None;
    }
    Some([&line[..value_start], new, &line[value_start + value_len..]].concat())
}

/// The name of a `[header]` line, with the spaces around its dots dropped; `None` for any other line.
fn header(line: &str) -> Option<String> {
    let inner = line.trim_start().strip_prefix('[')?;
    let inner = inner.strip_prefix('[').unwrap_or(inner);
    let name = &inner[..inner.find(']')?];
    Some(name.split('.').map(str::trim).collect::<Vec<_>>().join("."))
}

/// `Cargo.toml` with its version, `workspace.package.version` or `package.version`, set to `version`.
///
/// # Errors
///
/// When the manifest can't be read, its version isn't written as `version = "X.Y.Z"` on a line of its own in
/// `[workspace.package]` or `[package]`, or the result would be more than a bump.
pub fn manifest(text: &str, version: &Version) -> Result<String, Error> {
    let current = manifest::version(text)?;
    if current == *version {
        return Ok(text.to_owned());
    }
    let (current, new) = (current.to_string(), version.to_string());
    let mut table = None;
    let mut out = String::with_capacity(text.len() + 8);
    for line in text.split_inclusive('\n') {
        if let Some(name) = header(line) {
            table = Some(name);
        } else if matches!(table.as_deref(), Some("package" | "workspace.package"))
            && let Some(edited) = set_value(line, "version", Some(&current), &new)
        {
            out.push_str(&edited);
            continue;
        }
        out.push_str(line);
    }
    if manifest::version(&out).ok().as_ref() != Some(version) || !scope::manifest_ok(text, &out) {
        return Err(Error(format!("can't move Cargo.toml's version from {current} to {new} on its own line")));
    }
    Ok(out)
}

/// `Cargo.lock` with the version of `name`'s own entry (no `source`) set to `version`.
///
/// # Errors
///
/// When the lock file can't be read, has no one entry of `name`'s own, or the result would be more than a bump.
pub fn lockfile(text: &str, name: &str, version: &Version) -> Result<String, Error> {
    let own_version = |text: &str| -> Result<Option<String>, Error> {
        let mut lock = manifest::parse_at_most(text, scope::MAX_LOCK_BYTES)?;
        let entry = scope::own_entry(&mut lock, name).ok_or_else(|| Error(format!("Cargo.lock has no one entry of {name}'s own")))?;
        Ok(entry.as_ref().and_then(Value::as_str).map(str::to_owned))
    };
    let new = version.to_string();
    if own_version(text)?.as_deref() == Some(new.as_str()) {
        return Ok(text.to_owned());
    }
    // Each `[[package]]` entry, then its lines: edit the version line of the one with this name and no source.
    let mut out = String::with_capacity(text.len() + 8);
    let mut entry: Vec<&str> = Vec::new();
    let flush = |entry: &mut Vec<&str>, out: &mut String| {
        let own = entry.iter().any(|l| set_value(l, "name", Some(name), name).is_some())
            && !entry.iter().any(|l| l.trim_start().starts_with("source"));
        let mut done = false;
        for line in entry.drain(..) {
            match set_value(line, "version", None, &new).filter(|_| own && !done) {
                Some(edited) => {
                    out.push_str(&edited);
                    done = true;
                }
                None => out.push_str(line),
            }
        }
    };
    for line in text.split_inclusive('\n') {
        if header(line).is_some() {
            flush(&mut entry, &mut out);
        }
        entry.push(line);
    }
    flush(&mut entry, &mut out);
    if own_version(&out)?.as_deref() != Some(new.as_str()) || !scope::lock_ok(text, &out, name) {
        return Err(Error(format!("can't move {name}'s version in Cargo.lock to {new} on its own line")));
    }
    Ok(out)
}

/// The README with every `name@X.Y.Z` pin below `version`, the one just released, set to it. A pin that is already at
/// or above it stays: an older release's bump, written after a newer one's merged, never lowers one.
///
/// # Errors
///
/// When the result would be more than a bump, such as when `version` isn't X.Y.Z.
pub fn readme(text: &str, name: &str, version: &Version) -> Result<String, Error> {
    let mut out = String::with_capacity(text.len());
    let mut last = 0;
    for pin in scope::pins(text, name) {
        out.push_str(&text[last..pin.start]);
        let old = &text[pin.clone()];
        match Version::parse(old) {
            Ok(old) if old < *version => out.push_str(&version.to_string()),
            _ => out.push_str(old),
        }
        last = pin.end;
    }
    out.push_str(&text[last..]);
    if !scope::readme_ok(text, &out, name) {
        return Err(Error(format!("can't move the README's {name} pins up to {version}")));
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::scope::{Change, why_not};

    fn v(s: &str) -> Version {
        Version::parse(s).unwrap()
    }

    const MANIFEST: &str = "[package]\nname = \"my-tool\"\nversion = \"{}\"   # the version\nedition = \"2024\"\n\n[dependencies]\nclap = { version = \"4\" }\n";
    const LOCK: &str = "version = 4\n\n[[package]]\nname = \"clap\"\nversion = \"4.5.0\"\nsource = \"registry+https://github.com/rust-lang/crates.io-index\"\n\n[[package]]\nname = \"my-tool\"\nversion = \"{}\"\ndependencies = [\n \"clap\",\n]\n";

    #[test]
    fn the_next_version_keeps_a_raise_on_main() {
        assert_eq!(next_version(&v("0.4.0"), &v("0.4.0")).unwrap(), v("0.4.1"));
        assert_eq!(next_version(&v("0.5.0"), &v("0.4.0")).unwrap(), v("0.5.0"), "a pull request raised main after C");
        assert_eq!(next_version(&v("0.4.1"), &v("0.4.0")).unwrap(), v("0.4.1"));
        assert_eq!(next_version(&v("0.3.0"), &v("0.4.0")).unwrap(), v("0.4.1"));
        assert_eq!(next_version(&v("0.4.1-rc.1"), &v("0.4.0")).unwrap(), v("0.4.1"));
        for released in ["0.4.0-rc.1", "0.4.0+build"] {
            assert!(next_version(&v("0.4.0"), &v(released)).is_err(), "{released}");
        }
        assert!(next_version(&v("0.4.0"), &Version::new(0, 4, u64::MAX)).is_err());
    }

    #[test]
    fn a_manifest_moves_only_its_version_line() {
        let old = MANIFEST.replace("{}", "0.4.0");
        assert_eq!(manifest(&old, &v("0.4.1")).unwrap(), MANIFEST.replace("{}", "0.4.1"));
        assert_eq!(manifest(&old, &v("0.4.0")).unwrap(), old, "already there");
        let workspace = "[workspace]\nmembers = [\".\"]\n[ workspace . package ]\nversion = '0.4.0'\n[package]\nname = \"a\"\nversion.workspace = true\n";
        assert_eq!(manifest(workspace, &v("1.0.0")).unwrap(), workspace.replace("'0.4.0'", "'1.0.0'"));
        // Both written out and equal: both move.
        let both = "[workspace.package]\nversion = \"0.4.0\"\n[package]\nname = \"a\"\nversion = \"0.4.0\"\n";
        assert_eq!(manifest(both, &v("0.4.1")).unwrap(), both.replace("0.4.0", "0.4.1"));
    }

    #[test]
    fn a_version_that_isnt_on_a_line_of_its_own_is_an_error() {
        for text in [
            "package = { name = \"a\", version = \"0.4.0\" }\n",
            "[package]\nname = \"a\"\nversion = \"\"\"0.4.0\"\"\"\n",
            "[package]\nname = \"a\"\n  [dependencies.serde]\nversion = \"0.4.0\"\n",
        ] {
            assert!(manifest(text, &v("0.4.1")).is_err(), "{text}");
        }
        // Read from the parsed TOML: a version line outside [package] is never taken for it.
        let tricky = "[package]\nname = \"a\"\nversion = \"0.4.0\"\n[dependencies.b]\nversion = \"0.4.0\"\n";
        assert_eq!(manifest(tricky, &v("0.4.1")).unwrap(), tricky.replacen("0.4.0", "0.4.1", 1));
    }

    #[test]
    fn the_lock_file_moves_only_its_own_entry() {
        let old = LOCK.replace("{}", "0.4.0");
        assert_eq!(lockfile(&old, "my-tool", &v("0.4.1")).unwrap(), LOCK.replace("{}", "0.4.1"));
        assert_eq!(lockfile(&old, "my-tool", &v("0.4.0")).unwrap(), old);
        assert!(lockfile(&old, "clap", &v("4.6.0")).is_err(), "not its own: it has a source");
        assert!(lockfile(&old, "other", &v("0.4.1")).is_err());
        let twice = format!("{old}\n[[package]]\nname = \"my-tool\"\nversion = \"0.1.0\"\n");
        assert!(lockfile(&twice, "my-tool", &v("0.4.1")).is_err());
    }

    #[test]
    fn the_readme_pins_the_release() {
        let text = "cargo binstall my-tool@0.3.0\n`my-tool@0.3.0`, other-my-tool@0.1.0, my-tool@0.3.0-rc.1\n";
        assert_eq!(
            readme(text, "my-tool", &v("0.4.0")).unwrap(),
            "cargo binstall my-tool@0.4.0\n`my-tool@0.4.0`, other-my-tool@0.1.0, my-tool@0.3.0-rc.1\n"
        );
    }

    /// An older release's bump, written again after a newer one's merged: tinkworks/release-plan#48.
    #[test]
    fn a_readme_pin_never_goes_down() {
        let text = "cargo binstall my-tool@0.5.0\nmy-tool@0.3.0 and my-tool@0.4.0\n";
        assert_eq!(readme(text, "my-tool", &v("0.4.0")).unwrap(), "cargo binstall my-tool@0.5.0\nmy-tool@0.4.0 and my-tool@0.4.0\n");
        assert_eq!(readme(text, "my-tool", &v("0.3.0")).unwrap(), text);
        // A pin that isn't a version semver reads stays as it is.
        assert_eq!(readme("my-tool@01.0.0\n", "my-tool", &v("0.4.0")).unwrap(), "my-tool@01.0.0\n");
    }

    #[test]
    fn a_readme_edit_that_isnt_a_bump_is_an_error() {
        assert!(readme("cargo binstall my-tool@0.3.0\n", "my-tool", &v("0.4.0-rc.1")).is_err());
        assert!(readme("cargo binstall my-tool@0.3.0\n", "my-tool", &v("0.4.0+build")).is_err());
    }

    /// The bump's result is above both inputs and never the release, README pins never go down, and the files it writes
    /// pass `scope`.
    #[test]
    fn a_bump_is_above_both_and_passes_scope() {
        let mut rng = crate::model::Rng::new(7);
        for _ in 0..2000 {
            let mut version = || Version::new(rng.below(4), rng.below(6), rng.below(6));
            let (main, released) = (version(), version());
            let next = next_version(&main, &released).unwrap();
            assert!(next >= main && next > released, "{main} {released} -> {next}");
            assert_ne!(next, released);

            let old = [MANIFEST.replace("{}", &main.to_string()), LOCK.replace("{}", &main.to_string())];
            let pinned = version();
            let pin = format!("cargo install my-tool@{pinned}\n");
            let new = [manifest(&old[0], &next).unwrap(), lockfile(&old[1], "my-tool", &next).unwrap()];
            let new_pin = readme(&pin, "my-tool", &released).unwrap();
            assert_eq!(new_pin, format!("cargo install my-tool@{}\n", pinned.clone().max(released.clone())), "pins only go up");
            let mut changes: Vec<Change> = ["Cargo.toml", "Cargo.lock"]
                .iter()
                .zip(old.iter().zip(&new))
                .filter(|(_, (o, n))| o != n)
                .map(|(p, (o, n))| Change {
                    status: 'M',
                    path: (*p).into(),
                    old_mode: "100644".into(),
                    new_mode: "100644".into(),
                    old: o.clone(),
                    new: n.clone(),
                })
                .collect();
            if new_pin != pin {
                changes.push(Change {
                    status: 'M',
                    path: "README.md".into(),
                    old_mode: "100644".into(),
                    new_mode: "100644".into(),
                    old: pin,
                    new: new_pin,
                });
            }
            if !changes.is_empty() {
                assert_eq!(why_not(&changes, Some("my-tool"), None), None, "{main} {released}");
            }
        }
    }
}
