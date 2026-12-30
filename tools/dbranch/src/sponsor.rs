// SPDX-License-Identifier: Apache-2.0 OR MIT

//! Tell an upload prepared by someone else, which the person running
//! `dbranch` only builds, signs and uploads: a sponsored one.
//!
//! The changelog entry's signer becomes the upload's `Changed-By`, who
//! gets the credit and the bug tracker's mail, so a sponsor leaves the
//! entry and the tree as they are and adds nothing but the signature.
//! Someone who signs entries with several addresses usually has them all
//! on their key, so that key's user IDs say which entries are their own.

use std::path::Path;
use std::process::Command;

use crate::bts::{Person, people};

/// The key an upload is signed with.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SigningKey {
    pub fingerprint: String,
    /// The key's user IDs, the first one its primary.
    pub user_ids: Vec<String>,
    /// Whether devscripts' configuration picks it (`DEBSIGN_KEYID` or
    /// `DEBSIGN_MAINT`). `debsign` looks for a key of the `Changed-By`
    /// otherwise, which for a sponsored upload is someone else's.
    pub configured: bool,
}

impl SigningKey {
    /// Whether `address` is on one of the key's user IDs.
    fn has(&self, address: &str) -> bool {
        self.user_ids
            .iter()
            .any(|id| address_of(id).eq_ignore_ascii_case(address))
    }

    /// How the key is named to a person: its primary user ID.
    pub fn name(&self) -> &str {
        self.user_ids.first().unwrap_or(&self.fingerprint)
    }
}

/// An upload that someone else prepared.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Sponsorship {
    /// Who signs the changelog entry: the upload's `Changed-By`.
    pub sponsee: Person,
    /// The sponsor's key; `None` when none was found, for a run that
    /// signs nothing.
    pub key: Option<SigningKey>,
}

impl Sponsorship {
    /// The key `debsign` has to be told to use, as its configuration
    /// names none.
    pub fn sign_key(&self) -> Option<&str> {
        let key = self.key.as_ref().filter(|k| !k.configured)?;
        Some(&key.fingerprint)
    }

    /// Before `changes` is uploaded: check that it carries the sponsee's
    /// name, and the sponsor's signature like the `.dsc` it lists. Either
    /// can be the sponsee's own, as fetched from mentors: `debsign` offers
    /// to keep the signature a `.dsc` has.
    pub fn check_changes(&self, changes: &Path) -> Result<(), String> {
        let again = "build it from this checkout (--stage source,upload)";
        let file = changes.display();
        let text = std::fs::read_to_string(changes).map_err(|e| format!("{file}: {e}"))?;
        let field = text.lines().find_map(|l| l.strip_prefix("Changed-By:"));
        let by = field.and_then(|value| people(value).into_iter().next());
        if !by.is_some_and(|p| p.address.eq_ignore_ascii_case(&self.sponsee.address)) {
            return Err(format!(
                "{file} has \"Changed-By:{}\", not {} <{}> as the changelog; {again}",
                field.unwrap_or_default(),
                self.sponsee.name,
                self.sponsee.address
            ));
        }
        self.check_signature(changes)?;
        let dsc = text
            .lines()
            .filter_map(|l| l.split_whitespace().last())
            .find(|name| name.ends_with(".dsc"));
        dsc.map_or(Ok(()), |dsc| {
            self.check_signature(&changes.with_file_name(dsc))
        })
    }

    /// Check that `file` has the sponsor's signature, so that it was made
    /// here and not by the sponsee.
    pub fn check_signature(&self, file: &Path) -> Result<(), String> {
        let out = Command::new("gpg")
            .args(["--batch", "--status-fd", "1", "--verify", "--"])
            .arg(file)
            .output()
            .map_err(|e| format!("gpg: {e}"))?;
        let signer = valid_signer(&String::from_utf8_lossy(&out.stdout));
        if signer.is_none() || signer != self.key.as_ref().map(|k| k.fingerprint.clone()) {
            return Err(format!(
                "{} is not signed with your key, so it was not built here; build it from \
                 this checkout (add the source stage), which signs it",
                file.display()
            ));
        }
        Ok(())
    }

    /// Whose name the upload carries, and who signs it.
    pub fn summary(&self) -> String {
        let signer = self.key.as_ref().map_or("you", |k| k.name());
        format!(
            "Changed-By: {} <{}>; signed by: {signer}",
            self.sponsee.name, self.sponsee.address
        )
    }
}

/// The address in `Name <address>`, or the whole of a bare one.
fn address_of(id: &str) -> &str {
    id.rsplit_once('<')
        .and_then(|(_, rest)| rest.split_once('>'))
        .map_or(id, |(address, _)| address)
        .trim()
}

/// The person who signs the top entry of `changelog`.
pub fn entry_signer(changelog: &str) -> Option<Person> {
    let trailer = changelog.lines().find(|l| l.starts_with(" -- "))?;
    people(trailer.strip_prefix(" -- ")?).into_iter().next()
}

/// The addresses the person running this signs entries with, as far as
/// their environment says: `DEBEMAIL` and `EMAIL`, which `dch` uses, and
/// git's `user.email` in `repo`.
pub fn configured_addresses(repo: &Path) -> Vec<String> {
    let git = Command::new("git")
        .args(["config", "user.email"])
        .current_dir(repo)
        .output()
        .ok()
        .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string());
    ["DEBEMAIL", "EMAIL"]
        .into_iter()
        .filter_map(|name| std::env::var(name).ok())
        .chain(git)
        .map(|value| address_of(&value).to_string())
        .filter(|address| !address.is_empty())
        .collect()
}

/// Whether `signer` is the person who has `addresses` and `key`.
pub fn is_own(signer: &Person, addresses: &[String], key: Option<&SigningKey>) -> bool {
    addresses
        .iter()
        .any(|a| a.eq_ignore_ascii_case(&signer.address))
        || key.is_some_and(|k| k.has(&signer.address))
}

/// The key `debsign` signs with when devscripts' configuration names
/// one, else gpg's default key. `None` when gpg has no such secret key,
/// or can't be run.
pub fn signing_key() -> Option<SigningKey> {
    let configured = debsign_key();
    let wanted = configured.clone().or_else(gpg_default_key);
    let mut list = Command::new("gpg");
    list.args(["--batch", "--with-colons", "--list-secret-keys"]);
    if let Some(key) = &wanted {
        list.args(["--", key]);
    }
    let out = list.output().ok().filter(|o| o.status.success())?;
    let (fingerprint, user_ids) = first_secret_key(&String::from_utf8_lossy(&out.stdout))?;
    Some(SigningKey {
        fingerprint,
        user_ids,
        configured: configured.is_some(),
    })
}

/// The key devscripts' configuration has `debsign` sign with. Its files
/// are shell, so a shell reads them, as `debsign` does, which ignores
/// the variables in the environment.
fn debsign_key() -> Option<String> {
    let script = "unset DEBSIGN_KEYID DEBSIGN_MAINT\n\
                  for f in /etc/devscripts.conf ~/.devscripts; do\n\
                  [ -r \"$f\" ] && . \"$f\" >/dev/null 2>&1\n\
                  done\n\
                  printf %s \"${DEBSIGN_KEYID:-$DEBSIGN_MAINT}\"";
    let out = Command::new("sh").args(["-c", script]).output().ok()?;
    let key = String::from_utf8_lossy(&out.stdout).trim().to_string();
    (!key.is_empty()).then_some(key)
}

/// The `default-key` in gpg's configuration; without one gpg takes the
/// first secret key it lists.
fn gpg_default_key() -> Option<String> {
    let out = Command::new("gpgconf")
        .args(["--list-options", "gpg"])
        .output()
        .ok()?;
    default_key(&String::from_utf8_lossy(&out.stdout))
}

/// The value of `default-key` in `gpgconf --list-options gpg`: the tenth
/// field, a percent-escaped string after a `"`.
fn default_key(options: &str) -> Option<String> {
    let line = options.lines().find(|l| l.starts_with("default-key:"))?;
    let value = line.split(':').nth(9)?.strip_prefix('"')?;
    let value = value.replace("%2c", ",").replace("%3a", ":");
    let value = value.replace("%22", "\"").replace("%25", "%");
    (!value.is_empty()).then_some(value)
}

/// The primary key that made the valid signature gpg's status output
/// tells of: the last field of its `VALIDSIG` line.
fn valid_signer(status: &str) -> Option<String> {
    let line = status
        .lines()
        .find(|l| l.starts_with("[GNUPG:] VALIDSIG "))?;
    line.split_whitespace().last().map(str::to_string)
}

/// The fingerprint and user IDs of the first usable key in gpg's
/// `--with-colons` listing: gpg passes over an expired, revoked,
/// disabled or invalid one too. A revoked user ID counts: it was the
/// person's own.
fn first_secret_key(listing: &str) -> Option<(String, Vec<String>)> {
    let mut fingerprint = None;
    let mut user_ids = Vec::new();
    let mut in_key = false;
    for line in listing.lines() {
        let fields: Vec<&str> = line.split(':').collect();
        match fields[0] {
            "sec" if fingerprint.is_some() => break,
            "sec" => {
                in_key = !fields
                    .get(1)
                    .is_some_and(|validity| validity.starts_with(['d', 'e', 'i', 'r']))
            }
            _ if !in_key => {}
            // The subkeys' fingerprints follow the key's own.
            "fpr" if fingerprint.is_none() => {
                fingerprint = fields.get(9).map(|f| f.to_string());
            }
            "uid" => user_ids.extend(fields.get(9).map(|id| id.replace("\\x3a", ":"))),
            _ => {}
        }
    }
    Some((fingerprint?, user_ids))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn person(name: &str, address: &str) -> Person {
        Person {
            name: name.to_string(),
            address: address.to_string(),
        }
    }

    const LISTING: &str = "\
sec:u:255:22:0123456789ABCDEF:1500000000:::u:::scESC:::+::ed25519:::0:
fpr:::::::::AAAA0000AAAA0000AAAA0000AAAA0000AAAA0000:
grp:::::::::1111:
uid:u::::1500000000::HASH::Jane Example <jane@example.org>::::::::::0:
uid:r::::1500000000::HASH::Jane \\x3a) <Jane@old.example>::::::::::0:
ssb:u:255:18:FEDCBA9876543210:1500000000::::::e:::+::cv25519::
fpr:::::::::BBBB0000BBBB0000BBBB0000BBBB0000BBBB0000:
sec:u:255:22:0000000000000000:1500000000:::u:::scESC:::+::ed25519:::0:
fpr:::::::::CCCC0000CCCC0000CCCC0000CCCC0000CCCC0000:
uid:u::::1500000000::HASH::Another <another@example.org>::::::::::0:
";

    fn key(configured: bool) -> SigningKey {
        let (fingerprint, user_ids) = first_secret_key(LISTING).unwrap();
        SigningKey {
            fingerprint,
            user_ids,
            configured,
        }
    }

    #[test]
    fn the_first_key_is_read_with_all_its_user_ids() {
        let key = key(true);
        assert_eq!(key.fingerprint, "AAAA0000AAAA0000AAAA0000AAAA0000AAAA0000");
        assert_eq!(
            key.user_ids,
            [
                "Jane Example <jane@example.org>",
                "Jane :) <Jane@old.example>"
            ]
        );
        assert_eq!(key.name(), "Jane Example <jane@example.org>");
        assert_eq!(first_secret_key(""), None);
    }

    #[test]
    fn a_key_gpg_would_not_sign_with_is_passed_over() {
        let listing = LISTING.replacen("sec:u:", "sec:e:", 1);
        let (fingerprint, user_ids) = first_secret_key(&listing).unwrap();
        assert_eq!(fingerprint, "CCCC0000CCCC0000CCCC0000CCCC0000CCCC0000");
        assert_eq!(user_ids, ["Another <another@example.org>"]);
        assert_eq!(first_secret_key(&listing.replace("sec:u:", "sec:r:")), None);
    }

    #[test]
    fn a_signature_is_told_by_its_primary_key() {
        let status = "[GNUPG:] NEWSIG\n\
                      [GNUPG:] VALIDSIG BBBB 2026-11-13 1794604782 0 4 0 22 10 01 AAAA\n";
        assert_eq!(valid_signer(status).as_deref(), Some("AAAA"));
        assert_eq!(valid_signer("[GNUPG:] NODATA 1\n"), None);
    }

    #[test]
    fn an_entry_signed_with_any_address_of_the_key_is_ones_own() {
        let key = key(true);
        for address in ["jane@example.org", "jane@OLD.example"] {
            assert!(is_own(&person("J", address), &[], Some(&key)), "{address}");
        }
        // The second key's is another person's, as far as the key says.
        let other = person("Another", "another@example.org");
        assert!(!is_own(&other, &[], Some(&key)));
        // An address in the environment needs no key.
        assert!(is_own(&other, &["another@example.org".into()], None));
        assert!(!is_own(&other, &[], None));
    }

    #[test]
    fn the_signer_of_the_top_entry_is_read() {
        let changelog = "foo (1-2) unstable; urgency=medium\n\n  * x\n\n \
                         -- Jane Example <jane@example.org>  Wed, 17 Jun 2026 17:28:43 +0100\n\n\
                         foo (1-1) unstable; urgency=medium\n\n  * y\n\n \
                         -- John Sample <john@example.org>  Tue, 16 Jun 2026 17:28:43 +0100\n";
        assert_eq!(
            entry_signer(changelog),
            Some(person("Jane Example", "jane@example.org"))
        );
        assert_eq!(entry_signer("foo (1-1) unstable; urgency=medium\n"), None);
    }

    #[test]
    fn debsign_is_told_the_key_only_where_nothing_configures_it() {
        let mut sponsorship = Sponsorship {
            sponsee: person("John Sample", "john@example.org"),
            key: Some(key(true)),
        };
        assert_eq!(sponsorship.sign_key(), None);
        assert_eq!(
            sponsorship.summary(),
            "Changed-By: John Sample <john@example.org>; signed by: Jane Example \
             <jane@example.org>"
        );
        sponsorship.key = Some(key(false));
        assert_eq!(
            sponsorship.sign_key(),
            Some("AAAA0000AAAA0000AAAA0000AAAA0000AAAA0000")
        );
        sponsorship.key = None;
        assert_eq!(sponsorship.sign_key(), None);
        assert!(sponsorship.summary().ends_with("signed by: you"));
    }

    #[test]
    fn gpgs_default_key_is_read_from_its_options() {
        let options = "verbose:8:0:verbose:0:0::::\n\
                       default-key:0:0:use NAME as default secret key:1:1:NAME:::\"Jane%2c E:\n";
        assert_eq!(default_key(options).as_deref(), Some("Jane, E"));
        let unset = "default-key:0:0:use NAME as default secret key:1:1:NAME:::\n";
        assert_eq!(default_key(unset), None);
        assert_eq!(default_key(""), None);
    }

    #[test]
    fn an_address_is_read_with_or_without_a_name() {
        assert_eq!(
            address_of("Jane (work) <jane@example.org>"),
            "jane@example.org"
        );
        assert_eq!(address_of("jane@example.org"), "jane@example.org");
    }
}
