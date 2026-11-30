[CmdletBinding()]
param()

$ErrorActionPreference = 'Stop'

$AddonDir = Join-Path $PSScriptRoot 'hitori'
$AppDir = Join-Path $AddonDir 'app'
$RepoRoot = Split-Path -Parent $PSScriptRoot

$RequiredPaths = @(
    (Join-Path $RepoRoot 'Cargo.toml'),
    (Join-Path $RepoRoot 'Cargo.lock'),
    (Join-Path $RepoRoot 'src'),
    (Join-Path $RepoRoot 'web\build\index.html'),
    (Join-Path $RepoRoot 'docker\cast.py')
)

foreach ($path in $RequiredPaths) {
    if (-not (Test-Path $path)) {
        if ($path -like '*web\build\index.html') {
            throw "Missing built frontend bundle at '$path'. Run 'npm run build' in '$RepoRoot\web' first."
        }
        throw "Required source path not found: '$path'"
    }
}

if (Test-Path $AppDir) {
    Remove-Item -Path $AppDir -Recurse -Force
}

New-Item -ItemType Directory -Path $AppDir | Out-Null
New-Item -ItemType Directory -Path (Join-Path $AppDir 'web') | Out-Null
New-Item -ItemType Directory -Path (Join-Path $AppDir 'docker') | Out-Null

Copy-Item -Path (Join-Path $RepoRoot 'Cargo.toml') -Destination $AppDir
Copy-Item -Path (Join-Path $RepoRoot 'Cargo.lock') -Destination $AppDir
Copy-Item -Path (Join-Path $RepoRoot 'src') -Destination (Join-Path $AppDir 'src') -Recurse
Copy-Item -Path (Join-Path $RepoRoot 'web\build') -Destination (Join-Path $AppDir 'web\build') -Recurse
Copy-Item -Path (Join-Path $RepoRoot 'docker\cast.py') -Destination (Join-Path $AppDir 'docker\cast.py')

# Remove any stray __pycache__ or .pyc files if present.
Get-ChildItem -Path $AppDir -Recurse -Force | Where-Object {
    $_.Name -eq '__pycache__' -or $_.Extension -eq '.pyc'
} | Remove-Item -Recurse -Force -ErrorAction SilentlyContinue

$Files = Get-ChildItem -Path $AppDir -Recurse -File
$TotalBytes = ($Files | Measure-Object -Property Length -Sum).Sum
$TotalMb = [Math]::Round($TotalBytes / 1MB, 2)

Write-Output "Synced $($Files.Count) files ($TotalMb MB) into $AppDir"
