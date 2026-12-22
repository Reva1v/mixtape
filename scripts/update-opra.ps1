# Rebuilds crates/headphones/data/opra.tsv, the bundled headphone profiles (OPRA, CC BY-SA 4.0).
# Run by hand, then commit the file; neither builds nor tests use the network.
#
#   -Source <file>  build from a local database_v1.jsonl instead of downloading
#   -Out <file>     write somewhere else (for trying the script)
#   -Force          accept a result with over 5 % fewer models or profiles than the old file
#
# The download is untrusted data: it stays in its own temporary folder and is only parsed.
param(
    [string]$Source,
    [string]$Out,
    [switch]$Force
)
$ErrorActionPreference = 'Stop'

# OPRA asks personal and open-source projects to use this mirror, not GitHub.
$Url = 'https://opra.roonlabs.net/database_v1.jsonl'
$root = Split-Path $PSScriptRoot
if (-not $Out) { $Out = Join-Path $root 'crates\headphones\data\opra.tsv' }
$Out = $ExecutionContext.SessionState.Path.GetUnresolvedProviderPathFromPSPath($Out)

# «# date, sha256, N models, M profiles»
function Get-Counts([string]$Path) {
    $head = Get-Content -LiteralPath $Path -TotalCount 1
    if ($head -notmatch ', (\d+) models, (\d+) profiles$') { throw "No counts in the header of $Path" }
    [pscustomobject]@{ Models = [int]$Matches[1]; Profiles = [int]$Matches[2] }
}

$work = Join-Path ([IO.Path]::GetTempPath()) ("mixtape-opra-" + [guid]::NewGuid().ToString('N'))
New-Item -ItemType Directory -Force $work | Out-Null
try {
    $in = Join-Path $work 'database_v1.jsonl'
    if ($Source) {
        Copy-Item -LiteralPath $Source -Destination $in
    }
    else {
        Write-Host "Downloading $Url..."
        Invoke-WebRequest $Url -OutFile $in
    }
    $date = Get-Date -Format 'yyyy-MM-dd'
    $sha = (Get-FileHash -Algorithm SHA256 -LiteralPath $in).Hash.ToLowerInvariant()

    $built = Join-Path $work 'opra.tsv'
    cargo run --quiet --manifest-path (Join-Path $root 'Cargo.toml') -p mixtape-headphones --example build_opra -- $in $built $date $sha
    if ($LASTEXITCODE -ne 0) { throw 'build_opra failed; nothing was changed' }

    $new = Get-Counts $built
    if (Test-Path -LiteralPath $Out) {
        $old = Get-Counts $Out
        Write-Host "Models: $($old.Models) -> $($new.Models), profiles: $($old.Profiles) -> $($new.Profiles)"
        $drop = $new.Models -lt $old.Models * 0.95 -or $new.Profiles -lt $old.Profiles * 0.95
        if ($drop -and -not $Force) {
            throw 'Over 5 % fewer models or profiles than before; the old file is kept (-Force to accept)'
        }
    }
    else {
        Write-Host "Models: $($new.Models), profiles: $($new.Profiles)"
    }
    New-Item -ItemType Directory -Force (Split-Path $Out) | Out-Null
    Move-Item -LiteralPath $built -Destination $Out -Force
    Write-Host "Wrote $Out ($([math]::Round((Get-Item -LiteralPath $Out).Length / 1MB, 2)) MB)"
}
finally {
    Remove-Item -LiteralPath $work -Recurse -Force -ErrorAction SilentlyContinue
}
