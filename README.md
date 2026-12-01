# Project Zomboid Launcher

A community launcher for Windows 10/11 x64. The interface uses React and Tauri; downloads, extraction, and starting the game are handled by the Rust backend.

## For players

1. Open the Project Zomboid Launcher installer.
2. Keep the suggested folder or choose a different one.
3. Click **Download and install** and wait for the download and extraction to finish.
4. Click **Play now**.

The download is approximately 5.24 GB, and the installed game folder uses about 10 GB. Make sure around 16 GB of free space is available during installation. The launcher installs in the current user's profile and does not require administrator privileges.

The downloaded archive is kept next to the selected installation folder while installation is in progress and removed when installation finishes. If the download is interrupted, the next attempt tries to resume the partial file.

## Development

Requirements: Node.js, Rust with the MSVC toolchain, and Microsoft C++ Build Tools.

Commands: `npm install`, `npm run tauri dev`, and `npm run tauri build`.

The NSIS installer is generated in `src-tauri/target/release/bundle/nsis`. It installs for the current user. Tauri uses Windows WebView2 and checks for this component during launcher installation.

The launcher is not digitally signed with an Authenticode certificate. SmartScreen may show a warning on first launch; make sure the installer came from the expected source.

## Publishing an update

Update the version in `src-tauri/tauri.conf.json` and push the matching `v<version>` tag. GitHub Actions will build the signed updater artifacts, publish the release, and upload `latest.json`. The signing private key is stored in the repository's `TAURI_SIGNING_PRIVATE_KEY` secret; the public key is already configured in the app.
