param([string]$Version)

$ErrorActionPreference = 'Stop'
$repository = 'Maeiro/project-zomboid-launcher'
$configPath = Join-Path $PSScriptRoot '../../../../src-tauri/tauri.conf.json'
$config = Get-Content -LiteralPath $configPath -Raw | ConvertFrom-Json
if ([string]::IsNullOrWhiteSpace($Version)) { $Version = $config.version }
$tag = "v$Version"

$releaseJson = & gh api "repos/$repository/releases/tags/$tag"
if ($LASTEXITCODE -ne 0) { throw "Could not read release $tag." }
$release = $releaseJson | ConvertFrom-Json
if ($release.draft -or $release.prerelease) { throw "$tag is not a public stable release." }
$latestJson = & gh api "repos/$repository/releases/latest"
if ($LASTEXITCODE -ne 0) { throw 'Could not read the latest release.' }
$latest = $latestJson | ConvertFrom-Json
if ($latest.tag_name -ne $tag) { throw "Latest is $($latest.tag_name), expected $tag." }

$endpoint = $config.plugins.updater.endpoints[0]
$manifestPath = [IO.Path]::GetTempFileName()
$signaturePath = [IO.Path]::GetTempFileName()
try {
    $status = & curl.exe --fail --location --silent --show-error --retry 2 `
        --output $manifestPath --write-out '%{http_code}' $endpoint
    if ($LASTEXITCODE -ne 0 -or $status -ne '200') { throw "Updater endpoint failed: HTTP $status." }
    $manifest = Get-Content -LiteralPath $manifestPath -Raw | ConvertFrom-Json
    if ($manifest.version -ne $Version) { throw "Manifest version is $($manifest.version), expected $Version." }
    if (!($release.assets | Where-Object name -eq 'latest.json')) { throw 'Release has no latest.json asset.' }

    $platforms = @($manifest.platforms.PSObject.Properties | Where-Object {
        $_.Name -in @('windows-x86_64', 'windows-x86_64-nsis')
    })
    if ($platforms.Count -eq 0) { throw 'Manifest has no Windows x64 entry.' }
    foreach ($platform in $platforms) {
        $entry = $platform.Value
        if ([string]::IsNullOrWhiteSpace($entry.url) -or [string]::IsNullOrWhiteSpace($entry.signature)) {
            throw "Missing installer URL or signature for $($platform.Name)."
        }
        $installer = @($release.assets | Where-Object {
            $_.name -like '*.exe' -and $_.size -gt 0 -and
            ($_.url -eq $entry.url -or $_.browser_download_url -eq $entry.url)
        })
        if ($installer.Count -ne 1) { throw 'Manifest does not reference an installer from this release.' }
        if ($entry.url -cne $installer[0].browser_download_url) {
            throw 'Manifest uses the GitHub API instead of the public installer download URL.'
        }
        $signature = @($release.assets | Where-Object { $_.name -eq ($installer[0].name + '.sig') })
        if ($signature.Count -ne 1 -or $signature[0].size -le 0) { throw 'Installer signature asset is missing.' }
        $status = & curl.exe --fail --location --silent --show-error --retry 2 `
            --output $signaturePath --write-out '%{http_code}' $signature[0].browser_download_url
        if ($LASTEXITCODE -ne 0 -or $status -ne '200') { throw 'Could not download installer signature.' }
        $publishedSignature = (Get-Content -LiteralPath $signaturePath -Raw).Trim()
        if ($publishedSignature -cne $entry.signature.Trim()) { throw 'Manifest and installer signatures differ.' }
        $status = & curl.exe --fail --location --silent --show-error --retry 2 --head `
            --output NUL --write-out '%{http_code}' $entry.url
        if ($LASTEXITCODE -ne 0 -or $status -ne '200') { throw "Installer endpoint failed: HTTP $status." }
        Write-Output "PASS $($platform.Name): installer reachable and matching signature published."
    }
    Write-Output "PASS $tag`: public latest release; updater endpoint HTTP 200; manifest version matches."
} finally {
    Remove-Item -LiteralPath $manifestPath, $signaturePath -Force
}
