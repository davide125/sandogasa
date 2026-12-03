// SPDX-License-Identifier: Apache-2.0 OR MIT

//! What GitLab says about a package in CentOS Stream: whether there is
//! one, which Stream branches it has, and which of them are maintained
//! in source-git, where a contribution takes another path than this
//! tool's.
//!
//! Everything is read anonymously: the projects are public, and a
//! contributor need not have a GitLab token set up to file an issue.

use sandogasa_cbs::{STREAM_SOURCE_GROUP, stream_major, stream_project};

/// The oldest CentOS Stream release still taking contributions: c8s
/// reached its end of life in 2024.
pub const OLDEST_MAJOR: u32 = 9;

/// A branch, and when the newest commit on it was made.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Head {
    pub name: String,
    /// RFC 3339, as GitLab gives it; `None` when it gives none.
    pub at: Option<String>,
}

/// Where the changes to one Stream branch go, for a package that has a
/// source-git project.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SourceGit {
    /// The project keeps a branch for the release up: changes go
    /// there, and this tool stops.
    Maintained,
    /// The project has no branch for the release.
    NoBranch,
    /// It has one that dist-git moved on without, with the day of the
    /// newest commit on each side.
    LeftBehind { source: String, dist: String },
}

/// GitLab: gitlab.com, or `CENTOS_CONTRIBUTE_GITLAB_BASE` (a test's
/// local server).
pub fn gitlab_base() -> String {
    std::env::var("CENTOS_CONTRIBUTE_GITLAB_BASE").unwrap_or_else(|_| "https://gitlab.com".into())
}

/// Where a GitLab project is browsed.
pub fn project_url(path: &str) -> String {
    format!("{}/{path}", gitlab_base().trim_end_matches('/'))
}

/// Whether `name` could be a package's: what a GitLab project path
/// takes, so a typo with a space or a slash is caught before it is
/// looked up.
pub fn package_name(name: &str) -> Result<String, String> {
    let name = name.trim();
    let ok = !name.is_empty()
        && name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || "._+-".contains(c))
        && !name.starts_with(['-', '.']);
    match ok {
        true => Ok(name.to_string()),
        false => Err(format!(
            "'{name}' is not a package name: give the source package's, as in its \
             dist-git repository (zlib, python3.12)"
        )),
    }
}

/// Whether `text` could name a package the ways a person does: its
/// name, a build, an RPM file or a file it ships
/// ([`sandogasa_pkgref::Reference`]). The text itself, trimmed, when it
/// could, and what is wrong with it otherwise.
pub fn package_ref(text: &str) -> Result<String, String> {
    sandogasa_pkgref::Reference::parse(text)
        .map(|_| text.trim().to_string())
        .map_err(|e| e.to_string())
}

/// The CentOS Stream branches among `names` that take contributions:
/// `c<N>s` itself, from [`OLDEST_MAJOR`] on, newest first.
pub fn stream_branches(names: &[String]) -> Vec<String> {
    let mut majors: Vec<u32> = names
        .iter()
        .filter(|n| stream_major(n).is_some_and(|m| **n == format!("c{m}s")))
        .filter_map(|n| stream_major(n))
        .filter(|m| *m >= OLDEST_MAJOR)
        .collect();
    majors.sort_unstable_by(|a, b| b.cmp(a));
    majors.dedup();
    majors.iter().map(|m| format!("c{m}s")).collect()
}

/// The full path of every live (unarchived) project under CentOS
/// Stream's source-git group, subgroups included: what
/// [`sandogasa_cbs::source_git_project`] finds a package's in, when it
/// has one (the kernel, `qemu-kvm`).
pub fn source_projects(verbose: bool) -> Result<Vec<String>, String> {
    let base = gitlab_base();
    if verbose {
        eprintln!("[centos-contribute] listing the live projects under {STREAM_SOURCE_GROUP}");
    }
    Ok(
        sandogasa_gitlab::GroupClient::new(&base, STREAM_SOURCE_GROUP, "")
            .and_then(|group| group.live_projects())
            .map_err(|e| format!("cannot list CentOS Stream's source-git projects on {base}: {e}"))?
            .into_iter()
            .map(|p| p.path_with_namespace)
            .collect(),
    )
}

/// The branches of a package's source-git `project`, with when each
/// last changed.
pub fn source_heads(project: &str, verbose: bool) -> Result<Vec<Head>, String> {
    let base = gitlab_base();
    if verbose {
        eprintln!("[centos-contribute] reading the branches of {project}");
    }
    Ok(sandogasa_gitlab::Client::new(&base, project, "")
        .and_then(|client| client.list_branches())
        .map_err(|e| format!("cannot read {project} on {base}: {e}"))?
        .into_iter()
        .map(head)
        .collect())
}

/// Where the changes to `branch` of dist-git go, for a package whose
/// source-git project has the branches `source`: there, while the
/// project has a branch of that name that dist-git has not left
/// behind ([`sandogasa_cbs::source_git_left_behind`]).
pub fn source_git(branch: &Head, source: &[Head]) -> SourceGit {
    let Some(theirs) = source.iter().find(|h| h.name == branch.name) else {
        return SourceGit::NoBranch;
    };
    match (&theirs.at, &branch.at) {
        (Some(source), Some(dist)) if sandogasa_cbs::source_git_left_behind(source, dist) => {
            SourceGit::LeftBehind {
                source: day(source),
                dist: day(dist),
            }
        }
        _ => SourceGit::Maintained,
    }
}

/// What to say for a package maintained in source-git, at `project`:
/// the tool stops there. `branches` are the ones it is maintained
/// there for; none names the package as a whole (the kernel).
pub fn source_git_refusal(package: &str, project: &str, branches: &[String]) -> String {
    let which = match branches {
        [] => String::new(),
        some => format!(" for {}", some.join(", ")),
    };
    format!(
        "{package} is maintained in source-git{which}, at {}: changes go there as merge \
         requests against the source tree, not to its dist-git repository, which is \
         generated from it. That workflow is not one this tool guides; see the \
         project's README for how to contribute. Nothing was searched, filed or \
         forked.",
        project_url(project)
    )
}

/// What to tell someone whose package has a source-git `project` that
/// does not carry `branch`, so they can judge the call: nothing when
/// it does.
pub fn dist_git_note(
    package: &str,
    project: &str,
    branch: &str,
    state: &SourceGit,
) -> Option<String> {
    let url = project_url(project);
    match state {
        SourceGit::Maintained => None,
        SourceGit::NoBranch => Some(format!(
            "{package} has a source-git project, {url}, with no {branch} branch: changes \
             to {branch} are taken to go to dist-git."
        )),
        SourceGit::LeftBehind { source, dist } => Some(format!(
            "{package} has a source-git project, {url}, whose {branch} branch last \
             changed on {source}, and dist-git's on {dist}: changes to {branch} are taken \
             to go to dist-git."
        )),
    }
}

/// The Stream branches of `package`'s dist-git repository that take
/// contributions, newest first, with when each last changed; `None`
/// when CentOS Stream has no such package.
pub fn branches(package: &str, verbose: bool) -> Result<Option<Vec<Head>>, String> {
    let base = gitlab_base();
    let path = stream_project(package);
    if verbose {
        eprintln!("[centos-contribute] reading {path} and its branches");
    }
    let unreachable = |e: Box<dyn std::error::Error>| format!("cannot read {path} on {base}: {e}");
    let client = sandogasa_gitlab::Client::new(&base, &path, "").map_err(unreachable)?;
    if client.project().map_err(unreachable)?.is_none() {
        return Ok(None);
    }
    let all: Vec<Head> = client
        .list_branches()
        .map_err(unreachable)?
        .into_iter()
        .map(head)
        .collect();
    let names: Vec<String> = all.iter().map(|h| h.name.clone()).collect();
    Ok(Some(
        stream_branches(&names)
            .iter()
            .filter_map(|name| all.iter().find(|h| h.name == *name).cloned())
            .collect(),
    ))
}

/// The package every CentOS Stream release has, whose dist-git branches
/// are therefore the releases there are.
const RELEASE_PACKAGE: &str = "centos-release";

/// The branches of the CentOS Stream releases that take contributions
/// and have been released, newest first: the ones whose repositories
/// can be asked what a package is built from. A package's own
/// repository may have a branch for a release still to come.
pub fn released(verbose: bool) -> Result<Vec<String>, String> {
    match branches(RELEASE_PACKAGE, verbose)? {
        Some(heads) => Ok(heads.into_iter().map(|h| h.name).collect()),
        None => Err(format!(
            "cannot tell which CentOS Stream releases there are: there is no {}",
            project_url(&stream_project(RELEASE_PACKAGE))
        )),
    }
}

/// `wanted`, when it is one of `branches`; an error saying which there
/// are otherwise, and why c8s is not among them.
pub fn chosen_branch(package: &str, wanted: &str, branches: &[String]) -> Result<String, String> {
    if branches.iter().any(|b| b == wanted) {
        return Ok(wanted.to_string());
    }
    if stream_major(wanted).is_some_and(|m| m < OLDEST_MAJOR) {
        return Err(format!(
            "{wanted} has reached its end of life and takes no contributions; {package} \
             has {}",
            listed(branches)
        ));
    }
    Err(format!(
        "{package} has no CentOS Stream branch {wanted}; it has {}",
        listed(branches)
    ))
}

/// A branch as GitLab lists it, down to its name and its head's date.
fn head(branch: sandogasa_gitlab::Branch) -> Head {
    Head {
        name: branch.name,
        at: branch.commit.and_then(|c| c.committed_date),
    }
}

/// The day of an RFC 3339 date: `2026-11-05`.
fn day(date: &str) -> String {
    date.get(..10).unwrap_or(date).to_string()
}

/// `branches` as a sentence names them.
fn listed(branches: &[String]) -> String {
    match branches {
        [] => "none that takes contributions".to_string(),
        some => some.join(", "),
    }
}

#[cfg(test)]
pub mod tests {
    use super::*;
    use sandogasa_cbs::SourceGitProject;
    use sandogasa_config::test_support::EnvGuard;
    use serde_json::json;
    use wiremock::matchers::{method, path, query_param};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    /// Answer the source-git listing with the projects at `paths`.
    pub async fn mount_source_git(server: &MockServer, paths: &[&str]) {
        let projects: Vec<_> = paths
            .iter()
            .map(|p| {
                let name = p.rsplit('/').next().unwrap();
                json!({"name": name, "path": name, "path_with_namespace": p})
            })
            .collect();
        Mock::given(method("GET"))
            .and(path("/api/v4/groups/redhat%2Fcentos-stream%2Fsrc/projects"))
            .and(query_param("archived", "false"))
            .and(query_param("include_subgroups", "true"))
            .respond_with(ResponseTemplate::new(200).set_body_json(projects))
            .mount(server)
            .await;
    }

    /// Answer for `package`'s dist-git project, with `branches`.
    pub async fn mount_package(server: &MockServer, package: &str, branches: &[&str]) {
        let project = mount_project(server, package).await;
        let names: Vec<_> = branches.iter().map(|b| json!({"name": b})).collect();
        Mock::given(method("GET"))
            .and(path(format!("{project}/repository/branches")))
            .respond_with(ResponseTemplate::new(200).set_body_json(names))
            .mount(server)
            .await;
    }

    /// Answer for `package`'s dist-git project itself, giving its API
    /// path: its branches are [`mount_heads`]'s to answer for.
    pub async fn mount_project(server: &MockServer, package: &str) -> String {
        let project = format!("/api/v4/projects/redhat%2Fcentos-stream%2Frpms%2F{package}");
        Mock::given(method("GET"))
            .and(path(project.clone()))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "id": 7,
                "path_with_namespace": format!("redhat/centos-stream/rpms/{package}"),
                "web_url": format!("https://gitlab.com/redhat/centos-stream/rpms/{package}"),
                "ssh_url_to_repo": "git@gitlab.com:x.git",
                "http_url_to_repo": "https://gitlab.com/x.git",
            })))
            .mount(server)
            .await;
        project
    }

    /// Answer for the branches of `project` (`rpms/openssl`,
    /// `src/openssl`), each with the day of its newest commit.
    pub async fn mount_heads(server: &MockServer, project: &str, heads: &[(&str, &str)]) {
        let branches: Vec<_> = heads
            .iter()
            .map(|(name, day)| {
                json!({
                    "name": name,
                    "commit": {"committed_date": format!("{day}T12:00:00.000+00:00")},
                })
            })
            .collect();
        let encoded = format!("redhat/centos-stream/{project}").replace('/', "%2F");
        Mock::given(method("GET"))
            .and(path(format!(
                "/api/v4/projects/{encoded}/repository/branches"
            )))
            .respond_with(ResponseTemplate::new(200).set_body_json(branches))
            .mount(server)
            .await;
    }

    /// A branch whose newest commit was made on `day`, or is not known.
    fn at(name: &str, day: Option<&str>) -> Head {
        Head {
            name: name.to_string(),
            at: day.map(|d| format!("{d}T12:00:00.000+00:00")),
        }
    }

    fn strings(names: &[&str]) -> Vec<String> {
        names.iter().map(|n| n.to_string()).collect()
    }

    #[test]
    fn the_stream_branches_are_the_live_releases_newest_first() {
        let names = strings(&[
            "c8s",
            "c9s",
            "c10s",
            "c9s-CVE-2026-1",
            "main",
            "c10s-proposed-RHEL-1",
            "rhel-9.6",
            "c11s",
        ]);
        assert_eq!(stream_branches(&names), ["c11s", "c10s", "c9s"]);
        assert!(stream_branches(&strings(&["main", "c8s"])).is_empty());
    }

    #[test]
    fn a_package_name_is_what_a_project_path_takes() {
        for good in ["zlib", " python3.12 ", "libstdc++", "perl-IO_Socket"] {
            assert_eq!(package_name(good).unwrap(), good.trim());
        }
        for bad in ["", "two words", "rpms/zlib", "-zlib", ".git", "a;b"] {
            let err = package_name(bad).unwrap_err();
            assert!(err.contains("is not a package name"), "{err}");
        }
    }

    #[test]
    fn a_branch_the_package_lacks_is_refused_naming_those_it_has() {
        let has = strings(&["c10s", "c9s"]);
        assert_eq!(chosen_branch("zlib", "c9s", &has).unwrap(), "c9s");
        assert_eq!(
            chosen_branch("zlib", "c11s", &has).unwrap_err(),
            "zlib has no CentOS Stream branch c11s; it has c10s, c9s"
        );
        let eol = chosen_branch("zlib", "c8s", &has).unwrap_err();
        assert!(eol.starts_with("c8s has reached its end of life"), "{eol}");
        let none = chosen_branch("zlib", "c10s", &[]).unwrap_err();
        assert!(
            none.ends_with("it has none that takes contributions"),
            "{none}"
        );
    }

    #[test]
    #[serial_test::serial]
    fn a_source_git_package_is_found_and_a_dist_git_one_gives_its_branches() {
        let runtime = sandogasa_cli::runtime::runtime().unwrap();
        let server = runtime.block_on(MockServer::start());
        runtime.block_on(async {
            mount_source_git(
                &server,
                &[
                    "redhat/centos-stream/src/qemu-kvm",
                    "redhat/centos-stream/src/kernel/centos-stream-10",
                ],
            )
            .await;
            mount_package(&server, "zlib", &["c8s", "c9s", "c10s", "main"]).await;
        });
        let _env = EnvGuard::new(&[("CENTOS_CONTRIBUTE_GITLAB_BASE", &server.uri())]);
        let live = source_projects(true).unwrap();
        let project = |package, major| sandogasa_cbs::source_git_project(package, major, &live);
        assert_eq!(
            project("qemu-kvm", None),
            Some(SourceGitProject::Branches(
                "redhat/centos-stream/src/qemu-kvm".to_string()
            ))
        );
        assert_eq!(
            project("kernel", Some(10)),
            Some(SourceGitProject::Release(
                "redhat/centos-stream/src/kernel/centos-stream-10".to_string()
            ))
        );
        // A package with no live project there is dist-git's.
        assert_eq!(project("zlib", Some(10)), None);
        let refusal = source_git_refusal("qemu-kvm", "redhat/centos-stream/src/qemu-kvm", &[]);
        assert!(
            refusal.starts_with(&format!(
                "qemu-kvm is maintained in source-git, at {}/redhat/centos-stream/src/qemu-kvm",
                server.uri()
            )),
            "{refusal}"
        );
        assert_eq!(
            branches("zlib", true).unwrap(),
            Some(vec![at("c10s", None), at("c9s", None)])
        );
        // No such package: GitLab answers 404.
        assert_eq!(branches("nope", false).unwrap(), None);
    }

    #[test]
    fn a_release_is_source_gits_only_while_its_branch_there_is_kept_up() {
        // What openssl looks like: one source-git branch, years behind.
        let source = [
            at("c9s", Some("2022-09-12")),
            at("main", Some("2022-01-01")),
        ];
        assert_eq!(
            source_git(&at("c10s", Some("2026-11-27")), &source),
            SourceGit::NoBranch
        );
        assert_eq!(
            source_git(&at("c9s", Some("2026-11-27")), &source),
            SourceGit::LeftBehind {
                source: "2022-09-12".to_string(),
                dist: "2026-11-27".to_string(),
            }
        );
        // Kept up: generated a few days later, a mass rebuild months
        // after a quiet tree's last change, or a tree ahead of dist-git.
        for dist in ["2022-09-16", "2023-01-20", "2021-08-09"] {
            assert_eq!(
                source_git(&at("c9s", Some(dist)), &source),
                SourceGit::Maintained,
                "{dist}"
            );
        }
        // A branch that is there counts until the dates say otherwise.
        assert_eq!(source_git(&at("c9s", None), &source), SourceGit::Maintained);
        assert_eq!(
            source_git(&at("c9s", Some("2026-11-27")), &[at("c9s", None)]),
            SourceGit::Maintained
        );
    }

    #[test]
    #[serial_test::serial]
    fn what_is_said_names_the_project_the_branch_and_the_dates() {
        let _env = EnvGuard::new(&[("CENTOS_CONTRIBUTE_GITLAB_BASE", "https://gitlab.test")]);
        let project = "redhat/centos-stream/src/openssl";
        let url = "https://gitlab.test/redhat/centos-stream/src/openssl";
        let one = source_git_refusal("openssl", project, &strings(&["c9s"]));
        assert!(
            one.starts_with(&format!(
                "openssl is maintained in source-git for c9s, at {url}: changes go there"
            )),
            "{one}"
        );
        assert!(
            one.ends_with("Nothing was searched, filed or forked."),
            "{one}"
        );
        let two = source_git_refusal("openssl", project, &strings(&["c10s", "c9s"]));
        assert!(
            two.starts_with("openssl is maintained in source-git for c10s, c9s, at "),
            "{two}"
        );

        assert_eq!(
            dist_git_note("openssl", project, "c9s", &SourceGit::Maintained),
            None
        );
        assert_eq!(
            dist_git_note("openssl", project, "c10s", &SourceGit::NoBranch).unwrap(),
            format!(
                "openssl has a source-git project, {url}, with no c10s branch: changes to \
                 c10s are taken to go to dist-git."
            )
        );
        let behind = SourceGit::LeftBehind {
            source: "2022-09-12".to_string(),
            dist: "2026-11-27".to_string(),
        };
        assert_eq!(
            dist_git_note("openssl", project, "c9s", &behind).unwrap(),
            format!(
                "openssl has a source-git project, {url}, whose c9s branch last changed on \
                 2022-09-12, and dist-git's on 2026-11-27: changes to c9s are taken to go \
                 to dist-git."
            )
        );
    }

    #[test]
    #[serial_test::serial]
    fn branches_come_with_when_they_last_changed() {
        let runtime = sandogasa_cli::runtime::runtime().unwrap();
        let server = runtime.block_on(MockServer::start());
        runtime.block_on(async {
            mount_project(&server, "openssl").await;
            mount_heads(
                &server,
                "rpms/openssl",
                &[
                    ("c8s", "2026-11-27"),
                    ("c9s", "2026-11-27"),
                    ("c10s", "2026-11-26"),
                ],
            )
            .await;
            mount_heads(
                &server,
                "src/openssl",
                &[("c9s", "2022-09-12"), ("stage", "2022-09-01")],
            )
            .await;
        });
        let _env = EnvGuard::new(&[("CENTOS_CONTRIBUTE_GITLAB_BASE", &server.uri())]);
        assert_eq!(
            branches("openssl", false).unwrap().unwrap(),
            [
                at("c10s", Some("2026-11-26")),
                at("c9s", Some("2026-11-27"))
            ]
        );
        assert_eq!(
            source_heads("redhat/centos-stream/src/openssl", true).unwrap(),
            [
                at("c9s", Some("2022-09-12")),
                at("stage", Some("2022-09-01"))
            ]
        );
        // A project GitLab does not answer for is an error, not "no
        // branches": that would read as a package that left source-git.
        let err = source_heads("redhat/centos-stream/src/nope", false).unwrap_err();
        assert!(
            err.starts_with("cannot read redhat/centos-stream/src/nope on http"),
            "{err}"
        );
    }

    #[test]
    #[serial_test::serial]
    fn a_gitlab_that_cannot_be_read_is_an_error_naming_it() {
        let _env = EnvGuard::new(&[("CENTOS_CONTRIBUTE_GITLAB_BASE", "http://127.0.0.1:1")]);
        let err = source_projects(false).unwrap_err();
        assert!(
            err.starts_with(
                "cannot list CentOS Stream's source-git projects on http://127.0.0.1:1"
            ),
            "{err}"
        );
        let err = branches("zlib", false).unwrap_err();
        assert!(
            err.starts_with("cannot read redhat/centos-stream/rpms/zlib on http://127.0.0.1:1"),
            "{err}"
        );
    }
}
