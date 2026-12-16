param(
    [Parameter(Mandatory = $true)]
    [ValidatePattern('^v\d+\.\d+\.\d+$')]
    [string]$Tag
)

$ErrorActionPreference = "Stop"

function Assert-ReleaseManifestVersions {
    param(
        [Parameter(Mandatory = $true)][string]$RepoRoot,
        [Parameter(Mandatory = $true)][string]$ExpectedVersion
    )

    $pkgPath = Join-Path $RepoRoot "package.json"
    if (-not (Test-Path -LiteralPath $pkgPath)) {
        throw "Refusing release tag: missing package.json at $pkgPath"
    }
    $pkg = Get-Content -LiteralPath $pkgPath -Raw -Encoding UTF8 | ConvertFrom-Json
    if ([string]$pkg.version -ne $ExpectedVersion) {
        throw "Refusing release tag: version mismatch in package.json (expected '$ExpectedVersion', got '$($pkg.version)')."
    }

    $pkgLockPath = Join-Path $RepoRoot "package-lock.json"
    if (-not (Test-Path -LiteralPath $pkgLockPath)) {
        throw "Refusing release tag: missing package-lock.json at $pkgLockPath"
    }
    $pkgLockRaw = Get-Content -LiteralPath $pkgLockPath -Raw -Encoding UTF8
    if ($PSVersionTable.PSVersion.Major -ge 6) {
        $pkgLock = $pkgLockRaw | ConvertFrom-Json -AsHashtable
    } else {
        Add-Type -AssemblyName System.Web.Extensions
        $ser = New-Object System.Web.Script.Serialization.JavaScriptSerializer
        $ser.MaxJsonLength = [int]::MaxValue
        $pkgLock = $ser.DeserializeObject($pkgLockRaw)
    }
    $pkgLockVer = if ($pkgLock -is [System.Collections.IDictionary] -and $pkgLock.ContainsKey("version")) { [string]$pkgLock["version"] } else { "<missing>" }
    if ($pkgLockVer -ne $ExpectedVersion) {
        throw "Refusing release tag: version mismatch in package-lock.json root version (expected '$ExpectedVersion', got '$pkgLockVer')."
    }
    $rootPkgVer = "<missing>"
    if ($pkgLock -is [System.Collections.IDictionary] -and $pkgLock.ContainsKey("packages") -and ($pkgLock["packages"] -is [System.Collections.IDictionary]) -and $pkgLock["packages"].ContainsKey("")) {
        $rootEntry = $pkgLock["packages"][""]
        if ($rootEntry -is [System.Collections.IDictionary] -and $rootEntry.ContainsKey("version")) {
            $rootPkgVer = [string]$rootEntry["version"]
        }
    }
    if ($rootPkgVer -ne $ExpectedVersion) {
        throw "Refusing release tag: version mismatch in package-lock.json packages[`"`"].version (expected '$ExpectedVersion', got '$rootPkgVer')."
    }

    $srcTauriDir = Join-Path $RepoRoot "src-tauri"
    $cargoTomlPath = Join-Path $srcTauriDir "Cargo.toml"
    if (-not (Test-Path -LiteralPath $cargoTomlPath)) {
        throw "Refusing release tag: missing src-tauri/Cargo.toml at $cargoTomlPath"
    }
    $cargoToml = Get-Content -LiteralPath $cargoTomlPath -Raw -Encoding UTF8
    if ($cargoToml -notmatch '(?ms)^\[workspace\.package\](?:(?!^\[).)*?^\s*version\s*=\s*"([^"]+)"') {
        throw "Refusing release tag: could not parse [workspace.package].version in src-tauri/Cargo.toml."
    }
    $cargoVersion = $matches[1]
    if ($cargoVersion -ne $ExpectedVersion) {
        throw "Refusing release tag: version mismatch in src-tauri/Cargo.toml (expected '$ExpectedVersion', got '$cargoVersion')."
    }

    $cargoLockPath = Join-Path $srcTauriDir "Cargo.lock"
    if (-not (Test-Path -LiteralPath $cargoLockPath)) {
        throw "Refusing release tag: missing src-tauri/Cargo.lock at $cargoLockPath"
    }
    $cargoLock = Get-Content -LiteralPath $cargoLockPath -Raw -Encoding UTF8
    foreach ($crateName in @("bcm-core", "bcm-anomaly", "bcm-storage", "bcm-binance", "bcm-notify", "bcm-strategy", "bcm-app", "tauri-plugin-bcm-android")) {
        $pat = '(?ms)\[\[package\]\]\s+name\s*=\s*"' + [regex]::Escape($crateName) + '"\s+version\s*=\s*"([^"]+)"'
        if ($cargoLock -notmatch $pat) {
            throw "Refusing release tag: missing $crateName entry in src-tauri/Cargo.lock."
        }
        if ($matches[1] -ne $ExpectedVersion) {
            throw "Refusing release tag: version mismatch in src-tauri/Cargo.lock for $crateName (expected '$ExpectedVersion', got '$($matches[1])')."
        }
    }

    $tauriConfPath = Join-Path (Join-Path (Join-Path $srcTauriDir "crates") "bcm-app") "tauri.conf.json"
    if (-not (Test-Path -LiteralPath $tauriConfPath)) {
        throw "Refusing release tag: missing src-tauri/crates/bcm-app/tauri.conf.json at $tauriConfPath"
    }
    $tauriConf = Get-Content -LiteralPath $tauriConfPath -Raw -Encoding UTF8 | ConvertFrom-Json
    if ([string]$tauriConf.version -ne $ExpectedVersion) {
        throw "Refusing release tag: version mismatch in src-tauri/crates/bcm-app/tauri.conf.json (expected '$ExpectedVersion', got '$($tauriConf.version)')."
    }
}

$RepoRoot = Split-Path -Parent $PSScriptRoot
Push-Location $RepoRoot
try {
    git fetch origin --tags
    if ($LASTEXITCODE -ne 0) {
        throw "Failed to fetch origin and tags."
    }
    $branchRaw = & git branch --show-current
    if ($LASTEXITCODE -ne 0) {
        throw "Failed to determine current git branch."
    }
    $branch = ($branchRaw | Out-String).Trim()
    $isDetached = [string]::IsNullOrWhiteSpace($branch)
    if (-not $isDetached -and $branch -ne "main") {
        throw "Refusing to cut release tag '$Tag': current branch is '$branch' (must be 'main' or detached HEAD)."
    }

    $dirtyRaw = & git status --porcelain
    if ($LASTEXITCODE -ne 0) {
        throw "Failed to inspect git working tree status."
    }
    $dirty = ($dirtyRaw | Out-String).Trim()
    if ($dirty) {
        throw "Refusing to cut release tag '$Tag': working tree is not clean."
    }

    $headSha = ((& git rev-parse HEAD) | Out-String).Trim()
    if ($LASTEXITCODE -ne 0 -or [string]::IsNullOrWhiteSpace($headSha)) {
        throw "Failed to resolve HEAD commit."
    }
    $originSha = ((& git rev-parse origin/main) | Out-String).Trim()
    if ($LASTEXITCODE -ne 0 -or [string]::IsNullOrWhiteSpace($originSha)) {
        throw "Failed to resolve origin/main commit."
    }
    if ($isDetached) {
        Write-Host "INFO: Release worktree is in detached HEAD state ($headSha); verifying origin/main ancestry..." -ForegroundColor Cyan
    }
    if ($headSha -ne $originSha) {
        & git merge-base --is-ancestor $headSha origin/main
        if ($LASTEXITCODE -ne 0) {
            throw "Refusing to cut release tag '$Tag': local HEAD ($headSha) is not an ancestor of origin/main ($originSha)."
        }
        $newerTags = @(& git tag --contains $headSha --list "v*" | Where-Object { $_ -and ($_ -ne $Tag) })
        if ($LASTEXITCODE -ne 0) {
            throw "Failed to inspect release tags after HEAD ($headSha)."
        }
        if ($newerTags.Count -gt 0) {
            throw "Refusing to cut release tag '$Tag': newer release tag(s) already exist after HEAD ($headSha): $($newerTags -join ', ')."
        }
        $skippedCommits = @(& git log "$headSha..origin/main" --oneline)
        Write-Host ("INFO: origin/main ($originSha) moved ahead by {0} commit(s) after snapshot ($headSha); tagging verified snapshot ancestor:" -f $skippedCommits.Count) -ForegroundColor Yellow
        $skippedCommits | ForEach-Object { Write-Host ("  - {0}" -f $_) -ForegroundColor Yellow }
    }

    $existingTagsOnHead = @(& git tag --points-at HEAD | Where-Object { -not [string]::IsNullOrWhiteSpace($_) })
    if ($LASTEXITCODE -ne 0) {
        throw "Failed to inspect tags pointing at HEAD ($headSha)."
    }
    if ($existingTagsOnHead.Count -gt 0) {
        throw "Refusing to cut release tag '$Tag': HEAD ($headSha) is already tagged with: $($existingTagsOnHead -join ', ')."
    }

    $existingTargetTag = ((& git tag -l $Tag) | Out-String).Trim()
    if ($LASTEXITCODE -ne 0) {
        throw "Failed to inspect existing tag '$Tag'."
    }
    if (-not [string]::IsNullOrWhiteSpace($existingTargetTag)) {
        throw "Refusing to cut release tag '$Tag': tag '$Tag' already exists."
    }

    $expectedVersion = $Tag.TrimStart('v')
    Assert-ReleaseManifestVersions -RepoRoot $RepoRoot -ExpectedVersion $expectedVersion

    Write-Host "==> Pre-flight check: ensure desktop release binary passed ./scripts/smoke-launch.ps1 -CheckSecondInstance (if fresh local release binary exists)..." -ForegroundColor Cyan
    $isWinHost = ($PSVersionTable.PSVersion.Major -lt 6) -or [bool]$IsWindows
    $headTime = [datetime]::Parse(((git log -1 --format=%cI HEAD) | Out-String).Trim())
    $checkEnvLib = [System.IO.Path]::Combine($PSScriptRoot, "lib", "check-env.ps1")
    if (Test-Path -LiteralPath $checkEnvLib) {
        . $checkEnvLib
    }
    $sharedCargoTarget = if (Get-Command Resolve-SharedCargoTargetDir -ErrorAction SilentlyContinue) {
        Resolve-SharedCargoTargetDir -RepoRoot $RepoRoot -CurrentTargetDir $env:CARGO_TARGET_DIR
    } else {
        $null
    }
    $targetRoots = [System.Collections.Generic.List[string]]::new()
    $seenTargetRoots = [System.Collections.Generic.HashSet[string]]::new([System.StringComparer]::OrdinalIgnoreCase)
    foreach ($rawTargetRoot in @($env:CARGO_TARGET_DIR, $sharedCargoTarget, ([System.IO.Path]::Combine($RepoRoot, "src-tauri", "target")))) {
        if ([string]::IsNullOrWhiteSpace($rawTargetRoot)) { continue }
        try {
            $trimmedRoot = $rawTargetRoot.Trim()
            $rootedTarget = if ([System.IO.Path]::IsPathRooted($trimmedRoot)) {
                $trimmedRoot
            } else {
                [System.IO.Path]::Combine($RepoRoot, $trimmedRoot)
            }
            $normRoot = [System.IO.Path]::GetFullPath($rootedTarget).TrimEnd('\', '/')
        } catch {
            $normRoot = $rawTargetRoot.Trim()
        }
        if ($normRoot -and $seenTargetRoots.Add($normRoot)) {
            $targetRoots.Add($normRoot)
        }
    }
    $localCandidates = [System.Collections.Generic.List[string]]::new()
    foreach ($tRoot in $targetRoots) {
        if ($isWinHost) {
            $localCandidates.Add([System.IO.Path]::Combine($tRoot, "x86_64-pc-windows-msvc", "release", "binance-copy-monitor.exe"))
            $localCandidates.Add([System.IO.Path]::Combine($tRoot, "aarch64-pc-windows-msvc", "release", "binance-copy-monitor.exe"))
            $localCandidates.Add([System.IO.Path]::Combine($tRoot, "release", "binance-copy-monitor.exe"))
        } else {
            $localCandidates.Add([System.IO.Path]::Combine($tRoot, "aarch64-apple-darwin", "release", "bundle", "macos", "BCM Terminal.app", "Contents", "MacOS", "binance-copy-monitor"))
            $localCandidates.Add([System.IO.Path]::Combine($tRoot, "x86_64-apple-darwin", "release", "bundle", "macos", "BCM Terminal.app", "Contents", "MacOS", "binance-copy-monitor"))
            $localCandidates.Add([System.IO.Path]::Combine($tRoot, "release", "bundle", "macos", "BCM Terminal.app", "Contents", "MacOS", "binance-copy-monitor"))
            $localCandidates.Add([System.IO.Path]::Combine($tRoot, "release", "binance-copy-monitor"))
        }
    }
    foreach ($candidate in $localCandidates) {
        if (Test-Path -LiteralPath $candidate) {
            if ((Get-Item -LiteralPath $candidate).LastWriteTime -lt $headTime) {
                Write-Host "SKIP: stale local binary $candidate (older than HEAD); CI release.yml launch smoke covers the shipped artifact." -ForegroundColor Yellow
                continue
            }
            $concurrencyLib = [System.IO.Path]::Combine($PSScriptRoot, "dogfood", "lib", "concurrency.ps1")
            if (Test-Path -LiteralPath $concurrencyLib) {
                . $concurrencyLib
            }
            $sandboxRepoRoot = if (Get-Command Get-CanonicalRepoFamilyRoot -ErrorAction SilentlyContinue) {
                $canon = Get-CanonicalRepoFamilyRoot -PathHint $RepoRoot
                if ($canon) { $canon } else { $RepoRoot }
            } else {
                $RepoRoot
            }
            $sandboxIds = [System.Collections.Generic.HashSet[int]]::new()
            if (Get-Command Get-SandboxExeProcesses -ErrorAction SilentlyContinue) {
                foreach ($sp in (Get-SandboxExeProcesses -RepoRoot $sandboxRepoRoot)) {
                    [void]$sandboxIds.Add([int]$sp.ProcessId)
                }
            }
            if (Get-Command Get-AllSandboxInstances -ErrorAction SilentlyContinue) {
                foreach ($inst in (Get-AllSandboxInstances -RepoRoot $sandboxRepoRoot)) {
                    if ($inst.pid) {
                        try {
                            $instProc = Get-Process -Id ([int]$inst.pid) -ErrorAction SilentlyContinue
                            if ($instProc -and -not $instProc.HasExited) {
                                [void]$sandboxIds.Add([int]$inst.pid)
                            }
                        } catch {
                            # Process exited or access denied while inspecting PID
                        }
                    }
                }
            } elseif (Get-Command Get-SandboxProcess -ErrorAction SilentlyContinue) {
                $recProc = Get-SandboxProcess -RepoRoot $sandboxRepoRoot
                if ($recProc) { [void]$sandboxIds.Add([int]$recProc.Id) }
            }
            $nonSandboxClient = @(Get-Process -ErrorAction SilentlyContinue |
                Where-Object {
                    (($_.ProcessName -eq "binance-copy-monitor") -or ($_.ProcessName -eq "binance-copy-mo") -or ($_.Path -and ([System.IO.Path]::GetFileNameWithoutExtension($_.Path) -eq "binance-copy-monitor"))) -and
                    (-not $sandboxIds.Contains([int]$_.Id)) -and
                    (-not ($_.Path -and ($_.Path -match '[\\/]dogfood-runs[\\/]bin[\\/]'))) -and
                    ($isWinHost -or -not ((& ps eww -p ([int]$_.Id) 2>$null | Out-String) -match '\bBCM_PROFILE=dogfood'))
                })
            $userWv = if ($isWinHost) {
                @(Get-CimInstance Win32_Process -Filter "Name='msedgewebview2.exe'" -ErrorAction SilentlyContinue |
                    Where-Object { $_.CommandLine -match "com\.bcm\.terminal\\EBWebView" })
            } else {
                @()
            }
            if ($nonSandboxClient.Count -gt 0 -or $userWv.Count -gt 0) {
                Write-Host "User client is running; verifying fresh local binary via isolated 试用分身 sandbox smoke..." -ForegroundColor Cyan
                $smokeDeadline = (Get-Date).AddMinutes(3)
                while ($true) {
                    $global:LASTEXITCODE = 0
                    $prevEap = $ErrorActionPreference
                    $ErrorActionPreference = "Continue"
                    try {
                        & ([System.IO.Path]::Combine($PSScriptRoot, "dogfood", "launch-smoke.ps1")) -Sandbox -Exe $candidate -Seconds 20 -StopAfterSmoke -Port 9334
                        $smokeExit = $LASTEXITCODE
                    } finally {
                        $ErrorActionPreference = $prevEap
                    }
                    if ($smokeExit -eq 0) { break }
                    if ($smokeExit -eq 2) {
                        if ((Get-Date) -ge $smokeDeadline) {
                            throw "Refusing to cut release tag '$Tag': sandbox launch smoke stayed BLOCKED for 3 minutes on $candidate."
                        }
                        Write-Host "Pre-flight sandbox launch-smoke BLOCKED by concurrent dogfood harness; waiting 15s to retry..." -ForegroundColor Yellow
                        Start-Sleep -Seconds 15
                        continue
                    }
                    throw "Refusing to cut release tag '$Tag': sandbox launch smoke failed (exit=$smokeExit) on $candidate."
                }
                break
            }
            $smokeDeadline = (Get-Date).AddMinutes(20)
            $isolateLocalSmoke = ($env:GITHUB_ACTIONS -ne 'true')
            $localSmokeDataDir = $null
            $prevSmokeEnv = @{}
            if ($isolateLocalSmoke) {
                $tmpBase = if ($env:TEMP) { $env:TEMP } else { [System.IO.Path]::GetTempPath() }
                $localSmokeDataDir = Join-Path $tmpBase ("bcm-release-smoke-data-{0}" -f ([guid]::NewGuid().ToString("N")))
                New-Item -ItemType Directory -Force -Path $localSmokeDataDir | Out-Null
                foreach ($k in @("BCM_SMOKE_DATA_DIR", "HOME", "XDG_DATA_HOME", "APPDATA", "LOCALAPPDATA")) {
                    $prevSmokeEnv[$k] = [System.Environment]::GetEnvironmentVariable($k, "Process")
                }
                $env:BCM_SMOKE_DATA_DIR = $localSmokeDataDir
                $env:HOME = $localSmokeDataDir
                $env:XDG_DATA_HOME = $localSmokeDataDir
                $env:APPDATA = $localSmokeDataDir
                $env:LOCALAPPDATA = $localSmokeDataDir
            }
            try {
                while ($true) {
                    $global:LASTEXITCODE = 0
                    $prevEap = $ErrorActionPreference
                    $ErrorActionPreference = "Continue"
                    try {
                        & (Join-Path $PSScriptRoot "smoke-launch.ps1") -Exe $candidate -Seconds 15 -CheckSecondInstance
                        $smokeExit = $LASTEXITCODE
                    } finally {
                        $ErrorActionPreference = $prevEap
                    }
                    if ($smokeExit -eq 0) { break }
                    if ($smokeExit -eq 2) {
                        if ((Get-Date) -ge $smokeDeadline) {
                            throw "Refusing to cut release tag '$Tag': smoke-launch stayed BLOCKED for 20 minutes on $candidate."
                        }
                        Write-Host "Pre-flight smoke-launch BLOCKED by concurrent harness/instance; waiting 20s to retry..." -ForegroundColor Yellow
                        Start-Sleep -Seconds 20
                        continue
                    }
                    throw "Refusing to cut release tag '$Tag': smoke-launch failed (exit=$smokeExit) on $candidate."
                }
            } finally {
                if ($isolateLocalSmoke) {
                    foreach ($k in $prevSmokeEnv.Keys) {
                        if ($null -eq $prevSmokeEnv[$k]) {
                            Remove-Item -LiteralPath ("Env:{0}" -f $k) -ErrorAction SilentlyContinue
                        } else {
                            [System.Environment]::SetEnvironmentVariable($k, $prevSmokeEnv[$k], "Process")
                        }
                    }
                    if ($localSmokeDataDir -and (Test-Path -LiteralPath $localSmokeDataDir)) {
                        Remove-Item -LiteralPath $localSmokeDataDir -Recurse -Force -ErrorAction SilentlyContinue
                    }
                }
            }
            break
        }
    }

    Write-Host "==> Verifying green CI Quality Gates on origin/main ($headSha)..." -ForegroundColor Cyan
    $ciRun = gh run list --repo Aw999Lab/bcm-terminal --workflow "ci.yml" --branch main --commit $headSha --status completed --limit 1 --json status,conclusion,url | ConvertFrom-Json
    if ($LASTEXITCODE -ne 0) {
        throw "Refusing to cut release tag '$Tag': gh run list failed for commit $headSha."
    }
    if (-not $ciRun -or $ciRun.Count -eq 0) {
        throw "Refusing to cut release tag '$Tag': no completed CI Quality Gates run found for commit $headSha."
    }
    if ($ciRun[0].status -ne "completed" -or $ciRun[0].conclusion -ne "success") {
        throw "Refusing to cut release tag '$Tag': CI run for $headSha is status=$($ciRun[0].status) conclusion=$($ciRun[0].conclusion) ($($ciRun[0].url))."
    }

    Write-Host "==> CI is GREEN ($($ciRun[0].url)). Tagging and pushing $Tag..." -ForegroundColor Green
    git tag -a $Tag -m "Release $Tag"
    if ($LASTEXITCODE -ne 0) {
        throw "Failed to create tag '$Tag'."
    }
    git push origin $Tag
    if ($LASTEXITCODE -ne 0) {
        throw "Failed to push tag '$Tag' to origin."
    }
    Write-Host "==> Tag $Tag pushed! Watch multi-platform release build via: gh run list --workflow release.yml" -ForegroundColor Green
} finally {
    Pop-Location
}
