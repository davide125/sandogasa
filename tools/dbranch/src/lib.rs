// SPDX-License-Identifier: Apache-2.0 OR MIT

//! `dbranch`'s internals, a library only so that the binary and its tests
//! share them: updating a Debian package kept in git, rebuilding it on
//! its downstream branches, and checking and uploading the result.

pub mod archivecheck;
pub mod archiveorig;
pub mod autopkgtest;
pub mod bts;
pub mod candidates;
pub mod changelog;
pub mod check;
pub mod cite;
pub mod control;
pub mod copyright;
pub mod dep3;
pub mod depends;
pub mod details;
pub mod directchanges;
pub mod distroinfo;
pub mod gbpconf;
pub mod git;
pub mod host;
mod lookup;
pub mod newqueue;
pub mod nmu;
pub mod origcompare;
pub mod plan;
pub mod policychecklist;
pub mod rebuild;
pub mod rstdoc;
pub mod salsaci;
pub mod since;
pub mod singlepatch;
pub mod sponsor;
pub mod ui;
pub mod upstream;
