{
  description = "inlark — a considered home for your email";
  inputs.nixpkgs.url = "github:NixOS/nixpkgs/nixos-unstable";
  outputs = { self, nixpkgs }:
    let
      systems = [ "x86_64-linux" "aarch64-linux" ];
      eachSystem = f: nixpkgs.lib.genAttrs systems (system: f (import nixpkgs { inherit system; }));
    in {
      packages = eachSystem (pkgs: rec {
        inlark = pkgs.callPackage ./nix/package.nix { };
        inlark-native = pkgs.callPackage ./nix/native-package.nix { };
        inlark-native-migration = inlark-native.migration;
        default = inlark;
      });
      nixosModules.default = import ./nix/module.nix;
      devShells = eachSystem (pkgs: rec {
        native = pkgs.mkShell {
          nativeBuildInputs = with pkgs; [
            cargo rustc rustfmt clang cmake ninja perl python3 pkg-config rustPlatform.bindgenHook
          ];
          buildInputs = with pkgs; [
            openssl fontconfig freetype libxkbcommon libxcb wayland vulkan-loader
            dbus libx11 libxext zlib
          ];
          LD_LIBRARY_PATH = pkgs.lib.makeLibraryPath (with pkgs; [
            wayland libxkbcommon libxcb vulkan-loader fontconfig
          ]) + ":/run/opengl-driver/lib";
        };
        default = pkgs.mkShell {
          inputsFrom = [ native ];
          inherit (native) LD_LIBRARY_PATH;
          packages = with pkgs; [ nodejs_24 pnpm_12 electron_44 python3 dbus ];
          ELECTRON_SKIP_BINARY_DOWNLOAD = "1";
          ELECTRON_EXEC_PATH = "${pkgs.electron_44}/bin/electron";
          shellHook = ''
            export ELECTRON_OZONE_PLATFORM_HINT=auto
          '';
        };
      });
      checks = eachSystem (pkgs: { build = self.packages.${pkgs.stdenv.hostPlatform.system}.default; });
    };
}
