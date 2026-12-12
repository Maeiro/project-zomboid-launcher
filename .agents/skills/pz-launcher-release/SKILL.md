---
name: pz-launcher-release
description: Publish and verify Project Zomboid Launcher GitHub releases, including compatibility with its signed Tauri automatic updater.
---

# Publish the launcher

Use this skill when preparing, publishing, or diagnosing a Project Zomboid Launcher release. A release is complete only when both the installer and the automatic updater can consume its signed artifacts.

Read this file and the current release workflow before each release task. Keep these instructions aligned with verified workflow changes and failures encountered during publication.

## Release configuration

- `src-tauri/tauri.conf.json` is the authoritative app version and updater configuration. `package.json` has a separate development package version; do not treat it as the release version.
- `.github/workflows/release.yml` runs on pushed tags matching `v*`, checks that the tag exactly matches the Tauri version, builds on Windows, and calls `tauri-apps/tauri-action@v1` with `uploadUpdaterJson: true`.
- The app fetches updates from `https://github.com/Maeiro/project-zomboid-launcher/releases/latest/download/latest.json`.
- Tauri creates signed updater artifacts because `createUpdaterArtifacts` is enabled. The configured public key must continue to match the private signing key stored in the GitHub Actions secret `TAURI_SIGNING_PRIVATE_KEY`.
- Pushes to `main` for build-related files run a release build without bundling to populate the shared Rust dependency cache; only `v*` tags publish. Keep the `windows-release` cache key and `src-tauri -> target` workspace consistent. Caches created only on one tag cannot be restored by another tag, so the cache must be populated on `main`.
- The publishing action retries failed uploads three times and saves installer/signature workflow artifacts before publishing. If upload fails, check those artifacts before rebuilding. A generated installer or an empty release page does not mean publication succeeded.
- Tagged releases remain drafts during uploads. The final publish step makes the release public and latest only after the installer, signature, and updater manifest uploads succeed.
- Before publishing, `set-public-updater-urls.ps1` replaces tauri-action's API asset URLs in `latest.json` with the canonical public URL `https://github.com/<owner>/<repo>/releases/download/<tag>/<asset-name>`. Draft releases expose temporary `untagged-*` browser URLs; never copy those into `latest.json`. After publication, verify the constructed URL exactly matches that release asset's `browser_download_url`. Client downloads must use public release URLs, not the IP-rate-limited GitHub REST API. Do not put a GitHub token in the client to work around HTTP 403.
- The launcher displays release bodies as in-app notes. Set `releaseBody` in the workflow to concise, user-facing highlights that describe the actual changes in the tagged commit; never use generic boilerplate. Update it for each release and verify the published body with `gh release view <tag> --json body`.
- Draft releases are not reliably returned by GitHub's `GET /releases/tags/{tag}` endpoint, which can respond with 404 even though the draft and its assets exist. The updater URL helper therefore looks up releases in the releases list and selects the exact tag, with bounded retries for creation propagation. Do not treat a by-tag 404 alone as a missing release.

## Publish

1. Inspect the working tree, `main`, target commit, current version, latest tag, and latest GitHub release. The release commit must be the intended commit on `main`; do not include unrelated or uncommitted changes.
2. Set `src-tauri/tauri.conf.json` to the intended new version. Use a version newer than the latest release, and keep the release tag exactly `v<version>`.
3. Check that the release workflow still validates the tag, builds the Windows NSIS bundle, signs updater artifacts, and uploads `latest.json`. Confirm the signing secret is configured without printing or exposing its value.
4. Build or validate the intended source as appropriate, commit the release changes, and push the commit to `main` before its tag. Creating or pushing the tag publishes externally; do it only when the user explicitly requested publication.
5. Push the matching tag to trigger GitHub Actions. Normally wait for the workflow and verify the updater below. If the user asks not to monitor, stop after the push succeeds: report the version, workflow URL, and that publication is pending. Do not describe it as published or updater-ready, and do not start background monitoring. Resume verification when requested or when investigating a reported error.

Do not move an existing tag or replace published installer/signature assets to repair a failure without explicit authorization. A new source/workflow revision requires a higher version. A transient upload failure can be retried on the same commit/tag without making a new release version; inspect existing assets first.

## Recover a failed publication

- Inspect the failed step and logs before retrying. On 2026-12-11 the v1.1.25 build and signature succeeded, but uploading the installer failed with `Error creating policy`. This message alone does not establish a permission or configuration problem. Do not rotate secrets or change permissions based only on it.
- If `Use public updater download URLs` fails while the release is still a draft, inspect the release list and draft assets. If the draft exists, reuse the exact uploaded installer and signature, run the current `set-public-updater-urls.ps1 -Tag v<version> -Upload`, then publish and verify; do not rebuild just to repair draft lookup.
- On 2026-12-12 the v1.1.26 installer, signature, and updater manifest uploaded successfully, but the URL helper failed because GitHub returned 404 for `GET /releases/tags/v1.1.26` while the draft existed. The helper now selects the tag from the releases list with bounded retries and builds the final tag URL instead of using the draft's `untagged-*` URL. Recover the existing draft using those updated steps without rebuilding.
- If build artifacts were saved, recover the exact installer and its matching signature instead of recompiling. Never mix signatures/installers from different builds. The current action retries uploads separately from compilation.
- If retrying a historical run, inspect the workflow at its commit. Re-running uses that old workflow, not the updated workflow on `main`; cache/retry/draft changes on `main` will not fix that historical run. Without saved artifacts, rebuilding may be unavoidable.
- An empty public release marked latest breaks `releases/latest/download/latest.json` with HTTP 404. Restore the latest pointer to a previously verified complete release while recovering, without deleting user-facing assets or moving tags. After recovery, explicitly promote the completed release and verify the exact updater endpoint again. Do not leave a temporary latest-pointer change without reporting it.
- Make one recovery attempt, then inspect its result when monitoring is authorized. If it fails again, diagnose the new failure before another retry; do not loop indefinitely.
- For a reported installer HTTP 403, inspect the manifest URL and response before attributing a cause. An API asset URL can fail due to per-IP anonymous limits even when it works on the developer's machine. Repair that metadata with `scripts/set-public-updater-urls.ps1 -Tag v<version> -Upload`, then run the verifier. This changes only the manifest, retaining its local backup and the existing installer/signature assets; no app rebuild is needed. A continuing 403 on the public URL requires the affected user's response details to distinguish network filtering from GitHub errors.

## Verify the updater release

After Actions succeeds, verify the published release and the exact endpoint configured in `tauri.conf.json`:

Run the read-only verifier from the repository root:

```powershell
& .agents/skills/pz-launcher-release/scripts/verify-release.ps1
```

It defaults to the configured version; `-Version 1.1.25` checks an explicitly selected version. It requires that version to be the public latest release. It never publishes or changes release metadata.

- The release is public, published (not draft), and points to the intended tag and commit.
- Its assets include the Windows installer, its `.sig` updater signature, and `latest.json`.
- `.../releases/latest/download/latest.json` returns HTTP 200 and parses as JSON. Do not reject it based on the response `Content-Type`: GitHub may serve the JSON asset as `application/octet-stream`. If PowerShell returns a byte array, decode it as UTF-8 before parsing.
- The manifest `version` equals the tag version. It contains a Windows x64 platform entry (normally `windows-x86_64` and/or `windows-x86_64-nsis`) with a non-empty `url` and `signature`.
- The manifest URL equals the installer's `browser_download_url` from that same release, and works without authentication or custom API headers. Reject `api.github.com/.../releases/assets/...` URLs even if they currently return HTTP 200.
- The manifest signature equals the published installer's `.sig` contents.
- The configured public key is present in the app config and matches the key used by the workflow. Never print, commit, or upload the private key.

Only report the updater as ready after these checks pass. If the endpoint is missing, invalid, stale, unsigned, or references a missing asset, inspect the Actions log and release assets, repair the cause, and repeat the checks. Do not report success based only on a successful build or a visible release page.

If PowerShell reports a download error, inspect the response and redirects before concluding the asset is missing. Use `curl.exe --fail --location` against the same URL to distinguish an HTTP error from response-decoding behavior; do not substitute a direct version URL for verification of the configured latest endpoint.

After replacing a published manifest, GitHub/CDN redirects can briefly serve the previous asset. Compare its `Age`, `ETag`, and `Last-Modified` headers with the current release asset. Confirm the new asset through the API, then recheck the exact public endpoint after propagation; do not repeatedly replace correct metadata or report public verification as successful while it still returns the old URLs.
