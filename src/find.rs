//! Finding anything below a folder by a few of its letters (`f`): the tree
//! is walked on other threads, respecting `.gitignore`, while matching runs
//! as you type.

use std::cell::RefCell;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

use nucleo::pattern::{CaseMatching, Normalization};
use nucleo::{Config, Matcher, Nucleo, Utf32String};

use crate::fs::Entry;

/// Items looked at, at most: a walk from `/` stops here.
const MOST: usize = 400_000;
/// Results that can be scrolled to.
pub const SHOWN: usize = 2_000;

pub struct Finder {
    /// Where the walk started; results are relative to it.
    pub root: PathBuf,
    pub query: String,
    /// Position among the results.
    pub cursor: usize,
    nucleo: Nucleo<String>,
    /// For the matched letters of the rows on screen.
    matcher: RefCell<Matcher>,
    walking: Arc<AtomicBool>,
    stop: Arc<AtomicBool>,
    found: Arc<AtomicUsize>,
    /// The result under the cursor, read once for the preview.
    selected: Option<Entry>,
    /// Whether matching was still going at the last look.
    matching: bool,
}

impl Finder {
    /// Starts walking `root`; hidden items only when `show_hidden`.
    pub fn start(root: PathBuf, show_hidden: bool) -> Self {
        let nucleo = Nucleo::new(Config::DEFAULT.match_paths(), Arc::new(|| {}), None, 1);
        let walking = Arc::new(AtomicBool::new(true));
        let stop = Arc::new(AtomicBool::new(false));
        let found = Arc::new(AtomicUsize::new(0));
        let injector = nucleo.injector();
        {
            let (root, walking, stop, found) =
                (root.clone(), walking.clone(), stop.clone(), found.clone());
            std::thread::spawn(move || {
                walk(&root, show_hidden, &stop, &found, &injector);
                walking.store(false, Ordering::Relaxed);
            });
        }
        Self {
            root,
            query: String::new(),
            cursor: 0,
            nucleo,
            matcher: RefCell::new(Matcher::new(Config::DEFAULT.match_paths())),
            walking,
            stop,
            found,
            selected: None,
            matching: false,
        }
    }

    pub fn set_query(&mut self, query: String) {
        let append = query.starts_with(&self.query);
        self.nucleo
            .pattern
            .reparse(0, &query, CaseMatching::Smart, Normalization::Smart, append);
        self.query = query;
        // The best match is the first.
        self.cursor = 0;
        self.tick();
    }

    /// Takes in what the walk and the matching have done since; true when
    /// the results changed.
    pub fn tick(&mut self) -> bool {
        let status = self.nucleo.tick(5);
        let changed = status.changed;
        self.matching = status.running || status.changed;
        self.cursor = self.cursor.min(self.count().saturating_sub(1));
        let path = self.path(self.cursor);
        if self.selected.as_ref().map(|e| &e.path) != path.as_ref() {
            self.selected = path.and_then(|p| Entry::at(p).ok());
        }
        changed
    }

    /// Whether there is anything still to show: the walk or the matching
    /// going on. Idle, nothing needs drawing again.
    pub fn busy(&self) -> bool {
        self.walking() || self.matching
    }

    /// Whether the walk is still going.
    pub fn walking(&self) -> bool {
        self.walking.load(Ordering::Relaxed)
    }

    /// Items walked so far.
    pub fn total(&self) -> usize {
        self.found.load(Ordering::Relaxed)
    }

    /// Results that can be shown; none before something is typed.
    pub fn count(&self) -> usize {
        if self.query.is_empty() {
            return 0;
        }
        (self.nucleo.snapshot().matched_item_count() as usize).min(SHOWN)
    }

    pub fn matched(&self) -> usize {
        if self.query.is_empty() {
            0
        } else {
            self.nucleo.snapshot().matched_item_count() as usize
        }
    }

    pub fn step(&mut self, step: isize) {
        let last = self.count().saturating_sub(1) as isize;
        self.cursor = (self.cursor as isize + step).clamp(0, last.max(0)) as usize;
        self.tick();
    }

    /// Result `i`, relative to the root (folders end in `/`), and which of
    /// its characters matched.
    pub fn row(&self, i: usize) -> Option<(String, Vec<u32>)> {
        let snapshot = self.nucleo.snapshot();
        let item = snapshot.get_matched_item(i as u32)?;
        let text = item.data.clone();
        let mut indices = Vec::new();
        let haystack = Utf32String::from(text.as_str());
        snapshot.pattern().column_pattern(0).indices(
            haystack.slice(..),
            &mut self.matcher.borrow_mut(),
            &mut indices,
        );
        indices.sort_unstable();
        indices.dedup();
        Some((text, indices))
    }

    /// The path of result `i`.
    pub fn path(&self, i: usize) -> Option<PathBuf> {
        if i >= self.count() {
            return None;
        }
        let item = self.nucleo.snapshot().get_matched_item(i as u32)?;
        Some(self.root.join(item.data.trim_end_matches('/')))
    }

    /// The result under the cursor.
    pub fn selected(&self) -> Option<&Entry> {
        self.selected.as_ref()
    }
}

impl Drop for Finder {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
    }
}

/// Puts every item below `root` into `injector`, relative to it.
fn walk(
    root: &Path,
    show_hidden: bool,
    stop: &AtomicBool,
    found: &AtomicUsize,
    injector: &nucleo::Injector<String>,
) {
    use ignore::WalkState;
    let walker = ignore::WalkBuilder::new(root)
        .hidden(!show_hidden)
        .git_ignore(true)
        .git_global(true)
        .git_exclude(true)
        .parents(true)
        .follow_links(false)
        // ~/Library and the like are hidden on macOS without a dot.
        .filter_entry(move |entry| {
            show_hidden
                || entry.depth() == 0
                || !entry.metadata().is_ok_and(|m| crate::fs::marked_hidden(&m))
        })
        .build_parallel();
    walker.run(|| {
        Box::new(|entry| {
            if stop.load(Ordering::Relaxed) || found.load(Ordering::Relaxed) >= MOST {
                return WalkState::Quit;
            }
            let Ok(entry) = entry else {
                return WalkState::Continue;
            };
            if entry.depth() == 0 {
                return WalkState::Continue;
            }
            let Ok(relative) = entry.path().strip_prefix(root) else {
                return WalkState::Continue;
            };
            let mut text = relative.to_string_lossy().into_owned();
            if entry.file_type().is_some_and(|t| t.is_dir()) {
                text.push('/');
            }
            found.fetch_add(1, Ordering::Relaxed);
            injector.push(text, |text, columns| {
                columns[0] = text.as_str().into();
            });
            WalkState::Continue
        })
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_by_a_few_letters_and_skips_ignored() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        std::fs::create_dir_all(root.join("src/icons")).unwrap();
        std::fs::write(root.join("src/icons/folder.svg"), "").unwrap();
        std::fs::write(root.join("src/main.rs"), "").unwrap();
        std::fs::create_dir(root.join("target")).unwrap();
        std::fs::write(root.join("target/main.o"), "").unwrap();
        std::fs::write(root.join(".hidden"), "").unwrap();
        // .gitignore only counts in a git repository.
        std::fs::create_dir(root.join(".git")).unwrap();
        std::fs::write(root.join(".gitignore"), "target/\n").unwrap();

        let mut finder = Finder::start(root.to_path_buf(), false);
        while finder.walking() {
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        finder.set_query("fsvg".into());
        for _ in 0..100 {
            finder.tick();
            if finder.count() > 0 {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        let (text, indices) = finder.row(0).unwrap();
        assert_eq!(text, "src/icons/folder.svg");
        assert!(!indices.is_empty());
        assert_eq!(finder.selected().unwrap().name, "folder.svg");
        // Ignored and hidden items are not walked.
        finder.set_query("main".into());
        for _ in 0..100 {
            finder.tick();
            std::thread::sleep(std::time::Duration::from_millis(2));
        }
        let all: Vec<String> = (0..finder.count())
            .filter_map(|i| finder.row(i))
            .map(|(t, _)| t)
            .collect();
        assert_eq!(all, ["src/main.rs"]);
        finder.set_query("hidden".into());
        finder.tick();
        assert_eq!(finder.count(), 0);
    }
}
