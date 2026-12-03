// SPDX-License-Identifier: Apache-2.0 OR MIT

//! Checking a credential, and offering to fix one the service refuses.
//!
//! Every tool that stores an API key validates it at configure time,
//! and each had grown its own flow. Two went wrong in the same way:
//! the check asked something the service would answer anonymously, so
//! it passed for a key that could never write — `ebranch` reported a
//! key pasted three times into a hidden prompt as valid, and only a
//! real attempt to file revealed it. The other half was the remedy: a
//! refused key was saved with a warning and an instruction to rerun.
//!
//! What a check *proves* is each caller's problem, since only it knows
//! what its service gates. What happens next is the same everywhere,
//! and lives here.

use std::future::Future;
use std::io::IsTerminal;
use std::pin::Pin;

/// What a credential check concluded.
pub enum KeyVerdict {
    /// The service took it. The string is what to print.
    Accepted(String),
    /// The service refused it: worth offering to replace.
    Refused(String),
    /// The check could not be made — a network error, a rate limit, a
    /// service that is down. That says nothing about the key, so
    /// nothing is offered and what is there is kept.
    Unknown(String),
}

/// A credential after checking: what to save, and whether the
/// service took it.
///
/// Callers that only store the value read `key`; one that must decide
/// *whether* to store it — Jira's credentials are an email and a
/// token together, and a refused pair means asking for both again —
/// reads `accepted`.
pub struct Checked {
    /// The value to keep, which is the original unless it was
    /// replaced.
    pub key: String,
    /// Whether the last check accepted it. False for a refusal kept
    /// deliberately, and for a check that could not be made.
    pub accepted: bool,
}

/// What to do once a verdict is in.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Next {
    /// Keep the key as it is and stop asking.
    Keep,
    /// Offer to replace it.
    Offer,
}

/// The rule, separated from the terminal it runs on.
///
/// Only a refusal is worth offering to fix, and only where somebody
/// can answer: a prompt with no terminal is not a question, and
/// `confirm` returns its default on an empty line, so asking anyway
/// would turn "nobody is here" into whichever answer the default
/// happens to be.
pub fn next_step(verdict: &KeyVerdict, interactive: bool) -> Next {
    match verdict {
        KeyVerdict::Refused(_) if interactive => Next::Offer,
        _ => Next::Keep,
    }
}

/// Say what is being checked, and flush so the verdict lands on the
/// same line.
fn announce(label: &str, noun: &str) {
    print!("Validating {label} {noun}... ");
    let _ = std::io::Write::flush(&mut std::io::stdout());
}

/// The note a verdict carries.
fn note(verdict: &KeyVerdict) -> &str {
    match verdict {
        KeyVerdict::Accepted(n) | KeyVerdict::Refused(n) | KeyVerdict::Unknown(n) => n,
    }
}

/// [`ask_replacement`], asking yes or no through `confirm`.
fn ask_replacement_with(
    label: &str,
    noun: &str,
    confirm: &dyn Fn(&str, bool) -> std::io::Result<bool>,
) -> Option<String> {
    match confirm(&format!("enter a new {label} {noun}?"), true) {
        Ok(true) => {}
        _ => {
            eprintln!("warning: keeping the {label} {noun} as it is; it will not work.");
            return None;
        }
    }
    // `-` is what turns a secret off in a config file, not a key: never
    // one to send to the service.
    match sandogasa_config::prompt_field(label, noun, true, None) {
        Ok(new) if sandogasa_config::secret::is_set(new.trim()) => Some(new.trim().to_string()),
        _ => {
            eprintln!("warning: nothing entered; keeping the {label} {noun} as it is.");
            None
        }
    }
}

/// Offer to replace a refused credential. `None` keeps what is there.
///
/// Declining is the point of the offer rather than an afterthought: a
/// value edited by hand to watch the check fail must not be replaced
/// by something that assumes a typo, and an empty answer keeps what
/// is there instead of aborting the command.
fn ask_replacement(label: &str, noun: &str) -> Option<String> {
    ask_replacement_with(label, noun, &crate::confirm)
}

/// What to print and whether to keep going, given a verdict.
///
/// Shared by the blocking and async loops so they cannot drift: the
/// only thing that differs between them is how the check is called.
fn settle(label: &str, noun: &str, verdict: &KeyVerdict, interactive: bool) -> Next {
    println!("{}", note(verdict));
    let step = next_step(verdict, interactive);
    if warn_kept(verdict, step) {
        eprintln!("warning: the {label} {noun} was kept but will not work.");
    }
    step
}

/// Whether keeping this verdict deserves a warning.
///
/// Only a refusal that is being kept: an accepted credential needs no
/// caveat, and a check that could not be made has not found anything
/// wrong to warn about.
fn warn_kept(verdict: &KeyVerdict, step: Next) -> bool {
    step == Next::Keep && matches!(verdict, KeyVerdict::Refused(_))
}

/// Validate a credential, offering to replace one that is refused.
///
/// `noun` names what it is — "API key", "token" — and appears in
/// every line this prints, because telling somebody their API key is
/// refused when they configured a token is its own small confusion.
pub async fn validated_key<F>(label: &str, noun: &str, key: String, check: F) -> Checked
where
    F: Fn(String) -> Pin<Box<dyn Future<Output = KeyVerdict>>>,
{
    let interactive = std::io::stdin().is_terminal();
    validated_key_with(label, noun, key, check, interactive, &mut || {
        ask_replacement(label, noun)
    })
    .await
}

/// [`validated_key`], told whether there is a terminal to ask at and
/// how to ask for a replacement.
async fn validated_key_with<F>(
    label: &str,
    noun: &str,
    key: String,
    check: F,
    interactive: bool,
    replace: &mut dyn FnMut() -> Option<String>,
) -> Checked
where
    F: Fn(String) -> Pin<Box<dyn Future<Output = KeyVerdict>>>,
{
    // Nothing to check: a key not set, or turned off (`-`), is never sent
    // to the service as one.
    if !sandogasa_config::secret::is_set(&key) {
        return Checked {
            key,
            accepted: false,
        };
    }
    let mut key = key;
    loop {
        announce(label, noun);
        let verdict = check(key.clone()).await;
        if settle(label, noun, &verdict, interactive) == Next::Keep {
            return Checked {
                key,
                accepted: matches!(verdict, KeyVerdict::Accepted(_)),
            };
        }
        match replace() {
            Some(new) => key = new,
            None => {
                return Checked {
                    key,
                    accepted: false,
                };
            }
        }
    }
}

/// [`validated_key`] for a check that does not need awaiting.
///
/// Several tools validate a token with a blocking call, and wrapping
/// those in a runtime only to await them would mean each caller
/// carrying one — and panicking where a runtime already exists.
pub fn validated_key_blocking<F>(label: &str, noun: &str, key: String, check: F) -> Checked
where
    F: Fn(&str) -> KeyVerdict,
{
    let interactive = std::io::stdin().is_terminal();
    validated_key_blocking_with(label, noun, key, check, interactive, &mut || {
        ask_replacement(label, noun)
    })
}

/// [`validated_key_blocking`], told whether there is a terminal to ask
/// at and how to ask for a replacement.
fn validated_key_blocking_with<F>(
    label: &str,
    noun: &str,
    key: String,
    check: F,
    interactive: bool,
    replace: &mut dyn FnMut() -> Option<String>,
) -> Checked
where
    F: Fn(&str) -> KeyVerdict,
{
    // Nothing to check: a key not set, or turned off (`-`), is never sent
    // to the service as one.
    if !sandogasa_config::secret::is_set(&key) {
        return Checked {
            key,
            accepted: false,
        };
    }
    let mut key = key;
    loop {
        announce(label, noun);
        let verdict = check(&key);
        if settle(label, noun, &verdict, interactive) == Next::Keep {
            return Checked {
                key,
                accepted: matches!(verdict, KeyVerdict::Accepted(_)),
            };
        }
        match replace() {
            Some(new) => key = new,
            None => {
                return Checked {
                    key,
                    accepted: false,
                };
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A key not set, or turned off, is never sent to the service to be
    /// checked, by either loop.
    #[test]
    fn a_key_not_set_or_turned_off_is_never_checked() {
        for key in ["", "-"] {
            let checked = validated_key_blocking("Bugzilla", "API key", key.into(), |k| {
                panic!("{k:?} was sent to be checked")
            });
            assert!(!checked.accepted);
            assert_eq!(checked.key, key);
            let rt = tokio::runtime::Builder::new_current_thread()
                .build()
                .unwrap();
            let checked = rt.block_on(validated_key("NVD", "API key", key.into(), |k| {
                Box::pin(async move { panic!("{k:?} was sent to be checked") })
            }));
            assert!(!checked.accepted);
        }
    }

    #[test]
    fn only_a_refusal_is_worth_offering_to_fix() {
        let note = || "x".to_string();
        // A rate limit or an unreachable service says nothing about
        // the key, so replacing it would be guesswork.
        assert_eq!(next_step(&KeyVerdict::Unknown(note()), true), Next::Keep);
        assert_eq!(next_step(&KeyVerdict::Accepted(note()), true), Next::Keep);
        assert_eq!(next_step(&KeyVerdict::Refused(note()), true), Next::Offer);
    }

    #[test]
    fn only_a_kept_refusal_is_warned_about() {
        let note = || "x".to_string();
        // Kept because nobody could be asked: say so, since the thing
        // was saved and will not work.
        assert!(warn_kept(&KeyVerdict::Refused(note()), Next::Keep));
        // About to be offered a replacement: the warning would be
        // premature, and wrong if they enter a good one.
        assert!(!warn_kept(&KeyVerdict::Refused(note()), Next::Offer));
        // Nothing is known to be wrong with these.
        assert!(!warn_kept(&KeyVerdict::Unknown(note()), Next::Keep));
        assert!(!warn_kept(&KeyVerdict::Accepted(note()), Next::Keep));
    }

    #[test]
    fn the_note_is_whatever_the_verdict_carries() {
        // Each verdict's string is what the caller wrote for it, so a
        // service can explain itself in its own words.
        assert_eq!(note(&KeyVerdict::Accepted("valid.".into())), "valid.");
        assert_eq!(note(&KeyVerdict::Refused("rejected.".into())), "rejected.");
        assert_eq!(note(&KeyVerdict::Unknown("offline.".into())), "offline.");
    }

    /// The verdicts a check gives in turn, the last one repeated.
    fn verdicts(list: &[&str]) -> impl Fn(&str) -> KeyVerdict + use<> {
        let list: Vec<String> = list.iter().map(|v| v.to_string()).collect();
        let n = std::cell::Cell::new(0);
        move |_| {
            let i = n.get().min(list.len() - 1);
            n.set(n.get() + 1);
            match list[i].as_str() {
                "ok" => KeyVerdict::Accepted("valid.".into()),
                "no" => KeyVerdict::Refused("rejected.".into()),
                _ => KeyVerdict::Unknown("offline.".into()),
            }
        }
    }

    /// A replacement prompt that is declined, counting how often it is
    /// put.
    fn declined(asked: &mut usize) -> impl FnMut() -> Option<String> + '_ {
        move || {
            *asked += 1;
            None
        }
    }

    /// Each verdict is kept as it is where nobody can be asked, and
    /// only an acceptance says so in `accepted`.
    #[test]
    fn without_a_terminal_every_verdict_is_kept() {
        for (verdict, accepted) in [("ok", true), ("no", false), ("?", false)] {
            let mut asked = 0;
            let checked = validated_key_blocking_with(
                "Bugzilla",
                "API key",
                "k1".into(),
                verdicts(&[verdict]),
                false,
                &mut declined(&mut asked),
            );
            assert_eq!(checked.key, "k1");
            assert_eq!(checked.accepted, accepted, "{verdict}");
            assert_eq!(asked, 0, "{verdict}");
        }
    }

    /// A refused key at a terminal is replaced by what is entered, and
    /// the replacement checked in turn, by both loops.
    #[test]
    fn a_refused_key_is_replaced_and_checked_again() {
        let mut offered = vec!["k2".to_string()];
        let checked = validated_key_blocking_with(
            "Bugzilla",
            "API key",
            "k1".into(),
            verdicts(&["no", "ok"]),
            true,
            &mut || offered.pop(),
        );
        assert_eq!(checked.key, "k2");
        assert!(checked.accepted);

        let rt = tokio::runtime::Builder::new_current_thread()
            .build()
            .unwrap();
        let seen = std::rc::Rc::new(std::cell::RefCell::new(Vec::new()));
        let log = seen.clone();
        let mut offered = vec!["k2".to_string()];
        let checked = rt.block_on(validated_key_with(
            "NVD",
            "API key",
            "k1".into(),
            move |k| {
                log.borrow_mut().push(k.clone());
                let verdict = match k.as_str() {
                    "k2" => KeyVerdict::Accepted("valid.".into()),
                    _ => KeyVerdict::Refused("rejected.".into()),
                };
                Box::pin(async move { verdict })
            },
            true,
            &mut || offered.pop(),
        ));
        assert_eq!(checked.key, "k2");
        assert!(checked.accepted);
        assert_eq!(*seen.borrow(), ["k1", "k2"]);
    }

    /// Declining to replace a refused key keeps it, marked as not
    /// accepted, by both loops.
    #[test]
    fn declining_a_replacement_keeps_the_refused_key() {
        let mut asked = 0;
        let checked = validated_key_blocking_with(
            "Bugzilla",
            "API key",
            "k1".into(),
            verdicts(&["no"]),
            true,
            &mut declined(&mut asked),
        );
        assert_eq!(checked.key, "k1");
        assert!(!checked.accepted);
        assert_eq!(asked, 1);

        let rt = tokio::runtime::Builder::new_current_thread()
            .build()
            .unwrap();
        let checked = rt.block_on(validated_key_with(
            "NVD",
            "API key",
            "k1".into(),
            |_| Box::pin(async { KeyVerdict::Refused("rejected.".into()) }),
            true,
            &mut || None,
        ));
        assert_eq!(checked.key, "k1");
        assert!(!checked.accepted);
    }

    /// The replacement prompt: declined, answered, or left empty or
    /// with the off marker, which are never a key to send.
    #[test]
    fn a_replacement_is_asked_for_only_once_agreed() {
        let no = |_: &str, _: bool| Ok(false);
        let yes = |_: &str, _: bool| Ok(true);
        let failed = |_: &str, _: bool| Err(std::io::Error::other("closed"));
        assert_eq!(ask_replacement_with("NVD", "API key", &no), None);
        assert_eq!(ask_replacement_with("NVD", "API key", &failed), None);
        let answers = sandogasa_config::test_support::Answers::new(&[" k2 ", "-", ""]);
        assert_eq!(
            ask_replacement_with("NVD", "API key", &yes),
            Some("k2".into())
        );
        assert_eq!(ask_replacement_with("NVD", "API key", &yes), None);
        assert_eq!(ask_replacement_with("NVD", "API key", &yes), None);
        assert_eq!(answers.left(), 0);
    }

    #[test]
    fn nothing_is_offered_where_nobody_can_answer() {
        // `confirm` returns its default on an empty line, so asking
        // without a terminal turns "nobody is here" into whichever
        // answer the default happens to be.
        assert_eq!(
            next_step(&KeyVerdict::Refused("x".to_string()), false),
            Next::Keep
        );
    }
}
