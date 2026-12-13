//! Whether a changelog has an entry for a version: no files.

use semver::Version;

/// An entry is a heading of any level for exactly `version`, then a line of substance before the
/// next heading that has fewer `#`, or the same number and a number such as `1.1` or `Unreleased`, or is
/// for a version. Some tools write `# 1.2.0` above `## 1.1.9`, and `### Fixed` right under `### 1.1.8`.
/// Fenced code and comments hold no headings.
/// `name` is the package's, which may come before the version.
pub(crate) fn has_entry(text: &str, version: &Version, name: Option<&str>) -> bool {
    let mut fence: Option<&str> = None;
    let mut in_comment = false;
    // The level of the version's heading, while in its entry.
    let mut entry: Option<usize> = None;
    for line in text.lines() {
        let mut trimmed = line.trim();
        // Four spaces before it make it code, unless the comment is already open.
        if fence.is_none() && (in_comment || (trimmed.starts_with("<!--") && !line.starts_with("    "))) {
            while in_comment || trimmed.starts_with("<!--") {
                let Some(end) = trimmed.find("-->") else {
                    in_comment = true;
                    trimmed = "";
                    break;
                };
                in_comment = false;
                trimmed = trimmed[end + 3..].trim_start();
            }
            if entry.is_some() && !is_filler(trimmed) {
                return true;
            }
            continue;
        }
        if let Some(open) = fence {
            if trimmed.strip_prefix(open).is_some_and(|rest| rest.trim_start_matches(&open[..1]).is_empty()) {
                fence = None;
            }
        } else if let Some((level, title)) = heading(line) {
            let named = heading_version(title, name);
            if named.is_some() || entry.is_some_and(|e| level < e || (level == e && names_a_release(title))) {
                // Indented, it ends an entry but can't start one.
                entry = (line.starts_with('#') && named.as_ref() == Some(version)).then_some(level);
            }
            continue;
        } else {
            fence = opening_fence(line);
        }
        if entry.is_some() && !is_filler(trimmed) {
            return true;
        }
    }
    false
}

/// The marker that opens a code block here. Only at the start of the line: indented code, as in a
/// list, can't hold a heading that starts our entry. Backticks later in the line make it inline code.
fn opening_fence(line: &str) -> Option<&str> {
    let mark = line.chars().next().filter(|c| matches!(c, '`' | '~'))?;
    let info = line.trim_start_matches(mark);
    let marker = &line[..line.len() - info.len()];
    (marker.len() >= 3 && !(mark == '`' && info.contains('`'))).then_some(marker)
}

/// A heading's level and title: one to six `#`, then a space. Four spaces before it make it code.
fn heading(line: &str) -> Option<(usize, &str)> {
    let hashes = line.trim_start_matches(' ');
    let title = hashes.trim_start_matches('#');
    let level = hashes.len() - title.len();
    let heading = line.len() - hashes.len() < 4 && (1..=6).contains(&level);
    (heading && (title.is_empty() || title.starts_with(char::is_whitespace))).then_some((level, title))
}

/// `[1.2.0] - date`, `1.2.0`, `[v1.2.0]` or `v1.2.0 (date)`, or one of them after the package's name.
/// Any other word first could be `Upgrading to 1.2.0`.
fn heading_version(title: &str, name: Option<&str>) -> Option<Version> {
    let title = title.trim_start();
    let title = match title.split_once(char::is_whitespace) {
        Some((first, rest)) if name.is_some_and(|n| n.eq_ignore_ascii_case(first)) => rest.trim_start(),
        _ => title,
    };
    let title = title.strip_prefix('[').unwrap_or(title);
    let title = title.strip_prefix('v').unwrap_or(title);
    Version::parse(title.split(|c: char| c == ']' || c.is_whitespace()).next()?).ok()
}

/// Whether a title could be another release's, in a form `heading_version` can't read: `1.1`,
/// `Version 1.1.0`, `1.1.0: Title` or `[Unreleased]`. A wrong yes only refuses an entry.
fn names_a_release(title: &str) -> bool {
    let dotted = title.as_bytes().windows(3).any(|w| w[0].is_ascii_digit() && w[1] == b'.' && w[2].is_ascii_digit());
    dotted || title.to_ascii_lowercase().contains("unreleased")
}

/// Blank, a line such as `---`, a link definition such as `[1.2.0]: https://...`, or the empty
/// `<a name="1.2.0"></a>` some tools put above a heading.
fn is_filler(line: &str) -> bool {
    let rule = |mark: char| line.chars().all(|c| c == mark || c.is_whitespace()) && line.chars().filter(|c| *c == mark).count() >= 3;
    line.is_empty()
        || ['-', '*', '_'].into_iter().any(rule)
        || (line.starts_with('[') && line.contains("]:"))
        || (line.starts_with("<a ") && line.ends_with("></a>") && line.matches('<').count() == 2)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn has(text: &str, version: &str) -> bool {
        has_entry(text, &Version::parse(version).unwrap(), Some("mdbook"))
    }

    #[test]
    fn a_heading_names_its_version_in_any_common_form() {
        for heading in ["## [1.2.0] - 2026-12-12", "## 1.2.0", "## [v1.2.0]", "## v1.2.0 (2026-12-12)", "## [1.2.0]"] {
            assert!(has(&format!("# Changelog\n\n{heading}\n\n- Fixed it.\n"), "1.2.0"), "{heading}");
        }
        assert!(!has("## [1.1.0]\n\n- Fixed it.\n", "1.2.0"));
        assert!(!has("- Fixed it.\n", "1.2.0"), "no heading at all");
    }

    #[test]
    fn crlf_lines_are_lines() {
        assert!(has("## [1.2.0] - 2026-12-12\r\n\r\n- Fixed it.\r\n", "1.2.0"));
        assert!(!has("## [1.2.0]\r\n\r\n\r\n## [1.1.0]\r\n- Old.\r\n", "1.2.0"));
    }

    #[test]
    fn only_the_exact_version_matches() {
        let body = "\n- Fixed it.\n";
        assert!(!has(&format!("## 1.2.0-rc.1{body}"), "1.2.0"), "an rc isn't its final");
        assert!(!has(&format!("## 1.2.0{body}"), "1.2.0-rc.1"), "a final isn't its rc");
        assert!(has(&format!("## 1.2.0-rc.1{body}"), "1.2.0-rc.1"));
        assert!(!has(&format!("## 1.2.01{body}"), "1.2.0"), "not a version");
        assert!(!has(&format!("## 1.2.0.1{body}"), "1.2.0"));
        assert!(!has(&format!("## 1.2.00{body}"), "1.2.0"));
        assert!(!has(&format!("## 11.2.0{body}"), "1.2.0"));
        assert!(!has(&format!("## [Unreleased]{body}"), "1.2.0"));
        assert!(!has(&format!("## Unreleased{body}"), "0.0.0"));
    }

    #[test]
    fn a_heading_has_any_level_and_starts_the_line() {
        let body = "\n- Fixed it.\n";
        for level in 1..=6 {
            assert!(has(&format!("{} v1.2.0{body}", "#".repeat(level)), "1.2.0"), "{level}");
        }
        assert!(!has(&format!("####### 1.2.0{body}"), "1.2.0"));
        assert!(!has(&format!("# Changelog{body}"), "1.2.0"));
        assert!(!has(&format!(" ## 1.2.0{body}"), "1.2.0"));
        assert!(!has(&format!("##1.2.0{body}"), "1.2.0"));
        assert!(!has(&format!("text ## 1.2.0{body}"), "1.2.0"));
    }

    #[test]
    fn an_entry_needs_a_line_of_substance() {
        assert!(!has("## 1.2.0\n", "1.2.0"), "last section, empty");
        assert!(!has("## 1.2.0\n\n  \n## 1.1.0\n- Old.\n", "1.2.0"), "empty section");
        assert!(!has("## 1.2.0\n\n### Fixed\n\n### Added\n\n## 1.1.0\n- Old.\n", "1.2.0"), "only subheadings");
        assert!(!has("## 1.2.0\n\n[1.2.0]: https://example.invalid/1.2.0\n", "1.2.0"), "only a link definition");
        assert!(has("## 1.2.0\n\n### Fixed\n\n- It.\n\n## 1.1.0\n", "1.2.0"), "under a subheading");
        assert!(has("## 1.2.0\nText.\n", "1.2.0"), "last section in the file, no newline after");
        assert!(has("## 1.2.0\n\nText.", "1.2.0"), "no final newline");
        assert!(!has("## 1.1.0\n- Old.\n## 1.2.0\n", "1.2.0"), "the older section's body isn't ours");
    }

    #[test]
    fn a_section_ends_at_the_next_heading_not_a_subheading() {
        assert!(!has("## [Unreleased]\n- Next.\n\n## 1.2.0\n\n## 1.1.0\n- Old.\n", "1.2.0"));
        assert!(has("## 1.2.0\n### Fixed\n- It.\n## 1.1.0\n", "1.2.0"));
    }

    #[test]
    fn an_entry_of_any_level_ends_at_the_next_version_or_a_higher_heading() {
        for (ours, next) in [("# 1.2.0", "# 1.1.0"), ("### 1.2.0", "### 1.1.0"), ("### 1.2.0", "## Older"), ("# 1.2.0", "## 1.1.9")] {
            assert!(!has(&format!("{ours}\n\n{next}\n- Old.\n"), "1.2.0"), "{ours} then {next}");
            assert!(has(&format!("{ours}\n- New.\n\n{next}\n- Old.\n"), "1.2.0"), "{ours} then {next}");
        }
        assert!(has("# 1.2.0\n\n## Fixed\n- It.\n", "1.2.0"), "a deeper heading is part of it");
        assert!(has("### 1.2.0\n\n### Fixed\n- It.\n", "1.2.0"), "so is one of the same level, unless it's a version's");
        assert!(has("## 2026\n\n### 1.2.0\n- It.\n", "1.2.0"), "below a heading that is no version");
        assert!(has("# 1.2.0\n- New.\n\n## 1.1.9\n- Old.\n", "1.1.9"), "deeper than the one before");
    }

    #[test]
    fn an_entry_ends_at_another_release_the_parser_cannot_read() {
        for next in
            ["1.1", "Version 1.1.0", "1.1.0: Title", "~~[1.1.0]~~", "other-crate 1.1.0", "[Unreleased]", "UNRELEASED", "2026-12-13 (1.1)"]
        {
            assert!(!has(&format!("## [1.2.0]\n\n## {next}\n- Old.\n"), "1.2.0"), "{next}");
            assert!(has(&format!("## [1.2.0]\n- New.\n\n## {next}\n- Old.\n"), "1.2.0"), "{next}");
        }
        assert!(has("## 1.2.0\n\n### Needs Rust 1.80\n- It.\n", "1.2.0"), "a deeper heading is part of it");
        assert!(has("## 1.2.0\n\n## Fixed in v2\n- It.\n", "1.2.0"), "no dotted number");
    }

    #[test]
    fn only_the_packages_own_name_may_come_before_the_version() {
        let body = "\n- It.\n";
        for heading in ["## mdBook 1.2.0", "## mdbook v1.2.0 - 2026-12-13", "# mdBook  [1.2.0]"] {
            assert!(has(&format!("{heading}{body}"), "1.2.0"), "{heading}");
            assert!(!has_entry(&format!("{heading}{body}"), &Version::new(1, 2, 0), None), "{heading}: no package here");
        }
        for heading in ["## Upgrading to 1.2.0", "## mdbook-html 1.2.0", "## The mdBook 1.2.0", "## mdBook for 1.2.0", "## mdBook"] {
            assert!(!has(&format!("{heading}{body}"), "1.2.0"), "{heading}");
        }
        assert!(!has("## mdBook 1.2.0\n\n### mdBook 1.1.0\n- Old.\n", "1.2.0"), "it ends an entry too");
    }

    #[test]
    fn comments_and_rules_are_not_substance() {
        let entry = |body: &str| has(&format!("## 1.2.0\n\n{body}\n\n## 1.1.0\n- Old.\n"), "1.2.0");
        for nothing in [
            "<!-- TODO -->",
            "<!--\n- Describe it.\n-->",
            "<!-- a --> <!-- b -->",
            "<!-->",
            "---",
            "* * *",
            "___",
            "<a name=\"1.1.0\"></a>",
        ] {
            assert!(!entry(nothing), "{nothing:?}");
        }
        for something in [
            "<a href=\"u\"><img src=\"p\"></a>",
            "<!-- a -->\n- It.",
            "<!--\na\n--> It.",
            "- It. <!-- a -->",
            "--",
            "- - It.",
            "`<!--`",
            "<a href=\"x\">It</a>",
        ] {
            assert!(entry(something), "{something:?}");
        }
    }

    #[test]
    fn a_heading_in_a_comment_is_not_one() {
        assert!(!has("<!--\n## 1.2.0\n- Template.\n-->\n", "1.2.0"));
        assert!(!has("<!--\n## 1.2.0\n- Never closed.\n", "1.2.0"));
        assert!(has("## 1.2.0\n<!--\n## 1.1.0\n-->\n- It.\n", "1.2.0"), "nor does it end an entry");
        assert!(has("```\n<!--\n```\n## 1.2.0\n- It.\n", "1.2.0"), "a comment in a fence isn't one");
        assert!(has("- Code:\n\n      <!-- never closed\n\n## 1.2.0\n- It.\n", "1.2.0"), "an indented one is code");
        assert!(has("<!--\n```\n-->\n## 1.2.0\n- It.\n", "1.2.0"), "a fence in a comment isn't one");
    }

    #[test]
    fn fenced_code_is_body_and_its_headings_are_not_headings() {
        assert!(has("## 1.2.0\n\n```\ncode\n```\n", "1.2.0"), "a fence is body");
        assert!(has("## 1.2.0\n\n~~~\n## 1.1.0\n~~~\n", "1.2.0"), "a heading in a fence stays body");
        assert!(!has("```\n## 1.2.0\n- Fixed it.\n```\n", "1.2.0"), "a heading in a fence isn't one");
        assert!(!has("~~~md\n## 1.2.0\n- Fixed it.\n~~~\n", "1.2.0"));
        assert!(!has("```\n~~~\n## 1.2.0\n- Fixed it.\n```\n", "1.2.0"), "~~~ doesn't close ```");
        assert!(has("```\ncode\n```\n## 1.2.0\n- Fixed it.\n", "1.2.0"), "a heading after the fence closes");
    }

    #[test]
    fn only_a_real_fence_hides_headings() {
        let entry = "\n## [1.2.0]\n\n- Fixed it.\n";
        for above in ["- ```sh\n  x\n  ```\n", "- Use\n  ```x``` now\n", "```x``` is inline\n", "````md\n```\n````\n", "``\n"] {
            assert!(has(&format!("## [Unreleased]\n\n{above}{entry}"), "1.2.0"), "{above:?}");
        }
        for open in ["````md\n```", "```\n``` text", "~~~~\n~~~"] {
            assert!(!has(&format!("{open}{entry}"), "1.2.0"), "{open:?} is still open");
        }
        assert!(has(&format!("```\nx\n`````\n{entry}"), "1.2.0"), "a longer marker closes");
    }

    #[test]
    fn a_heading_that_cannot_start_an_entry_still_ends_one() {
        for next in [" ## 1.1.0", "##\t1.1.0", "#", " # Older"] {
            assert!(!has(&format!("## 1.2.0\n\n{next}\n- Old.\n"), "1.2.0"), "{next:?}");
        }
    }

    #[test]
    fn a_later_entry_for_the_version_counts() {
        assert!(has("## 1.2.0\n\n## 1.2.0\n- Fixed it.\n", "1.2.0"));
    }
}
