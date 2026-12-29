// SPDX-License-Identifier: Apache-2.0 OR MIT

use std::fs::{File, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};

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

/// Exit status when there is no report, as a query failed, the package
/// doesn't exist or the `--json-file` can't be written; clap exits with the same for a wrong command line.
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
    /// concerns, and 2 when there is no result, because a query failed, the
    /// source branch doesn't have the package or the --json-file can't be
    /// written. With 2, nothing is printed on standard output, only the error
    /// on standard error.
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
        /// Also write the JSON to this file, replacing it.
        ///
        /// The report is still printed on standard output. Read the file only
        /// when the exit status is 0 or 1: with 2, it can hold an older result
        /// or nothing.
        #[arg(long, value_name = "PATH")]
        json_file: Option<PathBuf>,
    },
}

/// Say why there is no result, and exit.
fn no_result(error: impl std::fmt::Display) -> ! {
    eprintln!("Error: {error}");
    std::process::exit(NO_RESULT);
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
        Err(e) => no_result(e),
    }
}

/// What went wrong with the `--json-file` at `path`.
fn json_file_error(path: &Path, error: std::io::Error) -> String {
    format!("cannot write {}: {error}", path.display())
}

/// Replace what `file` holds with `text`, leaving it empty rather than cut
/// short when that fails. A pipe or a device has nothing to replace.
fn replace_contents(file: &mut File, text: &str) -> std::io::Result<()> {
    let regular = file.metadata()?.is_file();
    if regular {
        file.set_len(0)?;
    }
    let written = file.write_all(text.as_bytes());
    if written.is_err() && regular {
        let _ = file.set_len(0);
    }
    written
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
            json_file,
            also_check,
        } => {
            // Before the queries, so a path that can't be written fails at
            // once; what the file holds is replaced only by a result.
            let mut open = OpenOptions::new();
            open.write(true).create(true).truncate(false);
            let json_file = json_file.map(|path| match open.open(&path) {
                Ok(file) => (path, file),
                Err(e) => no_result(json_file_error(&path, e)),
            });
            match safe_to_backport::safe_to_backport(
                &srpm,
                &target_branch,
                &source_branch,
                &also_check,
            ) {
                Ok(result) => {
                    if let Some((path, mut file)) = json_file {
                        let text = serde_json::to_string_pretty(&result).unwrap();
                        if let Err(e) = replace_contents(&mut file, &format!("{text}\n")) {
                            // The queries took a while: still show the report,
                            // but not where only a result goes.
                            eprint!(
                                "{}",
                                safe_to_backport::format_result(
                                    &result,
                                    &srpm,
                                    &target_branch,
                                    &source_branch,
                                )
                            );
                            no_result(json_file_error(&path, e));
                        }
                    }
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
                Err(e) => no_result(e),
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
