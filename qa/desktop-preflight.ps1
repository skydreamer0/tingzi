# Read-only evidence. Never enable an input method, start a broker or exempt a host from QA isolation.
$ErrorActionPreference = 'Stop'
$build = 0
$client = $null
try {
    $nt = Get-ItemProperty -LiteralPath 'HKLM:\SOFTWARE\Microsoft\Windows NT\CurrentVersion'
    $build = [int]$nt.CurrentBuildNumber
    $client = $nt.InstallationType -eq 'Client'
} catch {}
$session = [Diagnostics.Process]::GetCurrentProcess().SessionId
$language = $null
$bopomofo = $null
try {
    # Windows PowerShell can emit the List as one object rather than stream its entries.
    $profiles = Get-WinUserLanguageList -ErrorAction Stop
    $stockTip = '0404:{B115690A-EA02-48D5-A231-E3578D2FDF80}{B2F9C502-1742-11D4-9790-0080C882687E}'
    $foundLanguage = $false
    $foundTip = $false
    foreach ($profile in $profiles) {
        if ($profile.LanguageTag -notin @('zh-TW', 'zh-Hant-TW')) { continue }
        $foundLanguage = $true
        if ($profile.InputMethodTips -contains $stockTip) { $foundTip = $true }
    }
    $language = $foundLanguage
    $bopomofo = $foundTip
} catch {}
$vm = 'unknown'
try {
    $system = Get-CimInstance -ClassName Win32_ComputerSystem -OperationTimeoutSec 3
    # A broad VM hint is not verification that the machine or its Windows account is disposable.
    $vm = if ($system.Model -match '^(Virtual Machine|VirtualBox|VMware Virtual Platform|KVM|QEMU|Parallels Virtual Platform)$') {
        'vm-signature'
    } else { 'no-known-vm-signature' }
} catch {}
[ordered]@{
    build = $build
    client = $client
    windows_11_client = $client -eq $true -and $build -ge 22000
    interactive_user_session = [Environment]::UserInteractive -and $session -gt 0
    same_session_text_broker = @(Get-Process -Name ctfmon -ErrorAction SilentlyContinue |
        Where-Object SessionId -eq $session).Count -gt 0
    zh_tw_in_language_list = $language
    stock_bopomofo_in_language_list = $bopomofo
    virtual_machine_hint = $vm
} | ConvertTo-Json -Compress
