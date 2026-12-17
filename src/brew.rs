//! The Homebrew formula a release renders from its checksums, and the SPDX license line it carries. No network:
//! pushing it to a tap stays the workflow's (the issue's mapping is "render the formula"). No files.

use crate::Error;

/// A formula's inputs.
#[derive(Clone, Copy, Debug)]
pub struct Formula<'a> {
    /// The released version, `0.4.0`.
    pub version: &'a str,
    /// The archive label when it differs from the version, `0.4.0-dev.20261217.abc1234`; the version otherwise.
    pub label: Option<&'a str>,
    /// The repository, `owner/name`.
    pub repo: &'a str,
    /// One line about the tool, for `desc`.
    pub desc: &'a str,
    /// The formula's homepage, usually the repository's URL.
    pub homepage: &'a str,
    /// The class name, `RustBuild`; [`class_name`] makes it from a repository's.
    pub class: &'a str,
    /// The binary the formula installs, `rb`.
    pub binary: &'a str,
    /// The formula's license line ([`crate::license::brew_line`]).
    pub license: &'a str,
}

/// The Ruby class name for a repository, `rust-build` being `RustBuild`: each `-`, `_` or `.` starts a capital.
pub fn class_name(repo: &str) -> String {
    let name = repo.rsplit('/').next().unwrap_or(repo);
    name.split(['-', '_', '.'])
        .filter(|part| !part.is_empty())
        .map(|part| {
            let mut chars = part.chars();
            chars.next().map_or_else(String::new, |first| first.to_ascii_uppercase().to_string() + chars.as_str())
        })
        .collect()
}

/// The SHA-256 `sums` (a `SHA256SUMS` file: `<sha>  <file>` a line) gives `file`.
///
/// # Errors
///
/// When no line names it.
pub fn sha_for(sums: &str, file: &str) -> Result<String, Error> {
    for line in sums.lines() {
        let mut fields = line.split_whitespace();
        if let (Some(sha), Some(name)) = (fields.next(), fields.next())
            && name.trim_start_matches('*') == file
            && fields.next().is_none()
        {
            return Ok(sha.to_owned());
        }
    }
    Err(Error(format!("no checksum for {file}")))
}

/// The formula, as the shell rendered it, with the tool's names filled in.
///
/// # Errors
///
/// When `sums` lacks one of the four archives the formula names.
pub fn formula(f: &Formula<'_>, sums: &str) -> Result<String, Error> {
    let version = f.version;
    let label = f.label.unwrap_or(version);
    let url = format!("https://github.com/{}/releases/download/v{}", f.repo, version);
    let sha = |target: &str| -> Result<String, Error> { sha_for(sums, &format!("{}-{label}-{target}.tar.gz", f.binary)) };
    let (mac_arm, mac_x86) = (sha("aarch64-apple-darwin")?, sha("x86_64-apple-darwin")?);
    let (lin_arm, lin_x86) = (sha("aarch64-unknown-linux-gnu")?, sha("x86_64-unknown-linux-gnu")?);
    let bin = f.binary;
    Ok(format!(
        r##"class {class} < Formula
  desc "{desc}"
  homepage "{homepage}"
  version "{version}"
  {license}

  on_macos do
    on_arm do
      url "{url}/{bin}-{version}-aarch64-apple-darwin.tar.gz"
      sha256 "{mac_arm}"
    end
    on_intel do
      url "{url}/{bin}-{version}-x86_64-apple-darwin.tar.gz"
      sha256 "{mac_x86}"
    end
  end

  on_linux do
    on_arm do
      url "{url}/{bin}-{version}-aarch64-unknown-linux-gnu.tar.gz"
      sha256 "{lin_arm}"
    end
    on_intel do
      url "{url}/{bin}-{version}-x86_64-unknown-linux-gnu.tar.gz"
      sha256 "{lin_x86}"
    end
  end

  livecheck do
    url :stable
    strategy :github_latest
  end

  def install
    bin.install "{bin}"
    doc.install "README.md"
  end

  test do
    assert_match "{bin} #{{version}}", shell_output("#{{bin}}/{bin} --version")
  end
end
"##,
        class = f.class,
        desc = f.desc,
        homepage = f.homepage,
        license = f.license,
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    const SUMS: &str = "1111111111111111111111111111111111111111111111111111111111111111  rb-1.2.3-aarch64-apple-darwin.tar.gz\n\
                        2222222222222222222222222222222222222222222222222222222222222222  rb-1.2.3-x86_64-apple-darwin.tar.gz\n\
                        3333333333333333333333333333333333333333333333333333333333333333  rb-1.2.3-aarch64-unknown-linux-gnu.tar.gz\n\
                        4444444444444444444444444444444444444444444444444444444444444444  rb-1.2.3-x86_64-unknown-linux-gnu.tar.gz\n";

    #[test]
    fn the_class_is_each_part_capitalized() {
        for (repo, want) in
            [("rust-build", "RustBuild"), ("tinkworks/release-plan", "ReleasePlan"), ("one_unit", "OneUnit"), ("ci-setup", "CiSetup")]
        {
            assert_eq!(class_name(repo), want, "{repo}");
        }
    }

    #[test]
    fn the_checksum_is_the_files_own() {
        assert_eq!(sha_for(SUMS, "rb-1.2.3-x86_64-apple-darwin.tar.gz").unwrap(), "2".repeat(64));
        assert_eq!(sha_for("11  *starred.tar.gz\n", "starred.tar.gz").unwrap(), "11", "binary-mode marker");
        assert!(sha_for(SUMS, "rb-9.9.9-x86_64-apple-darwin.tar.gz").is_err());
        assert!(sha_for("11  a.tar.gz extra\n", "a.tar.gz").is_err(), "not a two-field line");
    }

    #[test]
    fn the_formula_names_the_release_and_its_archives() {
        let f = Formula {
            version: "1.2.3",
            label: None,
            repo: "tinkworks/rust-build",
            desc: "HTTP server (rb)",
            homepage: "https://github.com/tinkworks/rust-build",
            class: "RustBuild",
            binary: "rb",
            license: "license \"MIT\"",
        };
        let got = formula(&f, SUMS).unwrap();
        for line in [
            "class RustBuild < Formula",
            "  desc \"HTTP server (rb)\"",
            "  homepage \"https://github.com/tinkworks/rust-build\"",
            "  version \"1.2.3\"",
            "  license \"MIT\"",
            "      url \"https://github.com/tinkworks/rust-build/releases/download/v1.2.3/rb-1.2.3-aarch64-apple-darwin.tar.gz\"",
            &format!("      sha256 \"{}\"", "1".repeat(64)),
            "    bin.install \"rb\"",
            "    assert_match \"rb #{version}\", shell_output(\"#{bin}/rb --version\")",
        ] {
            assert!(got.contains(line), "no {line} in:\n{got}");
        }
        // A dev label reads the dev archives, while the URLs stay the release's.
        let dev = Formula { label: Some("1.2.3-dev.20261217.abc1234"), ..f };
        let dev_sums = SUMS.replace("rb-1.2.3-", "rb-1.2.3-dev.20261217.abc1234-");
        let got = formula(&dev, &dev_sums).unwrap();
        assert!(got.contains("sha256 \"1") && got.contains("rb-1.2.3-aarch64-apple-darwin.tar.gz\""), "{got}");
        assert!(formula(&f, &SUMS.replace("rb-1.2.3-x86_64-unknown-linux-gnu", "rb-1.2.3-x86_64-unknown-linux-gnua")).is_err());
    }
}
