//! Versions in Cargo.toml.
//!
//! The text can be a stranger's. Reading it takes time in proportion to its length, and what could cost more is an error:
//! more than 1 MiB, values nested in each other more than 32 deep, or a version of more than 255 bytes.

use semver::Version;
use toml::{Table, Value};
use toml_parser::{Source, lexer::TokenKind};

use crate::Error;

/// Far above real ones: the largest of 6,381 was 69 KB (dependencies and other projects on one machine, 2026-12-13).
const MAX_BYTES: usize = 1 << 20;
const MAX_VERSION: usize = 255;
const MAX_DEPTH: usize = 32;

fn parse(text: &str) -> Result<Table, Error> {
    if text.len() > MAX_BYTES {
        return Err(Error(format!("the manifest has {} bytes, and at most {MAX_BYTES} are read", text.len())));
    }
    if too_deep(text) {
        return Err(Error(format!("the manifest has values nested more than {MAX_DEPTH} deep")));
    }
    text.parse().map_err(|e: toml::de::Error| {
        // In full, the error quotes the line, however long it is.
        let full = e.to_string();
        Error(if full.len() > 1000 { format!("TOML parse error: {}", e.message()) } else { full })
    })
}

/// Whether keys and brackets go deeper than `MAX_DEPTH`. The parser recurses for each level, and a stack that runs out
/// ends the process. It allows 80 brackets and 80 keys in each, so 2 KB were enough on a thread with a small stack.
fn too_deep(text: &str) -> bool {
    // What each open bracket is closed by, and the dots since it opened or since its last comma: `a.b.c` is three levels.
    let mut open = vec![(TokenKind::Eof, 0)];
    let mut depth = 0;
    // The keys of the table header above, which a key under it adds to; and the keys of the header being read.
    let (mut table, mut header, mut line_start) = (0, None, true);
    for token in Source::new(text).lex() {
        let top = open.len() - 1;
        if top == 0 && line_start && token.kind() == TokenKind::LeftSquareBracket {
            (table, header) = (0, Some(0));
        }
        line_start &= matches!(token.kind(), TokenKind::Newline | TokenKind::Whitespace | TokenKind::Comment);
        let (close, dots) = &mut open[top];
        match token.kind() {
            TokenKind::Dot => {
                *dots += 1;
                depth += 1;
                header = header.map(|keys| keys + 1);
            }
            TokenKind::Comma => depth -= std::mem::take(dots),
            TokenKind::Newline if top == 0 => {
                depth -= std::mem::take(dots);
                line_start = true;
            }
            TokenKind::LeftSquareBracket => {
                open.push((TokenKind::RightSquareBracket, 0));
                depth += 1;
            }
            TokenKind::LeftCurlyBracket => {
                open.push((TokenKind::RightCurlyBracket, 0));
                depth += 1;
            }
            // A bracket that doesn't fit closes nothing, so that the count is never too low.
            kind if kind == *close && top > 0 => {
                depth -= *dots + 1;
                open.pop();
                if open.len() == 1 {
                    // Every dot of the header, and the one key that has none.
                    table = header.take().map_or(table, |dots| dots + 1);
                }
            }
            _ => {}
        }
        // A dotted key has one key more than dots.
        let key = usize::from(top == 0 && token.kind() == TokenKind::Equals);
        if table + depth + key > MAX_DEPTH {
            return true;
        }
    }
    false
}

/// `workspace.package.version`, or `package.version` without a workspace.
pub fn version(text: &str) -> Result<Version, Error> {
    find_version(text)?.ok_or_else(|| Error("no version in [workspace.package] or [package]".into()))
}

/// [`version`], or `None` when the manifest can be read and has no version.
pub fn find_version(text: &str) -> Result<Option<Version>, Error> {
    let table = parse(text)?;
    let workspace = table.get("workspace").and_then(|w| w.get("package"));
    let Some(version) = [workspace, table.get("package")].into_iter().flatten().find_map(|p| p.get("version")) else {
        return Ok(None);
    };
    // Also `version.workspace = true` with no workspace version here: there is one, somewhere else.
    let text = version.as_str().ok_or_else(|| Error("the version isn't written out".into()))?;
    if text.len() > MAX_VERSION {
        return Err(Error(format!("the version has {} bytes, and at most {MAX_VERSION} are read", text.len())));
    }
    Version::parse(text).map(Some).map_err(|e| Error(format!("version `{text}`: {e}")))
}

/// `package.name`; a workspace on its own has none.
pub fn name(text: &str) -> Result<Option<String>, Error> {
    let table = parse(text)?;
    Ok(table.get("package").and_then(|p| p.get("name")?.as_str()).map(str::to_owned))
}

/// The versions the workspace pins its own crates (path dependencies) to, by name: crates.io
/// resolves a published crate's siblings by that pin.
pub fn pins(text: &str) -> Result<Vec<(String, String)>, Error> {
    let table = parse(text)?;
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
    fn what_would_cost_too_much_is_refused() {
        let reason = |text: &str| find_version(text).unwrap_err().to_string();
        let nested = |keys: usize, tables: usize| {
            let key = vec!["a"; keys].join(".");
            format!("x = {}1{}\n", format!("{{{key} = ").repeat(tables), "}".repeat(tables))
        };
        let deep = "the manifest has values nested more than 32 deep";
        assert_eq!(find_version(&nested(1, 32)).unwrap(), None);
        for text in [nested(1, 33), nested(4, 9), nested(79, 79), nested(1, 10_000)] {
            assert_eq!(reason(&text), deep, "{text}");
        }
        assert_eq!(find_version(&format!("[{}]", vec!["a"; 32].join("."))).unwrap(), None);
        assert_eq!(reason(&format!("[{}]", vec!["a"; 33].join("."))), deep);
        assert_eq!(reason(&format!("x = {}", "[".repeat(33))), deep);
        assert_eq!(reason(&format!("x = {}", "[}".repeat(33))), deep, "a wrong bracket closes nothing");

        // A header's keys and a dotted key under it nest together.
        let under = |header: usize, dotted: usize| format!("[{}]\n{} = 1\n", vec!["a"; header].join("."), vec!["b"; dotted].join("."));
        assert_eq!(find_version(&under(16, 16)).unwrap(), None);
        assert_eq!(find_version(&under(31, 1)).unwrap(), None);
        for text in [under(32, 32), under(32, 1), under(17, 16)] {
            assert_eq!(reason(&text), deep, "{text}");
        }
        let array = format!("[[{}]]\n{} = 1\n", vec!["a"; 32].join("."), "b");
        assert_eq!(reason(&array), deep);

        let version = |len: usize| format!("[package]\nversion = '1.0.0-{}'", "a".repeat(len - 6));
        assert!(find_version(&version(255)).unwrap().is_some());
        assert_eq!(reason(&version(256)), "the version has 256 bytes, and at most 255 are read");

        let size = |len: usize| format!("#{}", "a".repeat(len - 1));
        assert_eq!(find_version(&size(1 << 20)).unwrap(), None);
        assert_eq!(reason(&size((1 << 20) + 1)), "the manifest has 1048577 bytes, and at most 1048576 are read");

        let quoted = reason(&format!("{} b", "a".repeat(100_000)));
        assert!(quoted.len() < 1000 && quoted.starts_with("TOML parse error: "), "{quoted}");
    }

    #[test]
    fn what_only_looks_deep_is_read() {
        let side_by_side = format!("x = [{}]\n", "[1.5, { a.b.c = 1.5 }], ".repeat(100));
        let in_text = format!("x = '{0}'\ny = \"\"\"\n{0}\n\"\"\" # {0}\n", "{a.b = [".repeat(100));
        let lines = (0..100).map(|i| format!("[a.b{i}]\nc.d = 1.5\n")).collect::<Vec<_>>().concat();
        for text in [side_by_side, in_text, lines] {
            assert_eq!(find_version(&text).unwrap(), None, "{text}");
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
