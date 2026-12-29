param(
  [string]$Version = "",
  [switch]$RequireInstaller,
  [switch]$SkipBuild
)
$ErrorActionPreference = "Stop"
Set-Location (Join-Path $PSScriptRoot "..")

if (-not $Version) {
  $Version = (bash scripts/get-version.sh).Trim()
  if ($LASTEXITCODE -ne 0 -or -not $Version) {
    throw "Could not parse version via scripts/get-version.sh"
  }
}

Write-Host "Building Nuflash v$Version (Windows x64)..."
if (-not $SkipBuild) {
  cargo build --locked --release -p nuflash-app
  if ($LASTEXITCODE -ne 0) {
    throw "cargo build failed with exit code $LASTEXITCODE"
  }
}
if (-not (Test-Path "target\release\nuflash.exe")) {
  throw "target\release\nuflash.exe not found (build first or drop -SkipBuild)."
}

New-Item -ItemType Directory -Force -Path "dist" | Out-Null
$stage = "target\win-portable"
if (Test-Path $stage) { Remove-Item -Recurse -Force $stage }
New-Item -ItemType Directory -Force -Path $stage | Out-Null
Copy-Item "target\release\nuflash.exe" "$stage\nuflash.exe"
Copy-Item "LICENSE" "$stage\LICENSE.txt"
Copy-Item "README.md" "$stage\README.md"

$zipPath = "dist\nuflash-$Version-x86_64-pc-windows-msvc.zip"
if (Test-Path $zipPath) { Remove-Item -Force $zipPath }
Compress-Archive -Path "$stage\*" -DestinationPath $zipPath
Write-Host "Created $zipPath"

$isccCmd = Get-Command "ISCC.exe" -ErrorAction SilentlyContinue
if (-not $isccCmd) { $isccCmd = Get-Command "iscc" -ErrorAction SilentlyContinue }
$isccPath = if ($isccCmd) {
  $isccCmd.Source
} elseif (Test-Path "${env:ProgramFiles(x86)}\Inno Setup 6\ISCC.exe") {
  "${env:ProgramFiles(x86)}\Inno Setup 6\ISCC.exe"
} elseif (Test-Path "${env:ProgramFiles}\Inno Setup 6\ISCC.exe") {
  "${env:ProgramFiles}\Inno Setup 6\ISCC.exe"
} else {
  $null
}

if ($isccPath) {
  & $isccPath "/DAppVersion=$Version" "installer\windows\nuflash.iss"
  if ($LASTEXITCODE -ne 0) {
    throw "Inno Setup (ISCC.exe) failed with exit code $LASTEXITCODE"
  }
} elseif ($RequireInstaller) {
  throw "Inno Setup (ISCC.exe) not found in PATH or default Program Files locations."
} else {
  Write-Host "Inno Setup (ISCC.exe) not found; skipping setup .exe build."
}
