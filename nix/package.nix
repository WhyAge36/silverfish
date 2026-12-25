{
  lib,
  stdenv,
  rustPlatform,
  pkg-config,
  aws-lc,
  sqlite,
  patchelf,
  runtimeLibs ? [ ],
}:

rustPlatform.buildRustPackage {
  pname = "moth";
  version = (lib.importTOML ../Cargo.toml).workspace.package.version;

  src = lib.fileset.toSource {
    root = ../.;
    fileset = lib.fileset.unions [
      ../Cargo.toml
      ../Cargo.lock
      ../crates
    ];
  };

  cargoLock.lockFile = ../Cargo.lock;

  # nixpkgs' Rust tooling links C dependencies against nixpkgs' own copies
  # (found through pkg-config) instead of the crates' bundled sources.
  nativeBuildInputs = [ pkg-config ] ++ lib.optionals stdenv.hostPlatform.isLinux [ patchelf ];
  buildInputs = [
    aws-lc
    sqlite
  ];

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
