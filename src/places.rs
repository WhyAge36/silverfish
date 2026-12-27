//! The sidebar's places: favourites from the config, then drives and the
//! bin.

use std::path::{Path, PathBuf};

use crate::fs::expand;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PlaceKind {
    Home,
    Folder,
    Drive,
    Bin,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Place {
    pub name: String,
    pub path: PathBuf,
    pub kind: PlaceKind,
}

/// The favourites, each `~/...` or an absolute path; missing folders are
/// left out. The home folder is named after its owner, as in the sketch.
pub fn favourites(paths: &[String], home: &Path) -> Vec<Place> {
    paths
        .iter()
        .map(|p| expand(p, home))
        .filter(|p| p.is_dir())
        .map(|path| {
            let kind = if path == home {
                PlaceKind::Home
            } else {
                PlaceKind::Folder
            };
            Place {
                name: name_of(&path),
                path,
                kind,
            }
        })
        .collect()
}

/// The favourites when the config names none.
pub fn default_favourites() -> Vec<String> {
    ["~", "~/Desktop", "~/Documents", "~/Downloads"]
        .map(String::from)
        .to_vec()
}

/// Drives, then the bin.
pub fn locations(home: &Path) -> Vec<Place> {
    let mut places = drives();
    places.push(Place {
        name: "Bin".into(),
        path: bin(home),
        kind: PlaceKind::Bin,
    });
    places
}

/// Where the bin's items are.
pub fn bin(home: &Path) -> PathBuf {
    if cfg!(target_os = "macos") {
        home.join(".Trash")
    } else {
        std::env::var_os("XDG_DATA_HOME")
            .filter(|v| !v.is_empty())
            .map(PathBuf::from)
            .unwrap_or_else(|| home.join(".local/share"))
            .join("Trash/files")
    }
}

fn name_of(path: &Path) -> String {
    path.file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| path.to_string_lossy().into_owned())
}

/// The startup disk and mounted drives. On macOS they are all in
/// `/Volumes`, the startup disk as a link to `/`.
#[cfg(target_os = "macos")]
fn drives() -> Vec<Place> {
    let mut drives: Vec<Place> = std::fs::read_dir("/Volumes")
        .into_iter()
        .flatten()
        .filter_map(|item| item.ok())
        .filter(|item| !item.file_name().to_string_lossy().starts_with('.'))
        .filter(|item| browsable(&item.path()))
        .map(|item| {
            let path = item.path();
            // The startup disk: show it at `/`, not inside /Volumes.
            let path = match std::fs::canonicalize(&path) {
                Ok(target) if target == Path::new("/") => target,
                _ => path,
            };
            Place {
                name: item.file_name().to_string_lossy().into_owned(),
                path,
                kind: PlaceKind::Drive,
            }
        })
        .collect();
    // The startup disk first, then by name.
    drives.sort_by(|a, b| {
        (b.path == Path::new("/"))
            .cmp(&(a.path == Path::new("/")))
            .then_with(|| crate::fs::natural(&a.name, &b.name))
    });
    drives
}

/// Whether a mounted volume is meant to be seen: macOS marks the ones it
/// keeps to itself (Recovery, Preboot) "do not browse", and Finder hides
/// them.
#[cfg(target_os = "macos")]
fn browsable(path: &Path) -> bool {
    use std::os::unix::ffi::OsStrExt;
    let Ok(c_path) = std::ffi::CString::new(path.as_os_str().as_bytes()) else {
        return false;
    };
    let mut info = std::mem::MaybeUninit::<libc::statfs>::uninit();
    // SAFETY: `c_path` is a valid C string and `info` has room for the
    // result, which is only read when statfs succeeds.
    let ok = unsafe { libc::statfs(c_path.as_ptr(), info.as_mut_ptr()) } == 0;
    // SAFETY: statfs filled it in.
    ok && unsafe { info.assume_init() }.f_flags & libc::MNT_DONTBROWSE as u32 == 0
}

/// `/`, then drives mounted for the user by udisks (`/run/media/<user>`) or
/// older setups (`/media/<user>`).
#[cfg(not(target_os = "macos"))]
fn drives() -> Vec<Place> {
    let mut drives = vec![Place {
        name: "Computer".into(),
        path: PathBuf::from("/"),
        kind: PlaceKind::Drive,
    }];
    let user = std::env::var("USER").unwrap_or_default();
    for base in ["/run/media", "/media"] {
        let mut found: Vec<Place> = std::fs::read_dir(Path::new(base).join(&user))
            .into_iter()
            .flatten()
            .filter_map(|item| item.ok())
            .map(|item| Place {
                name: item.file_name().to_string_lossy().into_owned(),
                path: item.path(),
                kind: PlaceKind::Drive,
            })
            .collect();
        found.sort_by(|a, b| crate::fs::natural(&a.name, &b.name));
        drives.extend(found);
    }
    drives
}

impl Place {
    /// A drive that can be ejected: any but the startup disk.
    pub fn removable(&self) -> bool {
        self.kind == PlaceKind::Drive && self.path != Path::new("/")
    }
}

/// The folder drives appear in when mounted, to watch.
pub fn drives_folder() -> PathBuf {
    if cfg!(target_os = "macos") {
        PathBuf::from("/Volumes")
    } else {
        Path::new("/run/media").join(std::env::var("USER").unwrap_or_default())
    }
}

/// Ejects the drive at `path` (unmounts it, and powers it off where the
/// system can). Blocking.
pub fn eject(path: &Path) -> Result<(), String> {
    let run = |program: &str, args: &[&std::ffi::OsStr]| {
        let out = std::process::Command::new(program)
            .args(args)
            .stdin(std::process::Stdio::null())
            .output()
            .map_err(|e| format!("{program}: {e}"))?;
        if out.status.success() {
            Ok(())
        } else {
            let said = String::from_utf8_lossy(&out.stderr).trim().to_owned();
            Err(if said.is_empty() {
                format!("{program} failed")
            } else {
                said
            })
        }
    };
    if cfg!(target_os = "macos") {
        run("diskutil", &["eject".as_ref(), path.as_os_str()])
    } else {
        run(
            "gio",
            &["mount".as_ref(), "--eject".as_ref(), path.as_os_str()],
        )
        .or_else(|_| run("umount", &[path.as_os_str()]))
    }
}

/// The place `folder` is in: the one with the longest path that contains
/// it, so `~/Documents/Example` belongs to Documents, not home.
pub fn containing<'a>(
    places: impl IntoIterator<Item = &'a Place>,
    folder: &Path,
) -> Option<&'a Place> {
    places
        .into_iter()
        .filter(|p| folder.starts_with(&p.path))
        .max_by_key(|p| p.path.components().count())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn favourites_skip_missing_folders_and_name_home_after_its_owner() {
        let dir = tempfile::tempdir().unwrap();
        let home = dir.path().join("buggy");
        std::fs::create_dir_all(home.join("Documents")).unwrap();
        let places = favourites(&["~".into(), "~/Documents".into(), "~/Nope".into()], &home);
        let names: Vec<&str> = places.iter().map(|p| p.name.as_str()).collect();
        assert_eq!(names, ["buggy", "Documents"]);
        assert_eq!(places[0].kind, PlaceKind::Home);
    }

    #[test]
    fn the_deepest_place_contains_a_folder() {
        let place = |path: &str| Place {
            name: path.into(),
            path: path.into(),
            kind: PlaceKind::Folder,
        };
        let places = [place("/"), place("/home/me"), place("/home/me/Documents")];
        let found = |folder: &str| containing(&places, Path::new(folder)).map(|p| p.name.as_str());
        assert_eq!(
            found("/home/me/Documents/Example"),
            Some("/home/me/Documents")
        );
        assert_eq!(found("/home/me/Docs"), Some("/home/me"));
        assert_eq!(found("/etc"), Some("/"));
    }
}
