# Publishes the version in Cargo.toml as a GitHub release. Running docks update themselves to it.
param([Parameter(Mandatory)][string]$Notes)
$ErrorActionPreference = 'Stop'
Set-Location $PSScriptRoot
$v = [regex]::Match((Get-Content Cargo.toml -Raw), '(?m)^version = "(\d+\.\d+\.\d+)"').Groups[1].Value
if (git status --porcelain) { throw 'Commit your changes first.' }
$out = Join-Path $env:TEMP 'macdock-release'; New-Item -ItemType Directory -Force $out | Out-Null
$exe = Join-Path $out 'MacDock.exe'
& .\build.ps1 -Out $exe; if ($LASTEXITCODE) { throw 'Build failed.' }
git push origin HEAD; if ($LASTEXITCODE) { throw 'Push failed.' }
gh release create "v$v" $exe --title "MacDock $v" --notes $Notes --target (git rev-parse HEAD)
if ($LASTEXITCODE) { throw 'Release failed.' }
