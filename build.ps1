# Tests (quick debug build) and builds MacDock.exe into this folder.
#   .\build.ps1             normal build
#   .\build.ps1 -As 0.9.0   build that reports another version, for testing updates
param([string]$As, [string]$Out = "$PSScriptRoot\MacDock.exe")
$env:CARGO_TARGET_DIR = "$env:USERPROFILE\.cache\macdock-target"   # outside OneDrive
# Keep this PC's folder names out of the exe.
$env:RUSTFLAGS = "-C target-feature=+crt-static --remap-path-prefix=$env:USERPROFILE\.cargo=cargo --remap-path-prefix=$PSScriptRoot=macdock"
if ($As) { $env:MACDOCK_VERSION = $As } else { Remove-Item Env:MACDOCK_VERSION -ErrorAction SilentlyContinue }
Push-Location $PSScriptRoot
try {
    cargo test; if ($LASTEXITCODE) { exit 1 }
    cargo build --release; if ($LASTEXITCODE) { exit 1 }
    Copy-Item "$env:CARGO_TARGET_DIR\release\macdock.exe" $Out -Force -ErrorAction Stop
} finally { Pop-Location }
