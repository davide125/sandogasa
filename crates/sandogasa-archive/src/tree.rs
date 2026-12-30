// SPDX-License-Identifier: Apache-2.0 OR MIT

//! The files an archive was unpacked to, as they are on disk.

use std::collections::HashMap;
use std::fs::{self, Metadata};
use std::os::unix::fs::{MetadataExt, PermissionsExt};
use std::path::{Component, Path, PathBuf};

use crate::run::Error;

/// What kind of file an [`Entry`] is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum Kind {
    File,
    Dir,
    Symlink,
    /// A pipe, or what else is none of these.
    Other,
}

/// One file of an archive.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct Entry {
    /// Its path from the top of the archive, without a leading `./` or
    /// `/`.
    pub path: PathBuf,
    pub kind: Kind,
    /// In bytes; 0 for what is no regular file.
    pub size: u64,
    /// Where a symbolic link points.
    pub link: Option<PathBuf>,
}

impl Entry {
    /// An entry with nothing known but its path and kind, for callers
    /// that fake an archive.
    pub fn new(path: impl Into<PathBuf>, kind: Kind) -> Self {
        Self {
            path: path.into(),
            kind,
            size: 0,
            link: None,
        }
    }
}

/// The files kept under a directory, and those taken out of it, each by
/// path.
#[derive(Debug, Default)]
pub(crate) struct Tree {
    pub kept: Vec<Entry>,
    pub left_out: Vec<Entry>,
    /// The size of the files kept, one with several names counted once.
    pub bytes: u64,
}

/// A temporary directory to unpack in, which only its owner can read. It
/// is removed with everything in it, whatever permissions an archive
/// gave that.
#[derive(Debug)]
pub(crate) struct Workdir(tempfile::TempDir);

impl Workdir {
    pub fn new_in(parent: &Path) -> Result<Self, Error> {
        tempfile::Builder::new()
            .prefix(".sandogasa-archive-")
            // check-stand-ins: allow (a directory, not a stand-in)
            .permissions(fs::Permissions::from_mode(0o700))
            .tempdir_in(parent)
            .map(Self)
            .map_err(Error::io(format!(
                "making a directory in {}",
                parent.display()
            )))
    }

    /// A new directory in it for the files, with the permissions a new
    /// directory has, for one that is moved out and stays.
    pub fn files(&self) -> Result<PathBuf, Error> {
        let files = self.0.path().join("files");
        fs::create_dir(&files).map_err(Error::io(format!("making {}", files.display())))?;
        Ok(files)
    }
}

impl Drop for Workdir {
    fn drop(&mut self) {
        // A directory its owner may not write to keeps its files.
        let mut dirs = vec![self.0.path().to_path_buf()];
        while let Some(dir) = dirs.pop() {
            for file in fs::read_dir(&dir).into_iter().flatten().flatten() {
                if file.file_type().is_ok_and(|t| t.is_dir()) {
                    let path = file.path();
                    if let Ok(meta) = fs::symlink_metadata(&path) {
                        let _ = allow(&path, &meta, 0o700);
                    }
                    dirs.push(path);
                }
            }
        }
    }
}

/// Read what is under `root`, and take out what must not stay there:
/// symbolic links that lead outside, and pipes. An
/// error when a file in it is one outside it too.
pub(crate) fn settle(root: &Path) -> Result<Tree, Error> {
    let root = &root
        .canonicalize()
        .map_err(Error::io(format!("finding {}", root.display())))?;
    let mut entries = Vec::new();
    // Each file's names here, against how many it has in all.
    let mut names: HashMap<(u64, u64), (u64, u64)> = HashMap::new();
    let mut bytes = 0u64;
    let mut files = Vec::new();
    let mut dirs = vec![root.clone()];
    while let Some(dir) = dirs.pop() {
        let reading = || format!("reading {}", dir.display());
        for file in fs::read_dir(&dir).map_err(Error::io(reading()))? {
            let path = file.map_err(Error::io(reading()))?.path();
            let meta = fs::symlink_metadata(&path)
                .map_err(Error::io(format!("reading {}", path.display())))?;
            let mut entry = Entry::new(path.strip_prefix(root).unwrap_or(&path), kind(&meta));
            match entry.kind {
                Kind::Dir => {
                    allow(&path, &meta, 0o700)?;
                    dirs.push(path);
                }
                Kind::File => {
                    entry.size = meta.len();
                    if !names.contains_key(&(meta.dev(), meta.ino())) {
                        bytes = bytes.saturating_add(meta.len());
                    }
                    files.push((path, meta.clone()));
                }
                Kind::Symlink => {
                    let link = fs::read_link(&path);
                    entry.link =
                        Some(link.map_err(Error::io(format!("reading {}", path.display())))?);
                }
                Kind::Other => {}
            }
            if entry.kind != Kind::Dir {
                names
                    .entry((meta.dev(), meta.ino()))
                    .or_insert((0, meta.nlink()))
                    .0 += 1;
            }
            entries.push(entry);
        }
    }
    if names.values().any(|(here, all)| here != all) {
        return Err(Error::Failed {
            path: root.clone(),
            why: "it holds a hard link to a file outside it".to_string(),
        });
    }
    // Only now that each is known to be a file of the archive's own.
    for (path, meta) in files {
        allow(&path, &meta, 0o600)?;
    }
    // Judged before any is taken out, as one link can lead through
    // another.
    let (left_out, kept): (Vec<_>, Vec<_>) = entries.into_iter().partition(|e| match e.kind {
        Kind::Symlink => leads_out(root, &root.join(&e.path)),
        kind => kind == Kind::Other,
    });
    for entry in &left_out {
        let path = root.join(&entry.path);
        fs::remove_file(&path).map_err(Error::io(format!("removing {}", path.display())))?;
    }
    let mut tree = Tree {
        kept,
        left_out,
        bytes,
    };
    tree.kept.sort_by(|a, b| a.path.cmp(&b.path));
    tree.left_out.sort_by(|a, b| a.path.cmp(&b.path));
    Ok(tree)
}

fn kind(meta: &Metadata) -> Kind {
    match meta.file_type() {
        t if t.is_dir() => Kind::Dir,
        t if t.is_file() => Kind::File,
        t if t.is_symlink() => Kind::Symlink,
        _ => Kind::Other,
    }
}

/// Give the owner the permissions `needed` to read a file, or to read
/// and remove what is in a directory: an archive can take them away.
fn allow(path: &Path, meta: &Metadata, needed: u32) -> Result<(), Error> {
    let mode = meta.permissions().mode();
    if mode & needed == needed {
        return Ok(());
    }
    // check-stand-ins: allow (an unpacked file, not a stand-in)
    fs::set_permissions(path, fs::Permissions::from_mode(mode & 0o777 | needed))
        .map_err(Error::io(format!("changing {}", path.display())))
}

/// Whether the symbolic link at `path` leads outside `root` on any step
/// of its way, or could once something is put where it points.
///
/// It is walked here, not left to `canonicalize`: a link that goes above
/// `root` and back in ends inside today, and elsewhere once the directory
/// has another name.
fn leads_out(root: &Path, path: &Path) -> bool {
    let mut at = path.parent().unwrap_or(root).to_path_buf();
    let mut way = match fs::read_link(path) {
        Ok(target) => parts(&target),
        Err(_) => return true,
    };
    let mut links = 0;
    while let Some(part) = way.pop() {
        match part.as_os_str().to_str() {
            Some("/") => return true,
            Some("..") if at == *root => return true,
            Some("..") => {
                at.pop();
                continue;
            }
            _ => at.push(&part),
        }
        match fs::symlink_metadata(&at) {
            Ok(meta) if meta.is_symlink() => {
                links += 1;
                // As many as Linux follows. A circle leads nowhere, but
                // is no use to anyone either.
                let Some(target) = fs::read_link(&at).ok().filter(|_| links < 40) else {
                    return true;
                };
                at.pop();
                way.extend(parts(&target));
            }
            Ok(_) => {}
            // Nothing there: whatever is put there later, going up from
            // it could lead anywhere.
            Err(_) => return way.iter().any(|part| part.as_os_str() == ".."),
        }
    }
    false
}

/// The parts of a path, the last one first, without those that stay
/// where they are.
fn parts(path: &Path) -> Vec<PathBuf> {
    path.components()
        .rev()
        .filter(|c| *c != Component::CurDir)
        .map(|c| PathBuf::from(c.as_os_str()))
        .collect()
}

#[cfg(test)]
mod tests {
    use std::os::unix::fs::symlink;

    use super::*;

    fn paths(entries: &[Entry]) -> Vec<&str> {
        entries.iter().map(|e| e.path.to_str().unwrap()).collect()
    }

    #[test]
    fn links_out_of_the_directory_are_taken_out_of_it() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("root");
        fs::create_dir_all(root.join("sub")).unwrap();
        fs::write(root.join("file"), "x").unwrap();
        fs::write(dir.path().join("outside"), "x").unwrap();
        for (path, to) in [
            ("abs", "/etc/passwd"),
            ("dangling", "nowhere"),
            // `here` is this directory, so `here/..` is the one above,
            // though it reads as this one.
            ("here", "."),
            ("sneaky", "here/../not-there-yet"),
            ("sub/in", "../file"),
            ("sub/out", "../../outside"),
            ("sub/up", "../../not-there-yet"),
            // Out and back in, by the name the directory has today.
            ("back", "../root/file"),
            ("round", "round"),
            ("through", "abs"),
        ] {
            symlink(to, root.join(path)).unwrap();
        }
        let pipe = root.join("pipe").display().to_string();
        assert!(
            std::process::Command::new("mkfifo")
                .arg(pipe)
                .status()
                .unwrap()
                .success()
        );
        let tree = settle(&root).unwrap();
        let out = [
            "abs", "back", "pipe", "round", "sneaky", "sub/out", "sub/up", "through",
        ];
        assert_eq!(paths(&tree.left_out), out);
        assert_eq!(
            paths(&tree.kept),
            ["dangling", "file", "here", "sub", "sub/in"]
        );
        for path in out {
            assert!(fs::symlink_metadata(root.join(path)).is_err(), "{path}");
        }
        assert_eq!(tree.kept[4].link.as_deref(), Some(Path::new("../file")));
        assert_eq!((tree.kept[1].kind, tree.kept[1].size), (Kind::File, 1));
    }

    #[test]
    fn a_hard_link_to_a_file_outside_is_refused() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("root");
        fs::create_dir(&root).unwrap();
        fs::write(root.join("a"), "x").unwrap();
        fs::hard_link(root.join("a"), root.join("b")).unwrap();
        assert_eq!(paths(&settle(&root).unwrap().kept), ["a", "b"]);
        let outside = dir.path().join("outside");
        fs::hard_link(root.join("a"), &outside).unwrap();
        fs::set_permissions(&outside, fs::Permissions::from_mode(0o400)).unwrap();
        let e = settle(&root).unwrap_err();
        let mode = fs::metadata(&outside).unwrap().permissions().mode();
        assert_eq!(mode & 0o777, 0o400, "it is left as it was");
        assert!(
            e.to_string().ends_with("a hard link to a file outside it"),
            "{e}"
        );
    }

    #[test]
    fn files_nobody_may_read_can_be_read_and_removed() {
        let dir = tempfile::tempdir().unwrap();
        let shut = dir.path().join("shut");
        fs::create_dir(&shut).unwrap();
        fs::write(shut.join("file"), "x").unwrap();
        symlink("/etc", shut.join("out")).unwrap();
        let none = fs::Permissions::from_mode(0o0);
        fs::set_permissions(shut.join("file"), none.clone()).unwrap();
        fs::set_permissions(&shut, none).unwrap();
        let tree = settle(dir.path()).unwrap();
        assert_eq!(paths(&tree.kept), ["shut", "shut/file"]);
        assert_eq!(fs::read_to_string(shut.join("file")).unwrap(), "x");
        assert_eq!(paths(&tree.left_out), ["shut/out"]);
    }
}
