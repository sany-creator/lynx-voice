[CmdletBinding()]
param([ValidateSet('Install','Uninstall','Register','Unregister','Status')][string]$Action='Install')
$ErrorActionPreference='Stop'
if (![Environment]::Is64BitProcess) { throw 'Use 64-bit PowerShell.' }
$root = Join-Path ([Environment]::GetFolderPath('ProgramFiles')) 'LynxVoice'
$classKey = 'HKLM:\SOFTWARE\Classes\CLSID\{12ae3692-4f87-4864-b7c7-194f9133b291}\InprocServer32'
$serviceName = '^LynxVoiceTSF(?:-[0-9a-fA-F]{16})?\.dll$'
$profileTool = Join-Path $root 'lynx-profile.exe'
$files = @('LynxVoice.exe','voice-cli.exe','lynx-voice-ui.exe','lynx.dll','icudtl.dat','opus.dll',
           'LynxVoiceTSF.dll','lynx-profile.exe','settings.cmd','stop.cmd','diagnostics.cmd')
$admin = ([Security.Principal.WindowsPrincipal][Security.Principal.WindowsIdentity]::GetCurrent()).IsInRole(
    [Security.Principal.WindowsBuiltInRole]::Administrator)
function Invoke-Registration([bool]$Remove) {
    $options = if ($Remove) { '/s /u' } else { '/s' }
    $p = Start-Process -FilePath "$env:SystemRoot\System32\regsvr32.exe" -ArgumentList "$options ""$dll""" -WindowStyle Hidden -Wait -PassThru
    if ($p.ExitCode) { throw "TSF registration failed ($($p.ExitCode))." }
}
if ($Action -in 'Register','Unregister') {
    if (!$admin) { throw 'Administrator rights required to register the TSF component.' }
    if ((Test-Path -LiteralPath $root) -and ((Get-Item -LiteralPath $root).Attributes -band [IO.FileAttributes]::ReparsePoint)) {
        throw 'Installation directory must not be a reparse point.'
    }
    $registered = Get-ItemPropertyValue -LiteralPath $classKey -Name '(default)' -ErrorAction SilentlyContinue
    if ($Action -eq 'Unregister') {
        $services = @(Get-ChildItem -LiteralPath $root -File | Where-Object {
            $_.Name -match $serviceName -and !($_.Attributes -band [IO.FileAttributes]::ReparsePoint)
        })
        if ($registered) {
            if ($registered -notin $services.FullName) { throw 'Unexpected text service location.' }
            $dll = $registered
            Invoke-Registration $true
        }
        foreach ($file in ($files + $services.Name | Select-Object -Unique)) {
            $installed = Join-Path $root $file
            if (Test-Path -LiteralPath $installed) { Remove-Item -LiteralPath $installed -Force }
        }
        return
    }
    foreach ($name in $files) {
        if (!(Test-Path -LiteralPath (Join-Path $PSScriptRoot $name) -PathType Leaf)) { throw "Missing $name" }
    }
    # Hosts keep a loaded COM module mapped until exit. Leave those sessions
    # intact and point new activations at a versioned copy in the same directory.
    $hash = (Get-FileHash -LiteralPath "$PSScriptRoot\LynxVoiceTSF.dll").Hash
    $dll = Join-Path $root ("LynxVoiceTSF-" + $hash.Substring(0,16) + ".dll")
    $sameService = $registered -eq $dll -and (Test-Path -LiteralPath $dll)
    New-Item -Path $root -ItemType Directory -Force | Out-Null
    foreach ($name in $files) {
        $dest = if ($name -eq 'LynxVoiceTSF.dll') { $dll } else { Join-Path $root $name }
        if ((Test-Path -LiteralPath $dest) -and ((Get-Item -LiteralPath $dest).Attributes -band [IO.FileAttributes]::ReparsePoint)) {
            throw 'Invalid installation target.'
        }
        $source = Join-Path $PSScriptRoot $name
        if ((Test-Path -LiteralPath $dest) -and ((Get-FileHash $dest).Hash -eq (Get-FileHash $source).Hash)) { continue }
        Copy-Item -LiteralPath $source -Destination $dest -Force
    }
    if ((Get-FileHash -LiteralPath $dll).Hash -ne $hash) { throw 'Text service copy failed.' }
    if (!$sameService -or !(Test-Path 'HKLM:\SOFTWARE\Microsoft\CTF\TIP\{12ae3692-4f87-4864-b7c7-194f9133b291}')) { Invoke-Registration $false }
    return
}
if ($Action -eq 'Status') {
    if (!(Test-Path $profileTool)) { throw 'TSF component not installed.' }
    & $profileTool status
    exit $LASTEXITCODE
}
if ($admin) { throw 'Run Install or Uninstall as the interactive user. Only registration should be elevated.' }
if ($Action -eq 'Uninstall') {
    & $profileTool disable
    & "$root\voice-cli.exe" stop
    Start-Sleep -Milliseconds 800
    $operation='Unregister'
} else {
    $operation='Register'
    if (Test-Path "$root\voice-cli.exe") {
        & "$root\voice-cli.exe" stop
        Start-Sleep -Milliseconds 800
    }
}
$arguments = "-NoProfile -File ""$PSCommandPath"" -Action $operation"
$p = Start-Process -FilePath "$env:ProgramFiles\PowerShell\7\pwsh.exe" -Verb RunAs -WindowStyle Hidden -ArgumentList $arguments -PassThru -Wait
if ($p.ExitCode) { throw "TSF setup failed ($($p.ExitCode)). Verify elevation and close apps using the previous build." }
if ($Action -eq 'Install') {
    & $profileTool enable
    if ($LASTEXITCODE) { throw 'Registered but inactive. Select Simplified Chinese and run lynx-profile.exe enable.' }
    & "$root\voice-cli.exe" restart
    if ($LASTEXITCODE) { throw 'Cannot start voice input.' }
    Start-Sleep -Seconds 3
    & "$root\voice-cli.exe" status
    if ($LASTEXITCODE) { throw 'Voice service is not ready.' }
}
