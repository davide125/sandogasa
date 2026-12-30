// SPDX-License-Identifier: Apache-2.0 OR MIT

//! A stand-in for `bsdtar`, for tests where it is not installed: an
//! archive is a file naming a directory, which holds what `bsdtar` would
//! list and unpack.

use std::path::{Path, PathBuf};

use crate::archive::{Archive, Reader};

/// Answers from `$base`, the directory the archive names: `list` and
/// `format`, and the `files/` in it. `spin` never ends, `warn` is
/// what it says besides, and `fail` what unpacking fails with.
const SCRIPT: &str = r#"
PATH=/usr/bin:/bin
base=$(sed -n 2p "$2")
[ ! -e "$base/spin" ] || while :; do :; done
[ ! -e "$base/warn" ] || echo "bsdtar: $(cat "$base/warn")" >&2
case $1 in
-tvvf) [ ! -d "$base" ] || cat "$base/list"
       echo "Archive Format: $(cat "$base/format" 2>/dev/null || echo mtree),  Compression: gzip";;
-xf) echo >> "$(dirname "$0")/unpacked"
     cp -RP "$base/files/." "$4"
     [ ! -e "$base/fail" ] || { echo "bsdtar: $(cat "$base/fail")" >&2; exit 1; };;
esac
"#;

pub(crate) struct Fake {
    dir: tempfile::TempDir,
}

impl Fake {
    pub fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("bsdtar"), SCRIPT).unwrap();
        Self { dir }
    }

    pub fn reader(&self) -> Reader {
        let script = self.dir.path().join("bsdtar").display().to_string();
        Reader::new(vec!["sh".to_string(), script])
    }

    /// The directory with what is in the archive `name`.
    pub fn base(&self, name: &str) -> PathBuf {
        self.dir.path().join(format!("{name}.d"))
    }

    /// A tarball of `files`, each with its contents.
    pub fn tarball(&self, name: &str, files: &[(&str, &str)]) -> PathBuf {
        let base = self.base(name);
        let mut list = String::new();
        std::fs::create_dir_all(base.join("files")).unwrap();
        for (path, contents) in files {
            let file = base.join("files").join(path);
            std::fs::create_dir_all(file.parent().unwrap()).unwrap();
            std::fs::write(&file, contents).unwrap();
            let size = contents.len();
            list.push_str(&format!("-rw-r--r--  0 0 0 {size:9} Dec 30 17:00 {path}\n"));
        }
        self.set(name, "list", &list);
        self.set(name, "format", "GNU tar format");
        let archive = self.dir.path().join(name);
        std::fs::write(&archive, pointer(&base)).unwrap();
        archive
    }

    /// Have the stand-in find `what` of the archive `name` to be `text`.
    pub fn set(&self, name: &str, what: &str, text: &str) {
        std::fs::write(self.base(name).join(what), text).unwrap();
    }

    pub fn open(&self, name: &str, files: &[(&str, &str)]) -> Archive {
        self.reader().open(self.tarball(name, files)).unwrap()
    }

    /// How many archives were unpacked.
    pub fn unpacked(&self) -> usize {
        let runs = std::fs::read_to_string(self.dir.path().join("unpacked"));
        runs.unwrap_or_default().lines().count()
    }
}

/// What a file holds to be the archive in `base`, on its own or inside
/// another: the first bytes of a bzip2 file, then where to look.
pub(crate) fn pointer(base: &Path) -> String {
    format!("BZh\n{}\n", base.display())
}
