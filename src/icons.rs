//! Silverfish's icons: SF Symbols on macOS, its own stroke SVGs (embedded
//! at compile time, tinted at runtime) elsewhere.

use iced::Color;
use iced::Element;

use crate::places::PlaceKind;

#[derive(Debug, Clone, Copy)]
pub enum Icon {
    Home,
    Folder,
    Drive,
    Bin,
    File,
    Silverfish,
    Eject,
    Filter,
    NewFolder,
    Hidden,
    Details,
}

impl Icon {
    fn bytes(self) -> &'static [u8] {
        match self {
            Icon::Home => include_bytes!("icons/home.svg"),
            Icon::Folder => include_bytes!("icons/folder.svg"),
            Icon::Drive => include_bytes!("icons/drive.svg"),
            Icon::Bin => include_bytes!("icons/bin.svg"),
            Icon::File => include_bytes!("icons/file.svg"),
            Icon::Silverfish => include_bytes!("icons/silverfish.svg"),
            Icon::Eject => include_bytes!("icons/eject.svg"),
            Icon::Filter => include_bytes!("icons/filter.svg"),
            Icon::NewFolder => include_bytes!("icons/new-folder.svg"),
            Icon::Hidden => include_bytes!("icons/hidden.svg"),
            Icon::Details => include_bytes!("icons/details.svg"),
        }
    }

    /// The SF Symbol shown instead on macOS; the app's own mark has none.
    fn symbol(self) -> Option<&'static str> {
        Some(match self {
            Icon::Home => "house",
            Icon::Folder => "folder",
            Icon::Drive => "internaldrive",
            Icon::Bin => "trash",
            Icon::File => "doc",
            Icon::Silverfish => return None,
            Icon::Eject => "eject",
            Icon::Filter => "magnifyingglass",
            Icon::NewFolder => "folder.badge.plus",
            Icon::Hidden => "eye",
            Icon::Details => "rectangle.split.3x1",
        })
    }

    /// `size` points square in `color`: an SF Symbol on macOS, the SVG
    /// elsewhere.
    pub fn view<'a, M: 'a>(self, size: f32, color: Color) -> Element<'a, M> {
        match self.symbol() {
            Some(name) => dusk::symbol::icon(name, self.bytes(), size, color),
            None => dusk::widget::icon(self.bytes(), size, color).into(),
        }
    }

    pub fn of_place(kind: PlaceKind) -> Self {
        match kind {
            PlaceKind::Home => Icon::Home,
            PlaceKind::Folder => Icon::Folder,
            PlaceKind::Drive => Icon::Drive,
            PlaceKind::Bin => Icon::Bin,
        }
    }
}
