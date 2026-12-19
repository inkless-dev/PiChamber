# Shared helpers, dot-sourced by the other scripts.
$ErrorActionPreference = 'Stop'
$script:PkgDir = Split-Path -Parent $PSScriptRoot
$script:RepoRoot = (Resolve-Path (Join-Path $PkgDir '..\..')).Path
$script:CacheDir = if ($env:PC_PACKAGING_CACHE) { $env:PC_PACKAGING_CACHE } else { Join-Path $RepoRoot 'native\target\packaging-cache' }

# versions.env: plain KEY=VALUE lines.
$script:Versions = @{}
Get-Content (Join-Path $PkgDir 'versions.env') | ForEach-Object {
  if ($_ -match '^\s*([A-Z0-9_]+)=(.*)$') { $Versions[$Matches[1]] = $Matches[2].Trim() }
}

function Get-PcVersion {
  if ($env:PC_VERSION) { return $env:PC_VERSION -replace '^native-v', '' }
  $inSection = $false
  foreach ($line in Get-Content (Join-Path $RepoRoot 'native\Cargo.toml')) {
    if ($line -match '^\[workspace\.package\]') { $inSection = $true; continue }
    if ($line -match '^\[') { $inSection = $false }
    if ($inSection -and $line -match '^version\s*=\s*"(.+)"') { return $Matches[1] }
  }
  throw 'no workspace version in native/Cargo.toml'
}

function Assert-Sha256([string]$File, [string]$Expected) {
  $actual = (Get-FileHash -Algorithm SHA256 -LiteralPath $File).Hash.ToLowerInvariant()
  if ($actual -ne $Expected.ToLowerInvariant()) { throw "sha256 mismatch for ${File}: got $actual, want $Expected" }
}
