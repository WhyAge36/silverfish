<p align="center"><img src="assets/silverfish.png" alt="Silverfish icon" width="160"></p>

# Silverfish

A keyboard-driven file browser in the look of
[Moth](https://github.com/WhyAge36/moth), built on
[Dusk](https://github.com/WhyAge36/dusk) and [iced](https://iced.rs):
places on the left, the folder in the middle, a preview on the right, the path along the bottom.
The preview shows a folder as the next column (entering it slides it
over), images (PNG, JPEG, GIF, WebP, BMP, TIFF, SVG) and the start of text
files, with code coloured; for the rest (PDFs, video, documents, HEIC
photos) it asks Quick Look on macOS, and on Linux shows the thumbnail
another app has cached.
Very wide windows (from 1500 points) also show the folder above on the
left; narrow ones (below 860) drop the preview, and detail columns that do
not fit beside a name are left out.
`silverfish [path]` opens a folder, or a file's folder with it selected.

    nix run github:WhyAge36/silverfish
    nix develop -c cargo run    # from a checkout

With home-manager, add the flake as an input and import
`silverfish.homeManagerModules.default`:

```nix
programs.silverfish = {
  enable = true;
  favourites = [ "~" "~/Documents" "~/Programming" ];
  details = [ "size" "modified" ];    # columns at startup; i changes them
  editor = pkgs.neovim;                # what e opens files in (nvim by default)
  syntax.keyword = "#c678dd";          # code colours: keyword, function,
                                       # string, type, constant, comment
  defaultFileManager = true; # Linux: folders open in Silverfish
};
```

Its colours follow `programs.moth.theme` unless set (when Moth's module is
there too). Without Nix, write
`~/.config/silverfish/config.toml` (`favourites`, `show_hidden`, `peek`,
`details`, `editor`, `terminal`, `[theme]`, `[syntax]`).

`e` opens a text file or a folder in the editor, in a new Ghostty window
started in the folder shown; `terminal` names another terminal (the editor
and the file go after its words), or `[ ]` for an editor with its own
window.

Peeking uses `peek`, found on PATH or in the Nix and Homebrew profiles, or
set as `programs.silverfish.peek = pkgs.peek;` (a path works too). Without
it, macOS's Quick Look opens directly, and on Linux the default app.

| Key | Action |
|---|---|
| `j` / `k`, arrows | next / previous item |
| `l`, right arrow | enter a folder |
| `Enter` | enter a folder; on a file, peek at it with [peek](https://github.com/WhyAge36/peek) |
| `h` | up a level, with the folder you came from selected |
| `o` | open in the default app |
| `e` | edit: a text file or folder in nvim, in a new terminal window |
| `Shift`+`j` / `k` | select while moving; tap `Shift` alone to select or unselect one item |
| `Esc` | clear the selection (or close the filter or path) |
| `/` | filter this folder |
| `f` | find anything below this folder by a few letters of its name or path (respects `.gitignore`); arrows or `Ctrl`+`j`/`k` choose, `Enter` goes there |
| `s` | sort: a panel where each order has a letter (`n` name, `k` kind, `s` size, `m` modified, `c` created); the same letter again turns it around; folders stay first |
| `i` | detail columns: a panel where each column has a letter (`k` kind, `s` size, `m` modified, `c` created, `p` permissions); `i` or `Esc` closes it |
| `g` | type a path to go to |
| `1`-`9` | favourites |
| `.` | show or hide hidden items |
| `r` | rename (`Enter` to keep, `Esc` to leave it) |
| `n` | new folder, ready to name |
| `d` `d` | move to the bin: the first `d` asks, any other key takes it back |
| `y` / `p` | copy / paste here |
| hold `Space` | carry the selection: it lifts onto a card, walk with `h`/`j`/`k`/`l`, let go to move it into the folder you are in; `Esc` puts it back |
| `Esc` | also stops a copy or move under way |
| `u` | in the bin: put back where it came from |
| `z` | undo the last change: a move, rename, new folder, paste or bin (several times for older ones); nothing is deleted for good, undone copies go to the bin |
| `E` | eject the drive this folder is on (removable drives also have a button) |

With the mouse: drag rows onto a folder (in the list, the folder above or
the sidebar) to move them there, holding Option to copy instead. Files
dropped in from other apps are copied into the folder shown. Dragging out
of Silverfish into other apps does not work yet.

These act on the selection, or else the item under the cursor. A name
that is taken becomes "name 2". Folders update on their own when their
contents change.

The bin is the system's. On macOS, Silverfish notes where the items it
binned came from (in `~/.local/state/silverfish/bin`), since only Finder
keeps that otherwise; items binned elsewhere cannot be put back from
Silverfish. Showing the bin on macOS needs Full Disk Access; Silverfish
says so there, and `o` opens the setting.

## Licence

GPL-3.0-or-later; see `LICENSE`.
