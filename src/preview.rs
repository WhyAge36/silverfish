//! What the preview pane shows for an item: a folder's contents, an image,
//! the start of a text file. Made off the main thread.

use std::io::Read;
use std::path::Path;

use iced::widget::{image, svg};

use crate::fs::{self, Entry, Kind};

/// Items of a folder shown at most.
const FOLDER_ITEMS: usize = 200;
/// Images are scaled down to at most this many pixels on their long side.
const IMAGE_SIDE: u32 = 2048;
/// Larger image files are not decoded.
const IMAGE_BYTES: u64 = 200 * 1024 * 1024;
/// How much of a text file is read.
const TEXT_BYTES: usize = 32 * 1024;
/// Lines of a text file shown at most.
const TEXT_LINES: usize = 300;

#[derive(Debug, Clone)]
pub enum Preview {
    /// The folder's items (hidden ones only when shown), and how many there
    /// are in all.
    Folder(Result<(Vec<Entry>, usize), String>),
    Image(image::Handle),
    Svg(svg::Handle),
    /// The start of a text file; `cut` when there is more.
    Text {
        text: String,
        cut: bool,
    },
    /// Nothing to show beyond the facts.
    Nothing,
}

/// The preview for `entry`. Blocking: run it off the main thread.
pub fn make(entry: &Entry, show_hidden: bool) -> Preview {
    match entry.kind {
        Kind::Folder => Preview::Folder(
            fs::read_folder(&entry.path)
                .map(|items| {
                    let shown: Vec<Entry> = items
                        .into_iter()
                        .filter(|e| show_hidden || !e.hidden)
                        .collect();
                    let count = shown.len();
                    (shown.into_iter().take(FOLDER_ITEMS).collect(), count)
                })
                .map_err(|e| e.to_string()),
        ),
        Kind::Broken => Preview::Nothing,
        Kind::File => {
            let ext = extension(&entry.path);
            if ext == "svg" {
                Preview::Svg(svg::Handle::from_path(&entry.path))
            } else if is_image(&ext) {
                if entry.size > IMAGE_BYTES {
                    return Preview::Nothing;
                }
                picture(&entry.path).unwrap_or(Preview::Nothing)
            } else {
                text(&entry.path, entry.size).unwrap_or(Preview::Nothing)
            }
        }
    }
}

fn extension(path: &Path) -> String {
    path.extension()
        .map(|e| e.to_string_lossy().to_lowercase())
        .unwrap_or_default()
}

fn is_image(ext: &str) -> bool {
    matches!(
        ext,
        "png" | "jpg" | "jpeg" | "gif" | "webp" | "bmp" | "tif" | "tiff"
    )
}

/// An image, decoded and scaled down here so drawing it costs nothing.
fn picture(path: &Path) -> Option<Preview> {
    let decoded = ::image::ImageReader::open(path)
        .ok()?
        .with_guessed_format()
        .ok()?
        .decode()
        .ok()?;
    let decoded = if decoded.width().max(decoded.height()) > IMAGE_SIDE {
        decoded.thumbnail(IMAGE_SIDE, IMAGE_SIDE)
    } else {
        decoded
    };
    let rgba = decoded.to_rgba8();
    let (width, height) = rgba.dimensions();
    Some(Preview::Image(image::Handle::from_rgba(
        width,
        height,
        rgba.into_raw(),
    )))
}

/// The start of a file, if it is text: valid UTF-8 without NUL bytes.
fn text(path: &Path, size: u64) -> Option<Preview> {
    let mut bytes = Vec::with_capacity(TEXT_BYTES.min(size as usize));
    std::fs::File::open(path)
        .ok()?
        .take(TEXT_BYTES as u64)
        .read_to_end(&mut bytes)
        .ok()?;
    if bytes.is_empty() || bytes.contains(&0) {
        return None;
    }
    let valid = match std::str::from_utf8(&bytes) {
        Ok(text) => text,
        // Reading stopped inside a character: keep what came before it.
        Err(e) if e.error_len().is_none() && bytes.len() - e.valid_up_to() < 4 => {
            std::str::from_utf8(&bytes[..e.valid_up_to()]).ok()?
        }
        Err(_) => return None,
    };
    let mut cut = size as usize > bytes.len();
    let mut lines = valid.lines();
    let mut text = String::new();
    for line in lines.by_ref().take(TEXT_LINES) {
        text.push_str(&line.replace('\t', "    "));
        text.push('\n');
    }
    if lines.next().is_some() {
        cut = true;
    }
    Some(Preview::Text {
        text: text.trim_end().to_owned(),
        cut,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry(path: &Path) -> Entry {
        let folder = path.parent().unwrap();
        fs::read_folder(folder)
            .unwrap()
            .into_iter()
            .find(|e| e.path == path)
            .unwrap()
    }

    #[test]
    fn text_folders_and_binary() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        std::fs::write(root.join("notes.md"), "# Title\n\tindented\n").unwrap();
        std::fs::write(root.join("blob.bin"), [0u8, 159, 146, 150]).unwrap();
        std::fs::create_dir(root.join("sub")).unwrap();
        std::fs::write(root.join("sub/.hidden"), "").unwrap();
        std::fs::write(root.join("sub/seen"), "").unwrap();

        match make(&entry(&root.join("notes.md")), false) {
            Preview::Text { text, cut } => {
                assert_eq!(text, "# Title\n    indented");
                assert!(!cut);
            }
            other => panic!("{other:?}"),
        }
        assert!(matches!(
            make(&entry(&root.join("blob.bin")), false),
            Preview::Nothing
        ));
        match make(&entry(&root.join("sub")), false) {
            Preview::Folder(Ok((items, count))) => {
                assert_eq!(count, 1);
                assert_eq!(items[0].name, "seen");
            }
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn long_text_is_cut() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("long.txt");
        std::fs::write(&path, "line\n".repeat(1000)).unwrap();
        match make(&entry(&path), false) {
            Preview::Text { text, cut } => {
                assert_eq!(text.lines().count(), TEXT_LINES);
                assert!(cut);
            }
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn images_are_decoded_and_scaled_down() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("wide.png");
        ::image::RgbaImage::new(4096, 1024).save(&path).unwrap();
        match make(&entry(&path), false) {
            Preview::Image(handle) => {
                let image::Handle::Rgba { width, height, .. } = handle else {
                    panic!("not decoded");
                };
                assert_eq!((width, height), (2048, 512));
            }
            other => panic!("{other:?}"),
        }
    }
}
