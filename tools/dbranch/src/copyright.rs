// SPDX-License-Identifier: Apache-2.0 OR MIT

//! Checking `debian/copyright` against the source, and the placeholders
//! the tools that write it leave behind.
//!
//! `licenserecon` compares the file against `licensecheck` and exits
//! non-zero when they disagree about a license. `cme update
//! dpkg-copyright` reconciles an existing file; `decopy` writes one
//! from scratch. Neither produces something uploadable unreviewed:
//! both leave placeholders where they could not tell, and
//! `licenserecon` passes them, because a placeholder is not a license
//! disagreement.
//!
//! Where the tools come from, and what documents them:
//!
//! - `cme` (packages cme and libconfig-model-dpkg-perl, which holds
//!   the dpkg-copyright model) and `licensecheck`, which `lrc` runs,
//!   are in the Developer's Reference appendix "Overview of Debian
//!   Maintainer Tools". Its checklist for sponsoring a new package asks
//!   for `licensecheck` to be run and `debian/copyright` checked.
//! - `lrc` (package licenserecon) and `decopy` (package decopy) are in
//!   neither Policy nor the Developer's Reference, and ship no man
//!   page. The Debian wiki's CopyrightReviewTools page lists them, with
//!   `cme` and `licensecheck`.
//! - `dfsg-author-check` (package of the same name, from the DFSG team)
//!   has a man page. It lists the copyright holders in the source that
//!   `debian/copyright` does not name, which `lrc` does not look at.
//!   `decopy` does that where it is not installed.
//! - The file itself: Debian Policy, "Copyright information" and
//!   "Machine-readable copyright information", and DEP-5.
//!
//! The stage's warnings are [`Finding`]s, so each names these sources
//! through [`crate::cite`] the way `dbranch check`'s findings do.

use crate::bts::printable;
use crate::check::{Finding, Severity};

/// Placeholders the generators leave for a human, as the exact strings
/// they write.
///
/// `cme` writes `no-info-found` where it found no copyright holder;
/// `decopy` writes `Source: TODO`. `FIXME` is neither tool's, but it
/// is what a packager leaves themselves, and it means the same here.
const PLACEHOLDERS: [&str; 3] = ["no-info-found", "TODO", "FIXME"];

/// The placeholders present in a `debian/copyright`, each named once,
/// in the order listed.
///
/// Worth reporting separately from `licenserecon`'s verdict: a file
/// can satisfy it and still say `no-info-found`, which is a statement
/// about somebody else's copyright that nobody has checked.
pub fn placeholders(text: &str) -> Vec<&'static str> {
    PLACEHOLDERS
        .into_iter()
        .filter(|p| text.contains(p))
        .collect()
}

/// What to say about the placeholders in a file, or `None` when it has
/// none.
pub fn placeholder_warning(text: &str) -> Option<String> {
    let found = placeholders(text);
    if found.is_empty() {
        return None;
    }
    Some(format!(
        "debian/copyright still says {} — that is a claim about somebody's \
         copyright that no tool could settle, so it needs a person before upload",
        found.join(" and ")
    ))
}

/// The copyright holders a DEP-5 file names, one per entry, with the
/// years stripped.
///
/// A `Copyright:` field holds one holder per line and continues onto
/// indented lines, so the second and later holders are continuations
/// -- which is how `fennel.lua`'s author hid in plain sight on
/// fnlfmt: a grep for `^Copyright:` sees the first name only.
pub fn holders(text: &str) -> Vec<String> {
    let mut out = Vec::new();
    for line in copyright_lines(text) {
        let name = holder_name(line);
        if !name.is_empty() && !out.contains(&name) {
            out.push(name);
        }
    }
    out
}

/// Every `Copyright:` field's value, one entry per line, continuations
/// included -- the lines both the holder and the year questions are
/// asked of.
fn copyright_lines(text: &str) -> Vec<&str> {
    let mut out = Vec::new();
    let mut in_field = false;
    for line in text.lines() {
        if let Some(value) = line.strip_prefix("Copyright:") {
            in_field = true;
            out.push(value);
        } else if in_field && (line.starts_with(' ') || line.starts_with('\t')) {
            out.push(line);
        } else {
            in_field = false;
        }
    }
    out
}

/// The latest year a copyright file claims, or `None` when it claims
/// an open-ended span.
///
/// `2020-present` is the form Debian copyright files use for "still
/// going", and a file saying that cannot go out of date -- so it is
/// not a year, it is an answer to the question.
pub fn latest_year(text: &str) -> Option<u32> {
    // The `Files: debian/*` stanza is the packaging's own copyright,
    // and it is current by construction -- the packager just edited
    // it. Counting it hides the question being asked: fnlfmt claimed
    // 2024 for upstream's files while that stanza said 2026, and a
    // comparison of whole-file maxima saw nothing wrong.
    let lines: Vec<&str> = text
        .split("\n\n")
        .filter(|para| {
            !para.lines().any(|l| {
                l.strip_prefix("Files:")
                    .is_some_and(|f| f.trim().starts_with("debian/"))
            })
        })
        .flat_map(copyright_lines)
        .collect();
    if lines.iter().any(|l| l.to_lowercase().contains("present")) {
        return None;
    }
    lines
        .iter()
        .flat_map(|l| {
            l.split(|c: char| !c.is_ascii_digit())
                .filter(|w| w.len() == 4)
                .filter_map(|w| w.parse::<u32>().ok())
        })
        .filter(|y| (1970..=2200).contains(y))
        .max()
}

/// `(claimed, found)` when a scan of the source mentions a year the
/// copyright file does not reach.
///
/// The year is the half `licenserecon` and the holder comparison both
/// miss: a file crediting the right people under the right license
/// still goes stale every January, and the release that ships it says
/// so. fnlfmt claimed 2019-2024 while its own README said 2026.
pub fn stale_years(existing: &str, generated: &str) -> Option<(u32, u32)> {
    let claimed = latest_year(existing)?;
    let found = latest_year(generated)?;
    (found > claimed).then_some((claimed, found))
}

/// One holder entry with the years and their punctuation removed:
/// `© 2019-2024 fnlfmt contributors` and `2019-2024, fnlfmt
/// contributors` both become `fnlfmt contributors`, so two files
/// written in different styles can still be compared.
fn holder_name(entry: &str) -> String {
    entry
        .split_whitespace()
        .filter(|w| !is_years(w.trim_matches(|c: char| !c.is_alphanumeric())))
        .map(|w| w.trim_start_matches(['©', ',']).trim_matches(','))
        .filter(|w| !w.is_empty() && !w.eq_ignore_ascii_case("(c)"))
        .collect::<Vec<_>>()
        .join(" ")
        .trim()
        .to_string()
}

/// Whether a word is a year or a span of them rather than part of a
/// name: `2019`, `2019-2024`, and the `2020-present` that Debian
/// copyright files write, which is not all digits and so needs saying
/// explicitly.
fn is_years(word: &str) -> bool {
    if word.is_empty() {
        return true;
    }
    word.split('-').all(|part| {
        !part.is_empty() && (part.chars().all(|c| c.is_ascii_digit()) || part == "present")
    })
}

/// Holders the generated file names that the existing one never
/// mentions anywhere.
///
/// One-directional on purpose. The question is "whose copyright is
/// not written down", and a holder the existing file has but the scan
/// missed is the ordinary case -- a tool that cannot read a header is
/// not evidence of anything. Matched by name against the whole file
/// rather than against its holder list, because the name may be
/// recorded as an `Upstream-Contact` instead, and that counts.
pub fn unattributed(existing: &str, generated: &str) -> Vec<String> {
    let haystack = existing.to_lowercase();
    holders(generated)
        .into_iter()
        .filter(|h| !haystack.contains(&h.to_lowercase()))
        .collect()
}

/// What `dfsg-author-check -json` prints, as far as it is used here.
#[derive(Debug, Default, serde::Deserialize)]
#[serde(default)]
struct AuthorReport {
    /// The holders `debian/copyright` names.
    declared: Vec<String>,
    /// Holders in the source that match none of them.
    missing: Vec<AuthorHolder>,
    /// Holders in the source that only resemble one of them.
    possible: Vec<AuthorHolder>,
    warnings: Vec<String>,
}

#[derive(Debug, Default, serde::Deserialize)]
#[serde(default)]
struct AuthorHolder {
    holder: String,
    /// Where the holder was found, as `path:line`.
    files: Vec<String>,
    might_be: Vec<String>,
}

impl AuthorHolder {
    /// The holder and the first places naming it. All of it comes
    /// from upstream's files, and `-json` carries it as it is there,
    /// so whatever would drive the terminal is left out.
    fn line(&self) -> String {
        const SHOWN: usize = 3;
        let mut line = format!("{}: ", self.holder);
        line.push_str(&self.files[..self.files.len().min(SHOWN)].join(", "));
        if self.files.len() > SHOWN {
            line.push_str(&format!(" and {} more", self.files.len() - SHOWN));
        }
        if !self.might_be.is_empty() {
            line.push_str(&format!(" (might be {})", self.might_be.join(" or ")));
        }
        printable(&line)
    }
}

/// The findings in what `dfsg-author-check -json` printed, or why
/// there are none to read. It exits 1 when a holder is missing and 2
/// when it could not check, with the reason as its only output.
pub fn author_findings(code: i32, output: &str) -> Result<Vec<Finding>, String> {
    if !matches!(code, 0 | 1) {
        return Err(printable(output.trim()));
    }
    let report: AuthorReport = serde_json::from_str(output)
        .map_err(|e| format!("could not read dfsg-author-check's report: {e}"))?;
    for warning in &report.warnings {
        eprintln!("note: dfsg-author-check: {}", printable(warning));
    }
    let lines = |holders: &[AuthorHolder]| holders.iter().map(AuthorHolder::line).collect();
    let mut findings = Vec::new();
    // Nothing to compare with, so every holder would be reported.
    if report.declared.is_empty() && !report.missing.is_empty() {
        findings.push(Finding::new(
            "copyright-holders-undeclared",
            Severity::Warning,
            format!(
                "debian/copyright has no Copyright field naming a holder, so it \
                 may not be in the machine-readable format. The source names \
                 {}, and none could be compared with it.",
                count(report.missing.len())
            ),
        ));
        return Ok(findings);
    }
    if !report.missing.is_empty() {
        findings.push(
            Finding::new(
                "copyright-holder-unattributed",
                Severity::Warning,
                format!(
                    "the source names {} that debian/copyright does not. The \
                     command below prints paragraphs to add; check the license \
                     in them, which is copied from the entry covering the file \
                     now.",
                    count(report.missing.len())
                ),
            )
            .with_items(lines(&report.missing))
            .with_command("dfsg-author-check -dep5".to_string()),
        );
    }
    if !report.possible.is_empty() {
        findings.push(
            Finding::new(
                "copyright-holder-near-match",
                Severity::Note,
                format!(
                    "the source names {} that debian/copyright may have under \
                     another spelling",
                    count(report.possible.len())
                ),
            )
            .with_items(lines(&report.possible))
            .with_command("dfsg-author-check".to_string()),
        );
    }
    Ok(findings)
}

/// Whether `findings` say that `debian/copyright` names no holder, so
/// that none could be compared.
pub fn none_compared(findings: &[Finding]) -> bool {
    findings
        .iter()
        .any(|f| f.check == "copyright-holders-undeclared")
}

fn count(holders: usize) -> String {
    match holders {
        1 => "1 copyright holder".to_string(),
        n => format!("{n} copyright holders"),
    }
}

/// `lrc` found a license debian/copyright does not declare, or the
/// reverse, with the two commands that can reconcile it.
pub fn mismatch_finding(cme: &str, decopy: &str) -> Finding {
    Finding::new(
        "copyright-license-mismatch",
        Severity::Warning,
        format!(
            "debian/copyright disagrees with the source; {cme} reconciles what \
             is there, {decopy} regenerates it from a scan"
        ),
    )
}

/// Whether a `debian/copyright` is in the machine-readable format,
/// which `cme` and `lrc` need and Policy leaves optional: its header
/// paragraph has a `Format` field (`Format-Specification` in old ones).
pub fn is_machine_readable(text: &str) -> bool {
    text.lines()
        .filter_map(|line| line.split_once(':'))
        .any(|(name, _)| {
            name.eq_ignore_ascii_case("Format") || name.eq_ignore_ascii_case("Format-Specification")
        })
}

/// The findings in what `cme check dpkg-copyright` printed, a line per
/// item, or why there are none to read.
///
/// The status doesn't tell a bad file from a `cme` that could not run:
/// it exits 0 after a warning, such as a field given twice, and with
/// 2, 25 or 255 after an error, such as a missing field, a line that
/// is no field or an undeclared license, but also with 255 without the
/// dpkg-copyright model. So a failure is told by what Perl says of it.
///
/// Its `INFO:` lines are not about the file: 1.049 prints six about
/// its own model for every package. It colors some of the rest, even
/// in a pipe.
pub fn cme_findings(code: i32, output: &str) -> Result<Vec<Finding>, String> {
    let output = anstream::adapter::strip_str(output).to_string();
    let lines: Vec<String> = output
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty() && !line.starts_with("INFO:"))
        .map(printable)
        .collect();
    if code != 0 {
        // A missing model or Perl module, or one built for another Perl.
        let not_run = lines.iter().find(|line| {
            ["Can't locate ", "Can't load ", "Perl API version "]
                .iter()
                .any(|start| line.starts_with(start))
        });
        if let Some(line) = not_run {
            return Err(format!("cme failed (exit {code}): {line}"));
        }
        if lines.is_empty() {
            return Err(format!("cme failed (exit {code})"));
        }
    }
    if lines.is_empty() {
        return Ok(Vec::new());
    }
    Ok(vec![
        Finding::new(
            "copyright-syntax",
            Severity::Warning,
            "cme reports problems in debian/copyright's format:".to_string(),
        )
        .with_items(lines)
        .with_command(crate::plan::cme_check_copyright_argv().join(" ")),
    ])
}

/// The findings in what `lrc` printed, a file per item, or why there
/// are none to read. It exits 3 when a license differs, and 1 when it
/// could not run, with the reason among its progress lines and before
/// its whole help text. It exits 0 when `licensecheck` could not run,
/// or the source could not be read, and says that nothing differs.
pub fn license_findings(code: i32, output: &str) -> Result<Vec<Finding>, String> {
    let lines = output
        .lines()
        .map(str::trim)
        .filter(|line| !line.ends_with("....") && !line.contains("Versions:"));
    if code != 3 {
        let failed = lines
            .clone()
            .find(|line| line.starts_with("Failed to "))
            .filter(|_| code == 0);
        if code == 0 && failed.is_none() {
            return Ok(Vec::new());
        }
        return Err(
            match failed.or(lines.clone().find(|line| !line.is_empty())) {
                Some(line) => format!("lrc failed (exit {code}): {}", printable(line)),
                None => format!("lrc failed (exit {code})"),
            },
        );
    }
    // Options in debian/lrc.config change the output: the table's
    // heading is `d/copyright      | licensecheck`, or `| grep` with
    // --grep. --long lists the files that agree too.
    let mut rows: Vec<String> = lines
        .clone()
        .skip_while(|line| !(line.contains("d/copyright") && line.contains('|')))
        .skip(1)
        .filter(|line| !line.is_empty() && !same_license(line))
        .map(printable)
        .collect();
    if rows.is_empty() {
        // --format prints the two licenses and the file on a line each,
        // and an empty line after them.
        let lines: Vec<&str> = lines.collect();
        rows = lines
            .split(|line| line.is_empty())
            .filter_map(|group| match group {
                [declared, found, file] if declared != found => {
                    Some(printable(&format!("{declared} | {found} {file}")))
                }
                _ => None,
            })
            .collect();
    }
    Ok(vec![
        Finding::new(
            "copyright-license-mismatch",
            Severity::Warning,
            "debian/copyright gives another license for these files than \
             lrc finds in them. Each line has debian/copyright's \
             license, the one found, and the file. lrc can misread a \
             notice, so look at the file first; `dbranch update --stage \
             copyright` offers to reconcile debian/copyright."
                .to_string(),
        )
        .with_items(rows)
        .with_command(crate::plan::lrc_argv().join(" ")),
    ])
}

/// Whether a row of `lrc`'s table, `<declared> | <found> <file>`, has
/// the same license twice. The one found is longer when what follows
/// the declared one goes on with it, as in `GPL-2 and Expat`.
fn same_license(row: &str) -> bool {
    let Some((declared, rest)) = row.split_once('|') else {
        return false;
    };
    rest.trim_start()
        .strip_prefix(declared.trim())
        .filter(|rest| rest.starts_with(' '))
        .and_then(|rest| rest.split_whitespace().next())
        .is_some_and(|word| !["and", "or", "with"].contains(&word))
}

/// [`placeholder_warning`] as a finding.
pub fn placeholder_finding(text: &str) -> Option<Finding> {
    placeholder_warning(text)
        .map(|warning| Finding::new("copyright-placeholder", Severity::Warning, warning))
}

/// [`stale_years`] as a finding.
pub fn stale_years_finding(existing: &str, generated: &str) -> Option<Finding> {
    let (claimed, found) = stale_years(existing, generated)?;
    Some(Finding::new(
        "copyright-years-stale",
        Severity::Warning,
        format!(
            "debian/copyright claims {claimed} at the latest, and the source \
             mentions {found}. A file crediting the right people under the \
             right license still goes stale every January."
        ),
    ))
}

/// [`unattributed`] as a finding, pointing at the scan to compare
/// with (`scan`, relative to the packaging repository).
pub fn unattributed_finding(existing: &str, generated: &str, scan: &str) -> Option<Finding> {
    let missing = unattributed(existing, generated);
    if missing.is_empty() {
        return None;
    }
    Some(Finding::new(
        "copyright-holder-unattributed",
        Severity::Warning,
        format!(
            "the source names {}, which debian/copyright does not. Compare it \
             with {scan} -- that scan is a guess, junk entries and all, so read \
             it rather than copy it.",
            missing.join(" and ")
        ),
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Trimmed from licenserecon 20.1's output for drgn, exit 3.
    const LRC: &str = "\
en: Versions: licenserecon '20.1'  licensecheck '3.3.9-1'

Parsing Source Tree  ....
Reading d/copyright  ....
Running licensecheck ....

d/copyright      | licensecheck

LGPL-2.1+        | Apache-2.0        docs/exts/details.py
LGPL-2.1+        | GPL-3             vmtest/prune.py

";

    /// The start of its output for a free-form file, exit 1; its help
    /// text, with a sample table in it, follows.
    const LRC_FREE_FORM: &str = "\
en: Versions: licenserecon '20.1'  licensecheck '3.3.9-1'

Parsing Source Tree  ....
Reading d/copyright  ....
Invalid DEP-5 header in debian/copyright
Failed to process debian/copyright

licenserecon: Check licenses in debian/copyright against licensecheck or grep.

        debian/copyright| licensecheck

        LGPL-2.1+       | GPL-2+       test/src/config/chan.c
";

    /// Trimmed from 0.1.9's report on libkdumpfile 0.5.6-1, with a
    /// near match added from a small tree of its own.
    const AUTHORS: &str = r#"{
      "copyright_files": ["debian/copyright"],
      "declared": ["Free Software Foundation, Inc"],
      "files_scanned": 553,
      "files_cut": 0,
      "missing": [
        {"holder": "Olaf Mandel <olaf@mandel.name>",
         "files": ["m4/ax_prog_doxygen.m4:93"]},
        {"holder": "Oren Ben-Kiki <oren@ben-kiki.org>",
         "files": ["a.m4:1", "b.m4:2", "c.m4:3", "d.m4:4", "e.m4:5"]}
      ],
      "possible": [
        {"holder": "Free Software Foundation Europe", "files": ["src/x.mk:1"],
         "might_be": ["Free Software Foundation, Inc"]}
      ],
      "known": [],
      "ignored": [],
      "stanzas": []
    }"#;

    #[test]
    fn each_missing_holder_is_a_line_with_where_it_was_found() {
        let found = author_findings(1, AUTHORS).unwrap();
        assert_eq!(found.len(), 2);
        assert_eq!(found[0].severity, Severity::Warning);
        assert_eq!(
            found[0].items,
            [
                "Olaf Mandel <olaf@mandel.name>: m4/ax_prog_doxygen.m4:93",
                "Oren Ben-Kiki <oren@ben-kiki.org>: a.m4:1, b.m4:2, c.m4:3 and 2 more",
            ]
        );
        assert_eq!(found[1].severity, Severity::Note);
        assert_eq!(
            found[1].items,
            [
                "Free Software Foundation Europe: src/x.mk:1 (might be Free Software Foundation, Inc)"
            ]
        );
        let text = crate::check::render(&found);
        assert!(
            text.contains("\n    - Olaf Mandel <olaf@mandel.name>: m4/"),
            "{text}"
        );
        assert!(text.contains("\n    dfsg-author-check -dep5\n"), "{text}");
    }

    /// Without a machine-readable debian/copyright every holder is
    /// "missing", which says nothing about any of them.
    #[test]
    fn a_file_naming_no_holder_is_one_finding_not_one_per_holder() {
        let report = AUTHORS.replace(
            "\"declared\": [\"Free Software Foundation, Inc\"]",
            "\"declared\": []",
        );
        let found = author_findings(1, &report).unwrap();
        assert_eq!(found.len(), 1);
        assert!(none_compared(&found));
        assert!(found[0].message.contains("2 copyright holders"));
    }

    /// The report is read from upstream's files, which anyone can
    /// have written.
    #[test]
    fn a_name_cannot_drive_the_terminal() {
        let report = r#"{"declared": ["A"], "missing": [
            {"holder": "Evil \u001b[2J\u001b]0;pwn\u0007 \u202eName", "files": ["a.c:1"]}]}"#;
        let found = author_findings(1, report).unwrap();
        let line = &found[0].items[0];
        assert!(
            !line.chars().any(|c| c.is_control() || c == '\u{202e}'),
            "{line:?}"
        );
        assert!(line.contains("Evil") && line.contains("Name: a.c:1"));
    }

    #[test]
    fn a_check_that_could_not_run_says_why() {
        assert!(author_findings(0, "{}").unwrap().is_empty());
        assert_eq!(
            author_findings(2, "dfsg-author-check: no debian/copyright found in .\n").unwrap_err(),
            "dfsg-author-check: no debian/copyright found in ."
        );
        let err = author_findings(0, "nonsense").unwrap_err();
        assert!(err.contains("could not read"), "{err}");
    }

    /// The two the generators actually write, measured: cme leaves
    /// `Copyright: no-info-found` for a file it could not attribute,
    /// decopy leaves `Source: TODO`.
    /// The shape fnlfmt had, which is the reason this exists: decopy
    /// puts both holders in one Files: * paragraph, and the second is
    /// a continuation line, so anything reading `^Copyright:` alone
    /// sees John Sample and misses the contributors -- or, on the
    /// committed file, sees the contributors and misses nobody.
    #[test]
    fn holders_include_the_continuation_lines() {
        let generated = "Files: *\nCopyright: John Sample\n           2019-2024, foofmt \
                         contributors\nLicense: Expat\n";
        assert_eq!(holders(generated), ["John Sample", "foofmt contributors"]);
        let committed = "Files: *\nCopyright: © 2019-2024 foofmt contributors\nLicense: Expat\n";
        assert_eq!(holders(committed), ["foofmt contributors"]);
    }

    /// Years and their punctuation differ between the two files and
    /// mean nothing here, so they come off before anything is
    /// compared.
    #[test]
    fn years_and_symbols_are_not_part_of_a_name() {
        assert_eq!(
            holder_name("© 2019-2024 foofmt contributors"),
            "foofmt contributors"
        );
        assert_eq!(
            holder_name("2019-2024, foofmt contributors"),
            "foofmt contributors"
        );
        assert_eq!(holder_name("  John Sample  "), "John Sample");
        assert_eq!(holder_name("2019-2026"), "");
        // Debian copyright files write open-ended spans this way, and
        // `2020-present` is not all digits -- damo's file is written
        // like that, and the year rode along in the name until it was.
        assert_eq!(
            holder_name("2020-present SeongJae Park <sjp38.park@gmail.com>"),
            "SeongJae Park <sjp38.park@gmail.com>"
        );
        assert_eq!(holder_name("2020-present"), "");
    }

    /// A package whose copyright is complete says nothing at all --
    /// damo, whose two holders both appear, written `2020-present`
    /// against the scan's `2020,`. A check that only ever fires
    /// cannot be told from a broken one.
    #[test]
    fn a_complete_copyright_reports_nothing() {
        let existing = "Files: *\nCopyright:\n 2020-present SeongJae Park <sjp38@x.invalid>\n\
                        License: GPL-2\n\nFiles: debian/*\nCopyright:\n 2023-present Michel \
                        Lind <m@x.invalid>\nLicense: GPL-2\n";
        let scanned = "Files: *\nCopyright: 2020, SeongJae Park <sjp38@x.invalid>\nLicense: \
                       GPL-2\n\nFiles: debian/*\nCopyright: 2023, Michel Lind <m@x.invalid>\n\
                       License: GPL-2\n";
        assert_eq!(
            holders(existing),
            [
                "SeongJae Park <sjp38@x.invalid>",
                "Michel Lind <m@x.invalid>"
            ]
        );
        assert!(unattributed(existing, scanned).is_empty());
    }

    /// What the check reports: a holder the scan found and the file
    /// never mentions. The answer here is John Sample alone -- the
    /// contributors line is worded differently in each file but the
    /// name is there, so it is not flagged.
    #[test]
    fn only_the_unmentioned_holder_is_reported() {
        let generated = "Copyright: John Sample\n           2019-2024, foofmt contributors\n";
        let committed = "Upstream-Contact: Jane Example <jane@example.org>\n\nFiles: *\n\
                         Copyright: © 2019-2024 foofmt contributors\n";
        assert_eq!(unattributed(committed, generated), ["John Sample"]);
        // A name recorded only as Upstream-Contact still counts.
        assert!(unattributed(committed, "Copyright: 2019 Jane Example\n").is_empty());
        // Nothing new to say about a file that already says it.
        assert!(unattributed(committed, committed).is_empty());
    }

    /// The three real files this was tried against: fnlfmt before the
    /// fix (claimed 2024 while its own README said 2026), fnlfmt
    /// after, and damo, whose open-ended spans cannot go stale.
    #[test]
    fn a_later_year_in_the_source_is_what_is_reported() {
        let scan = "Files: *\nCopyright: Jane Example\n           2019-2026, Jane \
                    Example\nLicense: Expat\n";
        let stale = "Files: *\nCopyright: © 2019-2024 foofmt contributors\nLicense: Expat\n";
        assert_eq!(stale_years(stale, scan), Some((2024, 2026)));

        let fixed = "Files: *\nCopyright: © 2019-2026 Jane Example and contributors\n";
        assert_eq!(stale_years(fixed, scan), None);

        // An open-ended span answers the question already.
        let present = "Files: *\nCopyright:\n 2020-present SeongJae Park <s@x.invalid>\n";
        assert_eq!(latest_year(present), None);
        assert_eq!(stale_years(present, scan), None);
    }

    /// Years come from the Copyright fields alone -- a date elsewhere
    /// in the file is not a claim about copyright.
    #[test]
    fn only_the_copyright_fields_are_read_for_years() {
        let text = "Format: https://www.debian.org/doc/packaging-manuals/copyright-format/1.0/\n\
                    Source: https://example.invalid/thing-2099\n\n\
                    Files: *\nCopyright: 2019 Someone\nLicense: Expat\n";
        assert_eq!(latest_year(text), Some(2019));
    }

    #[test]
    fn the_generators_placeholders_are_found() {
        assert_eq!(
            placeholders("Files: LICENSE\nCopyright: no-info-found\nLicense: Expat\n"),
            ["no-info-found"]
        );
        assert_eq!(placeholders("Source: TODO\n"), ["TODO"]);
        assert_eq!(
            placeholders("Source: TODO\nCopyright: no-info-found\n"),
            ["no-info-found", "TODO"]
        );
    }

    /// A finished file says nothing, so nothing is printed.
    #[test]
    fn a_complete_file_warns_about_nothing() {
        let text = "Format: https://www.debian.org/doc/packaging-manuals/\
                    copyright-format/1.0/\nSource: https://example.invalid/x\n\n\
                    Files: *\nCopyright: 2026 Someone\nLicense: Expat\n";
        assert!(placeholders(text).is_empty());
        assert!(placeholder_warning(text).is_none());
    }

    #[test]
    fn the_warning_names_what_it_found() {
        let w = placeholder_warning("Copyright: no-info-found\n").expect("a warning");
        assert!(w.contains("no-info-found"), "{w}");
        assert!(w.contains("needs a person before upload"), "{w}");
    }

    #[test]
    fn each_warning_is_a_finding_that_cites_its_sources() {
        let cited = |f: Finding, slug: &str| {
            assert_eq!(f.check, slug);
            assert_eq!(f.severity, Severity::Warning);
            assert!(!f.sources.is_empty(), "{slug} cites nothing");
            f.message
        };

        let mut found = cme_findings(0, "Warning in 'Files:*': ...").unwrap();
        cited(found.remove(0), "copyright-syntax");

        let m = cited(
            mismatch_finding("cme update dpkg-copyright", "decopy > debian/copyright"),
            "copyright-license-mismatch",
        );
        assert!(m.contains("cme update dpkg-copyright reconciles"), "{m}");
        assert!(m.contains("decopy > debian/copyright regenerates"), "{m}");

        assert!(placeholder_finding("Copyright: 2020 A\n").is_none());
        let m = cited(
            placeholder_finding("Copyright: no-info-found\n").unwrap(),
            "copyright-placeholder",
        );
        assert!(m.contains("no-info-found"), "{m}");

        let scan = "Files: *\nCopyright: 2019-2026, Jane Example\nLicense: Expat\n";
        let stale = "Files: *\nCopyright: © 2019-2024 Jane Example\nLicense: Expat\n";
        assert!(stale_years_finding(scan, scan).is_none());
        let m = cited(
            stale_years_finding(stale, scan).unwrap(),
            "copyright-years-stale",
        );
        assert!(
            m.contains("claims 2024") && m.contains("mentions 2026"),
            "{m}"
        );

        let generated = "Copyright: John Sample\n";
        assert!(unattributed_finding(stale, stale, "../x").is_none());
        let m = cited(
            unattributed_finding(stale, generated, "../foofmt.copyright.decopy").unwrap(),
            "copyright-holder-unattributed",
        );
        assert!(m.contains("names John Sample"), "{m}");
        assert!(m.contains("../foofmt.copyright.decopy"), "{m}");
    }

    #[test]
    fn a_copyright_finding_renders_with_its_citations() {
        let text = crate::check::render(&[placeholder_finding("Copyright: TODO\n").unwrap()]);
        assert!(
            text.starts_with("warning: debian/copyright still says TODO"),
            "{text}"
        );
        assert!(
            text.contains("see: Debian Policy 12.5, Copyright information"),
            "{text}"
        );
        assert!(
            text.contains("https://www.debian.org/doc/debian-policy/ch-docs.html#s-copyrightfile"),
            "{text}"
        );
        let text = crate::check::render(&[mismatch_finding("cme", "decopy")]);
        assert!(
            text.contains("see: Debian wiki, CopyrightReviewTools, licenserecon"),
            "{text}"
        );
        assert!(
            text.contains("https://wiki.debian.org/CopyrightReviewTools#licenserecon"),
            "{text}"
        );
    }

    #[test]
    fn a_copyright_format_field_makes_it_machine_readable() {
        assert!(is_machine_readable(
            "Format: https://example.org\nSource: x\n"
        ));
        assert!(is_machine_readable("\nformat-specification: x\n"));
        assert!(!is_machine_readable(
            "This package is in a Format of its own.\n"
        ));
    }

    #[test]
    fn cme_output_is_listed_and_a_failure_is_not_a_finding() {
        // cme 1.049's output for a valid file, and for one with two
        // Copyright fields in a stanza.
        let info = "INFO: Model Dpkg::Copyright class: accept attribute should \
                    feature a pattern parameter, using name instead\n";
        let double = "\u{1b}[34mdouble entry for Files:\"*\" Copyright, appending value\u{1b}[0m\n";
        assert!(cme_findings(0, "\n").unwrap().is_empty());
        assert!(cme_findings(0, info).unwrap().is_empty());
        let found = cme_findings(0, &format!("{info}{double}")).unwrap();
        assert_eq!(found[0].check, "copyright-syntax");
        assert_eq!(
            found[0].items,
            ["double entry for Files:\"*\" Copyright, appending value"]
        );
        // An error in the file exits non-zero, and is listed whole.
        let missing = "Configuration item 'Files:\"*\" Copyright' has a wrong value:\n\
                       \tUndefined mandatory value.\n";
        let found = cme_findings(2, &format!("{info}{missing}")).unwrap();
        assert_eq!(
            found[0].items,
            [
                "Configuration item 'Files:\"*\" Copyright' has a wrong value:",
                "Undefined mandatory value."
            ]
        );
        // A cme without the model says nothing about the file.
        let err = cme_findings(
            255,
            "Can't locate model for application 'dpkg-copyright'.\nRun 'cme list'\n",
        )
        .unwrap_err();
        assert_eq!(
            err,
            "cme failed (exit 255): Can't locate model for application 'dpkg-copyright'."
        );
        assert_eq!(cme_findings(1, "").unwrap_err(), "cme failed (exit 1)");
    }

    #[test]
    fn lrc_rows_are_listed_and_a_failure_is_not_a_finding() {
        assert!(
            license_findings(0, "No significant differences found\n")
                .unwrap()
                .is_empty()
        );
        let found = license_findings(3, LRC).unwrap();
        assert_eq!(found[0].check, "copyright-license-mismatch");
        assert_eq!(
            found[0].items,
            [
                "LGPL-2.1+        | Apache-2.0        docs/exts/details.py",
                "LGPL-2.1+        | GPL-3             vmtest/prune.py"
            ]
        );
        // With --grep and with --format in debian/lrc.config.
        let start = "en: Versions: licenserecon '20.1'\n\nReading d/copyright  ....\n";
        let grep = format!("{start}\nd/copyright      | grep\n\nGPL-2+  | MIT */  src/a.c\n");
        assert_eq!(
            license_findings(3, &grep).unwrap()[0].items,
            ["GPL-2+  | MIT */  src/a.c"]
        );
        // A paragraph lrc notes as missing is no part of the list.
        let format = format!(
            "{start}  Missing Files: Paragraph for debian/\n\n\
             GPL-2+\nExpat\nsrc/a.c\n\nExpat\nExpat\nsrc/b.c\n\n"
        );
        assert_eq!(
            license_findings(3, &format).unwrap()[0].items,
            ["GPL-2+ | Expat src/a.c"]
        );
        // --long lists the files that agree as well.
        let long = format!(
            "{start}\nd/copyright      | licensecheck\n\n\
             Expat            | Expat             src/a.c\n\
             GPL-2            | GPL-2 and Expat   src/b.c\n\
             LGPL-2.1+ or Expat | LGPL-2.1+ or Expat src/c.c\n\
             LGPL-2.1+ or Expat | LGPL-2.1+ or Expat and GPL-3 src/d.c\n"
        );
        assert_eq!(
            license_findings(3, &long).unwrap()[0].items,
            [
                "GPL-2            | GPL-2 and Expat   src/b.c",
                "LGPL-2.1+ or Expat | LGPL-2.1+ or Expat and GPL-3 src/d.c"
            ]
        );
        // Without licensecheck it exits 0, having compared nothing.
        let failed =
            format!("{start}Failed to run licensecheck\n\nNo significant differences found\n");
        assert_eq!(
            license_findings(0, &failed).unwrap_err(),
            "lrc failed (exit 0): Failed to run licensecheck"
        );
        assert_eq!(
            license_findings(1, LRC_FREE_FORM).unwrap_err(),
            "lrc failed (exit 1): Invalid DEP-5 header in debian/copyright"
        );
        assert_eq!(license_findings(1, "").unwrap_err(), "lrc failed (exit 1)");
    }
}
