param(
    [Parameter(Mandatory = $true)]
    [string]$Exe,
    [int]$Seconds = 30,
    [int]$Port = 9333,
    [switch]$CdpBestEffort,
    [switch]$StopAfterSmoke,
    [switch]$ForceRestart,
    [switch]$SkipIfUserRunning,
    [switch]$Sandbox
)

$ErrorActionPreference = "Stop"

$RepoRoot = Split-Path -Parent (Split-Path -Parent $PSScriptRoot)
$ExePath = (Resolve-Path -LiteralPath $Exe).Path
if ((($PSVersionTable.PSVersion.Major -ge 6) -and (-not $IsWindows)) -and ($ExePath -match '\.app$') -and (Test-Path -LiteralPath $ExePath -PathType Container)) {
    $bundleBin = [System.IO.Path]::Combine($ExePath, "Contents", "MacOS", "binance-copy-monitor")
    if (Test-Path -LiteralPath $bundleBin -PathType Leaf) {
        $ExePath = $bundleBin
    }
}
$ExeName = [System.IO.Path]::GetFileName($ExePath)

. ([System.IO.Path]::Combine($PSScriptRoot, "lib", "concurrency.ps1"))
$isWinHost = Test-IsWindowsHost
$isMacHost = ($PSVersionTable.PSVersion.Major -ge 6) -and [bool]$IsMacOS
$checkCdpScript = [System.IO.Path]::Combine($PSScriptRoot, "lib", "check-cdp.mjs")
if (-not (Find-PlaywrightCoreDir -RepoRoot $RepoRoot) -and $env:BCM_DOGFOOD_NO_NPM_INSTALL -eq "1") {
    Write-Host "BLOCKED: Dogfood harness dependency 'playwright-core' is missing and auto-install is disabled (BCM_DOGFOOD_NO_NPM_INSTALL=1)." -ForegroundColor Yellow
    exit 2
}

$activePeer = Get-ConcurrentDogfoodProcess -Port $Port -RepoRoot $RepoRoot
if ($activePeer.Count -gt 0) {
    Write-Host ("BLOCKED: Concurrent dogfood/smoke process detected (PID={0})." -f (($activePeer | ForEach-Object { $_.ProcessId }) -join ",")) -ForegroundColor Yellow
    exit 2
}

$nodePath = Resolve-SystemNode
if (-not (Ensure-DogfoodNodeDeps -RepoRoot $RepoRoot -NodePath $nodePath)) {
    Write-Host "BLOCKED: Dogfood harness dependency 'playwright-core' is missing and could not be restored. Skipping launch-smoke without filing a product bug." -ForegroundColor Yellow
    exit 2
}

if ($SkipIfUserRunning -and -not $ForceRestart) {
    if ($Sandbox) {
        Write-Host "INFO: -SkipIfUserRunning is a no-op in sandbox mode (isolated profile never touches user client)." -ForegroundColor Cyan
    } else {
        Write-Host "INFO: -SkipIfUserRunning requested without -Sandbox; skipping non-sandbox launch to avoid colliding with user instance." -ForegroundColor Yellow
        exit 0
    }
}

function Test-CdpListening {
    param([int]$CdpPort)
    try {
        $resp = Invoke-RestMethod -Uri "http://127.0.0.1:$CdpPort/json/list" -TimeoutSec 2
        return ($null -ne $resp)
    } catch {
        return $false
    }
}

if ($Sandbox -and -not $ForceRestart -and -not $StopAfterSmoke) {
    $existingInst = Get-SandboxInstance -RepoRoot $RepoRoot -Port $Port
    $existing = Get-SandboxProcess -RepoRoot $RepoRoot -Port $Port
    $existingBridgeReady = $isMacHost -and (Test-SandboxBridgeListening -Port $Port -RepoRoot $RepoRoot)
    if ($existing -and (Test-SandboxInstanceMatches -Instance $existingInst -ExePath $ExePath -Port $Port) -and ((Test-CdpListening -CdpPort $Port) -or $existingBridgeReady)) {
        Write-Host "==> Reusing running sandbox instance (PID=$($existing.Id), port=$Port, bridge=$existingBridgeReady)..." -ForegroundColor Cyan
        $checkOut = & $nodePath $checkCdpScript --port $Port --timeout 10000 2>&1
        if ($LASTEXITCODE -eq 0) {
            Write-Host $checkOut -ForegroundColor Green
            exit 0
        }
        Write-Warning "Existing sandbox instance health check failed: $checkOut"
    }
    # Always clear orphaned msedgewebview2.exe / stale sandbox processes holding webview2-$Port before launching fresh (#410, #435)
    Write-Host "==> Stopping any stale/orphaned sandbox or WebView2 processes on port $Port before launching $ExePath..." -ForegroundColor Yellow
    Stop-SandboxProcess -RepoRoot $RepoRoot -Port $Port
}

if ($Sandbox -and ($ForceRestart -or $StopAfterSmoke)) {
    Stop-SandboxProcess -RepoRoot $RepoRoot -Port $Port
}

$logDir = [System.IO.Path]::Combine($RepoRoot, "dogfood-runs", "tmp")
New-Item -ItemType Directory -Force -Path $logDir | Out-Null
$stamp = Get-Date -Format "yyyyMMdd-HHmmss"
$logNonce = [Guid]::NewGuid().ToString("N").Substring(0, 8)
$stdoutFile = Join-Path $logDir "smoke-$stamp-$PID-$logNonce.stdout.log"
$stderrFile = Join-Path $logDir "smoke-$stamp-$PID-$logNonce.stderr.log"

$prevWebViewArgs = $env:WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS
$prevWebViewData = $env:WEBVIEW2_USER_DATA_FOLDER
$prevBcmProfile = $env:BCM_PROFILE
$prevBridgePort = $env:BCM_SANDBOX_BRIDGE_PORT
$prevBridgeToken = $env:BCM_SANDBOX_BRIDGE_TOKEN
$bridgeToken = ""

$dogfoodWebViewDir = [System.IO.Path]::Combine($RepoRoot, "dogfood-runs", "webview2-$Port")
if ($isWinHost) {
    New-Item -ItemType Directory -Force -Path $dogfoodWebViewDir | Out-Null
}

$webviewArgsValue = if ($Sandbox) {
    "--remote-debugging-port=$Port --disable-features=CalculateNativeWinOcclusion --disable-backgrounding-occluded-windows"
} else {
    "--remote-debugging-port=$Port"
}
if ($Sandbox) {
    $env:BCM_PROFILE = if ($StopAfterSmoke -or $Port -ne 9333) { "dogfood-smoke-$Port" } else { "dogfood" }
    if ($isMacHost) {
        $bridgeToken = [Guid]::NewGuid().ToString("N")
        $env:BCM_SANDBOX_BRIDGE_PORT = "$Port"
        $env:BCM_SANDBOX_BRIDGE_TOKEN = $bridgeToken
    }
}
if ($isWinHost) {
    $env:WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS = $webviewArgsValue
    $env:WEBVIEW2_USER_DATA_FOLDER = $dogfoodWebViewDir
}
$launchStart = Get-Date

function Test-WindowsAdministrator {
    if ($PSVersionTable.PSVersion.Major -ge 6 -and -not $IsWindows) {
        return $false
    }
    try {
        $identity = [Security.Principal.WindowsIdentity]::GetCurrent()
        $principal = [Security.Principal.WindowsPrincipal]::new($identity)
        return $principal.IsInRole([Security.Principal.WindowsBuiltInRole]::Administrator)
    } catch {
        return $false
    }
}

function Set-CiElevatedWebView2Policy {
    param(
        [string[]]$AppIds,
        [string]$AdditionalBrowserArguments,
        [string]$UserDataFolder,
        [System.Collections.Generic.List[object]]$Snapshots
    )
    $entries = @(
        @{ KeyPath = 'HKLM:\SOFTWARE\Policies\Microsoft\Edge\WebView2\AdditionalBrowserArguments'; Value = $AdditionalBrowserArguments },
        @{ KeyPath = 'HKLM:\SOFTWARE\Policies\Microsoft\Edge\WebView2\UserDataFolder'; Value = $UserDataFolder }
    )
    foreach ($entry in $entries) {
        $keyPath = $entry.KeyPath
        if (-not (Test-Path -LiteralPath $keyPath)) {
            New-Item -Path $keyPath -Force | Out-Null
        }
        foreach ($appId in $AppIds) {
            if ([string]::IsNullOrWhiteSpace($appId)) { continue }
            $existing = Get-ItemProperty -LiteralPath $keyPath -Name $appId -ErrorAction SilentlyContinue
            $hadVal = ($null -ne $existing)
            $prevVal = if ($hadVal) { $existing.$appId } else { $null }
            $Snapshots.Add([pscustomobject]@{
                KeyPath   = $keyPath
                Name      = $appId
                HadValue  = $hadVal
                PrevValue = $prevVal
            })
            New-ItemProperty -Path $keyPath -Name $appId -Value $entry.Value -PropertyType String -Force | Out-Null
        }
    }
}

function Restore-CiElevatedWebView2Policy {
    param([System.Collections.Generic.List[object]]$Snapshots)
    if ($null -eq $Snapshots) { return }
    foreach ($snap in $Snapshots) {
        if ($null -eq $snap) { continue }
        if ($snap.HadValue) {
            New-ItemProperty -Path $snap.KeyPath -Name $snap.Name -Value $snap.PrevValue -PropertyType String -Force -ErrorAction SilentlyContinue | Out-Null
        } else {
            Remove-ItemProperty -LiteralPath $snap.KeyPath -Name $snap.Name -ErrorAction SilentlyContinue
        }
    }
}

$policySnapshots = [System.Collections.Generic.List[object]]::new()
$proc = $null
$cdpVerified = $false
$cdpOutput = ""
$failedReason = $null

function Stop-SmokeTargetAndWebView {
    param($AppProc, [int]$TargetPort)
    if ($AppProc -and (-not $AppProc.HasExited)) {
        Stop-Process -Id $AppProc.Id -Force -ErrorAction SilentlyContinue
    }
    if (Test-IsWindowsHost) {
        $wvPattern = "dogfood-runs[\\/]webview2-{0}(?:[\\/\s`"']|$)" -f $TargetPort
        $wvProcs = @(Get-CimInstance Win32_Process -Filter "Name='msedgewebview2.exe'" -ErrorAction SilentlyContinue |
            Where-Object { $_.CommandLine -match $wvPattern })
        foreach ($wv in $wvProcs) {
            Stop-Process -Id ([int]$wv.ProcessId) -Force -ErrorAction SilentlyContinue
        }
    }
}

function Invoke-CdpHealthCheck {
    param(
        [string]$NodeExe,
        [int]$CdpPort,
        [int]$TimeoutMs,
        $AppProc
    )
    $out = & $NodeExe $checkCdpScript --port $CdpPort --timeout $TimeoutMs 2>&1
    $exitCode = $LASTEXITCODE
    $text = ($out -join "`n")
    if ($exitCode -ne 0 -and (Test-NodeModuleMissingError -OutputText $text)) {
        Stop-SmokeTargetAndWebView -AppProc $AppProc -TargetPort $CdpPort
        Remove-Item -LiteralPath $stdoutFile, $stderrFile -Force -ErrorAction SilentlyContinue
        Write-Host "BLOCKED: Dogfood harness Node dependency error during CDP check: $text" -ForegroundColor Yellow
        exit 2
    }
    return [pscustomobject]@{
        Ok = ($exitCode -eq 0)
        Output = $text
    }
}

try {
    if ($Sandbox -and ($env:GITHUB_ACTIONS -eq 'true') -and (Test-WindowsAdministrator)) {
        Write-Host "==> Elevated CI runner detected; applying temporary HKLM WebView2 policy for $ExeName (port=$Port)..." -ForegroundColor Cyan
        Set-CiElevatedWebView2Policy `
            -AppIds @($ExeName, "com.bcm.terminal") `
            -AdditionalBrowserArguments $webviewArgsValue `
            -UserDataFolder $dogfoodWebViewDir `
            -Snapshots $policySnapshots
    }
    try {
        Write-Host "==> Launching $ExePath (sandbox=$Sandbox) with CDP port $Port (observing ${Seconds}s)..." -ForegroundColor Cyan
        $launchStart = @{
            FilePath = $ExePath
            RedirectStandardOutput = $stdoutFile
            RedirectStandardError = $stderrFile
            PassThru = $true
        }
        if (-not (Test-IsWindowsHost)) {
            $launchStart["RedirectStandardInput"] = "/dev/null"
        }
        $proc = Start-Process @launchStart
        if ($Sandbox -and -not $StopAfterSmoke -and $proc) {
            Write-SandboxInstance -RepoRoot $RepoRoot -ProcessId $proc.Id -Port $Port -ExePath $ExePath -StdoutLog $stdoutFile -StderrLog $stderrFile -BridgePort $(if ($bridgeToken) { $Port } else { 0 }) -BridgeToken $bridgeToken
        }
    } finally {
        if ($null -eq $prevWebViewArgs) {
            Remove-Item Env:\WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS -ErrorAction SilentlyContinue
        } else {
            $env:WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS = $prevWebViewArgs
        }
        if ($null -eq $prevWebViewData) {
            Remove-Item Env:\WEBVIEW2_USER_DATA_FOLDER -ErrorAction SilentlyContinue
        } else {
            $env:WEBVIEW2_USER_DATA_FOLDER = $prevWebViewData
        }
        if ($null -eq $prevBcmProfile) {
            Remove-Item Env:\BCM_PROFILE -ErrorAction SilentlyContinue
        } else {
            $env:BCM_PROFILE = $prevBcmProfile
        }
        if ($null -eq $prevBridgePort) {
            Remove-Item Env:\BCM_SANDBOX_BRIDGE_PORT -ErrorAction SilentlyContinue
        } else {
            $env:BCM_SANDBOX_BRIDGE_PORT = $prevBridgePort
        }
        if ($null -eq $prevBridgeToken) {
            Remove-Item Env:\BCM_SANDBOX_BRIDGE_TOKEN -ErrorAction SilentlyContinue
        } else {
            $env:BCM_SANDBOX_BRIDGE_TOKEN = $prevBridgeToken
        }
    }

    for ($elapsed = 1; $elapsed -le $Seconds; $elapsed++) {
        Start-Sleep -Seconds 1
        $proc.Refresh()
        if ($proc.HasExited) {
            $failedReason = "Process exited prematurely at ${elapsed}s with exit code $($proc.ExitCode)"
            break
        }

        if (Test-Path $stderrFile) {
            $liveStderr = Get-Content $stderrFile -Raw -Encoding UTF8 -ErrorAction SilentlyContinue
            if ($liveStderr -match "panicked at|there is no reactor running|fatal runtime error") {
                $failedReason = "Detected panic in stderr while running at ${elapsed}s"
                break
            }
        }

        $bridgeReady = $isMacHost -and $bridgeToken -and (Test-SandboxBridgeListening -Port $Port -Token $bridgeToken)
        if (-not $cdpVerified -and $elapsed -ge 4 -and ((Test-CdpListening -CdpPort $Port) -or $bridgeReady)) {
            if ($bridgeReady) { $env:BCM_SANDBOX_BRIDGE_TOKEN = $bridgeToken }
            try {
                $res = Invoke-CdpHealthCheck -NodeExe $nodePath -CdpPort $Port -TimeoutMs 8000 -AppProc $proc
            } finally {
                if ($bridgeReady) {
                    if ($null -eq $prevBridgeToken) {
                        Remove-Item Env:\BCM_SANDBOX_BRIDGE_TOKEN -ErrorAction SilentlyContinue
                    } else {
                        $env:BCM_SANDBOX_BRIDGE_TOKEN = $prevBridgeToken
                    }
                }
            }
            if ($res.Ok) {
                $cdpVerified = $true
                $cdpOutput = $res.Output
                Write-Host "==> WebView DOM check passed at ${elapsed}s: $cdpOutput" -ForegroundColor Green
            }
        }
    }

    if (-not $failedReason -and -not $cdpVerified) {
        $bridgeReady = $isMacHost -and $bridgeToken -and (Test-SandboxBridgeListening -Port $Port -Token $bridgeToken)
        if ((Test-CdpListening -CdpPort $Port) -or $bridgeReady) {
            if ($bridgeReady) { $env:BCM_SANDBOX_BRIDGE_TOKEN = $bridgeToken }
            try {
                $res = Invoke-CdpHealthCheck -NodeExe $nodePath -CdpPort $Port -TimeoutMs 8000 -AppProc $proc
            } finally {
                if ($bridgeReady) {
                    if ($null -eq $prevBridgeToken) {
                        Remove-Item Env:\BCM_SANDBOX_BRIDGE_TOKEN -ErrorAction SilentlyContinue
                    } else {
                        $env:BCM_SANDBOX_BRIDGE_TOKEN = $prevBridgeToken
                    }
                }
            }
            $cdpOutput = $res.Output
            if ($res.Ok) {
                $cdpVerified = $true
                Write-Host "==> WebView DOM check passed: $cdpOutput" -ForegroundColor Green
            }
        }
        if (-not $cdpVerified) {
            if (-not $isWinHost) {
                Write-Host "INFO: Chromium CDP is unavailable on non-Windows WKWebView/WebKitGTK; process launch & panic-free survival verified for PID=$($proc.Id) (${Seconds}s)." -ForegroundColor Cyan
            } elseif ($CdpBestEffort) {
                Write-Warning "CDP endpoint 127.0.0.1:$Port did not respond in CdpBestEffort mode, but process PID=$($proc.Id) survived ${Seconds}s."
            } else {
                $failedReason = "CDP endpoint 127.0.0.1:$Port unreachable or #root empty after ${Seconds}s. Details: $cdpOutput"
            }
        }
    }

    if ($StopAfterSmoke -or $failedReason) {
        Stop-SmokeTargetAndWebView -AppProc $proc -TargetPort $Port
    }
    if ($StopAfterSmoke) {
        $ownedPid = if ($proc) { [int]$proc.Id } else { 0 }
        Stop-SandboxProcess -RepoRoot $RepoRoot -Port $Port -TargetPid $ownedPid
        if ($Port -ne 9333 -and (Test-Path -LiteralPath $dogfoodWebViewDir)) {
            Remove-Item -LiteralPath $dogfoodWebViewDir -Recurse -Force -ErrorAction SilentlyContinue
        }
    }
    if ($StopAfterSmoke -or -not $Sandbox) {
        Remove-Item -LiteralPath $stdoutFile, $stderrFile -Force -ErrorAction SilentlyContinue
    }
} finally {
    Restore-CiElevatedWebView2Policy -Snapshots $policySnapshots
}

if ($failedReason) {
    $stderrText = if (Test-Path $stderrFile) { (Get-Content $stderrFile -Raw -Encoding UTF8 -ErrorAction SilentlyContinue) } else { "" }
    $stdoutText = if (Test-Path $stdoutFile) { (Get-Content $stdoutFile -Raw -Encoding UTF8 -ErrorAction SilentlyContinue) } else { "" }
    Remove-Item -LiteralPath $stdoutFile, $stderrFile -Force -ErrorAction SilentlyContinue
    $winEvents = Get-RecentCrashEvents -TargetExeName $ExeName -Since $launchStart.AddMinutes(-2)

    $crashLabel = if ($isWinHost) { "Windows Event Logs" } else { "Crash Reports" }
    Write-Error (@(
        "LAUNCH SMOKE FAILED: $failedReason",
        "Exe: $ExePath",
        "Stderr: $(if ($stderrText) { $stderrText.Trim() } else { '<empty>' })",
        "Stdout: $(if ($stdoutText) { $stdoutText.Trim() } else { '<empty>' })",
        "${crashLabel}: $(if ($winEvents.Count -gt 0) { $winEvents -join ' | ' } else { '<none>' })"
    ) -join "`n")
    exit 1
}

Write-Host "==> LAUNCH SMOKE PASSED (PID=$($proc.Id), sandbox=$Sandbox, survived=${Seconds}s, cdpVerified=$cdpVerified)" -ForegroundColor Green
exit 0
