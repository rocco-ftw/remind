<#
  Builds the native (no-webview) Remind UI.

  Same toolchain situation as app\build.ps1: MSVC comes from Visual Studio
  2022, the Windows SDK headers/libs come from the NuGet payloads unpacked in
  %LOCALAPPDATA%\sdk.

  Usage (from app-native\):
    .\build.ps1            # release build
    .\build.ps1 -Dev       # debug build
    .\build.ps1 -Run       # release build, then launch
#>
param([switch]$Dev, [switch]$Run)

$ErrorActionPreference = 'Stop'

$sdkRoot = Join-Path $env:LOCALAPPDATA 'sdk'
$sdkVer = '10.0.28000.0'
$incRoot = Join-Path $sdkRoot "microsoft.windows.sdk.cpp\c\Include\$sdkVer"
$libRoot = Join-Path $sdkRoot 'microsoft.windows.sdk.cpp.x64\c'
$binRoot = Join-Path $sdkRoot "microsoft.windows.sdk.cpp\c\bin\$sdkVer\x64"

foreach ($p in @($incRoot, $libRoot, $binRoot, (Join-Path $libRoot 'um\x64\kernel32.lib'), (Join-Path $binRoot 'rc.exe'))) {
  if (-not (Test-Path $p)) {
    throw "Windows SDK payload missing: $p. Re-download microsoft.windows.sdk.cpp and microsoft.windows.sdk.cpp.x64 (version 10.0.28000.2957) into $sdkRoot and unzip them there."
  }
}

$vswhere = Join-Path ${env:ProgramFiles(x86)} 'Microsoft Visual Studio\Installer\vswhere.exe'
$vs = & $vswhere -latest -products * -requires Microsoft.VisualStudio.Component.VC.Tools.x86.x64 -property installationPath
if (-not $vs) { throw 'Visual Studio with the C++ toolset was not found.' }

$msvc = Get-ChildItem (Join-Path $vs 'VC\Tools\MSVC') -Directory |
  Sort-Object Name | Select-Object -Last 1
if (-not $msvc) { throw "No MSVC toolset found under $vs\VC\Tools\MSVC" }

$include = @(
  (Join-Path $msvc.FullName 'include')
  (Join-Path $incRoot 'ucrt')
  (Join-Path $incRoot 'um')
  (Join-Path $incRoot 'shared')
  (Join-Path $incRoot 'winrt')
  (Join-Path $incRoot 'cppwinrt')
) -join ';'

$lib = @(
  (Join-Path $msvc.FullName 'lib\x64')
  (Join-Path $libRoot 'ucrt\x64')
  (Join-Path $libRoot 'um\x64')
) -join ';'

$cargoArgs = if ($Dev) { 'build' } else { 'build --release' }

$batch = Join-Path $env:TEMP "remind-native-$PID.cmd"
@(
  '@echo off'
  "call `"$vs\VC\Auxiliary\Build\vcvars64.bat`" >nul 2>&1"
  "set `"PATH=$binRoot;%PATH%`""
  "set `"INCLUDE=$include`""
  "set `"LIB=$lib`""
  "cd /d `"$PSScriptRoot`""
  "`"%USERPROFILE%\.cargo\bin\cargo.exe`" $cargoArgs"
) | Set-Content -Path $batch -Encoding ASCII

Write-Host "Using MSVC $($msvc.Name) and the local Windows SDK $sdkVer" -ForegroundColor DarkGray
& cmd.exe /c $batch
$code = $LASTEXITCODE
Remove-Item $batch -Force -ErrorAction SilentlyContinue

if ($code -eq 0 -and $Run) {
  $exe = Join-Path $PSScriptRoot ($(if ($Dev) { 'target\debug\remind-native.exe' } else { 'target\release\remind-native.exe' }))
  Start-Process -FilePath $exe -WorkingDirectory $PSScriptRoot
}

exit $code
