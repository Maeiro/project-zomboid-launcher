param(
    [Parameter(Mandatory = $true)][string]$Tag,
    [switch]$Upload
)

$ErrorActionPreference = 'Stop'
$repository = 'Maeiro/project-zomboid-launcher'
$release = $null
for ($attempt = 1; $attempt -le 4; $attempt++) {
    $releaseListJson = & gh api "repos/$repository/releases?per_page=100"
    if ($LASTEXITCODE -eq 0) {
        $releaseList = @($releaseListJson | ConvertFrom-Json)
        $matches = @($releaseList | Where-Object { $_.tag_name -eq $Tag })
        if ($matches.Count -gt 1) { throw "Found multiple releases for tag $Tag." }
        if ($matches.Count -eq 1) {
            $release = $matches[0]
            break
        }
    }
    if ($attempt -lt 4) { Start-Sleep -Seconds 2 }
}
if ($null -eq $release) { throw "Could not find release $Tag in the GitHub releases list." }
$directory = Join-Path ([IO.Path]::GetTempPath()) ('pz-updater-urls-' + [guid]::NewGuid().ToString('N'))
New-Item -ItemType Directory -Path $directory | Out-Null
& gh release download $Tag --repo $repository --pattern latest.json --dir $directory
if ($LASTEXITCODE -ne 0) { throw 'Could not download updater manifest.' }
$path = Join-Path $directory 'latest.json'
$manifest = Get-Content -LiteralPath $path -Raw | ConvertFrom-Json
if ("v$($manifest.version)" -ne $Tag) { throw 'Manifest version does not match release tag.' }
$entries = @($manifest.platforms.PSObject.Properties)
if ($entries.Count -eq 0) { throw 'Manifest has no platforms.' }
$changed = $false
foreach ($entry in $entries) {
    $asset = @($release.assets | Where-Object {
        $_.url -eq $entry.Value.url -or $_.browser_download_url -eq $entry.Value.url
    })
    if ($asset.Count -ne 1 -or $asset[0].size -le 0 -or $asset[0].name -notlike '*.exe') {
        throw "Invalid installer reference for $($entry.Name)."
    }
    $signature = @($release.assets | Where-Object { $_.name -eq ($asset[0].name + '.sig') })
    if ($signature.Count -ne 1 -or [string]::IsNullOrWhiteSpace($entry.Value.signature)) {
        throw "Missing signature for $($entry.Name)."
    }
    & gh release download $Tag --repo $repository --pattern $signature[0].name --dir $directory --clobber
    if ($LASTEXITCODE -ne 0) { throw 'Could not download installer signature.' }
    $publishedSignature = (Get-Content -LiteralPath (Join-Path $directory $signature[0].name) -Raw).Trim()
    if ($publishedSignature -cne $entry.Value.signature.Trim()) { throw 'Manifest and installer signatures differ.' }
    $publicDownloadUrl = "https://github.com/$repository/releases/download/$Tag/$([uri]::EscapeDataString($asset[0].name))"
    if ($entry.Value.url -cne $publicDownloadUrl) {
        $entry.Value.url = $publicDownloadUrl
        $changed = $true
    }
    Write-Output "$($entry.Name): $publicDownloadUrl"
}
if (!$changed) { Write-Output 'Manifest already uses public download URLs.'; return }
Copy-Item -LiteralPath $path -Destination (Join-Path $directory 'latest.original.json')
[IO.File]::WriteAllText($path, ($manifest | ConvertTo-Json -Depth 20), [Text.UTF8Encoding]::new($false))
Write-Output "Prepared manifest and original backup: $directory"
if ($Upload) {
    for ($attempt = 1; $attempt -le 3; $attempt++) {
        & gh release upload $Tag $path --repo $repository --clobber
        if ($LASTEXITCODE -eq 0) {
            Write-Output 'Updated latest.json; installer and signature assets were not replaced.'
            return
        }
        if ($attempt -lt 3) { Start-Sleep -Seconds 2 }
    }
    throw 'Could not upload corrected manifest after three attempts. Original backup is preserved.'
}
