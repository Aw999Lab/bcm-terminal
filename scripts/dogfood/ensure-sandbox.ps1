param(
    [ValidatePattern('^$|^v\d+\.\d+\.\d+$')]
    [string]$Tag = "",
    [string]$Exe = "",
    [ValidateRange(1, 65535)]
    [int]$Port = 9333,
    [ValidateRange(1, 3600)]
    [int]$Seconds = 10,
    [int]$WaitConcurrentSeconds = 90,
    [int]$PollConcurrentSeconds = 5
)

$ErrorActionPreference = "Stop"

$RepoRoot = Split-Path -Parent (Split-Path -Parent $PSScriptRoot)
$RunsRoot = Join-Path $RepoRoot "dogfood-runs"
$TmpDir = Join-Path $RunsRoot "tmp"
New-Item -ItemType Directory -Force -Path $RunsRoot, $TmpDir | Out-Null

. ([System.IO.Path]::Combine($PSScriptRoot, "lib", "concurrency.ps1"))
$cleanupLib = [System.IO.Path]::Combine($PSScriptRoot, "lib", "cleanup.ps1")
if (Test-Path -LiteralPath $cleanupLib) {
    . $cleanupLib
}
$isWinHost = Test-IsWindowsHost
$pwshPath = Resolve-SystemPwsh
$nodePath = Resolve-SystemNode
if (-not (Ensure-DogfoodNodeDeps -RepoRoot $RepoRoot -NodePath $nodePath)) {
    Write-Host "BLOCKED: Dogfood harness dependency 'playwright-core' is missing and could not be restored." -ForegroundColor Yellow
    exit 2
}

$targetTag = if ($Tag) { $Tag } else { "local" }
$exePath = $Exe

if ([string]::IsNullOrWhiteSpace($exePath)) {
    $installArgs = @("-NoProfile", "-File", (Join-Path $PSScriptRoot "install-latest.ps1"), "-Json")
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
}

$smokeScript = (Resolve-Path -LiteralPath (Join-Path $PSScriptRoot "launch-smoke.ps1")).Path
$resolvedExePath = (Resolve-Path -LiteralPath $exePath).Path
if ($smokeScript -match '["\r\n]' -or $resolvedExePath -match '["\r\n]') {
    throw "Unsafe path characters detected in smoke invocation path"
}
$smokeArgs = @(
    "-NoProfile", "-File", ('"{0}"' -f $smokeScript),
    "-Exe", ('"{0}"' -f $resolvedExePath),
    "-Seconds", "$Seconds",
    "-Port", "$Port",
    "-Sandbox"
)
$waitDeadline = (Get-Date).AddSeconds([Math]::Max(0, $WaitConcurrentSeconds))
$smokeOut = $null
$smokeErr = $null
try {
    while ($true) {
        $stamp = Get-Date -Format "yyyyMMdd-HHmmss"
        $logNonce = [Guid]::NewGuid().ToString("N").Substring(0, 8)
        $smokeOut = Join-Path $TmpDir "ensure-$stamp-$PID-$logNonce.stdout.log"
        $smokeErr = Join-Path $TmpDir "ensure-$stamp-$PID-$logNonce.stderr.log"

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
        $outText = if (Test-Path $smokeOut) { Get-Content $smokeOut -Raw -Encoding UTF8 -ErrorAction SilentlyContinue } else { "" }
        $errText = if (Test-Path $smokeErr) { Get-Content $smokeErr -Raw -Encoding UTF8 -ErrorAction SilentlyContinue } else { "" }
        Remove-Item -LiteralPath $smokeOut, $smokeErr -Force -ErrorAction SilentlyContinue
        if ($sp.ExitCode -eq 0) {
            break
        }
        if ($sp.ExitCode -eq 2) {
            $isConcurrentBlock = $outText -match 'Concurrent dogfood/smoke process detected'
            $remainingSec = ($waitDeadline - (Get-Date)).TotalSeconds
            if ($isConcurrentBlock -and $remainingSec -gt 0) {
                $sleepSec = [Math]::Max(1, [Math]::Min($PollConcurrentSeconds, [int][Math]::Ceiling($remainingSec)))
                Write-Host "WAIT: Concurrent dogfood/smoke in progress; retrying ensure-sandbox in ${sleepSec}s..." -ForegroundColor Yellow
                Start-Sleep -Seconds $sleepSec
                continue
            }
            if ($outText) { Write-Host $outText.Trim() -ForegroundColor Yellow }
            exit 2
        }
        throw "launch-smoke failed (exit=$($sp.ExitCode)): $outText`n$errText"
    }
} finally {
    if ($smokeOut) { Remove-Item -LiteralPath $smokeOut -Force -ErrorAction SilentlyContinue }
    if ($smokeErr) { Remove-Item -LiteralPath $smokeErr -Force -ErrorAction SilentlyContinue }
    if (Get-Command Clear-DogfoodStaleArtifacts -ErrorAction SilentlyContinue) {
        Clear-DogfoodStaleArtifacts -RunsRoot $RunsRoot
    }
}

$checkCdpScript = [System.IO.Path]::Combine($PSScriptRoot, "lib", "check-cdp.mjs")
$cdpListening = $false
try {
    $resp = Invoke-RestMethod -Uri "http://127.0.0.1:$Port/json/list" -TimeoutSec 2
    $cdpListening = ($null -ne $resp)
} catch {
    $cdpListening = $false
}

$sandboxProc = Get-SandboxProcess -RepoRoot $RepoRoot -Port $Port
$sandboxPid = if ($sandboxProc) { [int]$sandboxProc.Id } else { 0 }
$isMacHost = ($PSVersionTable.PSVersion.Major -ge 6) -and [bool]$IsMacOS
$bridgeListening = $isMacHost -and (Test-SandboxBridgeListening -Port $Port -RepoRoot $RepoRoot)

if ((-not $isWinHost) -and (-not $cdpListening) -and (-not $bridgeListening)) {
    [ordered]@{
        status   = "cdp-unsupported"
        platform = if ($IsMacOS) { "macos" } elseif ($IsLinux) { "linux" } else { "unix" }
        port     = $Port
        pid      = $sandboxPid
        tag      = $targetTag
        sandbox  = $true
        cdp      = $false
    } | ConvertTo-Json -Compress
    exit 0
}

& $nodePath $checkCdpScript --port $Port --timeout 10000 --require-sandbox | Out-Null
$cdpCode = $LASTEXITCODE
if ($cdpCode -eq 3) {
    [ordered]@{
        status = "sandbox-unsupported"
        port = $Port
        tag = $targetTag
        sandbox = $false
    } | ConvertTo-Json -Compress
    exit 0
}
if ($cdpCode -ne 0) {
    throw "check-cdp.mjs failed with exit code $cdpCode"
}

[ordered]@{
    port = $Port
    pid = $sandboxPid
    tag = $targetTag
    sandbox = $true
} | ConvertTo-Json -Compress
exit 0
