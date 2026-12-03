// SPDX-License-Identifier: Apache-2.0 OR MIT

//! Reading what a person gives to name an RPM package, and finding the
//! source package behind it.
//!
//! A tool that asks "which package?" is answered with whatever the
//! person has in front of them: a source package's name, a binary
//! package's, a build as `rpm -q` prints it, an RPM file, or a file on
//! disk. This crate reads the five apart and works out the source
//! package, in three steps a caller takes as far as it needs:
//!
//! - [`parse`]: what the text is, a [`Reference`], with a build split
//!   into a [`Nevra`]. Nothing is looked up.
//! - [`header`]: what a package's own header says, read with `rpm`
//!   from an RPM file or the local RPM database: its Vendor and the
//!   source RPM it was built from.
//! - [`resolve`]: what a release's repositories make of a name or a
//!   path, asked through `fedrq`: a source package there, or the source
//!   package that builds it. Releases differ, so the answer is one per
//!   release.
//!
//! Each step has an error type of its own: [`parse::Error`] for text
//! that names nothing, [`header::Error`] when `rpm` cannot answer, and
//! [`resolve::Error`] when a release's repositories cannot.
//!
//! ```
//! use sandogasa_pkgref::{Reference, resolve};
//!
//! let typed = Reference::parse("zlib-devel-1.2.11-40.el9.x86_64").unwrap();
//! assert_eq!(typed.name(), Some("zlib-devel"));
//! assert_eq!(typed.build().unwrap().dist_major(), Some(9));
//!
//! // What CentOS Stream 10 answers for `zlib`: no source package of
//! // that name, and a binary package that provides it.
//! let providers = [resolve::Provider::new(
//!     "zlib-ng-compat",
//!     "x86_64",
//!     Some("zlib-ng"),
//!     "3.el10",
//!     Some("CentOS"),
//! )];
//! assert_eq!(
//!     resolve::found(&providers, "zlib"),
//!     resolve::Found::BuiltFrom(vec!["zlib-ng".to_string()])
//! );
//! ```

pub mod header;
pub mod parse;
pub mod resolve;

pub use header::{Header, Rpm};
pub use parse::{Nevra, Reference, is_arch};
