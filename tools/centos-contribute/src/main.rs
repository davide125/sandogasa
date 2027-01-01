// SPDX-License-Identifier: Apache-2.0 OR MIT

mod ask;
mod config;
mod embargo;
mod flow;
mod gitlab;
mod guide;
mod jira;
mod kind;
mod prep;
mod propose;
mod source;
mod stream;

use std::process::ExitCode;

use clap::{Parser, Subcommand};

/// Help with a contribution to CentOS Stream, with a subcommand for each
/// part of the way.
///
/// contribute takes a change from the package it is for to the steps of
/// its merge request: it finds or files the RHEL issue the change needs,
/// and offers to fork the package and check it out. propose-update asks
/// the CentOS Proposed Updates SIG to carry a merge request until CentOS
/// Stream ships it. config sets up the Jira login and the GitLab token
/// those two file with.
#[derive(Parser)]
#[command(
    about,
    max_term_width = 80,
    version = sandogasa_cli::version!(),
    before_help = sandogasa_cli::banner!(),
)]
struct Cli {
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    /// Set up the Jira login and GitLab token the tool files with
    ///
    /// Ask for the Atlassian email and API token contribute files RHEL
    /// issues with, then for the GitLab token propose-update files its
    /// request with, and check each with its service. Both are kept where
    /// the sandogasa tools share them, so a login another of them set up
    /// is found here. The GitLab token is optional: Enter leaves it out.
    ///
    /// --token with a service's host asks for that token alone, so
    /// someone who only proposes updates sets up GitLab's without a Jira
    /// login.
    Config(sandogasa_cli::ConfigArgs),

    /// Guide a contribution to a CentOS Stream package
    ///
    /// Ask which package and what kind of change (a security fix, a bug
    /// fix or an enhancement), find or file the RHEL issue it needs in
    /// Red Hat's Jira, offer to fork the package and check it out, and
    /// print the steps left for the merge request.
    ///
    /// Every question has a flag that answers it; without a terminal, or
    /// with --json, nothing is asked and a missing answer is an error
    /// naming its flag. An issue in Red Hat's Jira cannot be edited once
    /// filed, so the draft is shown exactly as it would be filed, and
    /// filing is confirmed: --yes alone never files, it takes --file too.
    ///
    /// The package is named by what is at hand: its name or a binary
    /// package's, a build as rpm -q prints it, an RPM file, or a file it
    /// ships. The source package is found with fedrq in the release's
    /// repositories, in every released branch when --branch is not given,
    /// and the release is asked for only when they build the name from
    /// different source packages. The packages looked among are those of
    /// this machine's architecture, or of --arch. A package of a CentOS
    /// SIG or of EPEL is not CentOS Stream's: the tool says whose it is,
    /// points to that project's documentation, and stops.
    ///
    /// A security fix is asked first whether its issue is embargoed, that
    /// is, not public yet (--embargoed), and otherwise for the CVE or CVEs
    /// it fixes (--cve). Each CVE is checked to be public; the issue one
    /// has on the release already is used, and one issue is drafted for
    /// the rest.
    ///
    /// An embargoed issue is not filed anywhere: the tool puts together a
    /// report for Red Hat Product Security (secalert@redhat.com),
    /// encrypted to their OpenPGP key when gpg is installed, and opens it
    /// in your mail client or prints it for you to send. Nothing about it
    /// is looked up, filed, forked or cached.
    ///
    /// A branch maintained in source-git (the kernel's, qemu-kvm's) takes
    /// contributions another way: the tool says where and stops. A
    /// source-git project with no branch for the release, or with one
    /// that dist-git left behind, is passed over with a note.
    Contribute(Box<flow::RunArgs>),

    /// Ask the Proposed Updates SIG to carry a merge request
    ///
    /// File a request in the CentOS Proposed Updates SIG's tracker for a
    /// merge request of a CentOS Stream package, so the SIG builds the
    /// change and ships it until CentOS Stream does. The merge request is
    /// given by its URL; without one it is the open merge request from
    /// the branch of the checkout in the current directory, the one at
    /// the checkout's commit when several forks use the branch's name.
    /// One at another commit, which only the branch's name ties to the
    /// checkout, is taken with a note, and --yes does not file a request
    /// for it: give its URL.
    ///
    /// The request names the merge request, the RHEL issues it resolves
    /// with their status, the CVEs it fixes with their severity, and the
    /// release, in the form of the SIG's own tracking issues. All of it
    /// is read anonymously, so only what is public is written. A merge
    /// request the SIG tracks already, or that was requested already, is
    /// not filed again: the run names the issue there is.
    ///
    /// The request is shown exactly as it would be filed, and filing is
    /// confirmed; --yes files without asking, and without a terminal, or
    /// with --json, nothing is filed without it. A request that may be
    /// incomplete, because Red Hat's Jira or the CVE sources did not
    /// answer, is shown with what was not read, and --yes does not file
    /// it. Filing needs a GitLab token (GITLAB_TOKEN, or the one config
    /// keeps), which is checked before anything is read; --dry-run
    /// needs none.
    ProposeUpdate(propose::ProposeArgs),
}

fn main() -> ExitCode {
    let cli = sandogasa_cli::parse_with_defaults::<Cli>(env!("CARGO_PKG_NAME"));
    let done = match cli.command {
        Command::Config(args) => config::run(&args).map_err(|e| e.to_string()),
        Command::Contribute(args) => contribute(&args),
        Command::ProposeUpdate(args) => propose(&args),
    };
    match done {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("error: {e}");
            ExitCode::FAILURE
        }
    }
}

/// Run the flow, printing its outcome as JSON when asked to.
fn contribute(args: &flow::RunArgs) -> Result<(), String> {
    // Before anything is asked or looked up: a fork needs its tools.
    if args.fork && !args.dry_run {
        sandogasa_cli::require_tools(prep::REQUIRED)?;
    }
    let outcome = flow::run(args, &flow::Env::detect(args.arch.as_deref())?)?;
    if args.json {
        let json = serde_json::to_string_pretty(&outcome).map_err(|e| e.to_string())?;
        println!("{json}");
    }
    match outcome.prepare_error {
        Some(e) => Err(format!("the fork and checkout stopped: {e}")),
        None => Ok(()),
    }
}

/// Propose an update, printing the outcome as JSON when asked to.
fn propose(args: &propose::ProposeArgs) -> Result<(), String> {
    let outcome = propose::run(args, &propose::Env::detect()?)?;
    if args.json {
        let json = serde_json::to_string_pretty(&outcome).map_err(|e| e.to_string())?;
        println!("{json}");
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::{Cli, Command};
    use clap::Parser;

    /// The flow's flags are `contribute`'s: the tool takes a subcommand,
    /// and a flag before one, or with none, is refused.
    #[test]
    fn the_flow_is_a_subcommand_and_its_flags_are_not_top_level_ones() {
        let parsed = Cli::try_parse_from([
            "centos-contribute",
            "contribute",
            "--package",
            "zlib",
            "--branch",
            "c10s",
        ])
        .unwrap_or_else(|e| panic!("{e}"));
        let Command::Contribute(args) = parsed.command else {
            panic!("not contribute");
        };
        assert_eq!(args.package.as_deref(), Some("zlib"));
        assert_eq!(args.branch.as_deref(), Some("c10s"));
        assert!(matches!(
            Cli::try_parse_from(["centos-contribute", "config"])
                .unwrap_or_else(|e| panic!("{e}"))
                .command,
            Command::Config(_)
        ));
        let parsed = Cli::try_parse_from([
            "centos-contribute",
            "propose-update",
            "https://gitlab.com/redhat/centos-stream/rpms/zlib/-/merge_requests/3",
            "--dry-run",
        ])
        .unwrap_or_else(|e| panic!("{e}"));
        let Command::ProposeUpdate(args) = parsed.command else {
            panic!("not propose-update");
        };
        assert!(args.dry_run && args.merge_request.is_some());
        assert!(Cli::try_parse_from(["centos-contribute", "--package", "zlib"]).is_err());
        assert!(Cli::try_parse_from(["centos-contribute"]).is_err());
    }

    /// The committed man page is generated from this CLI; see
    /// `sandogasa_cli::man` and `scripts/gen-man.sh`.
    #[test]
    fn man_page_matches_cli() {
        sandogasa_cli::man::check::<super::Cli>(
            concat!(env!("CARGO_MANIFEST_DIR"), "/man/centos-contribute.1"),
            env!("CARGO_PKG_VERSION"),
        );
    }
}
