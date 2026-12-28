# home-manager module for Silverfish, the file browser.
self:
{
  config,
  lib,
  pkgs,
  ...
}:

let
  cfg = config.programs.silverfish;
  toml = pkgs.formats.toml { };
  colours = [
    "background"
    "surface"
    "text"
    "muted"
    "faint"
    "accent"
    "error"
  ];
  hues = [
    "keyword"
    "function"
    "string"
    "type"
    "constant"
    "comment"
  ];
  colour = lib.types.nullOr (lib.types.strMatching "#?[0-9a-fA-F]{6}");
  # TOML has no null, so unset values are left out.
  settings = {
    inherit (cfg) favourites;
    show_hidden = cfg.showHidden;
    inherit (cfg) details sort;
    sort_reversed = cfg.sortReversed;
    theme = lib.filterAttrs (_: v: v != null) cfg.theme;
    syntax = lib.filterAttrs (_: v: v != null) cfg.syntax;
  }
  // lib.optionalAttrs (cfg.editor != null) {
    editor = if lib.isDerivation cfg.editor then lib.getExe cfg.editor else cfg.editor;
  }
  // lib.optionalAttrs (cfg.terminal != null) { inherit (cfg) terminal; }
  // lib.optionalAttrs (cfg.peek != null) {
    peek = if lib.isDerivation cfg.peek then lib.getExe' cfg.peek "peek" else cfg.peek;
  };
in
{
  options.programs.silverfish = {
    enable = lib.mkEnableOption "Silverfish, a keyboard-driven file browser";

    package = lib.mkOption {
      type = lib.types.package;
      default = self.packages.${pkgs.stdenv.hostPlatform.system}.default;
      defaultText = lib.literalExpression "silverfish.packages.\${system}.default";
      description = "The Silverfish package to install.";
    };

    favourites = lib.mkOption {
      type = lib.types.listOf lib.types.str;
      default = [
        "~"
        "~/Desktop"
        "~/Documents"
        "~/Downloads"
      ];
      example = [
        "~"
        "~/Documents"
        "~/Programming"
      ];
      description = ''
        The sidebar's favourites, as `~/...` or absolute paths; `1`-`9` jump
        to them. Folders that do not exist are left out.
      '';
    };

    showHidden = lib.mkOption {
      type = lib.types.bool;
      default = false;
      description = "Show hidden items at startup (`.` toggles them).";
    };

    peek = lib.mkOption {
      type = lib.types.nullOr (lib.types.either lib.types.package lib.types.str);
      default = null;
      example = lib.literalExpression "pkgs.peek";
      description = ''
        The `peek` tool that Enter uses for files: a package with `bin/peek`,
        or a path. Unset, Silverfish looks for `peek` itself and otherwise
        uses Quick Look directly.
      '';
    };

    theme = lib.mkOption {
      type = lib.types.submodule {
        options = lib.genAttrs colours (
          name:
          lib.mkOption {
            type = colour;
            default = null;
            example = "#3ec6ff";
            description = "The ${name} colour, as #rrggbb. Unset keeps the default.";
          }
        );
      };
      # The same colours as Moth, when Moth's module is there too.
      default = lib.attrByPath [ "programs" "moth" "theme" ] { } config;
      defaultText = lib.literalExpression "config.programs.moth.theme";
      description = "Silverfish's colours; by default the same as Moth's.";
    };

    details = lib.mkOption {
      type = lib.types.listOf (
        lib.types.enum [
          "kind"
          "size"
          "modified"
          "created"
          "permissions"
        ]
      );
      default = [ ];
      example = [
        "size"
        "modified"
      ];
      description = ''
        The columns shown beside each name at startup. `i` opens a panel
        where each one has its own letter, to turn it on or off.
      '';
    };

    sort = lib.mkOption {
      type = lib.types.enum [
        "name"
        "kind"
        "size"
        "modified"
        "created"
      ];
      default = "name";
      description = ''
        The order of items at startup (folders always first). `s` opens a
        panel where each order has its own letter; the same letter again
        turns it around.
      '';
    };

    sortReversed = lib.mkOption {
      type = lib.types.bool;
      default = false;
      description = "Start with the order turned around (Z to A, smallest or oldest first).";
    };

    editor = lib.mkOption {
      type = lib.types.nullOr (lib.types.either lib.types.package lib.types.str);
      default = null;
      example = lib.literalExpression "pkgs.neovim";
      description = ''
        What `e` opens text files and folders in: a package, a path or a
        name. Unset, `nvim`.
      '';
    };

    terminal = lib.mkOption {
      type = lib.types.nullOr (lib.types.listOf lib.types.str);
      default = null;
      example = [
        "ghostty"
        "-e"
      ];
      description = ''
        The terminal the editor runs in; the editor and the file go after
        these words. Unset, a new Ghostty window (`open -na Ghostty --args -e`
        on macOS). `[ ]` for an editor with its own window.
      '';
    };

    syntax = lib.mkOption {
      type = lib.types.submodule {
        options = lib.genAttrs hues (
          name:
          lib.mkOption {
            type = colour;
            default = null;
            example = "#c678dd";
            description = "The colour of ${name}s in code previews, as #rrggbb.";
          }
        );
      };
      default = { };
      description = ''
        Colours for code in the preview. Unset ones keep the defaults (One
        Dark's); comments follow the theme's faint colour.
      '';
    };

    defaultFileManager = lib.mkOption {
      type = lib.types.bool;
      default = false;
      description = "Linux: open folders in Silverfish (the inode/directory handler).";
    };
  };

  config = lib.mkIf cfg.enable (
    lib.mkMerge [
      {
        home.packages = [ cfg.package ];

        xdg.configFile."silverfish/config.toml".source = toml.generate "silverfish-config.toml" settings;
      }
      (lib.mkIf (cfg.defaultFileManager && pkgs.stdenv.hostPlatform.isLinux) {
        xdg.mimeApps.enable = true;
        xdg.mimeApps.defaultApplications."inode/directory" = [ "silverfish.desktop" ];
      })
    ]
  );
}
