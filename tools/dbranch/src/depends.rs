// SPDX-License-Identifier: Apache-2.0 OR MIT

//! Which dependencies of a built package this machine lacks.
//!
//! `dbranch check` runs programs from extracted packages, which installs
//! none of their dependencies, so a failure may be the machine's and
//! not the package's. Listing too much here is as wrong as listing too
//! little: it would excuse a program that is really broken.

use std::collections::{BTreeMap, BTreeSet};

/// One package a `Depends:` field accepts, with the version it asks for.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Dependency {
    name: String,
    /// The relation, as dpkg spells it (`>=`), and the version.
    version: Option<(String, String)>,
}

/// A built package, as its control fields describe it.
#[derive(Debug, Clone, Default)]
pub struct Built {
    pub name: String,
    pub depends: String,
}

/// What is installed: each package, and each name one provides, with
/// its versions (`None` for a name provided without one).
#[derive(Debug, Default)]
pub struct Host(BTreeMap<String, Vec<Option<String>>>);

/// `dpkg-query -W -f ...`: every package dpkg has, with what it
/// provides. Asked by name, dpkg lists nothing for a virtual package.
pub fn installed_argv() -> Vec<String> {
    [
        "dpkg-query",
        "-W",
        "-f=${Package}|${Status}|${Version}|${Provides}\\n",
    ]
    .map(String::from)
    .to_vec()
}

impl Host {
    /// Read the output of [`installed_argv`].
    pub fn parse(listing: &str) -> Self {
        let mut host = Host::default();
        for line in listing.lines() {
            let fields: Vec<&str> = line.splitn(4, '|').collect();
            let [name, status, version, provides] = fields[..] else {
                continue;
            };
            if !crate::check::dpkg_reports_installed(status) {
                continue;
            }
            host.add(name, Some(version.to_string()));
            for (_, provided) in dependencies(provides) {
                for one in provided {
                    host.add(&one.name, one.version.map(|(_, v)| v));
                }
            }
        }
        host
    }

    fn add(&mut self, name: &str, version: Option<String>) {
        self.0.entry(name.to_string()).or_default().push(version);
    }

    fn satisfies(&self, dep: &Dependency, compare: &dyn Fn(&str, &str, &str) -> bool) -> bool {
        self.0
            .get(&dep.name)
            .is_some_and(|versions| match &dep.version {
                None => true,
                Some((relation, wanted)) => versions
                    .iter()
                    .flatten()
                    .any(|have| compare(have, relation, wanted)),
            })
    }
}

/// The dependencies of the package `name` that `host` doesn't satisfy,
/// as its `Depends:` spells them. `compare` answers whether a version
/// stands in a relation to another.
///
/// Another package of the same build is there, extracted beside it, so
/// it isn't missing; what that one depends on is needed too.
pub fn missing(
    name: &str,
    built: &[Built],
    host: &Host,
    compare: &dyn Fn(&str, &str, &str) -> bool,
) -> Vec<String> {
    let mut missing = Vec::new();
    let mut seen = BTreeSet::from([name.to_string()]);
    let mut todo = vec![name.to_string()];
    while let Some(name) = todo.pop() {
        let Some(package) = built.iter().find(|b| b.name == name) else {
            continue;
        };
        for (text, any_of) in dependencies(&package.depends) {
            let sibling = any_of
                .iter()
                .find(|dep| built.iter().any(|b| b.name == dep.name));
            if let Some(sibling) = sibling {
                if seen.insert(sibling.name.clone()) {
                    todo.push(sibling.name.clone());
                }
            } else if !any_of.iter().any(|dep| host.satisfies(dep, compare))
                && !missing.contains(&text)
            {
                missing.push(text);
            }
        }
    }
    missing
}

/// What a `Depends:` field asks for: for each dependency, its text and
/// its alternatives (`a | b`), any one of which satisfies it.
fn dependencies(field: &str) -> Vec<(String, Vec<Dependency>)> {
    field
        .split(',')
        .map(|dep| dep.split_whitespace().collect::<Vec<_>>().join(" "))
        .filter(|dep| !dep.is_empty())
        .map(|dep| {
            let any_of = dep.split('|').filter_map(dependency).collect();
            (dep, any_of)
        })
        .collect()
}

/// One alternative: `libc6 (>= 2.34)`, or `python3:any`.
fn dependency(text: &str) -> Option<Dependency> {
    let (name, version) = text.split_once('(').unwrap_or((text, ""));
    // `python3:any` is python3 of any architecture.
    let name = name.trim().split(':').next()?.to_string();
    let version = version.trim().trim_end_matches(')').trim();
    let version = version
        .find(|c| !matches!(c, '<' | '>' | '='))
        .filter(|at| *at > 0)
        .map(|at| {
            let (relation, version) = version.split_at(at);
            (relation.to_string(), version.trim().to_string())
        });
    (!name.is_empty()).then_some(Dependency { name, version })
}

#[cfg(test)]
mod tests {
    use super::*;

    const HOST: &str = "\
perl|install ok installed|5.42.0-1|perlapi-5.42.0, libtest-perl (= 1.3)
libc6|install ok installed|2.41-1|
gone|deinstall ok config-files|1.0|
";

    /// Compares single-digit-per-part versions, which is all these use.
    fn compare(have: &str, relation: &str, wanted: &str) -> bool {
        match relation {
            ">=" => have >= wanted,
            "<<" => have < wanted,
            _ => have == wanted,
        }
    }

    fn missing_of(name: &str, built: &[(&str, &str)]) -> Vec<String> {
        let built: Vec<Built> = built
            .iter()
            .map(|(name, depends)| Built {
                name: name.to_string(),
                depends: depends.to_string(),
            })
            .collect();
        missing(name, &built, &Host::parse(HOST), &compare)
    }

    #[test]
    fn a_depends_field_yields_names_versions_and_alternatives() {
        let dep = |name: &str, version: Option<(&str, &str)>| Dependency {
            name: name.into(),
            version: version.map(|(r, v)| (r.into(), v.into())),
        };
        assert_eq!(
            dependencies("foolib,\n libc6 (>= 2.34), python3:any, a (<<1:2~) | b"),
            [
                ("foolib".to_string(), vec![dep("foolib", None)]),
                (
                    "libc6 (>= 2.34)".to_string(),
                    vec![dep("libc6", Some((">=", "2.34")))]
                ),
                ("python3:any".to_string(), vec![dep("python3", None)]),
                (
                    "a (<<1:2~) | b".to_string(),
                    vec![dep("a", Some(("<<", "1:2~"))), dep("b", None)]
                ),
            ]
        );
        assert!(dependencies("").is_empty());
    }

    #[test]
    fn what_is_absent_or_too_old_is_missing() {
        assert_eq!(
            missing_of(
                "foo",
                &[(
                    "foo",
                    "libc6 (>= 2.34), libc6 (>= 2.43), foolib, gone, perl | b"
                )]
            ),
            ["libc6 (>= 2.43)", "foolib", "gone"]
        );
    }

    #[test]
    fn a_provided_name_is_not_missing() {
        assert!(
            missing_of(
                "foo",
                &[("foo", "perlapi-5.42.0, libtest-perl (>= 1.2), perl:any")]
            )
            .is_empty()
        );
        // Provided without a version, it satisfies none.
        assert_eq!(
            missing_of("foo", &[("foo", "perlapi-5.42.0 (>= 1)")]),
            ["perlapi-5.42.0 (>= 1)"]
        );
    }

    #[test]
    fn a_package_of_the_same_build_is_there_but_what_it_needs_may_not_be() {
        let built = [
            ("foo", "foo-cli (= 1.0-1)"),
            ("foo-cli", "libc6, foo"),
            ("foo-doc", "libjs-sphinxdoc"),
            ("foo-gui", "foo-doc"),
        ];
        assert!(missing_of("foo", &built).is_empty());
        // foo-doc's gap is not foo-cli's.
        assert!(missing_of("foo-cli", &built).is_empty());
        assert_eq!(missing_of("foo-gui", &built), ["libjs-sphinxdoc"]);
    }
}
