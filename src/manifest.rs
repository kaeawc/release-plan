//! Versions in Cargo.toml.

use anyhow::Context;
use semver::Version;
use toml::{Table, Value};

/// `workspace.package.version`, or `package.version` without a workspace.
pub(crate) fn version(text: &str) -> anyhow::Result<Version> {
    let table: Table = text.parse()?;
    let workspace = table.get("workspace").and_then(|w| w.get("package"));
    let version = [workspace, table.get("package")].into_iter().flatten().find_map(|p| p.get("version")?.as_str());
    let version = version.context("no version in [workspace.package] or [package]")?;
    Version::parse(version).with_context(|| format!("version `{version}`"))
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
        for bad in ["", "[package]\nname = 'a'", "[package]\nversion = '1.0'", "not toml"] {
            assert!(version(bad).is_err(), "{bad:?}");
        }
    }

    #[test]
    fn only_the_workspaces_own_crates_are_pins() {
        let text = "[workspace.dependencies]\na = { path = 'a', version = '=1.0.0' }\nb = { path = 'b', version = '=1.1.0' }\n\
                    c = { path = 'c' }\nserde = { version = '1' }\n";
        assert_eq!(pins(text).unwrap(), [("a".into(), "=1.0.0".into()), ("b".into(), "=1.1.0".into())]);
        assert_eq!(pins("[package]\nname = 'a'").unwrap(), []);
    }
}
