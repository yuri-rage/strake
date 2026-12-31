{
  description = "strake — ArduPilot log review tool";
  inputs.nixpkgs.url = "github:NixOS/nixpkgs/nixos-unstable";
  # Rust as rust-toolchain.toml names it, the same version CI installs with rustup.
  inputs.rust-overlay = {
    url = "github:oxalica/rust-overlay";
    inputs.nixpkgs.follows = "nixpkgs";
  };
  outputs = { self, nixpkgs, rust-overlay }:
    let
      systems = [ "x86_64-linux" "aarch64-linux" "aarch64-darwin" ];
      forAll = f: nixpkgs.lib.genAttrs systems (s: f (import nixpkgs {
        system = s;
        overlays = [ rust-overlay.overlays.default ];
      }));
      pinned = (builtins.fromTOML (builtins.readFile ./rust-toolchain.toml)).toolchain;
      toolchain = pkgs: pkgs.rust-bin.fromRustupToolchain pinned;
      # Loaded at run time (dlopen) by the windowing and GPU code, not linked. Linux only:
      # macOS has its own frameworks.
      runtimeLibs = pkgs: pkgs.lib.optionals pkgs.stdenv.hostPlatform.isLinux (with pkgs; [
        wayland libxkbcommon libGL vulkan-loader fontconfig freetype
        libx11 libxcursor libxrandr libxi
      ]);
    in {
      # `nix build` gives strake, strake-convert and strake-dump in result/bin.
      packages = forAll (pkgs: {
        default = (pkgs.makeRustPlatform {
          cargo = toolchain pkgs;
          rustc = toolchain pkgs;
        }).buildRustPackage {
          pname = "strake";
          version = (builtins.fromTOML (builtins.readFile ./Cargo.toml)).workspace.package.version;
          src = self;
          cargoLock.lockFile = ./Cargo.lock;
          nativeBuildInputs = [ pkgs.pkg-config ] ++ pkgs.lib.optionals pkgs.stdenv.hostPlatform.isLinux [ pkgs.patchelf ];
          # The TLS library's crypto (aws-lc-sys) links the system AWS-LC under nixpkgs; the
          # video's sound plays through ALSA on Linux.
          buildInputs = [ pkgs.aws-lc ] ++ pkgs.lib.optionals pkgs.stdenv.hostPlatform.isLinux [ pkgs.alsa-lib ];
          # The GUI finds its windowing and GPU libraries through the binary's search path.
          postInstall = pkgs.lib.optionalString pkgs.stdenv.hostPlatform.isLinux ''
            install -Dm644 crates/strake/assets/strake-icon-256.png $out/share/icons/hicolor/256x256/apps/strake.png
            install -Dm644 crates/strake/assets/strake-icon-512.png $out/share/icons/hicolor/512x512/apps/strake.png
            install -Dm644 crates/strake/assets/strake-icon.svg $out/share/icons/hicolor/scalable/apps/strake.svg
            install -Dm644 /dev/stdin $out/share/applications/strake.desktop <<EOF
            [Desktop Entry]
            Name=Strake
            Comment=ArduPilot log viewer
            Exec=strake %F
            Icon=strake
            Type=Application
            Categories=Utility;Science;
            Terminal=false
            StartupWMClass=strake
            EOF
          '';
          postFixup = pkgs.lib.optionalString pkgs.stdenv.hostPlatform.isLinux ''
            patchelf --add-rpath ${pkgs.lib.makeLibraryPath (runtimeLibs pkgs)} $out/bin/strake
          '';
          meta = {
            description = "ArduPilot log review tool";
            license = pkgs.lib.licenses.gpl3Plus;
            mainProgram = "strake";
          };
        };
      });

      devShells = forAll (pkgs: {
        default = pkgs.mkShell {
          # cmake: for the TLS library's C build (aws-lc), where it wants it.
          # oxipng: recompresses the pictures scripts/screenshots.sh takes.
          # rust-src and rust-analyzer: for the editor, so not in rust-toolchain.toml (CI
          # doesn't need them).
          packages = [
            (pkgs.rust-bin.fromRustupToolchain (pinned // {
              components = pinned.components ++ [ "rust-src" "rust-analyzer" ];
            }))
          ] ++ (with pkgs; [ pkg-config cmake oxipng ]);
          # alsa-lib: linked (not loaded at run time) for the video's sound.
          buildInputs = runtimeLibs pkgs ++ pkgs.lib.optionals pkgs.stdenv.hostPlatform.isLinux [ pkgs.alsa-lib ];
          LD_LIBRARY_PATH = pkgs.lib.makeLibraryPath (runtimeLibs pkgs);
        };
      });
    };
}
