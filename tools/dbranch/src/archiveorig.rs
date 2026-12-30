// SPDX-License-Identifier: Apache-2.0 OR MIT

//! Make an upload that leaves out the orig tarball use the archive's.
//!
//! An upload to the Debian archive built with `-si` leaves the orig out
//! when the upstream version hasn't changed, and dak looks the file up
//! in the pool by the name the `.dsc` gives. A local orig with another
//! name (`.tar.gz` from pristine-tar where the archive has `.tar.xz`)
//! is rejected as "Refers to non-existing file", and one with the same
//! name but other bytes as "Does not match file already existing in
//! the pool" (dak at d46c9a48, `daklib/checks.py` and
//! `daklib/archive.py`). So before such a build, the orig the build
//! will use has to be the very file the archive's `.dsc` lists for that
//! upstream version.

/// Where the archive's pool is read from.
pub const MIRROR: &str = "https://deb.debian.org/debian";

/// An orig tarball, by file name and SHA-256.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Orig {
    pub name: String,
    pub sha256: String,
}

/// The archive's source package for an upstream version.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ArchiveSource {
    /// Its full version (`1.25-1`).
    pub version: String,
    /// The archive area it is in (`main`, `contrib`, `non-free`, …).
    pub component: String,
}

/// How the orig files the build will use compare with the archive's.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Verdict {
    /// Exactly the archive's files are there, and nothing else.
    Matches,
    /// The archive's files aren't there as they are: `ours` are the
    /// local orig files for this upstream version (any name, any bytes),
    /// which have to make way for them.
    Mismatch { ours: Vec<String> },
}

/// The compressions dpkg-source accepts for an orig tarball.
pub const ORIG_COMPRESSIONS: [&str; 5] = ["gz", "xz", "bz2", "lzma", "zst"];

/// The upstream part of a Debian version: no epoch, no revision.
pub fn upstream_version(version: &str) -> &str {
    let v = version.split_once(':').map_or(version, |(_, rest)| rest);
    v.rsplit_once('-').map_or(v, |(up, _)| up)
}

/// `rmadison -u debian -a source <source>` — every version of the
/// source package the archive has, with its suite and area.
pub fn rmadison_argv(source: &str) -> Vec<String> {
    ["rmadison", "-u", "debian", "-a", "source", source]
        .map(String::from)
        .to_vec()
}

/// The archive's source packages with the same upstream version as
/// `version`, from `rmadison -a source` output (`name | version |
/// suite[/area] | source`), once per version, in rmadison's order
/// (oldest suite first). Usually there is one; when several revisions
/// share an upstream version, their `.dsc`s can list differently
/// compressed origs, since dak only refuses one name with two contents.
pub fn archive_sources(rmadison: &str, source: &str, version: &str) -> Vec<ArchiveSource> {
    let upstream = upstream_version(version);
    let mut found: Vec<ArchiveSource> = Vec::new();
    for line in rmadison.lines() {
        let fields: Vec<&str> = line.split('|').map(str::trim).collect();
        let [name, v, suite, _archs] = fields[..] else {
            continue;
        };
        if name != source || upstream_version(v) != upstream || found.iter().any(|a| a.version == v)
        {
            continue;
        }
        found.push(ArchiveSource {
            version: v.to_string(),
            component: suite
                .split_once('/')
                .map_or("main", |(_, area)| area)
                .to_string(),
        });
    }
    found
}

/// The pool directory a source package is in
/// (`pool/main/libd/libdeflate`).
pub fn pool_dir(component: &str, source: &str) -> String {
    // dak: the first four characters for lib*, else the first one.
    let prefix = if source.starts_with("lib") {
        &source[..source.len().min(4)]
    } else {
        &source[..1]
    };
    format!("pool/{component}/{prefix}/{source}")
}

/// The URL of a file in a source package's pool directory.
pub fn pool_url(archive: &ArchiveSource, source: &str, file: &str) -> String {
    format!("{MIRROR}/{}/{file}", pool_dir(&archive.component, source))
}

/// The archive's `.dsc` for a source package version, epoch dropped.
pub fn dsc_url(archive: &ArchiveSource, source: &str) -> String {
    let version = archive
        .version
        .split_once(':')
        .map_or(archive.version.as_str(), |(_, rest)| rest);
    pool_url(archive, source, &format!("{source}_{version}.dsc"))
}

/// `curl -fsS --max-time 30 <url>` — read a file from the archive.
pub fn curl_argv(url: &str) -> Vec<String> {
    ["curl", "-fsS", "--max-time", "30", url]
        .map(String::from)
        .to_vec()
}

/// `curl -fsSL --max-time 300 -o <path> <url>` — download a file from
/// the archive.
pub fn download_argv(url: &str, path: &str) -> Vec<String> {
    ["curl", "-fsSL", "--max-time", "300", "-o", path, url]
        .map(String::from)
        .to_vec()
}

/// Whether a file name is one of the orig files for `source` at
/// `upstream`: the orig tarball, a component tarball
/// (`.orig-<comp>.tar.*`), or the upstream signature of either
/// (`.asc`), compressed as dpkg-source accepts.
pub fn is_orig(name: &str, source: &str, upstream: &str) -> bool {
    let name = name.strip_suffix(".asc").unwrap_or(name);
    let Some(rest) = name.strip_prefix(&format!("{source}_{upstream}.orig")) else {
        return false;
    };
    // `.orig.tar.xz`, or a component: `.orig-docs.tar.xz`.
    let rest = match rest.strip_prefix('-') {
        Some(component) => match component.split_once('.') {
            Some((c, tail)) if !c.is_empty() => tail,
            _ => return false,
        },
        None => match rest.strip_prefix('.') {
            Some(tail) => tail,
            None => return false,
        },
    };
    rest.strip_prefix("tar.")
        .is_some_and(|c| ORIG_COMPRESSIONS.contains(&c))
}

/// The binary packages a `.dsc` names in its `Binary` field, which can
/// go on over several lines.
pub fn dsc_binaries(dsc: &str) -> Vec<String> {
    let mut lines = dsc.lines().skip_while(|l| !l.starts_with("Binary:"));
    let first = lines.next().unwrap_or_default();
    let more = lines.take_while(|l| l.starts_with([' ', '\t']));
    std::iter::once(first.trim_start_matches("Binary:"))
        .chain(more)
        .flat_map(|l| l.split(','))
        .map(|name| name.trim().to_string())
        .filter(|name| !name.is_empty())
        .collect()
}

/// Every orig file a `.dsc` lists (tarball, components, signatures),
/// with its SHA-256, sorted by name.
pub fn dsc_origs(dsc: &str, source: &str, upstream: &str) -> Vec<Orig> {
    let mut found = Vec::new();
    let mut in_sha256 = false;
    for line in dsc.lines() {
        if !line.starts_with([' ', '\t']) {
            in_sha256 = line.trim_end() == "Checksums-Sha256:";
            continue;
        }
        if !in_sha256 {
            continue;
        }
        let mut parts = line.split_whitespace();
        let (Some(sha256), Some(_size), Some(name)) = (parts.next(), parts.next(), parts.next())
        else {
            continue;
        };
        if is_orig(name, source, upstream) {
            found.push(Orig {
                name: name.to_string(),
                sha256: sha256.to_lowercase(),
            });
        }
    }
    found.sort_by(|a, b| a.name.cmp(&b.name));
    found
}

/// Compare the local orig files for an upstream version with the
/// archive's. Only the same set is fine: another file beside them would
/// leave dpkg-source to choose (or carry a stale signature), and a
/// different file under one of the archive's names would be rejected.
pub fn verdict(local: &[Orig], archive: &[Orig]) -> Verdict {
    let mut local = local.to_vec();
    local.sort_by(|a, b| a.name.cmp(&b.name));
    let mut archive = archive.to_vec();
    archive.sort_by(|a, b| a.name.cmp(&b.name));
    if local == archive {
        Verdict::Matches
    } else {
        Verdict::Mismatch {
            ours: local.into_iter().map(|o| o.name).collect(),
        }
    }
}

/// A name to move `name` aside to that `taken` doesn't hold already:
/// `<name>.dbranch-replaced`, then `.dbranch-replaced.1` and on, so an
/// earlier run's copy is never overwritten.
pub fn aside_name(name: &str, taken: impl Fn(&str) -> bool) -> String {
    let base = format!("{name}.dbranch-replaced");
    if !taken(&base) {
        return base;
    }
    (1..)
        .map(|n| format!("{base}.{n}"))
        .find(|candidate| !taken(candidate))
        .expect("an unused name")
}

/// `sha256sum <file>` — a file's SHA-256, as the archive lists it.
pub fn sha256sum_argv(path: &str) -> Vec<String> {
    vec!["sha256sum".to_string(), path.to_string()]
}

/// The hash in `sha256sum` output.
pub fn parse_sha256sum(out: &str) -> Option<String> {
    let hash = out.split_whitespace().next()?;
    (hash.len() == 64 && hash.chars().all(|c| c.is_ascii_hexdigit())).then(|| hash.to_lowercase())
}

#[cfg(test)]
mod tests {
    use super::*;

    const RMADISON: &str = "\
libdeflate | 1.14-1        | oldstable      | source
libdeflate | 1.25-1        | testing        | source
libdeflate | 1.25-1        | unstable       | source
firmware-nonfree | 20230210-5 | oldstable/non-free-firmware | source
";

    const DSC: &str = "\
Format: 3.0 (quilt)
Source: libdeflate
Version: 1.25-1
Checksums-Sha1:
 1111111111111111111111111111111111111111 153076 libdeflate_1.25.orig.tar.xz
Checksums-Sha256:
 aff01dcf6ccfd2b4615bcfcf02ef34f52a7965018c0202110fb005eb6007fc33 153076 libdeflate_1.25.orig.tar.xz
 6ccee9b873e36dfcac5b6acb81126c6c9323a1c87157ab9fc13202042732ccc6 5496 libdeflate_1.25-1.debian.tar.xz
Files:
 00000000000000000000000000000000 153076 libdeflate_1.25.orig.tar.xz
";

    fn orig(name: &str, sha256: &str) -> Orig {
        Orig {
            name: name.to_string(),
            sha256: sha256.to_string(),
        }
    }

    #[test]
    fn upstream_version_drops_epoch_and_revision() {
        assert_eq!(upstream_version("1.25-1.1"), "1.25");
        assert_eq!(upstream_version("2:1.0-3"), "1.0");
        assert_eq!(upstream_version("1.2-rc1-4"), "1.2-rc1");
        assert_eq!(upstream_version("0.4"), "0.4");
    }

    #[test]
    fn archive_source_finds_the_same_upstream() {
        assert_eq!(
            rmadison_argv("libdeflate"),
            ["rmadison", "-u", "debian", "-a", "source", "libdeflate"]
        );
        // testing and unstable carry the same version: one entry.
        assert_eq!(
            archive_sources(RMADISON, "libdeflate", "1.25-1.1"),
            [ArchiveSource {
                version: "1.25-1".to_string(),
                component: "main".to_string(),
            }]
        );
        assert!(archive_sources(RMADISON, "libdeflate", "1.26-1").is_empty());
        assert_eq!(
            archive_sources(RMADISON, "firmware-nonfree", "20230210-5.1")[0].component,
            "non-free-firmware"
        );
        assert!(archive_sources("", "libdeflate", "1.25-1.1").is_empty());
        // Two revisions of one upstream version, oldest first.
        let two = "foo | 1.0-1 | oldstable | source\nfoo | 1.0-2 | unstable | source\n";
        let versions: Vec<String> = archive_sources(two, "foo", "1.0-2.1")
            .into_iter()
            .map(|a| a.version)
            .collect();
        assert_eq!(versions, ["1.0-1", "1.0-2"]);
    }

    #[test]
    fn pool_paths_follow_the_archive_layout() {
        assert_eq!(pool_dir("main", "libdeflate"), "pool/main/libd/libdeflate");
        assert_eq!(pool_dir("main", "foofmt"), "pool/main/f/foofmt");
        assert_eq!(pool_dir("main", "lib"), "pool/main/lib/lib");
        let archive = ArchiveSource {
            version: "1:1.25-1".to_string(),
            component: "main".to_string(),
        };
        assert_eq!(
            dsc_url(&archive, "libdeflate"),
            "https://deb.debian.org/debian/pool/main/libd/libdeflate/libdeflate_1.25-1.dsc"
        );
        assert_eq!(
            curl_argv("https://x/a.dsc"),
            ["curl", "-fsS", "--max-time", "30", "https://x/a.dsc"]
        );
        assert_eq!(
            download_argv("https://x/a.tar.xz", "../a.tar.xz"),
            [
                "curl",
                "-fsSL",
                "--max-time",
                "300",
                "-o",
                "../a.tar.xz",
                "https://x/a.tar.xz"
            ]
        );
    }

    #[test]
    fn orig_names_by_dpkg_source_s_rules() {
        for name in [
            "libdeflate_1.25.orig.tar.xz",
            "libdeflate_1.25.orig.tar.gz",
            "libdeflate_1.25.orig.tar.zst",
            "libdeflate_1.25.orig.tar.gz.asc",
            "libdeflate_1.25.orig-docs.tar.bz2",
        ] {
            assert!(is_orig(name, "libdeflate", "1.25"), "{name}");
        }
        for name in [
            "libdeflate_1.25.orig.tar.gz.dbranch-replaced",
            "libdeflate_1.25.orig.tar.gz.asc.dbranch-replaced",
            "libdeflate_1.25-1.debian.tar.xz",
            "libdeflate_1.2.orig.tar.xz",
            "libdeflate_1.25.orig-.tar.xz",
            "libdeflate_1.25.orig.tar.7z",
        ] {
            assert!(!is_orig(name, "libdeflate", "1.25"), "{name}");
        }
    }

    #[test]
    fn dsc_origs_reads_every_orig_file_and_its_sha256() {
        assert_eq!(
            dsc_origs(DSC, "libdeflate", "1.25"),
            [orig(
                "libdeflate_1.25.orig.tar.xz",
                "aff01dcf6ccfd2b4615bcfcf02ef34f52a7965018c0202110fb005eb6007fc33"
            )]
        );
        let with_parts = "Checksums-Sha256:\n AA 1 foo_1.0.orig.tar.xz\n BB 1 foo_1.0.orig.tar.xz.asc\n \
                          CC 1 foo_1.0.orig-docs.tar.gz\n DD 1 foo_1.0-1.debian.tar.xz\n";
        let names: Vec<String> = dsc_origs(with_parts, "foo", "1.0")
            .into_iter()
            .map(|o| o.name)
            .collect();
        assert_eq!(
            names,
            [
                "foo_1.0.orig-docs.tar.gz",
                "foo_1.0.orig.tar.xz",
                "foo_1.0.orig.tar.xz.asc"
            ]
        );
        assert!(dsc_origs("Format: 1.0\n", "libdeflate", "1.25").is_empty());
    }

    #[test]
    fn only_the_archive_s_files_alone_match() {
        let archive = [orig("libdeflate_1.25.orig.tar.xz", "aff0")];
        assert_eq!(verdict(&archive, &archive), Verdict::Matches);
        // Another name, as pristine-tar's .tar.gz.
        let gz = orig("libdeflate_1.25.orig.tar.gz", "3a03");
        assert_eq!(
            verdict(std::slice::from_ref(&gz), &archive),
            Verdict::Mismatch {
                ours: vec!["libdeflate_1.25.orig.tar.gz".to_string()]
            }
        );
        // The archive's name with other bytes.
        let same_name = orig("libdeflate_1.25.orig.tar.xz", "beef");
        assert!(matches!(
            verdict(&[same_name], &archive),
            Verdict::Mismatch { .. }
        ));
        // The archive's file next to another one, or a stale signature.
        assert!(matches!(
            verdict(&[archive[0].clone(), gz], &archive),
            Verdict::Mismatch { .. }
        ));
        let asc = orig("libdeflate_1.25.orig.tar.xz.asc", "51c0");
        assert!(matches!(
            verdict(&[archive[0].clone(), asc.clone()], &archive),
            Verdict::Mismatch { .. }
        ));
        // A signature the archive has too, in any order.
        let both = [asc.clone(), archive[0].clone()];
        assert_eq!(verdict(&both, &[archive[0].clone(), asc]), Verdict::Matches);
        // None at all.
        assert_eq!(verdict(&[], &archive), Verdict::Mismatch { ours: vec![] });
    }

    #[test]
    fn aside_names_never_overwrite() {
        assert_eq!(
            aside_name("a.tar.gz", |_| false),
            "a.tar.gz.dbranch-replaced"
        );
        let taken = ["a.tar.gz.dbranch-replaced", "a.tar.gz.dbranch-replaced.1"];
        assert_eq!(
            aside_name("a.tar.gz", |n| taken.contains(&n)),
            "a.tar.gz.dbranch-replaced.2"
        );
    }

    #[test]
    fn sha256sum_output() {
        assert_eq!(sha256sum_argv("../x"), ["sha256sum", "../x"]);
        let hash = "AFF01DCF6CCFD2B4615BCFCF02EF34F52A7965018C0202110FB005EB6007FC33";
        assert_eq!(
            parse_sha256sum(&format!("{hash}  ../x\n")),
            Some(hash.to_lowercase())
        );
        assert_eq!(parse_sha256sum("nope ../x"), None);
        assert_eq!(parse_sha256sum(""), None);
    }
}
