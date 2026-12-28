//! Silverfish: a keyboard-driven file browser.
//!
//! Layout: the places (favourites, drives, bin) on the left, the folder's
//! items in the middle, a preview sheet on the right, and the selected
//! item's path along the bottom.

mod bin;
mod config;
mod details;
mod find;
mod fs;
mod highlight;
mod icons;
mod open;
mod ops;
mod places;
mod preview;
mod sort;

use std::collections::{BTreeSet, HashMap};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use dusk::list::{self, Scroll};
use dusk::style;
use dusk::toast::Toast;
use dusk::widget::{faded, hint, one_line};
use iced::event;
use iced::font::Weight;
use iced::keyboard::{self, Key, key::Named};
use iced::widget::{
    Column, button, column, container, mouse_area, operation, row, scrollable, space, text,
    text_input,
};
use iced::{Alignment, Color, Element, Length, Size, Subscription, Task, Theme, window};

use config::Config;
use fs::{Entry, Kind};
use icons::Icon;
use places::Place;
use preview::Preview;

const SIDEBAR_WIDTH: f32 = 200.0;
/// Height of a row in the list.
const ROW: f32 = 30.0;
/// Height of a place in the sidebar.
const PLACE_ROW: f32 = 28.0;
/// Space between the window's edge and text.
const EDGE: f32 = 14.0;
/// Height of the path bar.
const PATH_BAR: f32 = 30.0;
/// Space between the list and the preview; a divider sits in the middle.
const GAP: f32 = 13.0;
/// Narrower windows show no preview: the list takes its place.
const NARROW: f32 = 860.0;
/// Wider windows also show the folder above, left of the list.
const WIDE: f32 = 1500.0;
/// Room a name keeps in the list; detail columns that do not fit beside
/// it are left out.
const NAME_ROOM: f32 = 150.0;
/// How long the details panel stays after `i` or a letter in it.
const DETAILS_HINT: Duration = Duration::from_millis(2200);
/// How long it takes to fade at the end.
const DETAILS_FADE: Duration = Duration::from_millis(250);
/// How long entering or leaving a folder slides for.
const SLIDE: Duration = Duration::from_millis(190);
/// How long a preview takes to fade in.
const FADE_IN: Duration = Duration::from_millis(160);
const LIST_ID: &str = "list";
const FILTER_ID: &str = "filter";
const PATH_ID: &str = "path";
const RENAME_ID: &str = "rename";
const FIND_ID: &str = "find";
const FIND_LIST_ID: &str = "find-list";

fn main() -> iced::Result {
    iced::application(Silverfish::new, Silverfish::update, Silverfish::view)
        .title(Silverfish::title)
        .subscription(Silverfish::subscription)
        .theme(Theme::Dark)
        .style(|_state, _theme| iced::theme::Style {
            background_color: style::palette().window,
            text_color: style::text_color(),
        })
        .default_font(style::BODY)
        .window(dusk::window::settings(
            "silverfish",
            start_size(),
            Size::new(480.0, 380.0),
        ))
        .run()
}

/// The window's size when it opens. Developer aid: screenshot builds take
/// `SILVERFISH_SCREENSHOT_WIDTH`, to see wide and narrow layouts.
fn start_size() -> Size {
    let width = if cfg!(feature = "screenshot") {
        std::env::var("SILVERFISH_SCREENSHOT_WIDTH")
            .ok()
            .and_then(|w| w.parse().ok())
    } else {
        None
    };
    Size::new(width.unwrap_or(1100.0), 700.0)
}

/// What a key asks for, apart from how it was typed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Action {
    /// Move the cursor; `extend` also selects what it passes over.
    Move {
        step: isize,
        extend: bool,
    },
    Up,
    /// Enter a folder, or peek at a file.
    Enter,
    /// Enter a folder; on a file, nothing.
    Into,
    OpenDefault,
    Filter,
    GoTo,
    Favourite(usize),
    ToggleHidden,
    Escape,
    Rename,
    NewFolder,
    /// Asks first; the same key again moves to the bin.
    Delete,
    Copy,
    Paste,
    /// In the bin: back where it came from.
    PutBack,
    /// The drive the folder is on.
    Eject,
    /// A text file or a folder, in the editor.
    Edit,
    /// The panel of columns to show beside names.
    Details,
    /// Find anything below the folder.
    Find,
    /// The panel of orders.
    Sort,
    /// Take back the last change.
    Undo,
}

/// The action for a typed key. Matches what the key types, not the key
/// itself: on a Swiss keyboard `/` is Shift+7.
fn action_for(typed: Key<&str>, shift: bool) -> Option<Action> {
    let step = |step| Action::Move {
        step,
        extend: shift,
    };
    Some(match typed {
        Key::Named(Named::ArrowDown) => step(1),
        Key::Named(Named::ArrowUp) => step(-1),
        Key::Character("j") => step(1),
        Key::Character("k") => step(-1),
        Key::Character("J") => Action::Move {
            step: 1,
            extend: true,
        },
        Key::Character("K") => Action::Move {
            step: -1,
            extend: true,
        },
        Key::Named(Named::ArrowLeft) | Key::Character("h") => Action::Up,
        Key::Named(Named::Enter) => Action::Enter,
        Key::Named(Named::ArrowRight) | Key::Character("l") => Action::Into,
        Key::Character("o") => Action::OpenDefault,
        Key::Character("/") => Action::Filter,
        Key::Character("g") => Action::GoTo,
        Key::Character(".") => Action::ToggleHidden,
        Key::Character("r") => Action::Rename,
        Key::Character("n") => Action::NewFolder,
        Key::Character("d") => Action::Delete,
        Key::Character("y") => Action::Copy,
        Key::Character("p") => Action::Paste,
        Key::Character("u") => Action::PutBack,
        Key::Character("e") => Action::Edit,
        Key::Character("E") => Action::Eject,
        Key::Character("i") => Action::Details,
        Key::Character("f") => Action::Find,
        Key::Character("s") => Action::Sort,
        Key::Character("z") => Action::Undo,
        Key::Named(Named::Escape) => Action::Escape,
        Key::Character(digit) => match digit.parse::<usize>() {
            Ok(n @ 1..=9) => Action::Favourite(n - 1),
            _ => return None,
        },
        _ => return None,
    })
}

#[derive(Debug, Clone)]
enum Msg {
    Key(keyboard::Event),
    /// A folder was read; the number tells stale reads from the latest.
    Loaded(u64, Result<Vec<Entry>, String>),
    Go(PathBuf),
    Click(usize),
    DoubleClick(usize),
    Scrolled(scrollable::Viewport),
    FilterChanged(String),
    FilterSubmit,
    PathChanged(String),
    PathSubmit,
    DragWindow,
    WindowOpened(window::Id),
    #[cfg_attr(not(target_os = "macos"), allow(dead_code))]
    ButtonsHidden(usize),
    Focus(bool),
    /// The window's new size.
    Resized(Size),
    /// The folder above was read.
    ParentLoaded(PathBuf, Result<Vec<Entry>, String>),
    /// Show this item in its folder.
    Reveal(PathBuf),
    /// The pointer moved, while a drag may be on.
    Pointer(iced::Point),
    /// The mouse button was let go.
    Released,
    /// The pointer is over this item (a row, a place), or over nothing.
    Hover(Option<PathBuf>),
    /// Files from another app.
    FilesHovered,
    FilesLeft,
    FileDropped(PathBuf),
    /// The files dropped so far all arrived.
    DropIncoming,
    FindChanged(String),
    FindSubmit,
    FindScrolled(scrollable::Viewport),
    FindClick(usize),
    Frame(Instant),
    /// The preview for an item is made.
    Previewed(PathBuf, Box<Preview>),
    RenameChanged(String),
    RenameSubmit,
    /// Items went to the bin (how many), or did not.
    /// Items went to the bin (where they were, where they went), or not.
    Binned(Result<(Vec<PathBuf>, Vec<PathBuf>), String>),
    /// A change was taken back (what was done, where to put the cursor),
    /// or not.
    Undone(Result<(String, Option<PathBuf>), String>),
    Transfer(TransferEvent),
    /// Something in the folder changed on disk.
    Changed,
    /// A drive came or went.
    DrivesChanged,
    /// Items left the bin for these places, or not.
    PutBack(Result<Vec<PathBuf>, String>),
    /// A drive (by name) was ejected, or not.
    Ejected(String, Result<(), String>),
    /// A button did what its key does.
    Act(Action),
    /// The eject button of the drive at this path.
    EjectDrive(PathBuf),
}

/// What a watch on the disk looks out for.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
enum Watched {
    Folder,
    Drives,
}

/// News from a copy or move running on its own thread.
#[derive(Debug, Clone)]
enum TransferEvent {
    Progress(ops::Progress),
    Done(ops::Outcome),
}

/// A copy or move under way.
struct Transfer {
    mode: ops::Mode,
    count: usize,
    progress: ops::Progress,
    cancel: Arc<AtomicBool>,
    dest: PathBuf,
}

/// Items picked up with Space, carried while it is held.
struct Grab {
    items: Vec<PathBuf>,
    from: PathBuf,
    /// When they were picked up, for the lift.
    since: Instant,
    /// Where the card floats (the top of the row it is over, in the list's
    /// view); it trails the cursor.
    y: f32,
}

/// Items being dragged with the mouse.
struct Drag {
    items: Vec<PathBuf>,
    /// Where the pointer was when the drag began; until it moves a few
    /// points, a press is only a click.
    start: Option<iced::Point>,
    at: iced::Point,
    active: bool,
    since: Instant,
}

/// How far the pointer moves before a press becomes a drag.
const DRAG_START: f32 = 6.0;

/// How long picking items up takes to lift them.
const LIFT: Duration = Duration::from_millis(170);

struct Silverfish {
    home: PathBuf,
    favourites: Vec<Place>,
    locations: Vec<Place>,
    /// The folder shown.
    folder: PathBuf,
    /// Everything in it, hidden items included.
    entries: Vec<Entry>,
    /// The folder `entries` were read from; until a new folder is read,
    /// the previous one's.
    entries_folder: PathBuf,
    /// Indices into `entries` of what the list shows, in order.
    shown: Vec<usize>,
    /// Position in `shown`.
    cursor: usize,
    /// Selected items, by path; all in `folder`.
    selected: BTreeSet<PathBuf>,
    /// The item last under the cursor in each folder visited, so coming
    /// back lands where you left.
    remembered: HashMap<PathBuf, PathBuf>,
    show_hidden: bool,
    filter: Option<String>,
    /// The path bar's text while typing a path to go to.
    path_input: Option<String>,
    /// Why the folder could not be read.
    problem: Option<String>,
    /// Counts reads, so only the latest one is shown.
    loading: u64,
    scroll: Scroll,
    /// While Shift is held: whether anything was done with it. A tap that
    /// did nothing else selects or unselects the item under the cursor.
    shift: Option<bool>,
    toast: Option<(Toast, Instant)>,
    now: Instant,
    window: Option<window::Id>,
    /// Developer aid: keys to type once the first folder is read.
    pending_keys: Option<String>,
    /// How Enter peeks at files.
    peeker: open::Peeker,
    /// What `e` opens files in, if it was found.
    editor: Option<open::Editor>,
    /// The preview pane's content, for the item at that path.
    preview: Option<(PathBuf, Preview)>,
    /// The item whose preview is wanted (made, or being made).
    preview_wanted: Option<PathBuf>,
    /// Whether the filter field has the keyboard; clicking the list takes
    /// it away, and the keys work again.
    filter_focused: bool,
    /// The item being renamed and the name typed so far.
    rename: Option<(PathBuf, String)>,
    /// Focus the rename field once the folder is read (for a new folder,
    /// whose row is not there yet).
    focus_rename: bool,
    /// Items waiting for a second `d` to go to the bin.
    delete_pending: Option<Vec<PathBuf>>,
    /// Items copied with `y`, for `p`.
    clipboard: Option<Vec<PathBuf>>,
    grab: Option<Grab>,
    transfer: Option<Transfer>,
    /// The item to put the cursor on when the folder is next read: one
    /// just made, renamed or pasted.
    select_next: Option<PathBuf>,
    /// In the bin: where its items came from, as far as is known.
    origins: HashMap<PathBuf, PathBuf>,
    /// How many previews were asked for; the latest is the one wanted.
    previews: Arc<std::sync::atomic::AtomicU64>,
    /// When the shown preview arrived, to fade it in.
    previewed_at: Instant,
    /// The list sliding in after entering (1) or leaving (-1) a folder,
    /// and since when.
    slide: Option<(f32, Instant)>,
    /// The slide to start once the folder being read arrives.
    slide_next: Option<f32>,
    /// The columns shown beside names, in list order.
    details: Vec<details::Column>,
    /// Since when the panel to pick them is up (it leaves on its own).
    details_open: Option<Instant>,
    /// The order of items, and since when its panel is up.
    sort: sort::Order,
    sort_open: Option<Instant>,
    /// The window's width, for what fits.
    width: f32,
    /// Finding below the folder (`f`), and where its list is scrolled.
    finder: Option<find::Finder>,
    find_scroll: Scroll,
    /// Changes made, latest last, for `z`.
    history: Vec<ops::Done>,
    /// Whether an undo is under way.
    undoing: bool,
    drag: Option<Drag>,
    /// The folder under the pointer (a row, a place, the folder above), to
    /// drop on.
    hover: Option<PathBuf>,
    /// Whether Option (Alt) is held: dropping copies instead of moving.
    alt: bool,
    /// Files from another app hovering over the window, and those dropped
    /// so far (they arrive one by one).
    files_hovering: bool,
    incoming: Vec<PathBuf>,
    /// The folder above and what is in it, for the parent column.
    parent: Option<(PathBuf, Vec<Entry>)>,
    height: f32,
}

impl Silverfish {
    fn new() -> (Self, Task<Msg>) {
        let home = std::env::var_os("HOME")
            .filter(|h| !h.is_empty())
            .map(PathBuf::from)
            .unwrap_or_else(|| PathBuf::from("/"));
        let (config, problem) = match Config::load(&Config::default_path(&home)) {
            Ok(config) => (config, None),
            Err(e) => (Config::default(), Some(e)),
        };
        style::init(config.theme.palette());
        highlight::init(&config.syntax);
        highlight::warm();
        // `silverfish <path>`: a folder opens, a file opens its folder with
        // the file selected.
        let start = std::env::args_os()
            .nth(1)
            .map(PathBuf::from)
            .and_then(|p| std::path::absolute(p).ok());
        let (folder, select) = match start {
            Some(p) if p.is_dir() => (p, None),
            Some(p) if p.exists() => (
                p.parent()
                    .map(Path::to_path_buf)
                    .unwrap_or_else(|| home.clone()),
                Some(p),
            ),
            _ => (home.clone(), None),
        };
        let mut app = Self {
            favourites: places::favourites(&config.favourites, &home),
            peeker: open::Peeker::find(config.peek.as_deref(), &home),
            editor: open::Editor::find(&config.editor, config.terminal.clone(), &home),
            preview: None,
            preview_wanted: None,
            filter_focused: false,
            rename: None,
            focus_rename: false,
            delete_pending: None,
            clipboard: None,
            grab: None,
            transfer: None,
            select_next: None,
            origins: HashMap::new(),
            previews: Arc::default(),
            previewed_at: Instant::now(),
            slide: None,
            slide_next: None,
            details: {
                let mut columns = config.details.clone();
                details::tidy(&mut columns);
                columns
            },
            details_open: None,
            sort: sort::Order {
                by: config.sort,
                reversed: config.sort_reversed,
            },
            sort_open: None,
            width: start_size().width,
            finder: None,
            find_scroll: Scroll::default(),
            history: Vec::new(),
            undoing: false,
            drag: None,
            hover: None,
            alt: false,
            files_hovering: false,
            incoming: Vec::new(),
            parent: None,
            height: start_size().height,
            locations: places::locations(&home),
            home,
            folder: PathBuf::new(),
            entries: Vec::new(),
            entries_folder: PathBuf::new(),
            shown: Vec::new(),
            cursor: 0,
            selected: BTreeSet::new(),
            remembered: HashMap::new(),
            show_hidden: config.show_hidden,
            filter: None,
            path_input: None,
            problem: None,
            loading: 0,
            scroll: Scroll::default(),
            shift: None,
            toast: None,
            now: Instant::now(),
            window: None,
            pending_keys: if cfg!(feature = "screenshot") {
                std::env::var("SILVERFISH_SCREENSHOT_KEYS").ok()
            } else {
                None
            },
        };
        let task = app.go(folder, select);
        if let Some(problem) = problem {
            eprintln!("silverfish: {problem}");
            app.show(Toast::plain("The config has a mistake; using the defaults"));
        }
        (app, task)
    }

    fn title(&self) -> String {
        folder_name(&self.folder)
    }

    fn current(&self) -> Option<&Entry> {
        self.shown.get(self.cursor).map(|&i| &self.entries[i])
    }

    /// What the preview and the path bar are about: the result under the
    /// finder's cursor while finding, else the item under the cursor.
    fn focused(&self) -> Option<&Entry> {
        match &self.finder {
            Some(finder) => finder.selected(),
            None => self.current(),
        }
    }

    fn show(&mut self, toast: Toast) {
        self.toast = Some((toast, Instant::now()));
    }

    /// Shows `folder`, with `select` (or what was last selected there)
    /// under the cursor.
    fn go(&mut self, folder: PathBuf, select: Option<PathBuf>) -> Task<Msg> {
        if let Some(current) = self.current() {
            self.remembered
                .insert(self.entries_folder.clone(), current.path.clone());
        }
        if let Some(select) = select {
            self.remembered.insert(folder.clone(), select);
        }
        if folder != self.folder {
            self.selected.clear();
            self.filter = None;
            self.filter_focused = false;
            self.rename = None;
            self.delete_pending = None;
            self.scroll = Scroll {
                offset: 0.0,
                ..self.scroll
            };
        }
        self.folder = folder;
        self.load()
    }

    /// Reads the folder again, off the main thread.
    fn load(&mut self) -> Task<Msg> {
        self.loading += 1;
        let number = self.loading;
        let folder = self.folder.clone();
        let bin = places::bin(&self.home);
        let parent = self.load_parent();
        let read = Task::perform(
            async move {
                tokio::task::spawn_blocking(move || {
                    fs::read_folder(&folder).map_err(|e| describe(&e, folder == bin))
                })
                .await
                .unwrap_or_else(|e| Err(e.to_string()))
            },
            move |result| Msg::Loaded(number, result),
        );
        Task::batch([read, parent])
    }

    /// Reads the folder above, for the parent column, unless it is read.
    fn load_parent(&self) -> Task<Msg> {
        let Some(above) = self.folder.parent().map(Path::to_path_buf) else {
            return Task::none();
        };
        if self.parent.as_ref().is_some_and(|(path, _)| *path == above) {
            return Task::none();
        }
        Task::perform(
            async move {
                let path = above.clone();
                let read = tokio::task::spawn_blocking(move || {
                    fs::read_folder(&path).map_err(|e| e.to_string())
                })
                .await
                .unwrap_or_else(|e| Err(e.to_string()));
                (above, read)
            },
            |(above, read)| Msg::ParentLoaded(above, read),
        )
    }

    fn loaded(&mut self, result: Result<Vec<Entry>, String>) -> Task<Msg> {
        // A folder read again keeps its cursor; a new one gets back the
        // item last under the cursor there.
        let same = self.entries_folder == self.folder;
        let keep = self.select_next.take().or_else(|| {
            if same {
                self.current().map(|e| e.path.clone())
            } else {
                self.remembered.get(&self.folder).cloned()
            }
        });
        // An item that went away leaves the cursor where it was, on the
        // next one.
        let fallback = if same { self.cursor } else { 0 };
        // Entering a folder: the one left is the folder above now, read
        // already.
        if !same && self.folder.parent() == Some(self.entries_folder.as_path()) {
            self.parent = Some((self.entries_folder.clone(), self.entries.clone()));
        }
        let slide = self.slide_next.take();
        if !same && let Some(direction) = slide {
            self.slide = Some((direction, Instant::now()));
        }
        self.entries_folder = self.folder.clone();
        self.origins = if self.in_bin() {
            bin::origins(&self.home)
        } else {
            HashMap::new()
        };
        match result {
            Ok(mut entries) => {
                self.sort.apply(&mut entries);
                self.entries = entries;
                self.problem = None;
            }
            Err(problem) => {
                self.entries.clear();
                self.problem = Some(problem);
            }
        }
        // Selected items that are gone are no longer selected.
        let present: BTreeSet<&PathBuf> = self.entries.iter().map(|e| &e.path).collect();
        self.selected.retain(|p| present.contains(p));
        if self
            .rename
            .as_ref()
            .is_some_and(|(path, _)| !present.contains(path))
        {
            self.rename = None;
        }
        self.refilter(keep.as_deref());
        if keep.is_none() || self.current().map(|e| &e.path) != keep.as_ref() {
            self.cursor = fallback.min(self.shown.len().saturating_sub(1));
        }
        let focus = if std::mem::take(&mut self.focus_rename) && self.rename.is_some() {
            Task::batch([
                operation::focus(RENAME_ID),
                operation::move_cursor_to_end(RENAME_ID),
            ])
        } else {
            Task::none()
        };
        let reveal = self.reveal();
        Task::batch([reveal, focus, self.type_pending_keys()])
    }

    /// Recomputes what the list shows, keeping `keep` under the cursor if
    /// it is still shown.
    fn refilter(&mut self, keep: Option<&Path>) {
        let query = self.filter.as_deref().map(str::to_lowercase);
        self.shown = self
            .entries
            .iter()
            .enumerate()
            .filter(|(_, e)| self.show_hidden || !e.hidden)
            .filter(|(_, e)| {
                query
                    .as_deref()
                    .is_none_or(|q| e.name.to_lowercase().contains(q))
            })
            .map(|(i, _)| i)
            .collect();
        self.cursor = keep
            .and_then(|path| {
                self.shown
                    .iter()
                    .position(|&i| self.entries[i].path == path)
            })
            .unwrap_or(0);
    }

    /// Scrolls the finder's results just enough to show its cursor.
    fn reveal_found(&mut self) -> Task<Msg> {
        let Some(finder) = &self.finder else {
            return Task::none();
        };
        let to = self.find_scroll.offset_showing(finder.cursor, ROW);
        if to == self.find_scroll.offset {
            return Task::none();
        }
        self.find_scroll.offset = to;
        operation::scroll_to(
            FIND_LIST_ID,
            scrollable::AbsoluteOffset {
                x: None,
                y: Some(to),
            },
        )
    }

    /// Scrolls the list just enough to show the cursor.
    fn reveal(&mut self) -> Task<Msg> {
        let to = self.scroll.offset_showing(self.cursor, ROW);
        if to == self.scroll.offset {
            return Task::none();
        }
        self.scroll.offset = to;
        operation::scroll_to(
            LIST_ID,
            scrollable::AbsoluteOffset {
                x: None,
                y: Some(to),
            },
        )
    }

    fn toggle_current(&mut self) {
        if let Some(path) = self.current().map(|e| e.path.clone())
            && !self.selected.remove(&path)
        {
            self.selected.insert(path);
        }
    }

    fn select_current(&mut self) {
        if let Some(path) = self.current().map(|e| e.path.clone()) {
            self.selected.insert(path);
        }
    }

    /// What an action works on: the selection, else the item under the
    /// cursor. In list order.
    fn targets(&self) -> Vec<PathBuf> {
        if self.selected.is_empty() {
            self.current()
                .map(|e| vec![e.path.clone()])
                .unwrap_or_default()
        } else {
            self.shown
                .iter()
                .map(|&i| &self.entries[i].path)
                .filter(|p| self.selected.contains(*p))
                .cloned()
                .collect()
        }
    }

    /// Ejects `drive`, leaving it first if Silverfish is in it.
    fn eject(&mut self, drive: Place) -> Task<Msg> {
        let leave = if self.folder.starts_with(&drive.path) {
            let home = self.home.clone();
            self.go(home, None)
        } else {
            Task::none()
        };
        self.show(Toast::plain(format!("Ejecting {}", drive.name)));
        let eject = Task::perform(
            async move {
                let path = drive.path.clone();
                let result = tokio::task::spawn_blocking(move || places::eject(&path))
                    .await
                    .unwrap_or_else(|e| Err(e.to_string()));
                (drive.name, result)
            },
            |(name, result)| Msg::Ejected(name, result),
        );
        // Leave first: a drive Silverfish is reading cannot go.
        leave.chain(eject)
    }

    fn in_bin(&self) -> bool {
        self.folder.starts_with(places::bin(&self.home))
    }

    /// Starts copying or moving `items` into the folder shown, on its own
    /// thread.
    fn start_transfer(&mut self, items: Vec<PathBuf>, mode: ops::Mode) -> Task<Msg> {
        let dest = self.folder.clone();
        self.start_transfer_into(items, mode, dest)
    }

    /// Lets go of dragged items over the folder under the pointer: moved
    /// there, or copied with Option held.
    fn drop_dragged(&mut self, items: Vec<PathBuf>) -> Task<Msg> {
        let Some(target) = self.hover.clone().filter(|p| p.is_dir()) else {
            return Task::none();
        };
        // Onto itself, or where they already are: nothing to do.
        if items.contains(&target) || items.iter().all(|i| i.parent() == Some(target.as_path())) {
            return Task::none();
        }
        let mode = if self.alt {
            ops::Mode::Copy
        } else {
            ops::Mode::Move
        };
        self.selected.clear();
        self.start_transfer_into(items, mode, target)
    }

    /// Starts copying or moving `items` into `dest`, on its own thread.
    fn start_transfer_into(
        &mut self,
        items: Vec<PathBuf>,
        mode: ops::Mode,
        dest: PathBuf,
    ) -> Task<Msg> {
        if items.is_empty() {
            return Task::none();
        }
        if self.transfer.is_some() {
            self.show(Toast::plain("One at a time: wait for this one to finish"));
            return Task::none();
        }
        let cancel = Arc::new(AtomicBool::new(false));
        self.transfer = Some(Transfer {
            mode,
            count: items.len(),
            progress: ops::Progress::default(),
            cancel: cancel.clone(),
            dest: dest.clone(),
        });
        let (tx, rx) = iced::futures::channel::mpsc::unbounded();
        std::thread::spawn(move || {
            // A few updates a second are plenty to draw.
            let mut told = Instant::now();
            let result = ops::transfer(&items, &dest, mode, &cancel, |p| {
                if told.elapsed() >= Duration::from_millis(80) {
                    told = Instant::now();
                    let _ = tx.unbounded_send(TransferEvent::Progress(p));
                }
            });
            let _ = tx.unbounded_send(TransferEvent::Done(result));
        });
        Task::run(rx, Msg::Transfer)
    }

    fn transfer_done(&mut self, result: ops::Outcome) -> Task<Msg> {
        let Some(transfer) = self.transfer.take() else {
            return Task::none();
        };
        let (copying, copied) = match transfer.mode {
            ops::Mode::Copy => ("copy", "Copied"),
            ops::Mode::Move => ("move", "Moved"),
        };
        let placed = match result {
            Ok(placed) => {
                self.show(Toast::with_hint(
                    format!("{copied} {}", count_items(placed.len())),
                    "z to undo",
                ));
                placed
            }
            Err((placed, ops::Stopped::Cancelled)) => {
                self.show(Toast::plain(format!(
                    "Stopped; {} of {} done",
                    placed.len(),
                    transfer.count
                )));
                placed
            }
            Err((placed, ops::Stopped::Failed(e))) => {
                eprintln!("silverfish: {copying}: {e}");
                self.show(Toast::plain(format!("Could not {copying}: {e}")));
                placed
            }
        };
        if transfer.dest == self.folder {
            self.select_next = placed.first().map(|(_, to)| to.clone());
        }
        // What did happen can be taken back, even when it stopped halfway.
        match transfer.mode {
            ops::Mode::Move => {
                let moved: Vec<_> = placed.into_iter().filter(|(from, to)| from != to).collect();
                if !moved.is_empty() {
                    self.remember(ops::Done::Moved(moved));
                }
            }
            ops::Mode::Copy => {
                if !placed.is_empty() {
                    self.remember(ops::Done::Copied(
                        placed.into_iter().map(|(_, to)| to).collect(),
                    ));
                }
            }
        }
        self.load()
    }

    /// Drops what Space carried into the folder shown.
    fn drop_grab(&mut self) -> Task<Msg> {
        let Some(grab) = self.grab.take() else {
            return Task::none();
        };
        if grab.from == self.folder {
            // Put back where it was.
            return Task::none();
        }
        self.selected.clear();
        self.start_transfer(grab.items, ops::Mode::Move)
    }

    fn act(&mut self, action: Action) -> Task<Msg> {
        if action != Action::Delete {
            self.delete_pending = None;
        }
        match action {
            Action::Move { step, extend } => {
                if self.shown.is_empty() {
                    return Task::none();
                }
                if extend {
                    self.select_current();
                }
                let last = self.shown.len() as isize - 1;
                self.cursor = (self.cursor as isize + step).clamp(0, last) as usize;
                if extend {
                    self.select_current();
                }
                self.reveal()
            }
            Action::Up => match self.folder.parent() {
                Some(parent) => {
                    let came_from = self.folder.clone();
                    self.slide_next = Some(-1.0);
                    self.go(parent.to_path_buf(), Some(came_from))
                }
                None => Task::none(),
            },
            Action::Into => match self.current() {
                Some(entry) if entry.is_folder() => self.act(Action::Enter),
                _ => Task::none(),
            },
            Action::Enter => {
                let Some(entry) = self.current().cloned() else {
                    return Task::none();
                };
                match entry.kind {
                    Kind::Folder => {
                        self.slide_next = Some(1.0);
                        self.go(entry.path, None)
                    }
                    Kind::File => {
                        let peeker = self.peeker.clone();
                        self.hand_over(&entry, |path| peeker.peek(path))
                    }
                    Kind::Broken => {
                        self.show(Toast::plain("This link points nowhere"));
                        Task::none()
                    }
                }
            }
            Action::OpenDefault => match self.current().cloned() {
                Some(entry) => self.hand_over(&entry, open::default_app),
                // The bin needs Full Disk Access: o opens where it is given.
                None if self.problem.is_some() && self.in_bin() => {
                    if let Err(e) = open::full_disk_access_settings() {
                        eprintln!("silverfish: opening settings: {e}");
                    }
                    Task::none()
                }
                None => Task::none(),
            },
            Action::Filter => {
                if self.filter.is_none() {
                    self.filter = Some(String::new());
                }
                self.filter_focused = true;
                operation::focus(FILTER_ID)
            }
            Action::GoTo => {
                let mut path = self.folder.to_string_lossy().into_owned();
                if !path.ends_with('/') {
                    path.push('/');
                }
                self.path_input = Some(path);
                Task::batch([
                    operation::focus(PATH_ID),
                    operation::move_cursor_to_end(PATH_ID),
                ])
            }
            Action::Favourite(i) => match self.favourites.get(i) {
                Some(place) => {
                    let path = place.path.clone();
                    self.go(path, None)
                }
                None => Task::none(),
            },
            Action::ToggleHidden => {
                self.show_hidden = !self.show_hidden;
                // A folder's preview shows hidden items or not, too.
                self.preview_wanted = None;
                let keep = self.current().map(|e| e.path.clone());
                self.refilter(keep.as_deref());
                self.show(Toast::plain(if self.show_hidden {
                    "Showing hidden items"
                } else {
                    "Hiding hidden items"
                }));
                self.reveal()
            }
            Action::Escape => {
                if self.rename.take().is_some() {
                } else if let Some(transfer) = &self.transfer {
                    transfer.cancel.store(true, Ordering::Relaxed);
                } else if self.grab.take().is_some() {
                    self.show(Toast::plain("Put back"));
                } else if self.path_input.take().is_some() {
                } else if self.filter.is_some() {
                    self.filter = None;
                    self.filter_focused = false;
                    let keep = self.current().map(|e| e.path.clone());
                    self.refilter(keep.as_deref());
                    return self.reveal();
                } else {
                    self.selected.clear();
                }
                Task::none()
            }
            Action::PutBack => {
                if !self.in_bin() {
                    return Task::none();
                }
                let targets = self.targets();
                if targets.is_empty() {
                    return Task::none();
                }
                let home = self.home.clone();
                Task::perform(
                    async move {
                        tokio::task::spawn_blocking(move || bin::put_back(&targets, &home))
                            .await
                            .unwrap_or_else(|e| Err(e.to_string()))
                    },
                    Msg::PutBack,
                )
            }
            Action::Eject => {
                let Some(drive) = places::containing(&self.locations, &self.folder)
                    .filter(|p| p.removable())
                    .cloned()
                else {
                    self.show(Toast::plain("This folder is not on a drive that ejects"));
                    return Task::none();
                };
                self.eject(drive)
            }
            Action::Undo => {
                // One at a time: a later change may depend on an earlier.
                if self.undoing {
                    return Task::none();
                }
                let Some(done) = self.history.pop() else {
                    self.show(Toast::plain("Nothing to undo"));
                    return Task::none();
                };
                if self.transfer.is_some() {
                    self.history.push(done);
                    self.show(Toast::plain("One at a time: wait for this one to finish"));
                    return Task::none();
                }
                let home = self.home.clone();
                self.undoing = true;
                Task::perform(
                    async move {
                        tokio::task::spawn_blocking(move || ops::undo(done, &home))
                            .await
                            .unwrap_or_else(|e| Err(e.to_string()))
                    },
                    Msg::Undone,
                )
            }
            Action::Find => {
                self.filter = None;
                self.filter_focused = false;
                self.rename = None;
                self.finder = Some(find::Finder::start(self.folder.clone(), self.show_hidden));
                self.find_scroll = Scroll {
                    offset: 0.0,
                    ..self.find_scroll
                };
                operation::focus(FIND_ID)
            }
            Action::Sort => {
                self.details_open = None;
                self.sort_open = match self.sort_open {
                    Some(_) => None,
                    None => Some(Instant::now()),
                };
                Task::none()
            }
            Action::Details => {
                self.sort_open = None;
                self.details_open = match self.details_open {
                    Some(_) => None,
                    None => Some(Instant::now()),
                };
                Task::none()
            }
            Action::Edit => {
                let Some(entry) = self.current().cloned() else {
                    return Task::none();
                };
                let Some(editor) = self.editor.clone() else {
                    self.show(Toast::plain("No editor found; set one in the config"));
                    return Task::none();
                };
                if entry.kind == Kind::File && !preview::is_text(&entry.path) {
                    self.show(Toast::with_hint(
                        "This is not a text file",
                        "o opens it in its app",
                    ));
                    return Task::none();
                }
                let folder = self.folder.clone();
                self.hand_over(&entry, |path| editor.edit(path, &folder))
            }
            Action::Rename => {
                let Some(entry) = self.current() else {
                    return Task::none();
                };
                self.rename = Some((entry.path.clone(), entry.name.clone()));
                Task::batch([
                    operation::focus(RENAME_ID),
                    operation::move_cursor_to_end(RENAME_ID),
                ])
            }
            Action::NewFolder => match ops::new_folder(&self.folder) {
                Ok(path) => {
                    self.remember(ops::Done::Made(path.clone()));
                    let name = folder_name(&path);
                    self.select_next = Some(path.clone());
                    self.rename = Some((path, name));
                    self.focus_rename = true;
                    self.selected.clear();
                    self.load()
                }
                Err(e) => {
                    self.show(Toast::plain(format!("Could not make a folder: {e}")));
                    Task::none()
                }
            },
            Action::Delete => {
                let targets = self.targets();
                if targets.is_empty() {
                    return Task::none();
                }
                if self.in_bin() {
                    self.delete_pending = None;
                    self.show(Toast::plain("This is already in the bin"));
                    return Task::none();
                }
                if self.delete_pending.as_ref() != Some(&targets) {
                    self.delete_pending = Some(targets);
                    return Task::none();
                }
                self.delete_pending = None;
                let home = self.home.clone();
                Task::perform(
                    async move {
                        tokio::task::spawn_blocking(move || {
                            bin::to_bin(&targets, &home).map(|binned| (targets, binned))
                        })
                        .await
                        .unwrap_or_else(|e| Err(e.to_string()))
                    },
                    Msg::Binned,
                )
            }
            Action::Copy => {
                let targets = self.targets();
                if targets.is_empty() {
                    return Task::none();
                }
                self.show(Toast::with_hint(
                    format!("Copied {}", count_items(targets.len())),
                    "p to paste",
                ));
                self.clipboard = Some(targets);
                Task::none()
            }
            Action::Paste => match self.clipboard.clone() {
                Some(items) => self.start_transfer(items, ops::Mode::Copy),
                None => {
                    self.show(Toast::with_hint("Nothing to paste", "y to copy"));
                    Task::none()
                }
            },
        }
    }

    /// Hands `entry` to another app with `how`, saying so if that fails.
    fn hand_over(
        &mut self,
        entry: &Entry,
        how: impl FnOnce(&Path) -> std::io::Result<()>,
    ) -> Task<Msg> {
        if entry.kind == Kind::Broken {
            self.show(Toast::plain("This link points nowhere"));
        } else if let Err(e) = how(&entry.path) {
            eprintln!("silverfish: opening {}: {e}", entry.path.display());
            self.show(Toast::plain("Could not open it"));
        }
        Task::none()
    }

    fn key(&mut self, event: keyboard::Event) -> Task<Msg> {
        let typing = self.path_input.is_some()
            || self.rename.is_some()
            || self.finder.is_some()
            || (self.filter.is_some() && self.filter_focused);
        match event {
            keyboard::Event::ModifiersChanged(modifiers) => {
                // Option held while dropping dragged items copies them.
                self.alt = modifiers.alt();
                Task::none()
            }
            keyboard::Event::KeyPressed {
                key: Key::Named(Named::Space),
                repeat,
                ..
            } if !typing => {
                if let Some(used) = &mut self.shift {
                    *used = true;
                }
                self.delete_pending = None;
                if !repeat && self.grab.is_none() {
                    let items = self.targets();
                    if !items.is_empty() {
                        self.grab = Some(Grab {
                            items,
                            from: self.folder.clone(),
                            since: Instant::now(),
                            y: self.cursor_top(),
                        });
                    }
                }
                Task::none()
            }
            keyboard::Event::KeyReleased {
                key: Key::Named(Named::Space),
                ..
            } => self.drop_grab(),
            keyboard::Event::KeyPressed {
                key: Key::Named(Named::Shift),
                repeat,
                ..
            } => {
                if !repeat && !typing {
                    self.shift = Some(false);
                }
                Task::none()
            }
            keyboard::Event::KeyReleased {
                key: Key::Named(Named::Shift),
                ..
            } => {
                if self.shift.take() == Some(false) {
                    self.toggle_current();
                }
                Task::none()
            }
            keyboard::Event::KeyPressed {
                modified_key,
                modifiers,
                ..
            } => {
                if let Some(used) = &mut self.shift {
                    *used = true;
                }
                // Finding: the field takes the typing; arrows (or Ctrl and
                // j/k, n/p) move through the results.
                if self.finder.is_some() {
                    let ctrl = modifiers.control();
                    let step = match modified_key.as_ref() {
                        Key::Named(Named::ArrowDown) => 1,
                        Key::Named(Named::ArrowUp) => -1,
                        Key::Character("j" | "n") if ctrl => 1,
                        Key::Character("k" | "p") if ctrl => -1,
                        Key::Named(Named::Escape) => {
                            self.finder = None;
                            self.preview_wanted = None;
                            return Task::none();
                        }
                        _ => return Task::none(),
                    };
                    if let Some(finder) = &mut self.finder {
                        finder.step(step);
                    }
                    return self.reveal_found();
                }
                if modifiers.command() || modifiers.control() {
                    return Task::none();
                }
                // The sort panel takes its letters (the same again turns the
                // order around); Esc closes it, any other key closes it and
                // does what it does.
                if self.sort_open.is_some() && !typing {
                    match modified_key.as_ref() {
                        Key::Named(Named::Escape) => {
                            self.sort_open = None;
                            return Task::none();
                        }
                        Key::Character(letter) => {
                            if let Some(by) = sort::By::for_letter(letter) {
                                self.sort = self.sort.pick(by);
                                self.resort();
                                self.sort_open = Some(Instant::now());
                                return self.reveal();
                            }
                        }
                        _ => {}
                    }
                    self.sort_open = None;
                }
                // The open panel takes its letters; i or Esc closes it, and
                // any other key closes it and does what it does.
                if self.details_open.is_some() && !typing {
                    match modified_key.as_ref() {
                        Key::Named(Named::Escape) | Key::Character("i") => {
                            self.details_open = None;
                            return Task::none();
                        }
                        Key::Character(letter) => {
                            if let Some(column) = details::Column::for_letter(letter) {
                                self.toggle_column(column);
                                // Still choosing: it stays a while longer.
                                self.details_open = Some(Instant::now());
                                return Task::none();
                            }
                        }
                        _ => {}
                    }
                    self.details_open = None;
                }
                let action = action_for(modified_key.as_ref(), modifiers.shift());
                // Any key but d again takes back the question.
                if action != Some(Action::Delete) {
                    self.delete_pending = None;
                }
                match action {
                    // While typing a path only Escape is a key; the filter
                    // still lets the arrows move through what it shows.
                    Some(Action::Escape) => self.act(Action::Escape),
                    Some(action @ Action::Move { .. })
                        if self.path_input.is_none()
                            && matches!(
                                modified_key.as_ref(),
                                Key::Named(Named::ArrowDown | Named::ArrowUp)
                            ) =>
                    {
                        self.act(action)
                    }
                    Some(action) if !typing => self.act(action),
                    _ => Task::none(),
                }
            }
            _ => Task::none(),
        }
    }

    fn update(&mut self, msg: Msg) -> Task<Msg> {
        let task = self.handle(msg);
        Task::batch([task, self.refresh_preview()])
    }

    /// Starts making the preview when the item under the cursor changed.
    fn refresh_preview(&mut self) -> Task<Msg> {
        let entry = self.focused().cloned();
        let wanted = entry.as_ref().map(|e| e.path.clone());
        if wanted == self.preview_wanted {
            return Task::none();
        }
        self.preview_wanted = wanted;
        let Some(entry) = entry else {
            self.preview = None;
            return Task::none();
        };
        let show_hidden = self.show_hidden;
        // Counts previews asked for, so a slow one can tell it is stale.
        let number = self.previews.fetch_add(1, Ordering::Relaxed) + 1;
        let wanted = self.previews.clone();
        Task::perform(
            async move {
                let path = entry.path.clone();
                let made = tokio::task::spawn_blocking(move || {
                    preview::make(&entry, show_hidden, || {
                        wanted.load(Ordering::Relaxed) == number
                    })
                })
                .await
                .unwrap_or(Preview::Nothing);
                (path, made)
            },
            |(path, made)| Msg::Previewed(path, Box::new(made)),
        )
    }

    fn handle(&mut self, msg: Msg) -> Task<Msg> {
        match msg {
            // Screenshot windows open in front of whatever someone is
            // typing into: only the keys typed for them count.
            Msg::Key(_) if cfg!(feature = "screenshot") => {}
            Msg::Key(event) => return self.key(event),
            Msg::Loaded(number, result) => {
                if number == self.loading {
                    return self.loaded(result);
                }
            }
            Msg::Go(path) => return self.go(path, None),
            Msg::Click(i) => {
                self.filter_focused = false;
                self.delete_pending = None;
                if self.rename.as_ref().is_some_and(|(path, _)| {
                    self.shown.get(i).map(|&e| &self.entries[e].path) != Some(path)
                }) {
                    self.rename = None;
                }
                if i < self.shown.len() {
                    self.cursor = i;
                    // Pressed on something selected: all of it can be dragged.
                    let items = match self.current() {
                        Some(e) if self.selected.contains(&e.path) => self.targets(),
                        Some(e) => vec![e.path.clone()],
                        None => Vec::new(),
                    };
                    self.drag = (!items.is_empty()).then(|| Drag {
                        items,
                        start: None,
                        at: iced::Point::ORIGIN,
                        active: false,
                        since: Instant::now(),
                    });
                }
            }
            Msg::DoubleClick(i) => {
                self.filter_focused = false;
                if i < self.shown.len() {
                    self.cursor = i;
                    return self.act(Action::Enter);
                }
            }
            Msg::Scrolled(viewport) => self.scroll.update(&viewport),
            Msg::FilterChanged(query) => {
                self.filter = Some(query);
                // The best match is the first: the cursor goes to the top.
                self.refilter(None);
                return self.reveal();
            }
            Msg::FilterSubmit => return self.act(Action::Enter),
            Msg::PathChanged(path) => self.path_input = Some(path),
            Msg::PathSubmit => {
                let Some(typed) = self.path_input.clone() else {
                    return Task::none();
                };
                let path = fs::expand(typed.trim(), &self.home);
                if path.is_dir() {
                    self.path_input = None;
                    return self.go(path, None);
                } else if path.exists()
                    && let Some(parent) = path.parent()
                {
                    self.path_input = None;
                    let parent = parent.to_path_buf();
                    return self.go(parent, Some(path));
                }
                self.show(Toast::plain("Nothing is at that path"));
            }
            Msg::DragWindow => {
                if let Some(id) = self.window {
                    return window::drag(id);
                }
            }
            Msg::WindowOpened(id) => {
                self.window = Some(id);
                #[cfg(feature = "screenshot")]
                let shoot = dusk::screenshot::after_open(id, "SILVERFISH");
                #[cfg(not(feature = "screenshot"))]
                let shoot = Task::none();
                #[cfg(target_os = "macos")]
                let hide = dusk::window::hide_window_buttons(id).map(Msg::ButtonsHidden);
                #[cfg(not(target_os = "macos"))]
                let hide = Task::none();
                return Task::batch([hide, shoot]);
            }
            Msg::ButtonsHidden(count) => {
                if count != 3 {
                    eprintln!("silverfish: hid {count} of 3 window buttons");
                }
            }
            Msg::Focus(focused) => {
                // A Shift or Space released in another app never reaches
                // us: going away lets go of them. (Screenshots run in the
                // background, holding keys typed for them.)
                if !focused && !cfg!(feature = "screenshot") {
                    self.shift = None;
                    self.grab = None;
                }
                if focused {
                    // Things may have changed while away.
                    self.preview_wanted = None;
                    self.locations = places::locations(&self.home);
                    return self.load();
                }
            }
            Msg::RenameChanged(name) => {
                if let Some((_, typed)) = &mut self.rename {
                    *typed = name;
                }
            }
            Msg::RenameSubmit => {
                let Some((path, name)) = self.rename.take() else {
                    return Task::none();
                };
                match ops::rename(&path, &name) {
                    Ok(renamed) => {
                        self.selected.remove(&path);
                        if renamed != path {
                            self.remember(ops::Done::Renamed {
                                from: path.clone(),
                                to: renamed.clone(),
                            });
                        }
                        self.select_next = Some(renamed);
                        return self.load();
                    }
                    Err(e) => {
                        // Keep typing: the name stays for another try.
                        self.rename = Some((path, name));
                        self.show(Toast::plain(e));
                    }
                }
            }
            Msg::Binned(result) => {
                match result {
                    Ok((originals, binned)) => {
                        self.selected.clear();
                        self.show(Toast::with_hint(
                            format!("Moved {} to the bin", count_items(originals.len())),
                            "z to undo",
                        ));
                        self.remember(ops::Done::Binned { originals, binned });
                    }
                    Err(e) => {
                        eprintln!("silverfish: bin: {e}");
                        self.show(Toast::plain(format!("Could not move to the bin: {e}")));
                    }
                }
                return self.load();
            }
            Msg::Transfer(TransferEvent::Progress(progress)) => {
                if let Some(transfer) = &mut self.transfer {
                    transfer.progress = progress;
                }
            }
            Msg::Transfer(TransferEvent::Done(result)) => return self.transfer_done(result),
            Msg::Changed => {
                self.preview_wanted = None;
                return self.load();
            }
            Msg::DrivesChanged => self.locations = places::locations(&self.home),
            Msg::PutBack(result) => {
                match result {
                    Ok(placed) => {
                        self.selected.clear();
                        let to = placed
                            .first()
                            .and_then(|p| p.parent())
                            .map(folder_name)
                            .unwrap_or_default();
                        self.show(Toast::plain(match placed.len() {
                            1 => format!("Put back in {to}"),
                            n => format!("Put back {n} items"),
                        }));
                    }
                    Err(e) => self.show(Toast::plain(e)),
                }
                return self.load();
            }
            Msg::Ejected(name, result) => {
                self.locations = places::locations(&self.home);
                match result {
                    Ok(()) => self.show(Toast::plain(format!("{name} can be unplugged"))),
                    Err(e) => {
                        eprintln!("silverfish: eject {name}: {e}");
                        self.show(Toast::plain(format!("Could not eject {name}: {e}")));
                    }
                }
            }
            Msg::Act(action) => return self.act(action),
            Msg::Resized(size) => {
                self.width = size.width;
                self.height = size.height;
            }
            Msg::ParentLoaded(path, read) => {
                if self.folder.parent() == Some(path.as_path()) {
                    let mut entries = read.unwrap_or_default();
                    self.sort.apply(&mut entries);
                    self.parent = Some((path, entries));
                }
            }
            Msg::Pointer(at) => {
                if let Some(drag) = &mut self.drag {
                    let start = *drag.start.get_or_insert(at);
                    drag.at = at;
                    if !drag.active && start.distance(at) > DRAG_START {
                        drag.active = true;
                        drag.since = Instant::now();
                    }
                }
            }
            Msg::Released => {
                if let Some(drag) = self.drag.take()
                    && drag.active
                {
                    return self.drop_dragged(drag.items);
                }
            }
            Msg::Hover(path) => self.hover = path,
            Msg::FilesHovered => self.files_hovering = true,
            Msg::FilesLeft => self.files_hovering = false,
            Msg::FileDropped(path) => {
                self.files_hovering = false;
                self.incoming.push(path);
                // Each file comes on its own; wait a moment for the rest.
                if self.incoming.len() == 1 {
                    return Task::perform(
                        async { tokio::time::sleep(Duration::from_millis(80)).await },
                        |()| Msg::DropIncoming,
                    );
                }
            }
            Msg::DropIncoming => {
                let items = std::mem::take(&mut self.incoming);
                // From another app, files are copied in: the originals stay.
                return self.start_transfer(items, ops::Mode::Copy);
            }
            Msg::Reveal(path) => {
                if let Some(folder) = path.parent().map(Path::to_path_buf) {
                    return self.go(folder, Some(path));
                }
            }
            Msg::Undone(result) => {
                self.undoing = false;
                match result {
                    Ok((what, select)) => {
                        self.show(Toast::plain(what));
                        if let Some(select) = select {
                            let folder = select.parent().map(Path::to_path_buf);
                            if folder.as_deref() == Some(self.folder.as_path()) {
                                self.select_next = Some(select);
                            } else if let Some(folder) = folder {
                                // Back where it was: go there to show it.
                                return self.go(folder, Some(select));
                            }
                        }
                    }
                    Err(e) => self.show(Toast::plain(e)),
                }
                return self.load();
            }
            Msg::FindChanged(query) => {
                if let Some(finder) = &mut self.finder {
                    finder.set_query(query);
                }
                return self.reveal_found();
            }
            Msg::FindScrolled(viewport) => self.find_scroll.update(&viewport),
            Msg::FindClick(i) => {
                if let Some(finder) = &mut self.finder {
                    finder.cursor = i;
                    finder.step(0);
                }
            }
            Msg::FindSubmit => {
                let Some(path) = self.finder.as_ref().and_then(|f| f.path(f.cursor)) else {
                    return Task::none();
                };
                self.finder = None;
                return if path.is_dir() {
                    self.go(path, None)
                } else {
                    let folder = path.parent().map(Path::to_path_buf).unwrap_or_default();
                    self.go(folder, Some(path))
                };
            }
            Msg::EjectDrive(path) => {
                if let Some(drive) = self.locations.iter().find(|p| p.path == path).cloned() {
                    return self.eject(drive);
                }
            }
            Msg::Previewed(path, made) => {
                if self.preview_wanted.as_ref() == Some(&path) {
                    // The same item's preview made again (after a change on
                    // disk) does not fade in again.
                    if self.preview.as_ref().map(|(p, _)| p) != Some(&path) {
                        self.previewed_at = Instant::now();
                    }
                    let mut made = *made;
                    if let Preview::Folder(Ok((items, _))) = &mut made {
                        self.sort.apply(items);
                    }
                    self.preview = Some((path, made));
                }
            }
            Msg::Frame(now) => {
                if let Some(finder) = &mut self.finder {
                    finder.tick();
                }
                if self
                    .details_open
                    .is_some_and(|since| now.saturating_duration_since(since) >= DETAILS_HINT)
                {
                    self.details_open = None;
                }
                if self
                    .sort_open
                    .is_some_and(|since| now.saturating_duration_since(since) >= DETAILS_HINT)
                {
                    self.sort_open = None;
                }
                let elapsed = now.saturating_duration_since(self.now).as_secs_f32();
                self.now = now;
                // The carried card catches up with the cursor, quickly.
                let target = self.cursor_top();
                if let Some(grab) = &mut self.grab {
                    let step = (elapsed * 22.0).min(1.0);
                    grab.y += (target - grab.y) * step;
                }
                if self
                    .slide
                    .is_some_and(|(_, since)| now.saturating_duration_since(since) >= SLIDE)
                {
                    self.slide = None;
                }
                if let Some((toast, since)) = &self.toast
                    && now.saturating_duration_since(*since) >= toast.duration()
                {
                    self.toast = None;
                }
            }
        }
        Task::none()
    }

    /// Developer aid: `SILVERFISH_SCREENSHOT_KEYS=jjJ` types those keys
    /// once the first folder is read, to show the result.
    fn type_pending_keys(&mut self) -> Task<Msg> {
        let Some(keys) = self.pending_keys.take() else {
            return Task::none();
        };
        // Each one pressed (a space is held down and never let go, to
        // show carrying).
        // While finding, letters type into the field.
        let mut tasks = Vec::new();
        for c in keys.chars() {
            match &self.finder {
                Some(finder) => {
                    let query = format!("{}{c}", finder.query);
                    tasks.push(self.handle(Msg::FindChanged(query)));
                }
                // `@`: drag the item under the cursor partway over the
                // first folder, to show dragging.
                None if c == '@' => {
                    let cursor = self.cursor;
                    let folder = self
                        .entries
                        .iter()
                        .find(|e| e.is_folder())
                        .map(|e| e.path.clone());
                    for msg in [
                        Msg::Click(cursor),
                        Msg::Pointer(iced::Point::new(520.0, 200.0)),
                        Msg::Pointer(iced::Point::new(560.0, 140.0)),
                        Msg::Hover(folder),
                    ] {
                        tasks.push(self.handle(msg));
                    }
                }
                None => tasks.push(self.key(pressed(c))),
            }
        }
        Task::batch(tasks)
    }

    fn subscription(&self) -> Subscription<Msg> {
        let frames = if self.toast.is_some() || self.animating() {
            window::frames().map(Msg::Frame)
        } else {
            Subscription::none()
        };
        Subscription::batch([
            frames,
            event::listen_with(|event, status, _id| match (event, status) {
                (iced::Event::Keyboard(e), event::Status::Ignored) => Some(Msg::Key(e)),
                // Text fields take Escape just to unfocus themselves;
                // Silverfish still wants it to close them.
                (
                    iced::Event::Keyboard(
                        e @ keyboard::Event::KeyPressed {
                            key: Key::Named(Named::Escape),
                            ..
                        },
                    ),
                    event::Status::Captured,
                ) => Some(Msg::Key(e)),
                // A released Shift or Space must always arrive, or it would
                // seem held.
                (
                    iced::Event::Keyboard(
                        e @ keyboard::Event::KeyReleased {
                            key: Key::Named(Named::Shift | Named::Space),
                            ..
                        },
                    ),
                    _,
                ) => Some(Msg::Key(e)),
                (iced::Event::Window(window::Event::Focused), _) => Some(Msg::Focus(true)),
                (iced::Event::Window(window::Event::Resized(size)), _) => Some(Msg::Resized(size)),
                (iced::Event::Window(window::Event::FileHovered(_)), _) => Some(Msg::FilesHovered),
                (iced::Event::Window(window::Event::FilesHoveredLeft), _) => Some(Msg::FilesLeft),
                (iced::Event::Window(window::Event::FileDropped(path)), _) => {
                    Some(Msg::FileDropped(path))
                }
                (iced::Event::Keyboard(e @ keyboard::Event::ModifiersChanged(_)), _) => {
                    Some(Msg::Key(e))
                }
                (iced::Event::Window(window::Event::Unfocused), _) => Some(Msg::Focus(false)),
                _ => None,
            }),
            window::open_events().map(Msg::WindowOpened),
            if self.drag.is_some() {
                event::listen_with(|event, _status, _id| match event {
                    iced::Event::Mouse(iced::mouse::Event::CursorMoved { position }) => {
                        Some(Msg::Pointer(position))
                    }
                    iced::Event::Mouse(iced::mouse::Event::ButtonReleased(
                        iced::mouse::Button::Left,
                    )) => Some(Msg::Released),
                    _ => None,
                })
            } else {
                Subscription::none()
            },
            Subscription::run_with((self.folder.clone(), Watched::Folder), watch),
            Subscription::run_with((places::drives_folder(), Watched::Drives), watch),
        ])
    }

    /// Whether something is moving, and needs frames drawn.
    fn animating(&self) -> bool {
        let now = Instant::now();
        self.slide.is_some()
            || self.grab.is_some()
            || self.drag.as_ref().is_some_and(|d| d.active)
            || self.details_open.is_some()
            || self.sort_open.is_some()
            || self.finder.as_ref().is_some_and(find::Finder::busy)
            || now.saturating_duration_since(self.previewed_at) < FADE_IN
    }

    /// The top of the cursor's row, in the list's view.
    fn cursor_top(&self) -> f32 {
        self.cursor as f32 * ROW - self.scroll.offset
    }

    /// How far along `duration` it is since `since`, eased.
    fn progress(&self, since: Instant, duration: Duration) -> f32 {
        let elapsed = self
            .now
            .max(Instant::now())
            .saturating_duration_since(since);
        dusk::slide::ease_out(elapsed.as_secs_f32() / duration.as_secs_f32())
    }

    /// The pill for what is under way, if anything.
    fn held(&self) -> Option<Toast> {
        if let Some(t) = &self.transfer {
            let verb = match t.mode {
                ops::Mode::Copy => "Copying",
                ops::Mode::Move => "Moving",
            };
            let percent = (t.progress.done * 100)
                .checked_div(t.progress.total)
                .unwrap_or(0);
            return Some(Toast::with_hint(
                format!("{verb} {}  {percent}%", count_items(t.count)),
                "Esc to stop",
            ));
        }
        if let Some(grab) = &self.grab {
            let what = count_items(grab.items.len());
            let text = if grab.from == self.folder {
                format!("Carrying {what}")
            } else {
                format!("Release to move {what} into {}", folder_name(&self.folder))
            };
            return Some(Toast::with_hint(text, "Esc to put back"));
        }
        if let Some(pending) = &self.delete_pending {
            return Some(Toast::with_hint(
                format!("Move {} to the bin?", count_items(pending.len())),
                "d again",
            ));
        }
        None
    }

    fn view(&self) -> Element<'_, Msg> {
        let top = mouse_area(
            row![
                text(folder_name(&self.folder))
                    .size(20)
                    .font(style::display(Weight::Bold))
                    .wrapping(text::Wrapping::None),
                space::horizontal(),
                tool(Icon::Filter, "Filter", "/", Action::Filter),
                tool(Icon::NewFolder, "New folder", "n", Action::NewFolder),
                tool(
                    Icon::Hidden,
                    if self.show_hidden {
                        "Hide hidden items"
                    } else {
                        "Show hidden items"
                    },
                    ".",
                    Action::ToggleHidden,
                ),
            ]
            .spacing(4)
            .height(dusk::TOP_BAR)
            .align_y(Alignment::Center)
            .padding(iced::Padding::new(0.0).left(EDGE).right(4)),
        )
        .on_press(Msg::DragWindow);

        let preview = self.preview();
        // Something waiting (a copy, carried items, a question) holds its
        // pill in place; otherwise a toast floats by.
        let pill: Option<(Element<'_, Msg>, f32)> = match (self.held(), &self.toast) {
            (Some(held), _) => Some((held.pill(1.0), 1.0)),
            (None, Some((toast, since))) => {
                let alpha = toast.alpha(
                    self.now
                        .max(Instant::now())
                        .saturating_duration_since(*since),
                );
                Some((toast.pill(alpha), alpha))
            }
            (None, None) => None,
        };

        // The list and the preview are as wide as each other: entering a
        // folder moves its preview into the list's place, one column over.
        // The divider between a folder and its preview's folder moves with
        // them; a narrow window has no preview.
        let wide = self.shows_preview();
        let list = container(self.list())
            .width(Length::Fill)
            .height(Length::Fill);
        let columns = if wide {
            let between: Element<'_, Msg> =
                if self.focused().is_some_and(Entry::is_folder) && self.selected.len() <= 1 {
                    divider()
                } else {
                    space().width(1).into()
                };
            let mut columns = row![].spacing((GAP - 1.0) / 2.0);
            if self.shows_parent() {
                columns = columns.push(
                    container(self.parent_column())
                        .width(Length::Fill)
                        .height(Length::Fill),
                );
                columns = columns.push(divider());
            }
            columns
                .push(list)
                .push(between)
                .push(container(preview).width(Length::Fill).height(Length::Fill))
        } else {
            row![list]
        };
        let pitch = if self.shows_parent() { 3.0 } else { 2.0 };
        let columns: Element<'_, Msg> = match self.slide {
            Some((direction, since)) => {
                let left = 1.0 - self.progress(since, SLIDE);
                dusk::slide::slide(columns, move |bounds| {
                    // One column over; alone, the list comes part of the way.
                    let shift = if wide {
                        (bounds.width + GAP) / pitch
                    } else {
                        bounds.width * 0.35
                    };
                    iced::Vector::new(direction * left * shift, 0.0)
                })
                .into()
            }
            None => columns.into(),
        };
        let body = row![
            container(self.sidebar()).width(SIDEBAR_WIDTH),
            divider(),
            columns,
        ]
        .spacing(6)
        .height(Length::Fill);

        let window: Element<'_, Msg> = container(column![top, body, self.path_bar()].spacing(6))
            .padding([6, 10])
            .width(Length::Fill)
            .height(Length::Fill)
            .style(style::window)
            .into();
        // Dragged items float under the pointer.
        let window: Element<'_, Msg> = match &self.drag {
            Some(drag) if drag.active => {
                let lift = self.progress(drag.since, LIFT);
                iced::widget::stack![
                    window,
                    container(card_pile(&drag.items, lift)).padding(
                        iced::Padding::new(0.0)
                            .left(drag.at.x + 14.0)
                            .top(drag.at.y + 8.0)
                    ),
                ]
                .into()
            }
            _ => window,
        };
        let panel = match (self.details_open, self.sort_open) {
            (Some(since), _) => Some((since, true)),
            (None, Some(since)) => Some((since, false)),
            (None, None) => None,
        };
        if let Some((since, details)) = panel {
            let shown = self
                .now
                .max(Instant::now())
                .saturating_duration_since(since);
            let left = DETAILS_HINT.saturating_sub(shown);
            let alpha = (left.as_secs_f32() / DETAILS_FADE.as_secs_f32()).min(1.0);
            let panel = if details {
                self.details_panel(alpha)
            } else {
                self.sort_panel(alpha)
            };
            return iced::widget::stack![
                window,
                container(panel)
                    .width(Length::Fill)
                    .height(Length::Fill)
                    .align_x(Alignment::Center)
                    .align_y(Alignment::End)
                    .padding(iced::Padding::new(0.0).bottom(PATH_BAR + 10.0))
            ]
            .into();
        }
        // Messages sit at the bottom, in the middle.
        match pill {
            Some((pill, alpha)) => iced::widget::stack![
                window,
                container(pill)
                    .width(Length::Fill)
                    .height(Length::Fill)
                    .align_x(Alignment::Center)
                    .align_y(Alignment::End)
                    // Rises a little as it appears.
                    .padding(iced::Padding::new(0.0).bottom(2.0 + 4.0 * alpha))
            ]
            .into(),
            None => window,
        }
    }

    /// The folder above, quiet, with the folder shown marked; it is what
    /// `h` slides into the list's place.
    fn parent_column(&self) -> Element<'_, Msg> {
        let Some((path, entries)) = &self.parent else {
            return space().into();
        };
        if self.folder.parent() != Some(path.as_path()) {
            return space().into();
        }
        let shown: Vec<&Entry> = entries
            .iter()
            .filter(|e| self.show_hidden || !e.hidden)
            .collect();
        let here = shown.iter().position(|e| e.path == self.folder);
        // Enough rows to fill the column, starting so the folder shown is
        // in view.
        let rows = ((self.height - 140.0) / ROW).max(1.0) as usize;
        let start = here.map_or(0, |at| (at + 3).saturating_sub(rows));
        let palette = style::palette();
        let column = Column::with_children(shown.iter().skip(start).take(rows + 1).map(|entry| {
            let marked = Some(&entry.path) == Some(&self.folder);
            let background = if marked {
                style::mix(palette.window, palette.selected, 0.4)
            } else {
                palette.window
            };
            let color = if marked {
                style::text_color()
            } else if entry.hidden {
                style::faint()
            } else {
                style::muted()
            };
            let target = if entry.is_folder() {
                Msg::Go(entry.path.clone())
            } else {
                Msg::Reveal(entry.path.clone())
            };
            let background = if self.drop_target(&entry.path) {
                style::mix(palette.window, palette.accent, 0.35)
            } else {
                background
            };
            mouse_area(row_box(
                faded(text(display_name(entry)).size(14).color(color), background),
                background,
            ))
            .on_press(target)
            .on_enter(Msg::Hover(Some(entry.path.clone())))
            .on_exit(Msg::Hover(None))
            .into()
        }));
        container(column).height(Length::Fill).clip(true).into()
    }

    /// The columns, each with its letter, and whether it is shown.
    fn details_panel(&self, alpha: f32) -> Element<'_, Msg> {
        let rows = details::Column::ALL
            .into_iter()
            .map(|column| {
                (
                    column.letter(),
                    column.name().to_owned(),
                    None,
                    self.details.contains(&column),
                )
            })
            .collect();
        letter_panel("Details", "i or Esc to close", rows, alpha)
    }

    /// The orders, each with its letter; the one in use says which way.
    fn sort_panel(&self, alpha: f32) -> Element<'_, Msg> {
        let rows = sort::By::ALL
            .into_iter()
            .map(|by| {
                let on = self.sort.by == by;
                let way = on.then(|| by.direction(self.sort.reversed).to_owned());
                (by.letter(), by.name().to_owned(), way, on)
            })
            .collect();
        letter_panel("Sort", "again to turn around", rows, alpha)
    }

    fn sidebar(&self) -> Element<'_, Msg> {
        let here = places::containing(self.favourites.iter().chain(&self.locations), &self.folder);
        let section = |title: &'static str| {
            container(
                text(title)
                    .size(12)
                    .font(style::text(Weight::Semibold))
                    .color(style::faint()),
            )
            .padding(iced::Padding::new(0.0).left(EDGE).top(8).bottom(4))
        };
        let mut sidebar = Column::new().push(section("Favourites"));
        for (i, p) in self.favourites.iter().enumerate() {
            let place = self.place(p, here == Some(p));
            sidebar = sidebar.push(match KEYS.get(i) {
                Some(key) => hint(
                    place,
                    "Go here",
                    Some(key),
                    iced::widget::tooltip::Position::Right,
                ),
                None => place,
            });
        }
        sidebar = sidebar.push(space().height(10)).push(section("Locations"));
        for p in &self.locations {
            sidebar = sidebar.push(self.place(p, here == Some(p)));
        }
        scrollable(sidebar)
            .direction(scrollable::Direction::Vertical(
                scrollable::Scrollbar::hidden(),
            ))
            .height(Length::Fill)
            .into()
    }

    fn place<'a>(&'a self, place: &'a Place, active: bool) -> Element<'a, Msg> {
        let target = self.drop_target(&place.path);
        let color = if active {
            style::text_color()
        } else {
            style::muted()
        };
        let mut content = row![
            Icon::of_place(place.kind).view(16.0, color),
            one_line(text(&place.name).size(14).color(color)),
        ]
        .spacing(8)
        .align_y(Alignment::Center)
        .padding(iced::Padding::new(0.0).left(EDGE - 6.0).right(2));
        if place.removable() {
            content = content.push(hint(
                button(Icon::Eject.view(14.0, style::muted()))
                    .on_press(Msg::EjectDrive(place.path.clone()))
                    .padding(4)
                    .style(style::ghost),
                "Eject",
                Some("E"),
                iced::widget::tooltip::Position::Right,
            ));
        }
        mouse_area(
            container(content)
                .height(PLACE_ROW)
                .width(Length::Fill)
                .align_y(Alignment::Center)
                .style(move |_theme: &Theme| container::Style {
                    background: if target {
                        Some(
                            style::mix(style::palette().window, style::palette().accent, 0.35)
                                .into(),
                        )
                    } else {
                        active.then(|| style::palette().selected.into())
                    },
                    border: iced::Border::default().rounded(8),
                    ..container::Style::default()
                }),
        )
        .on_press(Msg::Go(place.path.clone()))
        .on_enter(Msg::Hover(Some(place.path.clone())))
        .on_exit(Msg::Hover(None))
        .into()
    }

    fn list(&self) -> Element<'_, Msg> {
        if let Some(finder) = &self.finder {
            return self.finder_view(finder);
        }
        let mut list = Column::new().spacing(6);
        let columns = self.fitting_columns();
        if !columns.is_empty() {
            let mut header = row![space::horizontal()].spacing(12);
            for column in &columns {
                header = header.push(cell(
                    *column,
                    text(column.name()).size(11).color(style::faint()),
                ));
            }
            list = list.push(container(header).padding([0, 10]));
        }
        if let Some(query) = &self.filter {
            list = list.push(
                text_input("Filter this folder", query)
                    .id(FILTER_ID)
                    .on_input(Msg::FilterChanged)
                    .on_submit(Msg::FilterSubmit)
                    .padding([6.0, 10.0])
                    .size(14)
                    .style(style::search),
            );
        }
        let quiet = |message: String| -> Element<'_, Msg> {
            container(text(message).size(13).color(style::muted()))
                .padding(iced::Padding::new(8.0).left(10))
                .height(Length::Fill)
                .into()
        };
        let items: Element<'_, Msg> = if let Some(problem) = &self.problem {
            quiet(problem.clone())
        } else if self.shown.is_empty() {
            quiet(if self.filter.as_deref().is_some_and(|q| !q.is_empty()) {
                "Nothing matches".into()
            } else if self.entries.is_empty() {
                "Empty folder".into()
            } else {
                "Only hidden items; . shows them".into()
            })
        } else {
            scrollable(list::rows(self.shown.len(), ROW, &self.scroll, |i| {
                self.item(i)
            }))
            .id(LIST_ID)
            .on_scroll(Msg::Scrolled)
            .direction(scrollable::Direction::Vertical(
                scrollable::Scrollbar::hidden(),
            ))
            .height(Length::Fill)
            .into()
        };
        let items = match &self.grab {
            Some(grab) => self.carrying(grab, items),
            None if self.files_hovering => self.drop_zone(items),
            None => items,
        };
        list.push(items).into()
    }

    /// Whether the window is wide enough for the preview.
    fn shows_preview(&self) -> bool {
        self.width >= NARROW
    }

    /// Whether it is wide enough for the folder above too.
    fn shows_parent(&self) -> bool {
        self.width >= WIDE
    }

    /// The detail columns that fit beside a name, in order: the rest are
    /// left out until the window is wider.
    fn fitting_columns(&self) -> Vec<details::Column> {
        // The window's padding, the sidebar and its divider, the rows' own
        // padding.
        let mut room = self.width - 20.0 - SIDEBAR_WIDTH - 13.0;
        if self.shows_parent() {
            room = (room - 2.0 * GAP) / 3.0;
        } else if self.shows_preview() {
            room = (room - GAP) / 2.0;
        }
        room -= 20.0 + NAME_ROOM;
        let mut fits = Vec::new();
        for column in &self.details {
            room -= column.width() + 12.0;
            if room < 0.0 {
                break;
            }
            fits.push(*column);
        }
        fits
    }

    /// Puts what is shown in the order picked, the cursor staying on its
    /// item.
    fn resort(&mut self) {
        let keep = self.current().map(|e| e.path.clone());
        self.sort.apply(&mut self.entries);
        if let Some((_, entries)) = &mut self.parent {
            self.sort.apply(entries);
        }
        if let Some((_, Preview::Folder(Ok((items, _))))) = &mut self.preview {
            self.sort.apply(items);
        }
        self.refilter(keep.as_deref());
    }

    /// Keeps `done` for `z`; the oldest go after a while.
    fn remember(&mut self, done: ops::Done) {
        const KEPT: usize = 50;
        if self.history.len() == KEPT {
            self.history.remove(0);
        }
        self.history.push(done);
    }

    fn toggle_column(&mut self, column: details::Column) {
        if let Some(at) = self.details.iter().position(|c| *c == column) {
            self.details.remove(at);
        } else {
            self.details.push(column);
            details::tidy(&mut self.details);
        }
    }

    /// Whether carried items (or files from another app) would be dropped
    /// into the folder shown.
    fn dropping(&self) -> bool {
        self.files_hovering || self.grab.as_ref().is_some_and(|g| g.from != self.folder)
    }

    /// Whether dragged items would land in the folder at `path`, under the
    /// pointer.
    fn drop_target(&self, path: &Path) -> bool {
        self.drag
            .as_ref()
            .is_some_and(|d| d.active && !d.items.iter().any(|i| i == path))
            && self.hover.as_deref() == Some(path)
            && path.is_dir()
    }

    /// The colour behind the list's rows: tinted while it is where carried
    /// items will land.
    fn list_background(&self) -> Color {
        let palette = style::palette();
        if self.dropping() {
            style::mix(palette.window, palette.accent, 0.05)
        } else {
            palette.window
        }
    }

    /// The list while carrying: the items float over it on a card, and a
    /// list they would be dropped into is outlined.
    fn carrying<'a>(&'a self, grab: &'a Grab, items: Element<'a, Msg>) -> Element<'a, Msg> {
        let lift = self.progress(grab.since, LIFT);
        let top = (grab.y + ROW * 0.5 * lift).max(0.0);
        let floating = container(card_pile(&grab.items, lift))
            .padding(iced::Padding::new(0.0).top(top).left(10.0 + 26.0 * lift))
            .width(Length::Fill)
            .height(Length::Fill);
        iced::widget::stack![self.drop_zone(items), floating].into()
    }

    /// The list, outlined and tinted when what is carried (or dragged in
    /// from another app) will land in it.
    fn drop_zone<'a>(&self, items: Element<'a, Msg>) -> Element<'a, Msg> {
        let palette = style::palette();
        let target = self.dropping();
        let tint = self.list_background();
        container(items)
            .padding(if target { 3 } else { 0 })
            .width(Length::Fill)
            .height(Length::Fill)
            .style(move |_theme: &Theme| container::Style {
                background: target.then(|| tint.into()),
                border: iced::Border {
                    color: if target {
                        Color {
                            a: 0.6,
                            ..palette.accent
                        }
                    } else {
                        Color::TRANSPARENT
                    },
                    width: 1.5,
                    radius: 10.0.into(),
                },
                ..container::Style::default()
            })
            .into()
    }

    /// The finder in the list's place: the field, how much matched, and
    /// the results with their matched letters lit.
    fn finder_view<'a>(&'a self, finder: &'a find::Finder) -> Element<'a, Msg> {
        let folder = folder_name(&finder.root);
        let field = text_input(&format!("Find below {folder}"), &finder.query)
            .id(FIND_ID)
            .on_input(Msg::FindChanged)
            .on_submit(Msg::FindSubmit)
            .padding([6.0, 10.0])
            .size(14)
            .style(style::search);
        let more = if finder.walking() {
            "\u{2009}\u{2026}"
        } else {
            ""
        };
        let status = if finder.query.is_empty() {
            format!("{} items{more}", group(finder.total()))
        } else {
            format!(
                "{} of {}{more}",
                group(finder.matched()),
                group(finder.total())
            )
        };
        let status = container(text(status).size(11).color(style::faint())).padding([0, 10]);
        let results: Element<'_, Msg> = if finder.query.is_empty() {
            container(
                text("Type a few letters of a name or a path")
                    .size(13)
                    .color(style::muted()),
            )
            .padding(iced::Padding::new(8.0).left(10))
            .into()
        } else if finder.count() == 0 {
            container(text("Nothing matches").size(13).color(style::muted()))
                .padding(iced::Padding::new(8.0).left(10))
                .into()
        } else {
            scrollable(list::rows(finder.count(), ROW, &self.find_scroll, |i| {
                self.found_row(finder, i)
            }))
            .id(FIND_LIST_ID)
            .on_scroll(Msg::FindScrolled)
            .direction(scrollable::Direction::Vertical(
                scrollable::Scrollbar::hidden(),
            ))
            .height(Length::Fill)
            .into()
        };
        column![field, status, results].spacing(6).into()
    }

    /// One result: the folders on the way muted, the name plain, the
    /// matched letters in the accent.
    fn found_row(&self, finder: &find::Finder, i: usize) -> Element<'_, Msg> {
        let palette = style::palette();
        let background = if i == finder.cursor {
            palette.selected
        } else {
            palette.window
        };
        let Some((path, matched)) = finder.row(i) else {
            return row_box(space(), background);
        };
        let trimmed = path.trim_end_matches('/');
        let name_starts = trimmed.rfind('/').map_or(0, |at| at + 1);
        let mut spans: Vec<text::Span<'static, ()>> = Vec::new();
        let mut run = String::new();
        let mut run_color = None;
        for (at, (byte, c)) in path.char_indices().enumerate() {
            let color = if matched.binary_search(&(at as u32)).is_ok() {
                style::accent()
            } else if byte >= name_starts {
                style::text_color()
            } else {
                style::muted()
            };
            if run_color.is_some_and(|r| r != color) {
                spans.push(iced::widget::span(std::mem::take(&mut run)).color(run_color.unwrap()));
            }
            run_color = Some(color);
            run.push(c);
        }
        if let Some(color) = run_color {
            spans.push(iced::widget::span(run).color(color));
        }
        let label = container(
            iced::widget::rich_text(spans)
                .size(14)
                .wrapping(text::Wrapping::None),
        )
        .width(Length::Fill)
        .clip(true);
        mouse_area(row_box(label, background))
            .on_press(Msg::FindClick(i))
            .on_double_click(Msg::FindSubmit)
            .into()
    }

    fn item(&self, i: usize) -> Element<'_, Msg> {
        let entry = &self.entries[self.shown[i]];
        let at_cursor = i == self.cursor;
        // What is being carried leaves a faint trace where it was.
        let carried = self
            .grab
            .as_ref()
            .is_some_and(|g| g.from == self.folder && g.items.contains(&entry.path));
        let selected = self.selected.contains(&entry.path) && !carried;
        let palette = style::palette();
        let background = match (at_cursor, selected) {
            (true, true) => style::mix(palette.window, palette.accent, 0.3),
            (false, true) => style::mix(palette.window, palette.accent, 0.18),
            (true, false) => palette.selected,
            (false, false) => self.list_background(),
        };
        let background = if self.drop_target(&entry.path) {
            style::mix(palette.window, palette.accent, 0.35)
        } else {
            background
        };
        let color = match entry.kind {
            _ if carried => Color {
                a: 0.35,
                ..style::faint()
            },
            Kind::Broken => style::faint(),
            _ if entry.hidden => style::muted(),
            _ => style::text_color(),
        };
        let name = display_name(entry);
        let label: Element<'_, Msg> = match &self.rename {
            Some((path, typed)) if *path == entry.path => text_input("Name", typed)
                .id(RENAME_ID)
                .on_input(Msg::RenameChanged)
                .on_submit(Msg::RenameSubmit)
                .padding([3, 8])
                .size(14)
                .style(style::search)
                .into(),
            _ => faded(text(name).size(14).color(color), background),
        };
        let mut cells = row![label].spacing(12).align_y(Alignment::Center);
        for column in self.fitting_columns() {
            cells = cells.push(cell(
                column,
                text(column.value(entry, kind_name))
                    .size(12)
                    .color(style::muted()),
            ));
        }
        mouse_area(row_box(cells, background))
            .on_press(Msg::Click(i))
            .on_double_click(Msg::DoubleClick(i))
            .on_enter(Msg::Hover(Some(entry.path.clone())))
            .on_exit(Msg::Hover(None))
            .into()
    }

    fn preview(&self) -> Element<'_, Msg> {
        let quiet = |message: String| -> Element<'_, Msg> {
            container(text(message).size(13).color(style::muted()))
                .padding(iced::Padding::new(8.0).left(10))
                .into()
        };
        let Some(entry) = self.focused() else {
            return container(Icon::Silverfish.view(
                140.0,
                Color {
                    a: 0.35,
                    ..style::faint()
                },
            ))
            .center(Length::Fill)
            .into();
        };
        if self.selected.len() > 1 {
            let count = self.selected.len();
            return container(
                text(format!("{count} items selected"))
                    .size(16)
                    .color(style::muted()),
            )
            .center(Length::Fill)
            .into();
        }
        let made = self
            .preview
            .as_ref()
            .filter(|(path, _)| *path == entry.path)
            .map(|(_, made)| made);
        // A folder shows as the list it will be once entered, with the item
        // that will be under the cursor marked.
        if entry.is_folder() {
            return match made {
                Some(Preview::Folder(Ok((items, _)))) if items.is_empty() => {
                    quiet("Empty folder".into())
                }
                Some(Preview::Folder(Ok((items, _)))) => {
                    let landing = self
                        .remembered
                        .get(&entry.path)
                        .and_then(|p| items.iter().position(|item| item.path == *p))
                        .unwrap_or(0);
                    let palette = style::palette();
                    let rows = items.iter().enumerate().map(|(i, item)| {
                        let background = if i == landing {
                            style::mix(palette.window, palette.selected, 0.4)
                        } else {
                            palette.window
                        };
                        let color = if item.hidden {
                            style::muted()
                        } else {
                            style::text_color()
                        };
                        row_box(
                            faded(text(display_name(item)).size(14).color(color), background),
                            background,
                        )
                    });
                    container(Column::with_children(rows))
                        .height(Length::Fill)
                        .clip(true)
                        .into()
                }
                Some(Preview::Folder(Err(problem))) => quiet(problem.clone()),
                // Still being read: empty, as the list will be.
                _ => space().into(),
            };
        }

        let fade = made.map_or(0.0, |_| self.progress(self.previewed_at, FADE_IN));
        let expect = preview::expect(entry);
        let icon = || -> Element<'static, Msg> {
            container(Icon::File.view(48.0, style::faint()))
                .center(Length::Fill)
                .into()
        };
        let shown: Element<'_, Msg> = match made {
            // A picture (or a page) lies on the window with a soft shadow,
            // its frame as large as it is; a see-through one has none, as
            // it has no edge.
            Some(Preview::Image { handle, opaque }) => container(
                container(
                    iced::widget::image(handle.clone())
                        .width(Length::Shrink)
                        .height(Length::Shrink)
                        .content_fit(iced::ContentFit::Contain)
                        .border_radius(8)
                        .opacity(fade),
                )
                .style(move |_theme: &Theme| container::Style {
                    border: iced::Border::default().rounded(8),
                    shadow: iced::Shadow {
                        color: Color::from_rgba(
                            0.0,
                            0.0,
                            0.0,
                            if *opaque { 0.55 * fade } else { 0.0 },
                        ),
                        offset: iced::Vector::new(0.0, 8.0),
                        blur_radius: 28.0,
                    },
                    ..container::Style::default()
                }),
            )
            .padding(16)
            .center(Length::Fill)
            .into(),
            Some(Preview::Svg(handle)) => container(
                iced::widget::svg(handle.clone())
                    .content_fit(iced::ContentFit::Contain)
                    .opacity(fade),
            )
            .center(Length::Fill)
            .into(),
            Some(Preview::Text {
                text: body,
                cut,
                code,
            }) => {
                let faded = |c: Color| Color { a: c.a * fade, ..c };
                let shown: Element<'_, Msg> = match code {
                    Some(spans) => iced::widget::rich_text(
                        spans
                            .iter()
                            .map(|(hue, run)| {
                                iced::widget::span::<(), iced::Font>(run.as_str())
                                    .color(faded(highlight::colour(*hue)))
                            })
                            .collect::<Vec<_>>(),
                    )
                    .size(12)
                    .font(iced::Font::MONOSPACE)
                    .wrapping(text::Wrapping::None)
                    .into(),
                    None => text(body.as_str())
                        .size(12)
                        .font(iced::Font::MONOSPACE)
                        .color(faded(style::muted()))
                        .wrapping(text::Wrapping::None)
                        .into(),
                };
                let mut body = column![shown];
                if *cut {
                    body = body.push(text("...").size(12).color(style::faint()));
                }
                text_box(body.into())
            }
            Some(Preview::Nothing | Preview::Folder(_)) => icon(),
            // Not made yet: the frame it will fill, empty.
            None if expect == preview::Expect::Nothing => icon(),
            // Text comes in its box: the box is there already.
            None if expect == preview::Expect::Text => text_box(space().into()),
            None => space().into(),
        };
        column![
            container(shown).width(Length::Fill).height(Length::Fill),
            self.about(entry),
        ]
        .spacing(10)
        .into()
    }

    /// The card under a file's preview: its name and facts.
    /// The same whatever the preview, so the frame above keeps its size.
    fn about(&self, entry: &Entry) -> Element<'_, Msg> {
        let fact = |label: &str, value: String| {
            row![
                container(text(label.to_owned()).size(12).color(style::muted())).width(80),
                text(value).size(12).color(style::text_color()),
            ]
        };
        let mut facts = Column::new().spacing(4);
        facts = facts.push(fact("Kind", kind_name(entry)));
        if let Some(origin) = self.origins.get(&entry.path).and_then(|o| o.parent()) {
            facts = facts.push(fact("From", origin.to_string_lossy().into_owned()));
        }
        if entry.kind == Kind::File {
            facts = facts.push(fact("Size", fs::format_size(entry.size)));
        }
        if let Some(modified) = entry.modified {
            facts = facts.push(fact("Modified", format_date(modified)));
        }
        container(
            column![
                one_line(
                    text(entry.name.clone())
                        .size(17)
                        .font(style::display(Weight::Semibold))
                ),
                facts
            ]
            .spacing(8),
        )
        .padding([12, 16])
        .width(Length::Fill)
        .style(|_theme: &Theme| container::Style {
            background: Some(style::palette().pane.into()),
            border: iced::Border::default().rounded(10),
            ..container::Style::default()
        })
        .into()
    }

    fn path_bar(&self) -> Element<'_, Msg> {
        let content: Element<'_, Msg> = match &self.path_input {
            Some(path) => text_input("Go to a path", path)
                .id(PATH_ID)
                .on_input(Msg::PathChanged)
                .on_submit(Msg::PathSubmit)
                .padding(0)
                .size(13)
                .style(style::bare_input)
                .into(),
            None => {
                let path = self
                    .focused()
                    .map(|e| e.path.as_path())
                    .unwrap_or(&self.folder);
                one_line(
                    text(path.to_string_lossy().into_owned())
                        .size(13)
                        .color(style::muted()),
                )
            }
        };
        container(content)
            .height(PATH_BAR)
            .width(Length::Fill)
            .align_y(Alignment::Center)
            .padding([0.0, EDGE])
            .into()
    }
}

/// The carried items as a card (the first one's name, how many), with
/// more cards fanned out behind it; `lift` from 0 (lying flat) to 1.
fn card_pile<'a>(items: &[PathBuf], lift: f32) -> Element<'a, Msg> {
    let palette = style::palette();
    let name = items
        .first()
        .and_then(|p| p.file_name())
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();
    let folder = items.first().is_some_and(|p| p.is_dir());
    let count = items.len();
    let card = |visible: bool| -> Element<'a, Msg> {
        let ink = |c: Color| if visible { c } else { Color::TRANSPARENT };
        let mut content = row![
            Icon::view(
                if folder { Icon::Folder } else { Icon::File },
                16.0,
                ink(style::muted())
            ),
            text(name.clone())
                .size(14)
                .color(ink(style::text_color()))
                .wrapping(text::Wrapping::None),
        ]
        .spacing(8)
        .align_y(Alignment::Center);
        if count > 1 {
            content = content.push(
                container(
                    text(count.to_string())
                        .size(11)
                        .font(style::text(Weight::Bold))
                        .color(ink(palette.window)),
                )
                .padding([1, 7])
                .style(move |_theme: &Theme| container::Style {
                    background: visible.then(|| style::accent().into()),
                    border: iced::Border::default().rounded(9),
                    ..container::Style::default()
                }),
            );
        }
        container(content)
            .padding([0, 12])
            .height(ROW)
            .max_width(320)
            .align_y(Alignment::Center)
            .clip(true)
            .style(move |_theme: &Theme| container::Style {
                background: Some(palette.raised.into()),
                border: iced::Border {
                    color: Color {
                        a: 0.5 * lift,
                        ..palette.accent
                    },
                    width: 1.0,
                    radius: 8.0.into(),
                },
                shadow: iced::Shadow {
                    color: Color::from_rgba(0.0, 0.0, 0.0, 0.55 * lift),
                    offset: iced::Vector::new(0.0, 8.0 * lift),
                    blur_radius: 20.0 * lift,
                },
                ..container::Style::default()
            })
            .into()
    };
    let mut pile = iced::widget::Stack::new();
    for depth in (1..count.min(3)).rev() {
        let shift = 4.0 * depth as f32 * lift;
        pile = pile
            .push(container(card(false)).padding(iced::Padding::new(0.0).left(shift).top(shift)));
    }
    pile.push(card(true)).into()
}

/// A row of the list (or of a folder's preview, which looks the same).
fn row_box<'a>(content: impl Into<Element<'a, Msg>>, background: Color) -> Element<'a, Msg> {
    container(content)
        .padding([0, 10])
        .height(ROW)
        .width(Length::Fill)
        .align_y(Alignment::Center)
        .style(move |_theme: &Theme| container::Style {
            background: Some(background.into()),
            border: iced::Border::default().rounded(8),
            ..container::Style::default()
        })
        .into()
}

/// The key event for typing `c`.
fn pressed(c: char) -> keyboard::Event {
    let key = match c {
        ' ' => Key::Named(Named::Space),
        c => Key::Character(c.to_string().into()),
    };
    keyboard::Event::KeyPressed {
        key: key.clone(),
        modified_key: key,
        physical_key: keyboard::key::Physical::Unidentified(
            keyboard::key::NativeCode::Unidentified,
        ),
        location: keyboard::Location::Standard,
        modifiers: if c.is_uppercase() {
            keyboard::Modifiers::SHIFT
        } else {
            keyboard::Modifiers::empty()
        },
        text: Some(c.to_string().into()),
        repeat: false,
    }
}

/// A small panel of choices, each with its letter: the key chip, the
/// name, an optional word on it, and a dot when it is on. `alpha` fades it.
fn letter_panel<'a>(
    title: &'static str,
    note: &'static str,
    rows: Vec<(&'static str, String, Option<String>, bool)>,
    alpha: f32,
) -> Element<'a, Msg> {
    let fade = move |c: Color| Color {
        a: c.a * alpha,
        ..c
    };
    let palette = style::palette();
    let mut lines = column![
        row![
            text(title)
                .size(13)
                .font(style::text(Weight::Semibold))
                .color(fade(style::text_color())),
            space::horizontal(),
            text(note).size(11).color(fade(style::faint())),
        ]
        .align_y(Alignment::Center)
    ]
    .spacing(8);
    for (letter, name, word, on) in rows {
        let key = container(
            text(letter)
                .size(12)
                .font(style::text(Weight::Semibold))
                .color(fade(style::muted())),
        )
        .width(22)
        .align_x(Alignment::Center)
        .padding([1, 0])
        .style(move |_theme: &Theme| container::Style {
            border: iced::Border {
                color: fade(palette.selected),
                width: 1.0,
                radius: 5.0.into(),
            },
            ..container::Style::default()
        });
        let mark =
            container(space().width(8).height(8)).style(move |_theme: &Theme| container::Style {
                background: on.then(|| fade(palette.accent).into()),
                border: iced::Border {
                    color: fade(if on { palette.accent } else { palette.faint }),
                    width: 1.0,
                    radius: 4.0.into(),
                },
                ..container::Style::default()
            });
        let mut line = row![
            key,
            text(name).size(13).color(fade(if on {
                style::text_color()
            } else {
                style::muted()
            })),
            space::horizontal(),
        ]
        .spacing(10)
        .align_y(Alignment::Center);
        if let Some(word) = word {
            line = line.push(text(word).size(11).color(fade(style::muted())));
        }
        lines = lines.push(line.push(mark));
    }
    container(lines)
        .width(250)
        .padding([12, 14])
        .style(move |_theme: &Theme| container::Style {
            background: Some(fade(palette.raised).into()),
            border: iced::Border::default().rounded(12),
            shadow: iced::Shadow {
                color: Color::from_rgba(0.0, 0.0, 0.0, 0.45 * alpha),
                offset: iced::Vector::new(0.0, 6.0),
                blur_radius: 18.0,
            },
            ..container::Style::default()
        })
        .into()
}

/// One column's value (or title) in a row of the list.
fn cell<'a>(column: details::Column, content: iced::widget::Text<'a>) -> Element<'a, Msg> {
    container(content.wrapping(text::Wrapping::None))
        .width(column.width())
        .align_x(if column.right() {
            Alignment::End
        } else {
            Alignment::Start
        })
        .clip(true)
        .into()
}

/// Text in a box of its own, like a letter in Moth.
fn text_box(content: Element<'_, Msg>) -> Element<'_, Msg> {
    container(content)
        .padding([18, 20])
        .width(Length::Fill)
        .height(Length::Fill)
        .clip(true)
        .style(style::pane)
        .into()
}

/// An item's name as listed: folders end in `/`.
fn display_name(entry: &Entry) -> String {
    if entry.is_folder() {
        format!("{}/", entry.name)
    } else {
        entry.name.clone()
    }
}

/// A thin upright line between columns.
fn divider<'a>() -> Element<'a, Msg> {
    container(iced::widget::rule::vertical(1).style(style::divider))
        .padding([4, 0])
        .height(Length::Fill)
        .into()
}

/// A folder's name for the title: its last part, or `/` for the root.
fn folder_name(folder: &Path) -> String {
    folder
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| folder.to_string_lossy().into_owned())
}

/// What kind of item this is, briefly: "Folder", "PNG file".
fn kind_name(entry: &Entry) -> String {
    let base = match entry.kind {
        Kind::Folder => "Folder".to_owned(),
        Kind::Broken => return "Link to nothing".into(),
        Kind::File => match Path::new(&entry.name).extension() {
            Some(ext) if !entry.name.starts_with('.') || entry.name.matches('.').count() > 1 => {
                format!("{} file", ext.to_string_lossy().to_uppercase())
            }
            _ => "File".into(),
        },
    };
    if entry.link {
        format!("{base} (link)")
    } else {
        base
    }
}

fn format_date(time: std::time::SystemTime) -> String {
    use jiff::{Timestamp, ZonedDateTime, tz::TimeZone};
    let Ok(timestamp) = Timestamp::try_from(time) else {
        return String::new();
    };
    let tz = TimeZone::system();
    let date = timestamp.to_zoned_datetime(tz.clone());
    let now = ZonedDateTime::now().with_time_zone(tz);
    let format = if date.year() == now.year() {
        "%a %-d %b, %H:%M"
    } else {
        "%a %-d %b %Y, %H:%M"
    };
    date.strftime(format).to_string()
}

/// The keys of the favourites, in order.
const KEYS: [&str; 9] = ["1", "2", "3", "4", "5", "6", "7", "8", "9"];

/// A quiet icon button in the top bar, with its key on a long hover.
fn tool<'a>(
    icon: Icon,
    label: &'static str,
    key: &'static str,
    action: Action,
) -> Element<'a, Msg> {
    hint(
        // The size of Moth's toolbar buttons, so the apps' top bars match.
        button(icon.view(16.0, style::muted()))
            .on_press(Msg::Act(action))
            .padding(5)
            .style(style::ghost),
        label,
        Some(key),
        iced::widget::tooltip::Position::Bottom,
    )
}

/// 12345 as "12,345".
fn group(n: usize) -> String {
    let digits = n.to_string();
    let mut out = String::new();
    for (i, c) in digits.chars().enumerate() {
        if i > 0 && (digits.len() - i).is_multiple_of(3) {
            out.push(',');
        }
        out.push(c);
    }
    out
}

/// "1 item", "3 items".
fn count_items(n: usize) -> String {
    if n == 1 {
        "1 item".into()
    } else {
        format!("{n} items")
    }
}

/// Tells when something in a folder changes on disk, a burst of changes
/// (a copy of many files) as one.
fn watch(watched: &(PathBuf, Watched)) -> impl iced::futures::Stream<Item = Msg> + use<> {
    use iced::futures::{SinkExt, StreamExt};
    let (folder, kind) = watched.clone();
    let news = move || match kind {
        Watched::Folder => Msg::Changed,
        Watched::Drives => Msg::DrivesChanged,
    };
    iced::stream::channel(1, async move |mut out| {
        let (tx, mut rx) = iced::futures::channel::mpsc::unbounded();
        let watcher = notify::recommended_watcher(move |event: notify::Result<notify::Event>| {
            if event.is_ok() {
                let _ = tx.unbounded_send(());
            }
        });
        let watching = watcher.and_then(|mut w| {
            use notify::Watcher;
            w.watch(&folder, notify::RecursiveMode::NonRecursive)
                .map(|()| w)
        });
        // Without a watch, folders are still read again on focus.
        let Ok(_watcher) = watching else {
            return std::future::pending().await;
        };
        while rx.next().await.is_some() {
            tokio::time::sleep(Duration::from_millis(150)).await;
            while rx.try_recv().is_ok() {}
            if out.send(news()).await.is_err() {
                return;
            }
        }
    })
}

/// Why a folder could not be read, for people.
fn describe(error: &std::io::Error, is_bin: bool) -> String {
    use std::io::ErrorKind;
    match error.kind() {
        ErrorKind::PermissionDenied if is_bin && cfg!(target_os = "macos") => {
            "Showing the bin needs Full Disk Access for Silverfish. o opens the settings: turn Silverfish on there, then come back.".into()
        }
        ErrorKind::PermissionDenied => "You have no permission to open this folder".into(),
        ErrorKind::NotFound => "This folder is gone".into(),
        _ => error.to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Silverfish in `root`, which holds folders `a` and `b` and files
    /// `c.txt` and `.d`.
    fn app_in(root: &Path) -> Silverfish {
        std::fs::create_dir(root.join("a")).unwrap();
        std::fs::create_dir(root.join("a/inner")).unwrap();
        std::fs::create_dir(root.join("b")).unwrap();
        std::fs::write(root.join("c.txt"), "hi").unwrap();
        std::fs::write(root.join(".d"), "").unwrap();
        let mut app = Silverfish {
            home: root.to_path_buf(),
            favourites: Vec::new(),
            locations: Vec::new(),
            folder: PathBuf::new(),
            entries: Vec::new(),
            entries_folder: PathBuf::new(),
            shown: Vec::new(),
            cursor: 0,
            selected: BTreeSet::new(),
            remembered: HashMap::new(),
            show_hidden: false,
            filter: None,
            path_input: None,
            problem: None,
            loading: 0,
            scroll: Scroll::default(),
            shift: None,
            toast: None,
            now: Instant::now(),
            window: None,
            pending_keys: None,
            peeker: open::Peeker::DefaultApp,
            editor: None,
            preview: None,
            preview_wanted: None,
            filter_focused: false,
            rename: None,
            focus_rename: false,
            delete_pending: None,
            clipboard: None,
            grab: None,
            transfer: None,
            select_next: None,
            origins: HashMap::new(),
            previews: Arc::default(),
            previewed_at: Instant::now(),
            slide: None,
            slide_next: None,
            details: Vec::new(),
            details_open: None,
            sort: sort::Order::default(),
            sort_open: None,
            width: 1100.0,
            finder: None,
            find_scroll: Scroll::default(),
            history: Vec::new(),
            undoing: false,
            drag: None,
            hover: None,
            alt: false,
            files_hovering: false,
            incoming: Vec::new(),
            parent: None,
            height: 700.0,
        };
        let _ = app.go(root.to_path_buf(), None);
        finish(&mut app);
        app
    }

    /// Does the read `go` started, here and now.
    fn finish(app: &mut Silverfish) {
        let result = fs::read_folder(&app.folder).map_err(|e| e.to_string());
        let _ = app.update(Msg::Loaded(app.loading, result));
    }

    fn names(app: &Silverfish) -> Vec<&str> {
        app.shown
            .iter()
            .map(|&i| app.entries[i].name.as_str())
            .collect()
    }

    fn current(app: &Silverfish) -> &str {
        &app.current().unwrap().name
    }

    fn press(app: &mut Silverfish, key: &str) {
        let action = action_for(Key::Character(key), false).unwrap();
        let reads = app.loading;
        let _ = app.act(action);
        if app.loading != reads {
            finish(app);
        }
    }

    #[test]
    fn walking_in_and_out_lands_where_you_were() {
        let dir = tempfile::tempdir().unwrap();
        let mut app = app_in(dir.path());
        assert_eq!(names(&app), ["a", "b", "c.txt"]);
        press(&mut app, "j");
        press(&mut app, "j");
        press(&mut app, "k");
        assert_eq!(current(&app), "b");
        press(&mut app, "k");
        press(&mut app, "l");
        assert_eq!(app.folder, dir.path().join("a"));
        assert_eq!(names(&app), ["inner"]);
        press(&mut app, "h");
        assert_eq!(app.folder, dir.path());
        assert_eq!(current(&app), "a");
        // Back in b's folder after visiting it, the cursor is where it was.
        press(&mut app, "j");
        press(&mut app, "l");
        press(&mut app, "h");
        assert_eq!(current(&app), "b");
        // Moving stops at the ends.
        for _ in 0..5 {
            press(&mut app, "j");
        }
        assert_eq!(current(&app), "c.txt");
    }

    #[test]
    fn shift_selects_a_run_and_a_tap_toggles() {
        let dir = tempfile::tempdir().unwrap();
        let mut app = app_in(dir.path());
        let _ = app.act(Action::Move {
            step: 1,
            extend: true,
        });
        let selected: Vec<_> = app.selected.iter().cloned().collect();
        assert_eq!(selected, [dir.path().join("a"), dir.path().join("b")]);
        // A tap of Shift alone unselects the item under the cursor.
        let shift = |pressed: bool| {
            if pressed {
                keyboard::Event::KeyPressed {
                    key: Key::Named(Named::Shift),
                    modified_key: Key::Named(Named::Shift),
                    physical_key: keyboard::key::Physical::Unidentified(
                        keyboard::key::NativeCode::Unidentified,
                    ),
                    location: keyboard::Location::Left,
                    modifiers: keyboard::Modifiers::SHIFT,
                    text: None,
                    repeat: false,
                }
            } else {
                keyboard::Event::KeyReleased {
                    key: Key::Named(Named::Shift),
                    modified_key: Key::Named(Named::Shift),
                    physical_key: keyboard::key::Physical::Unidentified(
                        keyboard::key::NativeCode::Unidentified,
                    ),
                    location: keyboard::Location::Left,
                    modifiers: keyboard::Modifiers::empty(),
                }
            }
        };
        let _ = app.key(shift(true));
        let _ = app.key(shift(false));
        assert_eq!(app.selected.len(), 1);
        // Shift held while typing J is not a tap.
        let _ = app.key(shift(true));
        let _ = app.key(keyboard::Event::KeyPressed {
            key: Key::Character("j".into()),
            modified_key: Key::Character("J".into()),
            physical_key: keyboard::key::Physical::Unidentified(
                keyboard::key::NativeCode::Unidentified,
            ),
            location: keyboard::Location::Standard,
            modifiers: keyboard::Modifiers::SHIFT,
            text: Some("J".into()),
            repeat: false,
        });
        let _ = app.key(shift(false));
        assert_eq!(current(&app), "c.txt");
        assert_eq!(app.selected.len(), 3);
        let _ = app.act(Action::Escape);
        assert!(app.selected.is_empty());
    }

    #[test]
    fn hidden_items_and_the_filter() {
        let dir = tempfile::tempdir().unwrap();
        let mut app = app_in(dir.path());
        press(&mut app, ".");
        assert_eq!(names(&app), ["a", "b", ".d", "c.txt"]);
        press(&mut app, "/");
        let _ = app.update(Msg::FilterChanged("TX".into()));
        assert_eq!(names(&app), ["c.txt"]);
        let _ = app.act(Action::Escape);
        assert_eq!(names(&app), ["a", "b", ".d", "c.txt"]);
        assert_eq!(current(&app), "c.txt");
    }

    #[test]
    fn typed_paths_go_to_folders_and_select_files() {
        let dir = tempfile::tempdir().unwrap();
        let mut app = app_in(dir.path());
        let _ = app.act(Action::GoTo);
        let _ = app.update(Msg::PathChanged("~/a/inner".into()));
        let _ = app.update(Msg::PathSubmit);
        finish(&mut app);
        assert_eq!(app.folder, dir.path().join("a/inner"));
        assert!(app.path_input.is_none());
        let _ = app.act(Action::GoTo);
        let _ = app.update(Msg::PathChanged(format!("{}/c.txt", dir.path().display())));
        let _ = app.update(Msg::PathSubmit);
        finish(&mut app);
        assert_eq!(app.folder, dir.path());
        assert_eq!(current(&app), "c.txt");
    }

    fn space(pressed: bool) -> keyboard::Event {
        let physical =
            keyboard::key::Physical::Unidentified(keyboard::key::NativeCode::Unidentified);
        if pressed {
            keyboard::Event::KeyPressed {
                key: Key::Named(Named::Space),
                modified_key: Key::Named(Named::Space),
                physical_key: physical,
                location: keyboard::Location::Standard,
                modifiers: keyboard::Modifiers::empty(),
                text: Some(" ".into()),
                repeat: false,
            }
        } else {
            keyboard::Event::KeyReleased {
                key: Key::Named(Named::Space),
                modified_key: Key::Named(Named::Space),
                physical_key: physical,
                location: keyboard::Location::Standard,
                modifiers: keyboard::Modifiers::empty(),
            }
        }
    }

    /// Waits up to two seconds for `done`, for work on other threads.
    fn eventually(done: impl Fn() -> bool) -> bool {
        (0..200).any(|_| {
            std::thread::sleep(Duration::from_millis(10));
            done()
        })
    }

    #[test]
    fn renaming_in_place() {
        let dir = tempfile::tempdir().unwrap();
        let mut app = app_in(dir.path());
        press(&mut app, "j");
        press(&mut app, "j");
        press(&mut app, "r");
        assert_eq!(app.rename, Some((dir.path().join("c.txt"), "c.txt".into())));
        // Keys type into the name now; they are not shortcuts.
        let _ = app.key(space(true));
        assert!(app.grab.is_none());
        let _ = app.update(Msg::RenameChanged("b".into()));
        let _ = app.update(Msg::RenameSubmit);
        assert!(app.rename.is_some(), "b is taken: keep typing");
        let _ = app.update(Msg::RenameChanged("z.txt".into()));
        let _ = app.update(Msg::RenameSubmit);
        finish(&mut app);
        assert!(app.rename.is_none());
        assert_eq!(current(&app), "z.txt");
    }

    #[test]
    fn new_folders_start_with_their_name_open() {
        let dir = tempfile::tempdir().unwrap();
        let mut app = app_in(dir.path());
        press(&mut app, "n");
        assert!(dir.path().join(ops::NEW_FOLDER).is_dir());
        assert_eq!(current(&app), ops::NEW_FOLDER);
        assert!(app.rename.is_some());
    }

    #[test]
    fn delete_asks_and_any_other_key_takes_it_back() {
        let dir = tempfile::tempdir().unwrap();
        let mut app = app_in(dir.path());
        press(&mut app, "d");
        assert_eq!(app.delete_pending, Some(vec![dir.path().join("a")]));
        assert!(app.held().is_some());
        press(&mut app, "j");
        assert!(app.delete_pending.is_none());
        assert!(dir.path().join("a").exists());
    }

    #[test]
    fn holding_space_carries_items_to_another_folder() {
        let dir = tempfile::tempdir().unwrap();
        let mut app = app_in(dir.path());
        // Select b and c.txt, pick them up, walk into a, let go.
        press(&mut app, "j");
        let _ = app.act(Action::Move {
            step: 1,
            extend: true,
        });
        let _ = app.key(space(true));
        assert_eq!(app.grab.as_ref().map(|g| g.items.len()), Some(2));
        press(&mut app, "k");
        press(&mut app, "k");
        press(&mut app, "l");
        assert_eq!(app.folder, dir.path().join("a"));
        let _ = app.key(space(false));
        assert!(app.grab.is_none());
        assert!(eventually(|| dir.path().join("a/c.txt").exists()));
        assert!(eventually(|| dir.path().join("a/b").is_dir()));
        assert!(!dir.path().join("c.txt").exists());
    }

    #[test]
    fn letting_go_where_it_came_from_moves_nothing() {
        let dir = tempfile::tempdir().unwrap();
        let mut app = app_in(dir.path());
        let _ = app.key(space(true));
        press(&mut app, "j");
        let _ = app.key(space(false));
        assert!(app.transfer.is_none());
        let _ = app.key(space(true));
        press(&mut app, "l");
        let _ = app.act(Action::Escape);
        let _ = app.key(space(false));
        assert!(app.transfer.is_none());
    }

    /// Moves a scratch file to the real bin: run by hand with --ignored.
    #[test]
    #[ignore]
    fn the_bin_takes_a_file() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("silverfish bin check.txt");
        std::fs::write(&path, "safe to delete").unwrap();
        bin::to_bin(std::slice::from_ref(&path), dir.path()).unwrap();
        assert!(!path.exists());
    }

    #[test]
    fn the_details_panel_takes_its_letters() {
        let dir = tempfile::tempdir().unwrap();
        let mut app = app_in(dir.path());
        let _ = app.key(pressed('i'));
        assert!(app.details_open.is_some());
        let _ = app.key(pressed('m'));
        let _ = app.key(pressed('s'));
        assert_eq!(
            app.details,
            [details::Column::Size, details::Column::Modified]
        );
        let _ = app.key(pressed('m'));
        assert_eq!(app.details, [details::Column::Size]);
        // Any other key closes it and does its own thing.
        let _ = app.key(pressed('j'));
        assert!(app.details_open.is_none());
        assert_eq!(current(&app), "b");
    }

    #[test]
    fn narrow_windows_drop_the_preview_then_columns() {
        let dir = tempfile::tempdir().unwrap();
        let mut app = app_in(dir.path());
        app.details = details::Column::ALL.to_vec();
        assert!(app.shows_preview());
        let wide = app.fitting_columns().len();
        assert!(wide < details::Column::ALL.len(), "1100 wide fits {wide}");
        // Without the preview, the list has room for more.
        app.width = 800.0;
        assert!(!app.shows_preview());
        assert!(app.fitting_columns().len() > wide);
        // The narrowest window keeps the name and drops what does not fit.
        app.width = 480.0;
        assert!(app.fitting_columns().is_empty());
    }

    #[test]
    fn l_enters_folders_but_leaves_files_be() {
        let dir = tempfile::tempdir().unwrap();
        let mut app = app_in(dir.path());
        press(&mut app, "j");
        press(&mut app, "j");
        assert_eq!(current(&app), "c.txt");
        press(&mut app, "l");
        assert_eq!(app.folder, dir.path());
        assert_eq!(
            action_for(Key::Named(Named::Enter), false),
            Some(Action::Enter)
        );
        press(&mut app, "k");
        press(&mut app, "l");
        assert_eq!(app.folder, dir.path().join("b"));
    }

    #[test]
    fn z_takes_back_a_rename_then_the_new_folder() {
        let dir = tempfile::tempdir().unwrap();
        let mut app = app_in(dir.path());
        press(&mut app, "n");
        let _ = app.update(Msg::RenameChanged("fresh".into()));
        let _ = app.update(Msg::RenameSubmit);
        finish(&mut app);
        assert!(dir.path().join("fresh").is_dir());
        assert_eq!(app.history.len(), 2);
        // What z does runs on another thread; here, by hand.
        for _ in 0..2 {
            let done = app.history.pop().unwrap();
            let result = ops::undo(done, dir.path());
            let _ = app.update(Msg::Undone(result));
            finish(&mut app);
        }
        assert!(!dir.path().join("fresh").exists());
        assert!(!dir.path().join(ops::NEW_FOLDER).exists());
    }

    #[test]
    fn wide_windows_show_the_folder_above() {
        let dir = tempfile::tempdir().unwrap();
        let mut app = app_in(dir.path());
        app.width = 1700.0;
        assert!(app.shows_parent());
        // Entering a folder keeps the one left as the folder above.
        press(&mut app, "l");
        assert_eq!(app.folder, dir.path().join("a"));
        let (above, entries) = app.parent.as_ref().unwrap();
        assert_eq!(above, dir.path());
        assert!(entries.iter().any(|e| e.path == dir.path().join("a")));
        // Fewer columns fit beside a name with three columns than with two.
        app.details = details::Column::ALL.to_vec();
        let three = app.fitting_columns().len();
        app.width = 1400.0;
        assert!(!app.shows_parent());
        assert!(app.fitting_columns().len() >= three);
    }

    #[test]
    fn s_sorts_and_the_same_letter_turns_it_around() {
        let dir = tempfile::tempdir().unwrap();
        let mut app = app_in(dir.path());
        std::fs::write(dir.path().join("big.txt"), "x".repeat(50)).unwrap();
        let _ = app.load();
        finish(&mut app);
        let _ = app.key(pressed('s'));
        assert!(app.sort_open.is_some());
        let _ = app.key(pressed('s'));
        assert_eq!(names(&app), ["a", "b", "big.txt", "c.txt"]);
        let _ = app.key(pressed('s'));
        assert!(app.sort.reversed);
        assert_eq!(names(&app)[2..], ["c.txt", "big.txt"]);
        // Another key closes the panel and does its own thing.
        let _ = app.key(pressed('j'));
        assert!(app.sort_open.is_none());
    }

    #[test]
    fn dragging_a_row_onto_a_folder_moves_it() {
        let dir = tempfile::tempdir().unwrap();
        let mut app = app_in(dir.path());
        // c.txt is the third row; press on it and move a little: a click.
        let _ = app.update(Msg::Click(2));
        let _ = app.update(Msg::Pointer(iced::Point::new(10.0, 10.0)));
        let _ = app.update(Msg::Pointer(iced::Point::new(12.0, 11.0)));
        assert!(app.drag.as_ref().is_some_and(|d| !d.active));
        // Further, over folder b: a drag; letting go moves it there.
        let _ = app.update(Msg::Pointer(iced::Point::new(40.0, 60.0)));
        let _ = app.update(Msg::Hover(Some(dir.path().join("b"))));
        assert!(app.drop_target(&dir.path().join("b")));
        let _ = app.update(Msg::Released);
        assert!(app.drag.is_none());
        assert!(eventually(|| dir.path().join("b/c.txt").exists()));
        assert!(!dir.path().join("c.txt").exists());
        // A press that never moves far is no drag at all.
        let _ = app.update(Msg::Click(0));
        let _ = app.update(Msg::Hover(Some(dir.path().join("b"))));
        let _ = app.update(Msg::Released);
        assert!(dir.path().join("a").exists());
    }

    #[test]
    fn files_dropped_from_another_app_are_copied_in() {
        let dir = tempfile::tempdir().unwrap();
        let outside = tempfile::tempdir().unwrap();
        std::fs::write(outside.path().join("photo.jpg"), "x").unwrap();
        let mut app = app_in(dir.path());
        let _ = app.update(Msg::FilesHovered);
        assert!(app.dropping());
        let _ = app.update(Msg::FileDropped(outside.path().join("photo.jpg")));
        let _ = app.update(Msg::DropIncoming);
        assert!(eventually(|| dir.path().join("photo.jpg").exists()));
        assert!(outside.path().join("photo.jpg").exists());
    }

    #[test]
    fn keys_follow_the_typed_character() {
        assert_eq!(
            action_for(Key::Character("J"), true),
            Some(Action::Move {
                step: 1,
                extend: true
            })
        );
        assert_eq!(
            action_for(Key::Character("3"), false),
            Some(Action::Favourite(2))
        );
        assert_eq!(action_for(Key::Character("0"), false), None);
        assert_eq!(action_for(Key::Character("/"), true), Some(Action::Filter));
    }
}
