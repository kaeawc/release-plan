//! Versions in Cargo.toml.

use anyhow::Context;
use semver::Version;
use toml::{Table, Value};

/// `workspace.package.version`, or `package.version` without a workspace.
pub(crate) fn version(text: &str) -> anyhow::Result<Version> {
    find_version(text)?.context("no version in [workspace.package] or [package]")
}

/// `None` when the manifest can be read and has no version.
pub(crate) fn find_version(text: &str) -> anyhow::Result<Option<Version>> {
    let table: Table = text.parse()?;
    let workspace = table.get("workspace").and_then(|w| w.get("package"));
    let Some(version) = [workspace, table.get("package")].into_iter().flatten().find_map(|p| p.get("version")) else {
        return Ok(None);
    };
    // Also `version.workspace = true` with no workspace version here: there is one, somewhere else.
    let text = version.as_str().context("the version isn't written out")?;
    Version::parse(text).map(Some).with_context(|| format!("version `{text}`"))
}

/// The workspace's own crates (path dependencies) that are pinned to another version: crates.io
/// resolves a published crate's siblings by that pin.
pub(crate) fn stale_pins(text: &str, version: &Version) -> anyhow::Result<Vec<String>> {
    let table: Table = text.parse()?;
    let dependencies = table.get("workspace").and_then(|w| w.get("dependencies")).and_then(Value::as_table);
    let want = [version.to_string(), format!("={version}")];
    let stale = |(name, dep): (&String, &Value)| {
        dep.get("path")?;
        let pin = dep.get("version")?.as_str()?;
        (!want.iter().any(|w| w == pin)).then(|| format!("Cargo.toml pins {name} to {pin}, not {version}"))
    };
    Ok(dependencies.into_iter().flatten().filter_map(stale).collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_workspace_version_wins() {
        assert_eq!(version("[package]\nversion = '1.0.0'").unwrap().to_string(), "1.0.0");
        let root = "[workspace.package]\nversion = '2.0.0'\n[package]\nversion = { workspace = true }";
        assert_eq!(version(root).unwrap().to_string(), "2.0.0");
        let both = "[workspace.package]\nversion = '2.0.0'\n[package]\nversion = '1.0.0'";
        assert_eq!(version(both).unwrap().to_string(), "2.0.0");
        for bad in ["", "[package]\nname = 'a'", "[package]\nversion = '1.0'", "not toml"] {
            assert!(version(bad).is_err(), "{bad:?}");
        }
    }

    #[test]
    fn no_version_is_not_an_unreadable_one() {
        for none in ["", "[package]\nname = 'a'", "[workspace]\nmembers = []"] {
            assert_eq!(find_version(none).unwrap(), None, "{none:?}");
        }
        for bad in [
            "[package]\nversion = '1.0'",
            "[package]\nversion = 1.2",
            "[package]\nversion.workspace = true",
            "<<<<<<< HEAD\n[package]\nversion = '1.0.0'",
        ] {
            assert!(find_version(bad).is_err(), "{bad:?}");
        }
    }

    #[test]
    fn a_pin_left_behind_is_found() {
        let text = "[workspace.dependencies]\na = { path = 'a', version = '=1.0.0' }\nb = { path = 'b', version = '=1.1.0' }\n\
                    c = { path = 'c' }\nserde = { version = '1' }\n";
        let version = Version::parse("1.1.0").unwrap();
        assert_eq!(stale_pins(text, &version).unwrap(), ["Cargo.toml pins a to =1.0.0, not 1.1.0"]);
        assert_eq!(stale_pins("[package]\nname = 'a'", &version).unwrap(), [""; 0]);
    }
}
