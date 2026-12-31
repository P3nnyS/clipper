$ErrorActionPreference = "Stop"

$repoRoot = (Resolve-Path (Join-Path $PSScriptRoot "..")).Path
$userProfile = $env:USERPROFILE
$cargoHome = if ($env:CARGO_HOME) { $env:CARGO_HOME } else { Join-Path $userProfile ".cargo" }

# In rustc, later --remap-path-prefix flags override earlier matches, so list broader
# prefixes ($userProfile) FIRST and more specific prefixes ($repoRoot, $cargoHome) LAST.
$remapArgs = @(
  "--remap-path-prefix=$userProfile=/user"
  "--remap-path-prefix=$($userProfile.ToLowerInvariant())=/user"
  "--remap-path-prefix=$repoRoot=/clipper"
  "--remap-path-prefix=$($repoRoot.ToLowerInvariant())=/clipper"
  "--remap-path-prefix=$cargoHome=/cargo"
  "--remap-path-prefix=$($cargoHome.ToLowerInvariant())=/cargo"
  "--remap-path-prefix=$(Join-Path $cargoHome 'registry')=/crates"
  "--remap-path-prefix=$((Join-Path $cargoHome 'registry').ToLowerInvariant())=/crates"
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
