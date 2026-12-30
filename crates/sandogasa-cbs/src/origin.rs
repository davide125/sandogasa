// SPDX-License-Identifier: Apache-2.0 OR MIT

//! Whose build an EL package is: CentOS Stream's (or RHEL's), EPEL's or
//! a CentOS SIG's, told from its release and its Vendor tag.
//!
//! The three are built for the same releases and installed side by
//! side, and a change to each goes somewhere else: CentOS Stream's to
//! its dist-git and a RHEL issue, EPEL's to Fedora, a SIG's to the SIG.
//! What a build carries, as the repositories had it on 2026-12-03:
//!
//! | Whose | Vendor | Release ends |
//! |---|---|---|
//! | CentOS Stream | `CentOS`, and `Koji` on some builds | `.el10` |
//! | EPEL | `Fedora Project` | `.el10_0`, `.el9` |
//! | Hyperscale SIG | `CentOS Hyperscale SIG` | `.hs.el10`, `.hs+fb.el9`, `.hsx.el9` |
//! | Proposed Updates SIG | `CentOS Proposed Updates SIG` | `~proposed.el10` |
//! | Kmods, Storage, NFV SIGs | `CentOS Kmods SIG`, … | `.el10s` |
//! | Cloud SIG | `CentOS Cloud SIG`, and `CentOS` on many builds | `.el9s` |
//! | Automotive SIG | `CentOS Autosd SIG` | `.el10iv` |
//!
//! So a SIG's Vendor always names it, its release only sometimes, and a
//! plain `.el10` is CentOS Stream's or EPEL's: [`origin`] answers
//! [`Origin::Unknown`] for that one, and the caller looks the package
//! up.

/// Where the CentOS SIGs' documentation starts, and where a SIG with no
/// page of its own is found.
pub const SIGS_DOCS: &str = "https://sigs.centos.org/";

/// EPEL's documentation.
pub const EPEL_DOCS: &str = "https://docs.fedoraproject.org/en-US/epel/";

/// The SIGs with a page under [`SIGS_DOCS`], by the page's name.
const SIG_PAGES: &[&str] = &[
    "aie",
    "altimages",
    "automotive",
    "cloud",
    "hyperscale",
    "integration",
    "isa",
    "kmods",
    "nfv",
    "proposed_updates",
    "storage",
    "virt",
];

/// Whose build a package is.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum Origin {
    /// CentOS Stream's, or RHEL's: a change to either goes to CentOS
    /// Stream.
    Stream,
    /// EPEL's.
    Epel,
    /// A CentOS SIG's, with the SIG's name as its Vendor or its release
    /// gives it (`Hyperscale`, `Proposed Updates`); `None` when the
    /// release says only that a SIG built it (`.el10s`).
    Sig(Option<String>),
    /// Fedora's.
    Fedora,
    /// An EL build nothing places, CentOS Stream's or EPEL's as far as
    /// its release goes, or no build of a release this module knows.
    Unknown,
}

impl Origin {
    /// Who to name as the builder: `the CentOS Hyperscale SIG`, `a
    /// CentOS SIG`, `EPEL`; `None` when nothing places the build.
    pub fn whose(&self) -> Option<String> {
        match self {
            Origin::Stream => Some("CentOS Stream".to_string()),
            Origin::Epel => Some("EPEL".to_string()),
            Origin::Sig(Some(name)) => Some(format!("the CentOS {name} SIG")),
            Origin::Sig(None) => Some("a CentOS SIG".to_string()),
            Origin::Fedora => Some("Fedora".to_string()),
            Origin::Unknown => None,
        }
    }

    /// Where the project that built it documents how to report a
    /// problem or contribute: a SIG's own page, the SIGs' list for one
    /// without, EPEL's documentation. `None` for the others.
    pub fn docs(&self) -> Option<String> {
        match self {
            Origin::Epel => Some(EPEL_DOCS.to_string()),
            Origin::Sig(Some(name)) => Some(sig_docs(name)),
            Origin::Sig(None) => Some(SIGS_DOCS.to_string()),
            Origin::Stream | Origin::Fedora | Origin::Unknown => None,
        }
    }
}

/// Whose build a package with this `release` and `vendor` is.
///
/// The Vendor decides when it names a SIG or Fedora; otherwise the
/// release does, as far as it goes. `CentOS` and `Red Hat, Inc.` are
/// CentOS Stream's and RHEL's own, but for a release that names a SIG:
/// many of the Cloud SIG's builds carry `CentOS` too. Any other Vendor
/// says nothing: some of CentOS Stream's own builds carry `Koji`.
pub fn origin(release: &str, vendor: Option<&str>) -> Origin {
    let dist = Dist::of(release);
    match vendor.map(str::trim) {
        // The Automotive SIG's builds call it by its distribution's name.
        Some("CentOS Autosd SIG") => Origin::Sig(Some("Automotive".to_string())),
        Some(vendor) if sig_of_vendor(vendor).is_some() => {
            Origin::Sig(sig_of_vendor(vendor).map(str::to_string))
        }
        Some("Fedora Project") => match dist {
            Dist::El { .. } => Origin::Epel,
            _ => Origin::Fedora,
        },
        Some("CentOS" | "Red Hat, Inc.") => match dist {
            Dist::El { before, after } => match from_el(before, after) {
                Origin::Unknown => Origin::Stream,
                sig => sig,
            },
            _ => Origin::Stream,
        },
        _ => match dist {
            Dist::Fedora => Origin::Fedora,
            Dist::El { before, after } => from_el(before, after),
            Dist::Other => Origin::Unknown,
        },
    }
}

/// The page of the SIG called `name` (`Hyperscale`, `Proposed
/// Updates`), or [`SIGS_DOCS`] for one without a page.
pub fn sig_docs(name: &str) -> String {
    let page = name.trim().to_lowercase().replace(' ', "_");
    match SIG_PAGES.contains(&page.as_str()) {
        true => format!("{SIGS_DOCS}{page}/"),
        false => SIGS_DOCS.to_string(),
    }
}

/// What a release says about the distribution it was built for.
#[derive(Debug, PartialEq, Eq)]
enum Dist<'a> {
    /// `….fc45`.
    Fedora,
    /// `<before>.el<N><after>`: `1.hs` and nothing for `1.hs.el10`,
    /// `3` and `s` for `3.el10s`. A module build joins its parts with
    /// `_` or `+` where another has the dot
    /// (`4.module_el9+235+0fc5d921`).
    El { before: &'a str, after: &'a str },
    /// Neither.
    Other,
}

impl<'a> Dist<'a> {
    fn of(release: &'a str) -> Self {
        // A tag starts a part of the release, after one of `joined`,
        // and has a number: not the `el` of `1.rel9`, nor `1.el`.
        let tagged = |tag: &str, joined: &[char]| {
            release.rmatch_indices(tag).find_map(|(at, _)| {
                let before = release[..at].strip_suffix(joined)?;
                let rest = &release[at + tag.len()..];
                let digits = rest.chars().take_while(char::is_ascii_digit).count();
                (digits > 0).then(|| (before, &rest[digits..]))
            })
        };
        if let Some((before, after)) = tagged("el", &['.', '_', '+']) {
            return Dist::El { before, after };
        }
        match tagged("fc", &['.']) {
            Some(_) => Dist::Fedora,
            None => Dist::Other,
        }
    }
}

/// The SIG a Vendor tag names: `Hyperscale` of `CentOS Hyperscale SIG`.
fn sig_of_vendor(vendor: &str) -> Option<&str> {
    let name = vendor.strip_prefix("CentOS ")?.strip_suffix(" SIG")?.trim();
    (!name.is_empty()).then_some(name)
}

/// What an EL release says on its own, from what comes `before` and
/// `after` its `.el<N>`.
fn from_el(before: &str, after: &str) -> Origin {
    let sig = |name: &str| Origin::Sig(Some(name.to_string()));
    // Hyperscale's releases end `.hs` before the distribution's own tag,
    // or as the branch of a variant does: `.hs+fb`, `.hsx`, `.hsk`.
    let last = before.rsplit('.').next().unwrap_or_default();
    if last.starts_with("hs+") || crate::HYPERSCALE_VARIANTS.iter().any(|v| v.suffix == last) {
        return sig("Hyperscale");
    }
    if before.ends_with("~proposed") {
        return sig("Proposed Updates");
    }
    // A rebuild can count up after the tag (`1.el10s.1`).
    let tag = after.split(['.', '_', '+']).next().unwrap_or_default();
    match tag {
        "iv" => sig("Automotive"),
        // What the SIGs' build system tags a build with unless the SIG
        // set its own.
        "s" => Origin::Sig(None),
        _ => Origin::Unknown,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sig(name: &str) -> Origin {
        Origin::Sig(Some(name.to_string()))
    }

    #[test]
    fn a_sig_s_vendor_names_it_whatever_the_release_says() {
        for (release, vendor, name) in [
            ("1.hs.el10", "CentOS Hyperscale SIG", "Hyperscale"),
            (
                "1~proposed.el10",
                "CentOS Proposed Updates SIG",
                "Proposed Updates",
            ),
            ("1.el10s", "CentOS Kmods SIG", "Kmods"),
            ("1.el10s", "CentOS Storage SIG", "Storage"),
            ("94.el10s", "CentOS Nfv SIG", "Nfv"),
            ("290.81.el10iv", "CentOS Autosd SIG", "Automotive"),
            // A SIG that builds with the distribution's own tag.
            ("1.el10", "CentOS Cloud SIG", "Cloud"),
        ] {
            assert_eq!(
                origin(release, Some(vendor)),
                sig(name),
                "{release} {vendor}"
            );
        }
        // Not a SIG's: the words around the name are part of it.
        assert_eq!(origin("1.el10", Some("CentOS  SIG")), Origin::Unknown);
        assert_eq!(origin("1.el10", Some("CentOS")), Origin::Stream);
    }

    #[test]
    fn a_release_names_the_sig_only_when_its_tag_does() {
        for (release, want) in [
            ("1.hs.el10", sig("Hyperscale")),
            ("3.1.hs.el10", sig("Hyperscale")),
            ("1.1.hs+fb.el9", sig("Hyperscale")),
            ("20260519010708.hs+fb.el9_z", sig("Hyperscale")),
            ("1.hs.el10_1", sig("Hyperscale")),
            ("1.hs.el9.1", sig("Hyperscale")),
            ("2.hsx.el9", sig("Hyperscale")),
            ("0.hs1.hsk.el10", sig("Hyperscale")),
            ("1~proposed.el10", sig("Proposed Updates")),
            ("11~proposed.el10", sig("Proposed Updates")),
            ("290.81.el10iv", sig("Automotive")),
            // A SIG's, and the tag does not say which.
            ("1.el10s", Origin::Sig(None)),
            ("9.3.5~1.el9s", Origin::Sig(None)),
            ("1.el10s.1", Origin::Sig(None)),
            ("290.el10iv.1", sig("Automotive")),
        ] {
            assert_eq!(origin(release, None), want, "{release}");
            // A Vendor that says nothing leaves it to the release, and
            // so does `CentOS`, which 440 of the Cloud SIG's packages
            // for OpenStack Caracal carried on 2026-12-30.
            for vendor in ["Koji", "CentOS", "CentOS Community Build Service"] {
                assert_eq!(origin(release, Some(vendor)), want, "{release} {vendor}");
            }
        }
    }

    #[test]
    fn a_plain_el_release_is_placed_by_its_vendor_alone() {
        for release in ["7.el10", "40.el9", "5.el10_0", "3.el9_4", "1.el8"] {
            assert_eq!(origin(release, None), Origin::Unknown, "{release}");
            // Some of CentOS Stream's own builds carry this one.
            assert_eq!(origin(release, Some("Koji")), Origin::Unknown, "{release}");
            assert_eq!(origin(release, Some("CentOS")), Origin::Stream, "{release}");
            assert_eq!(
                origin(release, Some("Red Hat, Inc.")),
                Origin::Stream,
                "{release}"
            );
            assert_eq!(
                origin(release, Some("Fedora Project")),
                Origin::Epel,
                "{release}"
            );
        }
    }

    #[test]
    fn a_fedora_build_is_fedora_s() {
        assert_eq!(origin("1.fc45", None), Origin::Fedora);
        assert_eq!(origin("1.fc45", Some("Fedora Project")), Origin::Fedora);
        // An EL tag after it is the one that counts: EPEL's.
        assert_eq!(origin("1.fc45.el10", Some("Fedora Project")), Origin::Epel);
    }

    #[test]
    fn a_release_with_no_tag_this_module_knows_is_not_placed() {
        for release in [
            "1",
            "",
            "1.amzn2",
            "1.elx",
            "1.el",
            "1.fc",
            "1.rel9",
            "1.model10",
        ] {
            assert_eq!(origin(release, None), Origin::Unknown, "{release}");
            // The Vendor still places Fedora's.
            assert_eq!(
                origin(release, Some("Fedora Project")),
                Origin::Fedora,
                "{release}"
            );
        }
    }

    #[test]
    fn a_module_build_s_tag_is_read_where_its_parts_are_joined() {
        for release in ["4.module_el9+235+0fc5d921", "2.module+el8.9.0+1"] {
            // EPEL's modules carry Fedora's Vendor.
            assert_eq!(
                origin(release, Some("Fedora Project")),
                Origin::Epel,
                "{release}"
            );
            assert_eq!(origin(release, Some("CentOS")), Origin::Stream, "{release}");
            // On its own it says no more than a plain `.el9` does.
            assert_eq!(origin(release, None), Origin::Unknown, "{release}");
        }
    }

    #[test]
    fn a_sig_with_a_page_is_sent_to_it_and_the_others_to_the_list() {
        for (name, page) in [
            ("Hyperscale", "hyperscale"),
            ("Proposed Updates", "proposed_updates"),
            ("Kmods", "kmods"),
            ("Storage", "storage"),
            ("Nfv", "nfv"),
            ("Automotive", "automotive"),
            ("Cloud", "cloud"),
            ("Integration", "integration"),
        ] {
            assert_eq!(
                sig_docs(name),
                format!("https://sigs.centos.org/{page}/"),
                "{name}"
            );
        }
        assert_eq!(sig_docs("Nosuch"), SIGS_DOCS);
        assert_eq!(sig_docs(""), SIGS_DOCS);
    }

    #[test]
    fn an_origin_says_whose_it_is_and_where_its_documentation_is() {
        let hyperscale = sig("Hyperscale");
        assert_eq!(hyperscale.whose().unwrap(), "the CentOS Hyperscale SIG");
        assert_eq!(
            hyperscale.docs().unwrap(),
            "https://sigs.centos.org/hyperscale/"
        );
        assert_eq!(Origin::Sig(None).whose().unwrap(), "a CentOS SIG");
        assert_eq!(Origin::Sig(None).docs().unwrap(), SIGS_DOCS);
        assert_eq!(Origin::Epel.whose().unwrap(), "EPEL");
        assert_eq!(Origin::Epel.docs().unwrap(), EPEL_DOCS);
        assert_eq!(Origin::Stream.whose().unwrap(), "CentOS Stream");
        assert_eq!(Origin::Fedora.whose().unwrap(), "Fedora");
        for other in [Origin::Stream, Origin::Fedora, Origin::Unknown] {
            assert_eq!(other.docs(), None, "{other:?}");
        }
        assert_eq!(Origin::Unknown.whose(), None);
    }
}
