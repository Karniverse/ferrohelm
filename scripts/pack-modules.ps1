# Build and pack ALL 22 Windows installable signed external module bundles (.tar.gz + .sig + .meta.json + index.json)
# into dist-modules\windows-x86_64\ (gitignored).
param([switch]$SkipBuild)
$ErrorActionPreference = 'Stop'

$RepoRoot = Split-Path -Parent $PSScriptRoot
Set-Location $RepoRoot

$Modules = @(
  'services','storage','disk-usage','network','firewall','containers','packages','users','scheduler',
  'web-proxy','shares','backups',
  'metrics-history','alerts','databases','dns','mail','power','tunnels','vms','apps','scripts'
)

if (-not $SkipBuild) {
  cargo build --release --workspace
  if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }
}

$OutDir = Join-Path $RepoRoot 'dist-modules\windows-x86_64'
$KeyDir = Join-Path $RepoRoot 'dist-modules\.keys'
$StageDir = Join-Path $RepoRoot 'dist-modules\.stage'
Remove-Item $OutDir, $StageDir -Recurse -Force -ErrorAction SilentlyContinue
New-Item -ItemType Directory -Force -Path $OutDir, $KeyDir, $StageDir | Out-Null

$KeyPrefix = Join-Path $KeyDir 'ferrohelm-dev'
if (-not (Test-Path "$KeyPrefix.key")) {
  & 'target\release\fh-sign.exe' keygen --out $KeyPrefix | Out-Null
}
Copy-Item "$KeyPrefix.pub" (Join-Path $OutDir 'ferrohelm-dev.pub') -Force

$Index = @()
foreach ($m in $Modules) {
  $mStage = Join-Path $StageDir $m
  New-Item -ItemType Directory -Force -Path $mStage | Out-Null
  Copy-Item "target\release\ferrohelm-mod-$m.exe", "modules\mod-$m\manifest.json", "modules\mod-$m\ui.js" $mStage -Force
  $archive = Join-Path $OutDir "mod-$m.tar.gz"
  $metaJson = & 'target\release\fh-sign.exe' pack --dir $mStage --key "$KeyPrefix.key" --out $archive
  if ($LASTEXITCODE -ne 0) { throw "fh-sign failed for $m" }
  [System.IO.File]::WriteAllText((Join-Path $OutDir "mod-$m.meta.json"), $metaJson, [System.Text.UTF8Encoding]::new($false))
  $meta = $metaJson | ConvertFrom-Json
  $mf = Get-Content "modules\mod-$m\manifest.json" -Raw | ConvertFrom-Json
  $Index += @{
    id = $meta.id
    name = $mf.name
    version = $meta.version
    description = $mf.description
    os = 'windows'
    arch = 'x86_64'
    url = "mod-$m.tar.gz"
    sha256 = $meta.sha256
    signature = $meta.signature
    capabilities = $mf.capabilities
    idle_timeout_secs = $mf.idle_timeout_secs
  }
}
Remove-Item $StageDir -Recurse -Force -ErrorAction SilentlyContinue
$idxJson = @{ schema_version = 1; modules = $Index } | ConvertTo-Json -Depth 8
[System.IO.File]::WriteAllText((Join-Path $OutDir 'index.json'), $idxJson, [System.Text.UTF8Encoding]::new($false))
Write-Host "Packed $($Index.Count) signed Windows module bundles into $OutDir"
