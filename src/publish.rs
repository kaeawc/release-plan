//! Crates.io publishing, decided: which workspace crates are publishable, and which of those are pending — their
//! version is not on the index yet. No I/O: the caller runs `cargo metadata`, reads the sparse index (a URL or a
//! directory laid out the same way), and hands the text over.
//!
//! The shell this ports (`scripts/release/publish.sh`, in every workspace) parsed `cargo metadata` with python and
//! probed the index with `curl`, and an index error had to never read as "unpublished": a 404 is a fact, anything
//! else stops the run. Here: a crate is publishable when it doesn't set `publish = false` (or names another registry
//! only), pending when its version isn't among the index's, and anything unreadable is an error naming it.
//! Nothing publishable, or nothing pending, is a no-op the caller prints as such.
//!
//! Only the command needs this, so the module comes with the `cli` feature, as [`crate::gather`] does.
//!
//! ```
//! use release_plan::publish;
//!
//! assert_eq!(publish::index_path("Alpha"), "al/ph/alpha");
//! let meta = r#"{"packages":[{"id":"a","name":"alpha","version":"0.2.0","publish":null}],"workspace_members":["a"]}"#;
//! let crates = publish::metadata(meta).unwrap();
//! assert_eq!(crates.len(), 1);
//! let pending = publish::pending(&crates[0], &[]).unwrap();
//! assert_eq!((pending.name.as_str(), pending.version.to_string().as_str()), ("alpha", "0.2.0"));
//! ```

use semver::Version;
use serde_json::Value;

use crate::Error;
use crate::gather::{checked, one};

/// A publishable workspace crate: its name and the version it would publish.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Crate {
    /// The package name.
    pub name: String,
    /// The package's version.
    pub version: Version,
}

/// A publishable crate whose version is not on the index yet.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Pending {
    /// The package name.
    pub name: String,
    /// The version waiting to go out.
    pub version: Version,
    /// Whether an earlier release of it is on the index: the baseline `semver` checks against. A crate's first
    /// release has none, so it is skipped there — trusted publishing can't create a crate anyway.
    pub has_earlier: bool,
}

/// The publishable workspace crates in `cargo metadata` output (`cargo metadata --no-deps --format-version 1`):
/// workspace members whose `publish` is unset, or names `crates-io` among its registries, in name order.
///
/// # Errors
///
/// When the text isn't metadata of that shape, or a publishable crate's version isn't one.
pub fn metadata(text: &str) -> Result<Vec<Crate>, Error> {
    let meta = one(text, "cargo metadata")?;
    let members: Vec<&str> = array(&meta, "workspace_members", "cargo metadata")?
        .iter()
        .map(|m| m.as_str().ok_or_else(|| Error("cargo metadata: a workspace member isn't text".into())))
        .collect::<Result<_, _>>()?;
    let mut crates = Vec::new();
    for package in array(&meta, "packages", "cargo metadata")? {
        let id = field(package, "id", "a package in cargo metadata")?;
        if !members.contains(&id) {
            continue;
        }
        let name = field(package, "name", "a package in cargo metadata")?.to_owned();
        let publishable = match package.get("publish") {
            None | Some(Value::Null) => true,
            Some(Value::Array(registries)) => registries.iter().any(|r| r.as_str() == Some("crates-io")),
            Some(_) => return Err(Error(format!("cargo metadata: {name}'s `publish` isn't a list of registries"))),
        };
        if !publishable {
            continue;
        }
        if name.is_empty() {
            return Err(Error("cargo metadata: a publishable package has no name".into()));
        }
        let version = field(package, "version", "a package in cargo metadata")?;
        let version = Version::parse(version).map_err(|_| Error(format!("cargo metadata: {name}'s version `{version}` isn't one")))?;
        crates.push(Crate { name, version });
    }
    crates.sort_by(|a, b| a.name.cmp(&b.name));
    Ok(crates)
}

/// The sparse index path of a crate: `1/a`, `2/ab`, `3/abc/abc`, `ab/cd/abcd`… — the name lowercased, as the index
/// lays it out.
pub fn index_path(name: &str) -> String {
    let name = name.to_lowercase();
    let first: String = name.chars().take(1).collect();
    let first_two: String = name.chars().take(2).collect();
    let next_two: String = name.chars().skip(2).take(2).collect();
    match name.chars().count() {
        1 => format!("1/{name}"),
        2 => format!("2/{name}"),
        3 => format!("3/{first}/{name}"),
        _ => format!("{first_two}/{next_two}/{name}"),
    }
}

/// The versions a crate has on the index, from its index file: one JSON object a line, each with a `vers`.
///
/// # Errors
///
/// When a line isn't that: the reply is the index's, still a stranger's.
pub fn published_versions(text: &str) -> Result<Vec<Version>, Error> {
    checked(text, "the index entry")?;
    let mut versions = Vec::new();
    for (n, line) in text.lines().enumerate().filter(|(_, l)| !l.trim().is_empty()) {
        let bad = |what: &str| Error(format!("the index entry, line {}: {what}", n + 1));
        let entry: Value = serde_json::from_str(line).map_err(|e| bad(&format!("not JSON ({e})")))?;
        let vers = entry.get("vers").and_then(Value::as_str).ok_or_else(|| bad("no `vers`"))?;
        versions.push(Version::parse(vers).map_err(|_| bad(&format!("`vers` `{vers}` isn't a version")))?);
    }
    Ok(versions)
}

/// Whether `krate` is pending against the `published` versions on the index: `None` when its version is already
/// there (a rerun publishes nothing), else the pending crate.
pub fn pending(krate: &Crate, published: &[Version]) -> Option<Pending> {
    if published.contains(&krate.version) {
        return None;
    }
    Some(Pending { name: krate.name.clone(), version: krate.version.clone(), has_earlier: !published.is_empty() })
}

/// Whether `version` is among a crate's published versions, from the crates.io API's answer for the crate
/// (`GET /crates/<name>`, its `versions[].num`).
///
/// # Errors
///
/// When the text isn't that answer, or a listed version isn't one.
pub fn crate_has_version(text: &str, version: &Version) -> Result<bool, Error> {
    let answer = one(text, "crates.io's answer for the crate")?;
    let mut found = false;
    for entry in array(&answer, "versions", "crates.io's answer for the crate")? {
        let num = field(entry, "num", "a listed version")?;
        found |=
            Version::parse(num).map(|v| &v == version).map_err(|_| Error(format!("crates.io listed version `{num}`, which isn't one")))?;
    }
    Ok(found)
}

/// The OIDC token URL with its audience: the value appended as the workflow appended it, `?audience=crates.io` on a
/// bare URL, `&audience=crates.io` on one already carrying a query.
pub fn oidc_url(base: &str) -> String {
    format!("{base}{}audience=crates.io", if base.contains('?') { "&" } else { "?" })
}

/// The JWT in an OIDC provider's answer (`{"value": …}`), as the token request body carries it. The caller keeps
/// it secret: it is never in an error here.
///
/// # Errors
///
/// When the text isn't that answer, or the value is empty.
pub fn oidc_value(text: &str) -> Result<String, Error> {
    let answer = one(text, "the OIDC provider's answer")?;
    nonempty(&answer, "value", "the OIDC provider's answer")
}

/// The body of the trusted-publishing token request: `{"jwt": …}`.
///
/// # Errors
///
/// When the JWT is empty.
pub fn token_request(jwt: &str) -> Result<String, Error> {
    if jwt.is_empty() {
        return Err(Error("the OIDC provider gave no JWT".into()));
    }
    serde_json::to_string(&serde_json::json!({"jwt": jwt})).map_err(|e| Error(format!("the token request can't be written: {e}")))
}

/// The minted token in crates.io's answer to the token request (`{"token": …}`). An empty one is the workflow's
/// "issued no token", which usually means the trusted publisher isn't configured for this repository.
///
/// # Errors
///
/// When the text isn't that answer, or the token is empty.
pub fn trusted_token(text: &str) -> Result<String, Error> {
    let answer = one(text, "crates.io's token answer")?;
    nonempty(&answer, "token", "crates.io's token answer")
}

fn nonempty(value: &Value, key: &str, what: &str) -> Result<String, Error> {
    match value.get(key).and_then(Value::as_str) {
        Some(text) if !text.is_empty() => Ok(text.to_owned()),
        Some(_) => Err(Error(format!("{what} has an empty `{key}`"))),
        None => Err(Error(format!("{what} has no text `{key}`"))),
    }
}

/// Whether a crate with these index versions has been released at least once.
pub fn released(published: &[Version]) -> bool {
    !published.is_empty()
}

/// The pending crates that have never been released (`unpublished`): names in order.
pub fn unpublished(pending: &[Pending]) -> Vec<&str> {
    pending.iter().filter(|p| !p.has_earlier).map(|p| p.name.as_str()).collect()
}

/// The `cargo semver-checks` arguments for a released crate: its public API as a minor release while its current
/// version is still the published one (any break fails), otherwise as the bump it carries.
pub fn semver_args(name: &str, published: &[Version], version: &Version) -> Vec<String> {
    let mut args = vec!["semver-checks".to_owned(), "check-release".to_owned(), "-p".to_owned(), name.to_owned()];
    if published.contains(version) {
        args.extend(["--release-type".to_owned(), "minor".to_owned()]);
    }
    args
}

fn array<'a>(value: &'a Value, key: &str, what: &str) -> Result<Vec<&'a Value>, Error> {
    value.get(key).and_then(Value::as_array).map(|a| a.iter().collect()).ok_or_else(|| Error(format!("{what}: `{key}` isn't a list")))
}

fn field<'a>(value: &'a Value, key: &str, what: &str) -> Result<&'a str, Error> {
    value.get(key).and_then(Value::as_str).ok_or_else(|| Error(format!("{what} has no text `{key}`")))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn v(text: &str) -> Version {
        Version::parse(text).unwrap()
    }

    const META: &str = r#"{
      "packages": [
        {"id": "gamma-id", "name": "gamma", "version": "0.3.0", "publish": ["crates-io"]},
        {"id": "alpha-id", "name": "alpha", "version": "0.2.0", "publish": null},
        {"id": "beta-id", "name": "beta", "version": "0.1.0", "publish": []},
        {"id": "delta-id", "name": "delta", "version": "0.4.0", "publish": ["other-registry"]},
        {"id": "epsilon-id", "name": "epsilon", "version": "0.5.0"},
        {"id": "zeta-id", "name": "zeta", "version": "0.6.0", "publish": ["crates-io", "other"]}
      ],
      "workspace_members": ["alpha-id", "beta-id", "gamma-id", "delta-id", "zeta-id"]
    }"#;

    #[test]
    fn publishable_is_a_workspace_member_that_didnt_opt_out_of_crates_io() {
        // Sorted by name, as the shell listed them; epsilon isn't a member, beta opted out, delta names another
        // registry only.
        assert_eq!(
            metadata(META).unwrap(),
            [
                Crate { name: "alpha".into(), version: v("0.2.0") },
                Crate { name: "gamma".into(), version: v("0.3.0") },
                Crate { name: "zeta".into(), version: v("0.6.0") },
            ]
        );
        // `publish` absent altogether is publishable too.
        let absent = r#"{"packages":[{"id":"a","name":"alpha","version":"0.2.0"}],"workspace_members":["a"]}"#;
        assert_eq!(metadata(absent).unwrap().len(), 1);
        for bad in [
            "not json",
            "{}",
            r#"{"packages":[],"workspace_members":[3]}"#,
            r#"{"packages":[{"id":"a","name":"alpha","version":"soon"}],"workspace_members":["a"]}"#,
            r#"{"packages":[{"id":"a","name":"alpha","version":"0.2.0","publish":false}],"workspace_members":["a"]}"#,
            r#"{"packages":[{"id":"a","name":"","version":"0.2.0"}],"workspace_members":["a"]}"#,
        ] {
            assert!(metadata(bad).is_err(), "{bad}");
        }
        assert_eq!(
            metadata(r#"{"packages":[],"workspace_members":[]}"#).unwrap(),
            Vec::<Crate>::new(),
            "a workspace with none publishable"
        );
    }

    #[test]
    fn the_index_path_lays_the_name_out_lowercased() {
        for (name, want) in [
            ("a", "1/a"),
            ("ab", "2/ab"),
            ("abc", "3/a/abc"),
            ("abcd", "ab/cd/abcd"),
            ("Alpha", "al/ph/alpha"),
            ("serde-json", "se/rd/serde-json"),
        ] {
            assert_eq!(index_path(name), want, "{name}");
        }
    }

    #[test]
    fn the_versions_on_the_index_are_each_lines_vers() {
        let text = "{\"name\":\"alpha\",\"vers\":\"0.1.0\"}\n\n{\"name\":\"alpha\",\"vers\":\"0.2.0-rc.1\"}\n";
        assert_eq!(published_versions(text).unwrap(), [v("0.1.0"), v("0.2.0-rc.1")]);
        assert_eq!(published_versions("").unwrap(), Vec::<Version>::new(), "a 404 reads as no versions, the caller's fact");
        for bad in ["not json", "{\"vers\":3}", "{\"name\":\"alpha\"}", "{\"vers\":\"soon\"}"] {
            assert!(published_versions(bad).is_err(), "{bad}");
        }
        let deep = format!("{}{}", "[".repeat(200), "]".repeat(200));
        assert!(published_versions(&deep).is_err(), "past the depth a real entry nests, refused before parsing");
    }

    #[test]
    fn a_crate_answer_says_whether_the_version_is_out() {
        let text = r#"{"versions":[{"num":"0.1.0"},{"num":"0.2.0"}]}"#;
        assert!(crate_has_version(text, &v("0.2.0")).unwrap());
        assert!(!crate_has_version(text, &v("0.3.0")).unwrap());
        assert!(!crate_has_version(r#"{"versions":[]}"#, &v("0.2.0")).unwrap());
        for bad in ["{}", r#"{"versions":[{"num":"soon"}]}"#, r#"{"versions":[{"n":"0.2.0"}]}"#, "not json"] {
            assert!(crate_has_version(bad, &v("0.2.0")).is_err(), "{bad}");
        }
    }

    #[test]
    fn the_token_exchange_answers_are_read_strictly_and_never_echoed() {
        assert_eq!(oidc_url("https://oidc.example/token"), "https://oidc.example/token?audience=crates.io");
        assert_eq!(oidc_url("https://oidc.example/token?run=1"), "https://oidc.example/token?run=1&audience=crates.io");
        assert_eq!(oidc_value(r#"{"value":"jwt-1"}"#).unwrap(), "jwt-1");
        for bad in ["{}", r#"{"value":""}"#, r#"{"value":3}"#, "not json"] {
            assert!(oidc_value(bad).is_err(), "{bad}");
        }
        assert_eq!(token_request("jwt-1").unwrap(), r#"{"jwt":"jwt-1"}"#);
        assert!(token_request("").is_err());
        assert_eq!(trusted_token(r#"{"token":"tok-1"}"#).unwrap(), "tok-1");
        for bad in ["{}", r#"{"token":""}"#, r#"{"token":null}"#, "not json"] {
            assert!(trusted_token(bad).is_err(), "{bad}");
        }
        // Even a malformed answer's error carries neither secret.
        let err = trusted_token("{}").unwrap_err().to_string();
        assert!(!err.contains("tok-1") && !err.contains("jwt-1"), "{err}");
    }

    #[test]
    fn pending_is_what_the_index_doesnt_have_yet() {
        let krate = Crate { name: "alpha".into(), version: v("0.2.0") };
        assert_eq!(
            pending(&krate, &[]),
            Some(Pending { name: "alpha".into(), version: v("0.2.0"), has_earlier: false }),
            "a first release"
        );
        assert_eq!(
            pending(&krate, &[v("0.1.0")]),
            Some(Pending { name: "alpha".into(), version: v("0.2.0"), has_earlier: true }),
            "an earlier release is the semver baseline"
        );
        assert_eq!(pending(&krate, &[v("0.1.0"), v("0.2.0")]), None, "already out: a rerun publishes nothing");
        assert_eq!(
            pending(&krate, &[v("0.2.0-rc.1")]).map(|p| p.has_earlier),
            Some(true),
            "a prerelease of the same version is earlier, not this one"
        );
    }

    #[test]
    fn released_unpublished_and_semver_args_follow_the_index() {
        assert!(!released(&[]));
        assert!(released(&[v("0.1.0")]));
        let pending = [
            Pending { name: "alpha".into(), version: v("0.2.0"), has_earlier: true },
            Pending { name: "zeta".into(), version: v("0.6.0"), has_earlier: false },
        ];
        assert_eq!(unpublished(&pending), ["zeta"]);
        assert_eq!(unpublished(&[]), Vec::<&str>::new());
        assert_eq!(
            semver_args("gamma", &[v("0.3.0")], &v("0.3.0")),
            ["semver-checks", "check-release", "-p", "gamma", "--release-type", "minor"]
        );
        assert_eq!(semver_args("alpha", &[v("0.1.0")], &v("0.2.0")), ["semver-checks", "check-release", "-p", "alpha"]);
    }
}
