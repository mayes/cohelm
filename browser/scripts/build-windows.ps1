# Builds Cohelm's browser for Windows on a build machine: checks out the
# pinned ungoogled-chromium-windows release, adds Cohelm's layer, runs that
# repo's own build and packaging, and unpacks its archive. Prints the folder
# that holds chrome.exe.
#
#   build-windows.ps1 -Work <new-work-dir>
#
# Takes hours and about 100 GB of disk. The machine needs what the
# ungoogled-chromium-windows README lists (Visual Studio with its Windows SDK,
# Python 3 with its pinned modules, 7-Zip, and Git with its bash), with the
# 260-character path limit lifted. Keep the work folder's path short.
param(
    [Parameter(Mandatory)] [string] $Work
)
$ErrorActionPreference = 'Stop'
$ProgressPreference = 'SilentlyContinue'

if (Test-Path $Work) { throw "$Work already exists; give a new folder" }
# Git's own bash runs the shared scripts, not WSL's, given paths with
# forward slashes. It's in the bin folder of Git's install, a folder or two
# above git.exe (cmd\git.exe or mingw64\bin\git.exe).
$bash = $null
$dir = Split-Path (Get-Command git).Source
while ($dir -and -not $bash) {
    $candidate = Join-Path $dir 'bin\bash.exe'
    if (Test-Path $candidate) { $bash = $candidate }
    $dir = Split-Path $dir
}
if (-not $bash) { throw "can't find Git's bash near $((Get-Command git).Source)" }
$checkout = (Join-Path $PSScriptRoot 'checkout-platform.sh') -replace '\\', '/'
$apply = (Join-Path $PSScriptRoot 'apply-cohelm.sh') -replace '\\', '/'
$bashWork = $Work -replace '\\', '/'

function Invoke-Step([string] $What, [scriptblock] $Step) {
    & $Step | Out-Host
    if ($LASTEXITCODE -ne 0) { throw "$What failed with exit code $LASTEXITCODE" }
}

Invoke-Step 'checking out the platform repo' {
    & $bash $checkout windows $bashWork
}
Invoke-Step "adding Cohelm's layer" {
    & $bash $apply $bashWork flags.windows.gn
}

Push-Location $Work
try {
    Invoke-Step 'the browser build' { python3 build.py }
    Invoke-Step 'packaging the browser' { python3 package.py }
} finally {
    Pop-Location
}

$archive = Get-ChildItem (Join-Path $Work 'build') -Filter 'ungoogled-chromium_*_windows_*.zip' | Select-Object -First 1
if (-not $archive) { throw 'the build made no browser archive' }
$unpacked = Join-Path $Work 'browser'
Expand-Archive -Path $archive.FullName -DestinationPath $unpacked
$chrome = Get-ChildItem $unpacked -Recurse -Filter 'chrome.exe' | Select-Object -First 1
if (-not $chrome) { throw "no chrome.exe in $($archive.Name)" }
$chrome.DirectoryName
