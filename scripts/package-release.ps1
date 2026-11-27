param(
    [Parameter(Mandatory = $true)]
    [string]$OutDir,
    [string]$ReleaseDir = "",
    [switch]$SkipBuild
)

$ErrorActionPreference = 'Stop'

$repoRoot = (Resolve-Path (Join-Path $PSScriptRoot '..')).Path
if (-not $ReleaseDir) {
    $ReleaseDir = Join-Path $repoRoot 'target\release'
}

if (-not $SkipBuild) {
    $flags = @("--remap-path-prefix=$repoRoot=.")
    if ($env:USERPROFILE) {
        $flags += "--remap-path-prefix=$($env:USERPROFILE)=~"
    }
    $cargoHome = if ($env:CARGO_HOME) { $env:CARGO_HOME } else { Join-Path $env:USERPROFILE '.cargo' }
    if ($cargoHome -and (Test-Path $cargoHome)) {
        $flags += "--remap-path-prefix=$cargoHome=/cargo"
    }
    if ($env:CARGO_ENCODED_RUSTFLAGS) {
        $flags += ($env:CARGO_ENCODED_RUSTFLAGS -split [char]0x1f)
    } elseif ($env:RUSTFLAGS) {
        $flags += ($env:RUSTFLAGS -split '\s+' | Where-Object { $_ })
        Remove-Item Env:RUSTFLAGS -ErrorAction SilentlyContinue
    }
    $env:CARGO_ENCODED_RUSTFLAGS = ($flags -join [char]0x1f)

    Push-Location $repoRoot
    try {
        cargo build --release --bin rust-synapse --bin rsyn-snapshot
        if ($LASTEXITCODE -ne 0) {
            throw "cargo build --release failed with exit code $LASTEXITCODE"
        }
    } finally {
        Pop-Location
    }
}

$mainExe = Join-Path $ReleaseDir 'rust-synapse.exe'
$snapExe = Join-Path $ReleaseDir 'rsyn-snapshot.exe'
$readme = Join-Path $repoRoot 'README.md'

foreach ($required in @($mainExe, $snapExe, $readme)) {
    if (-not (Test-Path $required)) {
        throw "Missing required artifact: $required"
    }
}

$verOutput = (& $mainExe --version).Trim()
if ($LASTEXITCODE -ne 0 -or $verOutput -notmatch '^rust-synapse\s+([0-9]+\.[0-9]+\.[0-9]+(?:-[0-9A-Za-z.-]+)?)$') {
    throw "Unexpected 'rust-synapse --version' output: '$verOutput'"
}
$version = $Matches[1]

New-Item -ItemType Directory -Path $OutDir -Force | Out-Null
$stage = Join-Path $OutDir "_stage_$version"
if (Test-Path $stage) {
    Remove-Item -LiteralPath $stage -Recurse -Force
}
New-Item -ItemType Directory -Path $stage -Force | Out-Null

Copy-Item -LiteralPath $mainExe -Destination (Join-Path $stage 'rust-synapse.exe')
Copy-Item -LiteralPath $snapExe -Destination (Join-Path $stage 'rsyn-snapshot.exe')
Copy-Item -LiteralPath $readme -Destination (Join-Path $stage 'README.md')

$zipName = "rust-synapse-$version-windows-x86_64.zip"
$zipPath = Join-Path $OutDir $zipName
if (Test-Path $zipPath) {
    Remove-Item -LiteralPath $zipPath -Force
}

Compress-Archive -Path (Join-Path $stage '*') -DestinationPath $zipPath -CompressionLevel Optimal
Remove-Item -LiteralPath $stage -Recurse -Force

$hash = (Get-FileHash -LiteralPath $zipPath -Algorithm SHA256).Hash.ToLowerInvariant()
$sumsPath = Join-Path $OutDir 'SHA256SUMS.txt'
Set-Content -LiteralPath $sumsPath -Value "$hash  $zipName" -Encoding Ascii

Write-Host "Packaged $zipPath ($hash)"
