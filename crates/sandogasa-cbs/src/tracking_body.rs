// SPDX-License-Identifier: Apache-2.0 OR MIT

//! A Proposed Updates tracking issue as it is written: its title, the
//! lines of its body, and what is read of a merge request to write
//! them.
//!
//! cpu-sig-tracker files the issue in the package's SIG repo
//! (`file-issue`), and centos-contribute writes the same title and body
//! for a contributor's request in the SIG's own tracker
//! (`propose-update`), so both take them from here.
//! [`crate::tracking`] reads the lines back when a build moves.
//!
//! This module only reads text and writes it: the tools ask GitLab,
//! Jira and the CVE sources, and decide what a person is asked.

/// What the line naming where a fix taken from another distribution
/// came from starts with, in place of the MR line: such a fix opens no
/// CentOS Stream merge request.
pub const SOURCE_LINE: &str = "- **Source**:";

/// What a CVE line starts with.
pub const CVE_LINE: &str = "- **CVE**:";

/// What the line recording CVEs the update does not fix starts with:
/// those named only in the merge request's description that the person
/// filing or refreshing the issue declined, so they are not asked about
/// again.
pub const NOT_FIXED_LINE: &str = "- **Not fixed here**:";

/// What a CVE line says of a CVE no source has rated yet.
pub const UNRATED: &str = "— not rated yet";

/// How much of a description's line a question about it shows.
const CONTEXT_CHARS: usize = 100;

/// The fields [`format_body`] puts into the standardized issue body.
#[derive(Debug, Default)]
pub struct BodyFields<'a> {
    pub release: &'a str,
    pub mr_url: &'a str,
    pub mr_title: &'a str,
    pub mr_state: Option<&'a str>,
    /// The Source line's text, for a fix taken from another
    /// distribution: written instead of the MR line.
    pub source: Option<&'a str>,
    /// The Jira the RHEL issues are in, for their links:
    /// [`crate::rhel_jira::SITE`].
    pub jira_site: &'a str,
    /// `(key, status, resolution)` of each RHEL issue the MR resolves.
    pub jira: &'a [(String, Option<String>, Option<String>)],
    /// How the tool writing the body takes a RHEL issue the MR does
    /// not name, said on the JIRA line of one that names none
    /// ([`no_jira_line`]); `None` for a tool with no such way.
    pub jira_hint: Option<&'a str>,
    /// One line per CVE the change fixes ([`cve_line`]).
    pub cve_lines: &'a [String],
    /// CVEs named only in the merge request's description that the
    /// filer said the change does not fix ([`not_fixed_line`]).
    pub not_fixed: &'a [String],
    pub affected: Option<&'a str>,
    pub expected_fix: Option<&'a str>,
    /// A lead paragraph, before the lines.
    pub note: Option<&'a str>,
}

/// The CVEs [`update_cves`] found, by how sure the evidence is.
#[derive(Debug, Default, PartialEq)]
pub struct FoundCves {
    /// Named by the merge request's title, the tracking issue, or the
    /// RHEL issues' summaries or descriptions, sorted ([`sort_cves`]).
    pub certain: Vec<String>,
    /// Named only in the merge request's description, sorted, each with
    /// the description's line that names it. Prose there can mention a
    /// CVE the update does not fix, such as one whose fix it regressed,
    /// so these are asked about.
    pub unsure: Vec<(String, String)>,
}

/// Extract the final path segment of a GitLab project path —
/// by convention the package name for `rpms/<pkg>`-style
/// projects.
pub fn package_from_project(project: &str) -> Option<&str> {
    project.rsplit('/').next().filter(|s| !s.is_empty())
}

/// Scan `text` for the first RHEL-\d+ occurrence that isn't
/// embedded inside a longer word. Legacy manually-filed issues
/// (whose bodies don't match the standardized structure) still
/// resolve a JIRA key this way.
pub fn scan_rhel_key(text: &str) -> Option<String> {
    const PREFIX: &str = "RHEL-";
    let mut rest = text;
    while let Some(idx) = rest.find(PREFIX) {
        let after = &rest[idx + PREFIX.len()..];
        // Make sure the char before PREFIX (if any) isn't
        // alphanumeric — avoid matching inside longer words.
        let before_ok = idx == 0
            || !rest[..idx]
                .chars()
                .next_back()
                .is_some_and(|c| c.is_ascii_alphanumeric() || c == '-');
        let digits: String = after.chars().take_while(|c| c.is_ascii_digit()).collect();
        if before_ok && !digits.is_empty() {
            return Some(format!("{PREFIX}{digits}"));
        }
        rest = &rest[idx + PREFIX.len()..];
    }
    None
}

/// The RHEL issues a merge request resolves: the keys on its
/// `Resolves:` lines, each once, in order, as CentOS Stream's template
/// lists them, one per fix it carries; without any, the first
/// `RHEL-\d+` in its title or description, as a hand-written MR may
/// name its issue anywhere.
pub fn extract_jira_keys(title: &str, description: Option<&str>) -> Vec<String> {
    let mut keys: Vec<String> = Vec::new();
    for line in description.unwrap_or("").lines() {
        if let Some(rest) = line.trim().strip_prefix("Resolves:")
            && let Some(key) = scan_rhel_key(rest)
            && !keys.contains(&key)
        {
            keys.push(key);
        }
    }
    if keys.is_empty() {
        keys.extend(
            [Some(title), description]
                .into_iter()
                .flatten()
                .find_map(scan_rhel_key),
        );
    }
    keys
}

/// Every CVE id in `text`, upper-cased, in order of first mention.
pub fn cve_ids(text: &str) -> Vec<String> {
    let upper = text.to_ascii_uppercase();
    let mut out: Vec<String> = Vec::new();
    let mut rest = upper.as_str();
    while let Some(at) = rest.find("CVE-") {
        let tail = &rest[at + 4..];
        let year: String = tail.chars().take_while(|c| c.is_ascii_digit()).collect();
        if year.len() == 4 && tail[4..].starts_with('-') {
            let num: String = tail[5..]
                .chars()
                .take_while(|c| c.is_ascii_digit())
                .collect();
            let id = format!("CVE-{year}-{num}");
            if num.len() >= 4 && !out.contains(&id) {
                out.push(id);
            }
        }
        rest = &rest[at + 4..];
    }
    out
}

/// The CVEs named in `texts`, each once, in the order first named.
pub fn cves_in<'a>(texts: impl IntoIterator<Item = &'a str>) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for id in texts.into_iter().flat_map(cve_ids) {
        if !out.contains(&id) {
            out.push(id);
        }
    }
    out
}

/// The CVEs a RHEL issue's description sets out, as `cpu-sig-tracker
/// jira` drafts it: a section per CVE, headed `CVE-…:` when there are
/// several, each ending in the CVE's NVD link. Only those lines count,
/// so a CVE the text mentions in passing, such as an older one a fix
/// regressed, is not taken as one the update fixes.
pub fn described_cves(description: &str) -> Vec<String> {
    cves_in(description.lines().map(str::trim).filter(|l| {
        let id = l
            .strip_prefix("https://nvd.nist.gov/vuln/detail/")
            .or_else(|| l.strip_suffix(':'));
        id.is_some_and(|id| cve_ids(id) == [id.to_ascii_uppercase()])
    }))
}

/// `cves` in order of year, then number, compared as numbers:
/// CVE-2026-9999 before CVE-2026-10000. An id that is not a CVE's
/// sorts last, as it is.
pub fn sort_cves(cves: &mut [String]) {
    let key = |id: &str| {
        let mut parts = id.strip_prefix("CVE-")?.splitn(2, '-');
        let year: u32 = parts.next()?.parse().ok()?;
        let number: u64 = parts.next()?.parse().ok()?;
        Some((year, number))
    };
    cves.sort_by_key(|id| (key(id).is_none(), key(id), id.clone()));
}

/// The CVEs an update fixes: those named in `texts` (the merge request's
/// title, the tracking issue's body, the RHEL issues' summaries), then
/// those its RHEL issues' `descriptions` set out ([`described_cves`]),
/// each once, sorted ([`sort_cves`]). An update fixing several CVEs
/// names them in its RHEL issue's description, not in a title. A CVE
/// only `mr_description` names is unsure.
pub fn update_cves<'a>(
    texts: impl IntoIterator<Item = &'a str>,
    mr_description: &str,
    descriptions: impl IntoIterator<Item = &'a str>,
) -> FoundCves {
    let mut certain = cves_in(texts);
    for id in descriptions.into_iter().flat_map(described_cves) {
        if !certain.contains(&id) {
            certain.push(id);
        }
    }
    sort_cves(&mut certain);
    let mut ids: Vec<String> = cves_in([mr_description])
        .into_iter()
        .filter(|id| !certain.contains(id))
        .collect();
    sort_cves(&mut ids);
    let unsure = ids
        .into_iter()
        .map(|id| {
            let line = mr_description
                .lines()
                .map(str::trim)
                .find(|l| cve_ids(l).contains(&id))
                .unwrap_or_default();
            let line = match line.char_indices().nth(CONTEXT_CHARS) {
                Some((at, _)) => format!("{}…", &line[..at]),
                None => line.to_string(),
            };
            (id, line)
        })
        .collect();
    FoundCves { certain, unsure }
}

/// A body's line for `cve`: its severity as `rated` gives it, the level
/// (`high`) and the rating as its source words it (`Red Hat: Important
/// (CVSS 3: 7.5)`), linking Red Hat's page for the CVE, which lists the
/// advisories that fix it, and NVD's. `None` is a CVE no source has
/// rated yet.
pub fn cve_line<D: std::fmt::Display>(cve: &str, rated: Option<(&str, D)>) -> String {
    let rated = match rated {
        Some((level, rating)) => format!("{level} ({rating})"),
        None => UNRATED.trim_start_matches("— ").to_string(),
    };
    format!(
        "{CVE_LINE} [{cve}](https://access.redhat.com/security/cve/{cve}) — {rated}; \
         [NVD](https://nvd.nist.gov/vuln/detail/{cve})"
    )
}

/// The line recording that the update does not fix `cves`.
pub fn not_fixed_line(cves: &[String]) -> String {
    format!("{NOT_FIXED_LINE} {}", cves.join(", "))
}

/// Build `- **MR**: [title](url) — state` (suffix omitted when
/// state is unknown).
pub fn format_mr_line(mr_url: &str, mr_title: &str, mr_state: Option<&str>) -> String {
    match mr_state {
        Some(state) => format!("- **MR**: [{mr_title}]({mr_url}) — {state}"),
        None => format!("- **MR**: [{mr_title}]({mr_url})"),
    }
}

/// The `<status>` or `<status> (<resolution>)` text we'd put
/// after ` — ` on the JIRA line. None when no live status.
pub fn canonical_jira_suffix(status: Option<&str>, resolution: Option<&str>) -> Option<String> {
    match (status, resolution) {
        (Some(s), Some(r)) => Some(format!("{s} ({r})")),
        (Some(s), None) => Some(s.to_string()),
        (None, _) => None,
    }
}

/// The JIRA line of a merge request that names no RHEL issue. `hint`
/// is how the tool that wrote the body takes one instead (`set with
/// `--jira``), for a reader who runs that tool; `None`, for a tool
/// with no such way, says only that none was found.
pub fn no_jira_line(hint: Option<&str>) -> String {
    match hint {
        Some(hint) => format!("- **JIRA**: _(not found in MR; {hint})_"),
        None => "- **JIRA**: _(not found in MR)_".to_string(),
    }
}

/// Build `- **JIRA**: [KEY](url) — status (resolution)` with
/// graceful degradation for missing fields, linking the issue in the
/// Jira at `site`.
pub fn format_jira_line(
    site: &str,
    key: &str,
    jira_status: Option<&str>,
    jira_resolution: Option<&str>,
) -> String {
    let url = format!("{site}/browse/{key}");
    let suffix = match canonical_jira_suffix(jira_status, jira_resolution) {
        Some(s) => format!(" — {s}"),
        None => String::new(),
    };
    format!("- **JIRA**: [{key}]({url}){suffix}")
}

/// One `- **JIRA**:` line per issue, as [`format_jira_line`] writes
/// each, `(key, status, resolution)`; [`no_jira_line`], with `hint`,
/// when there is none.
pub fn format_jira_lines(
    site: &str,
    issues: &[(&str, Option<&str>, Option<&str>)],
    hint: Option<&str>,
) -> String {
    if issues.is_empty() {
        return no_jira_line(hint);
    }
    issues
        .iter()
        .map(|(key, status, resolution)| format_jira_line(site, key, *status, *resolution))
        .collect::<Vec<_>>()
        .join("\n")
}

/// The issue's title: the package and what the update does, from the
/// merge request's title. The builds are in the body; a title of
/// versions (`rsync-3.5.0-1.el10 → rsync-3.5.0-2.el10`) would not say why
/// there is an update at all.
pub fn format_title(package: &str, mr_title: &str) -> String {
    format!("{package}: {mr_title}")
}

/// The issue's body: the MR line (or the Source line), a JIRA line per
/// RHEL issue, the CVE lines, the release and the builds, after the
/// note when there is one.
pub fn format_body(f: &BodyFields<'_>) -> String {
    let affected = f.affected.unwrap_or("_(unknown)_");
    let expected_fix = f.expected_fix.unwrap_or("_(unknown)_");
    let issues: Vec<(&str, Option<&str>, Option<&str>)> = f
        .jira
        .iter()
        .map(|(k, s, r)| (k.as_str(), s.as_deref(), r.as_deref()))
        .collect();
    let (mr_line, jira_line) = match f.source {
        Some(source) => (
            format!("{SOURCE_LINE} {source}"),
            (!issues.is_empty()).then(|| format_jira_lines(f.jira_site, &issues, f.jira_hint)),
        ),
        None => (
            format_mr_line(f.mr_url, f.mr_title, f.mr_state),
            Some(format_jira_lines(f.jira_site, &issues, f.jira_hint)),
        ),
    };
    let jira_line = jira_line.map(|l| format!("{l}\n")).unwrap_or_default();

    let mut cves: String = f.cve_lines.iter().map(|l| format!("{l}\n")).collect();
    if !f.not_fixed.is_empty() {
        cves.push_str(&not_fixed_line(f.not_fixed));
        cves.push('\n');
    }
    let metadata = format!(
        "{mr_line}\n\
         {jira_line}\
         {cves}\
         - **Release**: {release}\n\
         - **Affected build**: {affected}\n\
         - **Expected fix**: {expected_fix}\n",
        release = f.release,
    );

    match f.note {
        Some(note) if !note.trim().is_empty() => format!("{}\n\n{metadata}", note.trim()),
        _ => metadata,
    }
}

/// Whether `description` names the merge request at `mr_url`: the URL,
/// ending where its number does, so `…/merge_requests/9` is not
/// `…/merge_requests/90`.
pub fn names_merge_request(description: &str, mr_url: &str) -> bool {
    description.match_indices(mr_url).any(|(at, _)| {
        !description[at + mr_url.len()..]
            .chars()
            .next()
            .is_some_and(|c| c.is_ascii_digit())
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    const SITE: &str = crate::rhel_jira::SITE;

    /// A body with nothing known but the merge request.
    fn bare<'a>() -> BodyFields<'a> {
        BodyFields {
            release: "c10s",
            mr_url: "https://example/mr",
            mr_title: "t",
            jira_site: SITE,
            ..Default::default()
        }
    }

    #[test]
    fn package_from_project_basic() {
        assert_eq!(
            package_from_project("redhat/centos-stream/rpms/xz"),
            Some("xz")
        );
    }

    #[test]
    fn package_from_project_trailing_slash_stripped() {
        // parse_mr_url already strips trailing slashes; no need to
        // handle here. Empty final segment returns None.
        assert_eq!(package_from_project("redhat/centos-stream/rpms/"), None);
    }

    #[test]
    fn package_from_project_flat() {
        assert_eq!(package_from_project("xz"), Some("xz"));
    }

    #[test]
    fn scan_rhel_key_in_title() {
        assert_eq!(
            extract_jira_keys("Fix RHEL-12345 backport", None),
            ["RHEL-12345"]
        );
    }

    #[test]
    fn scan_rhel_key_in_description_when_title_empty() {
        assert_eq!(
            extract_jira_keys("no key here", Some("see RHEL-42 for details")),
            ["RHEL-42"]
        );
    }

    #[test]
    fn scan_rhel_key_title_wins_over_description() {
        assert_eq!(
            extract_jira_keys("RHEL-1 summary", Some("actually RHEL-999")),
            ["RHEL-1"]
        );
    }

    #[test]
    fn scan_rhel_key_none_when_absent() {
        assert!(extract_jira_keys("no JIRA here", Some("nor here")).is_empty());
    }

    #[test]
    fn scan_rhel_key_ignores_embedded_in_word() {
        // "NOTRHEL-9" should not match — previous char is alnum.
        assert!(extract_jira_keys("NOTRHEL-9 thing", None).is_empty());
    }

    #[test]
    fn scan_rhel_key_requires_digits() {
        assert!(extract_jira_keys("bare RHEL- prefix", None).is_empty());
    }

    #[test]
    fn every_resolves_line_names_an_issue() {
        // CentOS Stream's template lists one per fix the MR carries.
        let description = "## Approved Development Ticket(s)\n\
                           List tickets like \"Resolves: RHEL-76229\".\n\
                           </details>\n\n\
                           Resolves: RHEL-303720\n\
                           Resolves: RHEL-303900\n\
                           Resolves: RHEL-303720\n";
        assert_eq!(
            extract_jira_keys("rsync: two fixes", Some(description)),
            ["RHEL-303720", "RHEL-303900"]
        );
    }

    #[test]
    fn scan_rhel_key_handles_url_context() {
        assert_eq!(
            extract_jira_keys("", Some("https://issues.redhat.com/browse/RHEL-7 please"),),
            ["RHEL-7"]
        );
    }

    #[test]
    fn cve_ids_are_read_upper_cased_each_once() {
        assert_eq!(
            cve_ids("freetype: Backport MR #8 for CVE-2025-27363\n- CVE-2025-27363, cve-2026-0001"),
            ["CVE-2025-27363", "CVE-2026-0001"]
        );
        assert!(cve_ids("no ids").is_empty());
        // A year alone, or a number too short to be one, is not an id.
        assert!(cve_ids("CVE-2026 and CVE-2026-12").is_empty());
    }

    #[test]
    fn cves_are_gathered_once_in_order() {
        assert_eq!(
            cves_in([
                "Fix sum2 overflow and CVE-2026-119741",
                "Resolves: RHEL-1\ncve-2026-119741, CVE-2026-2000",
            ]),
            ["CVE-2026-119741", "CVE-2026-2000"]
        );
    }

    #[test]
    fn a_rhel_issues_description_sets_out_the_cves_it_fixes() {
        // As `jira` drafts it for git's 2.52.1 update (RHEL-306261).
        let several = "Update git to 2.52.1 to address CVEs announced in https://github.blog/x/\n\
                       \n\
                       CVE-2026-111760:\n\
                       Severity: high (Red Hat: Important (CVSS 3: 8.8))\n\
                       \n\
                       https://nvd.nist.gov/vuln/detail/CVE-2026-111760\n\
                       \n\
                       CVE-2026-113408:\n\
                       Severity: medium\n\
                       \n\
                       A regression of the fix for CVE-2020-0001.\n\
                       \n\
                       https://nvd.nist.gov/vuln/detail/CVE-2026-113408\n";
        assert_eq!(
            described_cves(several),
            ["CVE-2026-111760", "CVE-2026-113408"]
        );
        // One CVE: no heading, only its NVD link.
        assert_eq!(
            described_cves("Severity: high\n\nhttps://nvd.nist.gov/vuln/detail/CVE-2026-1234\n"),
            ["CVE-2026-1234"]
        );
        // A heading that is not a CVE alone, or prose, is not one.
        assert!(described_cves("See CVE-2026-1234:\nCVE-2026-1234 is bad").is_empty());
        assert_eq!(
            update_cves(["Fix CVE-2026-113408"], "", [several]).certain,
            ["CVE-2026-111760", "CVE-2026-113408"]
        );
        assert_eq!(
            update_cves(["Fix CVE-2026-111760"], "", [several]).certain,
            ["CVE-2026-111760", "CVE-2026-113408"]
        );
    }

    #[test]
    fn a_cve_only_the_mr_description_names_is_unsure() {
        let long = "x".repeat(120);
        let found = update_cves(
            ["Fix CVE-2026-2002"],
            &format!(
                "Fixes CVE-2026-2002.\n\n  A regression of the fix for CVE-2026-1001.\n\
                 Also CVE-2025-9009 {long}"
            ),
            [],
        );
        assert_eq!(found.certain, ["CVE-2026-2002"]);
        assert_eq!(
            found.unsure,
            [
                (
                    "CVE-2025-9009".to_string(),
                    format!("Also CVE-2025-9009 {}…", &long[..81])
                ),
                (
                    "CVE-2026-1001".to_string(),
                    "A regression of the fix for CVE-2026-1001.".to_string()
                ),
            ]
        );
        // Named elsewhere too, it is certain.
        let found = update_cves(["Fix CVE-2026-2002", "CVE-2026-1001"], "CVE-2026-1001", []);
        assert!(found.unsure.is_empty());
    }

    #[test]
    fn cves_sort_by_year_then_number() {
        let mut cves: Vec<String> = [
            "CVE-2026-114466",
            "CVE-2026-111760",
            "CVE-2025-99999",
            "CVE-2026-9999",
            "not-a-cve",
            "CVE-2026-105437",
        ]
        .map(String::from)
        .to_vec();
        sort_cves(&mut cves);
        assert_eq!(
            cves,
            [
                "CVE-2025-99999",
                "CVE-2026-9999",
                "CVE-2026-105437",
                "CVE-2026-111760",
                "CVE-2026-114466",
                "not-a-cve"
            ]
        );
    }

    #[test]
    fn a_cve_line_gives_the_severity_and_links_the_advisories() {
        assert_eq!(
            cve_line(
                "CVE-2026-119741",
                Some(("high", "Red Hat: Important (CVSS 3: 7.5)"))
            ),
            "- **CVE**: [CVE-2026-119741](https://access.redhat.com/security/cve/CVE-2026-119741) \
             — high (Red Hat: Important (CVSS 3: 7.5)); \
             [NVD](https://nvd.nist.gov/vuln/detail/CVE-2026-119741)"
        );
        let unrated = cve_line("CVE-2026-1", None::<(&str, &str)>);
        assert!(unrated.contains("— not rated yet;"), "{unrated}");
        assert!(unrated.contains(UNRATED), "{unrated}");
    }

    #[test]
    fn the_not_fixed_line_lists_the_cves() {
        assert_eq!(
            not_fixed_line(&["CVE-2025-9009".into(), "CVE-2026-1001".into()]),
            "- **Not fixed here**: CVE-2025-9009, CVE-2026-1001"
        );
    }

    #[test]
    fn one_jira_line_is_written_per_issue() {
        let lines = format_jira_lines(
            "https://jira.example",
            &[
                ("RHEL-1", Some("New"), None),
                ("RHEL-2", Some("Closed"), Some("Done")),
            ],
            Some("set with `--jira`"),
        );
        assert_eq!(
            lines,
            "- **JIRA**: [RHEL-1](https://jira.example/browse/RHEL-1) — New\n\
             - **JIRA**: [RHEL-2](https://jira.example/browse/RHEL-2) — Closed (Done)"
        );
        // With no issue, the line says so, and how the tool writing it
        // takes one when it has a way.
        assert_eq!(
            format_jira_lines(SITE, &[], Some("set with `--jira`")),
            "- **JIRA**: _(not found in MR; set with `--jira`)_"
        );
        assert_eq!(
            format_jira_lines(SITE, &[], None),
            "- **JIRA**: _(not found in MR)_"
        );
        // A resolution without a status says nothing.
        assert_eq!(canonical_jira_suffix(None, Some("Done")), None);
    }

    #[test]
    fn the_title_says_what_the_update_does_whatever_the_builds() {
        assert_eq!(
            format_title(
                "rsync",
                "Fix denial of service via crafted checksums (CVE-2026-119741)"
            ),
            "rsync: Fix denial of service via crafted checksums (CVE-2026-119741)"
        );
    }

    #[test]
    fn format_body_full() {
        let body = format_body(&BodyFields {
            mr_url: "https://gitlab.com/redhat/centos-stream/rpms/xz/-/merge_requests/42",
            mr_title: "Fix CVE-2026-0001",
            mr_state: Some("opened"),
            jira: &[(
                "RHEL-12345".to_string(),
                Some("In Progress".to_string()),
                None,
            )],
            affected: Some("xz-5.4-1.el10"),
            expected_fix: Some("xz-5.6-1.el10"),
            ..bare()
        });
        assert!(
            !body.contains("##"),
            "body should not contain heading: {body}"
        );
        assert!(body.contains(
            "- **MR**: [Fix CVE-2026-0001](https://gitlab.com/redhat/centos-stream/rpms/xz/-/merge_requests/42) — opened"
        ));
        let expected = format!("- **JIRA**: [RHEL-12345]({SITE}/browse/RHEL-12345) — In Progress");
        assert!(body.contains(&expected), "{body}");
        assert!(body.contains("- **Release**: c10s"));
        assert!(body.contains("- **Affected build**: xz-5.4-1.el10"));
        assert!(body.contains("- **Expected fix**: xz-5.6-1.el10"));
        // Separate Status line is no longer emitted — state
        // lives on the MR line, JIRA status on the JIRA line.
        assert!(
            !body.contains("- **Status**:"),
            "body should not contain a standalone Status line: {body}",
        );
    }

    #[test]
    fn format_body_without_jira() {
        let body = format_body(&bare());
        assert!(body.contains("- **Affected build**: _(unknown)_"));
        assert!(body.contains("- **Expected fix**: _(unknown)_"));
        assert!(body.contains("- **JIRA**: _(not found in MR)_\n"), "{body}");
        let hinted = format_body(&BodyFields {
            jira_hint: Some("set with `--jira`"),
            ..bare()
        });
        assert!(
            hinted.contains("- **JIRA**: _(not found in MR; set with `--jira`)_\n"),
            "{hinted}"
        );
        // MR state suffix is omitted when unknown.
        assert!(body.contains("- **MR**: [t](https://example/mr)\n"));
    }

    #[test]
    fn format_body_with_resolved_jira_shows_resolution() {
        let body = format_body(&BodyFields {
            mr_state: Some("merged"),
            jira: &[(
                "RHEL-1".to_string(),
                Some("Closed".to_string()),
                Some("Done".to_string()),
            )],
            ..bare()
        });
        assert!(body.contains("- **MR**: [t](https://example/mr) — merged"));
        let expected = format!("- **JIRA**: [RHEL-1]({SITE}/browse/RHEL-1) — Closed (Done)");
        assert!(body.contains(&expected), "{body}");
    }

    #[test]
    fn format_body_with_jira_key_but_no_summary() {
        let body = format_body(&BodyFields {
            jira: &[("RHEL-1".to_string(), None, None)],
            ..bare()
        });
        let expected = format!("- **JIRA**: [RHEL-1]({SITE}/browse/RHEL-1)\n");
        assert!(body.contains(&expected), "{body}");
    }

    #[test]
    fn format_body_prepends_note() {
        let body = format_body(&BodyFields {
            note: Some("Tracking for SIG decision 2026-04-22."),
            ..bare()
        });
        assert!(body.starts_with("Tracking for SIG decision 2026-04-22.\n\n- **MR**:"));
    }

    #[test]
    fn format_body_ignores_empty_note() {
        let body = format_body(&BodyFields {
            note: Some("   \n\t"),
            ..bare()
        });
        assert!(body.starts_with("- **MR**:"));
    }

    #[test]
    fn format_body_trims_note_whitespace() {
        let body = format_body(&BodyFields {
            note: Some("  leading and trailing  \n\n"),
            ..bare()
        });
        assert!(body.starts_with("leading and trailing\n\n- **MR**:"));
    }

    #[test]
    fn cve_lines_follow_the_jira_lines() {
        let line = cve_line("CVE-2026-119741", None::<(&str, &str)>);
        let jira = [("RHEL-1".to_string(), Some("New".to_string()), None)];
        let body = format_body(&BodyFields {
            mr_state: Some("opened"),
            jira: &jira,
            cve_lines: std::slice::from_ref(&line),
            ..bare()
        });
        assert!(
            body.contains(&format!("— New\n{line}\n- **Release**: c10s\n")),
            "{body}"
        );
        // CVEs the filer declined follow the CVE lines.
        let body = format_body(&BodyFields {
            mr_state: Some("opened"),
            jira: &jira,
            cve_lines: std::slice::from_ref(&line),
            not_fixed: &["CVE-2026-1001".to_string()],
            ..bare()
        });
        assert!(
            body.contains(&format!(
                "{line}\n- **Not fixed here**: CVE-2026-1001\n- **Release**: c10s\n"
            )),
            "{body}"
        );
    }

    #[test]
    fn an_imported_fix_names_its_source_in_place_of_the_mr() {
        let source = "Fix taken from AlmaLinux https://git.almalinux.org/rpms/ghostscript/commit/1a49561103; no Stream merge request opened";
        let body = format_body(&BodyFields {
            source: Some(source),
            ..bare()
        });
        assert!(
            body.contains(&format!("- **Source**: {source}\n")),
            "{body}"
        );
        assert!(!body.contains("- **MR**:"), "{body}");
        assert!(!body.contains("- **JIRA**:"), "{body}");
        // A RHEL issue, when there is one, is still listed.
        let body = format_body(&BodyFields {
            source: Some(source),
            jira: &[("RHEL-9".into(), None, None)],
            ..bare()
        });
        assert!(body.contains("- **JIRA**:"), "{body}");
        assert!(body.contains("RHEL-9"), "{body}");
    }

    /// The whole body, as cpu-sig-tracker filed it for jq's update
    /// (`CentOS/proposed_updates/rpms/jq#1`): a change here that moves a
    /// byte of it changes what both tools file, and what `status` and
    /// [`crate::tracking`] read back.
    #[test]
    fn the_body_is_the_one_tracking_issues_carry() {
        let cve = cve_line(
            "CVE-2026-32316",
            Some(("medium", "Red Hat: Moderate (CVSS 3: 6.8)")),
        );
        let body = format_body(&BodyFields {
            release: "c10s",
            mr_url: "https://gitlab.com/redhat/centos-stream/rpms/jq/-/merge_requests/32",
            mr_title: "Fix CVE-2026-32316 heap buffer overflow in jvp_string_append",
            mr_state: Some("opened"),
            source: None,
            jira_site: SITE,
            jira: &[("RHEL-320726".to_string(), Some("New".to_string()), None)],
            jira_hint: Some("set with `--jira`"),
            cve_lines: std::slice::from_ref(&cve),
            not_fixed: &[],
            affected: Some("jq-1.7.1-13.el10"),
            expected_fix: None,
            note: None,
        });
        assert_eq!(
            body,
            "- **MR**: [Fix CVE-2026-32316 heap buffer overflow in jvp_string_append]\
             (https://gitlab.com/redhat/centos-stream/rpms/jq/-/merge_requests/32) — opened\n\
             - **JIRA**: [RHEL-320726](https://redhat.atlassian.net/browse/RHEL-320726) — New\n\
             - **CVE**: [CVE-2026-32316](https://access.redhat.com/security/cve/CVE-2026-32316) \
             — medium (Red Hat: Moderate (CVSS 3: 6.8)); \
             [NVD](https://nvd.nist.gov/vuln/detail/CVE-2026-32316)\n\
             - **Release**: c10s\n\
             - **Affected build**: jq-1.7.1-13.el10\n\
             - **Expected fix**: _(unknown)_\n"
        );
        assert!(crate::tracking::tracks_proposed_branch(
            &["c10s".to_string()],
            &body,
            "c10s-proposed-RHEL-320726"
        ));
        assert_eq!(
            crate::tracking::tracked_mr_url(&body),
            Some("https://gitlab.com/redhat/centos-stream/rpms/jq/-/merge_requests/32")
        );
    }

    #[test]
    fn a_description_names_a_merge_request_by_its_whole_url() {
        let url = "https://gitlab.com/redhat/centos-stream/rpms/rsync/-/merge_requests/9";
        assert!(names_merge_request(
            &format!("- **MR**: [x]({url}) — opened"),
            url
        ));
        assert!(names_merge_request(&format!("see {url}"), url));
        // Merge request 90 is another one.
        assert!(!names_merge_request(
            &format!("- **MR**: [x]({url}0) — opened"),
            url
        ));
        // Named once as another and once as itself, it is named.
        assert!(names_merge_request(&format!("{url}0 and {url}."), url));
        assert!(!names_merge_request("no merge request here", url));
    }
}
