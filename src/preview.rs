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
    /// A picture; `opaque` when no part of it is see-through.
    Image {
        handle: image::Handle,
        opaque: bool,
    },
    Svg(svg::Handle),
    /// The start of a text file; `cut` when there is more. Code comes
    /// coloured too.
    Text {
        text: String,
        cut: bool,
        code: Option<crate::highlight::Spans>,
    },
    /// Nothing to show beyond the facts.
    Nothing,
}

/// What the preview of an item will most likely be, known at once from
/// its name: the pane is laid out for it while the preview is made.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Expect {
    Folder,
    Picture,
    Text,
    /// Nothing to show beyond the facts.
    Nothing,
}

pub fn expect(entry: &Entry) -> Expect {
    match entry.kind {
        Kind::Folder => Expect::Folder,
        Kind::Broken => Expect::Nothing,
        Kind::File => {
            let ext = extension(&entry.path);
            if ext == "svg" || is_image(&ext) || is_document(&ext) {
                Expect::Picture
            } else if is_binary(&ext) {
                Expect::Nothing
            } else {
                Expect::Text
            }
        }
    }
}

/// Kinds of files that are never text, to not expect it of them.
fn is_binary(ext: &str) -> bool {
    matches!(
        ext,
        "zip"
            | "gz"
            | "tgz"
            | "xz"
            | "bz2"
            | "zst"
            | "7z"
            | "rar"
            | "tar"
            | "dmg"
            | "iso"
            | "img"
            | "pkg"
            | "app"
            | "exe"
            | "dll"
            | "so"
            | "dylib"
            | "a"
            | "o"
            | "wasm"
            | "class"
            | "jar"
            | "bin"
            | "dat"
            | "db"
            | "sqlite"
            | "mp3"
            | "m4a"
            | "wav"
            | "flac"
            | "ogg"
            | "aac"
            | "ttf"
            | "otf"
            | "woff"
            | "woff2"
            | "ico"
            | "icns"
    )
}

/// The preview for `entry`. Blocking: run it off the main thread.
/// `still_wanted` lets slow previews give up when the cursor has moved on.
pub fn make(entry: &Entry, show_hidden: bool, still_wanted: impl Fn() -> bool) -> Preview {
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
        // Pipes, sockets and devices have nothing to show, and reading one
        // could wait forever.
        Kind::File if !std::fs::metadata(&entry.path).is_ok_and(|m| m.is_file()) => {
            Preview::Nothing
        }
        Kind::File => {
            let ext = extension(&entry.path);
            if ext == "svg" {
                Preview::Svg(svg::Handle::from_path(&entry.path))
            } else if is_image(&ext) && entry.size <= IMAGE_BYTES {
                picture(&entry.path)
                    .or_else(|| system_preview(entry, still_wanted))
                    .unwrap_or(Preview::Nothing)
            } else if is_document(&ext) {
                system_preview(entry, still_wanted).unwrap_or(Preview::Nothing)
            } else {
                text(&entry.path, entry.size)
                    .or_else(|| system_preview(entry, still_wanted))
                    .unwrap_or(Preview::Nothing)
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

/// How long to wait before asking the system for a preview: stepping
/// through a folder passes most items quicker than this, and they need
/// none.
const SYSTEM_DELAY: std::time::Duration = std::time::Duration::from_millis(150);
/// The longest the system may take for one preview.
#[cfg(target_os = "macos")]
const SYSTEM_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(10);

/// What the system can show of a file Silverfish cannot read itself: a
/// PDF's first page, a frame of a video, a document, a HEIC photo.
fn system_preview(entry: &Entry, still_wanted: impl Fn() -> bool) -> Option<Preview> {
    if entry.size == 0 {
        return None;
    }
    std::thread::sleep(SYSTEM_DELAY);
    if !still_wanted() {
        return None;
    }
    let png = system_thumbnail(entry)?;
    picture(&png)
}

/// Quick Look's thumbnail of the file, made by `qlmanage` and kept in a
/// temporary folder, one per version of the file.
#[cfg(target_os = "macos")]
fn system_thumbnail(entry: &Entry) -> Option<std::path::PathBuf> {
    use std::hash::{Hash, Hasher};
    use std::process::{Command, Stdio};
    use std::time::Instant;

    let mut key = std::collections::hash_map::DefaultHasher::new();
    (&entry.path, entry.size, entry.modified).hash(&mut key);
    let dir = std::env::temp_dir()
        .join("silverfish-previews")
        .join(format!("{:016x}", key.finish()));
    let png = dir.join(format!("{}.png", entry.path.file_name()?.to_string_lossy()));
    if png.exists() {
        return Some(png);
    }
    std::fs::create_dir_all(&dir).ok()?;
    let mut child = Command::new("qlmanage")
        .args(["-t", "-s", "1200", "-o"])
        .arg(&dir)
        .arg(&entry.path)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .ok()?;
    let started = Instant::now();
    loop {
        match child.try_wait() {
            Ok(Some(_)) => break,
            Ok(None) if started.elapsed() < SYSTEM_TIMEOUT => {
                std::thread::sleep(std::time::Duration::from_millis(30));
            }
            _ => {
                let _ = child.kill();
                let _ = child.wait();
                return None;
            }
        }
    }
    png.exists().then_some(png)
}

/// The thumbnail another app already made, in the freedesktop thumbnail
/// cache (`~/.cache/thumbnails`), named by the MD5 of the file's URI.
#[cfg(not(target_os = "macos"))]
fn system_thumbnail(entry: &Entry) -> Option<std::path::PathBuf> {
    let cache = std::env::var_os("XDG_CACHE_HOME")
        .filter(|v| !v.is_empty())
        .map(std::path::PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|h| Path::new(&h).join(".cache")))?
        .join("thumbnails");
    let name = format!("{:x}.png", md5::compute(file_uri(&entry.path)));
    ["xx-large", "x-large", "large", "normal"]
        .iter()
        .map(|size| cache.join(size).join(&name))
        .find(|p| p.exists())
}

/// `file://` and the path, with bytes outside the unreserved set
/// percent-encoded, as the thumbnail spec asks.
#[cfg(not(target_os = "macos"))]
fn file_uri(path: &Path) -> String {
    use std::os::unix::ffi::OsStrExt;
    let mut uri = String::from("file://");
    for &b in path.as_os_str().as_bytes() {
        if b.is_ascii_alphanumeric() || b"-._~/".contains(&b) {
            uri.push(b as char);
        } else {
            uri.push_str(&format!("%{b:02X}"));
        }
    }
    uri
}

/// Files that are better seen than read, even when they are text inside:
/// for these the system's preview comes first.
fn is_document(ext: &str) -> bool {
    matches!(
        ext,
        "pdf"
            | "ps"
            | "eps"
            | "ai"
            | "epub"
            | "rtf"
            | "rtfd"
            | "doc"
            | "docx"
            | "xls"
            | "xlsx"
            | "ppt"
            | "pptx"
            | "odt"
            | "ods"
            | "odp"
            | "pages"
            | "numbers"
            | "key"
            | "mov"
            | "mp4"
            | "m4v"
            | "avi"
            | "mkv"
            | "webm"
            | "heic"
            | "heif"
            | "avif"
            | "psd"
            | "raw"
            | "cr2"
            | "nef"
            | "dng"
            | "usdz"
            | "sketch"
            | "fig"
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
    let opaque = rgba.pixels().all(|p| p[3] == 255);
    Some(Preview::Image {
        handle: image::Handle::from_rgba(width, height, rgba.into_raw()),
        opaque,
    })
}

/// Whether the file at `path` is text, going by its start.
pub fn is_text(path: &Path) -> bool {
    // Pipes and devices are not read: that could wait forever.
    let Ok(meta) = std::fs::metadata(path) else {
        return false;
    };
    if !meta.is_file() {
        return false;
    }
    let size = meta.len();
    // An empty file is fine to write in.
    size == 0 || text(path, size).is_some()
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
    let text = text.trim_end().to_owned();
    Some(Preview::Text {
        code: crate::highlight::highlight(path, &text),
        text,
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

        match make(&entry(&root.join("notes.md")), false, || true) {
            Preview::Text { text, cut, .. } => {
                assert_eq!(text, "# Title\n    indented");
                assert!(!cut);
            }
            other => panic!("{other:?}"),
        }
        assert!(matches!(
            make(&entry(&root.join("blob.bin")), false, || false),
            Preview::Nothing
        ));
        match make(&entry(&root.join("sub")), false, || true) {
            Preview::Folder(Ok((items, count))) => {
                assert_eq!(count, 1);
                assert_eq!(items[0].name, "seen");
            }
            other => panic!("{other:?}"),
        }
    }

    /// Quick Look draws a PDF's first page. Uses qlmanage: run by hand
    /// with --ignored.
    #[cfg(target_os = "macos")]
    #[test]
    #[ignore]
    fn quick_look_previews_a_pdf() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("page.pdf");
        std::fs::write(&path, MINIMAL_PDF).unwrap();
        match make(&entry(&path), false, || true) {
            Preview::Image {
                handle: image::Handle::Rgba { width, height, .. },
                ..
            } => {
                assert!(width > 100 && height > 100, "{width}x{height}");
            }
            other => panic!("{other:?}"),
        }
    }

    #[cfg(target_os = "macos")]
    const MINIMAL_PDF: &str = "%PDF-1.4\n1 0 obj<</Type/Catalog/Pages 2 0 R>>endobj\n2 0 obj<</Type/Pages/Kids[3 0 R]/Count 1>>endobj\n3 0 obj<</Type/Page/Parent 2 0 R/MediaBox[0 0 300 400]/Contents 4 0 R/Resources<</Font<</F1 5 0 R>>>>>>endobj\n4 0 obj<</Length 44>>stream\nBT /F1 24 Tf 40 300 Td (Silverfish) Tj ET\nendstream endobj\n5 0 obj<</Type/Font/Subtype/Type1/BaseFont/Helvetica>>endobj\ntrailer<</Root 1 0 R>>\n%%EOF\n";

    #[test]
    fn long_text_is_cut() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("long.txt");
        std::fs::write(&path, "line\n".repeat(1000)).unwrap();
        match make(&entry(&path), false, || true) {
            Preview::Text { text, cut, .. } => {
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
        match make(&entry(&path), false, || true) {
            Preview::Image { handle, .. } => {
                let image::Handle::Rgba { width, height, .. } = handle else {
                    panic!("not decoded");
                };
                assert_eq!((width, height), (2048, 512));
            }
            other => panic!("{other:?}"),
        }
    }
}
