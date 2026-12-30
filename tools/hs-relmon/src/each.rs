// SPDX-License-Identifier: Apache-2.0 OR MIT

//! Making a run's changes one by one, with a question before each.

use sandogasa_review::{Answer, Choice, Menu};

/// The answers offered for each item.
const MENU: Menu = Menu {
    choices: &[Choice::new('y', "yes"), Choice::new('s', "skip")],
    default: None,
    all: true,
    quit: true,
    default_arg: None,
};

/// What became of the changes.
#[derive(Debug, Default, PartialEq)]
pub struct Outcome {
    pub set: usize,
    pub skipped: usize,
    pub failed: usize,
}

/// Call `set` for each of `items`, asking `question` first unless
/// `assume_yes`: `y` makes this change, `s` skips it, `a` makes this and
/// every remaining one, `q` skips the rest. Enter asks again: one typed
/// before the question was shown must not answer it. `set` reports its
/// own success or failure, and says which it was.
pub fn apply<T>(
    items: &[T],
    assume_yes: bool,
    question: impl Fn(&T) -> String,
    set: impl FnMut(&T) -> bool,
) -> Result<Outcome, String> {
    apply_with(items, assume_yes, set, |item| {
        sandogasa_review::ask(&question(item), &MENU)
    })
}

/// [`apply`], with how to ask injected.
fn apply_with<T>(
    items: &[T],
    assume_yes: bool,
    mut set: impl FnMut(&T) -> bool,
    mut ask: impl FnMut(&T) -> Result<Answer, String>,
) -> Result<Outcome, String> {
    let mut out = Outcome::default();
    let mut all = assume_yes;
    for (i, item) in items.iter().enumerate() {
        let go = all || {
            match ask(item)? {
                Answer::Pick { key: 'y', .. } => true,
                Answer::All => {
                    all = true;
                    true
                }
                Answer::Quit => {
                    out.skipped += items.len() - i;
                    return Ok(out);
                }
                _ => false,
            }
        };
        if !go {
            out.skipped += 1;
        } else if set(item) {
            out.set += 1;
        } else {
            out.failed += 1;
        }
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pick(key: char) -> Answer {
        Answer::Pick { key, arg: None }
    }

    /// The items set, and the outcome, when asked `answers` in turn.
    fn run(assume_yes: bool, answers: &[Answer]) -> (Vec<u32>, Outcome) {
        let mut answers = answers.iter().cloned();
        let mut set = Vec::new();
        let out = apply_with(
            &[1, 2, 3, 4],
            assume_yes,
            |i| {
                set.push(*i);
                *i != 3
            },
            |_| answers.next().ok_or_else(|| "asked again".to_string()),
        )
        .unwrap();
        (set, out)
    }

    #[test]
    fn enter_neither_makes_nor_skips_a_change() {
        assert_eq!(MENU.default, None);
    }

    #[test]
    fn each_item_is_asked_about() {
        let (set, out) = run(false, &[pick('y'), pick('s'), pick('y'), pick('s')]);
        assert_eq!(set, [1, 3]);
        let want = Outcome {
            set: 1,
            skipped: 2,
            failed: 1,
        };
        assert_eq!(out, want);
    }

    #[test]
    fn all_and_yes_ask_no_further() {
        let (set, _) = run(false, &[pick('s'), Answer::All]);
        assert_eq!(set, [2, 3, 4]);
        let (set, out) = run(true, &[]);
        assert_eq!(set, [1, 2, 3, 4]);
        assert_eq!((out.set, out.failed), (3, 1));
    }

    #[test]
    fn quitting_skips_the_rest() {
        let (set, out) = run(false, &[pick('y'), Answer::Quit]);
        assert_eq!(set, [1]);
        assert_eq!((out.set, out.skipped), (1, 3));
    }
}
