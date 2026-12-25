[CmdletBinding()]
param([string]$Destination = "$PSScriptRoot/../target/windows-x64", [switch]$Test)
$ErrorActionPreference = 'Stop'
Push-Location $PSScriptRoot
try {
    $deps = (New-Item -Force -ItemType Directory ../.deps).FullName
    $out = (New-Item -Force -ItemType Directory $Destination).FullName
    if ($env:LYNX_VOICE_LIBOPUS_PATH) {
        Copy-Item -LiteralPath $env:LYNX_VOICE_LIBOPUS_PATH -Destination "$out/opus.dll" -Force
    }
    if (!(Test-Path "$out/opus.dll")) { throw 'Set LYNX_VOICE_LIBOPUS_PATH to a Windows x64 Opus DLL.' }
    function Get-VerifiedFile($url,$dest,$hash) {
        if ((Test-Path $dest) -and (Get-FileHash $dest).Hash -eq $hash) { return }
        curl.exe -fsSL --retry 3 $url -o "$dest.part"
        if ($LASTEXITCODE -or (Get-FileHash "$dest.part").Hash -ne $hash) { throw "Download failed: $url" }
        Move-Item -LiteralPath "$dest.part" -Destination $dest -Force
    }
    $release = 'https://github.com/sany-creator/lynx-rust/releases/download/lynx-sdk-fb3beae2-f0f2b332'
    Get-VerifiedFile "$release/lynx-sdk-windows-x64.tar.gz" "$deps/sdk.tar.gz" '7d4c1cb5730b62de037b8f4aae6fe16cef38ef452ab3906fb717e74e7c08a5e6'
    Get-VerifiedFile "$release/lynx-cssc-windows-x64.tar.gz" "$deps/cssc.tar.gz" 'bc69c3005210de14e110c5ef90aff156daeda74aeac11798f7ce5b1ac0e422ac'
    tar.exe -xf "$deps/sdk.tar.gz" -C $out lynx.dll icudtl.dat
    if ($LASTEXITCODE) { throw 'SDK extraction failed' }
    tar.exe -xf "$deps/cssc.tar.gz" -C $deps lynx-cssc.exe
    if ($LASTEXITCODE) { throw 'CSS compiler extraction failed' }
    $env:LYNX_CSSC = "$deps/lynx-cssc.exe"
    if (Get-Command gcc.exe -ErrorAction SilentlyContinue) {
        $gccRoot = Split-Path (Split-Path (Get-Command gcc.exe).Source)
        $env:LIBRARY_PATH = "$gccRoot\x86_64-w64-mingw32\lib;$env:LIBRARY_PATH"
    }
    $tsfArgs = @()
    if ($Test) { $tsfArgs += 'test' }
    & ../tsf-lynxvoice/build.cmd @tsfArgs
    if ($LASTEXITCODE) { throw 'TSF build failed' }
    # Windows still uses the legacy three-binary layout during the unified-runtime transition.
    cargo build --manifest-path ../Cargo.toml --workspace --locked --release --features voice-daemon/legacy-windows,lynx-voice-ui/legacy-windows
    if ($LASTEXITCODE) { throw 'Rust build failed' }
    if ($Test) {
        if (Get-Command gcc.exe -ErrorAction SilentlyContinue) {
            gcc.exe -O2 -Wall -Wextra tests/delivery.c -o "$deps/delivery-test.exe"
            if ($LASTEXITCODE) { throw 'Delivery test build failed' }
            & "$deps/delivery-test.exe"
            if ($LASTEXITCODE) { throw 'Cross-process delivery test failed' }
        }
        cargo test --manifest-path ../Cargo.toml --workspace --locked
        if ($LASTEXITCODE) { throw 'Workspace tests failed' }
    }
    Copy-Item ../target/release/voice-daemon.exe "$out/LynxVoice.exe" -Force
    Copy-Item ../target/release/lynx-voice-ui.exe,../target/release/voice-cli.exe $out -Force
    Copy-Item "$deps/tsf/LynxVoiceTSF.dll","$deps/tsf/lynx-profile.exe" $out -Force
    Copy-Item stop.cmd,settings.cmd,diagnostics.cmd,setup.cmd,setup.ps1,uninstall.cmd,README.md $out -Force
    Write-Output $out
} finally { Pop-Location }
