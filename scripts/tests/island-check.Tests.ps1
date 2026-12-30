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
}
