# Builds the one installer: window, background program, command line and the Linux helper inside.
# Use: powershell -File scripts/build-installer.ps1        Result: target\release\bundle\nsis\
$ErrorActionPreference = 'Stop'
$app = Split-Path $PSScriptRoot
Set-Location $app
function Invoke-Step([string]$what, [scriptblock]$do) {
    Write-Host "== $what"
    & $do
    if ($LASTEXITCODE -ne 0) { throw "$what failed ($LASTEXITCODE)" }
}
# No folder names of the PC that builds this in the programs. The last rule that fits wins.
$env:CARGO_ENCODED_RUSTFLAGS = @("--remap-path-prefix=$env:USERPROFILE=home", "--remap-path-prefix=$app=app", "--remap-path-prefix=$env:USERPROFILE\.cargo\registry\src=lib") -join [char]0x1f
Invoke-Step 'Linux helper' { cargo build -p ps-guest --release --target x86_64-unknown-linux-musl --target-dir target/linux }
# Without other parts in the same command: a test feature of another part must never get into the shipped programs.
Invoke-Step 'Background program' { cargo build -p ps-daemon --release }
Invoke-Step 'Command line' { cargo build -p ps-cli --release }
$ship = Join-Path $app 'target\ship'
New-Item -ItemType Directory -Force $ship | Out-Null
foreach ($f in 'corevoy-service.exe', 'voy.exe') { Copy-Item "target\release\$f" $ship -Force }
$text = [Text.Encoding]::ASCII.GetString([IO.File]::ReadAllBytes("$ship\corevoy-service.exe"))
if ($text.Contains('--fake-spaces')) { throw 'The background program has test parts in it' }
Invoke-Step 'Window and installer' { & "$app\ui\node_modules\.bin\tauri.cmd" build --config src-tauri/tauri.bundle.conf.json }
foreach ($f in 'ship\corevoy-service.exe', 'ship\voy.exe', 'release\corevoy.exe', 'linux\x86_64-unknown-linux-musl\release\ps-guest') {
    $text = [Text.Encoding]::ASCII.GetString([IO.File]::ReadAllBytes("target\$f"))
    if ($text -match ('Users[\\/]' + [regex]::Escape($env:USERNAME)) -or $text -match 'BEGIN [A-Z ]*PRIVATE KEY-----\s*M') { throw "$f has private parts of this PC in it" }
}
Get-ChildItem target\release\bundle\nsis\*.exe | ForEach-Object { '{0}  {1:N1} MB  sha256 {2}' -f $_.FullName, ($_.Length / 1MB), (Get-FileHash $_.FullName).Hash }
