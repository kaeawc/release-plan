//! The release archives: their names, and what one holds. No files: the caller stages, copies and runs the archive
//! tool. The name is the contract other tools read (`cargo binstall`'s pkg-url, the formula's URLs), so it is here,
//! tested, and the archive is checked against it by [`crate::binstall`] and [`crate::brew`].

/// One archive of a release: `<prefix>-<label>-<target>`, `.zip` on Windows and `.tar.gz` elsewhere.
#[derive(Clone, Copy, Debug)]
pub struct Archive<'a> {
    /// The tool's binary name, `rb`: the archive starts with it, and holds it.
    pub prefix: &'a str,
    /// The version released, or a dev label.
    pub label: &'a str,
    /// The target triple.
    pub target: &'a str,
}

impl Archive<'_> {
    /// The top-level directory inside, `rb-0.4.0-x86_64-unknown-linux-gnu`.
    pub fn name(&self) -> String {
        format!("{}-{}-{}", self.prefix, self.label, self.target)
    }

    /// `.zip` for a Windows target, `.tar.gz` for every other.
    pub fn extension(&self) -> &'static str {
        if self.target.contains("windows") { "zip" } else { "tar.gz" }
    }

    /// The archive file, `<name>.<extension>`.
    pub fn file(&self) -> String {
        format!("{}.{}", self.name(), self.extension())
    }
}

/// The executable's name in the archive: the prefix, `.exe` for a Windows target.
pub fn executable(prefix: &str, target: &str) -> String {
    if target.contains("windows") { format!("{prefix}.exe") } else { prefix.to_owned() }
}

/// What the archive holds, top-level directory included: the executable and `files`, each by its name.
pub fn contents(name: &str, executable: &str, files: &[String]) -> Vec<String> {
    std::iter::once(format!("{name}/{executable}")).chain(files.iter().map(|file| format!("{name}/{file}"))).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_name_is_the_prefix_the_label_and_the_target() {
        let unix = Archive { prefix: "rb", label: "0.4.0", target: "x86_64-unknown-linux-musl" };
        assert_eq!(unix.name(), "rb-0.4.0-x86_64-unknown-linux-musl");
        assert_eq!(unix.file(), "rb-0.4.0-x86_64-unknown-linux-musl.tar.gz");
        let windows = Archive { target: "x86_64-pc-windows-msvc", ..unix };
        assert_eq!(windows.file(), "rb-0.4.0-x86_64-pc-windows-msvc.zip");
        let dev = Archive { label: "0.4.0-dev.20261217.abc1234", ..unix };
        assert_eq!(dev.name(), "rb-0.4.0-dev.20261217.abc1234-x86_64-unknown-linux-musl");
    }

    #[test]
    fn the_executable_and_the_contents_follow_the_target() {
        assert_eq!(executable("rb", "aarch64-apple-darwin"), "rb");
        assert_eq!(executable("rb", "x86_64-pc-windows-msvc"), "rb.exe");
        let files = ["README.md".to_owned(), "LICENSE-MIT".to_owned()];
        assert_eq!(
            contents("rb-0.4.0-x86_64-unknown-linux-gnu", "rb", &files),
            [
                "rb-0.4.0-x86_64-unknown-linux-gnu/rb",
                "rb-0.4.0-x86_64-unknown-linux-gnu/README.md",
                "rb-0.4.0-x86_64-unknown-linux-gnu/LICENSE-MIT"
            ]
        );
        assert_eq!(contents("n", "rb.exe", &[]), ["n/rb.exe"]);
    }
}
