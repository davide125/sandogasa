// SPDX-License-Identifier: Apache-2.0 OR MIT

//! The files in a package archive, whatever format it is inside: an RPM
//! or SRPM (a cpio), a source tarball or a `.crate` (a tar).
//!
//! A [`Reader`] unpacks an [`Archive`] once, with `bsdtar`, into a
//! temporary directory or one of the caller's. Its files are listed and
//! read there, and [`compare`] tells what changed between two.
//!
//! Archives are untrusted. Nothing in one is run, nothing is written
//! outside its directory, no link leading out of it is left there, and
//! [`Limits`] bound how much it may unpack to. What an archive holds is
//! taken from the files on disk, never from what a listing says of them:
//! an archive can be made to list one thing and unpack to another.
//!
//! What the files mean is left to the caller: a spec's patches, an RPM's
//! header (`sandogasa-pkgref` reads that).
//!
//! # Planned formats
//!
//! [`Format`] is non-exhaustive so that others can follow when a tool
//! needs them. Debian's are planned: a `.deb` (an ar holding two tars),
//! and a source package with its tarballs, as the files it ships. Its
//! patches will not be applied, which only `dpkg-source` does right.

mod archive;
mod compare;
#[cfg(test)]
mod fake;
mod run;
mod tree;

pub use archive::{Archive, Format, Limits, Reader};
pub use compare::{Change, Changes, Compare, compare};
pub use run::Error;
pub use tree::{Entry, Kind};

/// The README's example has to compile.
#[cfg(doctest)]
#[doc = include_str!("../README.md")]
struct Readme;

/// The program this crate runs, how to install it and an option that
/// shows it is there, as `sandogasa_cli::require_tools` takes them.
pub const TOOL: (&str, &str, Option<&str>) =
    ("bsdtar", "sudo dnf install bsdtar", Some("--version"));
