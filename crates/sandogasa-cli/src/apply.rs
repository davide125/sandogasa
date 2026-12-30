// SPDX-License-Identifier: Apache-2.0 OR MIT

//! The flags of a command that changes a remote system (a tracker, a
//! forge) as a side effect of looking at it: it shows what it would
//! change, `--apply` makes the changes, asking about each, and `--yes`
//! answers those questions.

/// `--apply` and `--yes`, under the `Writing` heading. Flatten it into
/// the command, after the arguments that have a heading of their own.
#[derive(Debug, Clone, Copy, Default, clap::Args)]
#[command(next_help_heading = "Writing")]
#[non_exhaustive]
pub struct Apply {
    /// Make the changes, asking about each one first; without this they
    /// are only shown.
    #[arg(long)]
    pub apply: bool,

    /// With --apply, make every change without asking.
    #[arg(short, long, requires = "apply")]
    pub yes: bool,
}

/// What a command taking [`Apply`] does with its changes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Writes {
    /// Show them.
    Preview,
    /// Show each one and ask before making it.
    Ask,
    /// Show each one and make it.
    Unasked,
}

impl Apply {
    /// What to do with the changes, to be called before any slow work:
    /// an error when they would have to be asked about and there is no
    /// terminal to ask at, or `json` is set, which never asks.
    pub fn writes(&self, json: bool) -> Result<Writes, String> {
        self.writes_at(json, std::io::IsTerminal::is_terminal(&std::io::stdin()))
    }

    /// [`Apply::writes`], told whether there is a terminal to ask at.
    fn writes_at(&self, json: bool, terminal: bool) -> Result<Writes, String> {
        match (self.apply, self.yes) {
            (false, _) => Ok(Writes::Preview),
            (true, true) => Ok(Writes::Unasked),
            (true, false) if json => Err("--apply asks about each change, which --json does not \
                 allow; add --yes to make them all without asking"
                .to_string()),
            (true, false) if !terminal => Err("--apply asks about each change at a terminal, and \
                 there is none; add --yes to make them all without asking"
                .to_string()),
            (true, false) => Ok(Writes::Ask),
        }
    }
}

/// A line diff of `old` against `new`: `-` and `+` lines, with a space
/// for those kept. For previewing a change to a text of a few dozen
/// lines, such as an issue's description.
pub fn line_diff(old: &str, new: &str) -> String {
    let a: Vec<&str> = old.lines().collect();
    let b: Vec<&str> = new.lines().collect();
    // Longest common subsequence, by table: the texts are small.
    let mut lcs = vec![vec![0usize; b.len() + 1]; a.len() + 1];
    for i in (0..a.len()).rev() {
        for j in (0..b.len()).rev() {
            lcs[i][j] = if a[i] == b[j] {
                lcs[i + 1][j + 1] + 1
            } else {
                lcs[i + 1][j].max(lcs[i][j + 1])
            };
        }
    }
    let (mut i, mut j) = (0, 0);
    let mut out = String::new();
    while i < a.len() || j < b.len() {
        if i < a.len() && j < b.len() && a[i] == b[j] {
            out.push_str(&format!("  {}\n", a[i]));
            i += 1;
            j += 1;
        } else if i < a.len() && (j == b.len() || lcs[i + 1][j] >= lcs[i][j + 1]) {
            out.push_str(&format!("- {}\n", a[i]));
            i += 1;
        } else {
            out.push_str(&format!("+ {}\n", b[j]));
            j += 1;
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[derive(clap::Parser)]
    struct Cli {
        #[command(flatten)]
        apply: Apply,
    }

    fn parse(args: &[&str]) -> Result<Apply, clap::Error> {
        let args = std::iter::once("tool").chain(args.iter().copied());
        <Cli as clap::Parser>::try_parse_from(args).map(|c| c.apply)
    }

    #[test]
    fn nothing_is_written_unless_asked_for() {
        let plain = parse(&[]).unwrap();
        for (json, terminal) in [(false, true), (false, false), (true, true), (true, false)] {
            assert_eq!(plain.writes_at(json, terminal), Ok(Writes::Preview));
        }
        assert_eq!(plain.writes(false), Ok(Writes::Preview));
    }

    #[test]
    fn apply_asks_and_yes_answers() {
        let ask = parse(&["--apply"]).unwrap();
        assert_eq!(ask.writes_at(false, true), Ok(Writes::Ask));
        let yes = parse(&["--apply", "--yes"]).unwrap();
        assert_eq!(yes.writes_at(false, false), Ok(Writes::Unasked));
        assert_eq!(yes.writes_at(true, false), Ok(Writes::Unasked));
    }

    #[test]
    fn apply_is_refused_where_it_cannot_ask() {
        let ask = parse(&["--apply"]).unwrap();
        assert!(ask.writes_at(false, false).unwrap_err().contains("--yes"));
        assert!(ask.writes_at(true, true).unwrap_err().contains("--json"));
    }

    /// `--yes` alone writes nothing, and says so rather than look like
    /// it did.
    #[test]
    fn yes_needs_apply() {
        let err = parse(&["--yes"]).unwrap_err().to_string();
        assert!(err.contains("--apply"), "{err}");
    }

    #[test]
    fn a_diff_shows_what_changes() {
        assert_eq!(line_diff("a\nb\nc\n", "a\nc\nd\n"), "  a\n- b\n  c\n+ d\n");
        assert_eq!(line_diff("", "x\n"), "+ x\n");
        // A changed line reads as the old one, then the new one.
        assert_eq!(
            line_diff("a\nold\nz", "a\nnew\nz"),
            "  a\n- old\n+ new\n  z\n"
        );
        assert_eq!(line_diff("same", "same"), "  same\n");
    }
}
