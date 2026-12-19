<#
Build the NSIS installer from a staged bundle.

  build-installer.ps1 -Stage <stage dir> -Out <out dir>

Needs makensis on PATH (choco install nsis).
#>
param(
  [Parameter(Mandatory)][string]$Stage,
  [Parameter(Mandatory)][string]$Out
)
. (Join-Path $PSScriptRoot 'lib.ps1')
$Stage = (Resolve-Path $Stage).Path
New-Item -ItemType Directory -Force $Out | Out-Null
$Out = (Resolve-Path $Out).Path
$version = Get-PcVersion
# VIProductVersion needs four numeric parts; pass major.minor.patch and the script adds ".0".
$numeric = ($version -replace '[-+].*$', '')
$outfile = Join-Path $Out "PiChamber-Native-$version-win-x64-setup.exe"
makensis /V2 "/DVERSION=$numeric" "/DSTAGE=$Stage" "/DOUTFILE=$outfile" (Join-Path $PSScriptRoot 'installer.nsi')
if ($LASTEXITCODE -ne 0) { throw "makensis failed ($LASTEXITCODE)" }
$outfile
