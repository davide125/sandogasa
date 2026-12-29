// SPDX-License-Identifier: Apache-2.0 OR MIT

use clap::{Args, Parser, Subcommand};
use hs_intake::{
    compare, compare_buildrequires, compare_provides, compare_requires, safe_to_backport,
};

#[derive(Parser)]
#[command(
    about,
    long_about = None,
    max_term_width = 80,
    version = sandogasa_cli::version!(),
    before_help = sandogasa_cli::banner!()
)]
struct Cli {
    #[command(subcommand)]
    command: Commands,
}

/// Exit status of `safe-to-backport` for a report with concerns.
const CONCERNS: i32 = 1;

/// Exit status when there is no report, as a query failed or the package
/// doesn't exist; clap exits with the same for a wrong command line.
const NO_RESULT: i32 = 2;

/// Positional arguments and flags shared by the three
/// `compare-*` subcommands.
#[derive(Args)]
struct CompareArgs {
    /// Source RPM name (e.g. "systemd").
    srpm: String,
    /// Branch to compare from (e.g. "rawhide").
    source_branch: String,
    /// Branch to compare to (e.g. "hs.el10").
    target_branch: String,
    /// Output as JSON.
    #[arg(long)]
    json: bool,
    /// Also show unchanged entries.
    #[arg(long)]
    show_unchanged: bool,
}

#[derive(Subcommand)]
enum Commands {
    /// Compare the BuildRequires of a source package between two branches.
    ///
    /// The exit status is 0 whether or not there are differences, and 2 when
    /// there is no result, because a query failed or neither branch has the
    /// package.
    CompareBuildRequires(CompareArgs),
    /// Compare the Provides of a source package between two branches.
    ///
    /// The exit status is 0 whether or not there are differences, and 2 when
    /// there is no result, because a query failed or neither branch has the
    /// package.
    CompareProvides(CompareArgs),
    /// Compare the Requires of a source package between two branches.
    ///
    /// The exit status is 0 whether or not there are differences, and 2 when
    /// there is no result, because a query failed or neither branch has the
    /// package.
    CompareRequires(CompareArgs),
    /// Check if a source package is safe to backport between branches.
    ///
    /// The exit status is 0 when the backport is safe, 1 when there are
    /// concerns, and 2 when there is no result, because a query failed or the
    /// source branch doesn't have the package. With 2, nothing is printed on
    /// standard output, only the error on standard error.
    SafeToBackport {
        /// Source RPM name (e.g. "systemd").
        srpm: String,
        /// Branch to backport to (e.g. "hs.el10").
        target_branch: String,
        /// Branch to take the package from (e.g. "rawhide").
        source_branch: String,
        /// Additional branches to check for reverse dependencies (comma-separated).
        #[arg(long, value_delimiter = ',')]
        also_check: Vec<String>,
        /// Output as JSON.
        #[arg(long)]
        json: bool,
    },
}

/// Run one `compare-*` subcommand: `compare` produces the diff for
/// the attribute, `label` names it in the rendered output.
fn run_compare(
    args: &CompareArgs,
    label: &str,
    compare_fn: fn(&str, &str, &str) -> Result<compare::CompareResult, compare::Error>,
) {
    match compare_fn(&args.srpm, &args.source_branch, &args.target_branch) {
        Ok(cmp) => {
            if args.json {
                println!("{}", serde_json::to_string_pretty(&cmp).unwrap());
            } else {
                compare::print_result(
                    &cmp,
                    label,
                    &args.source_branch,
                    &args.target_branch,
                    args.show_unchanged,
                );
            }
        }
        Err(e) => {
            eprintln!("Error: {e}");
            std::process::exit(NO_RESULT);
        }
    }
}

fn main() {
    sandogasa_cli::init();
    let cli = sandogasa_cli::parse_with_defaults::<Cli>(env!("CARGO_PKG_NAME"));

    match cli.command {
        Commands::CompareBuildRequires(args) => run_compare(
            &args,
            "BuildRequire",
            compare_buildrequires::compare_buildrequires,
        ),
        Commands::CompareProvides(args) => {
            run_compare(&args, "Provide", compare_provides::compare_provides)
        }
        Commands::CompareRequires(args) => {
            run_compare(&args, "Require", compare_requires::compare_requires)
        }
        Commands::SafeToBackport {
            srpm,
            target_branch,
            source_branch,
            json,
            also_check,
        } => {
            match safe_to_backport::safe_to_backport(
                &srpm,
                &target_branch,
                &source_branch,
                &also_check,
            ) {
                Ok(result) => {
                    if json {
                        println!("{}", serde_json::to_string_pretty(&result).unwrap());
                    } else {
                        safe_to_backport::print_result(
                            &result,
                            &srpm,
                            &target_branch,
                            &source_branch,
                        );
                    }
                    if !result.safe {
                        std::process::exit(CONCERNS);
                    }
                }
                Err(e) => {
                    eprintln!("Error: {e}");
                    std::process::exit(NO_RESULT);
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    /// The committed man page is generated from this CLI; see
    /// `sandogasa_cli::man` and `scripts/gen-man.sh`.
    #[test]
    fn man_page_matches_cli() {
        sandogasa_cli::man::check::<super::Cli>(
            concat!(env!("CARGO_MANIFEST_DIR"), "/man/hs-intake.1"),
            env!("CARGO_PKG_VERSION"),
        );
    }
}
