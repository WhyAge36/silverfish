//! The order of a folder's items, picked in a small panel (`s`) where each
//! order has its own letter; the same letter again turns it around.
//! Folders always come first.

use std::cmp::Ordering;

use serde::Deserialize;

use crate::fs::{Entry, natural};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum By {
    #[default]
    Name,
    Size,
    Modified,
    Created,
    Kind,
}

impl By {
    pub const ALL: [By; 5] = [By::Name, By::Kind, By::Size, By::Modified, By::Created];

    pub fn letter(self) -> &'static str {
        match self {
            By::Name => "n",
            By::Size => "s",
            By::Modified => "m",
            By::Created => "c",
            By::Kind => "k",
        }
    }

    pub fn for_letter(letter: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|b| b.letter() == letter)
    }

    pub fn name(self) -> &'static str {
        match self {
            By::Name => "Name",
            By::Size => "Size",
            By::Modified => "Modified",
            By::Created => "Created",
            By::Kind => "Kind",
        }
    }

    /// Which way it goes, in words: the usual way first.
    pub fn direction(self, reversed: bool) -> &'static str {
        match (self, reversed) {
            (By::Name | By::Kind, false) => "A to Z",
            (By::Name | By::Kind, true) => "Z to A",
            (By::Size, false) => "largest first",
            (By::Size, true) => "smallest first",
            (By::Modified | By::Created, false) => "newest first",
            (By::Modified | By::Created, true) => "oldest first",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Order {
    pub by: By,
    pub reversed: bool,
}

impl Order {
    /// `by`, or the same order turned around when it is that already.
    pub fn pick(self, by: By) -> Self {
        if self.by == by {
            Self {
                by,
                reversed: !self.reversed,
            }
        } else {
            Self {
                by,
                reversed: false,
            }
        }
    }

    /// Puts `entries` in this order: folders first, ties by name.
    pub fn apply(self, entries: &mut [Entry]) {
        entries.sort_by(|a, b| {
            b.is_folder()
                .cmp(&a.is_folder())
                .then_with(|| {
                    let order = self.compare(a, b);
                    if self.reversed {
                        order.reverse()
                    } else {
                        order
                    }
                })
                .then_with(|| natural(&a.name, &b.name))
        });
    }

    /// The usual way round: names A to Z, large and new first.
    fn compare(self, a: &Entry, b: &Entry) -> Ordering {
        match self.by {
            By::Name => natural(&a.name, &b.name),
            By::Size => b.size.cmp(&a.size),
            By::Modified => b.modified.cmp(&a.modified),
            By::Created => b.created.cmp(&a.created),
            By::Kind => natural(&extension(&a.name), &extension(&b.name)),
        }
    }
}

/// A name's extension, for sorting by kind; none sorts first.
fn extension(name: &str) -> String {
    match name.rsplit_once('.') {
        Some((stem, ext)) if !stem.is_empty() => ext.to_lowercase(),
        _ => String::new(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn orders_folders_first_and_turns_around() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        std::fs::create_dir(root.join("z folder")).unwrap();
        std::fs::write(root.join("big.txt"), "x".repeat(100)).unwrap();
        std::fs::write(root.join("a.rs"), "x").unwrap();
        std::fs::write(root.join("mid.md"), "x".repeat(10)).unwrap();
        let mut entries = crate::fs::read_folder(root).unwrap();
        let names = |e: &[Entry]| e.iter().map(|e| e.name.clone()).collect::<Vec<_>>();

        let size = Order::default().pick(By::Size);
        size.apply(&mut entries);
        assert_eq!(names(&entries), ["z folder", "big.txt", "mid.md", "a.rs"]);
        let smallest = size.pick(By::Size);
        assert!(smallest.reversed);
        smallest.apply(&mut entries);
        assert_eq!(names(&entries), ["z folder", "a.rs", "mid.md", "big.txt"]);
        Order::default().pick(By::Kind).apply(&mut entries);
        assert_eq!(names(&entries), ["z folder", "mid.md", "a.rs", "big.txt"]);
        for by in By::ALL {
            assert_eq!(By::for_letter(by.letter()), Some(by));
        }
    }
}
