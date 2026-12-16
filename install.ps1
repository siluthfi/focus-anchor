<# Install the existing upstream Rust/Tauri Windows release, without Python. #>
[CmdletBinding()]
param([string]$Installer)
$ErrorActionPreference = 'Stop'
if (-not $Installer) {
    $release = Invoke-RestMethod 'https://api.github.com/repos/siluthfi/focus-anchor/releases/latest'
    $asset = $release.assets | Where-Object { $_.name -match '(_x64|windows-x86_64)-setup\.exe$' } | Select-Object -First 1
    if (-not $asset) { throw 'No Windows installer in the latest release. Download one from https://github.com/siluthfi/focus-anchor/releases' }
    $Installer = Join-Path ([IO.Path]::GetTempPath()) $asset.name
    Invoke-WebRequest $asset.browser_download_url -OutFile $Installer -UseBasicParsing
    if ($asset.digest -match '^sha256:([a-f0-9]{64})$') {
        if ((Get-FileHash $Installer -Algorithm SHA256).Hash.ToLowerInvariant() -ne $Matches[1]) {
            throw 'Installer checksum mismatch.'
        }
    }
}
Start-Process -FilePath (Resolve-Path $Installer).Path -Wait
