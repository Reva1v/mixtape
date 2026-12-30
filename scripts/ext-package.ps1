# Lays out Mixtape's engine as the `mixtape` extension of Droplet Island (the island's specs/054,
# contracts/package.md §1-2): the engine, yt-dlp, deno, the interface and the licences.
#
#   pwsh -File scripts/ext-package.ps1 -Out <folder>    # build, lay out, probe, describe in <folder>.json
#
# Builds the committed tree into target\ext. Publishes nothing: the island's scripts/ext-release.ps1
# runs this, then zips, signs and releases. Dot-sourced (the tests) it only defines functions.
param([string]$Out)

$ErrorActionPreference = 'Stop'

$script:Entry = 'mixtape-engine.exe'
$script:MaxFiles = 500
$script:MaxBytes = 1GB
$script:Languages = 'en', 'uk', 'ru'
$script:Triple = 'x86_64-pc-windows-msvc'

function Get-WorkspaceVersion([string]$Root) {
    $toml = Get-Content -LiteralPath (Join-Path $Root 'Cargo.toml') -Raw
    if ($toml -notmatch '(?ms)^\[workspace\.package\]\s*$[^\[]*?^version\s*=\s*"([^"]+)"') { throw 'Cargo.toml has no [workspace.package] version' }
    $Matches[1]
}

# The notes of this very version, in every language: forgotten ones stop the build.
function Read-Notes([string]$Root, [string]$Version) {
    $file = 'crates/engine/package/notes.json'
    $notes = Get-Content -LiteralPath (Join-Path $Root $file) -Raw -Encoding utf8 | ConvertFrom-Json
    if ($notes.version -cne $Version) { throw "$file is for version '$($notes.version)', the build is $Version" }
    foreach ($lang in $script:Languages) {
        if ([string]::IsNullOrWhiteSpace($notes.$lang)) { throw "${file}: the '$lang' note is empty" }
    }
    [ordered]@{ en = $notes.en; uk = $notes.uk; ru = $notes.ru }
}

# The value of `$Name = '...'` in scripts/fetch-sidecars.ps1.
function Get-Pin([string]$Root, [string]$Name) {
    $text = Get-Content -LiteralPath (Join-Path $Root 'scripts/fetch-sidecars.ps1') -Raw
    if ($text -notmatch "(?m)^\s*\`$$Name\s*=\s*'([^']+)'") { throw "scripts/fetch-sidecars.ps1 pins no $Name" }
    $Matches[1]
}

# The two tools are other people's programs: the package names them, at the pinned versions.
function Assert-Notices([string]$Root) {
    $text = Get-Content -LiteralPath (Join-Path $Root 'THIRD-PARTY-NOTICES.md') -Raw -Encoding utf8
    foreach ($tool in @{ row = 'yt-dlp'; pin = 'YtDlpVersion' }, @{ row = 'Deno'; pin = 'DenoVersion' }) {
        $version = Get-Pin $Root $tool.pin
        if ($text -notmatch "(?m)^\|\s*$($tool.row)\b[^|]*\|\s*$([regex]::Escape($version))\s*\|") {
            throw "THIRD-PARTY-NOTICES.md has no line for $($tool.row) $version"
        }
    }
    if ($text -notmatch 'PyInstaller') { throw 'THIRD-PARTY-NOTICES.md does not name the parts of yt-dlp''s PyInstaller build' }
}

# The tools of src-tauri/binaries with their pinned SHA-256; fetched when they are not there.
function Get-Tools([string]$Root) {
    $wanted = @{ name = 'yt-dlp'; pin = 'YtDlpSha256' }, @{ name = 'deno'; pin = 'DenoExeSha256' } | ForEach-Object {
        @{ file = "$($_.name).exe"; path = Join-Path $Root "src-tauri/binaries/$($_.name)-$($script:Triple).exe"; sha = Get-Pin $Root $_.pin }
    }
    $good = { param($t) (Test-Path -LiteralPath $t.path) -and (Get-FileHash -LiteralPath $t.path -Algorithm SHA256).Hash -eq $t.sha }
    if ($wanted | Where-Object { -not (& $good $_) }) {
        pwsh -NoProfile -File (Join-Path $Root 'scripts/fetch-sidecars.ps1') | Out-Host
        if ($LASTEXITCODE) { throw 'scripts/fetch-sidecars.ps1 failed' }
    }
    foreach ($t in $wanted) {
        if (-not (& $good $t)) { throw "$($t.path) is missing or not the pinned one" }
        $t
    }
}

function Get-RelativeFiles([string]$Dir) {
    $full = (Get-Item -LiteralPath $Dir).FullName
    Get-ChildItem -LiteralPath $full -Recurse -File -Force | ForEach-Object { [IO.Path]::GetRelativePath($full, $_.FullName) -replace '\\', '/' }
}

# What is wrong with a laid-out package (the island's 052 install §2, contracts/package.md §1); nothing = fine.
function Test-Package([string]$Dir) {
    $files = @(Get-RelativeFiles $Dir)
    if ($files.Count -gt $script:MaxFiles) { "$($files.Count) files, more than $($script:MaxFiles)" }
    foreach ($f in $script:Entry, 'yt-dlp.exe', 'deno.exe', 'ui/index.html', 'LICENSE', 'THIRD-PARTY-NOTICES.md') {
        if ($files -cnotcontains $f) { "missing: $f" }
    }
    $size = 0
    foreach ($f in $files) {
        $path = Join-Path $Dir $f
        $size += (Get-Item -LiteralPath $path -Force).Length
        $bad = $f.Length -gt 180 -or $f -match '[\\:]|[\x00-\x1f\x7f]'
        foreach ($part in $f.Split('/')) {
            if ($part.EndsWith('.') -or $part.EndsWith(' ') -or $part.Split('.')[0].TrimEnd() -match '^(CON|PRN|AUX|NUL|COM[0-9]|LPT[0-9])$') { $bad = $true }
        }
        if ($bad) { "bad file path: $f" }
        if ($f -like '*.map') { "a source map: $f" }
        elseif ($f -match '^ui/.*\.(js|css)$' -and (Select-String -LiteralPath $path -Pattern '[#@] sourceMappingURL=' -Quiet)) { "a source map is named in $f" }
    }
    if ($size -gt $script:MaxBytes) { "larger than 1 GiB: $size bytes" }
}

function Get-CleanCommit([string]$Root) {
    $dirty = @(git -C $Root status --porcelain)
    if ($LASTEXITCODE) { throw "git status failed in $Root" }
    if ($dirty.Count) { throw "uncommitted changes, commit them first: $($dirty -join '; ')" }
    "$(git -C $Root rev-parse HEAD)".Trim()
}

# The package is public: the folders of the machine that builds it (the user's name is in them) stay
# out of the engine's panic texts. In the form of CARGO_ENCODED_RUSTFLAGS.
function Get-RemapFlags([string]$Root, [string]$CargoHome, [string]$RustupHome) {
    $names = [ordered]@{ $CargoHome = 'cargo'; $RustupHome = 'rustup'; $Root = 'mixtape' }
    @($names.Keys | ForEach-Object { "--remap-path-prefix=$([IO.Path]::GetFullPath($_).TrimEnd('\'))=$($names[$_])" }) -join [char]0x1f
}

# The keys crates/session/build.rs compiles in (Last.fm, Discord) lie in the gitignored .secrets of the main checkout only.
# A build worktree gets them from there; without them the package would silently hide those features (0.17.2 did).
function Copy-BuildKeys([string]$Root) {
    $common = "$(git -C $Root rev-parse --path-format=absolute --git-common-dir)".Trim()
    if ($LASTEXITCODE -or -not $common) { throw "no git repository in $Root" }
    $from = Join-Path (Split-Path $common) '.secrets'
    $to = Join-Path $Root '.secrets'
    foreach ($key in @{ name = 'lastfm.json'; must = $true }, @{ name = 'discord.json'; must = $true }, @{ name = 'google-oauth.json'; must = $false }) {
        $source = Join-Path $from $key.name
        $dest = Join-Path $to $key.name
        if (-not (Test-Path -LiteralPath $source)) {
            if ($key.must) { throw "$source is missing: the package would come without that feature" }
            continue
        }
        if ([IO.Path]::GetFullPath($source) -eq [IO.Path]::GetFullPath($dest)) { continue }
        New-Item -ItemType Directory -Force $to | Out-Null
        Copy-Item -LiteralPath $source -Destination $dest -Force
    }
}

# The interface and the engine; returns @{ engine; ui }.
function Invoke-Build([string]$Root) {
    Copy-BuildKeys $Root
    pnpm -C (Join-Path $Root 'ui') install --frozen-lockfile | Out-Host
    if ($LASTEXITCODE) { throw 'pnpm install failed' }
    pnpm -C (Join-Path $Root 'ui') build | Out-Host
    if ($LASTEXITCODE) { throw 'the interface (pnpm -C ui build) did not build' }
    $target = Join-Path $Root 'target/ext'
    $cargoHome = $env:CARGO_HOME ?? (Join-Path $env:USERPROFILE '.cargo')
    $rustupHome = $env:RUSTUP_HOME ?? (Join-Path $env:USERPROFILE '.rustup')
    $env:CARGO_ENCODED_RUSTFLAGS = Get-RemapFlags $Root $cargoHome $rustupHome
    cargo build --release --locked --manifest-path (Join-Path $Root 'Cargo.toml') -p mixtape-engine --features tauri/custom-protocol --target-dir $target | Out-Host
    if ($LASTEXITCODE) { throw 'mixtape-engine did not build' }
    @{ engine = Join-Path $target "release/$($script:Entry)"; ui = Join-Path $Root 'ui/dist' }
}

# `--probe` as the island runs it: no window, 10 s; returns what it said.
function Invoke-Probe([string]$Exe) {
    $info = [Diagnostics.ProcessStartInfo]::new($Exe, '--probe')
    $info.UseShellExecute = $false
    $info.CreateNoWindow = $true
    $info.RedirectStandardOutput = $true
    $p = [Diagnostics.Process]::Start($info)
    try {
        $text = $p.StandardOutput.ReadToEndAsync()
        if (-not $p.WaitForExit(10000)) { throw '--probe did not finish in 10 s' }
        if ($p.ExitCode) { throw "--probe exited with $($p.ExitCode)" }
        $text.GetAwaiter().GetResult() | ConvertFrom-Json
    } finally {
        if (-not $p.HasExited) { $p.Kill() }
        $p.Dispose()
    }
}

# The whole package into $Out (absent or empty). $Seams: Build(root), Probe(exe).
function Invoke-Package([string]$Root, [string]$Out, $Seams) {
    $Out = $Out.TrimEnd('\', '/')
    if (Test-Path -LiteralPath $Out) {
        if (-not (Test-Path -LiteralPath $Out -PathType Container) -or (Get-ChildItem -LiteralPath $Out -Force)) { throw "-Out must be absent or an empty folder: $Out" }
    }
    # 1. Nothing is built before all of this holds.
    $commit = Get-CleanCommit $Root
    $version = Get-WorkspaceVersion $Root
    $notes = Read-Notes $Root $version
    Assert-Notices $Root
    $tools = @(Get-Tools $Root)
    # 2. The build, of exactly the commit.
    $built = & $Seams.Build $Root
    if ((Get-CleanCommit $Root) -cne $commit) { throw 'the tree moved during the build' }

    $made = -not (Test-Path -LiteralPath $Out)
    $ok = $false
    try {
        # 3. The layout.
        New-Item -ItemType Directory -Force $Out | Out-Null
        Copy-Item -LiteralPath $built.engine -Destination (Join-Path $Out $script:Entry)
        foreach ($t in $tools) { Copy-Item -LiteralPath $t.path -Destination (Join-Path $Out $t.file) }
        Copy-Item -LiteralPath $built.ui -Destination (Join-Path $Out 'ui') -Recurse
        foreach ($f in 'LICENSE', 'THIRD-PARTY-NOTICES.md') { Copy-Item -LiteralPath (Join-Path $Root $f) -Destination (Join-Path $Out $f) }
        $bad = @(Test-Package $Out)
        if ($bad.Count) { throw "the package: $($bad -join '; ')" }
        # 4. The engine says what it is.
        $said = & $Seams.Probe (Join-Path $Out $script:Entry)
        if ($said.version -cne $version) { throw "--probe says version $($said.version), Cargo.toml says $version" }
        if (-not $said.protocol.min -or -not $said.protocol.max) { throw '--probe names no protocol' }
        # 5. Beside the folder.
        $files = @(Get-RelativeFiles $Out | Sort-Object)
        [ordered]@{
            id       = 'mixtape'
            version  = $version
            protocol = [ordered]@{ min = $said.protocol.min; max = $said.protocol.max }
            entry    = $script:Entry
            files    = @($files | ForEach-Object { [ordered]@{ path = $_ } })
            commits  = [ordered]@{ mixtape = $commit }
            notes    = $notes
        } | ConvertTo-Json -Depth 4 | Set-Content -LiteralPath "$Out.json" -Encoding utf8NoBOM
        $ok = $true
        Write-Host "mixtape $version in ${Out}: $($files.Count) files, described in $Out.json"
    } finally {
        if (-not $ok -and (Test-Path -LiteralPath $Out)) {
            # Only what this run made: the folder itself, or what it put into an empty one.
            if ($made) { Remove-Item -LiteralPath $Out -Recurse -Force }
            else { Get-ChildItem -LiteralPath $Out -Force | Remove-Item -Recurse -Force }
        }
    }
}

if ($MyInvocation.InvocationName -ne '.') {
    if (-not $Out) { throw 'say where to: -Out <folder>' }
    Invoke-Package (Split-Path $PSScriptRoot) $ExecutionContext.SessionState.Path.GetUnresolvedProviderPathFromPSPath($Out) @{
        Build = { param($root) Invoke-Build $root }
        Probe = { param($exe) Invoke-Probe $exe }
    }
}
