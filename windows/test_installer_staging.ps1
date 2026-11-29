# Diagnose archive extraction separately from CMD quoting. Uses a tiny synthetic ZIP, never Tingzi.
$ErrorActionPreference = 'Stop'
if ($env:GITHUB_ACTIONS -ne 'true' -or $env:RUNNER_ENVIRONMENT -ne 'github-hosted') {
    throw 'Run the staging diagnostic only on the disposable GitHub-hosted Windows runner.'
}
$dir = Join-Path $env:RUNNER_TEMP ("Tingzi staging probe " + [Guid]::NewGuid().ToString('N'))
$source = New-Item -ItemType Directory -Path (Join-Path $dir 'source')
$stub = Join-Path $source.FullName 'InstallTingzi.cmd'
Set-Content -LiteralPath $stub -Encoding ASCII -Value '@echo off', 'if not "%~1"=="/quiet" exit /b 17', 'echo TINGZI_FIXTURE_OK'
$archive = Join-Path $dir 'payload.zip'
Add-Type -AssemblyName System.IO.Compression.FileSystem
[System.IO.Compression.ZipFile]::CreateFromDirectory($source.FullName, $archive)
$native = Join-Path $env:SystemRoot 'System32\WindowsPowerShell\v1.0\powershell.exe'
$moduleRoots = $env:PSModulePath -split [IO.Path]::PathSeparator
$hasCoreModules = [bool]($moduleRoots -match '[\\/]PowerShell[\\/]7(?:[\\/]|$)')
$hasDesktopModules = [bool]($moduleRoots -match '[\\/]WindowsPowerShell[\\/]')
Write-Host "Parent shell: $($PSVersionTable.PSEdition) $($PSVersionTable.PSVersion); PSModulePath contains PS7=$hasCoreModules, WindowsPowerShell=$hasDesktopModules"
function Quote-PS([string]$text) { "'" + $text.Replace("'", "''") + "'" }

function Probe([string]$name, [string]$instruction, [string]$target) {
    $stdout = "$target.stdout.txt"
    $stderr = "$target.stderr.txt"
    $ps = Start-Process -FilePath $native -ArgumentList ('-NoProfile -NonInteractive -Command "' + $instruction + '"') -Wait -PassThru -WindowStyle Hidden -RedirectStandardOutput $stdout -RedirectStandardError $stderr
    Get-Content -LiteralPath $stdout | Where-Object { $_ -match '^Expand-Archive (not found|version [0-9.]+, from PS7=(True|False))$' } | ForEach-Object { Write-Host $_ }
    $extractErrors = (Get-Item -LiteralPath $stderr).Length -gt 0
    $bat = Join-Path $target 'InstallTingzi.cmd'
    $same = (Test-Path -LiteralPath $bat) -and ((Get-FileHash -LiteralPath $bat).Hash -eq (Get-FileHash -LiteralPath $stub).Hash)
    $code = 'not run'
    $receipt = $false
    if ($same) {
        $output = Join-Path $target 'output.log'
        $cmd = Start-Process -FilePath $env:ComSpec -ArgumentList ('/c ""' + $bat + '" /quiet > "' + $output + '" 2>&1"') -WorkingDirectory $target -Wait -PassThru -WindowStyle Hidden
        $code = $cmd.ExitCode
        $receipt = (Test-Path -LiteralPath $output) -and ((Get-Content -LiteralPath $output -Raw).Trim() -eq 'TINGZI_FIXTURE_OK')
    }
    Write-Host "$name; parent PS $($PSVersionTable.PSVersion); extract exit=$($ps.ExitCode); extractor stderr=$extractErrors; script matches=$same; CMD exit=$code; receipt=$receipt"
    return ($ps.ExitCode -eq 0) -and $same -and ($code -eq 0) -and $receipt
}

$legacy = Join-Path $dir 'legacy payload'
$modern = Join-Path $dir 'candidate payload'
$old = '$m = Get-Command Expand-Archive -ErrorAction SilentlyContinue; if ($m) { $core = $m.Module.Path -match ''[\\/]PowerShell[\\/]7(?:[\\/]|$)''; Write-Host (''Expand-Archive version '' + $m.Module.Version + '', from PS7='' + $core) } else { Write-Host ''Expand-Archive not found'' }; '
$null = Probe 'Published Expand-Archive command' ($old + "Expand-Archive -LiteralPath $(Quote-PS $archive) -DestinationPath $(Quote-PS $legacy) -Force") $legacy
$net = ('$ErrorActionPreference = ''Stop''; Add-Type -AssemblyName System.IO.Compression.FileSystem; [System.IO.Compression.ZipFile]::ExtractToDirectory(' + (Quote-PS $archive) + ', ' + (Quote-PS $modern) + ')')
if (!(Probe 'Candidate .NET extractor' $net $modern)) { throw 'Candidate staging fixture failed before installer runs.' }
