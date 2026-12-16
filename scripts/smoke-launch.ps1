param(
    [Parameter(Mandatory = $true)]
    [string]$Exe,
    [int]$Seconds = 15,
    [switch]$CheckSecondInstance
)

$ErrorActionPreference = "Stop"

if (-not (Test-Path -LiteralPath $Exe)) {
    throw "Executable not found: $Exe"
}

$RepoRoot = Split-Path -Parent $PSScriptRoot
$isWinHost = ($PSVersionTable.PSVersion.Major -lt 6) -or [bool]$IsWindows
$concurrencyLib = [System.IO.Path]::Combine($PSScriptRoot, "dogfood", "lib", "concurrency.ps1")
if (Test-Path -LiteralPath $concurrencyLib) {
    . $concurrencyLib
}

function Get-NonSandboxAppProcesses {
    param([int[]]$ExcludeIds = @())
    $sandboxRepoRoot = if (Get-Command Get-CanonicalRepoFamilyRoot -ErrorAction SilentlyContinue) {
        $canon = Get-CanonicalRepoFamilyRoot -PathHint $RepoRoot
        if ($canon) { $canon } else { $RepoRoot }
    } else {
        $RepoRoot
    }
    $sandboxIds = New-Object 'System.Collections.Generic.HashSet[int]'
    if (Get-Command Get-SandboxExeProcesses -ErrorAction SilentlyContinue) {
        foreach ($sp in (Get-SandboxExeProcesses -RepoRoot $sandboxRepoRoot)) {
            [void]$sandboxIds.Add([int]$sp.ProcessId)
        }
    }
    if ($isWinHost) {
        return @(Get-CimInstance Win32_Process -Filter "Name='binance-copy-monitor.exe'" -ErrorAction SilentlyContinue |
            Where-Object {
                ($ExcludeIds -notcontains [int]$_.ProcessId) -and
                (-not $sandboxIds.Contains([int]$_.ProcessId)) -and
                (-not (Get-Command Test-SandboxExePath -ErrorAction SilentlyContinue) -or -not (Test-SandboxExePath -ExecutablePath $_.ExecutablePath -RepoRoot $sandboxRepoRoot))
            })
    }
    $procs = if (Get-Command Get-UnixProcessTable -ErrorAction SilentlyContinue) { Get-UnixProcessTable } else { @() }
    return @($procs | Where-Object {
        ($ExcludeIds -notcontains [int]$_.ProcessId) -and
        (-not $sandboxIds.Contains([int]$_.ProcessId)) -and
        ($_.ExecutablePath -match '(?:^|[\\/])binance-copy-monitor$') -and
        (-not (Get-Command Test-SandboxExePath -ErrorAction SilentlyContinue) -or -not (Test-SandboxExePath -ExecutablePath $_.ExecutablePath -RepoRoot $sandboxRepoRoot))
    })
}

$activeApp = @(Get-NonSandboxAppProcesses)
if ($activeApp.Count -gt 0) {
    Write-Host ("BLOCKED: Active binance-copy-monitor process detected (PID={0}). Wait for quiet window and retry." -f ($activeApp.ProcessId -join ",")) -ForegroundColor Yellow
    exit 2
}

$activeWv = if ($isWinHost) {
    Get-CimInstance Win32_Process -Filter "Name='msedgewebview2.exe'" -ErrorAction SilentlyContinue |
        Where-Object { $_.CommandLine -match "com\.bcm\.terminal\\EBWebView" }
} else {
    $null
}
if ($activeWv) {
    Write-Host ("BLOCKED: Active msedgewebview2.exe holding com.bcm.terminal\EBWebView (PID={0}). Wait for quiet window and retry." -f ($activeWv.ProcessId -join ",")) -ForegroundColor Yellow
    exit 2
}

$activeHarness = if (Get-Command Get-ConcurrentDogfoodProcess -ErrorAction SilentlyContinue) {
    Get-ConcurrentDogfoodProcess -DefaultProfileOnly -RepoRoot $RepoRoot
} elseif ($isWinHost) {
    Get-CimInstance Win32_Process -Filter "Name='pwsh.exe' OR Name='powershell.exe'" -ErrorAction SilentlyContinue |
        Where-Object { $_.ProcessId -ne $PID -and $_.CommandLine -match "scripts[\\/](smoke-launch|release)\.ps1|dogfood[\\/]run\.ps1.*-Installer" }
} else {
    $null
}
if ($activeHarness) {
    Write-Host ("BLOCKED: Active default-profile harness script detected (PID={0}). Wait for quiet window and retry." -f ($activeHarness.ProcessId -join ",")) -ForegroundColor Yellow
    exit 2
}

$resolvedExe = (Resolve-Path -LiteralPath $Exe).Path
if ((-not $isWinHost) -and ($resolvedExe -match '\.app$') -and (Test-Path -LiteralPath $resolvedExe -PathType Container)) {
    $bundleBin = [System.IO.Path]::Combine($resolvedExe, "Contents", "MacOS", "binance-copy-monitor")
    if (Test-Path -LiteralPath $bundleBin -PathType Leaf) {
        $resolvedExe = $bundleBin
    }
}
$tempRoot = if ($env:TEMP) { $env:TEMP } else { [System.IO.Path]::GetTempPath() }
$smokeTempDir = Join-Path $tempRoot ("bcm-smoke-{0}" -f ([guid]::NewGuid().ToString("N")))
$outLog = Join-Path $smokeTempDir "smoke-out.log"
$errLog = Join-Path $smokeTempDir "smoke-err.log"
$out2Log = Join-Path $smokeTempDir "smoke-out2.log"
$err2Log = Join-Path $smokeTempDir "smoke-err2.log"

$startTime = Get-Date
$proc = $null
$proc2 = $null

function Test-Interference {
    param([datetime]$Since, [int[]]$OwnedIds)
    $harness = if (Get-Command Get-ConcurrentDogfoodProcess -ErrorAction SilentlyContinue) {
        Get-ConcurrentDogfoodProcess -DefaultProfileOnly -RepoRoot $RepoRoot
    } elseif ($isWinHost) {
        Get-CimInstance Win32_Process -Filter "Name='pwsh.exe' OR Name='powershell.exe'" -ErrorAction SilentlyContinue |
            Where-Object { $_.ProcessId -ne $PID -and $_.CommandLine -match "scripts[\\/](smoke-launch|release)\.ps1|dogfood[\\/]run\.ps1.*-Installer" }
    } else {
        $null
    }
    if ($harness) { return $true }

    $foreignApp = @(Get-NonSandboxAppProcesses -ExcludeIds $OwnedIds)
    if ($foreignApp.Count -gt 0) {
        foreach ($fa in $foreignApp) {
            try {
                $p = Get-Process -Id ([int]$fa.ProcessId) -ErrorAction SilentlyContinue
                if ($p -and $p.StartTime -ge $Since.AddSeconds(-1)) { return $true }
            } catch {
                # Process may exit or deny StartTime access while inspecting.
            }
        }
    }
    return $false
}

function Exit-FailOrBlocked {
    param([string]$Message, [bool]$ForceBlocked = $false, [bool]$IsPanic = $false)
    $isExplicitPanic = $IsPanic -or ($Message -match 'Detected panic|panicked at|there is no reactor running|fatal runtime error')
    $owned = @()
    if ($proc) { $owned += $proc.Id }
    if ($proc2) { $owned += $proc2.Id }
    if (-not $isExplicitPanic -and ($ForceBlocked -or (Test-Interference -Since $startTime -OwnedIds $owned))) {
        Write-Host "BLOCKED: external interference (default-profile harness / foreign instance) during run" -ForegroundColor Yellow
        exit 2
    }
    Write-Host $Message -ForegroundColor Red
    exit 1
}

try {
    New-Item -ItemType Directory -Path $smokeTempDir | Out-Null
    $start1 = @{
        FilePath = $resolvedExe
        PassThru = $true
        RedirectStandardOutput = $outLog
        RedirectStandardError = $errLog
    }
    if ($PSVersionTable.PSVersion.Major -ge 6 -and -not $IsWindows) {
        $start1["RedirectStandardInput"] = "/dev/null"
    }
    $prevSmokeExitOnClose = $env:BCM_SMOKE_EXIT_ON_CLOSE
    $env:BCM_SMOKE_EXIT_ON_CLOSE = "1"
    try {
        $proc = Start-Process @start1
    } finally {
        if ($null -eq $prevSmokeExitOnClose) {
            Remove-Item Env:\BCM_SMOKE_EXIT_ON_CLOSE -ErrorAction SilentlyContinue
        } else {
            $env:BCM_SMOKE_EXIT_ON_CLOSE = $prevSmokeExitOnClose
        }
    }
    Start-Sleep -Seconds $Seconds
    $proc.Refresh()
    $stderrText = if (Test-Path $errLog) { Get-Content -Raw -Encoding UTF8 -Path $errLog } else { "" }
    $hasPanic = [bool]($stderrText -match "panicked at|there is no reactor running|fatal runtime error")

    if ($proc.HasExited) {
        if ($stderrText) { Write-Host $stderrText }
        Exit-FailOrBlocked -Message ("FAIL: Process exited within {0}s (ExitCode={1})" -f $Seconds, $proc.ExitCode) -IsPanic:$hasPanic
    }
    if ($hasPanic) {
        Write-Host $stderrText
        Exit-FailOrBlocked -Message "FAIL: Detected panic in stderr while running." -IsPanic:$true
    }
    Write-Host "PASS: $resolvedExe stayed alive for ${Seconds}s without panic (PID=$($proc.Id))." -ForegroundColor Green

    if ($CheckSecondInstance) {
        $start2 = @{
            FilePath = $resolvedExe
            PassThru = $true
            RedirectStandardOutput = $out2Log
            RedirectStandardError = $err2Log
        }
        if ($PSVersionTable.PSVersion.Major -ge 6 -and -not $IsWindows) {
            $start2["RedirectStandardInput"] = "/dev/null"
        }
        $proc2 = Start-Process @start2
        $deadline = (Get-Date).AddSeconds(10)
        while (-not $proc2.HasExited -and (Get-Date) -lt $deadline) {
            Start-Sleep -Milliseconds 300
            $proc2.Refresh()
        }
        $proc.Refresh()
        $stderr2Text = if (Test-Path $err2Log) { Get-Content -Raw -Encoding UTF8 -Path $err2Log } else { "" }
        $hasPanic2 = [bool]($stderr2Text -match "panicked at|there is no reactor running|fatal runtime error")

        if (-not $proc2.HasExited) {
            Exit-FailOrBlocked -Message "FAIL: Second instance did not hand over and exit within 10s (PID=$($proc2.Id))." -IsPanic:$hasPanic2
        }
        if ($proc2.ExitCode -ne 0) {
            if ($stderr2Text) { Write-Host $stderr2Text }
            Exit-FailOrBlocked -Message "FAIL: Second instance exited with non-zero ExitCode=$($proc2.ExitCode)." -IsPanic:$hasPanic2
        }
        if ($hasPanic2) {
            Write-Host $stderr2Text
            Exit-FailOrBlocked -Message "FAIL: Detected panic in second instance stderr." -IsPanic:$true
        }
        if ($proc.HasExited) {
            Exit-FailOrBlocked -Message "FAIL: First instance exited unexpectedly after second launch (ExitCode=$($proc.ExitCode))."
        }
        Write-Host "PASS: Second instance handed over cleanly (ExitCode=0) while primary PID=$($proc.Id) stayed alive." -ForegroundColor Green
    }
} finally {
    if ($proc2 -and -not $proc2.HasExited) {
        Stop-Process -Id $proc2.Id -Force -ErrorAction SilentlyContinue
    }
    if ($proc -and -not $proc.HasExited) {
        try {
            if ($isWinHost) {
                $null = $proc.CloseMainWindow()
            } else {
                & kill -TERM ([int]$proc.Id) 2>$null | Out-Null
            }
            $null = $proc.WaitForExit(2500)
        } catch {
            # Ignore graceful signal errors before forceful fallback
        }
        $proc.Refresh()
        if (-not $proc.HasExited) {
            Stop-Process -Id $proc.Id -Force -ErrorAction SilentlyContinue
        }
    }
    if ($isWinHost) {
        Start-Sleep -Milliseconds 500
        Get-CimInstance Win32_Process -Filter "Name='msedgewebview2.exe'" -ErrorAction SilentlyContinue |
            Where-Object { $_.CommandLine -match "com\.bcm\.terminal\\EBWebView" } |
            ForEach-Object { Stop-Process -Id $_.ProcessId -Force -ErrorAction SilentlyContinue }
        $waitEnd = (Get-Date).AddSeconds(15)
        while ((Get-Date) -lt $waitEnd) {
            $leftWv = @(Get-CimInstance Win32_Process -Filter "Name='msedgewebview2.exe'" -ErrorAction SilentlyContinue |
                Where-Object { $_.CommandLine -match "com\.bcm\.terminal\\EBWebView" })
            if ($leftWv.Count -eq 0) { break }
            foreach ($rem in $leftWv) {
                Stop-Process -Id ([int]$rem.ProcessId) -Force -ErrorAction SilentlyContinue
            }
            Start-Sleep -Milliseconds 250
        }
        $stillWv = @(Get-CimInstance Win32_Process -Filter "Name='msedgewebview2.exe'" -ErrorAction SilentlyContinue |
            Where-Object { $_.CommandLine -match "com\.bcm\.terminal\\EBWebView" })
        if ($stillWv.Count -gt 0) {
            foreach ($rem in $stillWv) {
                & taskkill /PID ([int]$rem.ProcessId) /T /F 2>$null | Out-Null
            }
            Start-Sleep -Milliseconds 500
            $finalWv = @(Get-CimInstance Win32_Process -Filter "Name='msedgewebview2.exe'" -ErrorAction SilentlyContinue |
                Where-Object { $_.CommandLine -match "com\.bcm\.terminal\\EBWebView" })
            if ($finalWv.Count -gt 0) {
                Write-Warning ("msedgewebview2.exe still holding com.bcm.terminal\EBWebView after 15s cleanup (PID={0})" -f ($finalWv.ProcessId -join ","))
            }
        }
    }
    if ($smokeTempDir -and (Test-Path -LiteralPath $smokeTempDir)) {
        Remove-Item -LiteralPath $smokeTempDir -Recurse -Force -ErrorAction SilentlyContinue
    }
}
exit 0
