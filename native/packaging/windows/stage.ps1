<#
Stage the Windows bundle: the release exe, a pinned Node runtime and the production PiChamber
server, in the layout pc-app/src/local_server.rs looks for (resources\ next to the exe).

  stage.ps1 -Binary <pichamber-native.exe> -Out <dir>

Needs: bun (BUN_VERSION) on PATH.
#>
param(
  [Parameter(Mandatory)][string]$Binary,
  [Parameter(Mandatory)][string]$Out
)
. (Join-Path $PSScriptRoot 'lib.ps1')
$ProgressPreference = 'SilentlyContinue'

$Binary = (Resolve-Path $Binary).Path
if (Test-Path $Out) { Remove-Item -Recurse -Force $Out }
foreach ($d in 'resources\node', 'resources\web', 'resources\icons', 'licenses') { New-Item -ItemType Directory -Force (Join-Path $Out $d) | Out-Null }
New-Item -ItemType Directory -Force $CacheDir | Out-Null
$Out = (Resolve-Path $Out).Path
Copy-Item $Binary (Join-Path $Out 'pichamber-native.exe')

# --- Node runtime ------------------------------------------------------------------------
$nv = $Versions['NODE_VERSION']
$zipName = "node-v$nv-win-x64.zip"
$zip = Join-Path $CacheDir $zipName
if (-not (Test-Path $zip)) { Invoke-WebRequest "https://nodejs.org/dist/v$nv/$zipName" -OutFile $zip }
Assert-Sha256 $zip $Versions['NODE_SHA256_WIN_X64']
$sums = (Invoke-WebRequest "https://nodejs.org/dist/v$nv/SHASUMS256.txt").Content
if ($sums -notmatch "(?m)^$($Versions['NODE_SHA256_WIN_X64'])  $([regex]::Escape($zipName))\s*$") {
  throw 'pinned hash is not in the official SHASUMS256.txt'
}
$tmp = Join-Path $CacheDir "node-extract-$nv"
if (Test-Path $tmp) { Remove-Item -Recurse -Force $tmp }
Expand-Archive $zip $tmp
$nodeRoot = Join-Path $tmp "node-v$nv-win-x64"
Copy-Item (Join-Path $nodeRoot 'node.exe') (Join-Path $Out 'resources\node\node.exe')
Copy-Item (Join-Path $nodeRoot 'LICENSE') (Join-Path $Out 'licenses\node-LICENSE')
Remove-Item -Recurse -Force $tmp

# --- Server: production dependencies only ------------------------------------------------
# A trimmed workspace (root manifest, frozen bun.lock, patches, each package.json) lets
# `bun install --frozen-lockfile --production --filter` resolve what the repo locks without the
# UI/dev dependencies. Hoisted layout: one flat node_modules, no symlinks.
$work = Join-Path ([IO.Path]::GetTempPath()) ("pc-server-" + [guid]::NewGuid().ToString('N'))
New-Item -ItemType Directory $work | Out-Null
try {
  Copy-Item (Join-Path $RepoRoot 'package.json'), (Join-Path $RepoRoot 'bun.lock') $work
  Copy-Item -Recurse (Join-Path $RepoRoot 'bun-patches') $work
  foreach ($pkg in Get-ChildItem (Join-Path $RepoRoot 'packages') -Directory) {
    if (-not (Test-Path (Join-Path $pkg.FullName 'package.json'))) { continue }
    $dst = Join-Path $work "packages\$($pkg.Name)"
    New-Item -ItemType Directory $dst | Out-Null
    Copy-Item (Join-Path $pkg.FullName 'package.json') $dst
  }
  Push-Location $work
  try {
    bun install --frozen-lockfile --production --linker hoisted --ignore-scripts --filter '@pi-chamber/web'
    if ($LASTEXITCODE -ne 0) { throw "bun install failed ($LASTEXITCODE)" }
  } finally { Pop-Location }

  $web = Join-Path $RepoRoot 'packages\web'
  $webOut = Join-Path $Out 'resources\web'
  foreach ($item in 'bin', 'server', 'plugins', 'public', 'package.json', 'LICENSE') {
    Copy-Item -Recurse (Join-Path $web $item) $webOut
  }
  Get-ChildItem $webOut -Recurse -Filter '*.test.js' | Remove-Item -Force
  Move-Item (Join-Path $work 'node_modules') (Join-Path $webOut 'node_modules')
} finally { Remove-Item -Recurse -Force $work -ErrorAction SilentlyContinue }

$nm = Join-Path $Out 'resources\web\node_modules'
Remove-Item -Recurse -Force (Join-Path $nm '.bin'), (Join-Path $nm '.cache') -ErrorAction SilentlyContinue
Get-ChildItem (Join-Path $nm 'node-pty\prebuilds') -Directory -ErrorAction SilentlyContinue |
  Where-Object { $_.Name -ne 'win32-x64' } | Remove-Item -Recurse -Force
Remove-Item -Recurse -Force (Join-Path $nm '@earendil-works\pi-tui\native\darwin') -ErrorAction SilentlyContinue
# Type declarations and source maps are never loaded at runtime; they are about half of the
# server's files, and each file the installer writes is scanned by Defender. Markdown stays
# (pi reads its own docs).
Get-ChildItem $nm -Recurse -File -Include '*.d.ts', '*.d.mts', '*.d.cts', '*.map' | Remove-Item -Force

# --- Icons, licenses ----------------------------------------------------------------------
$icons = Join-Path $RepoRoot 'packages\electron\resources\icons'
Copy-Item (Join-Path $icons 'icon.ico') (Join-Path $Out 'resources\icons\icon.ico')
Copy-Item (Join-Path $icons 'linux\256x256.png') (Join-Path $Out 'resources\icons\256x256.png')
Copy-Item (Join-Path $RepoRoot 'LICENSE') (Join-Path $Out 'licenses\PiChamber-LICENSE')
Copy-Item (Join-Path $RepoRoot 'native\THIRD_PARTY_NOTICES.md') (Join-Path $Out 'licenses')
Set-Content (Join-Path $Out 'VERSION') (Get-PcVersion)
"staged $Out"
