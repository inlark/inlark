<div align="center">

<img src="apps/desktop/resources/icon.png" width="88" alt="" />

<h1>
  <picture>
    <source media="(prefers-color-scheme: light)" srcset=".github/assets/wordmark-light.svg" />
    <img src=".github/assets/wordmark-dark.svg" width="144" alt="inlark" />
  </picture>
</h1>

**Beautiful email. For everyone.**

A fast, keyboard-first desktop mail client for the accounts you already own.<br />
JMAP and IMAP, Linux, Windows and macOS. No hosted service, no subscription, no telemetry.

[**Download**](https://github.com/inlark/inlark/releases/latest) · [Features](#why-inlark) · [Connect an account](#connect-an-account) · [Build from source](#build-from-source)

</div>

<br />

<picture>
  <source media="(prefers-color-scheme: light)" srcset=".github/assets/inbox-light.png" />
  <img src=".github/assets/inbox-dark.png" alt="inlark's unified inbox, showing conversations from several accounts in one list, each marked with its account colour." />
</picture>

## Why inlark?

If you run your own mail server, or just have a few accounts at small providers, your choices are usually an email client that looks like it was designed for Windows XP, one that wants a monthly fee, or one that routes your mail through someone else's cloud. inlark is the fourth option: a calm, modern client that talks straight to your server and then gets out of the way.

- **One inbox for every account.** Personal, work and the side project you swear you'll finish all land in one timeline, each marked with its account. Replies go out from the address the message was sent to, so you stop accidentally emailing your landlord from your work address.
- **Your keyboard, first.** `J`/`K` to move, `E` to archive, `R` to reply, `/` to search, and `Ctrl K` for everything else. Every action works with a mouse, too.
- **Undo for everything.** Archive, trash, move, star or mark as spam, then press `Z`. It works even if another client changed the mailbox in between.
- **Search that goes all the way back.** Searches run on your server across every folder and every year, narrowed by sender, recipient, subject, date or attachment.
- **Big mailboxes stay fast.** However long the unified inbox gets, it scrolls smoothly, because only the few dozen conversations on screen are ever drawn.
- **Sending you can trust.** Drafts survive crashes. If a send's response gets lost on the way back, inlark marks the message **unconfirmed** and doesn't retry it on its own, so nobody gets your message twice.
- **Private by design.** inlark connects directly to your mail server. There's no inlark account, no sync service and no analytics.
- **Dark and light, with equal care.** Both themes get the same attention to detail, and rich HTML mail keeps the look its sender designed.
- **At home on your desktop.** Native notifications, a tray icon with your unread count, and inlark can be your default `mailto:` handler. Launch automatically when you sign in, quietly in the tray or with an open window.

<table>
  <tr>
    <td width="50%"><img src=".github/assets/reader-dark.png" alt="A conversation open in inlark's reader, with reply, reply all and forward below the message." /></td>
    <td width="50%"><img src=".github/assets/palette-dark.png" alt="inlark's command palette listing actions and folders, each with its keyboard shortcut." /></td>
  </tr>
  <tr>
    <td align="center"><sub>A focused reader, without the clutter</sub></td>
    <td align="center"><sub><code>Ctrl K</code>: every action, folder and account in a few keystrokes</sub></td>
  </tr>
</table>

> [!NOTE]
> inlark is an **early preview**. The everyday essentials work, but it's young. Keep your server's webmail bookmarked for now, just in case.

## Install

Grab the latest build from the [releases page](https://github.com/inlark/inlark/releases/latest):

Native installers check for updates in the background. When an update downloads successfully, inlark installs it after you quit, so it never interrupts your work. If the automatic update fails, inlark links to the [download page](https://inlark.com/download) for a manual install. Flatpak and Nix installations use the update steps below.

| Platform | Download                                                                        |
| -------- | ------------------------------------------------------------------------------- |
| Windows  | Installer (x64)                                                                 |
| macOS    | DMG or ZIP, for both Apple Silicon and Intel                                    |
| Linux    | AppImage, `.deb`, `.rpm` or [Flatpak](#flatpak) (x64), or [Nix](#nix-and-nixos) |

### Flatpak

Install Flatpak using your distribution's instructions, then download the `.flatpak` bundle from the [latest release](https://github.com/inlark/inlark/releases/latest). From the download directory, run the following, replacing `<version>` with the downloaded version:

```sh
flatpak install --user ./inlark-<version>-x64.flatpak
flatpak run com.inlark.Inlark
```

Confirm adding Flathub when asked: it supplies the shared runtime. inlark itself is distributed through GitHub Releases and does not require a Flathub listing.

**Updates are manual.** Download the new bundle, quit inlark, and install it with `flatpak install --user --reinstall ./inlark-<new-version>-x64.flatpak`. This keeps your Flatpak accounts, drafts and settings. `flatpak update` updates the shared runtime, but does not fetch new inlark bundles. The native installer updater is disabled in Flatpak.

Flatpak stores app data separately, under `~/.var/app/com.inlark.Inlark/config/Inlark`. Switching from an AppImage, `.deb`, `.rpm` or Nix installation does not import existing accounts or drafts. The internal Flatpak ID and `Inlark` data directory keep their original spelling for compatibility.

### Nix and NixOS

Install from the flake:

```sh
nix profile install 'github:inlark/inlark#inlark'
```

Or enable the NixOS module in your flake configuration:

```nix
{
  inputs.inlark.url = "github:inlark/inlark";

  outputs = { nixpkgs, inlark, ... }: {
    nixosConfigurations.my-host = nixpkgs.lib.nixosSystem {
      system = "x86_64-linux";
      modules = [
        inlark.nixosModules.default
        { programs.inlark.enable = true; }
      ];
    };
  };
}
```

The package includes the desktop entry, icon and `mailto:` handler, for x86_64 and aarch64 Linux. These examples follow the latest code on the default branch.

To update a profile installation, run `nix profile upgrade inlark`. For NixOS, run `nix flake update inlark` from your system configuration directory, then `sudo nixos-rebuild switch --flake .#my-host` (replace `my-host` with your host name). Nix keeps the installed revision until you update it; removing the release tag does not enable automatic updates.

## Connect an account

The first time inlark opens, it asks for your email address. For another account later, open **Settings → Accounts → Add account**. Either way, inlark looks up what your domain publishes and shows you the protocol, servers, ports and security it found **before** it asks for a password. **Set up manually** is always there if you prefer.

- **JMAP is preferred** when your server offers it. inlark finds it through DNS SRV or `/.well-known/jmap`.
- **IMAP/SMTP** settings come from your domain's autoconfig file or DNS SRV records. Only if your domain publishes nothing does inlark ask Thunderbird's public settings directory, and then it sends just the domain.
- **Encryption is required.** inlark uses implicit TLS or required STARTTLS, always with certificate verification and never a plaintext fallback. Your password is never tried against a server you didn't choose.
- **Self-signed certificates are trusted one at a time.** When a certificate can't be verified, such as Proton Mail Bridge's on `127.0.0.1`, the connection check shows who it's issued to, how long it's valid and its SHA-256 fingerprint before any password is sent. You can trust exactly that certificate for that server. If it ever changes, inlark stops before signing in and asks again. Expired certificates are never accepted.
- **Passwords go into your OS keyring** when one is available. Without a keyring, you decide whether to remember a login on this device. If you do, the password is stored unencrypted in an owner-only file. A Microsoft sign-in is kept the same way.

IMAP accounts build a local index in the background, newest Inbox mail first. Until it catches up, lists tell you that older mail may be missing, and search still runs on the server. If your server can't do an action safely, such as a move without `MOVE` or `UIDPLUS`, inlark turns it off and tells you why rather than guessing.

### Outlook.com, Hotmail and Microsoft 365

Microsoft takes no password from email apps, so inlark sends you to Microsoft's own sign-in page in your browser and never sees your password. Type your address as usual. inlark recognizes Outlook.com, Hotmail, Live and MSN addresses and Microsoft 365 domains, fills in Microsoft's servers and offers **Sign in with Microsoft**.

- **Outlook.com keeps IMAP off until you turn it on.** If Microsoft signs you in but won't open the mailbox, setup shows the steps: Outlook's **Settings → Mail → Forwarding and IMAP**, then **Let devices and apps use IMAP**.
- **Work and school accounts usually need an administrator's approval first.** Microsoft's default for organizations lets only an administrator approve an app that reads mail over IMAP. Send them [inlark.com/microsoft](https://inlark.com/microsoft/), which explains what inlark asks for and lets them approve it once for everyone.
- **Microsoft has switched off SMTP for some mailboxes**, newer Outlook.com ones among them. inlark then sends through Microsoft Graph, which takes messages up to about 3 MB. The connection check and the composer tell you when this applies.
- **The sign-in only ever goes to Microsoft.** inlark presents it to Microsoft's own mail servers and to nothing else, and only over a publicly trusted certificate. Unlike a password login, it can't be pointed at another server or made to accept a certificate by hand.
- **Read and starred state follows other devices, however old the mail.** Microsoft's IMAP servers don't report which messages changed, so inlark asks them which mail is unread and which is starred. A star set elsewhere shows in the Inbox as soon as the server announces it, and in other folders at the next periodic comparison, which normally runs every 15 minutes. Other marks, such as replied, are only re-checked for the newest 5,000 messages in each folder.

inlark is registered with Microsoft as a public app with no secret. To build with your own registration, set `INLARK_MICROSOFT_CLIENT_ID` when you start it.

### Gmail

Gmail and Google Workspace work with an app password, and setup walks you through creating one. Signing in with Google (OAuth) isn't supported yet.

Optional OpenPGP email encryption is available for each sending address under **Settings → Encryption**. Read the [encryption guide](docs/encryption.md) for setup, backups, protected drafts, key discovery and device transfer. Cross-platform and Thunderbird release checks remain required before publishing this feature.

## Build from source

### Rust desktop

The native desktop app uses GPUI for its windows and controls and Blitz for HTML messages. The mail service, IMAP/SMTP and JMAP providers, OpenPGP, and account discovery run locally in Rust.

[Inbox](docs/screenshots/native-inbox.png) · [Light appearance](docs/screenshots/native-inbox-light.png) · [HTML reader](docs/screenshots/native-reader.png) · [Composer](docs/screenshots/native-composer.png)

```sh
nix develop .#native      # Linux development shell
cargo run --locked -p inlark -- --demo
cargo run --locked -p inlark
cargo test --locked --workspace
```

`pnpm dev` also launches the Rust desktop app when Cargo is on your path. `nix build .#inlark-native` builds an installable Linux package.

The demo opens a temporary profile with sample messages. To try your own account in a separate profile, set `INLARK_DATA_DIR` to a new directory.

On first launch with an existing Electron profile, inlark imports accounts, settings and drafts into `native-v1` and preserves the source profile. Previously synced IMAP drafts are recovered as local copies. Their originals stay on the server. A password-protected vault can be unlocked with its existing password. To recover passwords saved with Electron’s OS credential store, Nix users can launch `nix run .#inlark-native-migration` once. Other platforms can use a trusted standalone Electron executable for the migration. Accounts with unavailable credentials can be reconnected individually. [Credential migration and native packaging](scripts/native/README.md)

The desktop binary and screens live in `apps/native`. The mail crates under `crates` run independently of GPUI. Use `node scripts/stalwart-test.mjs --native` with Podman or Docker to exercise JMAP, IMAP/SMTP and profile migration against a disposable server. The published Electron releases and the React browser demo have their own build paths.

### Electron and browser demo

You'll need Node 24 and pnpm 12.3.4.

```sh
pnpm install --frozen-lockfile
pnpm dev:electron # the Electron desktop app
pnpm dev:web      # browser preview with sample mail, no real accounts
```

Add `?stress=1` to the browser preview's URL for five synthetic 50,000-message inboxes, or `?welcome` to start with nothing connected, the way a first launch does. Run `pnpm dev:electron -- --demo` for a sample workspace in the Electron app. On NixOS, run `nix develop path:.` first. The shell provides a compatible Electron.

The desktop UI uses Tailwind CSS v4 through the Vite plugin, with its CSS-first theme in `packages/ui/src/styles.css`. Put styling directly in React `className` props, using `cn` for conditional utilities and component variants. Keep utility names complete so Tailwind can detect them. Reserve regular CSS for global defaults, theme variables, keyframes, and editor-generated HTML; use inline styles for runtime values such as account colors and measured sizes. Colors follow the app's appearance setting, and spacing uses a fixed 4px unit to preserve the desktop's 14px typography.

<details>
<summary><b>Checks, packaging and releases</b></summary>

```sh
pnpm check             # formatting, types, tests and a production build
pnpm test:stalwart     # real JMAP, IMAP and SMTP against a disposable Stalwart server (Podman or CONTAINER_RUNTIME=docker)
pnpm test:packaged-crypto # bundled worker encryption and locking smoke test
pnpm test:crypto-interop # independent GnuPG verification of inlark output
nix build path:.       # Nix package in ./result/bin/inlark
pnpm package:linux     # AppImage, .deb and .rpm in apps/desktop/release
pnpm package:flatpak   # standalone .flatpak bundle (x64 Linux)
pnpm test:flatpak      # isolated Flatpak installation and native IPC/SQLite smoke test
pnpm test:deb          # Debian packaging smoke test (Podman)
```

The Nix build is pinned by `flake.lock`, `pnpm-lock.yaml` and the dependency hash in `nix/package.nix`. After changing dependencies, replace that hash with the one Nix reports.

Flatpak packaging also needs `flatpak` and `flatpak-builder`; its smoke test needs Xvfb and xauth. See the [Flatpak packaging guide](apps/desktop/packaging/flatpak/README.md) for release automation and desktop validation.

To smoke-test the Nix package without opening a window:

```sh
INLARK_DATA_DIR="$(mktemp -d)" ./result/bin/inlark --smoke-test --ozone-platform=wayland
```

Normal app data lives in Electron's `userData` directory, usually `~/.config/Inlark`. The legacy directory name and OS credential-storage identity are preserved so existing accounts, drafts and settings remain available after the lowercase branding change. `INLARK_DATA_DIR` overrides both the app-data and session-data directories.

</details>

<details>
<summary><b>How the repository is organised</b></summary>

| Location                    | What lives there                                                                                     |
| --------------------------- | ---------------------------------------------------------------------------------------------------- |
| `apps/native`               | Rust desktop binary and GPUI mailbox, reader, composer and settings                                  |
| `crates`                    | Rust mail service, providers, HTML renderer, account migration, encryption and desktop integration   |
| `apps/desktop/src/main`     | Network access, credentials, drafts and the send journal, discovery, IMAP indexing, native lifecycle |
| `apps/desktop/src/preload`  | The small, validated bridge between the app and the system                                           |
| `apps/desktop/src/renderer` | The React app: lists, reader, composer, preferences                                                  |
| `apps/marketing`            | The Astro landing page, deployed as static Cloudflare Workers assets                                 |
| `packages/core`             | Platform-independent types, validation, search and merge logic                                       |
| `packages/jmap`             | The JMAP provider                                                                                    |
| `packages/imap`             | The IMAP/SMTP provider                                                                               |
| `packages/mime`             | Shared composition and parsing of complete mail messages                                             |
| `packages/crypto`           | OpenPGP, authenticated local vault, PGP/MIME and discovery rules                                     |
| `packages/ui`               | Shared components and the Tailwind theme                                                             |
| `tests`                     | Domain, protocol, storage and real-server tests                                                      |

Built with Electron, React, TypeScript, Tailwind CSS, Base UI, TanStack and Turborepo.

</details>

## What's not here (yet)

inlark tries to make everyday email excellent before adding more features. AI, snooze, scheduled sending, rules, calendars, a full address book and mobile apps are all deliberately out of scope for now. If you need your email client to also be your calendar, your CRM and your life coach, this isn't that client. Yet.

## Support inlark

inlark is free and made by one person, with no ads, subscriptions or tracking. If you'd like to say thanks, you can [buy me a coffee](https://buymeacoffee.com/poeck). No account needed.

## Credits

inlark stands on the shoulders of two products that showed how good software can feel:

- **[Linear](https://linear.app)**, for its restraint, clear hierarchy and obsessive attention to detail, the bar for inlark's visual design.
- **[Superhuman](https://superhuman.com)**, for proving email can be fast, focused and driven from the keyboard, the bar for inlark's workflows.

inlark isn't affiliated with either. We just admire their work.

## License

Copyright © 2026 Paul Koeck. inlark is free software under the [GNU Affero General Public License v3](LICENSE) (`AGPL-3.0-only`). The bundled Inter font is under the [SIL Open Font License](packages/ui/src/fonts/OFL.txt); the outlined Hanken Grotesk wordmark is also under the [SIL Open Font License](packages/ui/src/fonts/HankenGrotesk-OFL.txt).
