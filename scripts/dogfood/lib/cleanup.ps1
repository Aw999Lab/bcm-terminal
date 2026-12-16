function Clear-DogfoodStaleArtifacts {
    param(
        [Parameter(Mandatory = $true)][string]$RunsRoot,
        [int]$TmpMaxAgeHours = 2,
        [int]$AiUserMaxAgeDays = 2,
        [string[]]$PreserveBinTags = @(),
        [string[]]$ExcludeRunDirs = @(),
        [switch]$PruneUnusedBins
    )

    if ([string]::IsNullOrWhiteSpace($RunsRoot) -or -not (Test-Path -LiteralPath $RunsRoot)) {
        return
    }

    $nowUtc = (Get-Date).ToUniversalTime()
    $tmpCutoffUtc = $nowUtc.AddHours(-1 * [Math]::Max(0, $TmpMaxAgeHours))
    $aiCutoffUtc = $nowUtc.AddDays(-1 * [Math]::Max(0, $AiUserMaxAgeDays))

    $tmpDir = Join-Path $RunsRoot "tmp"
    if (Test-Path -LiteralPath $tmpDir) {
        Get-ChildItem -LiteralPath $tmpDir -Force -ErrorAction SilentlyContinue | ForEach-Object {
            try {
                $isStaleTarget = ($_.PSIsContainer -and ($_.Name -like "portable-*" -or $_.Name -like "installer-*")) -or
                    (-not $_.PSIsContainer -and ($_.Name -like "ensure-*.log" -or $_.Name -like "smoke-*.log" -or $_.Name -like "install-*.lock"))
                if ($isStaleTarget -and $_.LastWriteTimeUtc -le $tmpCutoffUtc) {
                    Remove-Item -LiteralPath $_.FullName -Recurse -Force -ErrorAction SilentlyContinue
                }
            } catch {
                # Ignore transient lock on active temp item
            }
        }
    }

    $excludedSet = [System.Collections.Generic.HashSet[string]]::new([System.StringComparer]::OrdinalIgnoreCase)
    foreach ($ex in $ExcludeRunDirs) {
        if (-not [string]::IsNullOrWhiteSpace($ex)) {
            try {
                [void]$excludedSet.Add([System.IO.Path]::GetFullPath($ex).TrimEnd('\', '/'))
            } catch {
                [void]$excludedSet.Add($ex)
            }
        }
    }

    Get-ChildItem -LiteralPath $RunsRoot -Directory -ErrorAction SilentlyContinue |
        Where-Object { $_.Name -match '^\d{8}-\d{6}(?:-p\d+-[0-9a-f]+)?$' } |
        ForEach-Object {
            try {
                $norm = [System.IO.Path]::GetFullPath($_.FullName).TrimEnd('\', '/')
                if ($excludedSet.Contains($norm)) { return }
                if ($_.LastWriteTimeUtc -gt $tmpCutoffUtc) { return }
                $hasReport = Test-Path -LiteralPath (Join-Path $_.FullName "report.json")
                $hasSummary = Test-Path -LiteralPath (Join-Path $_.FullName "summary.md")
                if (-not $hasReport -and -not $hasSummary) {
                    Remove-Item -LiteralPath $_.FullName -Recurse -Force -ErrorAction SilentlyContinue
                }
            } catch {
                # Ignore transient failure during run dir cleanup
            }
        }

    $aiUserDir = Join-Path $RunsRoot "ai-user"
    if (Test-Path -LiteralPath $aiUserDir) {
        Get-ChildItem -LiteralPath $aiUserDir -Directory -ErrorAction SilentlyContinue |
            Where-Object { $_.Name -match '^\d{8}$' } |
            ForEach-Object {
                try {
                    if ($_.LastWriteTimeUtc -le $aiCutoffUtc) {
                        Remove-Item -LiteralPath $_.FullName -Recurse -Force -ErrorAction SilentlyContinue
                    }
                } catch {
                    # Ignore locked screenshot dir
                }
            }
    }

    if ($PruneUnusedBins) {
        $binDir = Join-Path $RunsRoot "bin"
        if (Test-Path -LiteralPath $binDir) {
            $keepSet = [System.Collections.Generic.HashSet[string]]::new([System.StringComparer]::OrdinalIgnoreCase)
            foreach ($tag in $PreserveBinTags) {
                if (-not [string]::IsNullOrWhiteSpace($tag)) {
                    [void]$keepSet.Add($tag.Trim())
                }
            }
            Get-ChildItem -LiteralPath $binDir -Directory -ErrorAction SilentlyContinue |
                Where-Object { $_.Name -match '^v\d+\.\d+\.\d+' } |
                ForEach-Object {
                    if ($keepSet.Contains($_.Name)) { return }
                    Remove-Item -LiteralPath $_.FullName -Recurse -Force -ErrorAction SilentlyContinue
                }
        }
    }
}
