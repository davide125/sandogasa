// SPDX-License-Identifier: Apache-2.0 OR MIT

use std::io::{IsTerminal, Write};
use std::path::{Path, PathBuf};
use std::process::ExitCode;

use clap::{Args, Parser, Subcommand};
use sandogasa_config::{ConfigFile, identity};

use fedora_review_digest::bugzilla::{self, Verdict};
use fedora_review_digest::checklist::{self, Item, Mark, Resolution, ReviewedIssue};
use fedora_review_digest::registry::Latest;
use fedora_review_digest::review::{Generator, Issue, Review};
use fedora_review_digest::service::Found;
use fedora_review_digest::service::linked::{Checked, Current, Links};
use fedora_review_digest::service::record::{Local, Marked, Record};
use fedora_review_digest::{color, config, cratesio, hackage, pyp2spec, pypi, runner, service};
use sandogasa_bugzilla::BzClient;

use sandogasa_review::resolve_interactive;

use fedora_review_digest::secrets::BUGZILLA_URL;

/// The name the tool's config is kept under.
const TOOL: &str = "fedora-review-digest";

/// The issues that the reviewer settles, not the package: whether the
/// review is of the package on the bug, and whether they inspected it.
const CURRENT: &str = "ReviewIsCurrent";
const INSPECTED: &str = "ReviewIsInspected";

// The keyring lives here, not in the library: the library is built
// without cfg(test) for this binary's tests, so a keyring it chose
// could be the user's.
sandogasa_config::keyring_fn!();

#[derive(Parser)]
#[command(
    about,
    long_about = None,
    max_term_width = 80,
    version = sandogasa_cli::version!(),
    before_help = sandogasa_cli::banner!(),
    args_conflicts_with_subcommands = true,
)]
struct Cli {
    #[command(subcommand)]
    command: Option<Command>,

    /// Deprecated: `digest` without the subcommand's name.
    #[command(flatten)]
    digest: DigestArgs,
}

#[derive(Subcommand)]
enum Command {
    /// Set up or verify the Bugzilla API key used by `--post`.
    Config(sandogasa_cli::ConfigArgs),
    /// Digest an existing fedora-review result.
    Digest(DigestArgs),
    /// Run fedora-review on a bug, then digest the result.
    Run(Box<RunArgs>),
}

#[derive(Args)]
struct RunArgs {
    /// Review-request Bugzilla bug id (fedora-review -b).
    #[arg(value_name = "BUGID")]
    bug: String,

    /// COPR(s) with staged deps (owner/project; CSV ok)
    #[arg(
        long,
        value_delimiter = ',',
        value_name = "OWNER/PROJECT",
        help_heading = "Build"
    )]
    copr: Vec<String>,

    /// Run fedora-review again over a result that is there
    ///
    /// Without asking what to do with it. It is moved aside first, deleted
    /// once the new review is complete, and moved back if there is none.
    #[arg(long, help_heading = "Build")]
    fresh: bool,

    /// Mock config; doubles as the COPR chroot name
    #[arg(short, long, value_name = "NAME", help_heading = "Build")]
    mock_config: Option<String>,

    /// Extra mock option(s), appended to fedora-review -o
    #[arg(
        long,
        value_name = "OPT",
        allow_hyphen_values = true,
        help_heading = "Build"
    )]
    mock_option: Vec<String>,

    /// Stop after the fedora-review build (skip digest)
    #[arg(long, help_heading = "Build")]
    no_digest: bool,

    /// Extra repo baseurl(s) to build against (CSV ok)
    #[arg(
        long,
        value_delimiter = ',',
        value_name = "URL",
        help_heading = "Build"
    )]
    repo: Vec<String>,

    /// Unique mock buildroot suffix (mock --uniqueext)
    #[arg(long, value_name = "TEXT", help_heading = "Build")]
    uniqueext: Option<String>,

    /// Print the fedora-review command without running it
    #[arg(long, help_heading = "Writing")]
    dry_run: bool,

    #[command(flatten)]
    opts: DigestOpts,
}

#[derive(Args)]
struct DigestArgs {
    /// Result directory or bug id (local first, then Fedora review service)
    #[arg(value_name = "DIR-OR-BUGID")]
    input: Option<String>,

    /// Download the Fedora review service's build again
    ///
    /// In place of the one that is there, which is deleted once the new
    /// one is complete, along with the mark that it was inspected. A local
    /// review is left alone: `run --fresh` repeats it.
    #[arg(long, conflicts_with = "no_net", help_heading = "Selection")]
    fresh: bool,

    #[command(flatten)]
    opts: DigestOpts,
}

/// Digest options shared by the default action and `run` (which
/// flows into a digest after the fedora-review build).
#[derive(Args, Clone)]
struct DigestOpts {
    /// Skip service lookup, registry check and pyp2spec comparison
    #[arg(long, help_heading = "Selection")]
    no_net: bool,

    /// Base directory for bug-id lookup
    #[arg(
        long,
        value_name = "DIR",
        default_value = ".",
        help_heading = "Selection"
    )]
    reviews_dir: PathBuf,

    /// Post to Bugzilla: comment, review flag, claim
    #[arg(long, help_heading = "Writing")]
    post: bool,

    /// Accept inferred checklist marks without prompting
    #[arg(short = 'y', long, help_heading = "Writing")]
    yes: bool,

    /// Reviewer note placed above the review ("LGTM!")
    #[arg(short, long, value_name = "TEXT", help_heading = "Output")]
    comment: Option<String>,

    /// Show a Python spec's changes from pyp2spec with CMD (e.g. difft)
    #[arg(long, value_name = "CMD", help_heading = "Output")]
    diff_tool: Option<String>,
}

fn main() -> ExitCode {
    let cli = sandogasa_cli::parse_with_defaults::<Cli>(env!("CARGO_PKG_NAME"));
    let result = match cli.command {
        Some(Command::Config(args)) => cmd_config(&args),
        Some(Command::Digest(args)) => run(&args, true).map(|text| print!("{text}")),
        Some(Command::Run(args)) => cmd_run(&args),
        None => {
            // The bare form, kept until the next breaking release (#162).
            if let Some(input) = &cli.digest.input {
                warn_bare_form(input, &cli.digest);
            }
            run(&cli.digest, true).map(|text| print!("{text}"))
        }
    };
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("fedora-review-digest: {e}");
            ExitCode::FAILURE
        }
    }
}

/// Warn that the bare `fedora-review-digest <DIR-OR-BUGID>` is
/// deprecated, naming the `digest` command to use instead: the warning
/// in yellow, the command in bold green (DEVELOPMENT.md, "Colors"), set
/// apart by blank lines. At a terminal it waits for Enter, so the
/// warning is read before the review scrolls it away; without one it
/// carries on.
fn warn_bare_form(input: &str, digest: &DigestArgs) {
    use sandogasa_cli::style;
    let subcommand = match digest.fresh {
        true => "digest --fresh",
        false => "digest",
    };
    let color = style::stderr_color();
    eprintln!(
        "\n{}\n  {}\n(or `run <BUGID>` to run fedora-review first)\n",
        style::paint(
            "warning: fedora-review-digest without a subcommand is deprecated, \
             and goes at the next breaking release; use:",
            style::YELLOW,
            color,
        ),
        style::paint(
            &command_hint(subcommand, input, &digest.opts),
            &format!("{}{}", style::BOLD, style::GREEN),
            color,
        ),
    );
    if !digest.opts.yes && std::io::stdin().is_terminal() {
        eprint!("Press Enter to go on, Ctrl-C to stop: ");
        let _ = std::io::stderr().flush();
        let _ = read_answer();
        eprintln!();
    }
}

/// Bugzilla's verdict on `key` for the account `email`: `valid_login`
/// sends the key and asks whether it belongs to that account, so it
/// proves both, which is also why a refusal names the address as well
/// as the key. Shared by `config` and a key typed in at `--post`'s
/// prompt.
fn key_verdict(
    rt: &tokio::runtime::Runtime,
    key: &str,
    email: &str,
) -> sandogasa_cli::credential::KeyVerdict {
    use sandogasa_bugzilla::LoginCheck;
    use sandogasa_cli::credential::KeyVerdict;
    let client = match BzClient::new(BUGZILLA_URL).with_api_key(key.to_string()) {
        Ok(c) => c,
        Err(e) => return KeyVerdict::Unknown(format!("could not check: {e}")),
    };
    match rt.block_on(client.check_login(email)) {
        Ok(LoginCheck::Valid) => KeyVerdict::Accepted("valid.".to_string()),
        Ok(LoginCheck::NotRecognised) => KeyVerdict::Refused(format!(
            "not recognized for {email} — the key, or the address, is not \
             the one Bugzilla has."
        )),
        Ok(LoginCheck::Refused(why)) => KeyVerdict::Refused(format!("refused: {why}")),
        Ok(_) => KeyVerdict::Unknown("could not tell.".to_string()),
        Err(e) => KeyVerdict::Unknown(format!("could not check: {e}")),
    }
}

/// Why a request Bugzilla failed may have been refused, asked on demand
/// once it was (#164): Bugzilla's own reason when the key is the
/// problem ("The API key you specified has expired…"), with where to get
/// a new one; `None` when the key is fine, or that cannot be told.
fn key_refusal(rt: &tokio::runtime::Runtime, key: &str, email: &str) -> Option<String> {
    use sandogasa_cli::credential::KeyVerdict;
    match key_verdict(rt, key, email) {
        KeyVerdict::Refused(why) => Some(refusal_text(&why)),
        KeyVerdict::Accepted(_) | KeyVerdict::Unknown(_) => None,
    }
}

/// What to say about a key Bugzilla refused (`why`, from
/// [`key_verdict`]), and how to replace it.
fn refusal_text(why: &str) -> String {
    format!(
        "Bugzilla API key {why}\nCreate a new key at \
         https://bugzilla.redhat.com/userprefs.cgi?tab=apikey and save it with \
         `fedora-review-digest config`."
    )
}

/// Set up / verify the Bugzilla API key (and email, for validation):
/// the key in the desktop keyring when there is one, the rest at
/// `~/.config/fedora-review-digest/config.toml`.
fn cmd_config(args: &sandogasa_cli::ConfigArgs) -> Result<(), String> {
    use sandogasa_config::{Setting, ask};
    let cf = ConfigFile::for_tool(TOOL);
    // The user file alone, so saving does not copy /etc's values into it.
    let mut cfg: config::Config = cf.load_user().unwrap_or_default();
    // With --token, only the key is asked about, again.
    let host = fedora_review_digest::secrets::bugzilla()
        .service()
        .to_string();
    args.token.check([host.as_str()])?;
    let review = args.review_secret(&host);
    // A key kept in the keyring is the saved one (#79).
    let before = config::fill(keyring(), &mut cfg, review, &args.reenable());
    let hint = sandogasa_config::credentials::token_help(
        "sandogasa: Bugzilla API key",
        "fedora-review-digest",
        BUGZILLA_URL,
    );
    cfg.bugzilla.api_key = ask(
        &Setting::new("Bugzilla", "API key")
            .sensitive()
            .hint(hint.trim_end()),
        cfg.bugzilla.api_key.trim(),
        review,
    )
    .map_err(|e| e.to_string())?;
    // The email is the one the sandogasa tools share (#259): offered
    // from there, or from another tool, when this one has none.
    let email_host = identity::host_of(BUGZILLA_URL);
    let own_email = cfg.bugzilla.email.clone();
    if !args.tokens_only() {
        cfg.bugzilla.email = identity::prompt(
            &identity::BUGZILLA_EMAIL,
            &email_host,
            TOOL,
            cfg.bugzilla.email.trim(),
            &Setting::new("Bugzilla", "email").validated(&sandogasa_config::validate_email),
            args.all,
        )
        .map_err(|e| e.to_string())?;
    }
    let rt = tokio::runtime::Runtime::new().map_err(|e| e.to_string())?;
    let email = identity::resolve(&identity::BUGZILLA_EMAIL, &email_host, &cfg.bugzilla.email)
        .unwrap_or_default();
    let answer = cfg.bugzilla.email.clone();
    // Checked against the address too (`key_verdict`).
    cfg.bugzilla.api_key = sandogasa_cli::credential::validated_key_blocking(
        "Bugzilla",
        "API key",
        cfg.bugzilla.api_key.clone(),
        |key| key_verdict(&rt, key, &email),
    )
    .key;
    config::save(&cf, keyring(), &mut cfg, &before).map_err(|e| e.to_string())?;
    // Moved to the shared file once the rest is saved.
    if !args.tokens_only() {
        identity::settle(
            &identity::BUGZILLA_EMAIL,
            &email_host,
            TOOL,
            &identity::Answer::new(&own_email, &answer, args.all),
            &args.ask_to_share(),
        )
        .map_err(|e| e.to_string())?;
    }
    eprintln!("{}", sandogasa_config::saved_line(cf.path()));
    Ok(())
}

/// The `run` subcommand: invoke fedora-review (optionally with
/// extra dependency repos for builds whose deps are staged in a
/// COPR ahead of Rawhide), then flow straight into the digest —
/// a mock build takes minutes, so its result shouldn't dead-end.
fn cmd_run(args: &RunArgs) -> Result<(), String> {
    let review_args = runner::build_args(&runner::RunSpec {
        bug: args.bug.clone(),
        coprs: args.copr.clone(),
        repos: args.repo.clone(),
        mock_config: args.mock_config.clone(),
        uniqueext: args.uniqueext.clone(),
        mock_options: args.mock_option.clone(),
    })?;
    // fedora-review refuses to start when the bug's result directory is
    // already there ("… is in the way, please remove"), so settle that
    // first, and let a dry run say so.
    let existing = existing_result(&args.opts.reviews_dir, &args.bug);
    if args.dry_run {
        println!("{}", runner::display_command(&review_args));
        match &existing {
            Ok(None) => {}
            Ok(Some(dir)) if args.fresh => eprintln!(
                "note: {} is already there; the real run moves it aside, and deletes it once \
                 the new review is complete",
                dir.display()
            ),
            Ok(Some(dir)) => eprintln!(
                "note: {} is already there; the real run asks whether to reuse it",
                dir.display()
            ),
            Err(e) => eprintln!("note: the real run stops here: {e}"),
        }
        return Ok(());
    }
    let existing = existing?;
    note_earlier(&args.opts.reviews_dir, &args.bug);
    // Nobody has inspected a new build: known before it is made.
    let builds = existing.is_none() || args.fresh;
    if builds && args.opts.yes && args.opts.post && !args.no_digest {
        unattended(&[unread_issue()])?;
    }
    if builds && !args.no_digest {
        can_unpack(&args.opts, true)?;
    }
    let built_differently = !args.copr.is_empty()
        || !args.repo.is_empty()
        || args.mock_config.is_some()
        || !args.mock_option.is_empty()
        || args.uniqueext.is_some();
    let mut review = || runner::run_fedora_review(&review_args, &args.opts.reviews_dir);
    let reuse = match &existing {
        None => false,
        Some(dir) if args.fresh => {
            // Known before the result there is touched.
            check_replaceable(dir)?;
            runner::check_installed()?;
            if !args.no_digest {
                interactive(&args.opts, "accept the inferred marks")?;
            }
            review_again(dir, &args.bug, &args.opts.reviews_dir, &mut review)?;
            true
        }
        Some(dir) => {
            let interactive = !args.opts.yes && std::io::stdin().is_terminal();
            settle_existing(
                dir,
                &args.bug,
                &args.opts,
                interactive,
                built_differently,
                &mut || read_answer(),
                &mut |q| sandogasa_cli::confirm(q, false).unwrap_or(false),
            )?
        }
    };
    if !reuse {
        review().map_err(|why| {
            format!(
                "{why}; partial results (build logs, root.log) may still be under {}",
                args.opts.reviews_dir.display()
            )
        })?;
    }
    if args.no_digest {
        let dir = find_review_dir(&args.opts.reviews_dir, &args.bug)?;
        eprintln!("review results in {}", dir.display());
        return Ok(());
    }
    let digest = DigestArgs {
        input: Some(args.bug.clone()),
        fresh: false,
        opts: args.opts.clone(),
    };
    run(&digest, false).map(|text| print!("{text}"))
}

/// The results for `bug` under `reviews` that a `--fresh` moved aside
/// ([`service::aside`]) and that are still there: it was interrupted, or
/// failed halfway, or could not delete them.
fn earlier_results(reviews: &Path, bug: &str) -> Vec<PathBuf> {
    let prefix = service::aside_prefix(bug);
    let in_dir = |dir: &Path| {
        let entries = std::fs::read_dir(dir).into_iter().flatten().flatten();
        entries.map(|e| e.path()).collect::<Vec<_>>()
    };
    let named = |path: &PathBuf| {
        let name = path.file_name().unwrap_or_default().to_string_lossy();
        name.starts_with(&prefix)
    };
    let mut found: Vec<PathBuf> = in_dir(reviews)
        .iter()
        .filter(|p| named(p))
        .flat_map(|aside| in_dir(aside))
        .collect();
    found.sort();
    found
}

/// Say where [`earlier_results`] are, which nothing else here looks for.
fn note_earlier(reviews: &Path, bug: &str) {
    for dir in earlier_results(reviews, bug) {
        eprintln!(
            "note: an earlier result for bug {bug} is in {}, where --fresh moved it. Delete it \
             once there is a complete new one, or move it back.",
            dir.display()
        );
    }
}

/// Whether `run --fresh` may put a new review in place of `dir`, which it
/// found by its name alone: only of what fedora-review or this tool made,
/// if only a part of it, and not from inside it, as `.` and `..` then name
/// something else once it is moved.
fn check_replaceable(dir: &Path) -> Result<(), String> {
    let made = ["review.txt", "review.json", "service-review.toml", "srpm"];
    if !made.iter().any(|name| dir.join(name).exists()) {
        return Err(format!(
            "{} does not look like a review, so --fresh does not replace it; move it away",
            dir.display()
        ));
    }
    let full = std::fs::canonicalize(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    if std::env::current_dir().is_ok_and(|here| here.starts_with(&full)) {
        return Err(format!(
            "{} would be replaced: run this from outside it",
            full.display()
        ));
    }
    Ok(())
}

/// Whether fedora-review stopped before it downloaded the package into the
/// review directory `dir`. It makes the directory first, with mock's logs
/// from starting up, and leaves that when a link on the bug is dead. What
/// cannot be read may hold a package.
fn has_no_srpm(dir: &Path) -> bool {
    let mut files = match std::fs::read_dir(dir.join("srpm")) {
        Ok(files) => files,
        Err(e) => return e.kind() == std::io::ErrorKind::NotFound,
    };
    files.all(|file| file.is_ok_and(|f| !f.file_name().to_string_lossy().ends_with(".src.rpm")))
}

/// Run `review` for `bug` in place of the result in `dir`, under
/// `reviews`, which is moved aside for it: fedora-review refuses to start
/// with it there. It is deleted once there is a new one, and moved back
/// when there is none, or none with a package in it ([`has_no_srpm`]). A
/// review that fails later leaves a part of one, to see why from: then both
/// are kept.
fn review_again(
    dir: &Path,
    bug: &str,
    reviews: &Path,
    review: &mut dyn FnMut() -> Result<(), String>,
) -> Result<(), String> {
    let kept = service::aside(bug, dir, reviews)?;
    let emptied = || {
        let _ = kept.parent().map(std::fs::remove_dir);
    };
    if let Err(e) = std::fs::rename(dir, &kept) {
        emptied();
        return Err(format!("moving {}: {e}", dir.display()));
    }
    eprintln!(
        "Moved {} to {} until the new review is complete.",
        dir.display(),
        kept.display()
    );
    let done = review();
    let mut made = existing_result(reviews, bug);
    if let (Err(_), Ok(Some(new))) = (&done, &made)
        && has_no_srpm(new)
    {
        match std::fs::remove_dir_all(new) {
            Ok(()) => made = Ok(None),
            Err(e) => eprintln!("warning: removing {}: {e}", new.display()),
        }
    }
    match (&done, &made) {
        (Ok(()), Ok(Some(_))) => {
            if let Err(e) = std::fs::remove_dir_all(&kept) {
                eprintln!(
                    "warning: removing the earlier result, now {}: {e}",
                    kept.display()
                );
            }
            emptied();
            Ok(())
        }
        (_, Ok(None)) => {
            let why = done
                .err()
                .unwrap_or_else(|| "fedora-review left no result".into());
            if let Err(e) = std::fs::rename(&kept, dir) {
                return Err(format!(
                    "{why}\nThe earlier result is still in {}: moving it back failed: {e}",
                    kept.display()
                ));
            }
            emptied();
            eprintln!("Moved the earlier result back to {}.", dir.display());
            Err(why)
        }
        _ => {
            if let Ok(Some(new)) = &made {
                eprintln!("What the failed run left is in {}.", new.display());
            }
            eprintln!("The earlier result is kept in {}.", kept.display());
            done.and(made.map(|_| ()))
        }
    }
}

/// What keeps the review from covering the package's current files, when
/// something does. The files on the bug, compared with the build's, tell
/// when they are the same; otherwise the reviewer does, to `confirm`,
/// which Enter answers with no.
fn not_current(
    review: &Review,
    found: Current,
    confirm: &mut dyn FnMut(&str) -> bool,
) -> Option<String> {
    let package = format!("{} {}", review.spec.name, review.spec.version);
    let build = match &review.service_date {
        Some(day) => format!("the review service's build of {package}, reported {day}"),
        None => format!("the local build of {package}"),
    };
    let (question, why) = match found {
        Current::Same => {
            eprintln!("The spec and SRPM on the bug are the same as in {build}.");
            return None;
        }
        Current::Different { what, details } => {
            let colors = color::wanted() && std::io::stderr().is_terminal();
            let shown = colors.then(|| color::colored(&details, "diff")).flatten();
            eprintln!("This is {build}, but {what}:\n{}", shown.unwrap_or(details));
            (
                "Does this review still hold for the package on the bug?",
                what,
            )
        }
        Current::Unknown(why) => {
            eprintln!(
                "note: this is {build}. It could not be compared with the package on the bug: \
                 {why}. A manual comparison is needed."
            );
            (
                "Are the spec and SRPM on the bug still the ones that were built?",
                "the spec and SRPM may have changed since".to_string(),
            )
        }
    };
    (!confirm(question)).then_some(why)
}

/// The issue that keeps a review from being approved until the reviewer
/// has settled that it is current; `since` says what may have happened, or
/// did.
fn stale_issue(review: &Review, since: &str) -> Issue {
    let from = match &review.service_date {
        Some(day) => format!("from the Fedora review service's build reported {day}"),
        None => "from a local build".to_string(),
    };
    Issue {
        name: CURRENT.to_string(),
        text: "The review covers the package's current files".to_string(),
        note: Some(format!("reviewed {from}; {since}")),
    }
}

/// The issue that keeps a review from being approved until the reviewer
/// has inspected the package themselves.
fn unread_issue() -> Issue {
    Issue {
        name: INSPECTED.to_string(),
        text: "The reviewer has inspected the package".to_string(),
        note: Some("the build is not marked as inspected".to_string()),
    }
}

/// What there is to read first in the review directory `dir`, of what is
/// there: the spec, the license scan, the packages' files.
fn to_read(dir: &Path) -> Vec<PathBuf> {
    fedora_review_digest::review::find_spec(dir)
        .into_iter()
        .chain(["licensecheck.txt", "files.dir"].map(|name| dir.join(name)))
        .filter(|path| path.is_file())
        .collect()
}

/// `files` with a copy in color in `dir` in place of each spec that
/// could be colored, under the same name, which a pager shows.
fn with_color(files: &[PathBuf], dir: &Path) -> Vec<PathBuf> {
    let copy = |file: &PathBuf| {
        let name = file.file_name()?;
        file.extension().filter(|e| *e == "spec")?;
        let text = std::fs::read_to_string(file).ok()?;
        let copy = dir.join(name);
        std::fs::write(&copy, color::colored(&text, "spec")?).ok()?;
        Some(copy)
    };
    files
        .iter()
        .map(|file| copy(file).unwrap_or_else(|| file.clone()))
        .collect()
}

/// Show `files` one after the other in `$PAGER`, or `less`, the spec in
/// color where it can be. `wait` lets the reviewer read why it is not
/// before the pager covers that.
fn page(files: &[PathBuf], colors: bool, wait: &mut dyn FnMut()) -> Result<(), String> {
    let pager = std::env::var("PAGER").ok().filter(|p| !p.trim().is_empty());
    let pager = pager.unwrap_or_else(|| "less".to_string());
    let colors = colors && color::is_less(&pager);
    let tmp = tempfile::tempdir().map_err(|e| e.to_string())?;
    let mut shown = files.to_vec();
    if colors && color::installed() {
        shown = with_color(files, tmp.path());
    } else if colors {
        eprint!("{}\nPress Enter to continue: ", color::NOT_INSTALLED);
        let _ = std::io::stderr().flush();
        wait();
    }
    // Through a shell, as `$PAGER` can carry options.
    let mut command = std::process::Command::new("sh");
    command
        .args(["-c", &format!("{pager} \"$@\""), "sh"])
        .args(&shown);
    if shown != files {
        // `-R` has it show the colors. First, as an option with a text
        // of its own, such as the prompt, takes in what comes after it.
        let options = std::env::var("LESS").unwrap_or_default();
        command.env("LESS", format!("-R {options}"));
    }
    let status = command
        .status()
        .map_err(|e| format!("running {pager}: {e}"))?;
    match status.success() {
        true => Ok(()),
        false => Err(format!("{pager} failed ({status})")),
    }
}

/// Whether the reviewer has inspected the package in `dir`: what they
/// said before of this build, or say now to `confirm`, which is kept in
/// the directory. `confirm` takes a question and what Enter answers, and
/// `again` is the command to be asked anew with.
fn mark_inspected(
    dir: &Path,
    review: &mut dyn Marked,
    again: Option<&str>,
    confirm: &mut dyn FnMut(&str, bool) -> bool,
    page: &mut dyn FnMut(&[PathBuf]) -> Result<(), String>,
) -> Result<bool, String> {
    if let Some(day) = review.inspected() {
        eprintln!("Build marked as inspected on {day}: {}", dir.display());
        if let Some(again) = again {
            eprintln!("{}:\n  {again}", review.again());
        }
        return Ok(true);
    }
    eprintln!(
        "Files to inspect, from {} in {}:",
        review.origin(),
        dir.display()
    );
    let files = to_read(dir);
    for path in files.iter().chain([&dir.join(service::SOURCES)]) {
        eprintln!("  {}", path.strip_prefix(dir).unwrap_or(path).display());
    }
    if !files.is_empty()
        && confirm(
            "Show the spec, the license scan and the list of files now?",
            true,
        )
        && let Err(e) = page(&files)
    {
        eprintln!("warning: {e}");
    }
    if !confirm("Mark this build as inspected?", false) {
        eprintln!("Not approved: the build is not marked as inspected. Run this again to mark it.");
        return Ok(false);
    }
    review.mark(chrono::Local::now().format("%Y-%m-%d").to_string(), dir)?;
    Ok(true)
}

/// Why a package none of the generators made is not digested.
fn nothing_to_digest(what: &str) -> String {
    format!(
        "{what} is neither a Python spec nor generated by rust2rpm or cabal-rpm — nothing to \
         digest"
    )
}

/// Refuse to post a review with these `issues` unasked when the package
/// may not be the one on the bug, or nobody has inspected it.
fn unattended(issues: &[Issue]) -> Result<(), String> {
    let open: Vec<&str> = issues
        .iter()
        .filter(|issue| [CURRENT, INSPECTED].contains(&issue.name.as_str()))
        .filter_map(|issue| issue.note.as_deref())
        .collect();
    match open.is_empty() {
        true => Ok(()),
        false => Err(format!(
            "Not posted: with -y, a review is posted only when the build is marked as inspected \
             and the package on the bug is unchanged:\n  {}\nTo post it, \
             run without -y",
            open.join("\n  ")
        )),
    }
}

/// Download `build` in place of the service's build in `dir`, which is
/// deleted once the new one is complete.
fn fetch_over(dir: &Path, bug: u64, build: &service::Build) -> Result<PathBuf, String> {
    // The parent of a directory given as `.` or a bare name is only in its
    // full path.
    let full = std::fs::canonicalize(dir).map_err(|e| format!("finding {}: {e}", dir.display()))?;
    let reviews = full.parent().ok_or("the review is in no directory")?;
    service::fetch(bug, build, reviews, Some(&full))
}

/// The `subcommand` command line for the review in `dir`, given as
/// `input`: by its bug, in the directory it is in. `None` when its name
/// doesn't start with a bug.
fn hint_for(subcommand: &str, input: &str, dir: &Path, opts: &DigestOpts) -> Option<String> {
    let full = std::fs::canonicalize(dir).ok()?;
    let bug = bug_id(input, &full)?;
    let mut opts = opts.clone();
    if !looks_like_bug_id(input) {
        opts.reviews_dir = full.parent()?.to_path_buf();
    }
    Some(command_hint(subcommand, &bug.to_string(), &opts))
}

/// How the build in `dir`, the review service's if `record` names it,
/// compares with the package that `links` on the bug lead to.
fn compare(dir: &Path, record: Option<&Record>, links: Result<Links, String>) -> Checked {
    match links {
        Ok(links) => {
            eprintln!("Comparing the package on the bug with the one that was built…");
            service::check(dir, record, &links)
        }
        Err(why) => Checked {
            current: Current::Unknown(why),
            suggestions: Vec::new(),
        },
    }
}

/// Settle with the reviewer what keeps the `review` in `dir` from being
/// approved, and add an issue to it for what stays open: whether they have
/// inspected it, which `marked` keeps, and whether it is of the package on
/// the bug. `outdated` says why it is known not to be. Otherwise `compare`
/// tells, or that there is no bug to compare with. `again` is the command
/// for a new build.
fn settle_review(
    dir: &Path,
    review: &mut Review,
    marked: &mut dyn Marked,
    again: Option<&str>,
    outdated: Option<&str>,
    compare: &mut dyn FnMut() -> Option<Checked>,
    opts: &DigestOpts,
) -> Result<(), String> {
    let mut confirm =
        |question: &str, default: bool| sandogasa_cli::confirm(question, default).unwrap_or(false);
    // An answer from an earlier run counts under `-y` too, and is said.
    // Not with -y --post, which a build nobody has inspected is refused.
    let inspected = (!opts.yes || marked.inspected().is_some())
        && mark_inspected(dir, marked, again, &mut confirm, &mut |files| {
            let colors = color::wanted() && std::io::stdout().is_terminal();
            page(files, colors, &mut || {
                read_answer();
            })
        })?;
    if !inspected {
        review.issues.insert(0, unread_issue());
    }
    let stale = match outdated {
        Some(why) => Some(why.to_string()),
        // Not worth finding out once it cannot be approved anyway.
        None if !opts.yes && !inspected => Some("the spec and SRPM may have changed since".into()),
        None => compare().and_then(|checked| {
            review.suggestions.extend(checked.suggestions);
            not_current(review, checked.current, &mut |question| {
                !opts.yes && confirm(question, false)
            })
        }),
    };
    if let Some(since) = stale {
        review.issues.insert(0, stale_issue(review, &since));
    }
    if opts.yes && opts.post {
        unattended(&review.issues)?;
    }
    Ok(())
}

/// The review in `dir`, for `digest --fresh`: of the review service's
/// latest build, downloaded again. A local review isn't the service's to
/// replace.
fn fresh_review(input: &str, dir: &Path, opts: &DigestOpts) -> Result<(PathBuf, Review), String> {
    let Some(old) = Record::read(dir)? else {
        let hint = hint_for("run --fresh", input, dir, opts)
            .map(|hint| format!("\nTo run fedora-review again:\n  {hint}"));
        return Err(format!(
            "{} holds a local review, which the Fedora review service's build does not replace{}",
            dir.display(),
            hint.unwrap_or_default()
        ));
    };
    // Its name is only in the full path when it is given as `.`.
    let full = std::fs::canonicalize(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    // A directory can be renamed; the build says which bug it is for.
    let bug = match (old.bug(), bug_id(input, &full)) {
        (Some(built), Some(named)) if built != named => {
            return Err(format!(
                "{} is of bug {built}'s build, not of bug {named}'s, so --fresh does not replace \
                 it",
                dir.display()
            ));
        }
        (built, named) => built
            .or(named)
            .ok_or_else(|| format!("{}: cannot tell which bug it is for", full.display()))?,
    };
    // Known before anything is downloaded.
    interactive(opts, "print its digest")?;
    if opts.yes && opts.post {
        unattended(&[unread_issue()])?;
    }
    eprintln!("Looking up the latest Fedora review service comment on bug {bug}…");
    let unchanged = |why: String| format!("{why}\n{} is left as it was", dir.display());
    let found = service::find(bug).map_err(unchanged)?;
    let failed = "latest Fedora review service build did not succeed";
    let build = found.build.as_ref();
    let build = build.ok_or_else(|| unchanged(failed.into()))?;
    // Worth knowing before all of it is downloaded.
    if service::generator(build).map_err(unchanged)? == Generator::Unknown {
        return Err(unchanged(nothing_to_digest(&build.package)));
    }
    let new = fetch_over(dir, bug, build)?;
    let record = Record::of(build);
    service_review(input, new, record, Some(Ok(found)), opts)
}

/// The review in `dir`, made from the review service's build that
/// `record` names, with an issue for each thing that keeps it from being
/// approved: a newer build, a package that may have changed, or one the
/// reviewer has not inspected. `found` is what the bug's comments tell,
/// when they were read.
fn service_review(
    input: &str,
    dir: PathBuf,
    mut record: Record,
    found: Option<Result<Found, String>>,
    opts: &DigestOpts,
) -> Result<(PathBuf, Review), String> {
    // Known before anything is downloaded.
    let interactive = interactive(opts, "print its digest")?;
    if opts.yes && opts.post && record.inspected.is_none() {
        unattended(&[unread_issue()])?;
    }
    let confirm =
        |question: &str, default: bool| sandogasa_cli::confirm(question, default).unwrap_or(false);
    let mut dir = dir;
    // Why the build is known not to be of the package's current files.
    let mut outdated = None;
    let mut links = Err("the bug's comments were not read".to_string());
    if let (Some(bug), Some(found)) = (bug_id(input, &dir), found) {
        let build = found.map(|found| {
            links = found.links;
            found.build
        });
        match build {
            Ok(Some(build)) if build.url != record.build => {
                eprintln!(
                    "The Fedora review service has built the package again, reported {}; {} \
                     is of the build reported {}.",
                    build.reported,
                    dir.display(),
                    record.reported
                );
                let replace = format!("Download the new build? This deletes {}", dir.display());
                if interactive && confirm(&replace, false) {
                    dir = fetch_over(&dir, bug, &build)?;
                    record = Record::of(&build);
                } else {
                    outdated = Some("the service has built the package again since");
                }
            }
            Ok(Some(_)) => {}
            Ok(None) => {
                eprintln!(
                    "The Fedora review service's latest build of the package failed; {} is of \
                     an earlier one.",
                    dir.display()
                );
                outdated = Some("the service's build of the package since then failed");
            }
            Err(e) => eprintln!("warning: cannot tell whether there is a newer build: {e}"),
        }
    }
    let mut review = service::read(&dir, &record)?;
    if review.spec.generator == Generator::Unknown {
        return Err(nothing_to_digest(&dir.display().to_string()));
    }
    let asked = DigestOpts {
        no_net: false,
        post: false,
        yes: false,
        ..opts.clone()
    };
    let again = hint_for("digest --fresh", input, &dir, &asked);
    let build = record.clone();
    settle_review(
        &dir,
        &mut review,
        &mut record,
        again.as_deref(),
        outdated,
        &mut || Some(compare(&dir, Some(&build), links.clone())),
        opts,
    )?;
    Ok((dir, review))
}

/// Check that what unpacks the sources of a local review, and compares the
/// package on its bug, is there when `opts` have either done.
fn can_unpack(opts: &DigestOpts, has_bug: bool) -> Result<(), String> {
    if opts.yes && (opts.no_net || !has_bug) {
        return Ok(());
    }
    let (name, hint, probe) = sandogasa_archive::TOOL;
    sandogasa_cli::require_tools(&[(name, hint, probe)])
}

/// The review in `dir`, which `fedora-review` made here, with an issue for
/// each thing that keeps it from being approved, like [`service_review`]'s.
fn local_review(input: &str, dir: PathBuf, opts: &DigestOpts) -> Result<(PathBuf, Review), String> {
    interactive(opts, "accept the inferred marks")?;
    let mut local = Local::read(&dir)?;
    if opts.yes && opts.post && local.inspected.is_none() {
        unattended(&[unread_issue()])?;
    }
    let mut review = Review::from_dir(&dir)?;
    if review.spec.generator == Generator::Unknown {
        return Err(nothing_to_digest(&dir.display().to_string()));
    }
    // Its name is only in the full path when it is given as `.`.
    let full = std::fs::canonicalize(&dir).unwrap_or_else(|_| dir.clone());
    let bug = bug_id(input, &full);
    can_unpack(opts, bug.is_some())?;
    if !opts.yes
        && local.inspected.is_none()
        && let Err(e) = service::unpack_sources(&dir)
    {
        eprintln!("warning: the upstream sources were not unpacked: {e}");
    }
    let asked = DigestOpts {
        post: false,
        yes: false,
        ..opts.clone()
    };
    let again = hint_for("run --fresh", input, &dir, &asked);
    settle_review(
        &dir,
        &mut review,
        &mut local,
        again.as_deref(),
        None,
        &mut || {
            let links = match opts.no_net {
                true => Err("the bug's comments were not read".to_string()),
                false => service::links(bug?),
            };
            bug.map(|_| compare(&dir, None, links))
        },
        opts,
    )?;
    Ok((dir, review))
}

fn run(cli: &DigestArgs, allow_service: bool) -> Result<String, String> {
    let input = cli
        .input
        .as_deref()
        .ok_or("provide a fedora-review result directory or a bug id")?;
    // `run`, which gets here with `allow_service` off, has said it.
    if allow_service && looks_like_bug_id(input) {
        note_earlier(&cli.opts.reviews_dir, input);
    }
    let (dir, mut review) = match resolve_input(input, &cli.opts.reviews_dir) {
        Ok(dir) if cli.fresh => fresh_review(input, &dir, &cli.opts)?,
        Ok(dir) => match Record::read(&dir)? {
            None => local_review(input, dir, &cli.opts)?,
            Some(record) => {
                let bug = bug_id(input, &dir).filter(|_| !cli.opts.no_net);
                service_review(input, dir, record, bug.map(service::find), &cli.opts)?
            }
        },
        Err(e)
            if looks_like_bug_id(input)
                && review_dirs(&cli.opts.reviews_dir, input).is_ok_and(|d| d.is_empty()) =>
        {
            let hint = command_hint("run", input, &cli.opts);
            if allow_service && !cli.opts.no_net && cli.opts.yes && cli.opts.post {
                return Err(format!(
                    "{e}\nNot posted: with -y, a review from the Fedora review service is posted \
                     only when the build is marked as inspected. Run without -y, or review \
                     locally:\n  {hint}"
                ));
            }
            if !allow_service || cli.opts.no_net {
                return Err(format!(
                    "{e}\nTo run fedora-review for it first, then digest the result:\n  {hint}"
                ));
            }
            if !cli.opts.yes && !std::io::stdin().is_terminal() {
                return Err(format!(
                    "{e}\nNot a terminal, where the Fedora review service's result would be \
                     confirmed: -y prints its digest, not approved. To review locally:\n  {hint}"
                ));
            }
            let bug = input
                .parse()
                .map_err(|_| format!("invalid bug id: {input}"))?;
            eprintln!("Looking up the latest Fedora review service comment on bug {bug}…");
            let local = |why: String| format!("{e}\n{why}\nTo review locally:\n  {hint}");
            let found = service::find(bug).map_err(local)?;
            let build = found.build.as_ref();
            let failed = "latest Fedora review service build did not succeed";
            let build = build.ok_or_else(|| local(failed.into()))?;
            if service::generator(build).map_err(local)? == Generator::Unknown {
                return Err(nothing_to_digest(&build.package));
            }
            let dir = service::fetch(bug, build, &cli.opts.reviews_dir, None).map_err(local)?;
            let record = Record::of(build);
            // Otherwise the files to inspect are listed next, with it.
            if cli.opts.yes {
                eprintln!("The build is in {}.", dir.display());
            }
            service_review(input, dir, record, Some(Ok(found)), &cli.opts)?
        }
        Err(e) => return Err(e),
    };
    match review.spec.generator {
        Generator::Rust2Rpm | Generator::CabalRpm => {}
        Generator::Pyp2Spec => return run_python(cli, input, &dir, &review),
        Generator::Unknown => return Err(nothing_to_digest(&dir.display().to_string())),
    }

    // Evidence for the "latest version" item: the latest on the
    // registry the generator packages from. A lookup failure is a
    // warning, not fatal — the item just reports "not checked".
    let crate_latest = if cli.opts.no_net {
        None
    } else {
        let looked_up = match review.spec.generator {
            Generator::CabalRpm => {
                hackage::fetch_latest_version(&review.upstream_name).map(|v| v.map(Latest::stable))
            }
            Generator::Rust2Rpm if review.from_service && review.upstream_license.is_none() => {
                cratesio::fetch_service_metadata(&mut review)
            }
            _ => cratesio::fetch_latest(&review.upstream_name),
        };
        match looked_up {
            Ok(v) => v,
            Err(e) => {
                eprintln!("warning: {e}; skipping the latest-version check");
                None
            }
        }
    };

    let mut items = checklist::infer(&review, crate_latest.as_ref());
    let mut issues = checklist::reviewed(&review.issues);

    // Finalize the marks: interactively by default, or accept the
    // inferred ones with --yes.
    let interactive = interactive(&cli.opts, "accept the inferred marks")?;
    if interactive {
        // Show the inferred findings in full first, then confirm each
        // item — reviewing in context beats deciding line-by-line blind.
        eprintln!(
            "── inferred review for {} {} ──\n",
            review.spec.name, review.spec.version
        );
        eprint!(
            "{}",
            checklist::render_review(review.spec.generator, &items, &issues, &review.suggestions)
        );
        show_static_deps(&review);
        eprintln!("\n── confirm each item ──");
        finalize(&mut items)?;
        finalize_issues(&mut issues)?;
    }

    let review_block =
        checklist::render_review(review.spec.generator, &items, &issues, &review.suggestions);
    let post_block = checklist::render_post_import(
        review.spec.generator,
        &review.upstream_name,
        &review.spec.name,
    );
    let verdict = if checklist::approved(&items, &issues) {
        Verdict::Approved
    } else {
        Verdict::NotApproved
    };
    finish(
        cli,
        input,
        &dir,
        interactive,
        &review_block,
        &post_block,
        verdict,
    )
}

/// Whether to ask at the terminal: not under `-y`; without `-y`, a run
/// without a terminal cannot ask, so it fails with the remedy rather
/// than `accept` silently.
fn interactive(opts: &DigestOpts, accept: &str) -> Result<bool, String> {
    if opts.yes {
        return Ok(false);
    }
    if !std::io::stdin().is_terminal() {
        return Err(format!(
            "not a terminal; pass -y to {accept} (and --comment for a note)"
        ));
    }
    Ok(true)
}

/// The finished comment: the reviewer's note on top (`--comment`, else
/// asked for when `interactive`), the review block and the post-import
/// block, posted with `verdict` under `--post`.
fn finish(
    cli: &DigestArgs,
    input: &str,
    dir: &Path,
    interactive: bool,
    review_block: &str,
    post_block: &str,
    verdict: Verdict,
) -> Result<String, String> {
    let prompted = cli.opts.comment.is_none() && interactive;
    let comment = match &cli.opts.comment {
        Some(c) => Some(c.clone()),
        None if prompted => prompt_comment()?,
        None => None,
    };
    let text = checklist::assemble(comment.as_deref(), review_block, post_block);
    if cli.opts.post {
        let confirm = if cli.opts.yes {
            Confirm::Yes
        } else {
            Confirm::Ask { default: true }
        };
        if !post_to_bugzilla(input, dir, &text, verdict, confirm)? {
            return Err("aborted".into());
        }
    } else if interactive && bug_id(input, dir).is_some() {
        // Show the comment, then offer to post it (#162): printed here,
        // so it comes before the question, and not again by the caller.
        use sandogasa_cli::style;
        eprintln!(
            "{}{}\n",
            if prompted { "" } else { "\n" },
            style::paint(
                "── The comment ──",
                &format!("{}{}", style::BOLD, style::GREEN),
                style::stderr_color(),
            )
        );
        print!("{text}");
        std::io::stdout().flush().map_err(|e| e.to_string())?;
        // Asked before anything reads a key or the network, so declining,
        // or being offline, still leaves the comment to paste.
        let offered = sandogasa_cli::confirm("Post it to the bug?", false).unwrap_or(false);
        if !offered
            || !post_to_bugzilla(input, dir, &text, verdict, Confirm::Ask { default: true })?
        {
            eprintln!(
                "{}",
                style::paint(
                    "Not posted: paste it into the bug, or rerun with --post.",
                    &format!("{}{}", style::BOLD, style::GREEN),
                    style::stderr_color(),
                )
            );
        }
        return Ok(String::new());
    } else if interactive {
        // The comment goes to stdout next; set it apart from the prompts,
        // and say it was not posted.
        // Something for the user to do: bold green, as --explain shows a
        // command to run (DEVELOPMENT.md, "Colors").
        use sandogasa_cli::style;
        // The comment prompt ends with an empty line already.
        eprintln!(
            "{}{}\n",
            if prompted { "" } else { "\n" },
            style::paint(
                "── Post this comment on the bug (or rerun with --post) ──",
                &format!("{}{}", style::BOLD, style::GREEN),
                style::stderr_color(),
            )
        );
    }
    Ok(text)
}

/// The digest of a Python spec: how it differs from what pyp2spec
/// generates for the same release (#160), then fedora-review's issues
/// and the Python checklist with its verdict (#161).
fn run_python(
    cli: &DigestArgs,
    input: &str,
    dir: &Path,
    review: &Review,
) -> Result<String, String> {
    let interactive = interactive(&cli.opts, "accept the findings")?;
    let comparison = if cli.opts.no_net {
        Err("--no-net was given".to_string())
    } else {
        eprintln!("Generating the spec with pyp2spec, from PyPI...");
        pyp2spec::compare(
            &review.spec_text,
            &review.spec.name,
            &review.spec.version,
            &pyp2spec::run_pyp2spec,
        )
    };
    if let (Err(e), false) = (&comparison, cli.opts.no_net) {
        eprintln!("warning: {e}");
    }
    let compared = |reader| match &comparison {
        Ok(c) => pyp2spec::render(c, reader),
        Err(e) => format!("The spec was not compared with pyp2spec's output: {e}.\n"),
    };

    // The checklist's evidence from PyPI: the release's name and version
    // in PyPI's form, its latest version, and the license its metadata
    // gives (pyp2spec's License:).
    let (pypi_name, version) = match &comparison {
        Ok(c) => (c.name.clone(), c.version.clone()),
        Err(_) => pyp2spec::release(&review.spec_text, &review.spec.name, &review.spec.version),
    };
    let latest = if cli.opts.no_net {
        None
    } else {
        match pypi::fetch_latest_version(&pypi_name) {
            Ok(v) => v,
            Err(e) => {
                eprintln!("warning: {e}; skipping the latest-version check");
                None
            }
        }
    };
    let upstream_license = comparison
        .as_ref()
        .ok()
        .and_then(|c| c.upstream_license.as_deref());
    let mut items = checklist::python_checklist(
        review,
        &checklist::PythonEvidence {
            version: &version,
            latest: latest.as_deref(),
            upstream_license,
            not_compared: comparison.as_ref().err().map(String::as_str),
        },
    );
    let mut issues = checklist::reviewed(&review.issues);
    if interactive {
        eprintln!(
            "── review of {} {} ──\n",
            review.spec.name, review.spec.version
        );
        let tool = cli.opts.diff_tool.clone().or_else(config::diff_tool);
        match (&comparison, tool) {
            (Ok(c), Some(tool)) if !c.diff.is_empty() => match pyp2spec::show_with(&tool, c) {
                Ok(()) => eprint!("\n{}", pyp2spec::sources(c, pyp2spec::Reader::Reviewer)),
                Err(e) => {
                    eprintln!("warning: {e}; the unified diff follows");
                    eprint!("{}", compared(pyp2spec::Reader::Reviewer));
                }
            },
            _ => eprint!("{}", compared(pyp2spec::Reader::Reviewer)),
        }
        eprintln!("\n── inferred checklist ──\n");
        eprint!(
            "{}",
            checklist::render_python_review("", &items, &issues, &review.suggestions).trim_start()
        );
        eprintln!("\n── confirm each item ──");
        finalize(&mut items)?;
        finalize_issues(&mut issues)?;
    }
    let review_block = checklist::render_python_review(
        &compared(pyp2spec::Reader::Comment),
        &items,
        &issues,
        &review.suggestions,
    );
    let post_block =
        checklist::render_post_import(review.spec.generator, &pypi_name, &review.spec.name);
    let verdict = if checklist::approved(&items, &issues) {
        Verdict::Approved
    } else {
        Verdict::NotApproved
    };
    finish(
        cli,
        input,
        dir,
        interactive,
        &review_block,
        &post_block,
        verdict,
    )
}

/// Whether [`post_to_bugzilla`] asks before it writes.
#[derive(Debug, Clone, Copy)]
enum Confirm {
    /// `-y`: post without asking.
    Yes,
    /// Ask at the terminal, with this answer on Enter: yes under
    /// `--post`, no when the post is only offered.
    Ask { default: bool },
}

/// Post the assembled review to its Bugzilla review bug: a comment, the
/// `fedora-review` flag (and, on approval, status POST), and claiming the
/// bug for the reviewer. Fetches the bug first (to validate it, read the
/// current flag, and see who it's assigned to), shows what will change,
/// and confirms before the write (`confirm`). Whether it posted: false
/// when the reviewer declined.
fn post_to_bugzilla(
    input: &str,
    dir: &Path,
    digest: &str,
    verdict: Verdict,
    confirm: Confirm,
) -> Result<bool, String> {
    let bug_id = bug_id(input, dir)
        .ok_or("couldn't determine the bug id from the input or dir name; pass the bug id")?;
    let rt = tokio::runtime::Runtime::new().map_err(|e| e.to_string())?;
    let creds = config::credentials(keyring(), &|key, email| key_verdict(&rt, key, email))
        .map_err(|e| e.to_string())?;
    let client = BzClient::new(BUGZILLA_URL)
        .with_api_key(creds.api_key.clone())
        .map_err(|e| e.to_string())?;
    // Bugzilla's refusal of the key, asked only once a request failed.
    let why = |what: String| match key_refusal(&rt, &creds.api_key, &creds.email) {
        Some(refusal) => format!("{what}\n{refusal}"),
        None => what,
    };

    let bug = match rt.block_on(client.bug(bug_id)) {
        Ok(bug) => bug,
        Err(e) if e.status().is_some_and(|s| s.is_client_error()) => {
            return Err(why(format!("fetching bug {bug_id}: {e}")));
        }
        Err(e) => return Err(format!("fetching bug {bug_id}: {e}")),
    };
    let current_flag = bugzilla::current_review_flag(&bug);
    // Claim the bug by assigning it to the reviewer — unless it's already
    // theirs, in which case there's nothing to change.
    let claim =
        (!bug.assigned_to.eq_ignore_ascii_case(&creds.email)).then_some(creds.email.as_str());

    eprintln!("\nBug {bug_id}: {}", bug.summary);
    eprintln!(
        "Will {}.",
        bugzilla::action_summary(verdict, current_flag, claim.is_some())
    );
    if let Confirm::Ask { default } = confirm {
        if !std::io::stdin().is_terminal() {
            return Err("not a terminal; pass -y to post to Bugzilla".into());
        }
        if !sandogasa_cli::confirm("Post to Bugzilla?", default).map_err(|e| e.to_string())? {
            return Ok(false);
        }
    }

    let body = bugzilla::update_body(digest, verdict, current_flag, claim);
    let out = rt.block_on(client.update_verified(bug_id, &body, 3));
    if let Some(note) = out.note() {
        eprintln!("note: bug {bug_id}: {note}");
    }
    if !out.complete() {
        return Err(why(format!(
            "posting to bug {bug_id}: {}",
            out.last_error.unwrap_or_default()
        )));
    }
    eprintln!("Posted to bug {bug_id}.");
    Ok(true)
}

/// The review-request bug id: a numeric input, else the leading digits
/// of the directory name (`2489102-rust-foo` → 2489102).
fn bug_id(input: &str, dir: &Path) -> Option<u64> {
    if let Ok(n) = input.parse::<u64>() {
        return Some(n);
    }
    bug_id_from_dirname(dir.file_name()?.to_str()?)
}

fn bug_id_from_dirname(name: &str) -> Option<u64> {
    name.chars()
        .take_while(|c| c.is_ascii_digit())
        .collect::<String>()
        .parse()
        .ok()
}

/// The fedora-review result directories for `bug_id` under `base`
/// (`<bug_id>-*`), sorted. A `base` that does not exist is an error
/// rather than "no result", so a mistyped `--reviews-dir` is caught.
fn review_dirs(base: &Path, bug_id: &str) -> Result<Vec<PathBuf>, String> {
    let prefix = format!("{bug_id}-");
    let entries = std::fs::read_dir(base).map_err(|e| {
        if e.kind() == std::io::ErrorKind::NotFound {
            format!("--reviews-dir {} does not exist", base.display())
        } else {
            format!("reading {}: {e}", base.display())
        }
    })?;
    let mut dirs: Vec<PathBuf> = entries
        .flatten()
        .map(|e| e.path())
        .filter(|p| {
            p.is_dir()
                && p.file_name()
                    .and_then(|n| n.to_str())
                    .is_some_and(|n| n.starts_with(&prefix))
        })
        .collect();
    dirs.sort();
    Ok(dirs)
}

/// The one result directory for `bug_id` under `base`, if there is one;
/// several are an error, as nothing says which to use.
fn existing_result(base: &Path, bug_id: &str) -> Result<Option<PathBuf>, String> {
    let mut dirs = review_dirs(base, bug_id)?;
    match dirs.len() {
        0 => Ok(None),
        1 => Ok(dirs.pop()),
        _ => Err(format!(
            "multiple {bug_id}-* dirs under {}; pass the path directly, or \
             remove all but one",
            base.display()
        )),
    }
}

/// Find the review directory for a bug id under `base` (`<id>-*`).
fn find_review_dir(base: &Path, bug_id: &str) -> Result<PathBuf, String> {
    existing_result(base, bug_id)?.ok_or_else(|| {
        format!(
            "no review dir for bug {bug_id} under {} (looked for {bug_id}-*)",
            base.display()
        )
    })
}

/// Resolve the positional input to a review directory: an existing
/// directory is used as-is; an all-digits argument is treated as a bug
/// id and matched against `<id>-*` under `reviews_dir`.
fn resolve_input(input: &str, reviews_dir: &Path) -> Result<PathBuf, String> {
    let p = Path::new(input);
    if p.is_dir() {
        return Ok(p.to_path_buf());
    }
    if looks_like_bug_id(input) {
        return find_review_dir(reviews_dir, input);
    }
    Err(format!(
        "{input:?} is neither an existing directory nor a bug id"
    ))
}

/// Whether a string is a bare Bugzilla bug id (all digits).
fn looks_like_bug_id(s: &str) -> bool {
    !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit())
}

/// `arg` as one word for a POSIX or fish shell: bare when it is plain,
/// else single-quoted.
fn shell_word(arg: &str) -> String {
    let plain = !arg.is_empty()
        && arg
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || "-_./=:@+,".contains(c));
    if plain {
        arg.to_string()
    } else {
        format!("'{}'", arg.replace('\'', "'\\''"))
    }
}

/// The `subcommand` command line for `bug` with the digest options
/// given, to suggest: `run` when there is no result yet, `digest` when
/// `run` will not run over one.
fn command_hint(subcommand: &str, bug: &str, opts: &DigestOpts) -> String {
    let mut argv = vec!["fedora-review-digest".to_string()];
    argv.extend(subcommand.split(' ').map(str::to_string));
    if opts.reviews_dir != Path::new(".") {
        argv.push("--reviews-dir".into());
        argv.push(opts.reviews_dir.display().to_string());
    }
    if let Some(c) = &opts.comment {
        argv.push("--comment".into());
        argv.push(c.clone());
    }
    if let Some(t) = &opts.diff_tool {
        argv.push("--diff-tool".into());
        argv.push(t.clone());
    }
    for (on, flag) in [
        (opts.no_net, "--no-net"),
        (opts.post, "--post"),
        (opts.yes, "-y"),
    ] {
        if on {
            argv.push(flag.into());
        }
    }
    argv.push(bug.to_string());
    argv.iter()
        .map(|a| shell_word(a))
        .collect::<Vec<_>>()
        .join(" ")
}

/// What to do with a result directory `run` finds already there.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Existing {
    Reuse,
    Delete,
    Abort,
}

/// An answer to [`settle_existing`]'s question: Enter reuses.
fn parse_existing(answer: &str) -> Option<Existing> {
    match answer.trim().to_ascii_lowercase().as_str() {
        "" | "r" | "reuse" => Some(Existing::Reuse),
        "d" | "delete" => Some(Existing::Delete),
        "a" | "abort" => Some(Existing::Abort),
        _ => None,
    }
}

/// Settle a result directory `dir` that `run` found for `bug`: reuse it
/// (true: digest it without running fedora-review), or delete it after
/// `confirm` (false: run fedora-review again). `read` gives each answer,
/// `None` at the end of input, which aborts. Without `interactive`,
/// stops with the `digest` command to use instead. `built_differently`
/// says the run was given build options, which a reused result was not
/// built with.
fn settle_existing(
    dir: &Path,
    bug: &str,
    opts: &DigestOpts,
    interactive: bool,
    built_differently: bool,
    read: &mut dyn FnMut() -> Option<String>,
    confirm: &mut dyn FnMut(&str) -> bool,
) -> Result<bool, String> {
    let from_service = Record::read(dir)?.is_some();
    if !interactive && from_service {
        return Err(format!(
            "{} is already there, made from the Fedora review service's build, not by a local \
             review, and fedora-review will not run over it; add --fresh to run it in its place",
            dir.display()
        ));
    }
    if !interactive {
        return Err(format!(
            "{} is already there, and fedora-review will not run over it; \
             digest it with `{}`, or add --fresh to run it again",
            dir.display(),
            command_hint("digest", bug, opts)
        ));
    }
    eprintln!(
        "{} is already there{} (fedora-review will not run over it).\n  \
         r) reuse it: digest the existing result{}{}\n  \
         d) delete it and run fedora-review{}\n  \
         a) abort",
        dir.display(),
        if from_service {
            ", made from the Fedora review service's build, not by a local review"
        } else {
            ""
        },
        if from_service { "" } else { " (default)" },
        if built_differently {
            ", built without the build options given now"
        } else {
            ""
        },
        if from_service { "" } else { " again" },
    );
    loop {
        // Whoever ran `run` wants a local review, which the service's
        // build is not: that takes an answer.
        eprint!(
            "Reuse, delete or abort? [{}/d/a]: ",
            if from_service { "r" } else { "R" }
        );
        let _ = std::io::stderr().flush();
        let Some(answer) = read() else {
            return Err("aborted".into());
        };
        if from_service && answer.trim().is_empty() {
            eprintln!("Answer r, d or a.");
            continue;
        }
        match parse_existing(&answer) {
            Some(Existing::Reuse) => return Ok(true),
            Some(Existing::Abort) => return Err("aborted".into()),
            Some(Existing::Delete) => {
                if !confirm(&format!("Delete {}?", dir.display())) {
                    return Err("aborted".into());
                }
                std::fs::remove_dir_all(dir)
                    .map_err(|e| format!("removing {}: {e}", dir.display()))?;
                eprintln!("Removed {}.", dir.display());
                return Ok(false);
            }
            None => eprintln!("Answer r, d or a."),
        }
    }
}

/// For a binary crate, print the statically-linked dependency license
/// breakdown — the build log's LICENSE SUMMARY reconciled against the
/// spec's folded `License:` — for the reviewer to inspect. Goes to
/// stderr (it's evidence, not part of the pasted comment).
fn show_static_deps(review: &Review) {
    let Some(sd) = &review.static_deps else {
        return;
    };
    eprintln!("\n── statically linked dependency licenses ──");
    eprintln!("the spec's folded License: section (verify every dep license is folded in):\n");
    eprintln!("{}", sd.spec_section);
    let missing = sd.missing();
    if sd.summary.is_empty() {
        eprintln!("\n(no LICENSE SUMMARY in the build log to cross-check against)");
    } else if missing.is_empty() {
        eprintln!(
            "\nall {} licenses from the build-log LICENSE SUMMARY are present above.",
            sd.summary.len()
        );
    } else {
        eprintln!(
            "\n⚠ in the build-log summary but NOT the spec License:: {}",
            missing.join(", ")
        );
    }
}

/// Walk the checklist, prompting +1 / 0 / -1 per item (Enter accepts the
/// inferred default); for a caveat/fail, also prompt for the note.
fn finalize(items: &mut [Item]) -> Result<(), String> {
    eprintln!("+1 pass / 0 caveat / -1 fail — Enter accepts the inferred mark\n");
    let n = items.len();
    for (i, it) in items.iter_mut().enumerate() {
        let inferred = it.mark;
        let vote = prompt_vote(i + 1, n, it)?;
        it.mark = Mark::from_vote(vote).expect("vote validated");
        match it.mark {
            // Keep an evidence note on an unchanged pass; drop a
            // now-stale caveat/fail note if the reviewer upgraded to pass.
            Mark::Pass => {
                if inferred != Mark::Pass {
                    it.note = None;
                }
            }
            // A caveat/fail needs a justification — prompt for it (Enter
            // keeps the inferred placeholder).
            Mark::Caveat | Mark::Fail => it.note = prompt_note(it)?,
        }
    }
    eprintln!();
    Ok(())
}

/// `issues` in two: those about the package, and before them those that only
/// a later run settles, which the reviewer cannot wave through.
fn for_later(issues: Vec<ReviewedIssue>) -> (Vec<ReviewedIssue>, Vec<ReviewedIssue>) {
    issues
        .into_iter()
        .partition(|ri| [CURRENT, INSPECTED].contains(&ri.issue.name.as_str()))
}

/// Walk the fedora-review issues, letting the reviewer keep each one
/// (still blocks approval), explain it away (kept on record but
/// non-blocking), or remove it (a false positive — dropped). With all
/// issues addressed and no failing checklist item, the verdict flips to
/// APPROVED.
fn finalize_issues(issues: &mut Vec<ReviewedIssue>) -> Result<(), String> {
    let (later, own) = for_later(std::mem::take(issues));
    *issues = later;
    if own.is_empty() {
        return Ok(());
    }
    eprintln!("── address issues ──");
    eprintln!("(k)eep blocks approval / (e)xplain accepts it / (r)emove drops it\n");
    let decisions = resolve_interactive(own, |ri| ri.finding().to_string())?;
    // Removed issues are dropped; keep/explain carry the new resolution.
    issues.extend(
        decisions
            .into_iter()
            .filter_map(|(ri, resolution)| match resolution {
                Resolution::Removed => None,
                res => Some(ReviewedIssue {
                    resolution: res,
                    ..ri
                }),
            }),
    );
    eprintln!();
    Ok(())
}

/// Prompt for one item's vote, defaulting to its inferred mark.
fn prompt_vote(idx: usize, total: usize, it: &Item) -> Result<i32, String> {
    let default = it.mark.vote();
    // Show the evidence/justification inline so the call is made *with*
    // the finding in view, not after committing to a vote.
    let note = it
        .note
        .as_deref()
        .map(|n| format!(" ({n})"))
        .unwrap_or_default();
    loop {
        eprint!(
            "[{idx}/{total}] {} {}{note} [{:+}]: ",
            it.mark.emoji(),
            it.label,
            default
        );
        let _ = std::io::stderr().flush();
        let line = read_line()?;
        let s = line.trim();
        if s.is_empty() {
            return Ok(default);
        }
        match s {
            "+1" | "1" => return Ok(1),
            "0" => return Ok(0),
            "-1" => return Ok(-1),
            _ => eprintln!("  enter +1, 0, or -1"),
        }
    }
}

/// Prompt for a caveat/fail justification, defaulting to the inferred
/// note (Enter keeps it).
fn prompt_note(it: &Item) -> Result<Option<String>, String> {
    let default = it.note.clone().unwrap_or_default();
    eprint!("    note [{default}]: ");
    let _ = std::io::stderr().flush();
    let line = read_line()?;
    let s = line.trim();
    Ok(if s.is_empty() {
        it.note.clone()
    } else {
        Some(s.to_string())
    })
}

/// Prompt for the free-form top comment: read lines until a blank line
/// or EOF. `None` if nothing was entered.
fn prompt_comment() -> Result<Option<String>, String> {
    eprintln!("Top comment (optional) — end with an empty line:");
    let mut lines: Vec<String> = Vec::new();
    loop {
        let line = read_line()?;
        if line.is_empty() {
            break; // EOF
        }
        let trimmed = line.trim_end_matches('\n');
        if trimmed.is_empty() {
            break; // blank line ends input
        }
        lines.push(trimmed.to_string());
    }
    Ok(if lines.is_empty() {
        None
    } else {
        Some(lines.join("\n"))
    })
}

/// A line from stdin, `None` at the end of input (or on a read error),
/// told apart from an empty answer, which is a newline.
fn read_answer() -> Option<String> {
    let mut line = String::new();
    match std::io::stdin().read_line(&mut line) {
        Ok(0) | Err(_) => None,
        Ok(_) => Some(line),
    }
}

/// Read a line from stdin; empty string signals EOF.
fn read_line() -> Result<String, String> {
    let mut line = String::new();
    std::io::stdin()
        .read_line(&mut line)
        .map_err(|e| format!("reading input: {e}"))?;
    Ok(line)
}

#[cfg(test)]
mod tests {
    /// `--token` names bugzilla.redhat.com, where the key is kept;
    /// another host is refused before anything is asked.
    /// A review directory of the service's build, and its record.
    fn service_dir() -> (tempfile::TempDir, Record) {
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir(dir.path().join("srpm")).unwrap();
        std::fs::write(dir.path().join("srpm/demo.spec"), "Name: demo\n").unwrap();
        std::fs::write(dir.path().join("files.dir"), "demo\n").unwrap();
        let record = Record::of(&service::Build {
            url: "https://example.org/12-demo".into(),
            package: "demo".into(),
            reported: "2026-12-26 01:00 UTC".into(),
        });
        record.write(dir.path()).unwrap();
        (dir, record)
    }

    /// Only a directory known to hold no package is taken for a run that
    /// never got one.
    #[test]
    fn a_package_that_may_be_there_counts_as_there() {
        let dir = tempfile::tempdir().unwrap();
        let srpm = dir.path().join("srpm");
        assert!(has_no_srpm(dir.path()));
        std::fs::write(&srpm, "").unwrap();
        assert!(!has_no_srpm(dir.path()), "it cannot be listed");
        std::fs::remove_file(&srpm).unwrap();
        std::fs::create_dir(&srpm).unwrap();
        std::fs::write(srpm.join("demo.spec"), "").unwrap();
        assert!(has_no_srpm(dir.path()));
        std::fs::write(srpm.join("demo-1-1.src.rpm"), "").unwrap();
        assert!(!has_no_srpm(dir.path()));
    }

    #[test]
    fn a_service_review_is_posted_unasked_only_when_read_and_current() {
        let (dir, record) = service_dir();
        std::fs::write(dir.path().join("review.json"), r#"{"issues":[]}"#).unwrap();
        let mut review = service::read(dir.path(), &record).unwrap();
        // Another issue is in the review that is posted.
        let mut other = unread_issue();
        other.name = "Other".into();
        review.issues = vec![other];
        assert_eq!(unattended(&review.issues), Ok(()));
        review.issues.push(unread_issue());
        review.issues.push(stale_issue(&review, "it changed"));
        let why = unattended(&review.issues).unwrap_err();
        assert!(why.contains("is not marked as inspected"), "{why}");
        assert!(why.contains("it changed"), "{why}");
    }

    #[test]
    fn the_reviewer_is_asked_unless_the_package_is_the_same() {
        let (dir, record) = service_dir();
        let review = service::read(dir.path(), &record).unwrap();
        let mut never = |question: &str| panic!("asked {question}");
        assert_eq!(not_current(&review, Current::Same, &mut never), None);
        let changed = || Current::Different {
            what: "it has other files".into(),
            details: String::new(),
        };
        let unknown = || Current::Unknown("the link is dead".into());
        for (found, question, why) in [
            (
                changed as fn() -> Current,
                "still hold",
                "it has other files",
            ),
            (
                unknown,
                "still the ones that were built",
                "may have changed",
            ),
        ] {
            let mut asked = String::new();
            let mut no = |question: &str| {
                asked = question.to_string();
                false
            };
            let open = not_current(&review, found(), &mut no).unwrap();
            assert!(open.contains(why), "{open}");
            assert!(asked.contains(question), "{asked}");
            assert_eq!(not_current(&review, found(), &mut |_| true), None);
        }
    }

    /// Whoever says no to inspecting the package is not then offered to
    /// drop that and approve it.
    #[test]
    fn what_a_later_run_settles_cannot_be_waved_through() {
        let of_the_package = Issue {
            name: "CheckOwnDirs".into(),
            ..unread_issue()
        };
        let all = checklist::reviewed(&[unread_issue(), of_the_package]);
        let (mut later, own) = for_later(all);
        assert_eq!(later[0].issue.name, INSPECTED);
        assert_eq!(own[0].issue.name, "CheckOwnDirs");
        assert_eq!((later.len(), own.len()), (1, 1));
        // Asked nothing, and still not approved.
        finalize_issues(&mut later).unwrap();
        assert!(!checklist::approved(&[], &later));
    }

    #[test]
    fn a_build_is_marked_as_inspected_once() {
        let (dir, mut record) = service_dir();
        let mut shown = Vec::new();
        let mut asked = Vec::new();
        // Shown what there is, and not marked yet: asked again later.
        let inspected = mark_inspected(
            dir.path(),
            &mut record,
            None,
            &mut |question, default| {
                asked.push((question.to_string(), default));
                asked.len() == 1
            },
            &mut |files| {
                shown.extend(files.to_vec());
                Err("no pager".into())
            },
        );
        assert_eq!(inspected, Ok(false));
        assert_eq!(
            shown,
            [
                dir.path().join("srpm/demo.spec"),
                dir.path().join("files.dir")
            ]
        );
        let defaults: Vec<bool> = asked.iter().map(|(_, default)| *default).collect();
        assert_eq!(defaults, [true, false], "Enter does not mark it");
        assert_eq!(Record::read(dir.path()).unwrap().unwrap().inspected, None);
        // Said once, it is kept with the build.
        let mut yes = |_: &str, _: bool| true;
        assert_eq!(
            mark_inspected(dir.path(), &mut record, None, &mut yes, &mut |_| Ok(())),
            Ok(true)
        );
        let mut kept = Record::read(dir.path()).unwrap().unwrap();
        assert!(kept.inspected.is_some());
        let mut never = |question: &str, _: bool| panic!("asked {question}");
        assert_eq!(
            mark_inspected(dir.path(), &mut kept, None, &mut never, &mut |_| Ok(())),
            Ok(true)
        );
    }

    #[test]
    #[serial_test::serial]
    fn files_are_shown_in_the_pager_with_its_options() {
        let dir = tempfile::tempdir().unwrap();
        let (file, out) = (dir.path().join("a b"), dir.path().join("out"));
        std::fs::write(&file, "text").unwrap();
        let tee = format!("cat -- >'{}'", out.display());
        let _env = sandogasa_config::test_support::EnvGuard::new(&[("PAGER", &tee)]);
        let mut never = || panic!("waited");
        // Colors are for `less`, so another pager changes nothing.
        page(&[file], true, &mut never).unwrap();
        assert_eq!(std::fs::read_to_string(out).unwrap(), "text");
        let _env = sandogasa_config::test_support::EnvGuard::new(&[("PAGER", "false")]);
        let err = page(&[], false, &mut never).unwrap_err();
        assert!(err.starts_with("false failed"), "{err}");
    }

    #[test]
    #[serial_test::serial]
    fn a_spec_is_shown_in_color_or_the_reviewer_told_why_not() {
        use sandogasa_config::test_support::{EnvGuard, install_stand_in};
        let dir = tempfile::tempdir().unwrap();
        let bin = dir.path().join("bin");
        std::fs::create_dir(&bin).unwrap();
        for tool in ["sh", "cat"] {
            std::os::unix::fs::symlink(format!("/bin/{tool}"), bin.join(tool)).unwrap();
        }
        let out = dir.path().join("out");
        let less = format!(
            "#!/bin/sh\n{{ echo \"$LESS\"; cat \"$@\"; }} > '{}'",
            out.display()
        );
        install_stand_in(&bin.join("less"), &less);
        let files = [dir.path().join("a.spec"), dir.path().join("files.dir")];
        std::fs::write(&files[0], "%build\n").unwrap();
        std::fs::write(&files[1], "/usr/bin/a\n").unwrap();
        let path = bin.display().to_string();
        let _env = EnvGuard::new(&[("PATH", &path), ("PAGER", ""), ("LESS", "-F")]);
        let shown = |colors: bool| {
            let mut waited = 0;
            page(&files, colors, &mut || waited += 1).unwrap();
            (std::fs::read_to_string(&out).unwrap(), waited)
        };
        let plain = "-F\n%build\n/usr/bin/a\n".to_string();
        assert_eq!(shown(false), (plain.clone(), 0));
        // Not installed: said, and waited for, before the pager covers it.
        assert_eq!(shown(true), (plain, 1));
        let color = "#!/bin/sh\nfor file; do :; done; printf '\\033[34m'; cat \"$file\"; printf '\\033[39m'";
        install_stand_in(&bin.join("pygmentize"), color);
        let colored = "-R -F\n\u{1b}[34m%build\n\u{1b}[39m/usr/bin/a\n".to_string();
        assert_eq!(shown(true), (colored, 0));
    }

    #[test]
    fn config_token_names_bugzilla() {
        #[derive(clap::Parser)]
        struct Cli {
            #[command(flatten)]
            config: sandogasa_cli::ConfigArgs,
        }
        let args =
            <Cli as clap::Parser>::parse_from(["fedora-review-digest", "--token", "gitlab.com"]);
        assert_eq!(
            super::cmd_config(&args.config).unwrap_err(),
            "--token: no secret is kept for gitlab.com; this configuration has: \
             bugzilla.redhat.com"
        );
    }

    /// The committed man page is generated from this CLI; see
    /// `sandogasa_cli::man` and `scripts/gen-man.sh`.
    #[test]
    fn man_page_matches_cli() {
        sandogasa_cli::man::check::<super::Cli>(
            concat!(env!("CARGO_MANIFEST_DIR"), "/man/fedora-review-digest.1"),
            env!("CARGO_PKG_VERSION"),
        );
    }

    use super::*;

    #[test]
    fn bug_id_detection() {
        assert!(looks_like_bug_id("2489102"));
        assert!(!looks_like_bug_id("2489102-rust-foo"));
        assert!(!looks_like_bug_id("rust-foo"));
        assert!(!looks_like_bug_id(""));
    }

    #[test]
    fn bug_id_from_dirname_takes_leading_digits() {
        assert_eq!(
            bug_id_from_dirname("2489102-rust-trustfall_core"),
            Some(2489102)
        );
        assert_eq!(bug_id_from_dirname("rust-foo"), None);
        assert_eq!(bug_id_from_dirname(""), None);
    }

    fn opts(reviews_dir: &str) -> DigestOpts {
        DigestOpts {
            comment: None,
            diff_tool: None,
            no_net: false,
            post: false,
            reviews_dir: PathBuf::from(reviews_dir),
            yes: false,
        }
    }

    #[test]
    fn the_run_hint_carries_the_options_given() {
        assert_eq!(
            command_hint("run", "2575659", &opts(".")),
            "fedora-review-digest run 2575659"
        );
        let mut o = opts("/home/me/reviews");
        o.comment = Some("LGTM, it's fine".into());
        o.diff_tool = Some("difft".into());
        o.post = true;
        o.yes = true;
        assert_eq!(
            command_hint("run", "2575659", &o),
            "fedora-review-digest run --reviews-dir /home/me/reviews \
             --comment 'LGTM, it'\\''s fine' --diff-tool difft --post -y 2575659"
        );
    }

    #[test]
    fn an_existing_result_is_reused_on_enter() {
        assert_eq!(parse_existing(""), Some(Existing::Reuse));
        assert_eq!(parse_existing(" R\n"), Some(Existing::Reuse));
        assert_eq!(parse_existing("delete"), Some(Existing::Delete));
        assert_eq!(parse_existing("a"), Some(Existing::Abort));
        assert_eq!(parse_existing("x"), None);
    }

    #[test]
    fn result_dirs_are_found_by_bug_id() {
        let base = tempfile::tempdir().unwrap();
        // A --reviews-dir that does not exist is an error, not "no result".
        assert_eq!(
            review_dirs(&base.path().join("missing"), "1"),
            Err(format!(
                "--reviews-dir {} does not exist",
                base.path().join("missing").display()
            ))
        );
        std::fs::create_dir(base.path().join("2575659-python-cstq")).unwrap();
        std::fs::create_dir(base.path().join("25756590-other")).unwrap();
        std::fs::write(base.path().join("2575659-file"), "").unwrap();
        assert_eq!(
            existing_result(base.path(), "2575659"),
            Ok(Some(base.path().join("2575659-python-cstq")))
        );
        assert_eq!(existing_result(base.path(), "1"), Ok(None));
        assert!(
            find_review_dir(base.path(), "1")
                .unwrap_err()
                .starts_with("no review dir")
        );
        std::fs::create_dir(base.path().join("2575659-again")).unwrap();
        assert!(
            existing_result(base.path(), "2575659")
                .unwrap_err()
                .starts_with("multiple")
        );
    }

    /// [`settle_existing`] at a terminal, answering `answers` in turn
    /// (the end of input after them) and `delete` to the deletion.
    fn settle(dir: &Path, answers: &[&str], delete: bool) -> Result<bool, String> {
        let mut answers = answers.iter().map(|a| a.to_string());
        settle_existing(
            dir,
            "1",
            &opts("."),
            true,
            false,
            &mut || answers.next(),
            &mut |_| delete,
        )
    }

    #[test]
    fn an_existing_result_is_reused_deleted_or_left() {
        let base = tempfile::tempdir().unwrap();
        let dir = base.path().join("1-x");
        std::fs::create_dir(&dir).unwrap();
        // Enter reuses; an answer it cannot read is asked again.
        assert_eq!(settle(&dir, &["\n"], false), Ok(true));
        assert_eq!(settle(&dir, &["maybe\n", "r\n"], false), Ok(true));
        // The end of input, or a, stops.
        assert_eq!(settle(&dir, &[], false), Err("aborted".into()));
        assert_eq!(settle(&dir, &["a\n"], false), Err("aborted".into()));
        // Delete, declined at the second question: stops, nothing removed.
        assert_eq!(settle(&dir, &["d\n"], false), Err("aborted".into()));
        assert!(dir.is_dir());
        // Delete, confirmed: removed, and fedora-review runs again.
        assert_eq!(settle(&dir, &["d\n"], true), Ok(false));
        assert!(!dir.exists());
    }

    #[test]
    fn a_service_build_is_not_reused_on_enter_when_a_local_run_was_asked_for() {
        let (dir, _) = service_dir();
        assert_eq!(settle(dir.path(), &["\n"], false), Err("aborted".into()));
        assert_eq!(settle(dir.path(), &["\n", "r\n"], false), Ok(true));
        let err = settle_existing(
            dir.path(),
            "1",
            &opts("."),
            false,
            false,
            &mut || panic!("asked"),
            &mut |_| panic!("asked"),
        )
        .unwrap_err();
        // Digesting it is no substitute, and refused with --post -y.
        assert!(
            err.contains("not by a local review") && !err.contains("digest it"),
            "{err}"
        );
    }

    #[test]
    fn an_existing_result_without_a_terminal_says_how_to_go_on() {
        let mut o = opts("/home/me/reviews");
        o.yes = true;
        o.post = true;
        let err = settle_existing(
            Path::new("/home/me/reviews/1-x"),
            "1",
            &o,
            false,
            false,
            &mut || panic!("asked"),
            &mut |_| panic!("asked"),
        )
        .unwrap_err();
        // The options carry over, so the command works where this ran.
        assert!(
            err.contains(
                "digest it with `fedora-review-digest digest --reviews-dir \
                 /home/me/reviews --post -y 1`"
            ),
            "{err}"
        );
    }

    #[test]
    fn a_refused_key_says_why_and_how_to_replace_it() {
        let text = refusal_text(
            "refused: The API key you specified has expired. The API key was \
             expired in bug https://bugzilla.redhat.com/show_bug.cgi?id=2379663",
        );
        assert!(
            text.starts_with("Bugzilla API key refused: The API key you specified has expired.")
        );
        assert!(text.ends_with(
            "Create a new key at https://bugzilla.redhat.com/userprefs.cgi?tab=apikey \
             and save it with `fedora-review-digest config`."
        ));
    }
}
