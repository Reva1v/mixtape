# The gate of scripts/release.ps1: this very Mixtape was tried in Droplet Island as its extension and looked at (owner,
# 2026-12-30: a mandatory step before every release for the PC; how: .claude/skills/island-fit, «Droplet Island
# verification»). The island's tools/mixtape-try/try.ps1 leaves a mark per commit; commits after it that touch nothing of the
# engine or the interface do not need another trial.
function Assert-IslandChecked([string]$Root, [string]$Version, [string]$Marks = "$env:LOCALAPPDATA\droplet-measure\mixtape-try") {
    $why = 'no trial of this version'
    foreach ($file in Get-ChildItem -Path (Join-Path $Marks '*\mark.json') -ErrorAction SilentlyContinue | Sort-Object LastWriteTime -Descending) {
        $mark = Get-Content -LiteralPath $file -Raw | ConvertFrom-Json
        if ($mark.version -cne $Version) { continue }
        git -C $Root diff --quiet $mark.commit HEAD -- crates ui Cargo.toml Cargo.lock 2>$null
        if ($LASTEXITCODE) { $why = "the code changed after the trial of $($mark.commit)"; continue }
        if (-not $mark.ok) { $why = "the trial failed: $($mark.failed -join '; ')"; break }
        if (-not $mark.looked) { $why = 'its pictures were not looked at (try.ps1 -Looked)'; break }
        return
    }
    throw "Mixtape $Version is not checked in Droplet Island: $why. See .claude/skills/island-fit, «Droplet Island verification»"
}
