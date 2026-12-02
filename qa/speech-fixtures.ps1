# Run with Windows PowerShell 5.1. Synthesize only repository fixtures; never open mic/speakers.
$ErrorActionPreference = 'Stop'
Add-Type -AssemblyName System.Runtime.WindowsRuntime
$ttsType = [Windows.Media.SpeechSynthesis.SpeechSynthesizer,Windows.Media.SpeechSynthesis,ContentType=WindowsRuntime]
$streamType = [Windows.Media.SpeechSynthesis.SpeechSynthesisStream,Windows.Media.SpeechSynthesis,ContentType=WindowsRuntime]
$asTask = [System.WindowsRuntimeSystemExtensions].GetMethods() | Where-Object {
    $_.Name -eq 'AsTask' -and $_.IsGenericMethod -and $_.GetParameters().Count -eq 1 -and
    $_.GetParameters()[0].ParameterType.Name -eq 'IAsyncOperation`1'
} | Select-Object -First 1
$cases = Get-Content -LiteralPath (Join-Path $PSScriptRoot 'speech_cases.json') -Encoding UTF8 -Raw | ConvertFrom-Json
$base = Join-Path (Split-Path $PSScriptRoot) '.build/qa/fixtures'
$folder = Join-Path $base ([guid]::NewGuid().ToString('N'))
[IO.Directory]::CreateDirectory($folder) | Out-Null
$rows = @()
$s = $ttsType::new()
try {
    foreach ($case in $cases) {
        if ($case.id -notmatch '^[a-z]+(?:-[a-z]+)*$') { throw 'Invalid fixture ID' }
        $voice = $ttsType::AllVoices | Where-Object { $_.Language -eq $case.language } | Sort-Object DisplayName | Select-Object -First 1
        if (!$voice) {
            $rows += @{id=$case.id; state='BLOCKED'; reason='no installed local voice for requested language'}
            continue
        }
        $s.Voice = $voice
        $s.Options.SpeakingRate = 1.0 + ([double]$case.rate / 10)
        $s.Options.AudioVolume = [double]$case.volume / 100
        $op = $s.SynthesizeTextToStreamAsync([string]$case.text)
        $task = $asTask.MakeGenericMethod($streamType).Invoke($null, @($op))
        if (!$task.Wait(30000)) { $op.Cancel(); throw 'Fixture synthesis timeout' }
        $source = [System.IO.WindowsRuntimeStreamExtensions]::AsStreamForRead($task.Result)
        $file = Join-Path $folder ($case.id + '.wav')
        $out = [IO.File]::Create($file)
        try { $source.CopyTo($out) } finally { $out.Dispose(); $source.Dispose() }
        $stream = [IO.File]::OpenRead($file); $sha = [Security.Cryptography.SHA256]::Create()
        try { $digest = [BitConverter]::ToString($sha.ComputeHash($stream)).Replace('-','').ToLowerInvariant() } finally { $stream.Dispose(); $sha.Dispose() }
        $rows += @{id=$case.id; state='GENERATED'; sha256=$digest; voice=$voice.DisplayName}
    }
} finally { $s.Dispose() }
$record = @{kind='synthetic_speech_not_asr'; rows=$rows; folder=(Split-Path -Leaf $folder)}
[IO.File]::WriteAllText((Join-Path $folder 'manifest.json'), ($record | ConvertTo-Json -Depth 5), [Text.UTF8Encoding]::new($false))
Write-Output (Split-Path -Leaf $folder)
