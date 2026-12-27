// SPDX-License-Identifier: Apache-2.0 OR MIT

//! dbranch — propagate a Debian package across its Ubuntu/PPA
//! branches: merge the Debian branch, resolve the changelog
//! conflict, regenerate the `~<codename>+<N>` rebuild entry, and
//! scratch-build.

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
pub mod distroinfo;
pub mod gbpconf;
pub mod git;
pub mod host;
mod lookup;
pub mod newqueue;
pub mod nmu;
pub mod plan;
pub mod policychecklist;
pub mod rebuild;
pub mod rstdoc;
pub mod salsaci;
pub mod since;
pub mod ui;
pub mod upstream;
