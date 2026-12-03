param(
    [Parameter(Mandatory)][string]$Root,
    [Parameter(Mandatory)][string]$Report,
    [Parameter(Mandatory)][ValidateSet(32, 64)][int]$Bits
)
$ErrorActionPreference = 'Stop'
if ([IntPtr]::Size * 8 -ne $Bits) { throw 'Wrong test host architecture.' }

# Resolve via COM just as a new host would. Loading a DLL by a known path would mask a bad registration.
$service = [type]::GetTypeFromCLSID([guid]'{B6ECF4B2-9955-4C24-9BA8-3F7641F0792B}', $true)
$instance = [Activator]::CreateInstance($service)
try {
    $checker = Join-Path (Split-Path $Root) 'VerifyTingzi.ps1'
    & $checker -Root $Root -HostPids $PID -HostLabel "new-$Bits-bit" -OutputPath $Report | Out-Null
    if ($LASTEXITCODE -ne 0) { throw 'Installed identity check failed.' }
    $audit = Get-Content -LiteralPath $Report -Raw -Encoding UTF8 | ConvertFrom-Json
    $dll = Join-Path $Root "TingziTextService$Bits.dll"
    $loaded = @($audit.hosts | Where-Object { $_.pid -eq $PID -and $_.status -eq 'observed' -and $_.path -ieq $dll -and $_.matches })
    if ($loaded.Count -ne 1 -or $audit.runtimeAlignment -ne 'paths-and-disk-match') {
        throw "The new $Bits-bit host did not load the registered candidate DLL."
    }
} finally {
    [void][Runtime.InteropServices.Marshal]::FinalReleaseComObject($instance)
}
