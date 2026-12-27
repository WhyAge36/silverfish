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
    // Only a change of case may land on the same file (on macOS's disks
    // names ignore case); anything else there is another item.
    let same_file = path
        .file_name()
        .is_some_and(|old| old.to_string_lossy().to_lowercase() == name.to_lowercase());
    if exists(&target) && !same_file {
        return Err(format!("\u{201c}{name}\u{201d} already exists"));
    }
    std::fs::rename(path, &target).map_err(|e| e.to_string())?;
    Ok(target)
}

/// Makes a new folder in `dir`, named [`NEW_FOLDER`] (or a free variant).
pub fn new_folder(dir: &Path) -> io::Result<PathBuf> {
    let path = free_name(dir, NEW_FOLDER);
    std::fs::create_dir(&path)?;
    Ok(path)
}

/// Moves `paths` to the system's bin.
pub fn to_bin(paths: &[PathBuf]) -> Result<(), String> {
    #[cfg(target_os = "macos")]
    {
        use trash::macos::{DeleteMethod, TrashContextExtMacos};
        // Through the file manager API rather than Finder: no prompt to let
        // Silverfish control Finder, and no sound.
        let mut bin = trash::TrashContext::default();
        bin.set_delete_method(DeleteMethod::NsFileManager);
        bin.delete_all(paths).map_err(|e| e.to_string())
    }
    #[cfg(not(target_os = "macos"))]
    {
        trash::delete_all(paths).map_err(|e| e.to_string())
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
) -> Result<Vec<PathBuf>, (Vec<PathBuf>, Stopped)> {
    let fail = |done: &Vec<PathBuf>, e: String| (done.clone(), Stopped::Failed(e));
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
            placed.push(item.clone());
            continue;
        }
        let target = free_name(dest, &name.to_string_lossy());
        if mode == Mode::Move {
            match std::fs::rename(item, &target) {
                Ok(()) => {
                    placed.push(target);
                    continue;
                }
                // Another disk: copy, then remove.
                Err(e) if e.kind() == io::ErrorKind::CrossesDevices => {}
                Err(e) => return Err(fail(&placed, e.to_string())),
            }
        }
        left.push((item.clone(), target));
    }
    let mut state = Progress {
        done: 0,
        total: left.iter().map(|(item, _)| size_of(item)).sum(),
    };
    progress(state);
    for (item, target) in left {
        match copy(&item, &target, cancel, &mut state, &mut progress) {
            Ok(()) => {}
            Err(stop) => {
                let _ = remove(&target);
                return Err((placed, stop));
            }
        }
        if mode == Mode::Move
            && let Err(e) = remove(&item)
        {
            return Err(fail(&placed, e.to_string()));
        }
        placed.push(target);
    }
    Ok(placed)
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

fn copy(
    from: &Path,
    to: &Path,
    cancel: &AtomicBool,
    state: &mut Progress,
    progress: &mut impl FnMut(Progress),
) -> Result<(), Stopped> {
    let failed = |e: io::Error| Stopped::Failed(format!("{}: {e}", from.display()));
    if cancel.load(Ordering::Relaxed) {
        return Err(Stopped::Cancelled);
    }
    let meta = std::fs::symlink_metadata(from).map_err(failed)?;
    if meta.file_type().is_symlink() {
        let target = std::fs::read_link(from).map_err(failed)?;
        std::os::unix::fs::symlink(target, to).map_err(failed)?;
    } else if meta.is_dir() {
        std::fs::create_dir(to).map_err(failed)?;
        for entry in std::fs::read_dir(from).map_err(failed)? {
            let entry = entry.map_err(failed)?;
            copy(
                &entry.path(),
                &to.join(entry.file_name()),
                cancel,
                state,
                progress,
            )?;
        }
        std::fs::set_permissions(to, meta.permissions()).map_err(failed)?;
    } else {
        let mut reader = std::fs::File::open(from).map_err(failed)?;
        let mut writer = std::fs::File::create(to).map_err(failed)?;
        let mut buffer = vec![0; 1 << 20];
        loop {
            if cancel.load(Ordering::Relaxed) {
                return Err(Stopped::Cancelled);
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
    }
    Ok(())
}

/// Removes `path`, through folders, without following links.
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
        assert_eq!(placed, [root.join("dest/src 2")]);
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
        assert_eq!(placed, [root.join("a/file")]);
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
}
