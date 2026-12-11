---
name: pz-launcher-release
description: Publish and verify Project Zomboid Launcher GitHub releases, including compatibility with its signed Tauri automatic updater.
---

# Publish the launcher

Use this skill when preparing, publishing, or diagnosing a Project Zomboid Launcher release. A release is complete only when both the installer and the automatic updater can consume its signed artifacts.

## Release configuration

- `src-tauri/tauri.conf.json` is the authoritative app version and updater configuration. `package.json` has a separate development package version; do not treat it as the release version.
- `.github/workflows/release.yml` runs on pushed tags matching `v*`, checks that the tag exactly matches the Tauri version, builds on Windows, and calls `tauri-apps/tauri-action@v1` with `uploadUpdaterJson: true`.
- The app fetches updates from `https://github.com/Maeiro/project-zomboid-launcher/releases/latest/download/latest.json`.
- Tauri creates signed updater artifacts because `createUpdaterArtifacts` is enabled. The configured public key must continue to match the private signing key stored in the GitHub Actions secret `TAURI_SIGNING_PRIVATE_KEY`.
- Pushes to `main` for build-related files run a release build without bundling to populate the shared Rust dependency cache; only `v*` tags publish. Keep the `windows-release` cache key and `src-tauri -> target` workspace consistent. Caches created only on one tag cannot be restored by another tag, so the cache must be populated on `main`.
- The publishing action retries failed uploads three times and saves installer/signature workflow artifacts before publishing. If upload fails, check those artifacts before rebuilding. A generated installer or an empty release page does not mean publication succeeded.
- Tagged releases remain drafts during uploads. The final publish step makes the release public and latest only after the installer, signature, and updater manifest uploads succeed.

## Publish

1. Inspect the working tree, `main`, target commit, current version, latest tag, and latest GitHub release. The release commit must be the intended commit on `main`; do not include unrelated or uncommitted changes.
2. Set `src-tauri/tauri.conf.json` to the intended new version. Use a version newer than the latest release, and keep the release tag exactly `v<version>`.
3. Check that the release workflow still validates the tag, builds the Windows NSIS bundle, signs updater artifacts, and uploads `latest.json`. Confirm the signing secret is configured without printing or exposing its value.
4. Build or validate the intended source as appropriate, commit the release changes, and push the commit to `main` before its tag. Creating or pushing the tag publishes externally; do it only when the user explicitly requested publication.
5. Push the matching tag to trigger GitHub Actions. Wait for the workflow to finish successfully; a pushed tag or a created release page alone does not prove publication succeeded.

Do not reuse or overwrite an existing tag or release to repair a failure unless the user explicitly requested that action. Prefer fixing the workflow or publishing a corrected, higher version.

## Verify the updater release

After Actions succeeds, verify the published release and the exact endpoint configured in `tauri.conf.json`:

- The release is public, published (not draft), and points to the intended tag and commit.
- Its assets include the Windows installer, its `.sig` updater signature, and `latest.json`.
- `.../releases/latest/download/latest.json` returns HTTP 200 and parses as JSON. Do not reject it based on the response `Content-Type`: GitHub may serve the JSON asset as `application/octet-stream`. If PowerShell returns a byte array, decode it as UTF-8 before parsing.
- The manifest `version` equals the tag version. It contains a Windows x64 platform entry (normally `windows-x86_64` and/or `windows-x86_64-nsis`) with a non-empty `url` and `signature`.
- The manifest URL resolves to the installer asset from that same release. GitHub may use an API release-asset URL rather than a browser download URL; verify the referenced asset exists.
- The configured public key is present in the app config and matches the key used by the workflow. Never print, commit, or upload the private key.

Only report the updater as ready after these checks pass. If the endpoint is missing, invalid, stale, unsigned, or references a missing asset, inspect the Actions log and release assets, repair the cause, and repeat the checks. Do not report success based only on a successful build or a visible release page.
