# Installs what Better Record needs (only what is missing), then runs it.
$ErrorActionPreference = "Continue"
Set-Location $PSScriptRoot

function Refresh-Path {
  $env:Path = [Environment]::GetEnvironmentVariable("Path","Machine") + ";" +
              [Environment]::GetEnvironmentVariable("Path","User") + ";$env:USERPROFILE\.cargo\bin"
}
function Stop-With($msg) { Write-Host "`n$msg" -ForegroundColor Red; exit 1 }
function Install($id, $extra) {
  Write-Host "`nInstalling $id ..." -ForegroundColor Cyan
  winget install --id $id -e --accept-source-agreements --accept-package-agreements @extra
}
function Find-CMake {
  $vswhere = "${env:ProgramFiles(x86)}\Microsoft Visual Studio\Installer\vswhere.exe"
  if (Test-Path $vswhere) {
    & $vswhere -products * -find "Common7\IDE\CommonExtensions\Microsoft\CMake\CMake\bin\cmake.exe" | Select-Object -First 1
  }
}

Refresh-Path
if (-not (Get-Command winget -ErrorAction SilentlyContinue)) {
  Stop-With "winget is missing. Install 'App Installer' from the Microsoft Store, then run this again."
}

if (-not (Find-CMake)) {
  Install "Microsoft.VisualStudio.2022.BuildTools" @("--override", "--passive --wait --add Microsoft.VisualStudio.Workload.VCTools --includeRecommended")
}
if (-not (Test-Path "$env:ProgramFiles\LLVM\bin\libclang.dll")) { Install "LLVM.LLVM" @() }
if (-not (Get-Command rustup -ErrorAction SilentlyContinue)) { Install "Rustlang.Rustup" @() }
function Node-Major { if (Get-Command node -ErrorAction SilentlyContinue) { [int]((node -v) -replace '^v(\d+).*','$1') } else { 0 } }
if ((Node-Major) -lt 25) { Install "OpenJS.NodeJS" @() }
Refresh-Path

$cmake = Find-CMake
if (-not $cmake) { Stop-With "The C++ tools are not installed. Open 'Visual Studio Installer', tick 'Desktop development with C++', then run this again." }
$env:Path += ";" + (Split-Path $cmake)
$env:LIBCLANG_PATH = "$env:ProgramFiles\LLVM\bin"

if (-not (Get-Command node -ErrorAction SilentlyContinue)) { Stop-With "Node.js not found. Restart your PC and run this again." }
if ((Node-Major) -lt 25) { Write-Host (where.exe node | Out-String); Stop-With "Node.js is still $(node -v). Send Claude a screenshot of this window." }
if (-not (Get-Command pnpm -ErrorAction SilentlyContinue)) { npm install --global pnpm@10.33.2; Refresh-Path; $env:Path += ";" + (Split-Path $cmake) + ";$env:APPDATA\npm" }

Write-Host "`nGetting the app's parts..." -ForegroundColor Cyan
pnpm --dir apps/desktop install
if ($LASTEXITCODE -ne 0) { Stop-With "That step failed. Copy the red text and send it to Claude." }

Write-Host "`nStarting the app. The first time is slow, so leave this window open." -ForegroundColor Cyan
pnpm --dir apps/desktop tauri dev
