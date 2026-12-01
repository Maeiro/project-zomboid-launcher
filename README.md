# Project Zomboid Launcher

A community launcher for Windows 10 and 11 (x64). It installs the configured Project Zomboid package, manages its mod package, and starts the game through a configurable `.cmd` or `.bat` script. The desktop app is built with React, Tauri, and Rust.

## Features

- Download and install the game package, with support for resuming interrupted downloads.
- Install or update the complete mod package and remove installed mods from the launcher.
- Activate package mods automatically after installation, either replacing the active list or appending to it.
- Check whether the installed mod package is out of date and recommend an update before starting the game.
- Automatically check, download, and install launcher updates when the app opens, with manual checks available while it is open.
- Detect when the game is running and offer a confirmed force close.
- Configure the game folder, mods folder, download links, and game executable or startup script.

## Install and play

1. Download the latest installer from [GitHub Releases](https://github.com/Maeiro/project-zomboid-launcher/releases/latest) and run it.
2. Choose where to install the game, or keep the suggested folder.
3. Click **Baixar e instalar** (Download and install) and wait for the game files to finish downloading and extracting.
4. Click **Jogar agora** (Play now) to start the game.

The game archive is approximately 5.24 GB, and the installed game uses about 10 GB. Keep around 16 GB of free disk space during installation. The launcher installs for the current Windows user and does not require administrator privileges.

The archive is stored next to the selected game folder during installation and deleted when installation finishes. If a download is interrupted, the next attempt tries to resume it.

## Mods

The launcher installs and updates mods from the configured mod package. By default, a successful package install replaces the active list in the configured mods folder's `default.txt` with the package's mod IDs. You can disable automatic activation or choose to append package mods without deactivating other mods in **Configurações** (Settings). Mods removed from the package remain installed until you remove them from the launcher.

Close Project Zomboid before updating or removing mods. The launcher does not change named mod presets or the mod lists stored in existing saves.

## Settings

Open **Configurações** (Settings) to change:

- The game installation folder.
- The mods folder.
- The `.exe`, `.cmd`, or `.bat` file used to start the game.
- The Google Drive link for the game archive.
- The public Google Drive folder containing `manifest.json` and one ZIP per mod.

The configured startup file runs from its own folder. The game link must point to a file shared with launcher users, and the mod link must point to a public folder.

## Build from source

Development requirements:

- Windows 10 or 11 (x64).
- Node.js.
- Rust with the MSVC toolchain.
- Microsoft C++ Build Tools.

From the repository root, run:

```powershell
npm ci
$env:GOOGLE_DRIVE_API_KEY = "your-restricted-drive-api-key"
npm run tauri dev
```

To create a release build:

```powershell
$env:GOOGLE_DRIVE_API_KEY = "your-restricted-drive-api-key"
npm run tauri build
```

The launcher uses the Google Drive API to list files in the public mod folder. Restrict the key to the Google Drive API and set suitable quotas. GitHub releases also require the repository secret `GOOGLE_DRIVE_API_KEY`; the release workflow fails if it is missing.

The NSIS installer is written to `src-tauri/target/release/bundle/nsis`. Tauri uses Microsoft Edge WebView2; the installer can download its bootstrapper when needed.

The Windows app is not Authenticode-signed, so SmartScreen may show a warning. Tauri updater packages use a separate signature to verify automatic updates.

## Publish a release

The GitHub Actions workflow builds and publishes a release when a `v*` tag is pushed. Before publishing, update `version` in `src-tauri/tauri.conf.json`; the tag must match it exactly (for example, version `1.2.0` uses tag `v1.2.0`). Push the intended commit to `main` before pushing the tag.

The workflow creates signed updater artifacts and uploads `latest.json`, which the app uses to find updates. Its signing private key is stored in the GitHub Actions secret `TAURI_SIGNING_PRIVATE_KEY`; never commit or expose that key. See the [launcher release skill](.agents/skills/pz-launcher-release/SKILL.md) for the publication and updater verification steps.
