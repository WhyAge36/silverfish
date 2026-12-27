//! Silverfish's stroke icons, embedded at compile time and tinted at runtime.

use iced::Color;
use iced::widget::svg::Svg;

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

    pub fn view(self, size: f32, color: Color) -> Svg<'static> {
        moth_ui::widget::icon(self.bytes(), size, color)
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
