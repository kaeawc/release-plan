//! Whether a changelog has an entry for a version: no files.

use semver::Version;

/// An entry is a `## ` heading for exactly `version`, then a line before the next `## ` heading
/// that isn't blank, a deeper heading or a link definition. Headings inside fenced code don't count.
pub(crate) fn has_entry(text: &str, version: &Version) -> bool {
    let mut fence: Option<&str> = None;
    let mut in_entry = false;
    for line in text.lines() {
        let trimmed = line.trim();
        if let Some(open) = fence {
            if trimmed.strip_prefix(open).is_some_and(|rest| rest.trim_start_matches(&open[..1]).is_empty()) {
                fence = None;
            }
        } else if is_heading(trimmed) {
            in_entry = line.strip_prefix("## ").and_then(heading_version).as_ref() == Some(version);
            continue;
        } else {
            fence = opening_fence(line);
        }
        if in_entry && !is_filler(trimmed) {
            return true;
        }
    }
    false
}

/// The marker that opens a code block here. Only at the start of the line: indented code, as in a
/// list, can't hold a `## ` that looks like ours. Backticks later in the line make it inline code.
fn opening_fence(line: &str) -> Option<&str> {
    let mark = line.chars().next().filter(|c| matches!(c, '`' | '~'))?;
    let info = line.trim_start_matches(mark);
    let marker = &line[..line.len() - info.len()];
    (marker.len() >= 3 && !(mark == '`' && info.contains('`'))).then_some(marker)
}

/// Any `##` heading ends the entry above it, even one written so that it can't start its own.
fn is_heading(trimmed: &str) -> bool {
    trimmed.strip_prefix("##").is_some_and(|rest| rest.is_empty() || rest.starts_with(char::is_whitespace))
}

/// `[1.2.0] - date`, `1.2.0`, `[v1.2.0]` or `v1.2.0 (date)`.
fn heading_version(title: &str) -> Option<Version> {
    let title = title.trim_start();
    let title = title.strip_prefix('[').unwrap_or(title);
    let title = title.strip_prefix('v').unwrap_or(title);
    Version::parse(title.split(|c: char| c == ']' || c.is_whitespace()).next()?).ok()
}

/// Blank, a deeper heading, or a link definition such as `[1.2.0]: https://...`.
fn is_filler(line: &str) -> bool {
    line.is_empty() || line.starts_with("###") || (line.starts_with('[') && line.contains("]:"))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn has(text: &str, version: &str) -> bool {
        has_entry(text, &Version::parse(version).unwrap())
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
    fn a_heading_is_two_hashes_at_the_start_of_a_line() {
        let body = "\n- Fixed it.\n";
        assert!(!has(&format!("### 1.2.0{body}"), "1.2.0"));
        assert!(!has(&format!("# 1.2.0{body}"), "1.2.0"));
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
        for next in [" ## 1.1.0", "##\t1.1.0", "##"] {
            assert!(!has(&format!("## 1.2.0\n\n{next}\n- Old.\n"), "1.2.0"), "{next:?}");
        }
    }

    #[test]
    fn a_later_entry_for_the_version_counts() {
        assert!(has("## 1.2.0\n\n## 1.2.0\n- Fixed it.\n", "1.2.0"));
    }
}
