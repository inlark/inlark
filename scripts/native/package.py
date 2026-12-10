#!/usr/bin/env python3
"""Build and package the native preview for the current host."""

import argparse
import json
import os
import plistlib
import shutil
import subprocess
import sys
import tempfile
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
ASSETS = ROOT / "apps/native/packaging"
ICON = ROOT / "apps/desktop/resources/icon.png"
OUTPUT = ROOT / "apps/native/dist"
LICENSE_DIR = Path("usr/share/licenses/inlark-native")
DESKTOP_FILE = Path("usr/share/applications/inlark.desktop")
ICON_FILE = Path("usr/share/icons/hicolor/512x512/apps/inlark.png")
BINARY_FILE = Path("usr/bin/inlark")


def run(*args, capture=False, cwd=ROOT, env=None):
    result = subprocess.run(
        args, check=True, cwd=cwd, env=env, text=True,
        stdout=subprocess.PIPE if capture else None,
    )
    return result.stdout.strip() if capture else None


def install(source, destination, mode=0o644):
    destination.parent.mkdir(parents=True, exist_ok=True)
    shutil.copyfile(source, destination)
    destination.chmod(mode)


def install_licenses(destination, env):
    install(ROOT / "LICENSE", destination / "LICENSE")
    install(ASSETS / "THIRD_PARTY_NOTICES.md", destination / "THIRD_PARTY_NOTICES.md")
    resources = ROOT / "apps/desktop/resources"
    install(resources / "THIRD_PARTY_NOTICES.md", destination / "electron-THIRD_PARTY_NOTICES.md")
    install(resources / "authfill-GPL-3.0.txt", destination / "authfill-GPL-3.0.txt")
    install(ROOT / "apps/native/src/ui/icons/LICENSE.md", destination / "icons-LICENSE.md")
    install(ROOT / "apps/native/src/ui/fonts/OFL.txt", destination / "Inter-OFL.txt")
    for crate, directory in (
        ("blitz", "crates/mail-render/vendor"),
        ("parley", "crates/mail-render/vendor/parley"),
        ("xattr", "vendor/xattr"),
    ):
        for license_file in sorted((ROOT / directory).glob("LICENSE*")):
            install(license_file, destination / f"{crate}-{license_file.name}")
    if sys.platform in ("darwin", "win32"):
        openssl = Path(env["OPENSSL_DIR"])
        license_file = openssl / ("LICENSE.txt" if sys.platform == "darwin" else "share/openssl/copyright")
        install(license_file, destination / "openssl-LICENSE.txt")


def linux_payload(stage, binary, env):
    install(binary, stage / BINARY_FILE, 0o755)
    install(ASSETS / "inlark.desktop", stage / DESKTOP_FILE)
    install(ICON, stage / ICON_FILE)
    install_licenses(stage / LICENSE_DIR, env)


def package_deb(stage, scratch, version):
    # Let dpkg map ELF dependencies to the installed Debian library packages.
    debian_version = version.replace("-", "~", 1)
    architecture = run("dpkg", "--print-architecture", capture=True)
    control = (
        "Package: inlark-native\n"
        f"Version: {debian_version}\n"
        "Section: mail\nPriority: optional\n"
        f"Architecture: {architecture}\n"
        "Maintainer: Paul Koeck <hi@inlark.com>\n"
        "Homepage: https://inlark.com\n"
        "Conflicts: inlark\n"
        "Description: Keyboard-friendly JMAP and IMAP email client (native preview)\n"
    )
    debian = scratch / "debian"
    debian.mkdir(exist_ok=True)
    (debian / "control").write_text(f"Source: inlark-native\n\n{control}", encoding="utf-8")
    metadata = stage / "DEBIAN"
    metadata.mkdir()
    package_control = metadata / "control"
    libraries = run("dpkg-shlibdeps", "-O", "-e", stage.relative_to(scratch) / BINARY_FILE,
                    cwd=scratch, capture=True)
    linked = libraries.removeprefix("shlibs:Depends=")
    if linked == libraries or not linked:
        raise ValueError(f"dpkg-shlibdeps did not report runtime libraries: {libraries!r}")
    package_control.write_text(
        control + f"Depends: {linked}, ca-certificates, fontconfig, libvulkan1, libwayland-client0, xdg-utils\n"
        "Recommends: dbus-user-session\n",
        encoding="utf-8",
    )
    install(ROOT / "LICENSE", stage / "usr/share/doc/inlark-native/copyright")
    artifact = scratch / f"inlark-{version}-{architecture}.deb"
    run("dpkg-deb", "--build", "--root-owner-group", stage, artifact)
    run("dpkg-deb", "--info", artifact)
    extracted = scratch / "extracted"
    run("dpkg-deb", "--extract", artifact, extracted)
    run(extracted / BINARY_FILE, "--version")
    return artifact


def package_rpm(stage, scratch, stem, version):
    sources = scratch / "SOURCES"
    sources.mkdir()
    stage.rename(sources / "payload")
    run(
        "rpmbuild", "-bb", "--define", f"_topdir {scratch}",
        "--define", f"inlark_version {version.replace('-', '~', 1).replace('-', '_')}",
        ASSETS / "inlark.spec",
    )
    (built_package,) = (scratch / "RPMS").glob("*/*.rpm")
    artifact = scratch / f"{stem}.rpm"
    built_package.rename(artifact)
    run("rpm", "-qpl", artifact)
    return artifact


def package_appimage(stage, scratch, stem, machine):
    install(ASSETS / "AppRun", stage / "AppRun", 0o755)
    (stage / "inlark.desktop").symlink_to(DESKTOP_FILE)
    (stage / "inlark.png").symlink_to(ICON_FILE)
    (stage / ".DirIcon").symlink_to("inlark.png")
    artifact = scratch / f"{stem}.AppImage"
    runtime = os.environ.get("APPIMAGE_RUNTIME_FILE")
    options = ["--runtime-file", runtime] if runtime else []
    tool = os.environ.get("APPIMAGETOOL", "appimagetool")
    run(tool, *options, stage, artifact, env={**os.environ, "ARCH": machine, "APPIMAGE_EXTRACT_AND_RUN": "1"})
    run(artifact, "--appimage-extract-and-run", "--version", cwd=scratch)
    return artifact


def package_mac(binary, scratch, stem, version, env):
    # The static OpenSSL build should leave only libraries shipped by macOS.
    libraries = run("otool", "-L", binary, capture=True).splitlines()[1:]
    for library in libraries:
        if not library.strip().startswith(("/System/Library/", "/usr/lib/")):
            raise ValueError(f"Cannot distribute inlark with an external dylib: {library.strip()}")

    image_root = scratch / "image"
    app = image_root / "inlark.app"
    contents = app / "Contents"
    install(binary, contents / "MacOS/inlark", 0o755)
    resources = contents / "Resources"
    install_licenses(resources / "licenses", env)
    iconset = scratch / "inlark.iconset"
    iconset.mkdir()
    for size in (16, 32, 128, 256, 512):
        for scale, suffix in ((1, ""), (2, "@2x")):
            pixels = str(size * scale)
            run("sips", "-z", pixels, pixels, ICON, "--out", iconset / f"icon_{size}x{size}{suffix}.png")
    run("iconutil", "-c", "icns", iconset, "-o", resources / "inlark.icns")
    release_version = version.split("-")[0].split("+")[0]
    with (contents / "Info.plist").open("wb") as plist:
        plistlib.dump({
            "CFBundleName": "inlark",
            "CFBundleDisplayName": "inlark",
            "CFBundleIdentifier": "app.inlark.com",
            "CFBundleExecutable": "inlark",
            "CFBundleIconFile": "inlark.icns",
            "CFBundleInfoDictionaryVersion": "6.0",
            "CFBundlePackageType": "APPL",
            "CFBundleShortVersionString": release_version,
            "CFBundleVersion": release_version,
            "CFBundleURLTypes": [{
                "CFBundleTypeRole": "Viewer",
                "CFBundleURLName": "Email",
                "CFBundleURLSchemes": ["mailto"],
            }],
            "LSMinimumSystemVersion": env["MACOSX_DEPLOYMENT_TARGET"],
            "NSHighResolutionCapable": True,
        }, plist)
    run("plutil", "-lint", contents / "Info.plist")
    # Ad hoc signing seals the local bundle and works on Apple Silicon without credentials.
    run("codesign", "--force", "--sign", "-", app)
    run("codesign", "--verify", "--strict", app)

    archive = scratch / f"{stem}.zip"
    run("ditto", "-c", "-k", "--keepParent", app, archive)
    extracted = scratch / "extracted"
    run("ditto", "-x", "-k", archive, extracted)
    run("codesign", "--verify", "--strict", extracted / "inlark.app")
    run(extracted / "inlark.app/Contents/MacOS/inlark", "--version")
    (image_root / "Applications").symlink_to("/Applications", target_is_directory=True)
    image = scratch / f"{stem}.dmg"
    run("hdiutil", "create", "-volname", "inlark", "-srcfolder", image_root, "-format", "UDZO", image)
    run("hdiutil", "verify", image)
    return [archive, image]


def package_windows(binary, scratch, stem, version, env):
    stage = scratch / "payload"
    install(binary, stage / "inlark.exe", 0o755)
    install(ASSETS / "inlark.ico", stage / "inlark.ico")
    install_licenses(stage / "licenses", env)
    artifact = scratch / f"{stem}-setup.exe"
    numeric = version.split("-")[0].split("+")[0]
    run("makensis", "/V2", f"/DOUTPUT={artifact}", f"/DSTAGE={stage}", f"/DVERSION={version}",
        f"/DNUMERIC_VERSION={numeric}", ASSETS / "installer.nsi")
    return artifact


def build(env):
    host_info = run("rustc", "-vV", capture=True).splitlines()
    host = next(line.removeprefix("host: ") for line in host_info if line.startswith("host: "))
    machine = host.split("-", 1)[0]
    valid_architectures = ("x86_64",) if sys.platform == "win32" else ("x86_64", "aarch64")
    if machine not in valid_architectures or (sys.platform == "win32" and not host.endswith("-msvc")):
        raise ValueError(f"Native preview packaging does not support Rust's host target {host}")
    metadata = json.loads(run("cargo", "metadata", "--locked", "--format-version", "1", "--no-deps", capture=True))
    app = next(package for package in metadata["packages"] if package["name"] == "inlark")
    run("cargo", "build", "--locked", "--release", "-p", "inlark", "--target", host, env=env)
    binary_name = "inlark.exe" if sys.platform == "win32" else "inlark"
    binary = Path(metadata["target_directory"]) / host / "release" / binary_name
    if not binary.is_file():
        raise ValueError(f"Cargo built no binary at {binary}")
    return binary, machine, app["version"]


def main():
    supported = {
        "linux": ["deb", "rpm", "appimage"],
        "darwin": ["macos"],
        "win32": ["windows"],
    }.get(sys.platform, [])
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("formats", nargs="*", metavar="FORMAT", help=f"Available here: {', '.join(supported)}")
    parser.add_argument("--build-only", action="store_true", help="Compile the release binary without packaging it")
    args = parser.parse_args()
    formats = list(dict.fromkeys(args.formats or supported))
    if not supported or any(target not in supported for target in formats):
        parser.error("The requested formats must be built on their target OS")

    env = os.environ.copy()
    env["INLARK_PACKAGED"] = "1"
    # The installed app accepts an optional migration runtime for each launch.
    env.pop("INLARK_MIGRATION_ELECTRON", None)
    if sys.platform == "darwin":
        env.setdefault("MACOSX_DEPLOYMENT_TARGET", "13.0")
        if not env.get("OPENSSL_DIR"):
            env["OPENSSL_DIR"] = run("brew", "--prefix", "openssl@3", capture=True)
    if sys.platform in ("darwin", "win32"):
        if not env.get("OPENSSL_DIR"):
            parser.error("Set OPENSSL_DIR to an installed static OpenSSL distribution")
        env["OPENSSL_STATIC"] = "1"
    if sys.platform == "win32":
        env.setdefault("CARGO_TARGET_X86_64_PC_WINDOWS_MSVC_RUSTFLAGS", "-C target-feature=+crt-static")

    binary, machine, version = build(env)
    if args.build_only:
        print(binary)
        return

    artifact_arch = {"x86_64": "x64", "aarch64": "arm64"}[machine]
    stem = f"inlark-{version}-{artifact_arch}"
    if sys.platform == "linux":
        elf = run("readelf", "--program-headers", binary, capture=True)
        if "/nix/store/" in elf:
            parser.error("Build Linux installers on Ubuntu or Debian. On NixOS use nix build .#inlark-native.")

    OUTPUT.mkdir(parents=True, exist_ok=True)
    with tempfile.TemporaryDirectory(prefix=".package-", dir=OUTPUT) as temporary:
        scratch = Path(temporary)
        artifacts = []
        for target in formats:
            work = scratch / target
            work.mkdir()
            if target == "macos":
                artifacts.extend(package_mac(binary, work, stem, version, env))
            elif target == "windows":
                artifacts.append(package_windows(binary, work, stem, version, env))
            else:
                stage = work / ("debian/inlark-native" if target == "deb" else "inlark.AppDir")
                linux_payload(stage, binary, env)
                if target == "deb":
                    artifacts.append(package_deb(stage, work, version))
                elif target == "rpm":
                    artifacts.append(package_rpm(stage, work, f"inlark-{version}-{machine}", version))
                else:
                    artifacts.append(package_appimage(stage, work, stem, machine))
        for artifact in artifacts:
            destination = OUTPUT / artifact.name
            artifact.replace(destination)
            print(destination)


if __name__ == "__main__":
    try:
        main()
    except (OSError, ValueError, subprocess.CalledProcessError) as error:
        sys.exit(f"Native packaging failed: {error}")
