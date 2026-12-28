//! Changing files: renaming, new folders, the bin, copying and moving.
//!
//! Nothing here asks questions: a name that is taken becomes "name 2", the
//! way people number copies by hand.

use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};

/// The name a new folder gets before it is renamed.
pub const NEW_FOLDER: &str = "New folder";

/// Copy or move.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mode {
    Copy,
    Move,
}

/// `name` in `dir`, or the first of "name 2", "name 3", ... that is free.
/// The number goes before the extension: "photo 2.jpg".
pub fn free_name(dir: &Path, name: &str) -> PathBuf {
    let first = dir.join(name);
    if !exists(&first) {
        return first;
    }
    // A leading dot is part of the name, not an extension: ".config 2".
    let (stem, ext) = match name.rfind('.') {
        Some(i) if i > 0 => (&name[..i], &name[i..]),
        _ => (name, ""),
    };
    (2..)
        .map(|n| dir.join(format!("{stem} {n}{ext}")))
        .find(|p| !exists(p))
        .expect("some number is free")
}

/// Whether anything is at `path`, broken links included.
fn exists(path: &Path) -> bool {
    std::fs::symlink_metadata(path).is_ok()
}

/// Whether `a` and `b` are the same item (one file under two spellings,
/// on a disk where names ignore case).
fn same_item(a: &Path, b: &Path) -> bool {
    use std::os::unix::fs::MetadataExt;
    match (std::fs::symlink_metadata(a), std::fs::symlink_metadata(b)) {
        (Ok(a), Ok(b)) => (a.dev(), a.ino()) == (b.dev(), b.ino()),
        _ => false,
    }
}

/// Moves `from` to `to` only if nothing is at `to`: checked and done in one
/// step by the system, so nothing there is ever replaced. Fails with
/// `AlreadyExists` when it is taken.
fn rename_new(from: &Path, to: &Path) -> io::Result<()> {
    use std::ffi::CString;
    use std::os::unix::ffi::OsStrExt;
    let c = |p: &Path| {
        CString::new(p.as_os_str().as_bytes())
            .map_err(|_| io::Error::from(io::ErrorKind::InvalidInput))
    };
    let (from_c, to_c) = (c(from)?, c(to)?);
    #[cfg(target_os = "macos")]
    let done = unsafe { libc::renamex_np(from_c.as_ptr(), to_c.as_ptr(), libc::RENAME_EXCL) };
    #[cfg(target_os = "linux")]
    let done = unsafe {
        libc::renameat2(
            libc::AT_FDCWD,
            from_c.as_ptr(),
            libc::AT_FDCWD,
            to_c.as_ptr(),
            libc::RENAME_NOREPLACE,
        )
    };
    #[cfg(not(any(target_os = "macos", target_os = "linux")))]
    let done: libc::c_int = {
        let _ = (&from_c, &to_c);
        -2
    };
    if done == 0 {
        return Ok(());
    }
    let error = io::Error::last_os_error();
    // Disks that cannot rename exclusively (some network and FAT drives):
    // look first, then rename.
    let unsupported = done == -2
        || matches!(
            error.raw_os_error(),
            Some(libc::EINVAL | libc::ENOTSUP | libc::ENOSYS)
        );
    if !unsupported {
        return Err(error);
    }
    if exists(to) {
        return Err(io::Error::from(io::ErrorKind::AlreadyExists));
    }
    std::fs::rename(from, to)
}

/// Renames `path` to `name` in the same folder.
pub fn rename(path: &Path, name: &str) -> Result<PathBuf, String> {
    let name = name.trim();
    if name.is_empty() {
        return Err("A name cannot be empty".into());
    }
    if name.contains('/') || name == "." || name == ".." {
        return Err(format!("\u{201c}{name}\u{201d} cannot be a name"));
    }
    let dir = path.parent().ok_or("This cannot be renamed")?;
    let target = dir.join(name);
    if target == path {
        return Ok(target);
    }
    let taken = || format!("\u{201c}{name}\u{201d} already exists");
    if exists(&target) {
        // Only the same item under another case (on a disk where names
        // ignore case) may be renamed onto; anything else is another item.
        if !same_item(path, &target) {
            return Err(taken());
        }
        std::fs::rename(path, &target).map_err(|e| e.to_string())?;
        return Ok(target);
    }
    match rename_new(path, &target) {
        Ok(()) => Ok(target),
        Err(e) if e.kind() == io::ErrorKind::AlreadyExists => Err(taken()),
        Err(e) => Err(e.to_string()),
    }
}

/// Makes a new folder in `dir`, named [`NEW_FOLDER`] (or a free variant).
pub fn new_folder(dir: &Path) -> io::Result<PathBuf> {
    loop {
        let path = free_name(dir, NEW_FOLDER);
        match std::fs::create_dir(&path) {
            // Taken since it was looked at: the next.
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => continue,
            done => return done.map(|()| path),
        }
    }
}

/// How far a copy or move is, in bytes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Progress {
    pub done: u64,
    pub total: u64,
}

/// Why a transfer stopped early.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Stopped {
    Cancelled,
    Failed(String),
}

/// Copies or moves `items` into `dest`, a taken name becoming "name 2".
/// Moves within a disk are renames; across disks, a copy and then a
/// removal. `progress` hears how far it is; `cancel` stops it between
/// blocks, removing the item that was half done. Returns where the items
/// went, in order.
pub fn transfer(
    items: &[PathBuf],
    dest: &Path,
    mode: Mode,
    cancel: &AtomicBool,
    mut progress: impl FnMut(Progress),
) -> Outcome {
    let fail = |done: &Vec<(PathBuf, PathBuf)>, e: String| (done.clone(), Stopped::Failed(e));
    for item in items {
        if dest.starts_with(item) {
            return Err((
                Vec::new(),
                Stopped::Failed("A folder cannot go into itself".into()),
            ));
        }
    }
    let mut placed = Vec::new();
    // Moves that are renames take no time; only the rest is counted.
    let mut left = Vec::new();
    for item in items {
        let Some(name) = item.file_name() else {
            continue;
        };
        if mode == Mode::Move && item.parent() == Some(dest) {
            // Already here.
            placed.push((item.clone(), item.clone()));
            continue;
        }
        let name = name.to_string_lossy();
        if mode == Mode::Move {
            match move_fresh(item, dest, &name) {
                Ok(target) => {
                    placed.push((item.clone(), target));
                    continue;
                }
                // Another disk: copy, then remove.
                Err(e) if e.kind() == io::ErrorKind::CrossesDevices => {}
                Err(e) => return Err(fail(&placed, e.to_string())),
            }
        }
        left.push((item.clone(), name.into_owned()));
    }
    let mut state = Progress {
        done: 0,
        total: left.iter().map(|(item, _)| size_of(item)).sum(),
    };
    progress(state);
    for (item, name) in left {
        let target = copy_fresh(&item, dest, &name, cancel, &mut state, &mut progress)
            .map_err(|stop| (placed.clone(), stop))?;
        if mode == Mode::Move
            && let Err(e) = remove(&item)
        {
            return Err(fail(&placed, e.to_string()));
        }
        placed.push((item, target));
    }
    Ok(placed)
}

/// Moves `item` into `dir` under `name` or the first free variant of it,
/// never onto anything there.
fn move_fresh(item: &Path, dir: &Path, name: &str) -> io::Result<PathBuf> {
    loop {
        let target = free_name(dir, name);
        match rename_new(item, &target) {
            // Taken since it was looked at: the next.
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => continue,
            done => return done.map(|()| target),
        }
    }
}

/// Copies `item` into `dir` under `name` or the first free variant. Only
/// what this copy made is removed when it stops.
fn copy_fresh(
    item: &Path,
    dir: &Path,
    name: &str,
    cancel: &AtomicBool,
    state: &mut Progress,
    progress: &mut impl FnMut(Progress),
) -> Result<PathBuf, Stopped> {
    loop {
        let target = free_name(dir, name);
        let mut made = false;
        match copy(item, &target, &mut made, cancel, state, progress) {
            Ok(()) => return Ok(target),
            Err(fail) => {
                if made {
                    let _ = remove(&target);
                } else if fail.taken() {
                    continue;
                }
                return Err(fail.into());
            }
        }
    }
}

/// Items placed, from where to where; on a stop, those placed so far and
/// why it stopped.
pub type Outcome = Result<Vec<(PathBuf, PathBuf)>, (Vec<(PathBuf, PathBuf)>, Stopped)>;

/// A change Silverfish made, kept so `z` can take it back.
#[derive(Debug, Clone, PartialEq)]
pub enum Done {
    Renamed {
        from: PathBuf,
        to: PathBuf,
    },
    /// A new folder.
    Made(PathBuf),
    /// Items moved, from where to where.
    Moved(Vec<(PathBuf, PathBuf)>),
    /// Copies made.
    Copied(Vec<PathBuf>),
    /// Items sent to the bin, by where they were.
    /// Where they were, and where in the bin they went (when known).
    Binned {
        originals: Vec<PathBuf>,
        binned: Vec<PathBuf>,
    },
}

/// Takes `done` back. Nothing is deleted for good: copies and a new folder
/// that has gained contents go to the bin. Blocking. Says what was done,
/// and the item to put the cursor on.
pub fn undo(done: Done, home: &Path) -> Result<(String, Option<PathBuf>), String> {
    let taken = |path: &Path| {
        format!(
            "Could not undo: {} is there again",
            path.file_name().unwrap_or_default().to_string_lossy()
        )
    };
    match done {
        Done::Renamed { from, to } => {
            if exists(&from) {
                // Only a change of case: the same item.
                if !same_item(&from, &to) {
                    return Err(taken(&from));
                }
                std::fs::rename(&to, &from).map_err(|e| e.to_string())?;
            } else {
                rename_new(&to, &from).map_err(|e| match e.kind() {
                    io::ErrorKind::AlreadyExists => taken(&from),
                    _ => e.to_string(),
                })?;
            }
            Ok(("Name put back".into(), Some(from)))
        }
        Done::Made(folder) => {
            // Empty, it simply goes; with something in it, to the bin.
            if std::fs::remove_dir(&folder).is_err() && exists(&folder) {
                crate::bin::to_bin(std::slice::from_ref(&folder), home)?;
                return Ok(("Moved the new folder to the bin".into(), None));
            }
            Ok(("Removed the new folder".into(), None))
        }
        Done::Moved(pairs) => {
            let mut back = Vec::new();
            for (from, to) in pairs.into_iter().filter(|(from, to)| from != to) {
                match rename_new(&to, &from) {
                    Ok(()) => {}
                    Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {
                        return Err(taken(&from));
                    }
                    // It went to another disk: copy it back, then remove.
                    Err(e) if e.kind() == io::ErrorKind::CrossesDevices => {
                        let mut state = Progress::default();
                        let mut made = false;
                        let copied = copy(
                            &to,
                            &from,
                            &mut made,
                            &AtomicBool::new(false),
                            &mut state,
                            &mut |_| {},
                        );
                        if let Err(fail) = copied {
                            // Only what this made goes; something already
                            // there stays.
                            if made {
                                let _ = remove(&from);
                            }
                            return Err(if fail.taken() {
                                taken(&from)
                            } else {
                                Stopped::from(fail).to_string()
                            });
                        }
                        remove(&to).map_err(|e| e.to_string())?;
                    }
                    Err(e) => return Err(e.to_string()),
                }
                back.push(from);
            }
            Ok((
                format!("Moved back {}", items(back.len())),
                back.into_iter().next(),
            ))
        }
        Done::Copied(copies) => {
            let present: Vec<PathBuf> = copies.into_iter().filter(|c| exists(c)).collect();
            crate::bin::to_bin(&present, home)?;
            Ok((
                format!(
                    "Moved the {} to the bin",
                    if present.len() == 1 {
                        "copy".to_owned()
                    } else {
                        format!("{} copies", present.len())
                    }
                ),
                None,
            ))
        }
        Done::Binned { originals, binned } => {
            // Where each went in the bin: as noted when binning, else from
            // the bin's own records.
            let binned: Vec<PathBuf> = if binned.is_empty() {
                crate::bin::origins(home)
                    .into_iter()
                    .filter(|(_, original)| originals.contains(original))
                    .map(|(binned, _)| binned)
                    .collect()
            } else {
                binned.into_iter().filter(|b| exists(b)).collect()
            };
            if binned.is_empty() {
                return Err("Could not undo: not found in the bin".into());
            }
            let placed = crate::bin::put_back(&binned, home)?;
            Ok((
                format!("Put back {}", items(placed.len())),
                placed.into_iter().next(),
            ))
        }
    }
}

fn items(n: usize) -> String {
    if n == 1 {
        "1 item".into()
    } else {
        format!("{n} items")
    }
}

/// Bytes in `path`, through folders; links count as nothing.
fn size_of(path: &Path) -> u64 {
    let Ok(meta) = std::fs::symlink_metadata(path) else {
        return 0;
    };
    if meta.is_dir() {
        std::fs::read_dir(path)
            .into_iter()
            .flatten()
            .filter_map(|e| e.ok())
            .map(|e| size_of(&e.path()))
            .sum()
    } else if meta.is_file() {
        meta.len()
    } else {
        0
    }
}

/// Why copying one item stopped.
enum CopyFail {
    Cancelled,
    Io(PathBuf, io::Error),
}

impl CopyFail {
    /// Whether the name to copy to was taken.
    fn taken(&self) -> bool {
        matches!(self, CopyFail::Io(_, e) if e.kind() == io::ErrorKind::AlreadyExists)
    }
}

impl From<CopyFail> for Stopped {
    fn from(fail: CopyFail) -> Self {
        match fail {
            CopyFail::Cancelled => Stopped::Cancelled,
            CopyFail::Io(path, e) => Stopped::Failed(format!("{}: {e}", path.display())),
        }
    }
}

impl std::fmt::Display for Stopped {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Stopped::Cancelled => f.write_str("stopped"),
            Stopped::Failed(e) => f.write_str(e),
        }
    }
}

/// Copies `from` to `to`, which must not exist: everything is made new,
/// nothing is written over. `made` turns true once `to` is made, so a
/// caller knows whether there is anything of its own to clean up.
/// Files that are neither files, folders nor links (pipes, sockets,
/// devices) are refused: reading them could wait forever.
fn copy(
    from: &Path,
    to: &Path,
    made: &mut bool,
    cancel: &AtomicBool,
    state: &mut Progress,
    progress: &mut impl FnMut(Progress),
) -> Result<(), CopyFail> {
    let failed = |e: io::Error| CopyFail::Io(from.to_path_buf(), e);
    if cancel.load(Ordering::Relaxed) {
        return Err(CopyFail::Cancelled);
    }
    let meta = std::fs::symlink_metadata(from).map_err(failed)?;
    let kind = meta.file_type();
    if kind.is_symlink() {
        let target = std::fs::read_link(from).map_err(failed)?;
        std::os::unix::fs::symlink(target, to).map_err(failed)?;
        *made = true;
    } else if kind.is_dir() {
        std::fs::create_dir(to).map_err(failed)?;
        *made = true;
        for entry in std::fs::read_dir(from).map_err(failed)? {
            let entry = entry.map_err(failed)?;
            let mut inner = false;
            copy(
                &entry.path(),
                &to.join(entry.file_name()),
                &mut inner,
                cancel,
                state,
                progress,
            )?;
        }
        std::fs::set_permissions(to, meta.permissions()).map_err(failed)?;
    } else if kind.is_file() {
        let mut reader = std::fs::File::open(from).map_err(failed)?;
        let mut writer = std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(to)
            .map_err(failed)?;
        *made = true;
        let mut buffer = vec![0; 1 << 20];
        loop {
            if cancel.load(Ordering::Relaxed) {
                return Err(CopyFail::Cancelled);
            }
            let n = reader.read(&mut buffer).map_err(failed)?;
            if n == 0 {
                break;
            }
            writer.write_all(&buffer[..n]).map_err(failed)?;
            state.done += n as u64;
            progress(*state);
        }
        writer.flush().map_err(failed)?;
        std::fs::set_permissions(to, meta.permissions()).map_err(failed)?;
        if let Ok(modified) = meta.modified() {
            let _ = writer.set_modified(modified);
        }
    } else {
        return Err(failed(io::Error::other(
            "a special file (a pipe, socket or device), which cannot be copied",
        )));
    }
    Ok(())
}

fn remove(path: &Path) -> io::Result<()> {
    match std::fs::symlink_metadata(path) {
        Ok(meta) if meta.is_dir() => std::fs::remove_dir_all(path),
        Ok(_) => std::fs::remove_file(path),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(e),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn read(path: &Path) -> String {
        std::fs::read_to_string(path).unwrap()
    }

    #[test]
    fn taken_names_are_numbered() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        assert_eq!(free_name(root, "photo.jpg"), root.join("photo.jpg"));
        std::fs::write(root.join("photo.jpg"), "").unwrap();
        std::fs::write(root.join("photo 2.jpg"), "").unwrap();
        assert_eq!(free_name(root, "photo.jpg"), root.join("photo 3.jpg"));
        std::fs::write(root.join(".config"), "").unwrap();
        assert_eq!(free_name(root, ".config"), root.join(".config 2"));
        std::fs::create_dir(root.join(NEW_FOLDER)).unwrap();
        assert_eq!(new_folder(root).unwrap(), root.join("New folder 2"));
    }

    #[test]
    fn renaming_refuses_taken_and_bad_names() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        std::fs::write(root.join("a.txt"), "a").unwrap();
        std::fs::write(root.join("b.txt"), "b").unwrap();
        assert!(
            rename(&root.join("a.txt"), "b.txt")
                .unwrap_err()
                .contains("exists")
        );
        assert!(rename(&root.join("a.txt"), "x/y").is_err());
        assert!(rename(&root.join("a.txt"), "  ").is_err());
        let renamed = rename(&root.join("a.txt"), " c.txt ").unwrap();
        assert_eq!(renamed, root.join("c.txt"));
        assert_eq!(read(&renamed), "a");
        // A change of case only.
        let renamed = rename(&renamed, "C.txt").unwrap();
        assert_eq!(renamed, root.join("C.txt"));
    }

    #[test]
    fn copying_folders_numbers_clashes_and_counts_bytes() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        std::fs::create_dir_all(root.join("src/deep")).unwrap();
        std::fs::write(root.join("src/one"), "12345").unwrap();
        std::fs::write(root.join("src/deep/two"), "678").unwrap();
        std::os::unix::fs::symlink("one", root.join("src/link")).unwrap();
        std::fs::create_dir(root.join("dest")).unwrap();
        std::fs::create_dir(root.join("dest/src")).unwrap();

        let mut last = Progress::default();
        let placed = transfer(
            &[root.join("src")],
            &root.join("dest"),
            Mode::Copy,
            &AtomicBool::new(false),
            |p| last = p,
        )
        .unwrap();
        assert_eq!(placed, [(root.join("src"), root.join("dest/src 2"))]);
        assert_eq!(last, Progress { done: 8, total: 8 });
        assert_eq!(read(&root.join("dest/src 2/deep/two")), "678");
        assert_eq!(
            std::fs::read_link(root.join("dest/src 2/link")).unwrap(),
            PathBuf::from("one")
        );
        // The original stays.
        assert!(root.join("src/one").exists());
    }

    #[test]
    fn moving_renames_and_refuses_moving_into_itself() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        std::fs::create_dir_all(root.join("a/inner")).unwrap();
        std::fs::write(root.join("file"), "x").unwrap();
        let placed = transfer(
            &[root.join("file")],
            &root.join("a"),
            Mode::Move,
            &AtomicBool::new(false),
            |_| {},
        )
        .unwrap();
        assert_eq!(placed, [(root.join("file"), root.join("a/file"))]);
        assert!(!root.join("file").exists());
        let (_, stopped) = transfer(
            &[root.join("a")],
            &root.join("a/inner"),
            Mode::Move,
            &AtomicBool::new(false),
            |_| {},
        )
        .unwrap_err();
        assert!(matches!(stopped, Stopped::Failed(_)));
        assert!(root.join("a/inner").exists());
    }

    #[test]
    fn a_cancelled_copy_leaves_nothing_half_done() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        std::fs::write(root.join("big"), vec![1u8; 3 << 20]).unwrap();
        std::fs::create_dir(root.join("dest")).unwrap();
        let cancel = AtomicBool::new(false);
        let (placed, stopped) = transfer(
            &[root.join("big")],
            &root.join("dest"),
            Mode::Copy,
            &cancel,
            |p| {
                if p.done > 0 {
                    cancel.store(true, Ordering::Relaxed);
                }
            },
        )
        .unwrap_err();
        assert!(placed.is_empty());
        assert_eq!(stopped, Stopped::Cancelled);
        assert!(!root.join("dest/big").exists());
    }

    #[test]
    fn undo_takes_back_renames_moves_and_new_folders() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let home = root.join("home");
        std::fs::create_dir_all(root.join("a")).unwrap();
        std::fs::write(root.join("file"), "x").unwrap();

        let renamed = rename(&root.join("file"), "other").unwrap();
        let (_, select) = undo(
            Done::Renamed {
                from: root.join("file"),
                to: renamed,
            },
            &home,
        )
        .unwrap();
        assert_eq!(select, Some(root.join("file")));
        assert!(root.join("file").exists() && !root.join("other").exists());

        let moved = transfer(
            &[root.join("file")],
            &root.join("a"),
            Mode::Move,
            &AtomicBool::new(false),
            |_| {},
        )
        .unwrap();
        undo(Done::Moved(moved), &home).unwrap();
        assert!(root.join("file").exists() && !root.join("a/file").exists());

        // Something new where it was: the undo says so and changes nothing.
        let moved = transfer(
            &[root.join("file")],
            &root.join("a"),
            Mode::Move,
            &AtomicBool::new(false),
            |_| {},
        )
        .unwrap();
        std::fs::write(root.join("file"), "new").unwrap();
        assert!(undo(Done::Moved(moved), &home).is_err());
        assert_eq!(read(&root.join("a/file")), "x");

        let made = new_folder(root).unwrap();
        undo(Done::Made(made.clone()), &home).unwrap();
        assert!(!made.exists());
    }

    #[test]
    fn renames_never_replace_another_item() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        std::fs::write(root.join("notes.txt"), "a").unwrap();
        std::fs::write(root.join("other.txt"), "b").unwrap();
        assert!(rename(&root.join("notes.txt"), "other.txt").is_err());
        assert_eq!(read(&root.join("other.txt")), "b");
        // A change of case only: allowed, and taken back by undo.
        let renamed = rename(&root.join("notes.txt"), "NOTES.txt").unwrap();
        assert_eq!(read(&renamed), "a");
        undo(
            Done::Renamed {
                from: root.join("notes.txt"),
                to: renamed,
            },
            root,
        )
        .unwrap();
        let names: Vec<String> = std::fs::read_dir(root)
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        assert!(names.contains(&"notes.txt".to_owned()), "{names:?}");
    }

    #[test]
    fn copies_never_write_over_what_is_there() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        std::fs::create_dir(root.join("dest")).unwrap();
        std::fs::write(root.join("dest/a"), "keep").unwrap();
        // Something appears at the name between choosing it and copying.
        let mut made = false;
        let mut state = Progress::default();
        std::fs::write(root.join("a"), "new").unwrap();
        let result = copy(
            &root.join("a"),
            &root.join("dest/a"),
            &mut made,
            &AtomicBool::new(false),
            &mut state,
            &mut |_| {},
        );
        assert!(result.is_err_and(|f| f.taken()));
        assert!(!made);
        assert_eq!(read(&root.join("dest/a")), "keep");
        // copy_fresh takes the next free name instead.
        let target = copy_fresh(
            &root.join("a"),
            &root.join("dest"),
            "a",
            &AtomicBool::new(false),
            &mut state,
            &mut |_| {},
        )
        .unwrap();
        assert_eq!(target, root.join("dest/a 2"));
        assert_eq!(read(&root.join("dest/a")), "keep");
    }

    #[test]
    fn special_files_are_refused_not_waited_on() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let fifo = root.join("pipe");
        let c = std::ffi::CString::new(fifo.to_string_lossy().as_bytes()).unwrap();
        assert_eq!(unsafe { libc::mkfifo(c.as_ptr(), 0o644) }, 0);
        std::fs::create_dir(root.join("dest")).unwrap();
        let result = transfer(
            std::slice::from_ref(&fifo),
            &root.join("dest"),
            Mode::Copy,
            &AtomicBool::new(false),
            |_| {},
        );
        assert!(result.is_err());
        assert!(!root.join("dest/pipe").exists());
    }
}
