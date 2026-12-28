//! Silverfish's configuration file. There are no in-app settings: this file
//! is normally written by the home-manager module, but it can be written by
//! hand.
//!
//! Location: `$SILVERFISH_CONFIG`, else
//! `$XDG_CONFIG_HOME/silverfish/config.toml`, else
//! `~/.config/silverfish/config.toml` (the same on Linux and macOS).
//!
//! ```toml
//! favourites = ["~", "~/Documents", "~/Programming"]
//! show_hidden = false
//! details = ["size", "modified"]   # also "created", "kind", "permissions"
//! sort = "modified"        # or "name", "size", "created", "kind"
//! sort_reversed = false
//! peek = "/path/to/peek"   # optional; found on its own when installed
//! editor = "nvim"          # what e opens files in
//! terminal = ["open", "-na", "Ghostty", "--args", "-e"]
//!
//! [theme]
//! accent = "#78baff"
//!
//! [syntax]                 # code in the preview; all optional
//! keyword = "#c678dd"
//! function = "#61afef"
//! string = "#98c379"
//! type = "#e5c07b"
//! constant = "#d19a66"
//! comment = "#5c6370"
//! ```

use std::path::{Path, PathBuf};

use dusk::theme::Theme;
use serde::Deserialize;

#[derive(Debug, Clone, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Config {
    /// The sidebar's favourites, `~/...` or absolute; `1`-`9` jump to them.
    pub favourites: Vec<String>,
    /// Whether hidden items show at startup; `.` toggles it.
    pub show_hidden: bool,
    /// The `peek` tool Enter uses for files, as a path or a name. Unset, it
    /// is looked for; without it, Quick Look itself (or the default app).
    pub peek: Option<String>,
    /// The editor `e` opens text files and folders in, a path or a name.
    pub editor: String,
    /// The terminal the editor runs in: the editor and the file go after
    /// these words. Empty for an editor with its own window.
    pub terminal: Vec<String>,
    pub theme: Theme,
    /// The order of items at startup; `s` changes it.
    pub sort: crate::sort::By,
    /// Whether that order is turned around.
    pub sort_reversed: bool,
    /// The columns beside each name at startup; `i` changes them.
    pub details: Vec<crate::details::Column>,
    /// Colours for code in the preview.
    pub syntax: crate::highlight::Colours,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            favourites: crate::places::default_favourites(),
            show_hidden: false,
            peek: None,
            editor: "nvim".into(),
            terminal: crate::open::default_terminal(),
            theme: Theme::default(),
            syntax: Default::default(),
            details: Vec::new(),
            sort: Default::default(),
            sort_reversed: false,
        }
    }
}

impl Config {
    pub fn default_path(home: &Path) -> PathBuf {
        let env = |key| std::env::var_os(key).filter(|v| !v.is_empty());
        if let Some(path) = env("SILVERFISH_CONFIG") {
            return path.into();
        }
        env("XDG_CONFIG_HOME")
            .map(PathBuf::from)
            .unwrap_or_else(|| home.join(".config"))
            .join("silverfish")
            .join("config.toml")
    }

    /// The config at `path`; a missing file gives the defaults.
    pub fn load(path: &Path) -> Result<Self, String> {
        match std::fs::read_to_string(path) {
            Ok(text) => Self::parse(&text).map_err(|e| format!("{}: {e}", path.display())),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Self::default()),
            Err(e) => Err(format!("{}: {e}", path.display())),
        }
    }

    pub fn parse(text: &str) -> Result<Self, String> {
        let config: Self = toml::from_str(text).map_err(|e| e.message().to_owned())?;
        config.theme.check()?;
        config.syntax.check()?;
        Ok(config)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_and_checks() {
        let config =
            Config::parse("favourites = [\"~/Programming\"]\n[theme]\naccent = \"#78baff\"\n")
                .unwrap();
        assert_eq!(config.favourites, ["~/Programming"]);
        assert!(!config.show_hidden);
        assert!(Config::parse("[theme]\naccent = \"blue\"\n").is_err());
        assert!(Config::parse("favorites = []\n").is_err());
        // What the home-manager module writes.
        let written = Config::parse(
            "details = [\"size\", \"modified\"]\neditor = \"nvim\"\n\
             favourites = [\"~\"]\nshow_hidden = false\n\n\
             [syntax]\nkeyword = \"#c678dd\"\n\n[theme]\n",
        )
        .unwrap();
        assert_eq!(written.details.len(), 2);
        assert_eq!(written.syntax.keyword.as_deref(), Some("#c678dd"));
        assert!(Config::parse("[syntax]\ntype = \"purple\"\n").is_err());
        assert_eq!(
            Config::parse("").unwrap().favourites,
            crate::places::default_favourites()
        );
    }
}
