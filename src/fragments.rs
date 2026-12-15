//! Changelog fragments and the `CHANGELOG.md` they fold into at a release. No files: the caller lists `changelog.d/`
//! and reads what is in it.
//!
//! A fragment is `changelog.d/<slug>.<kind>.md`, the kind one of [`KINDS`]: one or more `- ` bullets, continuation lines
//! indented. One file per change, so two pull requests never edit the same lines. `README.md`, the directory's own note,
//! is not one. The changelog follows [Keep a Changelog](https://keepachangelog.com): a `## [Unreleased]` section, then
//! one `## [X.Y.Z] - YYYY-MM-DD` section a release, newest first.
//!
//! ```
//! use release_plan::Version;
//! use release_plan::fragments::{Fragment, cut, section};
//!
//! let changelog = "# Changelog\n\n## [Unreleased]\n\n## [0.1.0] - 2026-01-01\n\n- First.\n";
//! let fixed = Fragment { name: "retry.fixed.md", text: "- Retries stop.\n" };
//! let cut = cut(changelog, &[fixed], &[], &Version::new(0, 2, 0), "2026-12-15")?;
//! assert_eq!(section(&cut, "0.2.0"), "### Fixed\n\n- Retries stop.\n");
//! assert_eq!(section(&cut, "Unreleased"), "");
//! # Ok::<(), release_plan::Error>(())
//! ```

use semver::Version;

use crate::Error;

/// A fragment's kinds, in the order their headings come in a section.
pub const KINDS: &[&str] = &["added", "changed", "deprecated", "removed", "fixed", "security"];

/// The directory the fragments are in, as the problems name it.
const DIR: &str = "changelog.d";

/// A `*.md` file in `changelog.d/` other than `README.md`.
#[derive(Clone, Copy, Debug)]
pub struct Fragment<'a> {
    /// The file's name, without the directory.
    pub name: &'a str,
    /// What is in it.
    pub text: &'a str,
}

/// Every problem with the fragments, and with `others`: the names of whatever else is in `changelog.d/` (a directory, a
/// link, a file whose name doesn't end in `.md`). None when all is well.
pub fn check(fragments: &[Fragment], others: &[&str]) -> Vec<String> {
    let mut problems = Vec::new();
    for fragment in sorted(fragments) {
        let name = fragment.name;
        if kind(name).is_none() {
            problems.push(format!("{DIR}/{name}: name it <slug>.<kind>.md, kind one of: {}", KINDS.join(" ")));
        } else if !well_written(fragment.text) {
            problems.push(format!("{DIR}/{name}: write '- ' bullets (continuation lines indented), nothing else"));
        }
    }
    let mut others = others.to_vec();
    others.sort_unstable();
    problems.extend(others.iter().map(|o| format!("{DIR}/{o}: only {DIR}/<slug>.<kind>.md files belong here")));
    problems
}

/// The entries of the section whose heading starts `## [<version>]`, `Unreleased` too, without the heading or blank
/// lines at either end: every line ends in a line break. Empty when there is no such section, or nothing in it. A
/// section ends at the next `## [` heading.
pub fn section(changelog: &str, version: &str) -> String {
    let start = format!("## [{version}]");
    let mut out = String::new();
    let (mut inside, mut blanks) = (false, 0);
    for line in changelog.lines() {
        if line.starts_with(&start) {
            inside = true;
            continue;
        }
        if line.starts_with("## [") {
            inside = false;
        }
        if !inside {
            continue;
        }
        if is_blank(line) {
            // Kept only between lines, never before the first.
            blanks += usize::from(!out.is_empty());
            continue;
        }
        for _ in 0..std::mem::take(&mut blanks) {
            out.push('\n');
        }
        out.push_str(line);
        out.push('\n');
    }
    out
}

/// The changelog with a new `## [<version>] - <date>` section under `## [Unreleased]`: Unreleased's own entries, then
/// the fragments', by kind, each kind's in file-name order. Unreleased is left empty. The caller then deletes the
/// fragments.
///
/// # Errors
///
/// When the changelog has no `## [Unreleased]` heading or more than one, already has the version, or has an entry
/// under Unreleased that is not under a heading for a kind; when a fragment or anything in `others` has a problem
/// ([`check`]); when there is nothing to release; or when the date isn't `YYYY-MM-DD`. Every problem is a line of the
/// error.
pub fn cut(changelog: &str, fragments: &[Fragment], others: &[&str], version: &Version, date: &str) -> Result<String, Error> {
    let refuse = |problems: Vec<String>| Err(Error(problems.join("\n")));
    let unreleased = changelog.lines().filter(|l| is_unreleased(l)).count();
    if unreleased != 1 {
        let many = if unreleased == 0 { "no" } else { "more than one" };
        return refuse(vec![format!("CHANGELOG.md has {many} '## [Unreleased]' heading")]);
    }
    let heading = format!("## [{version}]");
    if changelog.lines().any(|l| l.starts_with(&heading)) {
        return refuse(vec![format!("CHANGELOG.md already has a [{version}] section")]);
    }
    let bytes = date.as_bytes();
    let dated = bytes.len() == 10 && bytes.iter().enumerate().all(|(i, b)| if i == 4 || i == 7 { *b == b'-' } else { b.is_ascii_digit() });
    if !dated {
        return refuse(vec![format!("the date `{date}` isn't YYYY-MM-DD")]);
    }
    let mut problems = check(fragments, others);
    let body = assembled(&section(changelog, "Unreleased"), fragments, &mut problems);
    if !problems.is_empty() {
        return refuse(problems);
    }
    if body.is_empty() {
        let nothing =
            format!("nothing under '## [Unreleased]' in CHANGELOG.md and no fragments in {DIR}/: add the user-visible changes first");
        return refuse(vec![nothing]);
    }
    let mut out = String::new();
    let mut skip = false;
    for line in changelog.lines() {
        if is_unreleased(line) {
            out.push_str(&format!("{line}\n\n{heading} - {date}\n\n{body}\n\n"));
            skip = true;
            continue;
        }
        if skip && line.starts_with("## [") {
            skip = false;
        }
        if !skip {
            out.push_str(line);
            out.push('\n');
        }
    }
    Ok(out)
}

/// Unreleased's entries by kind, its own then each fragment's, as the new section's body: no blank line at either end
/// and no line break at the end. An entry that isn't under a heading for a kind is a problem: folding the fragments in
/// would drop it.
fn assembled(unreleased: &str, fragments: &[Fragment], problems: &mut Vec<String>) -> String {
    let titles: Vec<String> = KINDS.iter().map(|k| format!("### {}{}", k[..1].to_ascii_uppercase(), &k[1..])).collect();
    let mut under_heading = false;
    for line in unreleased.lines() {
        if line.starts_with("### ") {
            if !titles.iter().any(|t| t == line) {
                problems.push(format!("unknown heading under Unreleased: {line}"));
            }
            under_heading = true;
        } else if !is_blank(line) && !under_heading {
            problems.push(format!("an Unreleased entry is not under a ### heading: {line}"));
        }
    }
    let fragments = sorted(fragments);
    let mut body = String::new();
    for (this, title) in KINDS.iter().zip(&titles) {
        let mut lines: Vec<&str> = Vec::new();
        let mut inside = false;
        for line in unreleased.lines() {
            if line.starts_with("### ") {
                inside = line == title;
            } else if inside && !is_blank(line) {
                lines.push(line);
            }
        }
        for fragment in fragments.iter().filter(|f| kind(f.name) == Some(*this)) {
            lines.extend(fragment.text.lines().filter(|l| !is_blank(l)));
        }
        if !lines.is_empty() {
            body.push_str(&format!("{title}\n\n{}\n\n", lines.join("\n")));
        }
    }
    body.truncate(body.trim_end_matches('\n').len());
    body
}

/// The fragments in file-name order, byte by byte.
fn sorted<'a>(fragments: &'a [Fragment<'a>]) -> Vec<&'a Fragment<'a>> {
    let mut sorted: Vec<&Fragment> = fragments.iter().collect();
    sorted.sort_by(|a, b| a.name.cmp(b.name));
    sorted
}

/// The kind in a name `<slug>.<kind>.md`, the slug not empty; `None` for any other name.
fn kind(name: &str) -> Option<&'static str> {
    let (slug, kind) = name.strip_suffix(".md")?.rsplit_once('.')?;
    if slug.is_empty() {
        return None;
    }
    KINDS.iter().find(|k| **k == kind).copied()
}

/// The first line that isn't blank is a `- ` bullet, and every other one is a bullet or indented by a space. Blank
/// alone is not well written.
fn well_written(text: &str) -> bool {
    let mut lines = text.lines().filter(|l| !is_blank(l));
    lines.next().is_some_and(|first| first.starts_with("- ")) && lines.all(|l| l.starts_with("- ") || l.starts_with(' '))
}

fn is_blank(line: &str) -> bool {
    line.trim().is_empty()
}

fn is_unreleased(line: &str) -> bool {
    line.starts_with("## [Unreleased]")
}

#[cfg(test)]
mod tests {
    use super::*;

    /// changelog.sh's own test changelog (rust-build `apps/rb/tests/e2e.rs`).
    const CHANGELOG: &str = "# Changelog\n\n## [Unreleased]\n\n### Fixed\n\n- the thing\n\n## [0.1.0] - 2026-01-01\n\n- first\n";

    fn v(text: &str) -> Version {
        Version::parse(text).unwrap()
    }

    fn frag<'a>(name: &'a str, text: &'a str) -> Fragment<'a> {
        Fragment { name, text }
    }

    #[test]
    fn cut_moves_unreleased_entries_under_the_version() {
        let got = cut(CHANGELOG, &[], &[], &v("0.2.0"), "2026-12-11").unwrap();
        let want =
            "# Changelog\n\n## [Unreleased]\n\n## [0.2.0] - 2026-12-11\n\n### Fixed\n\n- the thing\n\n## [0.1.0] - 2026-01-01\n\n- first\n";
        assert_eq!(got, want);
        assert_eq!(section(&got, "0.2.0"), "### Fixed\n\n- the thing\n", "trimmed of blank lines");
        assert_eq!(section(&got, "0.1.0"), "- first\n");
        assert_eq!(section(&got, "Unreleased"), "");
        let err = cut(&got, &[], &[], &v("0.3.0"), "2026-12-12").unwrap_err().to_string();
        assert!(err.contains("nothing under '## [Unreleased]'"), "{err}");
        let err = cut(&CHANGELOG.replace("## [0.1.0]", "## [0.2.0]"), &[], &[], &v("0.2.0"), "2026-12-12").unwrap_err().to_string();
        assert_eq!(err, "CHANGELOG.md already has a [0.2.0] section");
    }

    #[test]
    fn cut_folds_fragments_in_by_kind_after_unreleased_in_name_order() {
        let fragments = [
            frag("b-retry.fixed.md", "- retry \\[no longer\\] panics\n"),
            frag("zz-api.added.md", "- a new API\n"),
            frag("a-cache.fixed.md", "- cache\n  keeps its entries\n\n"),
        ];
        assert_eq!(check(&fragments, &[]), Vec::<String>::new());
        let got = cut(CHANGELOG, &fragments, &[], &v("0.2.0"), "2026-12-12").unwrap();
        let want = "### Added\n\n- a new API\n\n### Fixed\n\n- the thing\n- cache\n  keeps its entries\n- retry \\[no longer\\] panics\n";
        assert_eq!(section(&got, "0.2.0"), want);
        // Fragments alone are enough: Unreleased is empty now.
        let later = cut(&got, &[frag("later.changed.md", "- later\n")], &[], &v("0.3.0"), "2026-12-13").unwrap();
        assert_eq!(section(&later, "0.3.0"), "### Changed\n\n- later\n");
        assert_eq!(section(&later, "0.2.0"), want, "the older section stays");
    }

    #[test]
    fn a_bad_fragment_or_unreleased_entry_stops_the_cut() {
        let bad = [frag("x.misc.md", "- x\n"), frag("y.fixed.md", "prose\n")];
        let err = cut(CHANGELOG, &bad, &[], &v("0.4.0"), "2026-12-14").unwrap_err().to_string();
        assert!(err.contains("changelog.d/x.misc.md: name it") && err.contains("changelog.d/y.fixed.md: write '- ' bullets"), "{err}");
        let notes = CHANGELOG.replace("## [Unreleased]\n", "## [Unreleased]\n\n### Notes\n\n- x\n");
        let err = cut(&notes, &[frag("z.fixed.md", "- z\n")], &[], &v("0.4.0"), "2026-12-14").unwrap_err().to_string();
        assert!(err.contains("unknown heading under Unreleased: ### Notes"), "{err}");
        let loose = CHANGELOG.replace("## [Unreleased]\n", "## [Unreleased]\n\n- loose\n");
        let err = cut(&loose, &[], &[], &v("0.4.0"), "2026-12-14").unwrap_err().to_string();
        assert_eq!(err, "an Unreleased entry is not under a ### heading: - loose");
        let err = cut(CHANGELOG, &[], &["notes.txt"], &v("0.4.0"), "2026-12-14").unwrap_err().to_string();
        assert_eq!(err, "changelog.d/notes.txt: only changelog.d/<slug>.<kind>.md files belong here");
    }

    #[test]
    fn cut_needs_one_unreleased_heading_and_a_date() {
        let ok = |text: &str, date| cut(text, &[], &[], &v("0.2.0"), date).map_err(|e| e.to_string());
        assert_eq!(ok("## [0.1.0]\n- first\n", "2026-12-14"), Err("CHANGELOG.md has no '## [Unreleased]' heading".into()));
        let twice = format!("{CHANGELOG}## [Unreleased]\n");
        assert_eq!(ok(&twice, "2026-12-14"), Err("CHANGELOG.md has more than one '## [Unreleased]' heading".into()));
        for date in ["2026-12-1", "2026/12/14", "2026-12-14\n## [9.9.9]", ""] {
            assert_eq!(ok(CHANGELOG, date), Err(format!("the date `{date}` isn't YYYY-MM-DD")), "{date:?}");
        }
        assert!(ok(CHANGELOG, "2026-12-14").is_ok());
    }

    #[test]
    fn a_prerelease_is_its_own_version() {
        let got = cut(CHANGELOG, &[], &[], &v("0.2.0-rc.1"), "2026-12-14").unwrap();
        assert!(got.contains("\n## [0.2.0-rc.1] - 2026-12-14\n"));
        assert_eq!(section(&got, "0.2.0"), "");
        assert_eq!(section(&got, "0.2.0-rc.1"), "### Fixed\n\n- the thing\n");
    }

    #[test]
    fn a_fragment_is_named_slug_kind_md() {
        for good in ["a.added.md", "a-b.c.security.md", "x..fixed.md"] {
            assert!(kind(good).is_some(), "{good}");
        }
        for bad in [".fixed.md", "fixed.md", "a.fixed.txt", "a.Fixed.md", "a.misc.md", "a.fixed.md.md", "a.fixed"] {
            assert_eq!(kind(bad), None, "{bad}");
        }
    }

    #[test]
    fn a_fragment_is_bullets_and_indented_continuations() {
        for good in ["- a\n", "\n- a\n  b\n\n- c\n", "- a\r\n", "- a"] {
            assert!(well_written(good), "{good:?}");
        }
        for bad in ["", "\n  \n", "prose\n", "  - a\n", "- a\nb\n", "-a\n", "* a\n", "- a\n\tb\n"] {
            assert!(!well_written(bad), "{bad:?}");
        }
    }

    #[test]
    fn check_names_every_problem_in_name_order() {
        let fragments = [frag("b.misc.md", "- b\n"), frag("a.fixed.md", "a\n"), frag("c.fixed.md", "- c\n")];
        assert_eq!(
            check(&fragments, &["sub", "notes.txt"]),
            [
                "changelog.d/a.fixed.md: write '- ' bullets (continuation lines indented), nothing else",
                "changelog.d/b.misc.md: name it <slug>.<kind>.md, kind one of: added changed deprecated removed fixed security",
                "changelog.d/notes.txt: only changelog.d/<slug>.<kind>.md files belong here",
                "changelog.d/sub: only changelog.d/<slug>.<kind>.md files belong here",
            ]
        );
    }

    #[test]
    fn a_section_keeps_inner_blank_lines_and_ends_at_the_next_release() {
        let text = "## [1.0.0]\n\n\n- a\n\n\n- b\n### Fixed\n- c\n\n## Notes\n- d\n  \n## [0.9.0]\n- old\n";
        assert_eq!(section(text, "1.0.0"), "- a\n\n\n- b\n### Fixed\n- c\n\n## Notes\n- d\n");
        assert_eq!(section(text, "0.9.0"), "- old\n");
        assert_eq!(section(text, "0.9"), "", "only the exact version");
        assert_eq!(section("", "1.0.0"), "");
        assert_eq!(section("## [1.0.0] - 2026-12-14\r\n\r\n- a\r\n", "1.0.0"), "- a\n");
    }

    /// Random text and fragments, against a model written from the parts rather than parsed back from the text.
    mod props {
        use super::*;
        use crate::model::Rng;

        /// A bullet, sometimes with a continuation line.
        fn entry(rng: &mut Rng, tag: &str) -> Vec<String> {
            let mut lines = vec![format!("- {tag} \\[{}\\]", rng.below(1000))];
            if rng.below(3) == 0 {
                lines.push(format!("  more of {tag}"));
            }
            lines
        }

        #[test]
        fn cut_then_section_is_unreleased_then_the_fragments_by_kind() {
            for seed in 0..500 {
                let mut rng = Rng::new(seed);
                // What each kind should hold, in order.
                let mut want: Vec<Vec<String>> = vec![Vec::new(); KINDS.len()];
                let mut unreleased = String::new();
                for _ in 0..rng.below(4) {
                    let k = rng.index(KINDS.len());
                    let kind = KINDS[k];
                    unreleased.push_str(&format!("### {}{}\n\n", kind[..1].to_ascii_uppercase(), &kind[1..]));
                    for _ in 0..=rng.below(2) {
                        let lines = entry(&mut rng, "own");
                        unreleased.push_str(&format!("{}\n{}", lines.join("\n"), "\n".repeat(rng.index(2))));
                        want[k].extend(lines);
                    }
                }
                let mut files: Vec<(String, String, usize)> = Vec::new();
                for i in 0..rng.below(6) {
                    let k = rng.index(KINDS.len());
                    let mut text = "\n".repeat(rng.index(2));
                    for _ in 0..=rng.below(2) {
                        text.push_str(&format!("{}\n{}", entry(&mut rng, "frag").join("\n"), "\n".repeat(rng.index(2))));
                    }
                    files.push((format!("{}-{i}.{}.md", rng.below(100), KINDS[k]), text, k));
                }
                // The model sorts by name; the input order is random.
                let mut by_name = files.clone();
                by_name.sort();
                for (_, text, k) in &by_name {
                    want[*k].extend(text.lines().filter(|l| !l.is_empty()).map(str::to_owned));
                }
                let fragments: Vec<Fragment> = files.iter().map(|(n, t, _)| Fragment { name: n, text: t }).collect();
                let older = "## [0.1.0] - 2026-01-01\n\n- first\n";
                let changelog = format!("# Changelog\n\n## [Unreleased]\n\n{unreleased}{older}");
                assert!(check(&fragments, &[]).is_empty(), "seed {seed}");

                let result = cut(&changelog, &fragments, &[], &Version::new(0, 2, 0), "2026-12-15");
                let mut model = String::new();
                for (kind, lines) in KINDS.iter().zip(&want).filter(|(_, l)| !l.is_empty()) {
                    model.push_str(&format!("### {}{}\n\n{}\n\n", kind[..1].to_ascii_uppercase(), &kind[1..], lines.join("\n")));
                }
                if model.is_empty() {
                    assert!(result.is_err(), "seed {seed}: nothing to release");
                    continue;
                }
                let got = result.unwrap_or_else(|e| panic!("seed {seed}: {e}\n{changelog}"));
                assert_eq!(section(&got, "0.2.0"), model.trim_end_matches('\n').to_owned() + "\n", "seed {seed}\n{got}");
                assert_eq!(section(&got, "Unreleased"), "", "seed {seed}");
                assert_eq!(section(&got, "0.1.0"), section(&changelog, "0.1.0"), "seed {seed}");
                assert!(got.starts_with("# Changelog\n\n## [Unreleased]\n\n## [0.2.0] - 2026-12-15\n\n### "), "seed {seed}");
                assert!(got.ends_with(older), "seed {seed}");
                // Cutting again finds nothing; the same version again is refused.
                assert!(cut(&got, &[], &[], &Version::new(0, 3, 0), "2026-12-16").is_err());
                let again = cut(&got, &fragments, &[], &Version::new(0, 2, 0), "2026-12-16").unwrap_err().to_string();
                assert!(again.contains("already has a [0.2.0]"), "seed {seed}");
            }
        }

        /// Any text: a section has no blank line at either end, every other line of it is a line of the text (a blank one
        /// empty), and cutting never panics.
        #[test]
        fn sections_of_random_text_are_trimmed_lines_of_it() {
            let pieces = ["## [1.0.0]", "## [Unreleased]", "### Fixed", "### Notes", "- a", "  b", "", "   ", "## [", "x", "\r"];
            for seed in 0..2000 {
                let mut rng = Rng::new(seed);
                let text: Vec<&str> = (0..rng.below(12)).map(|_| pieces[rng.index(pieces.len())]).collect();
                let text = text.join("\n");
                for name in ["1.0.0", "Unreleased"] {
                    let got = section(&text, name);
                    assert!(got.is_empty() || got.ends_with('\n'), "seed {seed}");
                    let lines: Vec<&str> = got.lines().collect();
                    assert!(lines.first().is_none_or(|l| !is_blank(l)) && lines.last().is_none_or(|l| !is_blank(l)), "seed {seed}");
                    assert!(
                        lines.iter().filter(|l| !l.is_empty()).all(|l| text.lines().any(|t| t.trim_end_matches('\r') == *l)),
                        "seed {seed}\n{text:?}\n{got:?}"
                    );
                }
                if let Ok(cut) = cut(&text, &[frag("a.fixed.md", "- f\n")], &[], &Version::new(2, 0, 0), "2026-12-15") {
                    assert!(section(&cut, "2.0.0").contains("- f\n"), "seed {seed}\n{text}");
                }
            }
        }
    }
}
