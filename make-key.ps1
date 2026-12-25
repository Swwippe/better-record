# Makes your own update key and puts the public half in the app.
Set-Location $PSScriptRoot
$env:Path = [Environment]::GetEnvironmentVariable("Path","Machine") + ";" + [Environment]::GetEnvironmentVariable("Path","User") + ";$env:APPDATA\npm"
$key = "$env:USERPROFILE\better-record-update.key"
if (-not (Test-Path $key)) { pnpm --dir apps/desktop tauri signer generate --ci -w $key }
if (-not (Test-Path "$key.pub")) { Write-Host "No key was made. Send Claude a screenshot." -ForegroundColor Red; exit 1 }
$pub = (Get-Content "$key.pub" -Raw).Trim()
$file = "$PSScriptRoot\apps\desktop\src-tauri\tauri.conf.json"
$text = [IO.File]::ReadAllText($file) -replace '("pubkey":\s*")[^"]*(")', "`${1}$pub`${2}"
[IO.File]::WriteAllText($file, $text)
Write-Host "`nDone. Your private key is here, keep it secret and back it up:`n$key" -ForegroundColor Green
