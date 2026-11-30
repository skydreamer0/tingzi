# Exercise the real read-only script, not genuine Windows settings or services.
$ErrorActionPreference = 'Stop'
function Get-WinUserLanguageList {
    [CmdletBinding()] param()
    if ($fixtureUnavailable) { throw 'simulated unavailable language settings' }
    return ,$fixtureProfiles
}
function Get-ItemProperty { [CmdletBinding()] param($LiteralPath) @{ CurrentBuildNumber = '26200'; InstallationType = 'Client' } }
function Get-Process { [CmdletBinding()] param($Name) }
function Get-CimInstance { [CmdletBinding()] param($ClassName,$OperationTimeoutSec) }
$stock = '0404:{B115690A-EA02-48D5-A231-E3578D2FDF80}{B2F9C502-1742-11D4-9790-0080C882687E}'
$other = $stock -replace '87E}$', '87F}'
$fixtureUnavailable = $false

function Assert-Language($tag, $tips, $expectedLanguage, $expectedTip, $label) {
    # Deliberately use an explicitly wrapped generic list and a false lead in a different locale.
    $fixtureProfiles = New-Object 'System.Collections.Generic.List[object]'
    $fixtureProfiles.Add([pscustomobject]@{ LanguageTag = 'en-US'; InputMethodTips = @($stock) })
    $fixtureProfiles.Add([pscustomobject]@{ LanguageTag = $tag; InputMethodTips = $tips })
    $result = & (Join-Path $PSScriptRoot 'desktop-preflight.ps1') | ConvertFrom-Json
    if ($expectedLanguage -cne $result.zh_tw_in_language_list -or
        $expectedTip -cne $result.stock_bopomofo_in_language_list) {
        throw "FAIL $label (language=$($result.zh_tw_in_language_list); method=$($result.stock_bopomofo_in_language_list))"
    }
    Write-Output "PASS $label"
}

Assert-Language 'zh-TW' @($other, $stock) $true $true 'legacy locale in wrapped list'
Assert-Language 'zh-Hant-TW' @($stock) $true $true 'script-qualified locale in wrapped list'
Assert-Language 'zh-Hant-TW' @($other) $true $false 'nearby GUID is not stock Bopomofo'
Assert-Language 'zh-Hant' @($stock) $false $false 'unlisted locale aliases are excluded'
$fixtureUnavailable = $true
Assert-Language 'zh-TW' @($stock) $null $null 'unavailable is unknown, not absent'
