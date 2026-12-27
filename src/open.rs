//! Handing files to other apps: the default app, or a quick look.

use std::io;
use std::path::Path;
use std::process::{Command, Stdio};

/// Opens `path` in its default app.
pub fn default_app(path: &Path) -> io::Result<()> {
    let program = if cfg!(target_os = "macos") {
        "open"
    } else {
        "xdg-open"
    };
    spawn(Command::new(program).arg(path))
}

/// A quick look at `path` without leaving Silverfish. On macOS that is
/// Quick Look; elsewhere, for now, the default app.
pub fn peek(path: &Path) -> io::Result<()> {
    if cfg!(target_os = "macos") {
        spawn(Command::new("qlmanage").arg("-p").arg(path))
    } else {
        default_app(path)
    }
}

/// Starts `command` quietly and reaps it when it ends.
fn spawn(command: &mut Command) -> io::Result<()> {
    let mut child = command
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()?;
    std::thread::spawn(move || child.wait());
    Ok(())
}
