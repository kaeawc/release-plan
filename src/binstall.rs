//! `cargo binstall` metadata checked against the archives a release ships: for every target, the archive its
//! `pkg-url` template names must be in `dist/`, and that archive must hold the binary at its `bin-dir`. Catches a
//! packaging rename that would send binstall to a 404. No files: the caller reads the manifest, lists `dist/` and
//! the archives.

use toml::Value;

use crate::Error;
use crate::manifest;

/// One shipped target's binstall promise, rendered.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Target {
    /// The target triple.
    pub target: String,
    /// The archive `pkg-url` names, its last path segment.
    pub file: String,
    /// Where `bin-dir` says the binary is inside it.
    pub bin: String,
}

/// Fills a binstall template's placeholders, with or without the spaces the script wrote around them.
pub fn render(template: &str, version: &str, target: &str, bin: &str, ext: &str) -> String {
    let mut out = template.to_owned();
    for (name, value) in [("version", version), ("target", target), ("bin", bin), ("binary-ext", ext)] {
        out = out.replace(&format!("{{ {name} }}"), value).replace(&format!("{{{name}}}"), value);
    }
    out
}

/// What binstall would fetch for each of `targets`, from `text`'s `[package.metadata.binstall]` and its per-target
/// overrides.
///
/// # Errors
///
/// When the manifest can't be read, or has no `pkg-url` or `bin-dir` to inherit.
pub fn plan(text: &str, version: &str, targets: &[&str], bin: &str) -> Result<Vec<Target>, Error> {
    let table = manifest::parse_at_most(text, usize::MAX)?;
    let binstall = table.get("package").and_then(|p| p.get("metadata")).and_then(|m| m.get("binstall"));
    let read = |at: Option<&Value>, key: &str| at.and_then(|t| t.get(key)).and_then(Value::as_str).map(str::to_owned);
    let base_url = read(binstall, "pkg-url").ok_or_else(|| Error("the manifest has no [package.metadata.binstall] pkg-url".into()))?;
    let base_dir = read(binstall, "bin-dir").ok_or_else(|| Error("the manifest has no [package.metadata.binstall] bin-dir".into()))?;
    let overrides = binstall.and_then(|b| b.get("overrides"));
    let mut plan = Vec::with_capacity(targets.len());
    for target in targets {
        let at = overrides.and_then(|o| o.get(*target));
        let url = read(at, "pkg-url").unwrap_or_else(|| base_url.clone());
        let dir = read(at, "bin-dir").unwrap_or_else(|| base_dir.clone());
        let ext = if target.contains("windows") { ".exe" } else { "" };
        let url = render(&url, version, target, bin, ext);
        let file = url.rsplit('/').next().unwrap_or_default().to_owned();
        if file.is_empty() {
            return Err(Error(format!("{target}: pkg-url renders to no file name: {url}")));
        }
        plan.push(Target { target: (*target).to_owned(), file, bin: render(&dir, version, target, bin, ext) });
    }
    Ok(plan)
}

/// What checking `plan` found: the lines it printed, one a target, and the problems that make it fail.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Checked {
    /// `target: file -> bin` for each target that holds.
    pub lines: Vec<String>,
    /// One line a target whose archive or binary is missing.
    pub problems: Vec<String>,
}

/// Checks `plan` against the files in `dist` and each archive's contents (`archive` lists one, by file name).
pub fn check(plan: &[Target], dist: &[String], mut archive: impl FnMut(&str) -> Result<Vec<String>, String>) -> Checked {
    let mut checked = Checked::default();
    for target in plan {
        if !dist.contains(&target.file) {
            checked.problems.push(format!("{}: pkg-url names {}, which is not in dist", target.target, target.file));
            continue;
        }
        match archive(&target.file) {
            Ok(entries) if entries.iter().any(|e| e == &target.bin) => {
                checked.lines.push(format!("{}: {} → {}", target.target, target.file, target.bin));
            }
            Ok(_) => checked.problems.push(format!("{}: bin-dir {} is not in {}", target.target, target.bin, target.file)),
            Err(e) => checked.problems.push(format!("{}: {}: {e}", target.target, target.file)),
        }
    }
    checked
}

#[cfg(test)]
mod tests {
    use super::*;

    const MANIFEST: &str = "[package]\nname = \"my-tool\"\n[package.metadata.binstall]\n\
        pkg-url = \"https://example.test/{ repo }/releases/download/v{ version }/my-tool-{ version }-{ target }.tar.gz\"\n\
        bin-dir = \"my-tool-{ target }/{ bin }{ binary-ext }\"\n\
        [package.metadata.binstall.overrides.aarch64-apple-darwin]\n\
        pkg-url = \"https://example.test/mac/{ version }/{ target }.zip\"\n\
        [package.metadata.binstall.overrides.x86_64-pc-windows-msvc]\n\
        pkg-url = \"https://example.test/win/{ version }/{ target }.zip\"\n";

    #[expect(clippy::unnecessary_wraps, reason = "the caller reads archives and can fail; the fake does not")]
    fn entries(file: &str) -> Result<Vec<String>, String> {
        Ok(match file {
            "my-tool-1.2.3-x86_64-unknown-linux-gnu.tar.gz" => vec!["my-tool-x86_64-unknown-linux-gnu/my-tool".into()],
            "my-tool-1.2.3-x86_64-pc-windows-msvc.zip" => {
                "my-tool-x86_64-pc-windows-msvc/my-tool.exe".split('/').map(str::to_owned).collect()
            }
            "aarch64-apple-darwin.zip" => vec!["my-tool-aarch64-apple-darwin/my-tool".into()],
            _ => vec!["other/file".into()],
        })
    }

    #[test]
    fn each_target_renders_its_own_or_the_overridden_templates() {
        let targets = ["x86_64-unknown-linux-gnu", "x86_64-pc-windows-msvc", "aarch64-apple-darwin"];
        assert_eq!(
            plan(MANIFEST, "1.2.3", &targets, "my-tool").unwrap(),
            [
                Target {
                    target: targets[0].into(),
                    file: "my-tool-1.2.3-x86_64-unknown-linux-gnu.tar.gz".into(),
                    bin: "my-tool-x86_64-unknown-linux-gnu/my-tool".into()
                },
                Target {
                    target: targets[1].into(),
                    file: "x86_64-pc-windows-msvc.zip".into(),
                    bin: "my-tool-x86_64-pc-windows-msvc/my-tool.exe".into()
                },
                Target {
                    target: targets[2].into(),
                    file: "aarch64-apple-darwin.zip".into(),
                    bin: "my-tool-aarch64-apple-darwin/my-tool".into()
                },
            ]
        );
        assert_eq!(render("{ version }-{target}-{ bin }{ binary-ext }", "1.0.0", "t", "b", ".exe"), "1.0.0-t-b.exe");
        assert_eq!(render("{version}/{target}", "1.0.0", "t", "b", ""), "1.0.0/t", "no spaces reads too");
        assert!(plan("[package]\n", "1.2.3", &targets, "my-tool").is_err(), "no binstall metadata");
        assert!(plan(MANIFEST, "1.2.3", &["t"], "my-tool").is_ok(), "an unknown target still renders the base templates");
    }

    #[test]
    fn a_missing_archive_or_binary_is_a_problem_and_a_good_one_is_a_line() {
        let targets = ["x86_64-unknown-linux-gnu", "x86_64-pc-windows-msvc", "aarch64-apple-darwin"];
        let plan = plan(MANIFEST, "1.2.3", &targets, "my-tool").unwrap();
        let dist = ["my-tool-1.2.3-x86_64-unknown-linux-gnu.tar.gz".to_owned(), "x86_64-pc-windows-msvc.zip".to_owned()];
        let checked = check(&plan, &dist, entries);
        assert_eq!(
            checked.lines,
            ["x86_64-unknown-linux-gnu: my-tool-1.2.3-x86_64-unknown-linux-gnu.tar.gz → my-tool-x86_64-unknown-linux-gnu/my-tool"]
        );
        assert_eq!(checked.problems.len(), 2, "{checked:?}");
        assert!(checked.problems[0].contains("bin-dir my-tool-x86_64-pc-windows-msvc/my-tool.exe is not in"), "{checked:?}");
        assert!(checked.problems[1].contains("not in dist"), "{checked:?}");
        let failing = check(&plan, &dist, |_| Err("unreadable".to_owned()));
        assert!(failing.problems.iter().any(|p| p.contains("unreadable")), "{failing:?}");
    }
}
