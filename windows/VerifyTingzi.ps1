param(
    [Parameter(Mandatory)][string]$Root,
    [switch]$FilesOnly,
    [string]$OutputPath,
    [int[]]$HostPids,
    [string]$HostLabel = 'snapshot'
)
$ErrorActionPreference = 'Stop'
$Root = [IO.Path]::GetFullPath($Root)
if ($Root.Length -gt [IO.Path]::GetPathRoot($Root).Length) { $Root = $Root.TrimEnd('\','/') }
if ((Get-Item -LiteralPath $Root -Force).Attributes -band [IO.FileAttributes]::ReparsePoint) { throw 'Artifact root is a reparse point.' }
$manifest = Get-Content -LiteralPath (Join-Path $Root 'release-manifest.json') -Raw -Encoding UTF8 | ConvertFrom-Json
if ($manifest.schema_version -ne 2 -or $manifest.source_sha -cnotmatch '^[a-f0-9]{40}$' -or
    $manifest.release_channel -cnotmatch '^(candidate|release)$') { throw 'Unsupported or incomplete artifact identity.' }
$expected = [ordered]@{
    'TingziTextService32.dll'='x86'; 'TingziTextService64.dll'='x64'
    'TingziSetup32.exe'='x86'; 'TingziSetup64.exe'='x64'
    'TingziKeyboard.exe'='x64'; 'TingziLearning.exe'='x64'; 'TingziVersion.exe'='x64'
    'TingziLauncher.exe'='x64'; 'TingziFloat/TingziFloat.exe'='x64'
}
$problems = [Collections.Generic.List[string]]::new()
function SafePath([string]$relative) {
    if (!$relative -or $relative.Contains('\') -or $relative -match '(^/|:|(^|/)\.\.?(/|$))') {
        throw "Invalid manifest path: $relative"
    }
    $path = [IO.Path]::GetFullPath((Join-Path $Root $relative))
    if (!$path.StartsWith($Root.TrimEnd('\','/') + [IO.Path]::DirectorySeparatorChar, [StringComparison]::OrdinalIgnoreCase)) {
        throw 'Manifest path escapes artifact root.'
    }
    $item = Get-Item -LiteralPath $path -Force
    while ($item.FullName -ne $Root) {
        if ($item.Attributes -band [IO.FileAttributes]::ReparsePoint) { throw 'Artifact path contains a reparse point.' }
        $item = if ($item -is [IO.FileInfo]) { $item.Directory } else { $item.Parent }
        if (!$item) { throw 'Artifact path has no root.' }
    }
    return $path
}
function Hash([string]$path) {
    $stream = [IO.File]::OpenRead($path)
    $sha = [Security.Cryptography.SHA256]::Create()
    try { return [BitConverter]::ToString($sha.ComputeHash($stream)).Replace('-','').ToLowerInvariant() }
    finally { $stream.Dispose(); $sha.Dispose() }
}
$disk = @()
$records = if ($FilesOnly) { @($manifest.files) } else { @($manifest.components) }
$seen = @{}
foreach ($record in $records) {
    if ($seen.ContainsKey($record.path)) { throw "Duplicate identity: $($record.path)" }
    $seen[$record.path] = $true
    $path = $null
    $actual = $null
    try {
        if (!$FilesOnly -and $record.path -ceq 'TingziLauncher.exe') {
            $path = Join-Path (Split-Path $Root) 'TingziLauncher.exe'
        } else { $path = SafePath $record.path }
        $actual = Hash $path
        if ($record.sha256 -cnotmatch '^[a-f0-9]{64}$' -or $actual -cne $record.sha256) {
            throw 'SHA-256 differs from the packaged artifact.'
        }
    } catch { $problems.Add("$($record.path): $($_.Exception.Message)") }
    $disk += [ordered]@{component=$record.path; path=$path; expected=$record.sha256; actual=$actual; matches=($actual -ceq $record.sha256)}
}
foreach ($name in $expected.Keys) {
    $component = @($manifest.components | Where-Object path -CEQ $name)
    $entry = @($manifest.files | Where-Object path -CEQ $name)
    if ($component.Count -ne 1 -or $entry.Count -ne 1 -or
        $component[0].architecture -cne $expected[$name] -or $component[0].source_sha -cne $manifest.source_sha -or
        $component[0].sha256 -cne $entry[0].sha256) { $problems.Add("Incomplete component identity: $name") }
}
$voice = Get-Content -LiteralPath (Join-Path $Root 'voice-build.txt') -Encoding ASCII
$voiceEntry = @($manifest.components | Where-Object path -CEQ 'TingziFloat/TingziFloat.exe')
if ($voice.Count -ne 4 -or $voice[0] -cne '1' -or $voice[1] -cne $manifest.source_sha -or
    $voice[2] -cne $voiceEntry[0].sha256 -or $voice[3] -cne $manifest.release_channel) { $problems.Add('voice-build.txt disagrees with the release manifest.') }
$registrations = @()
$hosts = @()
if (!$FilesOnly) {
    foreach ($bits in 32,64) {
        $view = if ($bits -eq 32) { [Microsoft.Win32.RegistryView]::Registry32 } else { [Microsoft.Win32.RegistryView]::Registry64 }
        foreach ($hive in [Microsoft.Win32.RegistryHive]::LocalMachine, [Microsoft.Win32.RegistryHive]::CurrentUser) {
            $base = [Microsoft.Win32.RegistryKey]::OpenBaseKey($hive, $view)
            try {
                $key = $base.OpenSubKey('SOFTWARE\Classes\CLSID\{B6ECF4B2-9955-4C24-9BA8-3F7641F0792B}\InprocServer32')
                $registered = $null
                if ($key) { try { $registered = [string]$key.GetValue('') } finally { $key.Dispose() } }
                $wanted = Join-Path $Root "TingziTextService$bits.dll"
                $matches = $registered -ieq $wanted
                $registrations += [ordered]@{hive=[string]$hive; bits=$bits; path=$registered; matches=$matches}
                if (($hive -eq [Microsoft.Win32.RegistryHive]::LocalMachine -and !$matches) -or
                    ($registered -and !$matches)) { $problems.Add("$hive $bits-bit COM registration differs.") }
            } finally { $base.Dispose() }
        }
    }
    foreach ($process in Get-Process | Where-Object { !$HostPids -or $HostPids -contains $_.Id }) {
        try {
            $modules = @($process.Modules)
            if ($modules.Count -eq 0) { throw 'No modules observable.' }
            $tingziModules = @($modules | Where-Object ModuleName -Match '^Tingzi(TextService(32|64)\.dll|Float\.exe|Launcher\.exe)$')
            if ($HostPids -and $tingziModules.Count -eq 0) {
                $hosts += [ordered]@{pid=$process.Id; process=$process.ProcessName; status='no-tingzi-module-observed'}
            }
            foreach ($module in $tingziModules) {
                $name = $module.ModuleName
                $relative = if ($name -ieq 'TingziFloat.exe') { 'TingziFloat/TingziFloat.exe' } else { $name }
                $component = @($manifest.components | Where-Object path -IEQ $relative)
                $wanted = if ($name -ieq 'TingziLauncher.exe') { Join-Path (Split-Path $Root) $name } else { Join-Path $Root $relative }
                $hash = Hash $module.FileName
                $hosts += [ordered]@{pid=$process.Id; process=$process.ProcessName; startedUtc=$process.StartTime.ToUniversalTime().ToString('o'); status='observed'; path=$module.FileName;
                    sha256=$hash; hashScope='file currently at the observed module path'; mappedImageBytes='unobserved';
                    matches=($module.FileName -ieq $wanted -and $component.Count -eq 1 -and $hash -ceq $component[0].sha256)}
            }
        } catch {
            $hosts += [ordered]@{pid=$process.Id; process=$process.ProcessName; status='unobserved'; reason=$_.Exception.Message}
        }
    }
    foreach ($requested in $HostPids) {
        if (!@($hosts | Where-Object pid -eq $requested).Count) {
            $hosts += [ordered]@{pid=$requested; status='unobserved'; reason='Requested process was not found.'}
        }
    }
}
$result = [ordered]@{
    utc=[DateTime]::UtcNow.ToString('o'); source_sha=$manifest.source_sha; channel=$manifest.release_channel
    manifest_sha256=(Hash (Join-Path $Root 'release-manifest.json'))
    version=$manifest.version; ci=$manifest.ci; mode=$(if ($FilesOnly) {'staging'} else {'installed'})
    integrity=($problems.Count -eq 0); problems=@($problems.ToArray()); disk=$disk; registrations=$registrations; hosts=$hosts
    hostLabel=$HostLabel; requestedHostPids=@($HostPids)
    runtimeAlignment=$(if (@($hosts | Where-Object { $_.status -eq 'observed' -and !$_.matches }).Count) {'mixed'} elseif (@($hosts | Where-Object status -eq 'observed').Count) {'paths-and-disk-match'} else {'unobserved'})
    hostCoverage=$(if ($FilesOnly) {'not requested'} else {'Only observable modules. New interactive x86/x64 hosts and UI behavior require separate acceptance.'})
}
$json = $result | ConvertTo-Json -Depth 9
if ($OutputPath) { [IO.File]::WriteAllText([IO.Path]::GetFullPath($OutputPath), $json, [Text.UTF8Encoding]::new($false)) }
$json
if ($problems.Count) { exit 4 }
exit 0
