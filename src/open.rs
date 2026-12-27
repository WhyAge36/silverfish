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
            Peeker::Peek(program) => {
                spawn(Command::new(program).arg(path))?;
                bring_peek_forward();
                Ok(())
            }
            Peeker::QuickLook => spawn(Command::new("qlmanage").arg("-p").arg(path)),
            Peeker::DefaultApp => default_app(path),
        }
    }
}

/// Lets peek's window come to the front. macOS only lets the active app
/// hand activation on: peek, started in the background, cannot take it on
/// its own. Peek writes its process id to `$TMPDIR/peek.pid`; once that
/// process has started, Silverfish (active, since a key was just typed in
/// it) activates it.
#[cfg(target_os = "macos")]
fn bring_peek_forward() {
    use objc2_app_kit::{NSApplicationActivationOptions, NSRunningApplication};
    use std::time::{Duration, Instant};

    let pid_file = std::env::temp_dir().join("peek.pid");
    std::thread::spawn(move || {
        let started = Instant::now();
        // A peek already open shows the file itself; a new one takes a
        // moment to start and write its id.
        while started.elapsed() < Duration::from_secs(3) {
            let pid = std::fs::read_to_string(&pid_file)
                .ok()
                .and_then(|s| s.trim().parse::<libc::pid_t>().ok());
            if let Some(app) =
                pid.and_then(NSRunningApplication::runningApplicationWithProcessIdentifier)
                && app.isFinishedLaunching()
            {
                app.activateFromApplication_options(
                    &NSRunningApplication::currentApplication(),
                    NSApplicationActivationOptions::empty(),
                );
                return;
            }
            std::thread::sleep(Duration::from_millis(30));
        }
    });
}

#[cfg(not(target_os = "macos"))]
fn bring_peek_forward() {}

/// How `e` opens files: an editor in a terminal window.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Editor {
    /// The editor, found where `find_program` looks (a terminal started
    /// from here does not read the shell's PATH).
    pub editor: PathBuf,
    /// The terminal command the editor is put after. Empty: the editor
    /// runs on its own.
    pub terminal: Vec<String>,
}

impl Editor {
    pub fn find(editor: &str, terminal: Vec<String>, home: &Path) -> Option<Self> {
        let found = find_program(editor, home);
        if found.is_none() {
            eprintln!("silverfish: editor: {editor} not found");
        }
        Some(Self {
            editor: found?,
            terminal,
        })
    }

    /// Opens `path` (a file or a folder) in the editor, working in
    /// `folder`.
    pub fn edit(&self, path: &Path, folder: &Path) -> io::Result<()> {
        let Some((program, words)) = self.terminal.split_first() else {
            return spawn(Command::new(&self.editor).arg(path).current_dir(folder));
        };
        // Terminals start in a folder of their own choosing (Ghostty: the
        // last window's), so a shell steps into the folder first.
        spawn(
            Command::new(program)
                .args(words)
                .args(["/bin/sh", "-c", "cd \"$1\" && shift && exec \"$@\"", "sh"])
                .arg(folder)
                .arg(&self.editor)
                .arg(path),
        )
    }
}

/// The terminal Ghostty, in a new window.
pub fn default_terminal() -> Vec<String> {
    let words: &[&str] = if cfg!(target_os = "macos") {
        &["open", "-na", "Ghostty", "--args", "-e"]
    } else {
        &["ghostty", "-e"]
    };
    words.iter().map(|w| (*w).to_owned()).collect()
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
    fn the_editor_goes_after_the_terminal() {
        let dir = tempfile::tempdir().unwrap();
        let out = dir.path().join("out");
        // A "terminal" that writes down what it was asked to run.
        // A "terminal" that runs what it is given after `-e`.
        let terminal = dir.path().join("term");
        std::fs::write(&terminal, "#!/bin/sh\nshift\nexec \"$@\"\n").unwrap();
        // An "editor" that writes down where it ran and on what.
        let ed = dir.path().join("ed");
        std::fs::write(
            &ed,
            format!("#!/bin/sh\necho \"$PWD $1\" > {}\n", out.display()),
        )
        .unwrap();
        use std::os::unix::fs::PermissionsExt;
        for program in [&terminal, &ed] {
            std::fs::set_permissions(program, std::fs::Permissions::from_mode(0o755)).unwrap();
        }
        let editor = Editor {
            editor: ed,
            terminal: vec![terminal.to_string_lossy().into_owned(), "-e".into()],
        };
        let sub = dir.path().canonicalize().unwrap().join("sub");
        std::fs::create_dir(&sub).unwrap();
        editor.edit(&sub.join("a.txt"), &sub).unwrap();
        let wrote = (0..200).find_map(|_| {
            std::thread::sleep(std::time::Duration::from_millis(10));
            std::fs::read_to_string(&out).ok().filter(|s| !s.is_empty())
        });
        let d = sub.display();
        assert_eq!(wrote.unwrap().trim(), format!("{d} {d}/a.txt"));
    }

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
