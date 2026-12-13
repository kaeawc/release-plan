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

/// `package.name`; a workspace on its own has none.
pub(crate) fn name(text: &str) -> anyhow::Result<Option<String>> {
    let table: Table = text.parse()?;
    Ok(table.get("package").and_then(|p| p.get("name")?.as_str()).map(str::to_owned))
}

/// The versions the workspace pins its own crates (path dependencies) to, by name: crates.io
/// resolves a published crate's siblings by that pin.
pub(crate) fn pins(text: &str) -> anyhow::Result<Vec<(String, String)>> {
    let table: Table = text.parse()?;
    let dependencies = table.get("workspace").and_then(|w| w.get("dependencies")).and_then(Value::as_table);
    let pin = |(name, dep): (&String, &Value)| {
        dep.get("path")?;
        Some((name.clone(), dep.get("version")?.as_str()?.to_owned()))
    };
    Ok(dependencies.into_iter().flatten().filter_map(pin).collect())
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
    fn a_name_is_the_root_packages() {
        assert_eq!(name("[package]\nname = 'a'\n[workspace.package]\nversion = '1.0.0'").unwrap().as_deref(), Some("a"));
        assert_eq!(name("[workspace.package]\nversion = '1.0.0'").unwrap(), None);
    }

    #[test]
    fn only_the_workspaces_own_crates_are_pins() {
        let text = "[workspace.dependencies]\na = { path = 'a', version = '=1.0.0' }\nb = { path = 'b', version = '=1.1.0' }\n\
                    c = { path = 'c' }\nserde = { version = '1' }\n";
        assert_eq!(pins(text).unwrap(), [("a".into(), "=1.0.0".into()), ("b".into(), "=1.1.0".into())]);
        assert_eq!(pins("[package]\nname = 'a'").unwrap(), []);
    }
}
