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
  # TOML has no null, so unset values are left out.
  settings = {
    inherit (cfg) favourites;
    show_hidden = cfg.showHidden;
    theme = lib.filterAttrs (_: v: v != null) cfg.theme;
  }
  // lib.optionalAttrs (cfg.peek != null) {
    peek = if lib.isDerivation cfg.peek then lib.getExe' cfg.peek "peek" else cfg.peek;
  };
in
{
  options.programs.silverfish = {
    enable = lib.mkEnableOption "Silverfish, a keyboard-driven file browser";

    package = lib.mkOption {
      type = lib.types.package;
      default = self.packages.${pkgs.stdenv.hostPlatform.system}.silverfish;
      defaultText = lib.literalExpression "moth.packages.\${system}.silverfish";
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
            type = lib.types.nullOr (lib.types.strMatching "#?[0-9a-fA-F]{6}");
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
