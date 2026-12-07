# Standby baseline on a disposable Windows machine such as the GitHub runner: installs the candidate, then
# starts the installed voice window once per float mode and measures it at rest with measure_resources.ps1.
# It installs and writes settings for the current account, so do not run it on a computer you use; on
# such a computer run measure_resources.ps1 alone against the copy that is already running.
param([Parameter(Mandatory)][string]$Installer, [int]$Seconds = 90, [int]$Settle = 20, [string]$Out = '.build/resources')
$ErrorActionPreference = 'Stop'
if (!($env:GITHUB_ACTIONS -ceq 'true' -and $env:RUNNER_ENVIRONMENT -ceq 'github-hosted')) {
    throw 'This installs Tingzi and overwrites its settings. Run it only on a GitHub-hosted runner.'
}
$root = Join-Path ${env:ProgramW6432} 'Tingzi'
$data = Join-Path $env:LOCALAPPDATA 'Tingzi'
New-Item -ItemType Directory -Force $Out | Out-Null
$results = Join-Path $Out 'standby.jsonl'
$code = (Start-Process -FilePath $Installer -ArgumentList '/VERYSILENT', '/SUPPRESSMSGBOXES', '/NORESTART', ('/LOG="' + (Join-Path $Out 'install.log') + '"') -Wait -PassThru).ExitCode
if ($code -ne 0) { Get-Content (Join-Path $Out 'install.log') -Tail 60; throw "The installer exited with $code." }
$exe = Get-ChildItem $root -Filter TingziFloat.exe -Recurse | Sort-Object LastWriteTime -Descending | Select-Object -First 1
if (!$exe) { throw 'The installed voice window was not found.' }

function Stop-Voice {
    Get-Process TingziFloat -ErrorAction SilentlyContinue | Stop-Process -Force
    Start-Sleep -Seconds 3
}

# A program the voice window started and that outlives it is a leak.
function Leftovers($rootId, $before) {
    @(Get-CimInstance Win32_Process | Where-Object { $_.ProcessId -notin $before -and ($_.ExecutablePath -like "$root*" -or ($_.Name -like 'msedgewebview2*' -and $_.CommandLine -like '*Tingzi*')) })
}

$rows = @()
foreach ($mode in 'follow', 'always', 'hidden') {
    Stop-Voice
    New-Item -ItemType Directory -Force $data | Out-Null
    # Update checks are off so a network request does not land inside the window being measured.
    [ordered]@{ FloatVisibility = $mode; CheckUpdates = $false } | ConvertTo-Json | Set-Content (Join-Path $data 'voice-settings.json') -Encoding UTF8
    $before = @(Get-CimInstance Win32_Process | ForEach-Object ProcessId)
    $process = Start-Process -FilePath $exe.FullName -PassThru
    Start-Sleep -Seconds $Settle
    if ($process.HasExited) { throw "The voice window exited during start-up in mode $mode (code $($process.ExitCode))." }
    $rows += & (Join-Path $PSScriptRoot 'measure_resources.ps1') -ProcessId $process.Id -Seconds $Seconds -Label "standby-$mode" -Out $results
    # What is left once the window is gone; WebView2 closes its own helpers when its owner ends.
    Stop-Process -Id $process.Id -Force
    Start-Sleep -Seconds 10
    $left = Leftovers $process.Id $before
    $line = [ordered]@{ label = "exit-$mode"; leftover_processes = @($left | ForEach-Object { $_.Name }) } | ConvertTo-Json -Compress
    Add-Content -LiteralPath $results -Value $line -Encoding UTF8
    $left | ForEach-Object { Stop-Process -Id $_.ProcessId -Force -ErrorAction SilentlyContinue }
    Write-Host "exit-${mode}: $(@($left).Count) leftover processes"
}

$summary = @(
    "### 待命資源基準（GitHub Windows 執行機，$Seconds 秒，啟動後等 $Settle 秒）",
    '',
    '同一台執行機、同一個安裝程式，依浮窗模式各啟動一次。CPU 是單一核心的百分比；喚醒是每秒執行緒切換次數。執行機沒有使用者操作，前景視窗不是輸入欄位，只代表待命的下限。',
    '',
    '| 情境 | 秒數 | 主程序 CPU % | 主程序喚醒/秒 | 主程序工作集 MiB | 主程序私有 MiB | Handle | 執行緒 | 程序數 | 合計 CPU % | 合計喚醒/秒 | 合計工作集 MiB |',
    '| --- | --- | --- | --- | --- | --- | --- | --- | --- | --- | --- | --- |'
) + $rows
$summary | ForEach-Object { Write-Host $_ }
if ($env:GITHUB_STEP_SUMMARY) { $summary | Add-Content $env:GITHUB_STEP_SUMMARY -Encoding utf8 }
Stop-Voice
