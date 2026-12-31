// SPDX-License-Identifier: Apache-2.0 OR MIT

//! Query crates.io for a crate's latest versions — the evidence for the
//! "latest version is packaged" checklist item. Shells out to
//! `curl` (transparent, no HTTP dependency) with a descriptive
//! User-Agent, as crates.io's data-access policy requires. Parsing is
//! pure so it can be unit-tested without a network call.

use semver::Version;

use crate::registry::Latest;

/// `curl` argv to fetch a crate's metadata JSON from the crates.io API.
/// `-f` turns an unknown crate / HTTP error into a non-zero exit; the
/// User-Agent identifies the tool per <https://crates.io/data-access>.
pub fn crates_io_argv(name: &str) -> Vec<String> {
    vec![
        "curl".into(),
        "-sf".into(),
        "-A".into(),
        "fedora-review-digest (https://github.com/michel-slm/sandogasa)".into(),
        format!("https://crates.io/api/v1/crates/{name}"),
    ]
}

/// The latest versions from a crates.io `/crates/<name>` response, out
/// of those in `versions` that are not yanked. Without any it can read,
/// what `crate` says: `max_stable_version`, falling back to `max_version`
/// then `newest_version`. `None` if the body isn't the expected JSON or
/// has no usable version.
pub fn parse_latest(json: &str) -> Option<Latest> {
    let v: serde_json::Value = serde_json::from_str(json).ok()?;
    let c = v.get("crate")?;
    let mut versions: Vec<Version> = v["versions"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|v| v["yanked"] != true)
        .filter_map(|v| Version::parse(v["num"].as_str()?).ok())
        .collect();
    versions.sort_by(Version::cmp_precedence);
    if let Some(newest) = versions.last() {
        let stable = versions.iter().rfind(|v| v.pre.is_empty());
        return Some(Latest {
            stable: stable.map(Version::to_string),
            pre_release: (!newest.pre.is_empty()).then(|| newest.to_string()),
        });
    }
    ["max_stable_version", "max_version", "newest_version"]
        .iter()
        .find_map(|k| c.get(k)?.as_str().filter(|s| !s.is_empty()))
        .map(|v| Latest::stable(v.to_string()))
}

/// Fetch and parse the latest versions (runs `curl`). `Ok(None)` when the
/// response carried no version; `Err` when curl is missing or the request
/// failed (network down, HTTP error, unknown crate).
pub fn fetch_latest(name: &str) -> Result<Option<Latest>, String> {
    crate::registry::fetch(&crates_io_argv(name), "crates.io", name, parse_latest)
}

/// Use the same response for the latest versions and the license of
/// the exact version built by Copr, which lacks an unpacked manifest. The
/// latest versions are left out for a compat package, which packages an
/// older one on purpose.
pub fn fetch_service_metadata(
    review: &mut crate::review::Review,
) -> Result<Option<Latest>, String> {
    let (name, version) = crate::review::crate_id(
        &review.spec_text,
        &review.upstream_name,
        &review.spec.version,
    );
    let compat = name != review.upstream_name;
    crate::registry::fetch(&crates_io_argv(&name), "crates.io", &name, |json| {
        review.upstream_license = version_license(json, &version);
        parse_latest(json).filter(|_| !compat)
    })
}

fn version_license(json: &str, version: &str) -> Option<String> {
    let data: serde_json::Value = serde_json::from_str(json).ok()?;
    data["versions"]
        .as_array()?
        .iter()
        .find(|v| v["num"] == version)?["license"]
        .as_str()
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn license_is_for_the_packaged_release() {
        let json = r#"{"versions":[{"num":"2","license":"MIT"},{"num":"1","license":"ISC"}]}"#;
        assert_eq!(version_license(json, "1").as_deref(), Some("ISC"));
        assert_eq!(version_license(json, "0"), None);
    }

    #[test]
    fn the_latest_versions_are_asked_of_crates_io() {
        let d =
            crate::registry::stand_in_curl(r#"echo '{"crate":{"max_stable_version":"0.8.1"}}'"#);
        assert_eq!(
            fetch_latest("trustfall_core"),
            Ok(Some(Latest::stable("0.8.1".into())))
        );
        let args = std::fs::read_to_string(d.path().join("args")).unwrap();
        assert!(
            args.trim_end()
                .ends_with("https://crates.io/api/v1/crates/trustfall_core"),
            "{args}"
        );
        let _d = crate::registry::stand_in_curl("exit 22");
        assert_eq!(
            fetch_latest("nope"),
            Err("crates.io lookup for nope failed (curl exit Some(22))".into())
        );
    }

    #[test]
    fn argv_has_useragent_and_url() {
        let a = crates_io_argv("trustfall_core");
        assert_eq!(a[0], "curl");
        assert!(a.iter().any(|x| x == "-A"));
        assert!(a.last().unwrap().ends_with("/api/v1/crates/trustfall_core"));
    }

    /// The newest of each kind, whatever order they come in; a yanked one
    /// is not a version to package, and a pre-release older than the
    /// stable version is of no interest.
    #[test]
    fn the_latest_are_picked_in_semver_order_without_yanked_ones() {
        let latest = |versions: &[(&str, bool)]| {
            let versions: Vec<_> = versions
                .iter()
                .map(|(num, yanked)| serde_json::json!({"num": num, "yanked": yanked}))
                .collect();
            let json = serde_json::json!({
                "crate": {"max_stable_version": "9.9.9"},
                "versions": versions,
            });
            let l = parse_latest(&json.to_string()).unwrap();
            (l.stable, l.pre_release)
        };
        let some = |v: &str| Some(v.to_string());
        assert_eq!(
            latest(&[
                ("7.0.0-rc.9", false),
                ("6.5.4", false),
                ("7.0.0-rc.15", false),
                ("7.0.0-rc.16", true),
                ("6.10.0", true),
            ]),
            (some("6.5.4"), some("7.0.0-rc.15"))
        );
        assert_eq!(
            latest(&[("7.0.0-rc.15", false), ("7.0.0", false), ("6.5.4", false)]),
            (some("7.0.0"), None)
        );
        assert_eq!(
            latest(&[("0.1.0-alpha.1", false)]),
            (None, some("0.1.0-alpha.1"))
        );
        // All yanked: what crates.io gives as the crate's own.
        assert_eq!(latest(&[("1.0.0", true)]), (some("9.9.9"), None));
    }

    #[test]
    fn without_a_list_the_crates_own_version_is_used() {
        let stable = |json| parse_latest(json).and_then(|l| l.stable);
        assert_eq!(
            stable(r#"{"crate": {"max_stable_version": "0.8.1", "max_version": "0.9.0-rc1"}}"#)
                .as_deref(),
            Some("0.8.1")
        );
        assert_eq!(
            stable(r#"{"crate": {"max_stable_version": null, "max_version": "0.9.0"}}"#).as_deref(),
            Some("0.9.0")
        );
        assert_eq!(parse_latest("not json"), None);
        assert_eq!(parse_latest(r#"{"errors": []}"#), None);
    }
}
