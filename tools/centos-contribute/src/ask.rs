// SPDX-License-Identifier: Apache-2.0 OR MIT

//! The questions the tool puts at a terminal. Every one has a flag that
//! answers it instead, and without a terminal (or under `--json`)
//! nothing is asked: a missing answer is an error naming its flag.
//!
//! Answers are read a line at a time through
//! [`sandogasa_config::read_line_from_terminal`], which a test scripts,
//! and parsed by the pure functions here. A text that runs over
//! several lines is read through
//! [`sandogasa_config::read_text_line_from_terminal`], which keeps each
//! line's indentation.

use std::io;

/// The answer a flag gives, or the one `ask` gets at a terminal; an
/// error naming `flag` when it was not given and nobody can be asked.
/// `what` is what the flag says, for the error: "which package".
pub fn flag_or_ask<T>(
    given: Option<T>,
    flag: &str,
    what: &str,
    interactive: bool,
    ask: impl FnOnce() -> io::Result<T>,
) -> Result<T, String> {
    match given {
        Some(value) => Ok(value),
        None if interactive => ask().map_err(|e| e.to_string()),
        None => Err(format!(
            "say {what} with {flag}: without a terminal, or with --json, nothing is asked"
        )),
    }
}

/// One line typed for `prompt`, trimmed.
pub fn line(prompt: &str) -> io::Result<String> {
    sandogasa_config::read_line_from_terminal(prompt, false)
}

/// One line typed for `prompt`, asked again until `parse` takes it;
/// `parse` says what is wrong with an answer it refuses.
pub fn line_until<T>(prompt: &str, parse: impl Fn(&str) -> Result<T, String>) -> io::Result<T> {
    loop {
        match parse(&line(prompt)?) {
            Ok(value) => return Ok(value),
            Err(why) => println!("{why}"),
        }
    }
}

/// What `answer` says to a yes/no question: `y` or `yes`, `n` or `no`,
/// in any case; anything else, an empty line included, is the default.
pub fn parse_yes_no(answer: &str, default_yes: bool) -> bool {
    let answer = answer.trim();
    if answer.eq_ignore_ascii_case("y") || answer.eq_ignore_ascii_case("yes") {
        true
    } else if answer.eq_ignore_ascii_case("n") || answer.eq_ignore_ascii_case("no") {
        false
    } else {
        default_yes
    }
}

/// Ask a yes/no `question`; Enter answers `default_yes`.
pub fn yes_no(question: &str, default_yes: bool) -> io::Result<bool> {
    let hint = if default_yes { "[Y/n]" } else { "[y/N]" };
    Ok(parse_yes_no(
        &line(&format!("{question} {hint}: "))?,
        default_yes,
    ))
}

/// Which of `names` an answer picks: its number, from 1, or its name in
/// any case. `None` for anything else.
pub fn parse_pick(answer: &str, names: &[&str]) -> Option<usize> {
    let answer = answer.trim();
    if let Ok(n) = answer.parse::<usize>() {
        return (1..=names.len()).contains(&n).then(|| n - 1);
    }
    names.iter().position(|n| n.eq_ignore_ascii_case(answer))
}

/// The numbered list a [`pick`] shows: each option's name, then what it
/// is, wrapped to 78 columns under the name.
pub fn pick_list(options: &[(&str, &str)]) -> String {
    let mut out = String::new();
    for (i, (name, what)) in options.iter().enumerate() {
        let label = format!("  {}. {name}", i + 1);
        if what.is_empty() {
            out.push_str(&format!("{label}\n"));
            continue;
        }
        let text = sandogasa_cli::wrap_prefixed(&format!("{name}: {what}"), "     ", 78);
        // The first line carries the number where the others indent.
        out.push_str(&format!("  {}. {}\n", i + 1, text.trim_start()));
    }
    out
}

/// Ask which of `options` (a name and what it is), by number or name,
/// until one is picked; its position.
pub fn pick(question: &str, options: &[(&str, &str)]) -> io::Result<usize> {
    let names: Vec<&str> = options.iter().map(|(name, _)| *name).collect();
    println!("{question}");
    print!("{}", pick_list(options));
    line_until(&format!("Choice [1-{}]: ", names.len()), |answer| {
        parse_pick(answer, &names).ok_or_else(|| {
            format!(
                "Type a number from 1 to {}, or one of: {}.",
                names.len(),
                names.join(", ")
            )
        })
    })
}

/// `text` without the blank lines around it and the space that ends a
/// line. Each line keeps its indentation, the first one too: a
/// reproducer in Python or YAML means something else without it.
pub fn unpadded(text: &str) -> String {
    let lines: Vec<&str> = text.lines().map(str::trim_end).collect();
    let first = lines.iter().position(|l| !l.is_empty()).unwrap_or(0);
    let last = lines
        .iter()
        .rposition(|l| !l.is_empty())
        .map_or(0, |at| at + 1);
    lines[first..last.max(first)].join("\n")
}

/// Several lines typed after `intro`, up to a line holding only a full
/// stop, as [`unpadded`] keeps them, or up to the end of the input:
/// Ctrl-D is how many end a text, which must not lose it. Empty when
/// nothing was typed.
pub fn text(intro: &str) -> io::Result<String> {
    println!("{intro}");
    println!("(as many lines as it takes; finish with a line holding only a full stop)");
    read_text(|| sandogasa_config::read_text_line_from_terminal("| "))
}

/// [`text`], given what reads a line.
fn read_text(mut read: impl FnMut() -> io::Result<String>) -> io::Result<String> {
    let mut lines: Vec<String> = Vec::new();
    loop {
        match read() {
            // Not an indented one, which can be part of the text.
            Ok(typed) if typed == "." => break,
            Ok(typed) => lines.push(typed),
            Err(e) if e.kind() == io::ErrorKind::UnexpectedEof => {
                println!();
                break;
            }
            Err(e) => return Err(e),
        }
    }
    Ok(unpadded(&lines.join("\n")))
}

#[cfg(test)]
mod tests {
    use super::*;
    use sandogasa_config::test_support::Answers;

    #[test]
    fn a_flag_answers_without_asking_and_is_named_when_missing() {
        let never = || -> io::Result<String> { panic!("asked") };
        assert_eq!(
            flag_or_ask(
                Some("zlib".to_string()),
                "--package",
                "which package",
                true,
                never
            ),
            Ok("zlib".to_string())
        );
        assert_eq!(
            flag_or_ask(None, "--package", "which package", true, || Ok(
                "rsync".to_string()
            )),
            Ok("rsync".to_string())
        );
        let err = flag_or_ask(None, "--package", "which package", false, never).unwrap_err();
        assert!(err.starts_with("say which package with --package"), "{err}");
        // A question that could not be read is an error, not an answer.
        let broken = || -> io::Result<String> { Err(io::Error::other("input ended")) };
        assert_eq!(
            flag_or_ask(None, "--package", "which package", true, broken).unwrap_err(),
            "input ended"
        );
    }

    #[test]
    fn yes_and_no_are_read_in_any_case_and_enter_takes_the_default() {
        for yes in ["y", "Y", "yes", " YES "] {
            assert!(parse_yes_no(yes, false), "{yes}");
        }
        for no in ["n", "N", "no", " No "] {
            assert!(!parse_yes_no(no, true), "{no}");
        }
        for other in ["", "maybe"] {
            assert!(parse_yes_no(other, true));
            assert!(!parse_yes_no(other, false));
        }
        let answers = Answers::new(&["", "y", "n"]);
        assert!(!yes_no("File this issue?", false).unwrap());
        assert!(yes_no("File this issue?", false).unwrap());
        assert!(!yes_no("Fork it?", true).unwrap());
        assert_eq!(
            answers.asked(),
            [
                "File this issue? [y/N]: ",
                "File this issue? [y/N]: ",
                "Fork it? [Y/n]: "
            ]
        );
    }

    #[test]
    fn a_pick_takes_a_number_or_a_name() {
        let names = ["security", "bugfix", "enhancement"];
        assert_eq!(parse_pick("1", &names), Some(0));
        assert_eq!(parse_pick(" 3 ", &names), Some(2));
        assert_eq!(parse_pick("Bugfix", &names), Some(1));
        for bad in ["0", "4", "", "bug", "-1"] {
            assert_eq!(parse_pick(bad, &names), None, "{bad}");
        }
        // Asked again until an answer picks one.
        let answers = Answers::new(&["7", "nope", "enhancement"]);
        let options = [
            ("security", "a security fix"),
            ("bugfix", ""),
            ("enhancement", "an improvement"),
        ];
        assert_eq!(pick("What kind?", &options).unwrap(), 2);
        assert_eq!(answers.asked(), ["Choice [1-3]: "; 3]);
    }

    #[test]
    fn a_pick_list_numbers_each_option_and_wraps_its_description() {
        let long = "a fix for a security issue, one that is public or one that is not \
                    yet, which is reported by mail with nothing at all looked up";
        let list = pick_list(&[("bugfix", "a bug fix"), ("plain", ""), ("security", long)]);
        let lines: Vec<&str> = list.lines().collect();
        assert_eq!(lines[0], "  1. bugfix: a bug fix");
        assert_eq!(lines[1], "  2. plain");
        assert!(
            lines[2].starts_with("  3. security: a fix for a security"),
            "{list}"
        );
        assert!(lines[3].starts_with("     ") && lines.len() == 4, "{list}");
        assert!(lines.iter().all(|l| l.chars().count() <= 78), "{list}");
    }

    #[test]
    fn text_is_every_line_up_to_a_lone_full_stop() {
        let answers = Answers::new(&["", "First line.", "", "Second.", "", ".", "unread"]);
        assert_eq!(text("Describe the bug.").unwrap(), "First line.\n\nSecond.");
        assert_eq!(answers.asked().len(), 6);
        // Nothing but the full stop: nothing was said.
        let _answers = Answers::new(&["."]);
        assert_eq!(text("Describe the bug.").unwrap(), "");
        let _answers = Answers::new(&["", "  ", "."]);
        assert_eq!(text("Describe the bug.").unwrap(), "");
        // A line that cannot be read is an error.
        let _answers = Answers::new(&["half"]);
        assert!(text("Describe the bug.").is_err());
    }

    #[test]
    fn the_end_of_the_input_ends_a_text_and_an_indented_full_stop_does_not() {
        // The answers run out, as input does at Ctrl-D.
        let given = |answers: &[&str], end: io::ErrorKind| {
            let mut answers = answers.iter();
            read_text(|| match answers.next() {
                Some(answer) => Ok(answer.to_string()),
                None => Err(end.into()),
            })
        };
        let here = ["cat <<EOF", "  .", "EOF"];
        let ended = given(&here, io::ErrorKind::UnexpectedEof).unwrap();
        assert_eq!(ended, "cat <<EOF\n  .\nEOF");
        assert_eq!(given(&[], io::ErrorKind::UnexpectedEof).unwrap(), "");
        // Any other error is one.
        assert!(given(&here, io::ErrorKind::Other).is_err());
    }

    /// A reproducer in Python or YAML is filed as it was typed.
    #[test]
    fn text_keeps_the_indentation_of_every_line() {
        let typed = [
            "",
            "    steps:",
            "      - run: |",
            "          if x:  ",
            "\t    y()",
            "",
            "done",
            "  ",
            ".",
        ];
        let _answers = Answers::new(&typed);
        assert_eq!(
            text("Describe the bug.").unwrap(),
            "    steps:\n      - run: |\n          if x:\n\t    y()\n\ndone"
        );
        // The same for a text that came from a flag or a file.
        assert_eq!(unpadded("\n\n  a:\r\n    b \n\n"), "  a:\n    b");
        assert_eq!(unpadded(" \n\t\n"), "");
        assert_eq!(unpadded(""), "");
        assert_eq!(unpadded("one line"), "one line");
    }

    #[test]
    fn a_line_is_asked_again_until_it_parses() {
        let answers = Answers::new(&["CVE-1", "cve-2026-12345"]);
        let cve = line_until("CVE id: ", crate::flow::cve_id).unwrap();
        assert_eq!(cve, "CVE-2026-12345");
        assert_eq!(answers.asked().len(), 2);
    }
}
