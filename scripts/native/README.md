# Native preview packaging

Run the **Build native preview** workflow manually to get Linux x64, macOS Intel and Apple Silicon, and Windows x64 installers as GitHub Actions artifacts. It uses the version in `apps/native/Cargo.toml` and builds from that run’s exact checkout. Windows installers are unsigned. macOS bundles are ad hoc signed for local testing and need Developer ID signing and notarization for public distribution.

Local builds use Python 3.11 or newer, stable Rust, and the platform tools below. The package script runs `cargo build --locked --release -p inlark` for the host and places installers in `apps/native/dist/`. Add `--build-only` to compile the release binary by itself.

## Linux

Build on Ubuntu 24.04 with the following dependencies.

```bash
sudo apt-get install build-essential clang libclang-dev cmake ninja-build pkg-config \
  libssl-dev libdbus-1-dev libxkbcommon-dev libxkbcommon-x11-dev libxcb1-dev \
  libwayland-dev libfontconfig1-dev libvulkan1 dpkg-dev rpm file
python3 scripts/native/package.py deb rpm
```

Place `appimagetool` on `PATH` or set `APPIMAGETOOL` to its absolute path. Use `APPIMAGE_RUNTIME_FILE` to supply a local copy of the matching Type 2 runtime for offline packaging. Run `python3 scripts/native/package.py appimage` to build the AppImage. The AppImage uses the host’s glibc, OpenSSL 3, desktop libraries, and Vulkan driver. `--appimage-extract-and-run` runs it on hosts without FUSE. [appimagetool release](https://github.com/AppImage/appimagetool/releases/tag/1.9.1) · [Type 2 runtime release](https://github.com/AppImage/type2-runtime/releases/tag/20251108)

The preview DEB and RPM both own `/usr/bin/inlark`, so they conflict with the published `inlark` package. Use the AppImage for a side-by-side trial. Native preview Flatpak packaging is deferred.

On NixOS, build the native derivation with `nix build .#inlark-native` or run it with `nix run .#inlark-native`. The default flake package continues to use Electron during the preview.

## macOS

Install full Xcode with the Metal compiler. Select it with `xcode-select` or `DEVELOPER_DIR`. Install `openssl@3` via Homebrew or set `OPENSSL_DIR` to an OpenSSL prefix with static libraries and `LICENSE.txt`.

```bash
brew install openssl@3 cmake ninja
python3 scripts/native/package.py
```

The command builds the DMG and ZIP for the machine’s architecture. The bundle uses the `app.inlark.com` identifier. For a side-by-side trial, extract the ZIP outside `/Applications`.

## Windows

Install the MSVC Rust toolchain, Visual Studio C++ Build Tools, a Windows SDK with `fxc.exe`, LLVM with `libclang.dll`, CMake, NASM, and NSIS. Add `makensis.exe` to `PATH` and set `LIBCLANG_PATH` and `GPUI_FXC_PATH` to the LLVM `bin` directory and the SDK compiler path if the tools are outside their default locations.

```powershell
vcpkg install openssl:x64-windows-static
$env:OPENSSL_DIR = "$env:VCPKG_INSTALLATION_ROOT\installed\x64-windows-static"
python scripts/native/package.py
```

The installer adds a per-user Start menu shortcut with inlark’s Windows notification identity and a mailto handler available in Windows default app settings. It installs into `%LOCALAPPDATA%\Programs\inlark-native` by default.

## Optional saved credential migration

On Nix, launch `nix run .#inlark-native-migration` once to allow inlark to use the managed Electron runtime during migration. Then launch the regular native package for daily use.

On other systems, set `INLARK_MIGRATION_ELECTRON` when launching inlark to use a separately provisioned, trusted standalone Electron runtime. On Linux and macOS, supply the absolute path to the executable inside the managed installation. On Windows, supply the absolute path to `electron.exe`.

The migration bridge reads the encrypted credential records and writes its temporary session in the new native profile. Accounts whose credentials cannot be recovered can be reconnected in settings.

## Test with a separate profile

Use `--demo` for sample mail or set `INLARK_DATA_DIR` to a new directory before launching a preview build to try a real account without using your everyday profile.
