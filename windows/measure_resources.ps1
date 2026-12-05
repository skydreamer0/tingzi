# Samples the resources a running Tingzi voice window uses, without changing anything: CPU time, memory,
# handles, threads and thread context switches (how often its threads wake), for the voice window and
# each program it started (WebView2, local recognition). Safe to run next to the copy someone uses every
# day; it only reads. Results are appended to a JSON Lines file and printed as a Markdown table row.
#
#   windows/measure_resources.ps1 -Seconds 120 -Label idle-follow -Out .build/resources.jsonl
#
# Measure one situation at a time (standby, a long recording, several rounds, after a cancel) under the
# same conditions, and compare against a run of the base commit on the same computer.
param(
    [int]$ProcessId,
    [string]$ProcessName = 'TingziFloat',
    [ValidateRange(5, 86400)][int]$Seconds = 60,
    [string]$Label = 'sample',
    [string]$Out,
    [string]$SourceSha = $env:SOURCE_SHA
)
$ErrorActionPreference = 'Stop'

function Root {
    if ($ProcessId) { return Get-Process -Id $ProcessId }
    $found = @(Get-Process -Name $ProcessName -ErrorAction SilentlyContinue)
    if ($found.Count -ne 1) { throw "Expected exactly one $ProcessName process, found $($found.Count). Pass -ProcessId." }
    $found[0]
}

# The voice window and everything it started, by parent process id.
function Tree($rootId) {
    $all = @(Get-CimInstance Win32_Process -Property ProcessId, ParentProcessId, Name)
    $ids = [Collections.Generic.List[int]]::new(); $ids.Add($rootId)
    for ($i = 0; $i -lt $ids.Count; $i++) {
        foreach ($child in $all | Where-Object { $_.ParentProcessId -eq $ids[$i] -and $_.ProcessId -ne $ids[$i] }) {
            if (!$ids.Contains([int]$child.ProcessId)) { $ids.Add([int]$child.ProcessId) }
        }
    }
    $ids
}

# Cumulative context switches of each thread, keyed by process and thread. The class name is the same on
# every display language, unlike the localised performance counter paths.
function Switches($ids) {
    $result = @{}
    foreach ($id in $ids) {
        foreach ($thread in @(Get-CimInstance Win32_PerfRawData_PerfProc_Thread -Filter "IDProcess=$id" -Property IDProcess, IDThread, ContextSwitchesPersec -ErrorAction SilentlyContinue)) {
            $result["$($thread.IDProcess)/$($thread.IDThread)"] = [uint64]$thread.ContextSwitchesPersec
        }
    }
    $result
}

function Snapshot($ids) {
    $rows = @{}
    foreach ($id in $ids) {
        $p = Get-Process -Id $id -ErrorAction SilentlyContinue
        if (!$p) { continue }
        try { $cpu = $p.TotalProcessorTime.TotalMilliseconds } catch { $cpu = $null }
        $rows[$id] = [pscustomobject]@{ name = $p.ProcessName; cpu_ms = $cpu; working_set = $p.WorkingSet64; private = $p.PrivateMemorySize64; handles = $p.HandleCount; threads = $p.Threads.Count }
    }
    $rows
}

$root = Root
$rootId = $root.Id
$ids = Tree $rootId
$cores = [Environment]::ProcessorCount
$startSwitches = Switches $ids
$start = Snapshot $ids
$clock = [Diagnostics.Stopwatch]::StartNew()
$peak = @{}
while ($clock.Elapsed.TotalSeconds -lt $Seconds) {
    Start-Sleep -Milliseconds 1000
    if (!(Get-Process -Id $rootId -ErrorAction SilentlyContinue)) { throw "$ProcessName ($rootId) exited during the measurement." }
    $ids = Tree $rootId
    $now = Snapshot $ids
    foreach ($id in $now.Keys) {
        $row = $now[$id]
        if (!$peak[$id]) { $peak[$id] = [pscustomobject]@{ working_set = 0; private = 0; handles = 0; threads = 0 } }
        foreach ($field in 'working_set', 'private', 'handles', 'threads') {
            if ($row.$field -gt $peak[$id].$field) { $peak[$id].$field = $row.$field }
        }
    }
}
$elapsed = $clock.Elapsed.TotalSeconds
$end = Snapshot $ids
$endSwitches = Switches $ids

$processes = foreach ($id in $end.Keys | Sort-Object) {
    $after = $end[$id]; $before = $start[$id]
    # A program that started during the window counts from zero.
    $cpu = if ($null -eq $after.cpu_ms) { $null } elseif ($before -and $null -ne $before.cpu_ms) { $after.cpu_ms - $before.cpu_ms } else { $after.cpu_ms }
    $switches = [uint64]0; $threadsSeen = 0
    foreach ($key in $endSwitches.Keys | Where-Object { $_ -like "$id/*" }) {
        $threadsSeen++
        $base = if ($startSwitches.ContainsKey($key)) { $startSwitches[$key] } else { [uint64]0 }
        if ($endSwitches[$key] -ge $base) { $switches += $endSwitches[$key] - $base }
    }
    [pscustomobject]@{
        pid = $id; name = $after.name; role = $(if ($id -eq $rootId) { 'app' } elseif ($after.name -like 'msedgewebview2*') { 'webview' } else { 'child' })
        cpu_ms = $(if ($null -ne $cpu) { [math]::Round($cpu, 1) } else { $null })
        cpu_percent_of_one_core = $(if ($null -ne $cpu) { [math]::Round($cpu / ($elapsed * 10), 3) } else { $null })
        wakeups_per_second = $(if ($threadsSeen) { [math]::Round($switches / $elapsed, 2) } else { $null })
        working_set_end = $after.working_set; working_set_peak = $peak[$id].working_set
        private_end = $after.private; private_peak = $peak[$id].private
        handles_end = $after.handles; handles_peak = $peak[$id].handles
        threads_end = $after.threads; threads_peak = $peak[$id].threads
    }
}
function Sum($field, $rows) { $values = @($rows | Where-Object { $null -ne $_.$field } | ForEach-Object { $_.$field }); if ($values.Count) { ($values | Measure-Object -Sum).Sum } else { $null } }
$app = @($processes | Where-Object role -eq 'app')
$record = [ordered]@{
    utc = [DateTime]::UtcNow.ToString('o'); label = $Label; source_sha = $SourceSha
    computer = [ordered]@{ os = [Environment]::OSVersion.VersionString; logical_processors = $cores }
    seconds = [math]::Round($elapsed, 1)
    app = $app[0]
    total = [ordered]@{
        processes = @($processes).Count
        cpu_ms = Sum 'cpu_ms' $processes
        cpu_percent_of_one_core = $(if ($null -ne (Sum 'cpu_ms' $processes)) { [math]::Round((Sum 'cpu_ms' $processes) / ($elapsed * 10), 3) } else { $null })
        wakeups_per_second = Sum 'wakeups_per_second' $processes
        working_set_end = Sum 'working_set_end' $processes
        private_end = Sum 'private_end' $processes
        handles_end = Sum 'handles_end' $processes
        threads_end = Sum 'threads_end' $processes
    }
    processes = @($processes)
}
$json = $record | ConvertTo-Json -Depth 6 -Compress
if ($Out) {
    New-Item -ItemType Directory -Force ([IO.Path]::GetDirectoryName([IO.Path]::GetFullPath($Out))) | Out-Null
    Add-Content -LiteralPath $Out -Value $json -Encoding UTF8
}
function Mib($bytes) { if ($null -eq $bytes) { '無法量測' } else { '{0:N1}' -f ($bytes / 1MB) } }
function Shown($value) { if ($null -eq $value) { '無法量測' } else { "$value" } }
$a = $record.app; $t = $record.total
Write-Output "| $Label | $($record.seconds) | $(Shown $a.cpu_percent_of_one_core) | $(Shown $a.wakeups_per_second) | $(Mib $a.working_set_end) | $(Mib $a.private_end) | $(Shown $a.handles_end) | $(Shown $a.threads_end) | $($t.processes) | $(Shown $t.cpu_percent_of_one_core) | $(Shown $t.wakeups_per_second) | $(Mib $t.working_set_end) |"
