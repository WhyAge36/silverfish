{
  lib,
  stdenv,
  rustPlatform,
  pkg-config,
  aws-lc,
  sqlite,
  patchelf,
  librsvg,
  libicns,
  runtimeLibs ? [ ],
}:

rustPlatform.buildRustPackage rec {
  pname = "moth";
  version = (lib.importTOML ../Cargo.toml).workspace.package.version;

  src = lib.fileset.toSource {
    root = ../.;
    fileset = lib.fileset.unions [
      ../Cargo.toml
      ../Cargo.lock
      ../crates
      ../assets
    ];
  };

  cargoLock.lockFile = ../Cargo.lock;

  # nixpkgs' Rust tooling links C dependencies against nixpkgs' own copies
  # (found through pkg-config) instead of the crates' bundled sources.
  nativeBuildInputs = [
    pkg-config
  ]
  ++ lib.optionals stdenv.hostPlatform.isLinux [ patchelf ]
  ++ lib.optionals stdenv.hostPlatform.isDarwin [
    librsvg
    libicns
  ];
  buildInputs = [
    aws-lc
    sqlite
  ];

  # Linux: a desktop entry and icon. macOS: Moth.app, with bin/moth pointing
  # into it, so it starts from Finder, Spotlight and the Dock.
  postInstall =
    if stdenv.hostPlatform.isDarwin then
      ''
        app=$out/Applications/Moth.app/Contents
        mkdir -p $app/MacOS $app/Resources .icon
        substitute assets/Info.plist $app/Info.plist --subst-var-by version ${version}
        for size in 16 32 128 256 512 1024; do
          rsvg-convert -w $size -h $size assets/moth.svg -o .icon/moth_$size.png
        done
        png2icns $app/Resources/moth.icns .icon/*.png
        mv $out/bin/moth $app/MacOS/moth
        ln -s $app/MacOS/moth $out/bin/moth
      ''
    else
      ''
        install -Dm644 assets/moth.desktop $out/share/applications/moth.desktop
        install -Dm644 assets/moth.svg $out/share/icons/hicolor/scalable/apps/moth.svg
      '';

  # winit and wgpu dlopen Wayland, X11 and Vulkan at runtime.
  postFixup = lib.optionalString stdenv.hostPlatform.isLinux ''
    patchelf --add-rpath ${lib.makeLibraryPath runtimeLibs} $out/bin/moth
  '';

  meta = {
    description = "A minimal, fast mail client";
    license = lib.licenses.gpl3Plus;
    mainProgram = "moth";
    platforms = lib.platforms.linux ++ lib.platforms.darwin;
  };
}
