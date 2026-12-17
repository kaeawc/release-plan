//! Release notes text: a changelog section, the commits since the previous tag, and the install text the
//! repository supplies. No git, files or clock: the caller runs `git` and reads the files.

/// What the notes are made of.
#[derive(Clone, Copy, Debug)]
pub struct Notes<'a> {
    /// The changelog section for the version, empty when there is none.
    pub section: &'a str,
    /// The previous tag, when there is one.
    pub prev: Option<&'a str>,
    /// The commits since it, newest first: (short SHA, subject).
    pub commits: &'a [(String, String)],
    /// The install and verify text, repository-specific; left out when `None`.
    pub install: Option<&'a str>,
}

/// The notes, as `notes.sh` wrote them: the changelog section, then the changes, then the install text.
pub fn render(n: &Notes<'_>) -> String {
    let mut out = String::new();
    if !n.section.is_empty() {
        out.push_str(n.section);
        if !n.section.ends_with('\n') {
            out.push('\n');
        }
        out.push('\n');
    }
    out.push_str("## Changes");
    if let Some(prev) = n.prev {
        out.push_str(&format!(" since {prev}"));
    }
    out.push_str("\n\n");
    for (short, subject) in n.commits {
        out.push_str(&format!("- {subject} ({short})\n"));
    }
    if let Some(install) = n.install {
        out.push('\n');
        out.push_str(install);
        if !install.ends_with('\n') {
            out.push('\n');
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn commits() -> Vec<(String, String)> {
        vec![("abc1234".into(), "Add a thing".into()), ("def5678".into(), "Fix another".into())]
    }

    #[test]
    fn the_section_comes_first_then_the_changes_then_the_install() {
        let list = commits();
        let got = render(&Notes {
            section: "### Added\n\n- a thing\n",
            prev: Some("v0.1.0"),
            commits: &list,
            install: Some("## Install\n\nrun it\n"),
        });
        assert_eq!(
            got,
            "### Added\n\n- a thing\n\n## Changes since v0.1.0\n\n- Add a thing (abc1234)\n- Fix another (def5678)\n\n## Install\n\nrun it\n"
        );
        // No section, no previous tag, no install text: only the changes.
        let bare = render(&Notes { section: "", prev: None, commits: &list[..1], install: None });
        assert_eq!(bare, "## Changes\n\n- Add a thing (abc1234)\n");
        // A section and an install text without their final newline still end in one.
        let tight = render(&Notes { section: "- s", prev: None, commits: &[], install: Some("i") });
        assert_eq!(tight, "- s\n\n## Changes\n\n\ni\n");
    }
}
