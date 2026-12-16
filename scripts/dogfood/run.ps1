param(
    [ValidatePattern('^$|^v\d+\.\d+\.\d+$')]
    [string]$Tag = "",
    [string]$Exe = "",
    [ValidateRange(1, 65535)]
    [int]$Port = 9333,
    [ValidateRange(1, 3600)]
    [int]$SmokeSeconds = 30,
    [switch]$SkipInstall,
    [switch]$SkipFileIssues,
    [switch]$ForceRestart,
    [switch]$SkipIfUserRunning,
    [switch]$StopAfterRun,
    [switch]$Installer,
    [int]$KeepPassedRuns = 20,
    [int]$KeepFailedRuns = 20
)

$ErrorActionPreference = "Stop"

$useSandbox = -not $Installer
$RepoRoot = Split-Path -Parent (Split-Path -Parent $PSScriptRoot)
$RunsRoot = Join-Path $RepoRoot "dogfood-runs"
New-Item -ItemType Directory -Force -Path $RunsRoot | Out-Null

. ([System.IO.Path]::Combine($PSScriptRoot, "lib", "concurrency.ps1"))
$cleanupLib = [System.IO.Path]::Combine($PSScriptRoot, "lib", "cleanup.ps1")
if (Test-Path -LiteralPath $cleanupLib) {
    . $cleanupLib
}
$isWinHost = Test-IsWindowsHost
if ($Installer -and -not $isWinHost) {
    Write-Host "BLOCKED: -Installer mode (NSIS) is only supported on Windows; omit -Installer for sandbox mode." -ForegroundColor Yellow
    exit 2
}
if ($useSandbox -and (Test-AiUserLockActive -RepoRoot $RepoRoot)) {
    Write-Host "BLOCKED: Active AI User session lock detected (.ai-user.lock). Skipping overlapping run." -ForegroundColor Yellow
    exit 2
}

$activePeer = Get-ConcurrentDogfoodProcess -Port $Port -RepoRoot $RepoRoot
if ($activePeer.Count -gt 0) {
    Write-Host ("BLOCKED: Concurrent dogfood/smoke process detected (PID={0}). Skipping overlapping run." -f (($activePeer | ForEach-Object { $_.ProcessId }) -join ",")) -ForegroundColor Yellow
    exit 2
}

function Invoke-WithDogfoodRunMutex {
    param(
        [Parameter(Mandatory = $true)][scriptblock]$Action,
        [int]$TimeoutMs = 5000,
        [string]$DefaultMutexName = "Global\BCM_DOGFOOD_RUN_LOCK"
    )
    $mutexName = if (-not [string]::IsNullOrWhiteSpace($env:BCM_DOGFOOD_RUN_MUTEX)) {
        $env:BCM_DOGFOOD_RUN_MUTEX.Trim()
    } else {
        $DefaultMutexName
    }
    $createdNew = $false
    $runMutex = New-Object System.Threading.Mutex($false, $mutexName, [ref]$createdNew)
    $acquired = $false
    try {
        try {
            $acquired = $runMutex.WaitOne($TimeoutMs)
        } catch [System.Threading.AbandonedMutexException] {
            $acquired = $true
        }
        if (-not $acquired) {
            return [pscustomobject]@{ Acquired = $false; Result = $null; MutexName = $mutexName }
        }
        $res = & $Action
        return [pscustomobject]@{ Acquired = $true; Result = $res; MutexName = $mutexName }
    } finally {
        if ($acquired) {
            try { $runMutex.ReleaseMutex() } catch { Write-Warning ("Failed to release {0}: {1}" -f $mutexName, $_) }
        }
        $runMutex.Dispose()
    }
}

$lockScopeSuffix = if ($useSandbox -and $Port -ne 9333) { "-$Port" } else { "" }
$runMutexName = if ($useSandbox -and $Port -ne 9333) { "Global\BCM_DOGFOOD_RUN_LOCK_$Port" } else { "Global\BCM_DOGFOOD_RUN_LOCK" }
$lockFile = Join-Path $RunsRoot ".dogfood$lockScopeSuffix.lock"
$lockAcquire = Invoke-WithDogfoodRunMutex -DefaultMutexName $runMutexName -Action {
    if (Test-Path -LiteralPath $lockFile) {
        $lockPidRaw = (Get-Content -LiteralPath $lockFile -Raw -Encoding UTF8 -ErrorAction SilentlyContinue)
        if ($lockPidRaw -match '^\s*(\d+)\s*$') {
            $lockPid = [int]$matches[1]
            if ($lockPid -ne $PID) {
                $lockProc = Get-Process -Id $lockPid -ErrorAction SilentlyContinue
                if ($lockProc -and ($lockProc.ProcessName -match 'pwsh|powershell')) {
                    return [pscustomobject]@{ BlockedByPid = $lockPid }
                }
            }
        }
    }
    Write-Utf8Atomic -Path $lockFile -Content "$PID"
    return [pscustomobject]@{ BlockedByPid = $null }
}
if (-not $lockAcquire.Acquired) {
    Write-Host "BLOCKED: Unable to acquire $($lockAcquire.MutexName) mutex. Skipping overlapping run." -ForegroundColor Yellow
    exit 2
}
if ($null -ne $lockAcquire.Result -and $null -ne $lockAcquire.Result.BlockedByPid) {
    Write-Host "BLOCKED: Active dogfood lock held by PID=$($lockAcquire.Result.BlockedByPid). Skipping overlapping run." -ForegroundColor Yellow
    exit 2
}
$startedFresh = $false
$smokeBlocked = $false
$sandboxUnsupported = $false
$RunDir = $null

function Resolve-DogfoodExePath {
    param(
        [string]$CandidatePath,
        [bool]$IsWinHost = (Test-IsWindowsHost)
    )
    if ([string]::IsNullOrWhiteSpace($CandidatePath)) {
        return $null
    }
    $trimmed = $CandidatePath.Trim().TrimEnd('/', '\')
    if ([string]::IsNullOrWhiteSpace($trimmed) -or -not (Test-Path -LiteralPath $trimmed)) {
        return $null
    }
    $resolved = (Resolve-Path -LiteralPath $trimmed).Path
    if ((-not $IsWinHost) -and ($resolved -match '\.app$') -and (Test-Path -LiteralPath $resolved -PathType Container)) {
        $bundleBin = [System.IO.Path]::Combine($resolved, "Contents", "MacOS", "binance-copy-monitor")
        if (Test-Path -LiteralPath $bundleBin -PathType Leaf) {
            return (Resolve-Path -LiteralPath $bundleBin).Path
        }
        return $null
    }
    if (Test-Path -LiteralPath $resolved -PathType Leaf) {
        return $resolved
    }
    return $null
}

function Test-DogfoodExeBelongsToWorkspace {
    param(
        [string]$ExePath,
        [string]$RepoRoot,
        [bool]$IsWinHost = (Test-IsWindowsHost)
    )
    if ([string]::IsNullOrWhiteSpace($ExePath) -or [string]::IsNullOrWhiteSpace($RepoRoot)) {
        return $false
    }
    try {
        $fullExe = [System.IO.Path]::GetFullPath($ExePath).TrimEnd('/', '\')
        $fullRepo = [System.IO.Path]::GetFullPath($RepoRoot).TrimEnd('/', '\')
        $runsRoot = [System.IO.Path]::GetFullPath((Join-Path $RepoRoot "dogfood-runs")).TrimEnd('/', '\')
        $cmp = if ($IsWinHost) { [System.StringComparison]::OrdinalIgnoreCase } else { [System.StringComparison]::Ordinal }
        $repoPrefix = $fullRepo + [System.IO.Path]::DirectorySeparatorChar
        $runsPrefix = $runsRoot + [System.IO.Path]::DirectorySeparatorChar
        $inRepo = $fullExe.StartsWith($repoPrefix, $cmp)
        $inRuns = $fullExe.Equals($runsRoot, $cmp) -or $fullExe.StartsWith($runsPrefix, $cmp)
        return ($inRepo -and -not $inRuns)
    } catch {
        return $false
    }
}

function Resolve-DogfoodFallbackTag {
    param(
        [string]$ExePath,
        [string]$RepoRoot,
        [bool]$IsWinHost = (Test-IsWindowsHost),
        [switch]$AllowHeadFallback
    )
    if (-not [string]::IsNullOrWhiteSpace($ExePath)) {
        try {
            $parentDir = Split-Path -Parent $ExePath
            $parentName = Split-Path -Leaf $parentDir
            if ($parentName -match '^(v\d+\.\d+\.\d+)$') {
                return $matches[1]
            }
            if ((Split-Path -Leaf $parentDir) -eq "MacOS") {
                $contentsDir = Split-Path -Parent $parentDir
                $plistPath = Join-Path $contentsDir "Info.plist"
                if (Test-Path -LiteralPath $plistPath -PathType Leaf) {
                    $plistRaw = Get-Content -LiteralPath $plistPath -Raw -Encoding UTF8 -ErrorAction SilentlyContinue
                    if ($plistRaw -match '<key>\s*CFBundleShortVersionString\s*</key>\s*<string>\s*v?(\d+\.\d+\.\d+)\s*</string>') {
                        return ("v{0}" -f $matches[1])
                    }
                }
            }
            $vi = [System.Diagnostics.FileVersionInfo]::GetVersionInfo($ExePath)
            foreach ($verCandidate in @($vi.ProductVersion, $vi.FileVersion)) {
                if ($verCandidate -and ($verCandidate -match '^v?(\d+\.\d+\.\d+)')) {
                    if ($matches[1] -ne "0.0.0") {
                        return ("v{0}" -f $matches[1])
                    }
                }
            }
        } catch {
            Write-Warning ("Resolve-DogfoodFallbackTag binary probe warning: {0}" -f $_)
        }
    }
    $canUseWorkspaceHead = $AllowHeadFallback -or ($env:BCM_DOGFOOD_ALLOW_HEAD_TAG -eq "1") -or (Test-DogfoodExeBelongsToWorkspace -ExePath $ExePath -RepoRoot $RepoRoot -IsWinHost $IsWinHost)
    if (-not $canUseWorkspaceHead) {
        return "unknown"
    }
    if (-not [string]::IsNullOrWhiteSpace($RepoRoot) -and (Test-Path -LiteralPath (Join-Path $RepoRoot ".git"))) {
        try {
            $gitTag = (& git -C $RepoRoot describe --tags --abbrev=0 --match "v*" 2>$null | Out-String).Trim()
            if ($LASTEXITCODE -eq 0 -and $gitTag -match '^(v\d+\.\d+\.\d+)$') {
                return $matches[1]
            }
            $sortedTag = (& git -C $RepoRoot tag --list "v*" --sort=-v:refname 2>$null | Select-Object -First 1 | Out-String).Trim()
            if ($LASTEXITCODE -eq 0 -and $sortedTag -match '^(v\d+\.\d+\.\d+)$') {
                return $matches[1]
            }
        } catch {
            Write-Warning ("Resolve-DogfoodFallbackTag git probe warning: {0}" -f $_)
        } finally {
            $global:LASTEXITCODE = 0
        }
    }
    if (-not [string]::IsNullOrWhiteSpace($RepoRoot)) {
        $tauriConfPath = [System.IO.Path]::Combine($RepoRoot, "src-tauri", "crates", "bcm-app", "tauri.conf.json")
        if (Test-Path -LiteralPath $tauriConfPath -PathType Leaf) {
            try {
                $tauriConf = Get-Content -LiteralPath $tauriConfPath -Raw -Encoding UTF8 | ConvertFrom-Json
                if ($tauriConf -and ([string]$tauriConf.version -match '^v?(\d+\.\d+\.\d+)$')) {
                    return ("v{0}" -f $matches[1])
                }
            } catch {
                Write-Warning ("Resolve-DogfoodFallbackTag tauri.conf.json probe warning: {0}" -f $_)
            }
        }
        $pkgPath = Join-Path $RepoRoot "package.json"
        if (Test-Path -LiteralPath $pkgPath -PathType Leaf) {
            try {
                $pkg = Get-Content -LiteralPath $pkgPath -Raw -Encoding UTF8 | ConvertFrom-Json
                if ($pkg -and ([string]$pkg.version -match '^(\d+\.\d+\.\d+)$')) {
                    return ("v{0}" -f $matches[1])
                }
            } catch {
                Write-Warning ("Resolve-DogfoodFallbackTag package.json probe warning: {0}" -f $_)
            }
        }
    }
    return "unknown"
}

try {
    if ($SkipIfUserRunning -and $useSandbox) {
        Write-Host "INFO: -SkipIfUserRunning is a no-op in sandbox mode (isolated profile & PID never touches user client)." -ForegroundColor Cyan
    }

    $pwshPath = Resolve-SystemPwsh
    $nodePath = Resolve-SystemNode
    if (-not (Ensure-DogfoodNodeDeps -RepoRoot $RepoRoot -NodePath $nodePath)) {
        Write-Host "BLOCKED: Dogfood harness dependency 'playwright-core' is missing and could not be restored. Skipping dogfood run." -ForegroundColor Yellow
        exit 2
    }
    $existingSandbox = if ($useSandbox) { Get-SandboxProcess -RepoRoot $RepoRoot -Port $Port } else { $null }
    $wouldStartFresh = $useSandbox -and ($null -eq $existingSandbox)

    $targetTag = if ($Tag) { $Tag } else { "unknown" }
    $exePath = $Exe

    if (-not $SkipInstall -and [string]::IsNullOrWhiteSpace($exePath)) {
        Write-Host "==> [1/4] Checking latest GitHub Release binary (portable=$useSandbox)..." -ForegroundColor Cyan
        $installArgs = @("-NoProfile", "-File", (Join-Path $PSScriptRoot "install-latest.ps1"), "-Json")
        if ($Installer) {
            $installArgs += "-Installer"
        }
        if ($Tag) {
            $installArgs += @("-Tag", $Tag)
        }
        $installOut = & $pwshPath @installArgs
        if ($LASTEXITCODE -ne 0) {
            throw "install-latest.ps1 failed: $installOut"
        }
        $installInfo = ($installOut | Select-Object -Last 1) | ConvertFrom-Json
        $targetTag = [string]$installInfo.tag
        $exePath = [string]$installInfo.exe_path
    } elseif ([string]::IsNullOrWhiteSpace($exePath)) {
        $stateFile = Join-Path $RunsRoot ($(if ($useSandbox) { "sandbox.json" } else { "installed.json" }))
        if (Test-Path $stateFile) {
            try {
                $st = Get-Content $stateFile -Raw -Encoding UTF8 | ConvertFrom-Json
                if (-not $Tag -and $st.tag) { $targetTag = [string]$st.tag }
                if ($st.exe_path) {
                    $cachedExe = Resolve-DogfoodExePath -CandidatePath ([string]$st.exe_path) -IsWinHost $isWinHost
                    if ($cachedExe) { $exePath = $cachedExe }
                }
            } catch {
                Write-Warning ("Corrupted state file {0}; ignoring cached path ({1})" -f $stateFile, $_)
            }
        }
        if ([string]::IsNullOrWhiteSpace($exePath) -and -not $useSandbox -and $isWinHost) {
            foreach ($dirName in @("BCM Terminal", "Binance")) {
                foreach ($baseDir in @($env:LOCALAPPDATA, $env:ProgramFiles, ${env:ProgramFiles(x86)})) {
                    if ([string]::IsNullOrWhiteSpace($baseDir)) { continue }
                    $fallback = [System.IO.Path]::Combine($baseDir, $dirName, "binance-copy-monitor.exe")
                    if (Test-Path -LiteralPath $fallback -PathType Leaf) {
                        $exePath = $fallback
                        break
                    }
                }
                if ($exePath) { break }
            }
        }
    }

    $resolvedExeCandidate = Resolve-DogfoodExePath -CandidatePath $exePath -IsWinHost $isWinHost
    if (-not $resolvedExeCandidate) {
        throw "Target executable not found: '$exePath'"
    }
    $exePath = $resolvedExeCandidate
    if ($targetTag -eq "unknown" -or [string]::IsNullOrWhiteSpace($targetTag)) {
        $targetTag = Resolve-DogfoodFallbackTag -ExePath $exePath -RepoRoot $RepoRoot -IsWinHost $isWinHost
    }
    if ($targetTag -ne "unknown" -and $targetTag -notmatch '^v\d+\.\d+\.\d+$') {
        throw "Invalid resolved release tag '$targetTag': expected format ^v\d+\.\d+\.\d+$"
    }

    Write-Host "==> [2/4] Running launch smoke against $exePath ($targetTag, sandbox=$useSandbox)..." -ForegroundColor Cyan
    $smokeScript = (Resolve-Path -LiteralPath (Join-Path $PSScriptRoot "launch-smoke.ps1")).Path
    $resolvedExePath = (Resolve-Path -LiteralPath $exePath).Path
    if ($smokeScript -match '["\r\n]' -or $resolvedExePath -match '["\r\n]') {
        throw "Unsafe path characters detected in smoke invocation path"
    }
    $runNonce = [Guid]::NewGuid().ToString("N").Substring(0, 6)
    $RunId = "{0}-p{1}-{2}" -f (Get-Date -Format "yyyyMMdd-HHmmss"), $Port, $runNonce
    $RunDir = Join-Path $RunsRoot $RunId
    New-Item -ItemType Directory -Force -Path $RunDir | Out-Null
    $smokeArgs = @(
        "-NoProfile", "-File", ('"{0}"' -f $smokeScript),
        "-Exe", ('"{0}"' -f $resolvedExePath),
        "-Seconds", "$SmokeSeconds",
        "-Port", "$Port"
    )
    if ($useSandbox) {
        $smokeArgs += "-Sandbox"
    }
    if ($ForceRestart) {
        $smokeArgs += "-ForceRestart"
    }

    $smokeOut = Join-Path $RunDir "smoke.stdout.log"
    $smokeErr = Join-Path $RunDir "smoke.stderr.log"
    $smokeStart = @{
        FilePath = $pwshPath
        ArgumentList = $smokeArgs
        RedirectStandardOutput = $smokeOut
        RedirectStandardError = $smokeErr
        NoNewWindow = $true
        PassThru = $true
    }
    if (-not (Test-IsWindowsHost)) {
        $smokeStart["RedirectStandardInput"] = "/dev/null"
    }
    $sp = Start-Process @smokeStart
    $sp.WaitForExit()
    $smokeExit = $sp.ExitCode
    $smokeOutText = if (Test-Path $smokeOut) { Get-Content $smokeOut -Raw -Encoding UTF8 -ErrorAction SilentlyContinue } else { "" }
    $smokeErrText = if (Test-Path $smokeErr) { Get-Content $smokeErr -Raw -Encoding UTF8 -ErrorAction SilentlyContinue } else { "" }
    $smokeOutput = ($smokeOutText + "`n" + $smokeErrText).Trim()

    $reportPath = Join-Path $RunDir "report.json"
    $summaryPath = Join-Path $RunDir "summary.md"

    if ($smokeExit -eq 2) {
        $smokeBlocked = $true
        Write-Host "BLOCKED: Launch smoke reported concurrent interference; skipping scenario run." -ForegroundColor Yellow
        Remove-Item -LiteralPath $RunDir -Recurse -Force -ErrorAction SilentlyContinue
        exit 2
    }
    if ($smokeExit -eq 0 -and $wouldStartFresh) {
        $startedFresh = $true
    }

    if ($smokeExit -ne 0) {
        Write-Warning "Launch smoke failed for $targetTag!"
        $failReport = [ordered]@{
            runId = $RunId
            version = $targetTag
            exePath = $exePath
            startedAt = (Get-Date).ToUniversalTime().ToString("o")
            finishedAt = (Get-Date).ToUniversalTime().ToString("o")
            status = "failed"
            launchFailure = $smokeOutput.Trim()
            consoleErrors = @()
            pageErrors = @()
            scenarios = @()
        }
        Write-Utf8Atomic -Path $reportPath -Content ($failReport | ConvertTo-Json -Depth 6)
        $failSummary = @(
            "# Dogfood Run ``$RunId``",
            "",
            "- **Version**: ``$targetTag``",
            "- **Status**: **FAILED (Launch Smoke)**",
            "- **Exe**: ``$exePath``",
            "",
            "``````text",
            $smokeOutput.Trim(),
            "``````"
        ) -join "`n"
        Write-Utf8Atomic -Path $summaryPath -Content ($failSummary + "`n")

        if (-not $SkipFileIssues) {
            Write-Host "==> [4/4] Filing/updating GitHub Issue for launch failure..." -ForegroundColor Yellow
            & $nodePath (Join-Path $PSScriptRoot "file-issues.mjs") --report $reportPath
        }
        exit 1
    }

    $checkCdpScript = [System.IO.Path]::Combine($PSScriptRoot, "lib", "check-cdp.mjs")
    if ($useSandbox) {
        $cdpListening = $false
        try {
            $resp = Invoke-RestMethod -Uri "http://127.0.0.1:$Port/json/list" -TimeoutSec 2
            $cdpListening = ($null -ne $resp)
        } catch {
            $cdpListening = $false
        }
        $isMacHost = ($PSVersionTable.PSVersion.Major -ge 6) -and [bool]$IsMacOS
        $bridgeListening = $isMacHost -and (Test-SandboxBridgeListening -Port $Port -RepoRoot $RepoRoot)
        if ((-not $isWinHost) -and (-not $cdpListening) -and (-not $bridgeListening)) {
            Write-Warning "Native macOS WKWebView / Linux WebKitGTK does not expose Chromium CDP and sandbox bridge is unavailable; marking run cdp-unsupported without filing issues."
            $cdpUnsupReport = [ordered]@{
                runId = $RunId
                version = $targetTag
                exePath = $exePath
                startedAt = (Get-Date).ToUniversalTime().ToString("o")
                finishedAt = (Get-Date).ToUniversalTime().ToString("o")
                status = "cdp-unsupported"
                consoleErrors = @()
                pageErrors = @()
                scenarios = @()
            }
            Write-Utf8Atomic -Path $reportPath -Content ($cdpUnsupReport | ConvertTo-Json -Depth 4)
            $cdpUnsupSummary = @(
                "# Dogfood Run ``$RunId``",
                "",
                "- **Version**: ``$targetTag``",
                "- **Status**: **CDP-UNSUPPORTED**",
                "- **Note**: Native non-Windows WebView does not expose Chromium CDP; launch smoke passed and UI scenarios were skipped."
            ) -join "`n"
            Write-Utf8Atomic -Path $summaryPath -Content ($cdpUnsupSummary + "`n")
            exit 0
        }
        $cdpCheckOut = & $nodePath $checkCdpScript --port $Port --timeout 10000 --require-sandbox 2>&1
        $cdpCheckExit = $LASTEXITCODE
        $cdpCheckText = ($cdpCheckOut -join "`n").Trim()
        if ($cdpCheckExit -eq 3) {
            $sandboxUnsupported = $true
            Write-Warning "Connected release ($targetTag) does not expose 试用分身 badge; marking run sandbox-unsupported without filing issues or killing processes."
            $unsupReport = [ordered]@{
                runId = $RunId
                version = $targetTag
                exePath = $exePath
                startedAt = (Get-Date).ToUniversalTime().ToString("o")
                finishedAt = (Get-Date).ToUniversalTime().ToString("o")
                status = "sandbox-unsupported"
                consoleErrors = @()
                pageErrors = @()
                scenarios = @()
            }
            Write-Utf8Atomic -Path $reportPath -Content ($unsupReport | ConvertTo-Json -Depth 4)
            $unsupSummary = @(
                "# Dogfood Run ``$RunId``",
                "",
                "- **Version**: ``$targetTag``",
                "- **Status**: **SANDBOX-UNSUPPORTED**",
                "- **Note**: Release lacks ``试用分身`` sandbox support; skipped scenarios without filing issues."
            ) -join "`n"
            Write-Utf8Atomic -Path $summaryPath -Content ($unsupSummary + "`n")
            exit 0
        }
        if ($cdpCheckExit -ne 0) {
            if (Test-NodeModuleMissingError -OutputText $cdpCheckText) {
                $smokeBlocked = $true
                Write-Host "BLOCKED: Dogfood harness Node dependency error during sandbox CDP check: $cdpCheckText" -ForegroundColor Yellow
                Remove-Item -LiteralPath $RunDir -Recurse -Force -ErrorAction SilentlyContinue
                exit 2
            }
            $cdpErrMsg = if ($cdpCheckText) { $cdpCheckText } else { "check-cdp.mjs --require-sandbox exited with code $cdpCheckExit" }
            Write-Warning "Sandbox CDP health check failed: $cdpErrMsg"
            $cdpFailReport = [ordered]@{
                runId = $RunId
                version = $targetTag
                exePath = $exePath
                startedAt = (Get-Date).ToUniversalTime().ToString("o")
                finishedAt = (Get-Date).ToUniversalTime().ToString("o")
                status = "failed"
                launchFailure = $cdpErrMsg
                consoleErrors = @()
                pageErrors = @()
                scenarios = @()
            }
            Write-Utf8Atomic -Path $reportPath -Content ($cdpFailReport | ConvertTo-Json -Depth 6)
            $cdpFailSummary = @(
                "# Dogfood Run ``$RunId``",
                "",
                "- **Version**: ``$targetTag``",
                "- **Status**: **FAILED (CDP Health Check)**",
                "- **Exe**: ``$exePath``",
                "",
                "``````text",
                $cdpErrMsg,
                "``````"
            ) -join "`n"
            Write-Utf8Atomic -Path $summaryPath -Content ($cdpFailSummary + "`n")
            if (-not $SkipFileIssues) {
                Write-Host "==> [4/4] Filing/updating GitHub Issue for CDP health failure..." -ForegroundColor Yellow
                & $nodePath (Join-Path $PSScriptRoot "file-issues.mjs") --report $reportPath
            }
            exit 1
        }
    }

    $driverLabel = if (($PSVersionTable.PSVersion.Major -ge 6) -and [bool]$IsMacOS -and (Test-SandboxBridgeListening -Port $Port -RepoRoot $RepoRoot)) { "sandbox-bridge" } else { "cdp" }
    Write-Host "==> [3/4] Running full UI scenarios via $driverLabel (port $Port)..." -ForegroundColor Cyan
    Push-Location $RepoRoot
    try {
        & $nodePath (Join-Path $PSScriptRoot "run-scenarios.mjs") --port $Port --out $RunDir --version $targetTag
        $scExit = $LASTEXITCODE
    } finally {
        Pop-Location
    }

    if ($useSandbox) {
        $aliveProc = Get-SandboxProcess -RepoRoot $RepoRoot -Port $Port
        if (-not $aliveProc -and (Test-Path $reportPath)) {
            $exitDiag = Get-SandboxExitDiagnostics -RepoRoot $RepoRoot -Port $Port
            $midAiUser = Test-AiUserLockActive -RepoRoot $RepoRoot
            $midPeer = @(Get-ConcurrentDogfoodProcess -Port $Port -RepoRoot $RepoRoot)
            if (-not $exitDiag.HasPanic -and -not $exitDiag.HasCrash -and ($midAiUser -or $midPeer.Count -gt 0)) {
                Write-Host "BLOCKED: Concurrent AI User or dogfood/smoke interference detected while sandbox exited; skipping false failure report." -ForegroundColor Yellow
                Remove-Item -LiteralPath $RunDir -Recurse -Force -ErrorAction SilentlyContinue
                exit 2
            }
            Write-Warning ("Sandbox process is no longer running after scenarios! {0}" -f $exitDiag.Summary)
            $repObj = Get-Content $reportPath -Raw -Encoding UTF8 | ConvertFrom-Json
            $repObj.status = "failed"
            $aliveEntry = [PSCustomObject]@{
                name = "app-alive-after-scenarios"
                file = "runtime"
                status = "failed"
                durationMs = 0
                error = $exitDiag.Summary
                screenshot = $null
                consoleErrors = @()
            }
            $repObj.scenarios = @($repObj.scenarios) + @($aliveEntry)
            Write-Utf8Atomic -Path $reportPath -Content ($repObj | ConvertTo-Json -Depth 10)
            if (Test-Path $summaryPath) {
                $existingSummary = Get-Content -LiteralPath $summaryPath -Raw -Encoding UTF8 -ErrorAction SilentlyContinue
                $escapedErr = ($exitDiag.Summary -replace '\|', '\|')
                $appendLine = "| app-alive-after-scenarios | failed | 0ms | **$escapedErr** |`n"
                Write-Utf8Atomic -Path $summaryPath -Content ("$existingSummary" + $appendLine)
            }
            $scExit = 1
        }
    }

    if (-not $SkipFileIssues -and (Test-Path $reportPath)) {
        $rep = Get-Content $reportPath -Raw -Encoding UTF8 | ConvertFrom-Json
        if ($rep.status -ne "passed") {
            Write-Host "==> [4/4] Filing/updating GitHub Issues for failed scenarios..." -ForegroundColor Yellow
            & $nodePath (Join-Path $PSScriptRoot "file-issues.mjs") --report $reportPath
        } else {
            Write-Host "==> [4/4] All scenarios passed; no issues to file." -ForegroundColor Green
        }
    }

    Write-Host "==> Dogfood report: $summaryPath" -ForegroundColor Cyan
    if ($scExit -ne 0) { exit $scExit }
    exit 0
} finally {
    if ($useSandbox -and $StopAfterRun -and $startedFresh -and -not $sandboxUnsupported -and -not $smokeBlocked) {
        Stop-SandboxProcess -RepoRoot $RepoRoot -Port $Port
    }
    try {
        if ($RunDir -and (Test-Path -LiteralPath $RunDir)) {
            $hasReport = Test-Path -LiteralPath (Join-Path $RunDir "report.json")
            $hasNonEmptyFile = @(Get-ChildItem -LiteralPath $RunDir -Recurse -File -ErrorAction SilentlyContinue | Where-Object { $_.Length -gt 0 }).Count -gt 0
            if (-not $hasReport -and -not $hasNonEmptyFile) {
                Remove-Item -LiteralPath $RunDir -Recurse -Force -ErrorAction SilentlyContinue
            }
        }
        if (Get-Command Clear-DogfoodStaleArtifacts -ErrorAction SilentlyContinue) {
            $excludeDirs = if ($RunDir) { @($RunDir) } else { @() }
            Clear-DogfoodStaleArtifacts -RunsRoot $RunsRoot -ExcludeRunDirs $excludeDirs
        }
        $timestampDirs = Get-ChildItem -LiteralPath $RunsRoot -Directory -ErrorAction SilentlyContinue |
            Where-Object { $_.Name -match '^\d{8}-\d{6}(?:-p\d+-[0-9a-f]+)?$' } |
            Sort-Object Name -Descending
        $passedKeep = 0
        $otherKeep = 0
        foreach ($dir in $timestampDirs) {
            $repFile = Join-Path $dir.FullName "report.json"
            $isPassed = $false
            if (Test-Path -LiteralPath $repFile) {
                try {
                    $st = (Get-Content -LiteralPath $repFile -Raw -Encoding UTF8 -ErrorAction SilentlyContinue | ConvertFrom-Json).status
                    $isPassed = ($st -eq "passed")
                } catch {
                    Write-Warning ("Failed to parse {0} during cleanup: {1}" -f $repFile, $_)
                }
            }
            if ($isPassed) {
                $passedKeep++
                if ($passedKeep -gt $KeepPassedRuns) {
                    Remove-Item -LiteralPath $dir.FullName -Recurse -Force -ErrorAction SilentlyContinue
                }
            } else {
                $otherKeep++
                if ($otherKeep -gt $KeepFailedRuns) {
                    Remove-Item -LiteralPath $dir.FullName -Recurse -Force -ErrorAction SilentlyContinue
                }
            }
        }
    } catch {
        Write-Warning ("Failed to prune expired dogfood-runs directories: {0}" -f $_)
    }
    $null = Invoke-WithDogfoodRunMutex -DefaultMutexName $runMutexName -TimeoutMs 2000 -Action {
        if (Test-Path -LiteralPath $lockFile) {
            $owner = (Get-Content -LiteralPath $lockFile -Raw -Encoding UTF8 -ErrorAction SilentlyContinue)
            if ($owner -and $owner.Trim() -eq "$PID") {
                Remove-Item -LiteralPath $lockFile -Force -ErrorAction SilentlyContinue
            }
        }
    }
}
