param(
    [switch]$Fast,
    [switch]$SkipRust,
    [switch]$Full
)

$ErrorActionPreference = "Stop"
$isWinHost = ($PSVersionTable.PSVersion.Major -lt 6) -or [bool]$IsWindows
$hadPath = Test-Path Env:PATH
$prevPath = $env:PATH
$cargoHomeDir = if (-not [string]::IsNullOrWhiteSpace($env:CARGO_HOME)) {
    $env:CARGO_HOME
} else {
    $homeRoot = if ($isWinHost) { $env:USERPROFILE } else { $env:HOME }
    if (-not [string]::IsNullOrWhiteSpace($homeRoot)) { Join-Path $homeRoot ".cargo" } else { $null }
}
if ($cargoHomeDir) {
    $cargoBinDir = Join-Path $cargoHomeDir "bin"
    if (Test-Path -LiteralPath $cargoBinDir) {
        $env:PATH = "$cargoBinDir$([System.IO.Path]::PathSeparator)$env:PATH"
    }
}

$RepoRoot = Split-Path -Parent $PSScriptRoot
$hadCargoTargetDir = Test-Path Env:CARGO_TARGET_DIR
$prevCargoTargetDir = $env:CARGO_TARGET_DIR
$hadSccacheBaseDirs = Test-Path Env:SCCACHE_BASEDIRS
$prevSccacheBaseDirs = $env:SCCACHE_BASEDIRS
$hadCargoIncremental = Test-Path Env:CARGO_INCREMENTAL
$prevCargoIncremental = $env:CARGO_INCREMENTAL
$hadCargoBuildJobs = Test-Path Env:CARGO_BUILD_JOBS
$prevCargoBuildJobs = $env:CARGO_BUILD_JOBS
$hadVitestMaxWorkers = Test-Path Env:BCM_VITEST_MAX_WORKERS
$prevVitestMaxWorkers = $env:BCM_VITEST_MAX_WORKERS
$bgThrottle = ($env:BCM_BG_THROTTLE -eq "1") -or ($RepoRoot -match '[\\/]\.worktrees[\\/]')
Push-Location $RepoRoot
try {
    # Auto-reuse parent repo's src-tauri\target when running inside a git worktree
    . (Join-Path (Join-Path $PSScriptRoot "lib") "check-env.ps1")
    $sharedTarget = Resolve-SharedCargoTargetDir -RepoRoot $RepoRoot -CurrentTargetDir $env:CARGO_TARGET_DIR
    if ($sharedTarget) {
        $env:CARGO_TARGET_DIR = $sharedTarget
        Write-Host ("==> [cache] Auto-reusing shared CARGO_TARGET_DIR: {0}" -f $sharedTarget) -ForegroundColor Cyan
    }
    $sccacheBase = Resolve-SccacheBaseDirs -RepoRoot $RepoRoot -CurrentBaseDirs $env:SCCACHE_BASEDIRS
    if ($sccacheBase) {
        $env:SCCACHE_BASEDIRS = $sccacheBase
    } elseif ([string]::IsNullOrWhiteSpace($env:SCCACHE_BASEDIRS)) {
        $resolvedRepoObj = Resolve-Path -LiteralPath $RepoRoot -ErrorAction SilentlyContinue | Select-Object -First 1
        $normalizedRepoRoot = if ($resolvedRepoObj) {
            ConvertTo-NormalizedDirPath -PathValue $resolvedRepoObj.Path
        } else {
            ConvertTo-NormalizedDirPath -PathValue $RepoRoot
        }
        if ($normalizedRepoRoot) {
            $env:SCCACHE_BASEDIRS = $normalizedRepoRoot
        }
    }
    if ([string]::IsNullOrWhiteSpace($env:CARGO_INCREMENTAL) -and (Test-SccacheEnabled -RepoRoot $RepoRoot -CargoHomeDir $cargoHomeDir)) {
        $env:CARGO_INCREMENTAL = "0"
    }
    $concurrency = Resolve-CheckConcurrencyLimits -BgThrottle:$bgThrottle
    if (-not $hadCargoBuildJobs) {
        $env:CARGO_BUILD_JOBS = [string]$concurrency.CargoBuildJobs
    }
    if (-not $hadVitestMaxWorkers) {
        $env:BCM_VITEST_MAX_WORKERS = [string]$concurrency.VitestMaxWorkers
    }

    $rustScopeArgs = @("--workspace")
    if ($Fast -and -not $Full) {
        $changedFiles = [System.Collections.Generic.HashSet[string]]::new([System.StringComparer]::OrdinalIgnoreCase)
        $prevEap = $ErrorActionPreference
        $ErrorActionPreference = "Continue"
        try {
            $diffRaw = @(& git diff --name-only origin/main...HEAD 2>$null)
            if ($LASTEXITCODE -eq 0) {
                foreach ($f in $diffRaw) {
                    if (-not [string]::IsNullOrWhiteSpace($f)) { [void]$changedFiles.Add($f.Trim()) }
                }
            } else {
                Write-Warning "[-Fast] git diff origin/main...HEAD unavailable (exit=$LASTEXITCODE); falling back if status is empty."
            }
            $porcelainRaw = @(& git status --porcelain 2>$null)
            if ($LASTEXITCODE -eq 0) {
                foreach ($line in $porcelainRaw) {
                    if ($line.Length -ge 4) {
                        $p = $line.Substring(3).Trim()
                        if ($p -match ' -> (.+)$') { $p = $matches[1].Trim() }
                        if ($p) { [void]$changedFiles.Add($p.Replace('\', '/')) }
                    }
                }
            }
        } finally {
            $ErrorActionPreference = $prevEap
            $global:LASTEXITCODE = 0
        }

        if ($changedFiles.Count -gt 0) {
            $touchesRust = $false
            foreach ($cf in $changedFiles) {
                if ($cf -match '^src-tauri/') {
                    $touchesRust = $true
                    break
                }
            }
            if (-not $touchesRust) {
                $SkipRust = $true
                Write-Host "==> [-Fast] No src-tauri/ changes detected; skipping redundant Rust test/clippy." -ForegroundColor Yellow
            } else {
                $crateSet = [System.Collections.Generic.HashSet[string]]::new([System.StringComparer]::OrdinalIgnoreCase)
                $onlyCrateFiles = $true
                foreach ($cf in $changedFiles) {
                    if ($cf -match '^src-tauri/crates/([^/]+)/') {
                        [void]$crateSet.Add($matches[1])
                    } elseif ($cf -match '^src-tauri/') {
                        $onlyCrateFiles = $false
                        break
                    }
                }
                if ($onlyCrateFiles -and $crateSet.Count -gt 0) {
                    $affectedCrates = @(Resolve-RustAffectedCrates -RepoRoot $RepoRoot -ChangedCrates @($crateSet))
                    $allWorkspaceCrates = @(Get-ChildItem -LiteralPath (Join-Path (Join-Path $RepoRoot "src-tauri") "crates") -Directory -ErrorAction SilentlyContinue | Select-Object -ExpandProperty Name)
                    if ($affectedCrates.Count -gt 0 -and ($allWorkspaceCrates.Count -eq 0 -or $affectedCrates.Count -lt $allWorkspaceCrates.Count)) {
                        $rustScopeArgs = @()
                        foreach ($cr in $affectedCrates) {
                            $rustScopeArgs += @("-p", $cr)
                        }
                        Write-Host ("==> [-Fast] Transitive crate-scoped Rust checks: {0}" -f ($affectedCrates -join ', ')) -ForegroundColor Cyan
                    }
                }
            }
        }
    }

    $pkgJsonPath = Join-Path $RepoRoot "package.json"
    $hasBuildVite = $false
    if (Test-Path -LiteralPath $pkgJsonPath) {
        try {
            $pkgMeta = Get-Content -LiteralPath $pkgJsonPath -Raw -Encoding UTF8 | ConvertFrom-Json
            if ($pkgMeta.scripts -and ($pkgMeta.scripts.PSObject.Properties.Name -contains "build:vite")) {
                $hasBuildVite = $true
            }
        } catch {
            $hasBuildVite = $false
        }
    }
    $buildScriptName = if ($hasBuildVite) { "build:vite" } else { "build" }

    $feSteps = @(
        @{ Label = "[1/6] npm run typecheck"; Script = "typecheck" },
        @{ Label = "[3/6] npm run $buildScriptName"; Script = $buildScriptName }
    )
    Write-Host ("==> [1&3/6] Running typecheck & bundle build in parallel ({0})..." -f (($feSteps | ForEach-Object { $_.Script }) -join ', ')) -ForegroundColor Cyan

    $feJobs = @()
    try {
        for ($i = 0; $i -lt $feSteps.Count; $i++) {
            $step = $feSteps[$i]
            $psi = New-Object System.Diagnostics.ProcessStartInfo
            if ($isWinHost) {
                $psi.FileName = "cmd.exe"
                $psi.Arguments = "/c npm run $($step.Script)"
            } else {
                $psi.FileName = "npm"
                $psi.Arguments = "run $($step.Script)"
            }
            $psi.WorkingDirectory = $RepoRoot
            $psi.UseShellExecute = $false
            $psi.CreateNoWindow = $true
            $psi.RedirectStandardOutput = $true
            $psi.RedirectStandardError = $true

            $proc = [System.Diagnostics.Process]::Start($psi)
            $outTask = $proc.StandardOutput.ReadToEndAsync()
            $errTask = $proc.StandardError.ReadToEndAsync()
            $feJobs += [pscustomobject]@{
                Label = $step.Label
                Proc = $proc
                OutTask = $outTask
                ErrTask = $errTask
            }
        }

        $firstFailExit = 0
        foreach ($job in $feJobs) {
            $job.Proc.WaitForExit()
            $outText = $job.OutTask.GetAwaiter().GetResult()
            $errText = $job.ErrTask.GetAwaiter().GetResult()
            $exitCode = if ($null -eq $job.Proc.ExitCode) { 1 } else { [int]$job.Proc.ExitCode }

            Write-Host ("==> {0}" -f $job.Label) -ForegroundColor Cyan
            if (-not [string]::IsNullOrEmpty($outText)) { Write-Host $outText.TrimEnd("`r", "`n") }
            if (-not [string]::IsNullOrEmpty($errText)) { Write-Host $errText.TrimEnd("`r", "`n") -ForegroundColor Yellow }
            if ($exitCode -ne 0 -and $firstFailExit -eq 0) {
                $firstFailExit = $exitCode
            }
        }
        if ($firstFailExit -ne 0) {
            exit $firstFailExit
        }
    } finally {
        foreach ($job in $feJobs) {
            if ($job.Proc) {
                try {
                    if (-not $job.Proc.HasExited) {
                        $job.Proc.Kill()
                    }
                } catch {
                    # Ignore already-exited race
                }
                $job.Proc.Dispose()
            }
        }
    }

    Write-Host "==> [2/6] npm test" -ForegroundColor Cyan
    npm test
    if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }

    if ($SkipRust) {
        Write-Host "==> [4/6] SKIP cargo test (-SkipRust / -Fast)" -ForegroundColor Yellow
        Write-Host "==> [5/6] SKIP cargo clippy (-SkipRust / -Fast)" -ForegroundColor Yellow
    } else {
        $cratesDir = Join-Path (Join-Path $RepoRoot "src-tauri") "crates"
        $scopedCrates = [System.Collections.Generic.HashSet[string]]::new([System.StringComparer]::OrdinalIgnoreCase)
        $isWorkspaceScope = $rustScopeArgs -contains "--workspace"
        if (-not $isWorkspaceScope) {
            for ($idx = 0; $idx -lt $rustScopeArgs.Count - 1; $idx++) {
                if ($rustScopeArgs[$idx] -eq "-p") {
                    [void]$scopedCrates.Add($rustScopeArgs[$idx + 1])
                }
            }
        }
        $getScopedBindings = {
            Get-ChildItem -Path $cratesDir -Filter "*.ts" -Recurse -File -ErrorAction SilentlyContinue |
                Where-Object {
                    $_.Directory.Name -eq "bindings" -and
                    ($isWorkspaceScope -or $scopedCrates.Contains($_.Directory.Parent.Name))
                }
        }

        $bindingsBefore = @{}
        $bindingsBackupDir = Join-Path ([System.IO.Path]::GetTempPath()) ("bcm-bindings-bak-" + [System.Guid]::NewGuid().ToString("N"))
        New-Item -ItemType Directory -Force -Path $bindingsBackupDir | Out-Null
        $bindingsRestored = $false
        $bindingsVerified = $false
        $restoreBindings = {
            if ($bindingsRestored) { return }
            foreach ($entry in $bindingsBefore.GetEnumerator()) {
                $destDir = Split-Path -Parent $entry.Key
                if (-not (Test-Path -LiteralPath $destDir)) {
                    New-Item -ItemType Directory -Force -Path $destDir | Out-Null
                }
                Copy-Item -LiteralPath $entry.Value.BackupPath -Destination $entry.Key -Force
            }
            $script:bindingsRestored = $true
        }

        try {
            & $getScopedBindings | ForEach-Object {
                $relKey = $_.FullName.Substring($cratesDir.Length).TrimStart('\', '/').Replace('\', '__').Replace('/', '__')
                $bakPath = Join-Path $bindingsBackupDir $relKey
                Copy-Item -LiteralPath $_.FullName -Destination $bakPath -Force
                $bindingsBefore[$_.FullName] = @{
                    Hash = (Get-FileHash -LiteralPath $_.FullName -Algorithm SHA256).Hash
                    BackupPath = $bakPath
                }
                Remove-Item -LiteralPath $_.FullName -Force
            }

            $rustTestFeatureArgs = if ($isWorkspaceScope) {
                @("--features", "bcm-app/ts-export")
            } else {
                @("--features", "ts-export")
            }
            Write-Host ("==> [4/6] cargo test ({0} {1})" -f ($rustScopeArgs -join ' '), ($rustTestFeatureArgs -join ' ')) -ForegroundColor Cyan
            cargo test --manifest-path src-tauri/Cargo.toml @rustScopeArgs @rustTestFeatureArgs
            $cargoTestExit = $LASTEXITCODE
            if ($cargoTestExit -ne 0) {
                & $restoreBindings
                exit $cargoTestExit
            }

            $bindingsAfter = @{}
            & $getScopedBindings | ForEach-Object {
                $bindingsAfter[$_.FullName] = (Get-FileHash -LiteralPath $_.FullName -Algorithm SHA256).Hash
            }

            $driftedBindings = @()
            foreach ($k in $bindingsAfter.Keys) {
                if (-not $bindingsBefore.ContainsKey($k) -or $bindingsBefore[$k].Hash -ne $bindingsAfter[$k]) {
                    $driftedBindings += $k
                }
            }
            foreach ($k in $bindingsBefore.Keys) {
                if (-not $bindingsAfter.ContainsKey($k)) {
                    $driftedBindings += $k
                }
            }
            if ($driftedBindings.Count -gt 0) {
                & $restoreBindings
                Write-Host "TS-RS BINDINGS DRIFT DETECTED during cargo test (re-run typecheck and commit updated bindings/*.ts, or remove stale bindings):" -ForegroundColor Red
                $driftedBindings | Sort-Object | ForEach-Object { Write-Host "  $_" -ForegroundColor Red }
                exit 1
            }
            $bindingsVerified = $true
        } finally {
            if (-not $bindingsVerified) {
                & $restoreBindings
            }
            if (Test-Path -LiteralPath $bindingsBackupDir) {
                Remove-Item -LiteralPath $bindingsBackupDir -Recurse -Force -ErrorAction SilentlyContinue
            }
        }

        Write-Host ("==> [5/6] cargo clippy ({0}) -- -D warnings" -f ($rustScopeArgs -join ' ')) -ForegroundColor Cyan
        cargo clippy --manifest-path src-tauri/Cargo.toml @rustScopeArgs --all-targets -- -D warnings
        if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }
    }

    Write-Host "==> [6/6] privacy, redaction & static invariants gate" -ForegroundColor Cyan
    node scripts/check-invariants.mjs
    if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }

    node scripts/dogfood/lib/redact.test.mjs
    if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }

    $privacyPattern = ('[A-Za-z]:\\\\' + 'U' + 'sers\\\\[A-Za-z0-9._-]+|/' + 'U' + 'sers/[A-Za-z0-9._-]+/|/' + 'h' + 'ome/[A-Za-z0-9._-]+/')
    $leakHits = git grep -n -I -E $privacyPattern -- . ':!src-tauri/Cargo.lock' ':!package-lock.json'
    $grepExit = $LASTEXITCODE
    if ($grepExit -gt 1) {
        throw "PRIVACY GATE ERROR: git grep exited with code $grepExit"
    }
    if ($grepExit -eq 0 -and $leakHits) {
        Write-Host "PRIVACY GATE FAILED: local user path detected in tracked files:" -ForegroundColor Red
        $leakHits | ForEach-Object { Write-Host $_ -ForegroundColor Red }
        exit 1
    }
    $global:LASTEXITCODE = 0

    Write-Host "ALL QUALITY GATES PASSED" -ForegroundColor Green
    exit 0
} finally {
    if ($hadCargoTargetDir) {
        $env:CARGO_TARGET_DIR = $prevCargoTargetDir
    } else {
        Remove-Item Env:CARGO_TARGET_DIR -ErrorAction SilentlyContinue
    }
    if ($hadSccacheBaseDirs) {
        $env:SCCACHE_BASEDIRS = $prevSccacheBaseDirs
    } else {
        Remove-Item Env:SCCACHE_BASEDIRS -ErrorAction SilentlyContinue
    }
    if ($hadCargoIncremental) {
        $env:CARGO_INCREMENTAL = $prevCargoIncremental
    } else {
        Remove-Item Env:CARGO_INCREMENTAL -ErrorAction SilentlyContinue
    }
    if ($hadCargoBuildJobs) {
        $env:CARGO_BUILD_JOBS = $prevCargoBuildJobs
    } else {
        Remove-Item Env:CARGO_BUILD_JOBS -ErrorAction SilentlyContinue
    }
    if ($hadVitestMaxWorkers) {
        $env:BCM_VITEST_MAX_WORKERS = $prevVitestMaxWorkers
    } else {
        Remove-Item Env:BCM_VITEST_MAX_WORKERS -ErrorAction SilentlyContinue
    }
    if ($hadPath) {
        $env:PATH = $prevPath
    } else {
        Remove-Item Env:PATH -ErrorAction SilentlyContinue
    }
    Pop-Location
}
