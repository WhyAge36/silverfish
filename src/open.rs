//! Handing files to other apps: the default app, or a quick look.

use std::io;
use std::path::{Path, PathBuf};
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

/// Opens the settings where Full Disk Access is given (macOS).
pub fn full_disk_access_settings() -> io::Result<()> {
    spawn(
        Command::new("open")
            .arg("x-apple.systempreferences:com.apple.preference.security?Privacy_AllFiles"),
    )
}

/// How Silverfish takes a quick look at a file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Peeker {
    /// The `peek` tool: one Quick Look window that later peeks reuse.
    Peek(PathBuf),
    /// macOS's own Quick Look, through `qlmanage`.
    QuickLook,
    /// No quick look here: the default app.
    DefaultApp,
}

impl Peeker {
    /// `configured` is the config's `peek`: a path, or a name looked up on
    /// the way to the app. Without one, `peek` is looked for.
    pub fn find(configured: Option<&str>, home: &Path) -> Self {
        let wanted = configured.unwrap_or("peek");
        if let Some(found) = find_program(wanted, home) {
            return Peeker::Peek(found);
        }
        if configured.is_some() {
            eprintln!("silverfish: peek: {wanted} not found");
        }
        if cfg!(target_os = "macos") {
            Peeker::QuickLook
        } else {
            Peeker::DefaultApp
        }
    }

    pub fn peek(&self, path: &Path) -> io::Result<()> {
        match self {
            Peeker::Peek(program) => spawn(Command::new(program).arg(path)),
            Peeker::QuickLook => spawn(Command::new("qlmanage").arg("-p").arg(path)),
            Peeker::DefaultApp => default_app(path),
        }
    }
}

/// `name` as an executable: a path as given (with `~/` expanded), or a
/// name looked up on PATH and then where Nix and Homebrew install programs.
/// Apps started from the Dock or Finder get a short PATH without those.
fn find_program(name: &str, home: &Path) -> Option<PathBuf> {
    let executable = |p: &Path| {
        use std::os::unix::fs::PermissionsExt;
        std::fs::metadata(p).is_ok_and(|m| m.is_file() && m.permissions().mode() & 0o111 != 0)
    };
    if name.contains('/') {
        let path = crate::fs::expand(name, home);
        return executable(&path).then_some(path);
    }
    let user = std::env::var("USER").unwrap_or_default();
    let path = std::env::var_os("PATH").unwrap_or_default();
    std::env::split_paths(&path)
        .chain([
            home.join(".nix-profile/bin"),
            PathBuf::from(format!("/etc/profiles/per-user/{user}/bin")),
            PathBuf::from("/run/current-system/sw/bin"),
            PathBuf::from("/nix/var/nix/profiles/default/bin"),
            PathBuf::from("/opt/homebrew/bin"),
            PathBuf::from("/usr/local/bin"),
            home.join(".local/bin"),
        ])
        .map(|dir| dir.join(name))
        .find(|p| executable(p))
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn peek_is_found_by_path_or_falls_back() {
        let dir = tempfile::tempdir().unwrap();
        let tool = dir.path().join("my-peek");
        std::fs::write(&tool, "#!/bin/sh\n").unwrap();
        let fallback = if cfg!(target_os = "macos") {
            Peeker::QuickLook
        } else {
            Peeker::DefaultApp
        };
        // Not executable yet: not a peek.
        assert_eq!(Peeker::find(Some("~/my-peek"), dir.path()), fallback);
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&tool, std::fs::Permissions::from_mode(0o755)).unwrap();
        assert_eq!(
            Peeker::find(Some("~/my-peek"), dir.path()),
            Peeker::Peek(tool)
        );
        assert_eq!(
            Peeker::find(Some("no-such-peek-anywhere"), dir.path()),
            fallback
        );
    }
}
