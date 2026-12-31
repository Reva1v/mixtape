BeforeAll {
    . "$PSScriptRoot/../island-check.ps1"
    function Save([string]$File, [string]$Text) {
        Set-Content -LiteralPath (Join-Path $repo $File) $Text
        git -C $repo add -A
        git -C $repo commit -q -m $File
        "$(git -C $repo rev-parse HEAD)"
    }
    function Set-Mark([string]$Commit, $More = @{}) {
        $null = New-Item -ItemType Directory -Force (Join-Path $marks $Commit)
        $mark = @{ version = '1.2.3'; commit = $Commit; ok = $true; looked = $true; failed = @() }
        foreach ($k in $More.Keys) { $mark[$k] = $More[$k] }
        $mark | ConvertTo-Json | Set-Content (Join-Path $marks "$Commit\mark.json")
    }
}

Describe 'Assert-IslandChecked' {
    BeforeEach {
        $script:repo = Join-Path $TestDrive ([guid]::NewGuid())
        $script:marks = "$repo-marks"
        $null = New-Item -ItemType Directory (Join-Path $repo 'crates')
        git -C $repo init -q
        git -C $repo config user.name tester
        git -C $repo config user.email tester@example.com
        git -C $repo config commit.gpgsign false
        $script:commit = Save 'crates/a.rs' 'one'
    }

    It 'lets the tried and seen commit go, also after a commit of papers' {
        Set-Mark $commit
        { Assert-IslandChecked $repo '1.2.3' $marks } | Should -Not -Throw
        $null = Save 'README.md' 'x'
        { Assert-IslandChecked $repo '1.2.3' $marks } | Should -Not -Throw
    }

    It 'refuses without a trial, and one of another version' {
        { Assert-IslandChecked $repo '1.2.3' $marks } | Should -Throw '*no trial*'
        Set-Mark $commit
        { Assert-IslandChecked $repo '1.2.4' $marks } | Should -Throw '*no trial*'
    }

    It 'refuses a failed trial and pictures nobody saw' {
        Set-Mark $commit @{ ok = $false; failed = @('engine ready: failed') }
        { Assert-IslandChecked $repo '1.2.3' $marks } | Should -Throw '*engine ready*'
        Set-Mark $commit @{ looked = $false }
        { Assert-IslandChecked $repo '1.2.3' $marks } | Should -Throw '*not looked at*'
    }

    It 'refuses code newer than the trial' {
        Set-Mark $commit
        $null = Save 'crates/a.rs' 'two'
        { Assert-IslandChecked $repo '1.2.3' $marks } | Should -Throw '*changed after*'
    }

    Context 'the web check' {
        BeforeEach {
            foreach ($d in 'ui/src/lib/ipc', 'src-tauri', 'crates/engine/package') { $null = New-Item -ItemType Directory -Force (Join-Path $repo $d) }
            $null = Save 'Cargo.toml' "[workspace.package]`nversion = `"1.2.2`"`nserde = `"1`""
            $null = Save 'src-tauri/tauri.conf.json' '{ "version": "1.2.3" }'
            $script:tried = Save 'ui/src/App.svelte' 'one'
            Set-Mark $tried @{ version = '1.2.2' }
            $script:shots = "$repo-fit"
            $null = New-Item -ItemType Directory $shots
            function Set-Fit($More = @{}) {
                $fit = @{ commit = "$(git -C $repo rev-parse HEAD)"; clean = $true; found = 0; shots = 4; views = @('island', 'window') }
                foreach ($k in $More.Keys) { $fit[$k] = $More[$k] }
                $fit | ConvertTo-Json | Set-Content (Join-Path $shots 'fit.json')
            }
        }

        It 'is enough for a new look with a new version number' {
            $null = Save 'ui/src/App.svelte' 'two'
            $null = Save 'ui/src/lib/ipc/mock.ts' 'demo'
            $null = Save 'crates/engine/package/notes.json' '{}'
            $null = Save 'Cargo.toml' "[workspace.package]`nversion = `"1.2.3`"`nserde = `"1`""
            Set-Fit
            { Assert-IslandChecked $repo '1.2.3' $marks } | Should -Throw '*no trial*'
            Save-WebCheck $repo $shots $marks | Should -BeLike 'ok: Mixtape 1.2.3*'
            { Assert-IslandChecked $repo '1.2.3' $marks } | Should -Not -Throw
            $null = Save 'ui/src/App.svelte' 'three'
            { Assert-IslandChecked $repo '1.2.3' $marks } | Should -Throw '*changed after*'
        }

        It 'is refused once <file> changed' -ForEach @(
            @{ file = 'crates/a.rs'; text = 'two' }
            @{ file = 'Cargo.toml'; text = "[workspace.package]`nversion = `"1.2.3`"`nserde = `"2`"" }
            @{ file = 'ui/src/lib/ipc/embed.ts'; text = 'x' }
            @{ file = 'ui/package.json'; text = '{}' }
            @{ file = 'pnpm-lock.yaml'; text = 'x' }
        ) {
            $null = Save $file $text
            Set-Fit
            { Save-WebCheck $repo $shots $marks } | Should -Throw "*not enough*$file*"
            # Nor does a mark written by hand pass the gate.
            Set-Mark "$(git -C $repo rev-parse HEAD)" @{ by = 'web' }
            { Assert-IslandChecked $repo '1.2.3' $marks } | Should -Throw '*not enough*'
        }

        It 'does not lean on another web check, a failed trial or an unseen one' -ForEach @(
            @{ more = @{ by = 'web' } }, @{ more = @{ ok = $false } }, @{ more = @{ looked = $false } }
        ) {
            Set-Mark $tried (@{ version = '1.2.2' } + $more)
            $null = Save 'ui/src/App.svelte' 'two'
            Set-Fit
            { Save-WebCheck $repo $shots $marks } | Should -Throw '*not enough*'
        }

        It 'wants clean pictures of this very commit, the island among them' {
            $null = Save 'ui/src/App.svelte' 'two'
            { Save-WebCheck $repo $shots $marks } | Should -Throw '*no fit.json*'
            foreach ($bad in @{ commit = $tried }, @{ clean = $false }) {
                Set-Fit $bad
                { Save-WebCheck $repo $shots $marks } | Should -Throw '*not of this commit*'
            }
            foreach ($bad in @{ found = 1 }, @{ shots = 0 }) {
                Set-Fit $bad
                { Save-WebCheck $repo $shots $marks } | Should -Throw '*found*'
            }
            Set-Fit @{ views = @('window') }
            { Save-WebCheck $repo $shots $marks } | Should -Throw '*do not show the island*'
        }
    }
}
