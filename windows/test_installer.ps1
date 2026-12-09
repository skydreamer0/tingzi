# Installs, upgrades over, and removes the single installer on a disposable Windows machine, such as the
# GitHub runner. It really registers the input method, so do not run it on a computer you use.
param([Parameter(Mandatory)][string]$Installer, [switch]$LockProgramFiles, [string]$PreviousInstaller, [string]$PreviousSha256, [string]$PreviousVersion, [string]$CandidateManifest, [string]$CandidateZip, [switch]$DisposableRollbackHost)
$ErrorActionPreference = 'Stop'
$hostedRunner = $env:GITHUB_ACTIONS -ceq 'true' -and $env:RUNNER_ENVIRONMENT -ceq 'github-hosted'
if ($PreviousInstaller -and !$DisposableRollbackHost -and !$hostedRunner) {
    throw 'Rollback changes HKLM and the current account. Run only on an approved disposable desktop; explicitly pass -DisposableRollbackHost there.'
}
if ($PreviousInstaller -and (![Environment]::Is64BitProcess -or $PSVersionTable.PSEdition -ne 'Desktop')) {
    throw 'Run the published installer rollback check under x64 Windows PowerShell 5.1.'
}
$uninstallKey = 'HKLM:\SOFTWARE\Microsoft\Windows\CurrentVersion\Uninstall\{D8B8670C-C282-48DE-8673-AFC4631934BA}_is1'
$serviceKey = 'Registry::HKEY_LOCAL_MACHINE\SOFTWARE\Classes\CLSID\{B6ECF4B2-9955-4C24-9BA8-3F7641F0792B}\InprocServer32'
$root = Join-Path ${env:ProgramW6432} 'Tingzi'
$data = Join-Path $env:LOCALAPPDATA 'Tingzi'
if ($PreviousInstaller) {
    # TingziLearning uses FOLDERID_LocalAppData. A redirected process environment is not isolation.
    $known = [Environment]::GetFolderPath([Environment+SpecialFolder]::LocalApplicationData)
    if (!$known -or [IO.Path]::GetFullPath((Join-Path $known 'Tingzi')) -ne [IO.Path]::GetFullPath($data)) {
        throw 'The shell and the installed learning CLI must use the same disposable Local AppData.'
    }
}
function Service32([switch]$Exists) {
    $base = [Microsoft.Win32.RegistryKey]::OpenBaseKey([Microsoft.Win32.RegistryHive]::LocalMachine, [Microsoft.Win32.RegistryView]::Registry32)
    try {
        $key = $base.OpenSubKey($serviceKey.Substring('Registry::HKEY_LOCAL_MACHINE\'.Length))
        if ($key) { try { if ($Exists) { return $true }; $key.GetValue('') } finally { $key.Dispose() } }
    } finally { $base.Dispose() }
}
if ((Service32 -Exists) -or (@($root, $data, $uninstallKey, $serviceKey) | Where-Object { Test-Path -LiteralPath $_ })) {
    throw 'Use a fresh disposable Windows machine. A Tingzi installation, registration or user data already exists.'
}
$logs = Join-Path ([IO.Path]::GetDirectoryName((Resolve-Path $Installer))) 'installer-logs'
New-Item -ItemType Directory -Force $logs | Out-Null
[ordered]@{
    utc=[DateTime]::UtcNow.ToString('o'); installer=[IO.Path]::GetFileName($Installer)
    installer_sha256=(Get-FileHash -LiteralPath $Installer -Algorithm SHA256).Hash
    candidate_manifest_sha256=$(if ($CandidateManifest) { (Get-FileHash -LiteralPath $CandidateManifest -Algorithm SHA256).Hash } else { $null })
    source_sha=$env:SOURCE_SHA; os=[Environment]::OSVersion.VersionString
} | ConvertTo-Json | Set-Content -LiteralPath (Join-Path $logs 'installer-inputs.json') -Encoding UTF8

function Report {
    $ErrorActionPreference = 'Continue' # A missing key must not mask the original installer failure.
    # What the installer and the registry say, so a failure on a machine nobody can log in to can be traced.
    Get-ChildItem $logs -Filter *.log | ForEach-Object { Write-Host "----- $($_.Name)"; Get-Content $_.FullName -Tail 60 }
    foreach ($view in '/reg:64', '/reg:32') { Write-Host "----- HKLM CLSID $view"; reg query 'HKLM\SOFTWARE\Classes\CLSID\{B6ECF4B2-9955-4C24-9BA8-3F7641F0792B}' /s $view 2>&1 | Write-Host }
    Write-Host '----- HKCU CLSID'; reg query 'HKCU\SOFTWARE\Classes\CLSID\{B6ECF4B2-9955-4C24-9BA8-3F7641F0792B}' /s 2>&1 | Write-Host
    Write-Host "----- $root"; Get-ChildItem $root -Recurse -ErrorAction SilentlyContinue | Select-Object -First 60 | ForEach-Object { Write-Host $_.FullName }
}

function Check($condition, $message) { if (!$condition) { Report; throw "FAILED: $message" } else { Write-Host "ok: $message" } }

function Run($name, $file = $Installer) {
    (Start-Process -FilePath $file -ArgumentList '/VERYSILENT', '/SUPPRESSMSGBOXES', '/NORESTART', ('/LOG="' + (Join-Path $logs "$name.log") + '"') -Wait -PassThru).ExitCode
}
function Install($name) {
    $code = Run $name
    Check ($code -eq 0) "$name exits with 0 (got $code)"
}

function CandidateIdentity($name, $version) {
    $checker = Join-Path $root 'VerifyTingzi.ps1'
    $active = Join-Path $root "v$version"
    $report = Join-Path $logs "$name-identity.json"
    & $checker -Root $active -OutputPath $report | Out-Null
    Check ($LASTEXITCODE -eq 0) "$name installed components and both COM registry views match the packaged identity"
    $identity = Get-Content -LiteralPath $report -Raw -Encoding UTF8 | ConvertFrom-Json
    Check $identity.integrity "$name artifact identity is intact"
    if ($env:SOURCE_SHA) { Check ($identity.source_sha -ceq $env:SOURCE_SHA) "$name source matches the CI candidate checkout" }
    if ($CandidateManifest) {
        Check ((Get-FileHash -LiteralPath (Join-Path $active 'release-manifest.json')).Hash -ceq
               (Get-FileHash -LiteralPath $CandidateManifest).Hash) "$name installed manifest matches the downloaded build artifact"
    }
    Write-Host "$name host observation: $($identity.runtimeAlignment); see $report"
    foreach ($bits in 32,64) {
        $systemDir = if ($bits -eq 32) { 'SysWOW64' } else { 'System32' }
        $shell = Join-Path $env:SystemRoot "$systemDir\WindowsPowerShell\v1.0\powershell.exe"
        $hostReport = Join-Path $logs "$name-host-$bits.json"
        & $shell -NoProfile -NonInteractive -File (Join-Path $PSScriptRoot 'test_new_tsf_host.ps1') -Bits $bits -Root $active -Report $hostReport
        Check ($LASTEXITCODE -eq 0) "$name new $bits-bit COM host loads the candidate text service"
    }
}

# The published 0.10.0 Setup checks its new profile from a fresh process right after registering it.
# On a machine that has never had Tingzi, that process cannot read the profile yet, so the first run
# stops with code 7 (GetProfile 0x80004005) and rolls back. The profile it wrote stays behind, so the
# same Setup succeeds when run again. #80 fixed this after 0.10.0; reproduce what a user of 0.10.0 sees.
function RunPrevious($name) {
    $code = Run $name $PreviousInstaller
    $log = Join-Path $logs "$name.log"
    if ($PreviousVersion -eq '0.10.0' -and $code -eq 7 -and (Select-String -LiteralPath $log -Pattern 'GetProfile: 0x80004005' -Quiet)) {
        Write-Host "::warning::Official 0.10.0 Setup hit its known first-install TSF read-back failure at $name (exit 7); running it once more."
        if (Get-Command Receipt -ErrorAction SilentlyContinue) { Receipt "$name-known-0.10.0-retry" @{exit=$code; log="$name.log"} }
        $code = Run "$name-retry" $PreviousInstaller
    }
    return $code
}

# The installer holds an upgrade while it checks the new voice program, then confirms or reverts it
# (G5 in docs/specs/lifecycle-architecture.md). A hosted runner cannot start the voice program as an
# unelevated user, so drive the same package steps directly: the held upgrade, then each outcome.
$payload = $null
if ($CandidateZip) {
    $payload = Join-Path (Split-Path $logs) 'held-upgrade-payload'
    if (Test-Path -LiteralPath $payload) { Remove-Item -LiteralPath $payload -Recurse -Force }
    Add-Type -AssemblyName System.IO.Compression.FileSystem
    [IO.Compression.ZipFile]::ExtractToDirectory((Resolve-Path $CandidateZip).Path, $payload)
}
function HeldUpgrade($name) {
    $out = Join-Path $logs "$name.txt"
    $process = Start-Process -FilePath (Join-Path $payload 'InstallTingzi.cmd') -ArgumentList '/quiet', '/original-user-shortcuts', '/hold-upgrade' `
        -WorkingDirectory $payload -RedirectStandardOutput $out -Wait -PassThru -NoNewWindow
    $text = Get-Content -LiteralPath $out -Raw
    Write-Host $text
    Check ($process.ExitCode -eq 0) "$name holds the upgrade (exit $($process.ExitCode))"
    $match = [regex]::Match($text, 'Tingzi upgrade awaiting confirmation: (\.tingzi-upgrade-\{[0-9A-Fa-f-]{36}\})')
    Check $match.Success "$name names the transaction it holds"
    return $match.Groups[1].Value
}
function FinishHeld($action, $folder) {
    & (Join-Path $payload 'TingziVersion.exe') $action $folder | Write-Host
    return $LASTEXITCODE
}
function SameFile($path, $hash) {
    if ($hash) { return (Test-Path -LiteralPath $path -PathType Leaf) -and (Get-FileHash -LiteralPath $path).Hash -ceq $hash }
    return !(Test-Path -LiteralPath $path)
}

function Uninstall($name) {
    $command = (Get-ItemProperty $uninstallKey).UninstallString.Trim('"')
    $process = Start-Process -FilePath $command -ArgumentList '/VERYSILENT', '/SUPPRESSMSGBOXES', '/NORESTART', ('/LOG="' + (Join-Path $logs "$name.log") + '"') -Wait -PassThru
    if ($PreviousInstaller) { Check ($process.ExitCode -eq 0) "$name exits with 0 (got $($process.ExitCode))" }
}

function WaitForRemoval($name) {
    for ($i = 0; $i -lt 120 -and ((Test-Path $uninstallKey) -or (Test-Path $serviceKey) -or (Service32 -Exists)); $i++) { Start-Sleep -Seconds 1 }
    Check (!(Test-Path $uninstallKey) -and !(Test-Path $serviceKey) -and !(Service32 -Exists)) "$name removes the apps entry and both InprocServer32 keys"
}

if ($PreviousInstaller) {
    if ($PreviousVersion -notmatch '^\d+\.\d+\.\d+$' -or $PreviousSha256 -notmatch '^[0-9a-fA-F]{64}$') {
        throw 'Pass a valid previous version and SHA-256.'
    }
    $oldVersion = $PreviousVersion
    $officialHash = $PreviousSha256
    if ((Get-FileHash -LiteralPath $PreviousInstaller).Hash -ne $officialHash) {
        throw 'Previous Setup SHA-256 does not match the expected hash.'
    }
    $candidateHash = (Get-FileHash -LiteralPath $Installer).Hash
    if ($candidateHash -eq $officialHash) { throw 'The candidate and the baseline are the same installer.' }
    if (!$CandidateManifest) { throw 'Pass the candidate ZIP manifest to verify the installed binaries.' }
    $manifest = Get-Content -LiteralPath $CandidateManifest -Encoding UTF8 -Raw | ConvertFrom-Json
    if ($manifest.version -notmatch '^\d+\.\d+\.\d+$' -or [version]$manifest.version -le [version]$oldVersion) {
        throw 'Invalid or non-upgrade candidate manifest version.'
    }
    $binaries = 'TingziTextService32.dll','TingziTextService64.dll','TingziSetup32.exe','TingziSetup64.exe',
                'TingziKeyboard.exe','TingziLearning.exe','TingziFloat/TingziFloat.exe'
    $files = 'voice-settings.json','user-phrases.txt','preferences.sqlite3','voice-learned.txt','voice-learning.json',
             'whisper/downloads/ggml-rollback-fixture.bin'
    $utf8 = [Text.UTF8Encoding]::new($false)
    $evidence = Join-Path $logs 'published-rollback.jsonl'
    [IO.File]::WriteAllText($evidence, '', $utf8)
    function Receipt($stage, $facts) {
        $line = [ordered]@{stage=$stage; utc=[DateTime]::UtcNow.ToString('o'); facts=$facts} | ConvertTo-Json -Compress -Depth 5
        [IO.File]::AppendAllText($evidence, $line + [Environment]::NewLine, $utf8)
    }
    function FileHashes($base, $paths) {
        $snapshot = [ordered]@{}
        foreach ($relative in $paths) {
            $path = Join-Path $base $relative
            if (!(Test-Path -LiteralPath $path -PathType Leaf)) { throw "Missing fixture or installed file: $relative" }
            $snapshot[$relative] = (Get-FileHash -LiteralPath $path -Algorithm SHA256).Hash
        }
        return $snapshot
    }
    function VerifyHashes($actual, $reference, $what) {
        foreach ($relative in $reference.Keys) {
            Check ($actual[$relative] -ceq $reference[$relative]) "$what matches SHA-256: $relative"
        }
    }
    function InstalledBinaries($version) {
        $active = Join-Path $root "v$version"
        $x64 = (Get-ItemProperty -LiteralPath $serviceKey).'(default)'
        $x86 = Service32
        Check ((Get-ItemProperty -LiteralPath $uninstallKey).DisplayVersion -eq $version) "apps entry reports $version"
        Check ($x64 -eq (Join-Path $active 'TingziTextService64.dll')) "64-bit registration points to v$version"
        Check ($x86 -eq (Join-Path $active 'TingziTextService32.dll')) "32-bit registration points to v$version"
        $hashes = FileHashes $active $binaries
        Receipt 'installed-identity' @{version=$version; registry64=$x64; registry32=$x86; binaries=$hashes}
        return $hashes
    }
    function SeedPersonalData {
        New-Item -ItemType Directory -Force (Join-Path $data 'whisper/downloads') | Out-Null
        [IO.File]::WriteAllText((Join-Path $data 'voice-settings.json'), '{"Online":false,"Engine":"local","LocalModel":"ggml-rollback-fixture.bin"}', $utf8)
        [IO.File]::WriteAllText((Join-Path $data 'user-phrases.txt'), "ㄘㄜˋ-ㄕˋ 測試 0`r`n", $utf8)
        [IO.File]::WriteAllText((Join-Path $data 'voice-learned.txt'), "ㄩˇ-ㄧㄣ 語音 0`r`n", $utf8)
        [IO.File]::WriteAllText((Join-Path $data 'voice-learning.json'), '{"at":123456,"refused":["ㄏㄨㄟˊ-ㄊㄨㄟˋ\t回退"]}', $utf8)
        # A synthetic binary, not a functional speech model: this checks storage preservation only.
        [IO.File]::WriteAllBytes((Join-Path $data 'whisper/downloads/ggml-rollback-fixture.bin'), [byte[]](0,71,71,77,76,127,128,255))
        $learning = Join-Path $root "v$oldVersion\TingziLearning.exe"
        $tsv = Join-Path $logs 'synthetic-import.tsv'
        [IO.File]::WriteAllText($tsv, "rollback-test`tㄘㄜˋ-ㄕˋ`t測試`t2`r`n", $utf8)
        & $learning on
        Check ($LASTEXITCODE -eq 0) 'old learning CLI creates its own real SQLite schema'
        & $learning import $tsv
        Check ($LASTEXITCODE -eq 0) 'old learning CLI imports a known choice'
    }
    function VerifyLearnedRow($version, $label) {
        $export = Join-Path $logs ("synthetic-" + $label + '-' + [guid]::NewGuid().ToString('N') + '.tsv')
        & (Join-Path $root "v$version\TingziLearning.exe") export $export
        Check ($LASTEXITCODE -eq 0) "$label can export SQLite choices using the installed CLI"
        Check ([IO.File]::ReadAllLines($export, $utf8) -ccontains "rollback-test`tㄘㄜˋ-ㄕˋ`t測試`t2") "$label reads the known learning row with its original count"
    }
    function VerifyPersonalData($label) {
        $saved = FileHashes $data $files
        Receipt $label @{data=$saved}
        VerifyHashes $saved $before "$label personal data"
    }
    $expected = [ordered]@{}
    foreach ($name in $binaries) {
        $record = @($manifest.files | Where-Object path -ceq $name)
        Check ($record.Count -eq 1 -and $record[0].sha256 -match '^[0-9a-f]{64}$') "unique candidate manifest entry: $name"
        $expected[$name] = $record[0].sha256.ToUpperInvariant()
    }

    $stage = 'previous-install'
    try {
        Receipt 'inputs' @{previousSetup=$officialHash; candidateSetup=$candidateHash; candidateVersion=$manifest.version; manifest=(Get-FileHash -LiteralPath $CandidateManifest).Hash}
        $code = RunPrevious $stage
        Check ($code -eq 0) "official $oldVersion first installation (exit $code); upgrade and rollback have not run"
        $previous = InstalledBinaries $oldVersion
        $stage = 'seed-baseline'
        SeedPersonalData
        VerifyLearnedRow $oldVersion 'baseline'
        $before = FileHashes $data $files
        Receipt $stage @{data=$before}

        if ($payload) {
            # The new voice program did not start: the installer reverts the held upgrade.
            $stage = 'held-upgrade-reverted'
            $launcher = Join-Path $root 'TingziLauncher.exe'
            $launcherBefore = if (Test-Path -LiteralPath $launcher) { (Get-FileHash -LiteralPath $launcher).Hash } else { $null }
            $oldFloat = Join-Path $root "v$oldVersion\TingziFloat\TingziFloat.exe"
            $held = HeldUpgrade $stage
            Check ((Get-ItemProperty -LiteralPath $serviceKey).'(default)' -eq (Join-Path $root "v$($manifest.version)\TingziTextService64.dll")) 'the held upgrade registers the candidate'
            Check (!(Test-Path -LiteralPath $oldFloat)) "the held upgrade moves the $oldVersion voice program aside, so its input hosts cannot start it"
            # When the installer cannot confirm the new voice program, it records the new version in the
            # apps list and keeps the transaction; a later manual revert must show the previous version again.
            Set-ItemProperty -LiteralPath $uninstallKey -Name DisplayVersion -Value $manifest.version
            $code = FinishHeld 'revert' $held
            Check ($code -eq 8) "revert puts $oldVersion back (exit $code)"
            $reverted = InstalledBinaries $oldVersion
            VerifyHashes $reverted $previous 'reverted official program'
            Check (SameFile $launcher $launcherBefore) "revert restores the launcher that $oldVersion had"
            Check (!(Test-Path -LiteralPath (Join-Path $root "v$($manifest.version)"))) 'revert removes the empty candidate version folder'
            VerifyPersonalData 'after-held-revert'
            VerifyLearnedRow $oldVersion 'held-revert'
            Receipt $stage @{transaction=$held; result=$code}
        }

        $stage = 'previous-to-candidate'
        Install $stage
        $candidate = InstalledBinaries $manifest.version
        CandidateIdentity $stage $manifest.version
        VerifyHashes $candidate $expected 'installed candidate program'
        Check (@($binaries | Where-Object { $candidate[$_] -ne $previous[$_] }).Count -gt 0) 'candidate binary set is not the baseline'
        Check (!(Test-Path -LiteralPath (Join-Path $root "v$oldVersion\TingziFloat\TingziFloat.exe"))) "the upgrade retires the $oldVersion voice program"
        VerifyPersonalData 'after-upgrade'
        VerifyLearnedRow $manifest.version 'upgrade'

        $stage = 'candidate-for-rollback'
        Uninstall $stage
        WaitForRemoval $stage
        Receipt 'candidate-removed' @{appsEntry=$false; inproc32=$false; inproc64=$false}
        VerifyPersonalData 'after-uninstall-before-reinstall'

        $stage = 'rollback-previous'
        $code = RunPrevious $stage
        Check ($code -eq 0) "official $oldVersion reinstall (exit $code)"
        $restored = InstalledBinaries $oldVersion
        VerifyHashes $restored $previous 'restored official program'
        VerifyPersonalData 'after-rollback'
        VerifyLearnedRow $oldVersion 'rollback'

        $stage = 'rollback-cleanup'
        Uninstall $stage
        WaitForRemoval $stage
        Receipt 'passed' @{lifecycle='old -> candidate -> keep-data uninstall -> old'}
    } catch {
        Receipt 'stopped' @{stage=$stage; reason=$_.Exception.Message; subsequentSteps='NOT RUN'}
        throw
    }
    Write-Host 'Published installer upgrade and rollback checks passed.'
    return
}

Install 'install'
$entry = Get-ItemProperty $uninstallKey
Check ($entry.DisplayName -eq '聽字・注音與語音輸入法') 'the apps list shows the product name'
Check ($entry.DisplayVersion -match '^\d+\.\d+\.\d+$') "the apps list shows version $($entry.DisplayVersion)"
CandidateIdentity 'clean-install' $entry.DisplayVersion
Check ($entry.Publisher -eq 'Tingzi contributors') 'the apps list shows the publisher'
Check (Test-Path $entry.DisplayIcon) 'the apps list icon exists'
$dll = (Get-ItemProperty $serviceKey -ErrorAction SilentlyContinue).'(default)'
Check ($dll) 'the text service is registered for the whole machine'
Check ($dll -like "$root\v$($entry.DisplayVersion)\TingziTextService64.dll") "the text service is registered from the version folder ($dll)"
Check (Test-Path $dll) 'the registered text service exists'
$profileKey = 'HKLM:\SOFTWARE\Microsoft\CTF\TIP\{B6ECF4B2-9955-4C24-9BA8-3F7641F0792B}\LanguageProfile\0x00000404\{CD4317C3-FFB3-4D28-BD1A-7BD8480EBB65}'
Check ((Get-ItemProperty $profileKey).IconFile -eq $dll) 'the Traditional Chinese input profile points to the installed service'
Check (Test-Path "$root\v$($entry.DisplayVersion)\TingziFloat\TingziFloat.exe") 'the voice window is installed'
foreach ($name in 'msvcp140.dll', 'vcruntime140.dll', 'vcruntime140_1.dll', 'vcomp140.dll') {
    Check (Test-Path "$root\v$($entry.DisplayVersion)\TingziFloat\$name") "the Visual C++ runtime for local Whisper is installed ($name)"
}

if ($payload) {
    $active = Split-Path $dll
    $readme = Join-Path $active 'README.md'
    $shipped = (Get-FileHash -LiteralPath $readme).Hash
    # Stands in for an earlier version folder whose DLL an open program may still hold.
    $earlier = Join-Path $root 'v0.10.0\TingziFloat'
    New-Item -ItemType Directory -Force $earlier | Out-Null
    $earlierFloat = Join-Path $earlier 'TingziFloat.exe'
    Set-Content -LiteralPath $earlierFloat -Value 'earlier voice program fixture'
    $earlierHash = (Get-FileHash -LiteralPath $earlierFloat).Hash

    Add-Content -LiteralPath $readme -Value 'held upgrade marker'
    $marked = (Get-FileHash -LiteralPath $readme).Hash
    $held = HeldUpgrade 'held-revert'
    Check (SameFile $readme $shipped) 'the held upgrade places the packaged files'
    Check (SameFile $earlierFloat $null) 'the held upgrade moves an earlier version''s voice program aside'
    Check (Test-Path -LiteralPath (Join-Path $active "$held\recovery.txt")) 'the held upgrade keeps its recovery record'
    $code = FinishHeld 'revert' $held
    Check ($code -eq 8) "revert undoes the held upgrade (exit $code)"
    Check (SameFile $readme $marked) 'revert restores the file the upgrade replaced'
    Check (SameFile $earlierFloat $earlierHash) 'revert brings back the earlier voice program'
    Check (!(Test-Path -LiteralPath (Join-Path $active $held))) 'revert removes its recovery folder'
    Check ((Get-ItemProperty $serviceKey).'(default)' -eq $dll -and (Service32) -eq (Join-Path $active 'TingziTextService32.dll')) 'revert leaves both registrations on the active version'
    $code = FinishHeld 'revert' $held
    Check ($code -eq 3) "a finished transaction cannot be reverted again (exit $code)"
    $code = FinishHeld 'revert' '..\..\Windows'
    Check ($code -eq 1) "revert refuses a name that is not a transaction folder (exit $code)"

    $held = HeldUpgrade 'held-confirm'
    $code = FinishHeld 'confirm' $held
    Check ($code -eq 0) "confirm keeps the held upgrade (exit $code)"
    Check (SameFile $readme $shipped) 'confirm keeps the packaged files'
    Check (SameFile $earlierFloat $null) 'confirm keeps the earlier voice program retired'
    Check (!(Test-Path -LiteralPath (Join-Path $active $held))) 'confirm removes its recovery folder'
    Check (!(Test-Path -LiteralPath (Join-Path $root 'v0.10.0'))) 'confirm removes an earlier version folder that no open program uses'

    # An earlier version whose DLL an open program still holds stays; so does nothing else.
    # A recovery folder that an unconfirmed earlier run kept goes once this version is confirmed.
    New-Item -ItemType Directory -Force $earlier | Out-Null
    $earlierDll = Join-Path $root 'v0.10.0\TingziTextService64.dll'
    Set-Content -LiteralPath $earlierDll -Value 'earlier text service fixture'
    $unconfirmed = Join-Path $active '.tingzi-upgrade-{00000000-0000-0000-0000-000000000000}'
    New-Item -ItemType Directory -Force $unconfirmed | Out-Null
    Set-Content -LiteralPath (Join-Path $unconfirmed 'recovery.txt') -Value 'unconfirmed fixture'
    $holdingDll = [IO.File]::Open($earlierDll, 'Open', 'Read', 'Read')
    try {
        $held = HeldUpgrade 'held-confirm-in-use'
        $code = FinishHeld 'confirm' $held
        Check ($code -eq 0) "confirm with an earlier DLL in use (exit $code)"
        Check ((Test-Path -LiteralPath $earlierDll) -and (Test-Path -LiteralPath $earlier)) 'confirm keeps an earlier version folder whose DLL is still in use'
        Check (!(Test-Path -LiteralPath $unconfirmed)) 'confirm removes a recovery folder an unconfirmed run kept'
    } finally { $holdingDll.Dispose() }
    Remove-Item -LiteralPath (Join-Path $root 'v0.10.0') -Recurse -Force
}

# Personal data that must survive an upgrade and a removal that keeps data.
New-Item -ItemType Directory -Force $data | Out-Null
Set-Content -LiteralPath (Join-Path $data 'installer-test.txt') -Value 'keep me'

# Reinstalling the same version over a different build must replace the files, not stop with code 6.
$readme = "$root\v$($entry.DisplayVersion)\README.md"
$shipped = Get-FileHash $readme
Add-Content -LiteralPath $readme -Value 'an earlier build'
$learningBinary = Join-Path (Split-Path $dll) 'TingziLearning.exe'
Add-Content -LiteralPath $learningBinary -Value 'synthetic mixed-build marker'
& (Join-Path $root 'VerifyTingzi.ps1') -Root (Split-Path $dll) -OutputPath (Join-Path $logs 'mixed-before-repair-identity.json') | Out-Null
Check ($LASTEXITCODE -eq 4) 'installed diagnostic rejects a modified component before same-version repair'
Install 'upgrade'
CandidateIdentity 'same-version-repair' $entry.DisplayVersion
Check ((Get-FileHash $readme).Hash -eq $shipped.Hash) 'reinstalling the same version replaces a file from a different build'
Check ((Get-ItemProperty $serviceKey).'(default)' -eq $dll) 'running the installer again keeps one registration'
Check ((Get-ChildItem 'HKLM:\SOFTWARE\Microsoft\Windows\CurrentVersion\Uninstall' | Where-Object { (Get-ItemProperty $_.PSPath).DisplayName -eq '聽字・注音與語音輸入法' }).Count -eq 1) 'the apps list has one entry'

# A silent removal keeps personal data. The uninstaller hands over to a copy of itself, so wait for the entry to go.
$wordListHash = (Get-FileHash (Join-Path (Split-Path $dll) 'Tingzi.cin')).Hash
Set-Content -LiteralPath (Join-Path $root 'phrases.txt') -Value 'legacy word list'
New-Item -ItemType Directory -Force (Join-Path (Split-Path $dll) 'empty-uninstall-test\nested') | Out-Null
$locked = $null
Add-Type @'
using System;
using System.Runtime.InteropServices;
public static class TingziUninstallLock {
    [DllImport("kernel32.dll", CharSet = CharSet.Unicode, SetLastError = true)]
    public static extern IntPtr LoadLibraryEx(string path, IntPtr file, uint flags);
    [DllImport("kernel32.dll")]
    public static extern bool FreeLibrary(IntPtr module);
}
'@
if ($LockProgramFiles) {
    $locked = [TingziUninstallLock]::LoadLibraryEx($dll, [IntPtr]::Zero, 1)
    Check ($locked -ne [IntPtr]::Zero) 'the test holds the IME DLL mapped as an image'
}
try {
Start-Process -FilePath $entry.UninstallString.Trim('"') -ArgumentList '/VERYSILENT', '/SUPPRESSMSGBOXES', '/NORESTART', ('/LOG="' + (Join-Path $logs 'uninstall.log') + '"') -Wait
for ($i = 0; $i -lt 120 -and (Test-Path $uninstallKey); $i++) { Start-Sleep -Seconds 1 }
Check (!(Test-Path $uninstallKey)) 'the apps list entry is gone'
Check (!(Test-Path $serviceKey)) 'the text service is no longer registered'
$pending = (Get-ItemProperty 'HKLM:\SYSTEM\CurrentControlSet\Control\Session Manager' -ErrorAction SilentlyContinue).PendingFileRenameOperations
$deletions = @()
for ($i = 0; $i -lt $pending.Count; $i += 2) {
    if ($pending[$i + 1] -eq '') { $deletions += $pending[$i] -replace '^(\*\d+)?\\\?\?\\', '' }
}
if ($LockProgramFiles) {
    Check (!(Test-Path $dll)) 'the locked DLL was renamed away from the install path'
    Check ($deletions -notcontains $dll) 'the original DLL path is not pending deletion'
    $renamed = @(Get-ChildItem (Split-Path $dll) -Filter 'TingziTextService64.dll.tingzi-delete-*')
    Check ($renamed.Count -eq 1) 'the locked DLL has a unique pending-removal name'
    Check ($deletions -contains $renamed[0].FullName) 'only the renamed DLL path is scheduled for deletion'
}
$remaining = @(Get-ChildItem $root -Recurse -Force -ErrorAction SilentlyContinue)
if (Test-Path $root) { $remaining += Get-Item $root }
foreach ($item in $remaining) {
    Check ($deletions -contains $item.FullName) "remaining path is pending deletion: $($item.FullName)"
}
Check ($LockProgramFiles -or !(Test-Path $root)) 'the whole program directory is gone when no files are locked'
Check (Test-Path (Join-Path $data 'installer-test.txt')) 'personal data is kept'
Check ((Get-FileHash (Join-Path $data 'kept-after-uninstall\Tingzi.cin')).Hash -eq $wordListHash) 'the local word list is preserved outside Program Files'
Check ((Get-Content (Join-Path $data 'kept-after-uninstall\legacy-root\phrases.txt')) -eq 'legacy word list') 'legacy root word lists are preserved separately'
if ($LockProgramFiles) {
    Install 'reinstall-before-reboot'
    Check (Test-Path $dll) 'reinstall before reboot creates a fresh DLL at the original path'
    Check ((Get-FileHash $dll).Hash -eq (Get-FileHash $renamed[0].FullName).Hash) 'reinstalled DLL matches the locked old DLL'
    $removeDirectoryFailed = $false
    try { [IO.Directory]::Delete((Split-Path $dll)) } catch [IO.IOException] { $removeDirectoryFailed = $true }
    Check $removeDirectoryFailed 'non-recursive directory deletion refuses a non-empty reinstalled version'
    Check (Test-Path $dll) 'non-recursive directory deletion leaves reinstalled contents intact'
}
} finally {
    if ($locked -and $locked -ne [IntPtr]::Zero) { [TingziUninstallLock]::FreeLibrary($locked) | Out-Null }
}
Write-Host 'Installer checks passed.'

if ($LockProgramFiles) { Uninstall 'reinstall-cleanup' }

Install 'mixed-folder-install'
# A second keep-data uninstall must not replace the first preserved copy.
$keptPhrases = Join-Path $data 'kept-after-uninstall\legacy-root\phrases.txt'
$firstPhrasesHash = (Get-FileHash -LiteralPath $keptPhrases).Hash
Set-Content -LiteralPath (Join-Path $root 'phrases.txt') -Value 'different test-only word list'
$secondPhrasesHash = (Get-FileHash -LiteralPath (Join-Path $root 'phrases.txt')).Hash
$secondCopy = $keptPhrases + '.' + $secondPhrasesHash.ToLowerInvariant()
$activeCin = Join-Path (Split-Path $dll) 'Tingzi.cin'
$keptCin = Join-Path $data 'kept-after-uninstall\Tingzi.cin'
Check ((Get-FileHash -LiteralPath $activeCin).Hash -ceq $wordListHash -and (Get-FileHash -LiteralPath $keptCin).Hash -ceq $wordListHash) 'the current and first preserved word lists match before removal'
# Put mismatched bytes at the deterministic recovery filename. No installer
# state or copy may be destroyed; remove only our synthetic file before retry.
Check (!(Test-Path -LiteralPath $secondCopy)) 'the test recovery filename is unused'
[IO.File]::WriteAllBytes($secondCopy, [byte[]](99,101,100))
$collisionHash = (Get-FileHash -LiteralPath $secondCopy).Hash
$activeDllHash = (Get-FileHash -LiteralPath $dll).Hash
Uninstall 'refuse-backup-collision'
Check ((Get-Content -LiteralPath (Join-Path $logs 'refuse-backup-collision.log') -Raw).Contains('Keep-data uninstall stopped before removal:')) 'preservation refusal is logged'
Check ((Get-ItemProperty -LiteralPath $uninstallKey).DisplayVersion -eq $entry.DisplayVersion -and (Get-ItemProperty -LiteralPath $serviceKey).'(default)' -eq $dll -and (Service32 -Exists)) 'failed preservation leaves the installed version and both registrations intact'
Check ((Get-FileHash -LiteralPath $dll).Hash -ceq $activeDllHash -and (Get-FileHash -LiteralPath (Join-Path $root 'phrases.txt')).Hash -ceq $secondPhrasesHash) 'the installed program and original word list remain after refusal'
Check ((Get-FileHash -LiteralPath $keptPhrases).Hash -ceq $firstPhrasesHash -and (Get-FileHash -LiteralPath $secondCopy).Hash -ceq $collisionHash) 'neither existing backup is overwritten'
Remove-Item -LiteralPath $secondCopy
Set-Content (Join-Path $root 'unrelated.txt') 'unrelated file'
New-Item -ItemType Directory (Join-Path $root 'v1.notes') | Out-Null
Set-Content (Join-Path $root 'v1.notes\sentinel.txt') 'unrelated folder'
foreach ($name in 'v0.99.0', 'v0.6.0') {
    New-Item -ItemType Directory (Join-Path $root $name) | Out-Null
    Set-Content (Join-Path $root "$name\sentinel.txt") 'unverified version folder'
}
Uninstall 'mixed-folder-uninstall'
Check ((Get-FileHash -LiteralPath $keptPhrases).Hash -ceq $firstPhrasesHash) 'second removal leaves the first preserved word list intact'
Check ((Get-FileHash -LiteralPath $secondCopy).Hash -ceq $secondPhrasesHash) 'different content is preserved separately by checksum'
# Win32 treats a trailing .* as optional in the FileSystem provider's -Filter.
# Match the literal dotted prefix, so the original is not counted as its own duplicate.
$duplicateCin = @(Get-ChildItem -LiteralPath (Join-Path $data 'kept-after-uninstall') -File -Force |
    Where-Object { $_.Name.StartsWith('Tingzi.cin.', [StringComparison]::OrdinalIgnoreCase) })
Check ((Get-FileHash -LiteralPath $keptCin).Hash -ceq $wordListHash -and $duplicateCin.Count -eq 0) 'same word list remains intact without a duplicate'
Check (!(Test-Path $uninstallKey)) 'mixed-folder uninstall removes the apps entry'
Check (!(Test-Path (Join-Path $root "v$($entry.DisplayVersion)"))) 'mixed-folder uninstall removes the owned version folder'
Check ((Get-Content (Join-Path $root 'unrelated.txt')) -eq 'unrelated file') 'mixed-folder uninstall preserves an unrelated file'
Check ((Get-Content (Join-Path $root 'v1.notes\sentinel.txt')) -eq 'unrelated folder') 'mixed-folder uninstall preserves an unrelated subfolder'
foreach ($name in 'v0.99.0', 'v0.6.0') {
    Check ((Get-Content (Join-Path $root "$name\sentinel.txt")) -eq 'unverified version folder') "unverified version folder survives: $name"
    Check ((Get-Content (Join-Path $logs 'mixed-folder-uninstall.log') -Raw).Contains("Leaving unrelated or unverified install-root item: $root\$name")) "unverified version folder is logged: $name"
    Remove-Item (Join-Path $root $name) -Recurse
}
Check (@(Get-ChildItem $root).Count -eq 2) 'mixed-folder uninstall leaves only unrelated items'
Remove-Item (Join-Path $root 'unrelated.txt')
Remove-Item (Join-Path $root 'v1.notes') -Recurse
[IO.Directory]::Delete($root)

Install 'junction-install'
$target = $root + '.junction-test-' + [Guid]::NewGuid().ToString('N')
Set-Content (Join-Path $root 'junction-sentinel.txt') 'junction target data'
[IO.Directory]::Move($root, $target)
try {
    New-Item -ItemType Junction -Path $root -Target $target | Out-Null
    $before = @(Get-ChildItem $target -Recurse -File | Get-FileHash | Sort-Object Path)
    Uninstall 'junction-uninstall'
    Check (Test-Path $uninstallKey) 'junction-root uninstall is refused before unregistering or deleting files'
    $after = @(Get-ChildItem $target -Recurse -File | Get-FileHash | Sort-Object Path)
    Check (!(Compare-Object $before $after -Property Path, Hash)) 'junction-root uninstall leaves every target file unchanged'
    Check ((Get-Content (Join-Path $target 'junction-sentinel.txt')) -eq 'junction target data') 'junction-root uninstall preserves the target sentinel'
    Check ((Get-Content (Join-Path $logs 'junction-uninstall.log') -Raw) -match 'Leaving reparse-point install root') 'junction-root refusal is logged'
} finally {
    if (Test-Path $root) { [IO.Directory]::Delete($root) }
    [IO.Directory]::Move($target, $root)
}
Remove-Item (Join-Path $root 'junction-sentinel.txt')
Uninstall 'junction-restored-uninstall'
Check (!(Test-Path $root)) 'restoring the real install directory permits normal cleanup'
Write-Host 'Uninstall ownership checks passed.'

Install 'legacy-root-install'
$pad = Join-Path $root 'TingziPad.exe'
Copy-Item $dll $pad
$legacyFiles = 'TingziKeyboard.exe', 'TingziLearning.exe', 'TingziVersion.exe', 'InstallTingzi.cmd', 'tingzi.svg', 'pairs.txt', 'pairs-NOTICE.txt', 'THIRD-PARTY-NOTICES.txt'
foreach ($name in $legacyFiles) { Set-Content (Join-Path $root $name) 'legacy program file' }
$padImage = [TingziUninstallLock]::LoadLibraryEx($pad, [IntPtr]::Zero, 1)
Check ($padImage -ne [IntPtr]::Zero) 'the test holds the legacy root pad mapped as an image'
try {
    Uninstall 'legacy-root-uninstall'
    Check (!(Test-Path $pad)) 'the locked legacy pad is renamed away from its original path'
    $pendingPad = @(Get-ChildItem $root -Filter 'TingziPad.exe.tingzi-delete-*')
    Check ($pendingPad.Count -eq 1) 'the locked legacy pad has a unique pending-removal name'
    $pending = (Get-ItemProperty 'HKLM:\SYSTEM\CurrentControlSet\Control\Session Manager').PendingFileRenameOperations
    $deletions = @()
    for ($i = 0; $i -lt $pending.Count; $i += 2) {
        if ($pending[$i + 1] -eq '') { $deletions += $pending[$i] -replace '^(\*\d+)?\\\?\?\\', '' }
    }
    Check ($deletions -notcontains $pad) 'the original legacy pad path is not pending deletion'
    Check ($deletions -contains $pendingPad[0].FullName) 'the renamed legacy pad is scheduled for reboot deletion'
    Check ($deletions -contains $root) 'the owned-only legacy root is scheduled for reboot deletion'
    foreach ($name in $legacyFiles) { Check (!(Test-Path (Join-Path $root $name))) "legacy root program file is removed: $name" }
    Check (@(Get-ChildItem $root).Count -eq 1) 'only the reboot-pending legacy pad remains in the root'
} finally {
    [TingziUninstallLock]::FreeLibrary($padImage) | Out-Null
}
Remove-Item $pendingPad[0].FullName
[IO.Directory]::Delete($root)
Write-Host 'Legacy root cleanup checks passed.'

Install 'rename-denied-install'
$pad = Join-Path $root 'TingziPad.exe'
Copy-Item $dll $pad
$noDeleteShare = [IO.File]::Open($pad, [IO.FileMode]::Open, [IO.FileAccess]::Read, [IO.FileShare]::Read)
try {
    Uninstall 'rename-denied-uninstall'
    Check (!(Test-Path $uninstallKey)) 'rename-denied uninstall still removes the apps entry'
    Check (Test-Path $pad) 'a locked file that cannot be renamed stays at its original path'
    Check ((Get-Content (Join-Path $logs 'rename-denied-uninstall.log') -Raw).Contains("Leaving locked owned file because rename failed: $pad")) 'rename failure is logged without scheduling the original path'
    $pending = (Get-ItemProperty 'HKLM:\SYSTEM\CurrentControlSet\Control\Session Manager' -ErrorAction SilentlyContinue).PendingFileRenameOperations
    $deletions = @()
    for ($i = 0; $i -lt $pending.Count; $i += 2) {
        if ($pending[$i + 1] -eq '') { $deletions += $pending[$i] -replace '^(\*\d+)?\\\?\?\\', '' }
    }
    Check ($deletions -notcontains $pad) 'the rename-denied original path is not pending deletion'
    Check (@(Get-ChildItem $root).Count -eq 1) 'only the unscheduled locked file remains after uninstall'
} finally {
    $noDeleteShare.Dispose()
}
Remove-Item $pad
[IO.Directory]::Delete($root)
Write-Host 'Rename-denied cleanup checks passed.'
