# Сборка H7 Studio для Windows:
#   release\vX.Y.Z\H7-Studio-vX.Y.Z-windows-x64.zip
#   release\vX.Y.Z\H7-Studio-vX.Y.Z-windows-x64-setup.exe
#   powershell -ExecutionPolicy Bypass -File .\build_windows.ps1
# Нужно: Rust (rustup, toolchain stable-msvc), Visual Studio (C++), Inno Setup 6.
# Python не нужен. Собирается только на Windows.
# Для сборки с виртуальной платой можно задать $env:H7_FW_DIR или передать -FwDir.
param(
    [string]$FwDir = "",
    [switch]$SkipTests
)

$ErrorActionPreference = "Stop"
Set-Location $PSScriptRoot

if ($FwDir -ne "") {
    $env:H7_FW_DIR = $FwDir
}

$cargo = Get-Content Cargo.toml -Raw
if ($cargo -notmatch '(?m)^version\s*=\s*"([^"]+)"') { throw "нет версии в Cargo.toml" }
$v = $Matches[1]
Write-Host "H7 Studio v$v — сборка Windows" -ForegroundColor Cyan

if ($env:H7_FW_DIR) {
    Write-Host "  H7_FW_DIR = $($env:H7_FW_DIR)" -ForegroundColor DarkGray
}

if (-not $SkipTests) {
    cargo test --locked -q
    if ($LASTEXITCODE -ne 0) { throw "тесты не прошли" }
}

cargo build --locked --release
if ($LASTEXITCODE -ne 0) { throw "сборка не удалась" }

$out = "release\v$v"
New-Item -ItemType Directory -Force -Path $out | Out-Null
$stage = "target\win-bundle\H7 Studio"
if (Test-Path $stage) { Remove-Item -Recurse -Force $stage }
New-Item -ItemType Directory -Force -Path $stage | Out-Null
Copy-Item target\release\h7-studio.exe "$stage\H7 Studio.exe"
Copy-Item README.md "$stage\README.md"

$zip = "$out\H7-Studio-v$v-windows-x64.zip"
if (Test-Path $zip) { Remove-Item -Force $zip }
Compress-Archive -Path $stage -DestinationPath $zip

# Иконка мастера установки — тот же PNG, что у окна программы.
New-Item -ItemType Directory -Force -Path "target" | Out-Null
$png = [IO.File]::ReadAllBytes("$PSScriptRoot\assets\icon.png")
$ico = [byte[]](0,0,1,0,1,0,0,0,0,0,1,0,32,0) + [BitConverter]::GetBytes([uint32]$png.Length) + [BitConverter]::GetBytes([uint32]22) + $png
[IO.File]::WriteAllBytes("$PSScriptRoot\target\icon.ico", $ico)

$iscc = "${env:ProgramFiles(x86)}\Inno Setup 6\ISCC.exe"
if (-not (Test-Path -LiteralPath $iscc)) { $iscc = "$env:ProgramFiles\Inno Setup 6\ISCC.exe" }
if (-not (Test-Path -LiteralPath $iscc)) { throw "нужен Inno Setup 6 (ISCC.exe)" }
$setupName = "H7-Studio-v$v-windows-x64-setup"
& $iscc "/DAppVersion=$v" "/O$out" "/F$setupName" "installer.iss"
if ($LASTEXITCODE -ne 0) { throw "Inno Setup не собрал установщик" }
$setup = Join-Path $out "$setupName.exe"

$lines = @(
    "$((Get-FileHash $zip -Algorithm SHA256).Hash.ToLower())  $(Split-Path $zip -Leaf)",
    "$((Get-FileHash $setup -Algorithm SHA256).Hash.ToLower())  $(Split-Path $setup -Leaf)"
)
Set-Content -Path "$out\checksum-windows.txt" -Value $lines -Encoding ascii
Write-Host "готово: $zip" -ForegroundColor Green
Write-Host "готово: $setup" -ForegroundColor Green
