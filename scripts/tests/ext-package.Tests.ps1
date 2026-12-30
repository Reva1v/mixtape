# Pester 5. Temporary folders and a temporary repository only; nothing is built, fetched or published.
BeforeAll {
    . (Join-Path $PSScriptRoot '../ext-package.ps1')

    function Write-File([string]$Root, [string]$Path, [string]$Text) {
        $to = Join-Path $Root $Path
        New-Item -ItemType Directory -Force (Split-Path $to) | Out-Null
        Set-Content -LiteralPath $to -Value $Text -Encoding utf8NoBOM
    }

    function Invoke-TestGit([string]$Root) {
        git -C $Root -c user.name=t -c user.email=t@example.invalid -c core.autocrlf=false -c commit.gpgsign=false @args
        if ($LASTEXITCODE) { throw "git $args failed" }
    }

    # A repository with what the script reads, checked in.
    function New-Repo([string]$Root, $Notes, [string]$Notices) {
        New-Item -ItemType Directory -Force $Root | Out-Null
        Write-File $Root 'Cargo.toml' "[workspace]`n`n[workspace.package]`nversion = `"1.2.3`"`n"
        Write-File $Root '.gitignore' "src-tauri/binaries/`nbuilt/`n"
        Write-File $Root 'LICENSE' 'licence'
        if ($null -eq $Notes) { $Notes = @{ version = '1.2.3'; en = 'a'; uk = 'b'; ru = 'c' } }
        Write-File $Root 'crates/engine/package/notes.json' ($Notes | ConvertTo-Json)
        if (-not $Notices) { $Notices = "| yt-dlp (``yt-dlp.exe``) | 2000.01.01 | x |`n| Deno | 1.0.0 | y |`nPyInstaller build" }
        Write-File $Root 'THIRD-PARTY-NOTICES.md' $Notices
        $hashes = foreach ($name in 'yt-dlp', 'deno') {
            Write-File $Root "src-tauri/binaries/$name-x86_64-pc-windows-msvc.exe" $name
            (Get-FileHash (Join-Path $Root "src-tauri/binaries/$name-x86_64-pc-windows-msvc.exe")).Hash
        }
        Write-File $Root 'scripts/fetch-sidecars.ps1' "`$YtDlpVersion = '2000.01.01'`n`$YtDlpSha256 = '$($hashes[0])'`n`$DenoVersion = '1.0.0'`n`$DenoExeSha256 = '$($hashes[1])'`nthrow 'no network in tests'"
        Invoke-TestGit $Root init -q
        Invoke-TestGit $Root add -A
        Invoke-TestGit $Root ('com' + 'mit') -q -m 'test tree'
    }

    # A stub build: an engine and an interface under the ignored built/.
    function New-Seams([hashtable]$Ui = @{ 'index.html' = '<html>'; 'assets/a.js' = 'let a' }) {
        $write = ${function:Write-File}
        @{
            Build = {
                param($root)
                & $write $root 'built/engine.exe' 'engine'
                foreach ($f in $Ui.Keys) { & $write $root "built/ui/$f" $Ui[$f] }
                @{ engine = Join-Path $root 'built/engine.exe'; ui = Join-Path $root 'built/ui' }
            }.GetNewClosure()
            Probe = { param($exe) [pscustomobject]@{ version = '1.2.3'; protocol = @{ min = 1; max = 1 } } }
        }
    }
}

Describe 'ext-package' {
    BeforeEach {
        $script:root = Join-Path $TestDrive ([guid]::NewGuid().ToString('N'))
        $script:dest = "$script:root-out"
    }

    It 'lays out the package and describes it' {
        New-Repo $root
        Invoke-Package $root $dest (New-Seams)
        $m = Get-Content "$dest.json" -Raw | ConvertFrom-Json
        $m.id | Should -Be 'mixtape'
        $m.version | Should -Be '1.2.3'
        $m.entry | Should -Be 'mixtape-engine.exe'
        @($m.files.path | Sort-Object) | Should -Be @('deno.exe', 'LICENSE', 'mixtape-engine.exe', 'THIRD-PARTY-NOTICES.md', 'ui/assets/a.js', 'ui/index.html', 'yt-dlp.exe' | Sort-Object)
        $m.commits.mixtape | Should -Be (git -C $root rev-parse HEAD)
        $m.protocol.min | Should -Be 1
        $m.notes.uk | Should -Be 'b'
    }

    It 'refuses notes of another version' {
        New-Repo $root @{ version = '1.2.2'; en = 'a'; uk = 'b'; ru = 'c' }
        { Invoke-Package $root $dest (New-Seams) } | Should -Throw '*is for version ''1.2.2''*'
        Test-Path $dest | Should -BeFalse
    }

    It 'refuses an empty language' {
        New-Repo $root @{ version = '1.2.3'; en = 'a'; uk = ' '; ru = 'c' }
        { Invoke-Package $root $dest (New-Seams) } | Should -Throw '*''uk'' note is empty*'
    }

    It 'refuses notices without a tool''s line: <why>' -ForEach @(
        @{ text = "| Deno | 1.0.0 | y |`nPyInstaller"; why = '*no line for yt-dlp*' }
        @{ text = "| yt-dlp | 2000.01.01 | x |`nPyInstaller"; why = '*no line for Deno*' }
        @{ text = "| yt-dlp | 1999.01.01 | x |`n| Deno | 1.0.0 | y |`nPyInstaller"; why = '*no line for yt-dlp*' }
        @{ text = "| yt-dlp | 2000.01.01 | x |`n| Deno | 1.0.0 | y |"; why = '*PyInstaller*' }
    ) {
        New-Repo $root $null $text
        { Invoke-Package $root $dest (New-Seams) } | Should -Throw $why
    }

    It 'refuses a source map in the interface, and leaves nothing: <why>' -ForEach @(
        @{ ui = @{ 'index.html' = 'x'; 'assets/a.js.map' = '{}' }; why = '*a source map: ui/assets/a.js.map*' }
        @{ ui = @{ 'index.html' = 'x'; 'assets/a.js' = "let a`n//# sourceMappingURL=data:x" }; why = '*named in ui/assets/a.js*' }
    ) {
        New-Repo $root
        { Invoke-Package $root $dest (New-Seams $ui) } | Should -Throw $why
        Test-Path $dest | Should -BeFalse
        Test-Path "$dest.json" | Should -BeFalse
    }

    It 'takes 500 files and refuses 501' {
        New-Repo $root
        # Six files are not the interface's own besides index.html.
        $ui = @{ 'index.html' = 'x' }
        foreach ($i in 1..494) { $ui["a/$i.txt"] = 'x' }
        Invoke-Package $root $dest (New-Seams $ui)
        @((Get-Content "$dest.json" -Raw | ConvertFrom-Json).files).Count | Should -Be 500
        $ui['a/495.txt'] = 'x'
        Remove-Item (Join-Path $root 'built') -Recurse -Force
        { Invoke-Package $root "$dest-2" (New-Seams $ui) } | Should -Throw '*501 files, more than 500*'
    }

    It 'refuses a dirty tree and a tool that is not the pinned one' {
        New-Repo $root
        Write-File $root 'new.txt' 'x'
        { Invoke-Package $root $dest (New-Seams) } | Should -Throw '*uncommitted*'
        Remove-Item (Join-Path $root 'new.txt')
        Write-File $root 'src-tauri/binaries/deno-x86_64-pc-windows-msvc.exe' 'other'
        { Invoke-Package $root $dest (New-Seams) } | Should -Throw '*fetch-sidecars.ps1 failed*'
    }

    It 'gives a build worktree the keys of the main checkout, and only those' {
        New-Repo $root
        Write-File $root '.git/info/exclude' ".secrets/`n"
        foreach ($name in 'lastfm.json', 'discord.json', 'tauri-updater.key', 'cookies.txt') { Write-File $root ".secrets/$name" $name }
        $tree = "$root-tree"
        Invoke-TestGit $root worktree add -q --detach $tree
        Copy-BuildKeys $tree
        (Get-ChildItem (Join-Path $tree '.secrets')).Name | Sort-Object | Should -Be @('discord.json', 'lastfm.json')
        Get-CleanCommit $tree | Should -Match '^[0-9a-f]{40}$'
        { Copy-BuildKeys $root } | Should -Not -Throw
    }

    It 'refuses to build without a key' {
        New-Repo $root
        Write-File $root '.git/info/exclude' ".secrets/`n"
        Write-File $root '.secrets/lastfm.json' 'x'
        { Copy-BuildKeys $root } | Should -Throw '*discord.json is missing*'
    }

    It 'keeps the folders of this machine out of the engine' {
        $flags = (Get-RemapFlags 'D:\with space\mixtape\' 'C:\Users\me\.cargo' 'C:\Users\me\.rustup') -split [char]0x1f
        $flags | Should -Be @(
            '--remap-path-prefix=C:\Users\me\.cargo=cargo',
            '--remap-path-prefix=C:\Users\me\.rustup=rustup',
            '--remap-path-prefix=D:\with space\mixtape=mixtape')
    }

    It 'reads this repository''s own version, notes and notices' {
        $here = Join-Path $PSScriptRoot '../..'
        $version = Get-WorkspaceVersion $here
        (Read-Notes $here $version).en | Should -Not -BeNullOrEmpty
        { Assert-Notices $here } | Should -Not -Throw
    }
}
