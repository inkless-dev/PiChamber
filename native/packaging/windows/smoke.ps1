<#
Smoke check of a staged Windows bundle (or an installed copy), without launching the GUI.

  smoke.ps1 -App <dir containing pichamber-native.exe>

Checks the layout local_server.rs looks for, runs the bundled Node on the bundled server's CLI,
starts the server and waits for /health.
#>
param([Parameter(Mandatory)][string]$App)
$ErrorActionPreference = 'Stop'
$App = (Resolve-Path $App).Path
$node = Join-Path $App 'resources\node\node.exe'
$cli = Join-Path $App 'resources\web\bin\cli.js'
foreach ($f in (Join-Path $App 'pichamber-native.exe'), $node, $cli, (Join-Path $App 'resources\icons\icon.ico'),
               (Join-Path $App 'resources\web\node_modules\express\package.json')) {
  if (-not (Test-Path $f)) { throw "missing: $f" }
}
'layout ok'
& $node -v
& $node $cli serve --help | Select-Object -First 3
if ($LASTEXITCODE -ne 0) { throw 'serve --help failed' }
& $node -e "const r=require('module').createRequire(process.argv[1]); for (const m of ['express','ws','node-pty','simple-git','yaml']) r(m); console.log('server deps load')" (Join-Path $App 'resources\web\package.json')
if ($LASTEXITCODE -ne 0) { throw 'server dependencies failed to load' }

$port = & $node -e "const s=require('net').createServer().listen(0,'127.0.0.1',()=>{console.log(s.address().port);s.close()})"
$data = Join-Path ([IO.Path]::GetTempPath()) ("pc-smoke-" + [guid]::NewGuid().ToString('N'))
New-Item -ItemType Directory $data | Out-Null
$env:PICHAMBER_DATA_DIR = $data
$proc = Start-Process $node -ArgumentList "`"$cli`"", 'serve', '--foreground', '--port', $port, '--quiet' -PassThru -WindowStyle Hidden
try {
  for ($i = 0; $i -lt 30; $i++) {
    try {
      $r = Invoke-RestMethod "http://127.0.0.1:$port/health"
      if ($r.status -eq 'ok') { "server /health ok (pichamberVersion $($r.pichamberVersion))"; return }
    } catch { Start-Sleep 1 }
  }
  throw 'server did not answer /health'
} finally {
  if (-not $proc.HasExited) { Stop-Process -Id $proc.Id -Force }
  Remove-Item -Recurse -Force $data -ErrorAction SilentlyContinue
}
