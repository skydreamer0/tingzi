param([Parameter(Mandatory)][ValidatePattern('^[0-9a-f]{40}$')][string]$ExpectedCommit)
$ErrorActionPreference = 'Stop'
Set-StrictMode -Version Latest
$root = Split-Path -Parent $PSScriptRoot
Push-Location $root
$previous = [Environment]::GetEnvironmentVariable('TINGZI_BUILD_SHA', 'Process')
try {
    $actual = (& git rev-parse HEAD)
    if ($LASTEXITCODE -ne 0 -or $actual -cne $ExpectedCommit) { throw 'Checkout is not the expected candidate.' }
    $dirty = (& git status --porcelain --untracked-files=no)
    if ($LASTEXITCODE -ne 0 -or $dirty) { throw 'Preview needs clean tracked sources.' }
    $target = Join-Path $root '.build\b2-preview-target'
    $dest = Join-Path $root ".build\b2-preview\$actual"
    if (Test-Path -LiteralPath $dest) { throw 'This candidate already has a package; no file was overwritten.' }
    $env:TINGZI_BUILD_SHA = $actual
    & cargo build --release --locked --features b2-preview --manifest-path app/src-tauri/Cargo.toml --target-dir $target
    if ($LASTEXITCODE -ne 0) { throw 'B2 preview build failed.' }
    $staging = "$dest.staging-$([Guid]::NewGuid().ToString('N'))"
    New-Item -ItemType Directory -Path $staging | Out-Null
    $exe = Join-Path $staging 'Tingzi-B2-Preview.exe'
    Copy-Item -LiteralPath (Join-Path $target 'release\Tingzi.exe') -Destination $exe
    Copy-Item -LiteralPath 'LICENSE' -Destination $staging
    # Exact public dictionary and license from source, never the daily data directory.
    Add-Type -AssemblyName System.IO.Compression.FileSystem
    $archive = [IO.Compression.ZipFile]::OpenRead((Join-Path $root 'windows\standalone-data\public-data.zip'))
    try {
        foreach ($name in 'phrases.txt', 'McBopomofo-LICENSE.txt') {
            $entry = $archive.GetEntry($name)
            if ($null -eq $entry) { throw "Missing public dictionary entry: $name" }
            [IO.Compression.ZipFileExtensions]::ExtractToFile($entry, (Join-Path $staging $name))
        }
    } finally {
        $archive.Dispose()
    }
    $sum = (Get-FileHash -LiteralPath $exe -Algorithm SHA256).Hash.ToLowerInvariant()
    [ordered]@{
        channel = 'b2-offline-preview'
        sourceCommit = $actual
        artifact = 'Tingzi-B2-Preview.exe'
        sha256 = $sum
        claudeProductAccess = $false
        installsTsf = $false
        windowsProfile = "%LOCALAPPDATA%\Tingzi-B2-Preview\$actual"
    } | ConvertTo-Json | Set-Content -LiteralPath (Join-Path $staging 'manifest.json') -Encoding UTF8
    Move-Item -LiteralPath $staging -Destination $dest
    if ((Get-FileHash -LiteralPath (Join-Path $dest 'Tingzi-B2-Preview.exe')).Hash.ToLowerInvariant() -cne $sum) {
        throw 'Packaged EXE SHA-256 did not match.'
    }
    Write-Output "$dest ($sum)"
} finally {
    [Environment]::SetEnvironmentVariable('TINGZI_BUILD_SHA', $previous, 'Process')
    Pop-Location
}
