{
  description = "SWMM+, the Savage Wind Mod Manager Plus (Rust workspace). Nix flake from SWMM by fud, added there by Supersonic2510.";

  inputs = {
    nixpkgs.url = "github:NixOS/nixpkgs/nixos-unstable";
    crane.url = "github:ipetkov/crane";
  };

  outputs = { self, nixpkgs, crane }:
    let
      supportedSystems = [ "x86_64-linux" "aarch64-linux" ];
      forAllSystems = nixpkgs.lib.genAttrs supportedSystems;
    in
    {
      packages = forAllSystems (system:
        let
          pkgs = nixpkgs.legacyPackages.${system};
          craneLib = crane.mkLib pkgs;

          runtimeLibs = with pkgs; [
            wayland
            libxkbcommon
            libGL
            vulkan-loader
            fontconfig
            freetype
            gtk3
            glib
            libX11
            libXcursor
            libXi
            libXrandr
          ];
        in
        {
          default = craneLib.buildPackage {
            pname = "swmmplus";
            version = "git";
            src = ./.;
            cargoArtifacts = null;
            strictDeps = true;

            nativeBuildInputs = with pkgs; [
              pkg-config
              cmake
              makeWrapper
              rustPlatform.bindgenHook
            ];

            dontUseCmakeConfigure = true;

            buildInputs = with pkgs; [
              openssl
              dbus
              udev
            ] ++ runtimeLibs;

            preBuild = ''
              if [ -n "$CARGO_HOME" ] && [ -f "$CARGO_HOME/config.toml" ]; then
                VENDOR_DIR=$(grep -oE '/nix/store/[^"]+-vendor-cargo-deps' "$CARGO_HOME/config.toml" | head -n1)
                if [ -n "$VENDOR_DIR" ]; then
                  cp -rL "$VENDOR_DIR" /build/vendor-writable
                  chmod -R u+w /build/vendor-writable
                  sed -i "s|$VENDOR_DIR|/build/vendor-writable|g" "$CARGO_HOME/config.toml"
                fi
              fi
            '';

            postFixup = ''
              for bin in $out/bin/*; do
                wrapProgram "$bin" \
                  --prefix LD_LIBRARY_PATH : "${pkgs.lib.makeLibraryPath runtimeLibs}"
              done
            '';
          };
        });

      apps = forAllSystems (system: {
        default = {
          type = "app";
          program = "${self.packages.${system}.default}/bin/swmm";
        };
      });

      devShells = forAllSystems (system:
        let
          pkgs = nixpkgs.legacyPackages.${system};
        in
        {
          default = pkgs.mkShell {
            inputsFrom = [ self.packages.${system}.default ];
            packages = with pkgs; [ rustc cargo rust-analyzer clippy ];
          };
        });
    };
}
