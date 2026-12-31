# The gate of scripts/release.ps1: this very Mixtape was tried in Droplet Island as its extension and looked at (owner,
# 2026-12-30: a mandatory step before every release for the PC; how: .claude/skills/island-fit, «Droplet Island
# verification»). The island's tools/mixtape-try/try.ps1 leaves a mark per commit; commits after it that touch nothing of the
# engine or the interface do not need another trial.
#
# A version that changes only how the interface looks may go after the web check alone (owner, 2026-12-31):
#   node .claude/skills/island-fit/scripts/fit.mjs --out <dir> <scenes>     # on the clean version commit
#   pwsh scripts/island-check.ps1 -Web <dir>                                # after every picture was looked at
# It holds only while everything but the look is the same as in a commit that did pass a trial in the island.
param([string]$Web)

# What differs from a tried commit besides the look, one name per line; nothing: the web check is enough.
function Get-BeyondLook([string]$Root, [string]$From) {
    $names = git -C $Root -c core.quotepath=off diff --name-only --no-renames $From HEAD -- crates ui Cargo.toml Cargo.lock package.json pnpm-lock.yaml pnpm-workspace.yaml 2>$null
    if ($LASTEXITCODE) { return "commit $From is not here" }
    foreach ($name in $names) {
        if ($name -ceq 'crates/engine/package/notes.json') { continue }
        # lib/ipc talks to the engine and the island; its demo data and tests do not.
        if ($name -clike 'ui/src/*' -and ($name -cnotlike 'ui/src/lib/ipc/*' -or $name -cmatch '(\.test\.ts|/mock\.ts)$')) { continue }
        if ($name -cin 'Cargo.toml', 'Cargo.lock') {
            # Mixtape's own version number. A changed dependency has other lines too (its checksum).
            $lines = git -C $Root diff -U0 $From HEAD -- $name | Where-Object { $_ -match '^[+-]' -and $_ -notmatch '^(\+\+\+|---) ' }
            if (-not ($lines | Where-Object { $_ -notmatch '^[+-]version = "[^"]+"$' })) { continue }
        }
        $name
    }
}

function Get-IslandMarks([string]$Marks) {
    Get-ChildItem -Path (Join-Path $Marks '*\mark.json') -ErrorAction SilentlyContinue | Sort-Object LastWriteTime -Descending |
        ForEach-Object { Get-Content -LiteralPath $_ -Raw | ConvertFrom-Json }
}

# Throws unless some commit that passed the trial in the island differs from HEAD in its look only.
function Assert-LookOnly([string]$Root, [string]$Marks) {
    $why = 'no version passed a trial in the island yet'
    foreach ($mark in Get-IslandMarks $Marks) {
        if ($mark.by -eq 'web' -or -not $mark.ok -or -not $mark.looked) { continue }
        $beyond = @(Get-BeyondLook $Root $mark.commit)
        if (-not $beyond) { return }
        if ($why -like 'no version*') { $why = "since the trial of $($mark.version) more than the look changed: $(($beyond | Select-Object -First 5) -join ', ')" }
    }
    throw "The web check is not enough, $why. Try this version in the island (.claude/skills/island-fit, «Droplet Island verification»)"
}

function Save-WebCheck([string]$Root, [string]$Dir, [string]$Marks = "$env:LOCALAPPDATA\droplet-measure\mixtape-try") {
    $file = Join-Path $Dir 'fit.json'
    if (-not (Test-Path -LiteralPath $file)) { throw "no fit.json in ${Dir}: it is what fit.mjs --out leaves" }
    $fit = Get-Content -LiteralPath $file -Raw | ConvertFrom-Json
    $commit = "$(git -C $Root rev-parse HEAD)"
    if ($fit.commit -cne $commit -or -not $fit.clean) { throw 'the pictures are not of this commit: run fit.mjs again on the clean version commit' }
    if ($fit.found -or -not $fit.shots) { throw "the web check found $($fit.found) problem(s) in $($fit.shots) pictures" }
    if ('island' -cnotin $fit.views) { throw 'the pictures do not show the island (--views island,window)' }
    Assert-LookOnly $Root $Marks
    $version = (Get-Content (Join-Path $Root 'src-tauri\tauri.conf.json') -Raw | ConvertFrom-Json).version
    $to = Join-Path $Marks "$commit\mark.json"
    if (Test-Path -LiteralPath $to) { throw "$commit has a mark of its own already: $to" }
    $null = New-Item -ItemType Directory -Force (Split-Path $to)
    [ordered]@{ version = $version; commit = $commit; time = (Get-Date -Format o); by = 'web'; ok = $true; looked = $true; failed = @() } |
        ConvertTo-Json | Set-Content -LiteralPath $to
    "ok: Mixtape $version ($commit) may be released after the web check"
}

function Assert-IslandChecked([string]$Root, [string]$Version, [string]$Marks = "$env:LOCALAPPDATA\droplet-measure\mixtape-try") {
    $why = 'no trial of this version'
    foreach ($mark in Get-IslandMarks $Marks) {
        if ($mark.version -cne $Version) { continue }
        git -C $Root diff --quiet $mark.commit HEAD -- crates ui Cargo.toml Cargo.lock 2>$null
        if ($LASTEXITCODE) { $why = "the code changed after the trial of $($mark.commit)"; continue }
        if (-not $mark.ok) { $why = "the trial failed: $($mark.failed -join '; ')"; break }
        if (-not $mark.looked) { $why = 'its pictures were not looked at (try.ps1 -Looked)'; break }
        if ($mark.by -eq 'web') { Assert-LookOnly $Root $Marks }
        return
    }
    throw "Mixtape $Version is not checked in Droplet Island: $why. See .claude/skills/island-fit, «Droplet Island verification»"
}

if ($Web) {
    $ErrorActionPreference = 'Stop'
    Save-WebCheck (Split-Path $PSScriptRoot) $Web
}
