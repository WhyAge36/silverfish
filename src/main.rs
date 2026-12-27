//! Silverfish: a keyboard-driven file browser.
//!
//! Layout: the places (favourites, drives, bin) on the left, the folder's
//! items in the middle, a preview sheet on the right, and the selected
//! item's path along the bottom.

mod config;
mod fs;
mod icons;
mod open;
mod places;
mod preview;

use std::collections::{BTreeSet, HashMap};
use std::path::{Path, PathBuf};
use std::time::Instant;

use iced::event;
use iced::font::Weight;
use iced::keyboard::{self, Key, key::Named};
use iced::widget::{
    Column, column, container, mouse_area, operation, row, scrollable, space, text, text_input,
};
use iced::{Alignment, Color, Element, Length, Size, Subscription, Task, Theme, window};
use moth_ui::list::{self, Scroll};
use moth_ui::style;
use moth_ui::toast::Toast;
use moth_ui::widget::{faded, one_line};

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
const LIST_ID: &str = "list";
const FILTER_ID: &str = "filter";
const PATH_ID: &str = "path";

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
        .window(moth_ui::window::settings(
            "silverfish",
            Size::new(1100.0, 700.0),
            Size::new(640.0, 380.0),
        ))
        .run()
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
    OpenDefault,
    Filter,
    GoTo,
    Favourite(usize),
    ToggleHidden,
    Escape,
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
        Key::Named(Named::ArrowRight | Named::Enter) | Key::Character("l") => Action::Enter,
        Key::Character("o") => Action::OpenDefault,
        Key::Character("/") => Action::Filter,
        Key::Character("g") => Action::GoTo,
        Key::Character(".") => Action::ToggleHidden,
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
    Frame(Instant),
    /// The preview for an item is made.
    Previewed(PathBuf, Box<Preview>),
}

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
    /// The preview pane's content, for the item at that path.
    preview: Option<(PathBuf, Preview)>,
    /// The item whose preview is wanted (made, or being made).
    preview_wanted: Option<PathBuf>,
    /// Whether the filter field has the keyboard; clicking the list takes
    /// it away, and the keys work again.
    filter_focused: bool,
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
            preview: None,
            preview_wanted: None,
            filter_focused: false,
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
        Task::perform(
            async move {
                tokio::task::spawn_blocking(move || {
                    fs::read_folder(&folder).map_err(|e| describe(&e, folder == bin))
                })
                .await
                .unwrap_or_else(|e| Err(e.to_string()))
            },
            move |result| Msg::Loaded(number, result),
        )
    }

    fn loaded(&mut self, result: Result<Vec<Entry>, String>) -> Task<Msg> {
        // A folder read again keeps its cursor; a new one gets back the
        // item last under the cursor there.
        let keep = if self.entries_folder == self.folder {
            self.current().map(|e| e.path.clone())
        } else {
            self.remembered.get(&self.folder).cloned()
        };
        self.entries_folder = self.folder.clone();
        match result {
            Ok(entries) => {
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
        self.refilter(keep.as_deref());
        let reveal = self.reveal();
        Task::batch([reveal, self.type_pending_keys()])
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

    fn act(&mut self, action: Action) -> Task<Msg> {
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
                    self.go(parent.to_path_buf(), Some(came_from))
                }
                None => Task::none(),
            },
            Action::Enter => {
                let Some(entry) = self.current().cloned() else {
                    return Task::none();
                };
                match entry.kind {
                    Kind::Folder => self.go(entry.path, None),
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
                if self.path_input.take().is_some() {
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
        let typing = self.path_input.is_some() || (self.filter.is_some() && self.filter_focused);
        match event {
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
                if modifiers.command() || modifiers.control() {
                    return Task::none();
                }
                match action_for(modified_key.as_ref(), modifiers.shift()) {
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
        let entry = self.current().cloned();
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
        Task::perform(
            async move {
                let path = entry.path.clone();
                let made = tokio::task::spawn_blocking(move || preview::make(&entry, show_hidden))
                    .await
                    .unwrap_or(Preview::Nothing);
                (path, made)
            },
            |(path, made)| Msg::Previewed(path, Box::new(made)),
        )
    }

    fn handle(&mut self, msg: Msg) -> Task<Msg> {
        match msg {
            Msg::Key(event) => return self.key(event),
            Msg::Loaded(number, result) => {
                if number == self.loading {
                    return self.loaded(result);
                }
            }
            Msg::Go(path) => return self.go(path, None),
            Msg::Click(i) => {
                self.filter_focused = false;
                if i < self.shown.len() {
                    self.cursor = i;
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
                let shoot = moth_ui::screenshot::after_open(id, "SILVERFISH");
                #[cfg(not(feature = "screenshot"))]
                let shoot = Task::none();
                #[cfg(target_os = "macos")]
                let hide = moth_ui::window::hide_window_buttons(id).map(Msg::ButtonsHidden);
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
                // A Shift released in another app never reaches us.
                self.shift = None;
                if focused {
                    // Things may have changed while away.
                    self.preview_wanted = None;
                    return self.load();
                }
            }
            Msg::Previewed(path, made) => {
                if self.preview_wanted.as_ref() == Some(&path) {
                    self.preview = Some((path, *made));
                }
            }
            Msg::Frame(now) => {
                self.now = now;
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
        let mut tasks = Vec::new();
        for c in keys.chars() {
            let typed = c.to_string();
            if let Some(action) = action_for(Key::Character(typed.as_str()), false) {
                tasks.push(self.act(action));
            }
        }
        Task::batch(tasks)
    }

    fn subscription(&self) -> Subscription<Msg> {
        let frames = if self.toast.is_some() {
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
                // A released Shift must always arrive, or it would seem held.
                (
                    iced::Event::Keyboard(
                        e @ keyboard::Event::KeyReleased {
                            key: Key::Named(Named::Shift),
                            ..
                        },
                    ),
                    _,
                ) => Some(Msg::Key(e)),
                (iced::Event::Window(window::Event::Focused), _) => Some(Msg::Focus(true)),
                (iced::Event::Window(window::Event::Unfocused), _) => Some(Msg::Focus(false)),
                _ => None,
            }),
            window::open_events().map(Msg::WindowOpened),
        ])
    }

    fn view(&self) -> Element<'_, Msg> {
        let top = mouse_area(
            row![
                text(folder_name(&self.folder))
                    .size(20)
                    .font(style::display(Weight::Bold))
                    .wrapping(text::Wrapping::None),
                space::horizontal(),
            ]
            .height(moth_ui::TOP_BAR)
            .align_y(Alignment::Center)
            .padding(iced::Padding::new(0.0).left(EDGE)),
        )
        .on_press(Msg::DragWindow);

        let preview = self.preview();
        let preview: Element<'_, Msg> = match &self.toast {
            Some((toast, since)) => iced::widget::stack![
                preview,
                toast.view(
                    self.now
                        .max(Instant::now())
                        .saturating_duration_since(*since)
                )
            ]
            .into(),
            None => preview,
        };

        let body = row![
            container(self.sidebar()).width(SIDEBAR_WIDTH),
            container(self.list())
                .width(Length::FillPortion(4))
                .height(Length::Fill),
            container(preview)
                .width(Length::FillPortion(5))
                .height(Length::Fill)
                .padding(iced::Padding::new(0.0).left(10)),
        ]
        .spacing(6)
        .height(Length::Fill);

        container(column![top, body, self.path_bar()].spacing(6))
            .padding([6, 10])
            .width(Length::Fill)
            .height(Length::Fill)
            .style(style::window)
            .into()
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
        for p in &self.favourites {
            sidebar = sidebar.push(self.place(p, here == Some(p)));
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
        let color = if active {
            style::text_color()
        } else {
            style::muted()
        };
        let content = row![
            Icon::of_place(place.kind).view(16.0, color),
            one_line(text(&place.name).size(14).color(color)),
        ]
        .spacing(8)
        .align_y(Alignment::Center)
        .padding([0.0, EDGE - 6.0]);
        mouse_area(
            container(content)
                .height(PLACE_ROW)
                .width(Length::Fill)
                .align_y(Alignment::Center)
                .style(move |_theme: &Theme| container::Style {
                    background: active.then(|| style::palette().selected.into()),
                    border: iced::Border::default().rounded(8),
                    ..container::Style::default()
                }),
        )
        .on_press(Msg::Go(place.path.clone()))
        .into()
    }

    fn list(&self) -> Element<'_, Msg> {
        let mut list = Column::new().spacing(6);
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
        list.push(items).into()
    }

    fn item(&self, i: usize) -> Element<'_, Msg> {
        let entry = &self.entries[self.shown[i]];
        let at_cursor = i == self.cursor;
        let selected = self.selected.contains(&entry.path);
        let palette = style::palette();
        let background = match (at_cursor, selected) {
            (true, true) => style::mix(palette.window, palette.accent, 0.3),
            (false, true) => style::mix(palette.window, palette.accent, 0.18),
            (true, false) => palette.selected,
            (false, false) => palette.window,
        };
        let color = match entry.kind {
            Kind::Broken => style::faint(),
            _ if entry.hidden => style::muted(),
            _ => style::text_color(),
        };
        let name = if entry.is_folder() {
            format!("{}/", entry.name)
        } else {
            entry.name.clone()
        };
        mouse_area(
            container(faded(text(name).size(14).color(color), background))
                .padding([0, 10])
                .height(ROW)
                .width(Length::Fill)
                .align_y(Alignment::Center)
                .style(move |_theme: &Theme| container::Style {
                    background: Some(background.into()),
                    border: iced::Border::default().rounded(8),
                    ..container::Style::default()
                }),
        )
        .on_press(Msg::Click(i))
        .on_double_click(Msg::DoubleClick(i))
        .into()
    }

    fn preview(&self) -> Element<'_, Msg> {
        let sheet = |content: Element<'static, Msg>| -> Element<'static, Msg> {
            container(content)
                .padding(28)
                .width(Length::Fill)
                .height(Length::Fill)
                .style(style::pane)
                .into()
        };
        let Some(entry) = self.current() else {
            return sheet(
                container(Icon::Silverfish.view(
                    72.0,
                    Color {
                        a: 0.35,
                        ..style::faint()
                    },
                ))
                .center(Length::Fill)
                .into(),
            );
        };
        if self.selected.len() > 1 {
            let count = self.selected.len();
            return sheet(
                container(
                    text(format!("{count} items selected"))
                        .size(16)
                        .color(style::muted()),
                )
                .center(Length::Fill)
                .into(),
            );
        }
        let made = self
            .preview
            .as_ref()
            .filter(|(path, _)| *path == entry.path)
            .map(|(_, made)| made);
        let mut facts = Column::new().spacing(6);
        let fact = |label: &str, value: String| {
            row![
                container(text(label.to_owned()).size(13).color(style::muted())).width(90),
                text(value).size(13).color(style::text_color()),
            ]
        };
        facts = facts.push(fact("Kind", kind_name(entry)));
        if let Some(Preview::Folder(Ok((_, count)))) = made {
            facts = facts.push(fact(
                "Items",
                match count {
                    0 => "None".into(),
                    1 => "1 item".into(),
                    n => format!("{n} items"),
                },
            ));
        }
        if entry.kind == Kind::File {
            facts = facts.push(fact("Size", fs::format_size(entry.size)));
        }
        if let Some(modified) = entry.modified {
            facts = facts.push(fact("Modified", format_date(modified)));
        }
        let name = text(entry.name.clone())
            .size(20)
            .font(style::display(Weight::Semibold));
        let about = column![name, facts].spacing(12);

        let content: Element<'static, Msg> = match made {
            // Pictures on top, as large as fits, the facts below.
            Some(Preview::Image(handle)) => column![
                container(
                    iced::widget::image(handle.clone())
                        .content_fit(iced::ContentFit::ScaleDown)
                        .border_radius(8)
                )
                .center(Length::Fill),
                about,
            ]
            .spacing(20)
            .into(),
            Some(Preview::Svg(handle)) => column![
                container(
                    iced::widget::svg(handle.clone()).content_fit(iced::ContentFit::ScaleDown)
                )
                .center(Length::Fill),
                about,
            ]
            .spacing(20)
            .into(),
            // Words and lists below the facts, cut off at the sheet's end.
            Some(Preview::Text { text: body, cut }) => {
                let mut body = column![
                    text(body.clone())
                        .size(12)
                        .font(iced::Font::MONOSPACE)
                        .color(style::muted())
                        .wrapping(text::Wrapping::None)
                ];
                if *cut {
                    body = body.push(text("...").size(12).color(style::faint()));
                }
                column![about, container(body).height(Length::Fill).clip(true),]
                    .spacing(20)
                    .into()
            }
            Some(Preview::Folder(Ok((items, _)))) => {
                let names = Column::with_children(items.iter().map(|item| {
                    let color = if item.hidden {
                        style::faint()
                    } else {
                        style::muted()
                    };
                    let name = if item.is_folder() {
                        format!("{}/", item.name)
                    } else {
                        item.name.clone()
                    };
                    one_line(text(name).size(13).color(color))
                }))
                .spacing(6);
                column![about, container(names).height(Length::Fill).clip(true),]
                    .spacing(20)
                    .into()
            }
            Some(Preview::Folder(Err(problem))) => {
                column![about, text(problem.clone()).size(13).color(style::muted()),]
                    .spacing(20)
                    .into()
            }
            Some(Preview::Nothing) | None => {
                let icon = if entry.is_folder() {
                    Icon::Folder
                } else {
                    Icon::File
                };
                column![Icon::view(icon, 40.0, style::muted()), about]
                    .spacing(16)
                    .into()
            }
        };
        sheet(content)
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
                    .current()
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

/// Why a folder could not be read, for people.
fn describe(error: &std::io::Error, is_bin: bool) -> String {
    use std::io::ErrorKind;
    match error.kind() {
        ErrorKind::PermissionDenied if is_bin && cfg!(target_os = "macos") => {
            "Showing the bin needs Full Disk Access: System Settings, Privacy & Security, Full Disk Access, then add Silverfish.".into()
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
            preview: None,
            preview_wanted: None,
            filter_focused: false,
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
