{
  lib,
  rustPlatform,
  cmake,
  ninja,
  python3,
  pkg-config,
  makeWrapper,
  runCommand,
  openssl,
  dbus,
  libxkbcommon,
  libxcb,
  fontconfig,
  libGL,
  wayland,
  vulkan-loader,
  xdg-utils,
  electron_44,
}:

rustPlatform.buildRustPackage (finalAttrs: {
  pname = "inlark-native";
  version = (builtins.fromTOML (builtins.readFile ../apps/native/Cargo.toml)).package.version;
  src = lib.fileset.toSource {
    root = ../.;
    fileset = with lib.fileset; unions [
      ../Cargo.toml
      ../Cargo.lock
      ../LICENSE
      (difference ../apps/native (maybeMissing ../apps/native/dist))
      ../apps/desktop/resources/icon.png
      ../apps/desktop/resources/THIRD_PARTY_NOTICES.md
      ../apps/desktop/resources/authfill-GPL-3.0.txt
      ../crates
      ../vendor
    ];
  };

  cargoLock.lockFile = ../Cargo.lock;
  cargoBuildFlags = [ "-p" "inlark" ];
  dontUseCmakeConfigure = true;
  # aws-lc-sys invokes Ninja internally. The application itself builds with Cargo.
  dontUseNinjaBuild = true;
  dontUseNinjaInstall = true;
  dontUseNinjaCheck = true;
  doCheck = false;
  env.INLARK_PACKAGED = "1";

  nativeBuildInputs = [ cmake ninja python3 pkg-config makeWrapper rustPlatform.bindgenHook ];
  buildInputs = [ openssl dbus libxkbcommon libxcb fontconfig wayland ];

  postInstall = ''
    install -Dm644 apps/native/packaging/inlark.desktop "$out/share/applications/inlark.desktop"
    install -Dm644 apps/desktop/resources/icon.png "$out/share/icons/hicolor/512x512/apps/inlark.png"

    licenses="$out/share/licenses/inlark-native"
    install -Dm644 LICENSE "$licenses/LICENSE"
    install -m644 apps/native/packaging/THIRD_PARTY_NOTICES.md "$licenses/THIRD_PARTY_NOTICES.md"
    install -m644 apps/desktop/resources/THIRD_PARTY_NOTICES.md "$licenses/electron-THIRD_PARTY_NOTICES.md"
    install -m644 apps/desktop/resources/authfill-GPL-3.0.txt "$licenses/authfill-GPL-3.0.txt"
    install -m644 apps/native/src/ui/icons/LICENSE.md "$licenses/icons-LICENSE.md"
    install -m644 apps/native/src/ui/fonts/OFL.txt "$licenses/Inter-OFL.txt"
    for source in crates/mail-render/vendor/LICENSE*; do
      install -m644 "$source" "$licenses/blitz-''${source##*/}"
    done
    for source in crates/mail-render/vendor/parley/LICENSE*; do
      install -m644 "$source" "$licenses/parley-''${source##*/}"
    done
    for source in vendor/xattr/LICENSE*; do
      install -m644 "$source" "$licenses/xattr-''${source##*/}"
    done

    wrapProgram "$out/bin/inlark" \
      --prefix PATH : ${lib.makeBinPath [ xdg-utils ]} \
      --prefix LD_LIBRARY_PATH : ${lib.makeLibraryPath [ fontconfig libGL libxcb libxkbcommon wayland vulkan-loader ]} \
      --suffix LD_LIBRARY_PATH : /run/opengl-driver/lib
  '';

  passthru.migration = runCommand "inlark-native-migration-${finalAttrs.version}" {
    nativeBuildInputs = [ makeWrapper ];
    meta = finalAttrs.meta // { description = "Run inlark with the legacy credential migration helper"; };
  } ''
    makeWrapper ${lib.getExe finalAttrs.finalPackage} "$out/bin/inlark" \
      --set INLARK_MIGRATION_ELECTRON ${lib.getExe' electron_44 "electron"}
  '';

  meta = {
    description = "Keyboard-friendly JMAP and IMAP email client (native preview)";
    homepage = "https://inlark.com";
    license = lib.licenses.agpl3Only;
    mainProgram = "inlark";
    platforms = lib.platforms.linux;
  };
})
