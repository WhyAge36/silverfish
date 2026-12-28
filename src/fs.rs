//! Reading folders: what is in them, sorted the way people expect.

use std::cmp::Ordering;
use std::io;
use std::path::{Path, PathBuf};
use std::time::SystemTime;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Folder,
    File,
    /// A link whose target is gone.
    Broken,
}

/// One item in a folder.
#[derive(Debug, Clone, PartialEq)]
pub struct Entry {
    pub name: String,
    pub path: PathBuf,
    /// Of the link's target, for links.
    pub kind: Kind,
    pub link: bool,
    /// Starts with a dot, or (on macOS) is marked hidden, like `~/Library`.
    pub hidden: bool,
    pub size: u64,
    pub modified: Option<SystemTime>,
    pub created: Option<SystemTime>,
    /// Unix permission bits (`0o755`).
    pub mode: u32,
}

impl Entry {
    pub fn is_folder(&self) -> bool {
        self.kind == Kind::Folder
    }

    /// The item at `path`.
    pub fn at(path: PathBuf) -> io::Result<Self> {
        let name = path
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_else(|| path.to_string_lossy().into_owned());
        let own = std::fs::symlink_metadata(&path)?;
        let link = own.file_type().is_symlink();
        let target = if link {
            std::fs::metadata(&path).ok()
        } else {
            Some(own.clone())
        };
        let kind = match &target {
            Some(m) if m.is_dir() => Kind::Folder,
            Some(_) => Kind::File,
            None => Kind::Broken,
        };
        let meta = target.as_ref().unwrap_or(&own);
        Ok(Self {
            hidden: name.starts_with('.') || marked_hidden(&own),
            size: if kind == Kind::File { meta.len() } else { 0 },
            modified: meta.modified().ok(),
            created: meta.created().ok(),
            mode: {
                use std::os::unix::fs::PermissionsExt;
                meta.permissions().mode() & 0o7777
            },
            name,
            path,
            kind,
            link,
        })
    }
}

#[cfg(target_os = "macos")]
pub fn marked_hidden(meta: &std::fs::Metadata) -> bool {
    use std::os::macos::fs::MetadataExt;
    const UF_HIDDEN: u32 = 0x8000;
    meta.st_flags() & UF_HIDDEN != 0
}

#[cfg(not(target_os = "macos"))]
pub fn marked_hidden(_meta: &std::fs::Metadata) -> bool {
    false
}

/// Everything in `folder`, hidden items included: folders first, then by
/// name as people read numbers ("file2" before "file10").
pub fn read_folder(folder: &Path) -> io::Result<Vec<Entry>> {
    let mut entries: Vec<Entry> = std::fs::read_dir(folder)?
        .filter_map(|item| item.ok())
        // An item removed while reading is simply left out.
        .filter_map(|item| Entry::at(item.path()).ok())
        .collect();
    entries.sort_by(|a, b| {
        b.is_folder()
            .cmp(&a.is_folder())
            .then_with(|| natural(&a.name, &b.name))
    });
    Ok(entries)
}

/// Compares names ignoring case, with runs of digits compared as numbers.
/// Names that only differ in case are told apart last.
pub fn natural(a: &str, b: &str) -> Ordering {
    folded(a, b).then_with(|| a.cmp(b))
}

fn folded(a: &str, b: &str) -> Ordering {
    let (mut a, mut b) = (a.chars().peekable(), b.chars().peekable());
    loop {
        match (a.peek().copied(), b.peek().copied()) {
            (None, None) => return Ordering::Equal,
            (None, Some(_)) => return Ordering::Less,
            (Some(_), None) => return Ordering::Greater,
            (Some(x), Some(y)) if x.is_ascii_digit() && y.is_ascii_digit() => {
                let take = |it: &mut std::iter::Peekable<std::str::Chars<'_>>| {
                    let mut digits = String::new();
                    while let Some(c) = it.peek().copied().filter(char::is_ascii_digit) {
                        digits.push(c);
                        it.next();
                    }
                    digits
                };
                let (x, y) = (take(&mut a), take(&mut b));
                let (tx, ty) = (x.trim_start_matches('0'), y.trim_start_matches('0'));
                let order = tx
                    .len()
                    .cmp(&ty.len())
                    .then_with(|| tx.cmp(ty))
                    .then_with(|| x.len().cmp(&y.len()));
                if order != Ordering::Equal {
                    return order;
                }
            }
            (Some(x), Some(y)) => {
                let order = x.to_lowercase().cmp(y.to_lowercase());
                if order != Ordering::Equal {
                    return order;
                }
                a.next();
                b.next();
            }
        }
    }
}

/// `~` and `~/...` under `home`; other paths as given.
pub fn expand(path: &str, home: &Path) -> PathBuf {
    if path == "~" {
        home.to_path_buf()
    } else if let Some(rest) = path.strip_prefix("~/") {
        home.join(rest)
    } else {
        PathBuf::from(path)
    }
}

/// A size as people say it: "312 bytes", "48 KB", "1.2 GB".
pub fn format_size(bytes: u64) -> String {
    const UNITS: [&str; 4] = ["KB", "MB", "GB", "TB"];
    if bytes < 1000 {
        return format!("{bytes} bytes");
    }
    let mut value = bytes as f64 / 1000.0;
    let mut unit = 0;
    while value >= 1000.0 && unit < UNITS.len() - 1 {
        value /= 1000.0;
        unit += 1;
    }
    if value < 10.0 {
        format!("{value:.1} {}", UNITS[unit])
    } else {
        format!("{value:.0} {}", UNITS[unit])
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_sort_like_numbers() {
        let mut names = vec!["file10", "File2", "file1", "file02", "b", "a"];
        names.sort_by(|a, b| natural(a, b));
        assert_eq!(names, ["a", "b", "file1", "File2", "file02", "file10"]);
    }

    #[test]
    fn folders_come_first_and_links_are_followed() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        std::fs::create_dir(root.join("zeta")).unwrap();
        std::fs::write(root.join("alpha.txt"), "hello").unwrap();
        std::fs::write(root.join(".hidden"), "").unwrap();
        #[cfg(unix)]
        {
            std::os::unix::fs::symlink(root.join("zeta"), root.join("link")).unwrap();
            std::os::unix::fs::symlink(root.join("gone"), root.join("broken")).unwrap();
        }
        let entries = read_folder(root).unwrap();
        let names: Vec<&str> = entries.iter().map(|e| e.name.as_str()).collect();
        assert_eq!(names, ["link", "zeta", ".hidden", "alpha.txt", "broken"]);
        let alpha = &entries[3];
        assert_eq!(
            (alpha.kind, alpha.size, alpha.hidden),
            (Kind::File, 5, false)
        );
        assert!(entries[2].hidden);
        assert!(entries[0].link && entries[0].is_folder());
        assert_eq!(entries[4].kind, Kind::Broken);
    }

    #[test]
    fn home_is_expanded() {
        let home = Path::new("/home/me");
        assert_eq!(expand("~", home), home);
        assert_eq!(expand("~/Documents", home), home.join("Documents"));
        assert_eq!(expand("/tmp", home), PathBuf::from("/tmp"));
        assert_eq!(expand("~other", home), PathBuf::from("~other"));
    }

    #[test]
    fn sizes_read_naturally() {
        assert_eq!(format_size(312), "312 bytes");
        assert_eq!(format_size(48_200), "48 KB");
        assert_eq!(format_size(1_230_000_000), "1.2 GB");
    }
}
