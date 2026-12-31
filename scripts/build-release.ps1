$ErrorActionPreference = "Stop"

$repoRoot = (Resolve-Path (Join-Path $PSScriptRoot "..")).Path
$userProfile = $env:USERPROFILE
$cargoHome = if ($env:CARGO_HOME) { $env:CARGO_HOME } else { Join-Path $userProfile ".cargo" }

$remapArgs = @(
  "--remap-path-prefix=$cargoHome=/cargo"
  "--remap-path-prefix=$($cargoHome.ToLowerInvariant())=/cargo"
  "--remap-path-prefix=$userProfile=/user"
  "--remap-path-prefix=$($userProfile.ToLowerInvariant())=/user"
  "--remap-path-prefix=$repoRoot=/clipper"
  "--remap-path-prefix=$($repoRoot.ToLowerInvariant())=/clipper"
)

$existing = if ($env:RUSTFLAGS) { "$env:RUSTFLAGS " } else { "" }
$env:RUSTFLAGS = $existing + ($remapArgs -join " ")
$env:CARGO_PROFILE_RELEASE_STRIP = "symbols"

Write-Host "Building Clipper release with scrubbed binary paths..."
Push-Location $repoRoot
try {
  npm run tauri build
  if ($LASTEXITCODE -ne 0) {
    exit $LASTEXITCODE
  }
} finally {
  Pop-Location
}
