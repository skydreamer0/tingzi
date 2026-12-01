# Installs, upgrades over, and removes the single installer on a disposable Windows machine, such as the
# GitHub runner. It really registers the input method, so do not run it on a computer you use.
param([Parameter(Mandatory)][string]$Installer, [switch]$LockProgramFiles, [string]$PreviousInstaller, [string]$PreviousSha256, [string]$CandidateManifest, [string]$ProfileProbeDirectory)
$ErrorActionPreference = 'Stop'
$uninstallKey = 'HKLM:\SOFTWARE\Microsoft\Windows\CurrentVersion\Uninstall\{D8B8670C-C282-48DE-8673-AFC4631934BA}_is1'
$serviceKey = 'Registry::HKEY_LOCAL_MACHINE\SOFTWARE\Classes\CLSID\{B6ECF4B2-9955-4C24-9BA8-3F7641F0792B}\InprocServer32'
$root = Join-Path ${env:ProgramW6432} 'Tingzi'
$data = Join-Path $env:LOCALAPPDATA 'Tingzi'
function Service32 {
    $base = [Microsoft.Win32.RegistryKey]::OpenBaseKey([Microsoft.Win32.RegistryHive]::LocalMachine, [Microsoft.Win32.RegistryView]::Registry32)
    try {
        $key = $base.OpenSubKey($serviceKey.Substring('Registry::HKEY_LOCAL_MACHINE\'.Length))
        if ($key) { try { $key.GetValue('') } finally { $key.Dispose() } }
    } finally { $base.Dispose() }
}
if ((Service32) -or (@($root, $data, $uninstallKey, $serviceKey) | Where-Object { Test-Path -LiteralPath $_ })) {
    throw 'Use a fresh disposable Windows machine. A Tingzi installation, registration or user data already exists.'
}
$logs = Join-Path ([IO.Path]::GetDirectoryName((Resolve-Path $Installer))) 'installer-logs'
New-Item -ItemType Directory -Force $logs | Out-Null

function Report {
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

function Uninstall($name) {
    $command = (Get-ItemProperty $uninstallKey).UninstallString.Trim('"')
    Start-Process -FilePath $command -ArgumentList '/VERYSILENT', '/SUPPRESSMSGBOXES', '/NORESTART', ('/LOG="' + (Join-Path $logs "$name.log") + '"') -Wait
}

function WaitForRemoval($name) {
    for ($i = 0; $i -lt 120 -and ((Test-Path $uninstallKey) -or (Test-Path $serviceKey) -or (Service32)); $i++) { Start-Sleep -Seconds 1 }
    Check (!(Test-Path $uninstallKey) -and !(Test-Path $serviceKey) -and !(Service32)) "$name leaves no active registration"
}

if ($PreviousInstaller) {
    if ($PreviousSha256 -notmatch '^[0-9a-fA-F]{64}$' -or (Get-FileHash -LiteralPath $PreviousInstaller).Hash -ne $PreviousSha256) {
        throw 'Previous installer checksum missing or does not match.'
    }
    if ((Get-FileHash -LiteralPath $Installer).Hash -eq $PreviousSha256) {
        throw 'The rollback baseline and candidate must be different packages.'
    }

    $binaries = 'TingziTextService32.dll','TingziTextService64.dll','TingziFloat/TingziFloat.exe'
    if (!$CandidateManifest) { throw 'Pass the candidate ZIP manifest to verify the installed binaries.' }
    $manifest = Get-Content -LiteralPath $CandidateManifest -Raw | ConvertFrom-Json
    $expected = @($binaries | ForEach-Object {
        $name = $_
        $record = @($manifest.files | Where-Object path -ceq $name)
        Check ($record.Count -eq 1 -and $record[0].sha256 -match '^[0-9a-f]{64}$') "candidate manifest entry: $name"
        $record[0].sha256.ToUpperInvariant()
    })

    function InstalledBinaries {
        $registered = (Get-ItemProperty $serviceKey).'(default)'
        $active = Split-Path $registered
        Check ($registered -eq (Join-Path $active 'TingziTextService64.dll') -and $active -like "$root\v*") 'the active installation uses the versioned product path'
        Check ((Service32) -eq (Join-Path $active 'TingziTextService32.dll')) 'the 32-bit registry view points to the same versioned directory'
        foreach ($file in $binaries) {
            (Get-FileHash -LiteralPath (Join-Path $active $file)).Hash
        }
    }

    # Optional passive readback. Each phase launches x64 and x86 concurrently.
    # Missing or transient state is diagnostic only, never a product verdict.
    function Start-LegacyTsfObservers([string]$phase, [string]$mode) {
        if (!$ProfileProbeDirectory) { return }
        foreach ($architecture in @('x64', 'x86')) {
            try {
                $probe = (Get-Item -LiteralPath (Join-Path $ProfileProbeDirectory "$architecture.exe")).FullName
                $trace = Join-Path $logs "legacy-tsf-$architecture-$phase.txt"
                $proc = Start-Process -FilePath $probe -ArgumentList $mode -WindowStyle Hidden -PassThru -RedirectStandardOutput $trace
                [PSCustomObject]@{ Label = "$architecture/$phase"; Process = $proc }
            } catch {
                Write-Warning "Legacy TSF observer $architecture/$phase could not start."
            }
        }
    }
    function Wait-LegacyTsfObservers($observers, [int]$budgetMs) {
        $timer = [Diagnostics.Stopwatch]::StartNew()
        foreach ($observer in $observers) {
            try {
                $remaining = [Math]::Max(0, $budgetMs - $timer.ElapsedMilliseconds)
                if (!$observer.Process.WaitForExit($remaining)) {
                    Write-Warning "Legacy TSF observer $($observer.Label) exceeded the shared deadline."
                    if (!$observer.Process.HasExited) { $observer.Process.Kill() }
                } elseif ($observer.Process.ExitCode -ne 0) {
                    Write-Warning "Legacy TSF observer $($observer.Label) exited $($observer.Process.ExitCode); see its trace."
                }
            } catch {
                Write-Warning "Legacy TSF observer $($observer.Label) could not collect its result."
            } finally {
                $observer.Process.Dispose()
            }
        }
    }
    Wait-LegacyTsfObservers @(Start-LegacyTsfObservers 'before' '--once') 8000
    $during = @(Start-LegacyTsfObservers 'during' '--wait-for-bindings')
    try {
        $previousExit = Run 'previous-install' $PreviousInstaller
    } finally {
        # Old cleanup may already have removed the profile. Never infer what
        # existed at failure from this after-snapshot alone.
        $after = @(Start-LegacyTsfObservers 'after' '--once')
        Wait-LegacyTsfObservers ($during + $after) 27000
    }
    Check ($previousExit -eq 0) 'previous installer starts from a clean machine'
    $previous = @(InstalledBinaries)
    Check ($previous.Count -eq $binaries.Count) 'baseline contains all three program binaries'
    New-Item -ItemType Directory -Force -Path $data | Out-Null
    Set-Content -LiteralPath (Join-Path $data 'voice-settings.json') -Value '{"Online":false,"Engine":"local"}'
    [IO.File]::WriteAllText((Join-Path $data 'user-phrases.txt'), ('su3-cl3 試詞 0' + [Environment]::NewLine), [Text.UTF8Encoding]::new($false))
    $files = 'voice-settings.json','user-phrases.txt'
    $settingsAndWords = { ($files | ForEach-Object { (Get-FileHash -LiteralPath (Join-Path $data $_)).Hash }) -join ',' }
    $before = & $settingsAndWords

    Install 'previous-to-candidate'
    $candidate = @(InstalledBinaries)
    Check (($candidate -join ',') -eq ($expected -join ',')) 'installed program binaries match the candidate ZIP manifest'
    Check (($candidate -join ',') -ne ($previous -join ',')) 'the candidate replaces the previous program files'
    Check ($before -eq (& $settingsAndWords)) 'upgrade keeps settings and custom words unchanged'

    Uninstall 'candidate-for-rollback'
    WaitForRemoval 'candidate uninstall'
    Check ((Run 'rollback-previous' $PreviousInstaller) -eq 0) 'the pinned previous installer can be restored'
    $restored = @(InstalledBinaries)
    Check (($restored -join ',') -eq ($previous -join ',')) 'rollback restores the three previous binaries byte for byte'
    Check ($before -eq (& $settingsAndWords)) 'rollback keeps settings and custom words unchanged'
    Uninstall 'rollback-cleanup'
    WaitForRemoval 'rollback fixture cleanup'
    Write-Host 'Published installer upgrade and rollback checks passed.'
    return
}

# Verify the actual per-user setup entry point only with an original interactive
# desktop of the same SID. A service-only runner cannot pass this acceptance gate.
$shortcutGroup = '聽字・注音與語音輸入法'
$shortcutSlots = [ordered]@{
    '聽字・注音與語音輸入法.lnk' = '--settings'
    '聽字設定.lnk' = '--settings'
    '語音浮窗.lnk' = '--show'
}
function Confirm-DesktopOwner {
    Add-Type @'
using System;
using System.Text;
using System.Runtime.InteropServices;
using System.Runtime.InteropServices.ComTypes;

public static class TingziShortcutDesktop {
    [DllImport("user32.dll")] public static extern IntPtr GetShellWindow();
    [DllImport("user32.dll")] public static extern uint GetWindowThreadProcessId(IntPtr hwnd, out uint pid);

    [ComImport, Guid("000214F9-0000-0000-C000-000000000046"), InterfaceType(ComInterfaceType.InterfaceIsIUnknown)]
    private interface IShellLinkW {
        [PreserveSig] int GetPath([Out, MarshalAs(UnmanagedType.LPWStr)] StringBuilder path, int count, IntPtr findData, uint flags);
        [PreserveSig] int GetIDList(out IntPtr ids);
        [PreserveSig] int SetIDList(IntPtr ids);
        [PreserveSig] int GetDescription([Out, MarshalAs(UnmanagedType.LPWStr)] StringBuilder text, int count);
        [PreserveSig] int SetDescription([MarshalAs(UnmanagedType.LPWStr)] string text);
        [PreserveSig] int GetWorkingDirectory([Out, MarshalAs(UnmanagedType.LPWStr)] StringBuilder text, int count);
        [PreserveSig] int SetWorkingDirectory([MarshalAs(UnmanagedType.LPWStr)] string text);
        [PreserveSig] int GetArguments([Out, MarshalAs(UnmanagedType.LPWStr)] StringBuilder args, int count);
    }

    public static string[] ReadShortcut(string file) {
        // WScript.Shell can silently return empty properties for genuine Unicode file names.
        // Use the actual file with the Unicode ShellLink API, not an ASCII alias or product helper.
        var shellLink = Activator.CreateInstance(Type.GetTypeFromCLSID(new Guid("00021401-0000-0000-C000-000000000046")));
        try {
            ((IPersistFile)shellLink).Load(file, 0); // STGM_READ
            var link = (IShellLinkW)shellLink;
            var target = new StringBuilder(32768);
            var arguments = new StringBuilder(1024);
            const uint SLGP_RAWPATH = 4;
            var hr = link.GetPath(target, target.Capacity, IntPtr.Zero, SLGP_RAWPATH);
            if (hr != 0 || target.Length == 0)
                throw new InvalidOperationException("ShellLink has no raw target: 0x" + hr.ToString("X8"));
            hr = link.GetArguments(arguments, arguments.Capacity);
            if (hr != 0 || arguments.Length == arguments.Capacity - 1)
                throw new InvalidOperationException("ShellLink arguments unavailable or truncated: 0x" + hr.ToString("X8"));
            return new[] { target.ToString(), arguments.ToString() };
        } finally { Marshal.FinalReleaseComObject(shellLink); }
    }
}
'@
    $hwnd = [TingziShortcutDesktop]::GetShellWindow()
    if ($hwnd -eq [IntPtr]::Zero) { return $false }
    [UInt32]$shellPid = 0
    [void][TingziShortcutDesktop]::GetWindowThreadProcessId($hwnd, [ref]$shellPid)
    if (!$shellPid) { return $false }
    $process = Get-CimInstance Win32_Process -Filter "ProcessId=$shellPid" -ErrorAction Stop
    if (!$process -or $process.SessionId -ne [Diagnostics.Process]::GetCurrentProcess().SessionId) { return $false }
    $sid = Invoke-CimMethod -InputObject $process -MethodName GetOwnerSid -ErrorAction Stop
    return $sid.ReturnValue -eq 0 -and $sid.Sid -ceq [Security.Principal.WindowsIdentity]::GetCurrent().User.Value
}
$desktopOwner = Confirm-DesktopOwner
if ($desktopOwner) {
    $programs = [Environment]::GetFolderPath([Environment+SpecialFolder]::Programs)
    if ([string]::IsNullOrWhiteSpace($programs)) { throw 'No Programs folder for verified desktop owner.' }
    $menu = Join-Path $programs $shortcutGroup
    if (Test-Path -LiteralPath $menu) { throw 'Refusing to test a pre-existing Start menu group.' }
} else {
    $gate = 'NOT_RUN: original-user Start menu install, reinstall and removal; no matching interactive shell.'
    Write-Host $gate
    [IO.File]::WriteAllText((Join-Path $logs 'original-user-shortcuts.txt'), $gate)
    if ($env:GITHUB_STEP_SUMMARY) { Add-Content -LiteralPath $env:GITHUB_STEP_SUMMARY -Value $gate }
}
function Check-InstalledShortcuts([string]$phase, [string]$target) {
    if (!$desktopOwner) { return }
    foreach ($item in $shortcutSlots.GetEnumerator()) {
        $name = Join-Path $menu $item.Key
        Check (Test-Path -PathType Leaf -LiteralPath $name) "$phase installs $($item.Key) under the original user's Programs"
        $pair = [TingziShortcutDesktop]::ReadShortcut($name)
        Check ([string]::Equals($pair[0], $target, [StringComparison]::OrdinalIgnoreCase) -and
            $pair[1] -ceq $item.Value) "$phase target and launch arguments for $($item.Key): actual '$($pair[0])' '$($pair[1])'; expected '$target' '$($item.Value)'"
    }
}
Install 'install'
$entry = Get-ItemProperty $uninstallKey
Check ($entry.DisplayName -eq '聽字・注音與語音輸入法') 'the apps list shows the product name'
Check ($entry.DisplayVersion -match '^\d+\.\d+\.\d+$') "the apps list shows version $($entry.DisplayVersion)"
Check ($entry.Publisher -eq 'Tingzi contributors') 'the apps list shows the publisher'
Check (Test-Path $entry.DisplayIcon) 'the apps list icon exists'
$dll = (Get-ItemProperty $serviceKey -ErrorAction SilentlyContinue).'(default)'
Check ($dll) 'the text service is registered for the whole machine'
Check ($dll -like "$root\v$($entry.DisplayVersion)\TingziTextService64.dll") "the text service is registered from the version folder ($dll)"
Check (Test-Path $dll) 'the registered text service exists'
Check ((Service32) -eq (Join-Path (Split-Path $dll) 'TingziTextService32.dll')) 'the 32-bit and 64-bit bindings belong to the same version'
$float = Join-Path (Split-Path $dll) 'TingziFloat\TingziFloat.exe'
Check-InstalledShortcuts 'install' $float
$profileKey = 'HKLM:\SOFTWARE\Microsoft\CTF\TIP\{B6ECF4B2-9955-4C24-9BA8-3F7641F0792B}\LanguageProfile\0x00000404\{CD4317C3-FFB3-4D28-BD1A-7BD8480EBB65}'
Check ((Get-ItemProperty $profileKey).IconFile -eq $dll) 'the Traditional Chinese input profile points to the installed service'
Check (Test-Path "$root\v$($entry.DisplayVersion)\TingziFloat\TingziFloat.exe") 'the voice window is installed'
foreach ($name in 'msvcp140.dll', 'vcruntime140.dll', 'vcruntime140_1.dll', 'vcomp140.dll') {
    Check (Test-Path "$root\v$($entry.DisplayVersion)\TingziFloat\$name") "the Visual C++ runtime for local Whisper is installed ($name)"
}

# Personal data that must survive an upgrade and a removal that keeps data.
New-Item -ItemType Directory -Force $data | Out-Null
Set-Content -LiteralPath (Join-Path $data 'installer-test.txt') -Value 'keep me'

# Reinstalling the same version over a different build must replace the files, not stop with code 6.
$readme = "$root\v$($entry.DisplayVersion)\README.md"
$shipped = Get-FileHash $readme
Add-Content -LiteralPath $readme -Value 'an earlier build'
Install 'upgrade'
Check-InstalledShortcuts 'reinstall' $float
Check ((Get-FileHash $readme).Hash -eq $shipped.Hash) 'reinstalling the same version replaces a file from a different build'
Check ((Get-ItemProperty $serviceKey).'(default)' -eq $dll) 'running the installer again keeps one registration'
Check ((Get-ChildItem 'HKLM:\SOFTWARE\Microsoft\Windows\CurrentVersion\Uninstall' | Where-Object { (Get-ItemProperty $_.PSPath).DisplayName -eq '聽字・注音與語音輸入法' }).Count -eq 1) 'the apps list has one entry'

# A silent removal keeps personal data. The uninstaller hands over to a copy of itself, so wait for the entry to go.
$activeDir = Split-Path $dll
$sourceWords = Join-Path $activeDir 'Tingzi.cin'
Add-Content -LiteralPath $sourceWords -Value 'synthetic user word for uninstall acceptance'
$wordListHash = (Get-FileHash -LiteralPath $sourceWords).Hash
Set-Content -LiteralPath (Join-Path $root 'phrases.txt') -Value 'legacy word list'
$voiceRoot = Join-Path $activeDir 'TingziFloat\voice-root.txt'
Set-Content -LiteralPath $voiceRoot -Value 'synthetic voice root marker'
$side = Join-Path $root 'v0.9.0'
New-Item -ItemType Directory -Force (Join-Path $side 'TingziFloat') | Out-Null
Set-Content -LiteralPath (Join-Path $side 'TingziTextService64.dll') -Value 'synthetic approved-version marker'
Set-Content -LiteralPath (Join-Path $side 'TingziFloat\TingziFloat.exe') -Value 'synthetic approved-version marker'
Set-Content -LiteralPath (Join-Path $side 'phrases.txt') -Value 'side-by-side word list'
$kept = Join-Path $data 'kept-after-uninstall'

# Deliberately obstruct the destination. A failed preservation must abort
# before machine unregister or file deletion. Retrying must still succeed.
Set-Content -LiteralPath $kept -Value 'blocked destination'
Uninstall 'cannot-preserve'
Check ((Get-Content -LiteralPath (Join-Path $logs 'cannot-preserve.log') -Raw).Contains('Could not safely preserve local data')) 'unsafe backup destination causes a deliberate abort'
Check ((Test-Path $uninstallKey) -and (Test-Path $serviceKey) -and (Service32)) 'backup failure leaves both registrations and uninstall entry active'
Check (Test-Path -LiteralPath $sourceWords) 'backup failure leaves the original local word list in place'
Check ((Get-FileHash -LiteralPath $sourceWords).Hash -eq $wordListHash) 'backup failure leaves the original local word list byte-identical'
Check ((Get-Content -LiteralPath $kept) -eq 'blocked destination') 'backup failure does not overwrite an unrelated user file'
Remove-Item -LiteralPath $kept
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
Check (!(Test-Path $serviceKey) -and !(Service32)) 'neither architecture remains registered'
if ($desktopOwner) {
    foreach ($name in $shortcutSlots.Keys) {
        Check (!(Test-Path -LiteralPath (Join-Path $menu $name))) "uninstall removes the owned original-user link: $name"
    }
    [IO.File]::WriteAllText((Join-Path $logs 'original-user-shortcuts.txt'), 'PASS: original-user install and reinstall 3/3 targets and arguments; removal 3/3.')
}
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
Check ((Get-Content -LiteralPath (Join-Path $data 'installer-test.txt')) -eq 'keep me') 'personal data is kept'
Check (Test-Path -LiteralPath (Join-Path $kept 'Tingzi.cin')) 'active local word backup exists'
Check ((Get-FileHash -LiteralPath (Join-Path $kept 'Tingzi.cin')).Hash -eq $wordListHash) 'the local word list is preserved byte for byte outside Program Files'
Check ((Get-Content -LiteralPath (Join-Path $kept 'legacy-root\phrases.txt')) -eq 'legacy word list') 'legacy root word lists are preserved separately'
Check ((Get-Content -LiteralPath (Join-Path $kept 'versions\v0.9.0\phrases.txt')) -eq 'side-by-side word list') 'side-by-side word lists are preserved separately'
Check ((Get-Content -LiteralPath (Join-Path $kept 'voice-root.txt')) -eq 'synthetic voice root marker') 'version-local voice settings are preserved'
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
Set-Content (Join-Path $root 'unrelated.txt') 'unrelated file'
New-Item -ItemType Directory (Join-Path $root 'v1.notes') | Out-Null
Set-Content (Join-Path $root 'v1.notes\sentinel.txt') 'unrelated folder'
foreach ($name in 'v0.99.0', 'v0.6.0') {
    New-Item -ItemType Directory (Join-Path $root $name) | Out-Null
    Set-Content (Join-Path $root "$name\sentinel.txt") 'unverified version folder'
}
Uninstall 'mixed-folder-uninstall'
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
