//! The system's bin: moving items there, and putting them back.
//!
//! On Linux the bin keeps where each item came from (the freedesktop
//! trash). On macOS only Finder does, and asking Finder needs permission
//! to control it; so Silverfish bins through the file manager API and keeps
//! its own note of where things came from, in its state folder.

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use crate::ops::free_name;

/// Where Silverfish notes the origins of what it binned: one
/// `binned<TAB>original` line each.
fn notes_path(home: &Path) -> PathBuf {
    std::env::var_os("XDG_STATE_HOME")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(|| home.join(".local/state"))
        .join("silverfish")
        .join("bin")
}

/// The notes whose items are still in the bin.
fn read_notes(home: &Path) -> Vec<(PathBuf, PathBuf)> {
    let Ok(text) = std::fs::read_to_string(notes_path(home)) else {
        return Vec::new();
    };
    text.lines()
        .filter_map(|line| line.split_once('\t'))
        .map(|(binned, original)| (PathBuf::from(binned), PathBuf::from(original)))
        .filter(|(binned, _)| std::fs::symlink_metadata(binned).is_ok())
        .collect()
}

fn write_notes(home: &Path, notes: &[(PathBuf, PathBuf)]) -> std::io::Result<()> {
    let path = notes_path(home);
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let mut text = String::new();
    for (binned, original) in notes {
        let (b, o) = (binned.to_string_lossy(), original.to_string_lossy());
        // A tab or line break in a name would break the line; such items
        // simply cannot be put back from Silverfish.
        if [&b, &o].iter().any(|s| s.contains(['\t', '\n'])) {
            continue;
        }
        text.push_str(&format!("{b}\t{o}\n"));
    }
    // Written whole beside it, then put in its place: never half written.
    let fresh = path.with_extension("new");
    std::fs::write(&fresh, text)?;
    std::fs::rename(fresh, path)
}

/// Notes that `binned` came from `original`.
fn note(home: &Path, moved: Vec<(PathBuf, PathBuf)>) {
    let mut notes = read_notes(home);
    // A name in the bin used before (the bin emptied since) is this item's
    // now.
    notes.retain(|(binned, _)| !moved.iter().any(|(new, _)| new == binned));
    notes.extend(moved);
    if let Err(e) = write_notes(home, &notes) {
        eprintln!("silverfish: noting the bin: {e}");
    }
}

/// Moves `paths` to the bin. Says where in the bin each went, when the
/// system tells (macOS); on Linux, nothing.
pub fn to_bin(paths: &[PathBuf], home: &Path) -> Result<Vec<PathBuf>, String> {
    #[cfg(target_os = "macos")]
    {
        use objc2_foundation::{NSFileManager, NSString, NSURL};
        let manager = NSFileManager::defaultManager();
        let mut moved = Vec::new();
        let mut failed = None;
        for path in paths {
            let url = NSURL::fileURLWithPath(&NSString::from_str(&path.to_string_lossy()));
            let mut binned = None;
            match manager.trashItemAtURL_resultingItemURL_error(&url, Some(&mut binned)) {
                Ok(()) => {
                    if let Some(binned) = binned.and_then(|url| url.path()) {
                        moved.push((PathBuf::from(binned.to_string()), path.clone()));
                    }
                }
                Err(e) => {
                    failed = Some(e.localizedDescription().to_string());
                    break;
                }
            }
        }
        let binned = moved.iter().map(|(binned, _)| binned.clone()).collect();
        note(home, moved);
        failed.map_or(Ok(binned), Err)
    }
    #[cfg(not(target_os = "macos"))]
    {
        let _ = home;
        trash::delete_all(paths)
            .map(|()| Vec::new())
            .map_err(|e| e.to_string())
    }
}

/// Where each item in the bin came from, as far as is known.
pub fn origins(home: &Path) -> HashMap<PathBuf, PathBuf> {
    // Linux adds what its own bin knows.
    #[cfg_attr(target_os = "macos", allow(unused_mut))]
    let mut origins: HashMap<PathBuf, PathBuf> = read_notes(home).into_iter().collect();
    #[cfg(not(target_os = "macos"))]
    if let Ok(items) = trash::os_limited::list() {
        for item in items {
            if let Some(binned) = binned_path(&item) {
                origins.insert(binned, item.original_path());
            }
        }
    }
    origins
}

/// Where a freedesktop trash item's file is: `Trash/files/<name>` beside
/// its `Trash/info/<name>.trashinfo`.
#[cfg(not(target_os = "macos"))]
fn binned_path(item: &trash::TrashItem) -> Option<PathBuf> {
    let info = Path::new(&item.id);
    let name = info.file_stem()?;
    Some(info.parent()?.parent()?.join("files").join(name))
}

/// Puts `items` (paths in the bin) back where they came from, a taken
/// name becoming "name 2". Returns where they went; items of unknown origin
/// stay and are named in the error.
pub fn put_back(items: &[PathBuf], home: &Path) -> Result<Vec<PathBuf>, String> {
    let mut notes = read_notes(home);
    let mut placed = Vec::new();
    let mut unknown = Vec::new();
    for item in items {
        let name = item
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default();
        if let Some(i) = notes.iter().position(|(binned, _)| binned == item) {
            let (_, original) = notes.remove(i);
            let dir = original.parent().unwrap_or(Path::new("/")).to_path_buf();
            std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
            let original_name = original
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or(name);
            let target = free_name(&dir, &original_name);
            std::fs::rename(item, &target).map_err(|e| e.to_string())?;
            placed.push(target);
            continue;
        }
        #[cfg(not(target_os = "macos"))]
        if let Some(found) = trash::os_limited::list().ok().and_then(|items| {
            items
                .into_iter()
                .find(|i| binned_path(i).as_deref() == Some(item.as_path()))
        }) {
            let original = found.original_path();
            trash::os_limited::restore_all([found]).map_err(|e| match e {
                trash::Error::RestoreCollision { .. } => {
                    format!("Something is already at {}", original.display())
                }
                e => e.to_string(),
            })?;
            placed.push(original);
            continue;
        }
        unknown.push(name);
    }
    if let Err(e) = write_notes(home, &notes) {
        eprintln!("silverfish: noting the bin: {e}");
    }
    match unknown.as_slice() {
        [] => Ok(placed),
        [one] => Err(format!(
            "Where \u{201c}{one}\u{201d} came from is not known; move it by hand"
        )),
        many => Err(format!(
            "Where {} items came from is not known; move them by hand",
            many.len()
        )),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn noted_items_go_back_where_they_were() {
        let dir = tempfile::tempdir().unwrap();
        let home = dir.path().join("home");
        let bin = home.join(".Trash");
        std::fs::create_dir_all(&bin).unwrap();
        std::fs::create_dir_all(home.join("Documents")).unwrap();
        // As if binned: the bin renamed it, as macOS does for clashes.
        std::fs::write(bin.join("notes 10.31.02.md"), "hi").unwrap();
        std::fs::write(bin.join("stray"), "").unwrap();
        // XDG_STATE_HOME is not set in tests run by cargo; the notes go
        // under the fake home.
        note(
            &home,
            vec![(
                bin.join("notes 10.31.02.md"),
                home.join("Documents/Old/notes.md"),
            )],
        );
        assert_eq!(
            origins(&home).get(&bin.join("notes 10.31.02.md")),
            Some(&home.join("Documents/Old/notes.md"))
        );
        let placed = put_back(&[bin.join("notes 10.31.02.md")], &home).unwrap();
        // Its folder was gone, and is made again.
        assert_eq!(placed, [home.join("Documents/Old/notes.md")]);
        assert!(origins(&home).is_empty());
        let err = put_back(&[bin.join("stray")], &home).unwrap_err();
        assert!(err.contains("stray"));
    }
}
