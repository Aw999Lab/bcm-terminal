function Test-IsWindowsHost {
    return ($PSVersionTable.PSVersion.Major -lt 6) -or [bool]$IsWindows
}

function Get-UnixProcessTable {
    if (Test-IsWindowsHost) {
        return @()
    }
    $rows = @()
    try {
        $commByPid = @{}
        foreach ($cLine in @(& ps -eo pid=,comm= 2>$null)) {
            if ($cLine -match '^\s*(\d+)\s+(.+?)\s*$') {
                $commByPid[[int]$matches[1]] = $matches[2].Trim()
            }
        }
        $lines = @(& ps -eo pid=,ppid=,args= 2>$null)
        foreach ($line in $lines) {
            if ($line -match '^\s*(\d+)\s+(\d+)\s+(.+?)\s*$') {
                $pidVal = [int]$matches[1]
                $ppidVal = [int]$matches[2]
                $cmdLine = $matches[3]
                $comm = if ($commByPid.ContainsKey($pidVal)) { $commByPid[$pidVal] } else { "" }
                $exeTok = if ($comm -and ($comm -match '^[\\/]')) {
                    $comm
                } elseif ($comm -match '^binance-copy-mo' -and ($cmdLine -match '^(.+?[\\/]binance-copy-monitor)(?:\s|$)')) {
                    $matches[1]
                } elseif ($comm -eq 'pwsh' -and ($cmdLine -match '^(.+?[\\/]pwsh)(?:\s|$)')) {
                    $matches[1]
                } elseif ($cmdLine -match '^"([^"]+)"') {
                    $matches[1]
                } else {
                    ($cmdLine -split '\s+', 2)[0]
                }
                $rows += [pscustomobject]@{
                    ProcessId       = $pidVal
                    ParentProcessId = $ppidVal
                    ProcessName     = $comm
                    CommandLine     = $cmdLine
                    ExecutablePath  = $exeTok
                }
            }
        }
    } catch {
        return @()
    }
    return $rows
}

function Test-BcmProcessName {
    param($Proc)
    if ($null -eq $Proc) { return $false }
    if ($Proc.ProcessName -eq "binance-copy-monitor" -or $Proc.ProcessName -eq "binance-copy-mo") {
        return $true
    }
    try {
        if ($Proc.Path -and ([System.IO.Path]::GetFileNameWithoutExtension($Proc.Path) -eq "binance-copy-monitor")) {
            return $true
        }
    } catch {
        # Ignore inaccessible Path
    }
    return $false
}

function Get-BcmAncestorProcessIds {
    param([int]$StartPid = $PID)

    $ids = New-Object 'System.Collections.Generic.HashSet[int]'
    if (-not (Test-IsWindowsHost)) {
        $unixMap = @{}
        foreach ($row in (Get-UnixProcessTable)) {
            $unixMap[[int]$row.ProcessId] = [int]$row.ParentProcessId
        }
        $currentPid = $StartPid
        for ($depth = 0; $depth -lt 16 -and $currentPid -gt 0; $depth++) {
            if (-not $ids.Add($currentPid)) { break }
            if (-not $unixMap.ContainsKey($currentPid)) { break }
            $currentPid = [int]$unixMap[$currentPid]
        }
        return @($ids)
    }
    $currentPid = $StartPid
    for ($depth = 0; $depth -lt 16 -and $currentPid -gt 0; $depth++) {
        if (-not $ids.Add($currentPid)) { break }
        $procInfo = Get-CimInstance Win32_Process -Filter "ProcessId=$currentPid" -ErrorAction SilentlyContinue
        if (-not $procInfo -or -not $procInfo.ParentProcessId) { break }
        $currentPid = [int]$procInfo.ParentProcessId
    }
    return @($ids)
}

function Test-DogfoodProcessCommandLine {
    param(
        [string]$CommandLine,
        [int]$Port = 0,
        [switch]$DefaultProfileOnly
    )
    if ([string]::IsNullOrWhiteSpace($CommandLine)) {
        return $false
    }
    if ($CommandLine -notmatch "dogfood[\\/](run|launch-smoke|ensure-sandbox)\.ps1|scripts[\\/](smoke-launch|release)\.ps1") {
        return $false
    }
    if ($DefaultProfileOnly) {
        if ($CommandLine -match "dogfood[\\/]ensure-sandbox\.ps1") {
            return $false
        }
        if (($CommandLine -match "dogfood[\\/]launch-smoke\.ps1") -and ($CommandLine -match "(?:^|\s)-Sandbox(?:\s|$)")) {
            return $false
        }
        if (($CommandLine -match "dogfood[\\/]run\.ps1") -and ($CommandLine -notmatch "(?:^|\s)-Installer(?:\s|$)")) {
            return $false
        }
    }
    if ($Port -gt 0 -and ($CommandLine -match "dogfood[\\/](run|launch-smoke|ensure-sandbox)\.ps1") -and ($CommandLine -notmatch "scripts[\\/](smoke-launch|release)\.ps1")) {
        $otherPort = 9333
        if ($CommandLine -match "-Port[:\s]+(\d+)") {
            $otherPort = [int]$matches[1]
        }
        if ($otherPort -ne $Port) {
            return $false
        }
    }
    return $true
}

function Get-CanonicalRepoFamilyRoot {
    param([string]$PathHint = "")
    $base = if (-not [string]::IsNullOrWhiteSpace($PathHint)) {
        $PathHint
    } else {
        Split-Path -Parent (Split-Path -Parent (Split-Path -Parent $PSScriptRoot))
    }
    if ([string]::IsNullOrWhiteSpace($base)) { return "" }
    try {
        $resolved = (Resolve-Path -LiteralPath $base -ErrorAction SilentlyContinue | Select-Object -First 1)
        $full = if ($resolved) { $resolved.Path } else { [System.IO.Path]::GetFullPath($base) }
        if ($full -match '^(.+?)[\\/]\.worktrees(?:[\\/]|$)') {
            return $matches[1]
        }
        return $full.TrimEnd('\', '/')
    } catch {
        return ""
    }
}

function Test-CommandLineMatchesRepoFamily {
    param(
        [string]$CommandLine,
        [string]$CanonicalRoot
    )
    if ([string]::IsNullOrWhiteSpace($CanonicalRoot) -or [string]::IsNullOrWhiteSpace($CommandLine)) {
        return $true
    }
    # If the command line references a rooted path for a scripts/*.ps1 target, ignore unrelated temp-test repos.
    if ($CommandLine -match '(?:^|[\s"''=])((?:[A-Za-z]:[\\/]|/)[^\s"'']+?[\\/]scripts[\\/][^"'']+?\.ps1)') {
        $scriptRef = $matches[1].Replace('/', [System.IO.Path]::DirectorySeparatorChar).Replace('\', [System.IO.Path]::DirectorySeparatorChar)
        $normRoot = $CanonicalRoot.Replace('/', [System.IO.Path]::DirectorySeparatorChar).Replace('\', [System.IO.Path]::DirectorySeparatorChar).TrimEnd([System.IO.Path]::DirectorySeparatorChar) + [System.IO.Path]::DirectorySeparatorChar
        $cmp = if (Test-IsWindowsHost) { [System.StringComparison]::OrdinalIgnoreCase } else { [System.StringComparison]::Ordinal }
        return $scriptRef.StartsWith($normRoot, $cmp)
    }
    return $true
}

function Get-ConcurrentDogfoodProcess {
    param(
        [int]$Port = 0,
        [switch]$DefaultProfileOnly,
        [string]$RepoRoot = ""
    )
    $ancestorIds = Get-BcmAncestorProcessIds -StartPid $PID
    $canonicalRoot = Get-CanonicalRepoFamilyRoot -PathHint $RepoRoot
    if (-not (Test-IsWindowsHost)) {
        return @(Get-UnixProcessTable |
            Where-Object {
                ($ancestorIds -notcontains [int]$_.ProcessId) -and
                ($_.CommandLine -match '^(?:"[^"]*[\\/])?pwsh(?:"|\s|$)|^[^\s]*[\\/]pwsh(?:\s|$)') -and
                (Test-DogfoodProcessCommandLine -CommandLine $_.CommandLine -Port $Port -DefaultProfileOnly:$DefaultProfileOnly) -and
                (Test-CommandLineMatchesRepoFamily -CommandLine $_.CommandLine -CanonicalRoot $canonicalRoot)
            })
    }
    return @(Get-CimInstance Win32_Process -Filter "Name='pwsh.exe' OR Name='powershell.exe'" -ErrorAction SilentlyContinue |
        Where-Object {
            ($ancestorIds -notcontains [int]$_.ProcessId) -and
            (Test-DogfoodProcessCommandLine -CommandLine $_.CommandLine -Port $Port -DefaultProfileOnly:$DefaultProfileOnly) -and
            (Test-CommandLineMatchesRepoFamily -CommandLine $_.CommandLine -CanonicalRoot $canonicalRoot)
        })
}

function Resolve-SystemPwsh {
    if (Test-IsWindowsHost) {
        $preferred = "C:\Program Files\PowerShell\7\pwsh.exe"
        if (Test-Path -LiteralPath $preferred) {
            return $preferred
        }
    } else {
        $unixCands = @($env:PWSH_BIN, "/opt/homebrew/bin/pwsh", "/usr/local/bin/pwsh") | Where-Object { -not [string]::IsNullOrWhiteSpace($_) }
        foreach ($cand in $unixCands) {
            if (Test-Path -LiteralPath $cand) { return $cand }
        }
    }
    $nonCodex = Get-Command pwsh -All -ErrorAction SilentlyContinue |
        Where-Object { $_.Source -notmatch 'CodexTools|OpenAI' } |
        Select-Object -First 1
    if ($nonCodex) { return $nonCodex.Source }
    $anyPwsh = Get-Command pwsh -ErrorAction SilentlyContinue | Select-Object -First 1
    if ($anyPwsh) { return $anyPwsh.Source }
    if (Test-IsWindowsHost) {
        return (Get-Command powershell).Source
    }
    throw "pwsh executable not found on PATH"
}

function Resolve-SystemNode {
    if (Test-IsWindowsHost) {
        $preferred = "C:\Program Files\nodejs\node.exe"
        if (Test-Path -LiteralPath $preferred) {
            return $preferred
        }
    }
    $nonCodex = Get-Command node -All -ErrorAction SilentlyContinue |
        Where-Object { $_.Source -notmatch 'CodexTools|OpenAI' } |
        Select-Object -First 1
    if ($nonCodex) { return $nonCodex.Source }
    return (Get-Command node).Source
}

function Resolve-SystemNpm {
    param([string]$NodePath = "")
    $npmBinName = if (Test-IsWindowsHost) { "npm.cmd" } else { "npm" }
    if (-not [string]::IsNullOrWhiteSpace($NodePath)) {
        $nodeDir = Split-Path -Parent $NodePath
        $siblingNpm = Join-Path $nodeDir $npmBinName
        if (Test-Path -LiteralPath $siblingNpm) {
            return $siblingNpm
        }
    }
    if (Test-IsWindowsHost) {
        $preferred = "C:\Program Files\nodejs\npm.cmd"
        if (Test-Path -LiteralPath $preferred) {
            return $preferred
        }
    }
    $nonCodex = Get-Command $npmBinName -All -ErrorAction SilentlyContinue |
        Where-Object { $_.Source -notmatch 'CodexTools|OpenAI' } |
        Select-Object -First 1
    if ($nonCodex) { return $nonCodex.Source }
    $fallback = Get-Command npm -ErrorAction SilentlyContinue | Select-Object -First 1
    if ($fallback) { return $fallback.Source }
    return $null
}

function Find-PlaywrightCoreDir {
    param([Parameter(Mandatory = $true)][string]$RepoRoot)

    $candidates = @($RepoRoot)
    if ($RepoRoot -match '[\\/]\.worktrees[\\/]') {
        $mainRoot = ($RepoRoot -split '[\\/]\.worktrees[\\/]')[0]
        if ($mainRoot -and ($candidates -notcontains $mainRoot)) {
            $candidates += $mainRoot
        }
    }

    foreach ($root in $candidates) {
        $pwDir = [System.IO.Path]::Combine($root, "node_modules", "playwright-core")
        $pwPkg = Join-Path $pwDir "package.json"
        if (Test-Path -LiteralPath $pwPkg) {
            return $pwDir
        }
    }
    return $null
}

function Test-NodeModuleMissingError {
    param([string]$OutputText = "")
    return [bool]($OutputText -match 'ERR_MODULE_NOT_FOUND|Cannot find package|Cannot find module')
}

function Ensure-DogfoodNodeDeps {
    param(
        [Parameter(Mandatory = $true)][string]$RepoRoot,
        [string]$NodePath = ""
    )

    if (Find-PlaywrightCoreDir -RepoRoot $RepoRoot) {
        return $true
    }

    if ($env:BCM_DOGFOOD_NO_NPM_INSTALL -eq "1") {
        return $false
    }

    $installRoot = $RepoRoot
    if ($RepoRoot -match '[\\/]\.worktrees[\\/]') {
        $mainRoot = ($RepoRoot -split '[\\/]\.worktrees[\\/]')[0]
        if ($mainRoot -and (Test-Path -LiteralPath (Join-Path $mainRoot "package.json"))) {
            $installRoot = $mainRoot
        }
    }

    if (-not (Test-Path -LiteralPath (Join-Path $installRoot "package.json"))) {
        return $false
    }

    $npmCmd = Resolve-SystemNpm -NodePath $NodePath
    if (-not $npmCmd) {
        return $false
    }

    $npmArgs = if (Test-Path -LiteralPath (Join-Path $installRoot "package-lock.json")) {
        @("ci", "--no-audit", "--no-fund")
    } else {
        @("install", "--no-audit", "--no-fund")
    }

    Write-Host "==> Restoring missing dogfood dependency 'playwright-core' via npm..." -ForegroundColor Yellow
    $mutexName = if (-not [string]::IsNullOrWhiteSpace($env:BCM_DOGFOOD_NPM_MUTEX)) {
        $env:BCM_DOGFOOD_NPM_MUTEX.Trim()
    } else {
        "Global\BCM_DOGFOOD_NPM_DEPS_LOCK"
    }
    $createdNew = $false
    $npmMutex = New-Object System.Threading.Mutex($false, $mutexName, [ref]$createdNew)
    $acquired = $false
    try {
        try {
            $acquired = $npmMutex.WaitOne(120000)
        } catch [System.Threading.AbandonedMutexException] {
            $acquired = $true
        }
        if (-not $acquired) {
            Write-Warning ("Timed out waiting for {0} while restoring playwright-core." -f $mutexName)
            return [bool](Find-PlaywrightCoreDir -RepoRoot $RepoRoot)
        }
        if (Find-PlaywrightCoreDir -RepoRoot $RepoRoot) {
            return $true
        }
        Push-Location $installRoot
        try {
            & $npmCmd @npmArgs | Out-Null
            if ($LASTEXITCODE -ne 0) {
                Write-Warning ("npm {0} exited with code {1} while restoring playwright-core." -f ($npmArgs -join ' '), $LASTEXITCODE)
            }
        } catch {
            Write-Warning ("Failed to restore playwright-core via npm: {0}" -f $_)
        } finally {
            Pop-Location
        }
    } finally {
        if ($acquired) {
            try { $npmMutex.ReleaseMutex() } catch {}
        }
        $npmMutex.Dispose()
    }

    return [bool](Find-PlaywrightCoreDir -RepoRoot $RepoRoot)
}

function Get-SandboxInstancePath {
    param(
        [string]$RepoRoot,
        [int]$Port = 9333
    )
    if ($Port -gt 0 -and $Port -ne 9333) {
        return ([System.IO.Path]::Combine($RepoRoot, "dogfood-runs", ("sandbox-instance-{0}.json" -f $Port)))
    }
    return ([System.IO.Path]::Combine($RepoRoot, "dogfood-runs", "sandbox-instance.json"))
}

function Get-SandboxInstance {
    param(
        [string]$RepoRoot,
        [int]$Port = 9333
    )
    $instPath = Get-SandboxInstancePath -RepoRoot $RepoRoot -Port $Port
    if (-not (Test-Path -LiteralPath $instPath)) {
        return $null
    }
    try {
        return (Get-Content -LiteralPath $instPath -Raw -Encoding UTF8 | ConvertFrom-Json)
    } catch {
        Write-Warning ("Failed to parse sandbox instance metadata at '{0}': {1}" -f $instPath, $_)
        return $null
    }
}

function Get-AllSandboxInstances {
    param([string]$RepoRoot)
    $runsDir = Join-Path $RepoRoot "dogfood-runs"
    if (-not (Test-Path -LiteralPath $runsDir)) {
        return @()
    }
    $out = @()
    $files = @(Get-ChildItem -LiteralPath $runsDir -Filter "sandbox-instance*.json" -File -ErrorAction SilentlyContinue)
    foreach ($f in $files) {
        try {
            $parsed = Get-Content -LiteralPath $f.FullName -Raw -Encoding UTF8 | ConvertFrom-Json
            if ($parsed) { $out += $parsed }
        } catch {
            # Ignore transient/corrupt instance file
        }
    }
    return $out
}

function Test-SandboxInstanceMatches {
    param(
        $Instance,
        [string]$ExePath,
        [int]$Port
    )
    if ($null -eq $Instance) { return $false }
    if ($Instance.port -and ([int]$Instance.port -ne $Port)) { return $false }
    if ([string]::IsNullOrWhiteSpace([string]$Instance.exe_path) -or [string]::IsNullOrWhiteSpace($ExePath)) {
        return $false
    }
    try {
        $normInst = [System.IO.Path]::GetFullPath([string]$Instance.exe_path).TrimEnd('\', '/')
        $normReq = [System.IO.Path]::GetFullPath($ExePath).TrimEnd('\', '/')
        return $normInst.Equals($normReq, [System.StringComparison]::OrdinalIgnoreCase)
    } catch {
        return $false
    }
}

function Get-SandboxProcess {
    param(
        [string]$RepoRoot,
        [int]$Port = 9333
    )
    $rec = Get-SandboxInstance -RepoRoot $RepoRoot -Port $Port
    if (-not $rec) { return $null }
    try {
        if (-not $rec.pid) { return $null }
        $proc = Get-Process -Id ([int]$rec.pid) -ErrorAction SilentlyContinue
        if ($proc -and -not $proc.HasExited) {
            if (Test-BcmProcessName -Proc $proc) {
                return $proc
            }
            if (-not (Test-IsWindowsHost)) {
                $unixHit = Get-UnixProcessTable | Where-Object {
                    [int]$_.ProcessId -eq [int]$rec.pid -and
                    $rec.exe_path -and
                    ($_.CommandLine -like "*$([string]$rec.exe_path)*")
                } | Select-Object -First 1
                if ($unixHit) { return $proc }
            }
        }
    } catch {
        return $null
    }
    return $null
}

function Write-Utf8Atomic {
    param(
        [Parameter(Mandatory = $true)][string]$Path,
        [Parameter(Mandatory = $true)][string]$Content
    )
    $parent = Split-Path -Parent $Path
    if ($parent) { New-Item -ItemType Directory -Force -Path $parent | Out-Null }
    $tmp = "{0}.tmp.{1}.{2}" -f $Path, $PID, ([Guid]::NewGuid().ToString("N").Substring(0, 8))
    $utf8NoBom = [System.Text.UTF8Encoding]::new($false)
    try {
        [System.IO.File]::WriteAllText($tmp, $Content, $utf8NoBom)
        $bytes = [System.IO.File]::ReadAllBytes($tmp)
        if ($bytes.Length -eq 0 -or (@($bytes | Where-Object { $_ -eq 0 }).Count -gt 0)) {
            throw "Refusing atomic write to ${Path}: empty or NUL bytes detected."
        }
        if ($Path -match '\.json$') {
            try {
                $null = ($Content | ConvertFrom-Json -ErrorAction Stop)
            } catch {
                throw "Refusing atomic JSON write to ${Path}: invalid JSON ($($_))"
            }
        }
        Move-Item -LiteralPath $tmp -Destination $Path -Force
    } finally {
        if (Test-Path -LiteralPath $tmp) {
            Remove-Item -LiteralPath $tmp -Force -ErrorAction SilentlyContinue
        }
    }
}

function Write-SandboxInstance {
    param(
        [string]$RepoRoot,
        [int]$ProcessId,
        [int]$Port,
        [string]$ExePath,
        [string]$StdoutLog = "",
        [string]$StderrLog = "",
        [int]$BridgePort = 0,
        [string]$BridgeToken = ""
    )
    $instPath = Get-SandboxInstancePath -RepoRoot $RepoRoot -Port $Port
    $payload = [ordered]@{
        pid = $ProcessId
        port = $Port
        exe_path = $ExePath
        started_at = (Get-Date).ToUniversalTime().ToString("o")
    }
    if (-not [string]::IsNullOrWhiteSpace($StdoutLog)) {
        $payload["stdout_log"] = $StdoutLog
    }
    if (-not [string]::IsNullOrWhiteSpace($StderrLog)) {
        $payload["stderr_log"] = $StderrLog
    }
    if ($BridgePort -gt 0) {
        $payload["bridge_port"] = $BridgePort
    }
    if (-not [string]::IsNullOrWhiteSpace($BridgeToken)) {
        $payload["bridge_token"] = $BridgeToken
    }
    Write-Utf8Atomic -Path $instPath -Content ($payload | ConvertTo-Json)
}

function Test-SandboxBridgeListening {
    param(
        [int]$Port = 9333,
        [string]$RepoRoot = "",
        [string]$Token = ""
    )
    $resolvedToken = if (-not [string]::IsNullOrWhiteSpace($Token)) {
        $Token.Trim()
    } elseif (-not [string]::IsNullOrWhiteSpace($env:BCM_SANDBOX_BRIDGE_TOKEN)) {
        $env:BCM_SANDBOX_BRIDGE_TOKEN.Trim()
    } elseif (-not [string]::IsNullOrWhiteSpace($RepoRoot)) {
        $inst = Get-SandboxInstance -RepoRoot $RepoRoot -Port $Port
        if ($inst -and $inst.bridge_token) { ([string]$inst.bridge_token).Trim() } else { "" }
    } else {
        ""
    }
    if ([string]::IsNullOrWhiteSpace($resolvedToken)) {
        return $false
    }
    try {
        $resp = Invoke-RestMethod -Uri "http://127.0.0.1:$Port/health" -Headers @{ "X-BCM-Bridge-Token" = $resolvedToken } -TimeoutSec 2
        return ($null -ne $resp -and [bool]$resp.ok)
    } catch {
        return $false
    }
}

function ConvertTo-UtcDateTime {
    param($Value)
    if ($null -eq $Value) { return $null }
    if ($Value -is [DateTimeOffset]) { return $Value.UtcDateTime }
    if ($Value -is [DateTime]) {
        if ($Value.Kind -eq [DateTimeKind]::Unspecified) {
            return [DateTime]::SpecifyKind($Value, [DateTimeKind]::Utc)
        }
        return $Value.ToUniversalTime()
    }
    $s = [string]$Value
    if ([string]::IsNullOrWhiteSpace($s)) { return $null }
    $dto = [DateTimeOffset]::MinValue
    if ($s -match '(Z|[+-]\d{2}:?\d{2}|[+-]\d{4})$') {
        if ([DateTimeOffset]::TryParse($s, [System.Globalization.CultureInfo]::InvariantCulture, [System.Globalization.DateTimeStyles]::None, [ref]$dto)) {
            return $dto.UtcDateTime
        }
    } else {
        if ([DateTimeOffset]::TryParse($s, [System.Globalization.CultureInfo]::InvariantCulture, [System.Globalization.DateTimeStyles]::AssumeUniversal -bor [System.Globalization.DateTimeStyles]::AdjustToUniversal, [ref]$dto)) {
            return $dto.UtcDateTime
        }
    }
    return $null
}

function Get-RecentCrashEvents {
    param(
        [string]$TargetExeName = "binance-copy-monitor.exe",
        [datetime]$Since = (Get-Date).AddMinutes(-15),
        [string]$DiagnosticReportsDir = ""
    )
    $overrideDir = if (-not [string]::IsNullOrWhiteSpace($DiagnosticReportsDir)) {
        $DiagnosticReportsDir
    } elseif (-not [string]::IsNullOrWhiteSpace($env:BCM_DIAGNOSTIC_REPORTS_DIR)) {
        $env:BCM_DIAGNOSTIC_REPORTS_DIR
    } else {
        ""
    }
    $isNonWin = ($PSVersionTable.PSVersion.Major -ge 6 -and -not $IsWindows)
    if (-not [string]::IsNullOrWhiteSpace($overrideDir) -or $isNonWin) {
        $isMac = ($PSVersionTable.PSVersion.Major -ge 6) -and [bool]$IsMacOS
        if ([string]::IsNullOrWhiteSpace($overrideDir) -and -not $isMac) {
            return @()
        }
        $diagDir = if (-not [string]::IsNullOrWhiteSpace($overrideDir)) {
            $overrideDir
        } elseif (-not [string]::IsNullOrWhiteSpace($env:HOME)) {
            [System.IO.Path]::Combine($env:HOME, "Library", "Logs", "DiagnosticReports")
        } else {
            ""
        }
        if ([string]::IsNullOrWhiteSpace($diagDir) -or -not (Test-Path -LiteralPath $diagDir)) {
            return @()
        }
        $sinceUtc = $Since.ToUniversalTime()
        $targetStem = if ($TargetExeName) { [System.IO.Path]::GetFileNameWithoutExtension($TargetExeName) } else { "" }
        $events = @()
        try {
            $ipsFiles = @(Get-ChildItem -LiteralPath $diagDir -Filter "*.ips" -File -ErrorAction SilentlyContinue |
                Where-Object { $_.LastWriteTimeUtc -ge $sinceUtc } |
                Sort-Object LastWriteTimeUtc -Descending)
            foreach ($f in $ipsFiles) {
                if ($events.Count -ge 5) { break }
                try {
                    $rawText = [System.IO.File]::ReadAllText($f.FullName, [System.Text.Encoding]::UTF8)
                    if ([string]::IsNullOrWhiteSpace($rawText)) { continue }
                    $lines = $rawText -split "`r?`n", 2
                    $hdr = $lines[0] | ConvertFrom-Json -ErrorAction Stop
                    $body = $null
                    if ($lines.Count -gt 1 -and -not [string]::IsNullOrWhiteSpace($lines[1])) {
                        try { $body = $lines[1] | ConvertFrom-Json -ErrorAction SilentlyContinue } catch { $body = $null }
                    }
                    $tsUtc = $f.LastWriteTimeUtc
                    $rawTs = if ($hdr -and $hdr.timestamp) { $hdr.timestamp } elseif ($body -and $body.captureTime) { $body.captureTime } else { $null }
                    $parsedTs = ConvertTo-UtcDateTime -Value $rawTs
                    if ($null -ne $parsedTs) {
                        $tsUtc = $parsedTs
                    }
                    if ($tsUtc -lt $sinceUtc) { continue }

                    $candidates = @(
                        $(if ($hdr -and $hdr.app_name) { [string]$hdr.app_name } else { "" }),
                        $(if ($hdr -and $hdr.name) { [string]$hdr.name } else { "" }),
                        $(if ($body -and $body.procName) { [string]$body.procName } else { "" }),
                        $f.BaseName
                    ) | Where-Object { -not [string]::IsNullOrWhiteSpace($_) }
                    $matched = $false
                    foreach ($cand in $candidates) {
                        if (
                            $cand -match '(?i)^(?:binance-copy-monitor|BCM Terminal|com\.apple\.WebKit\.WebContent|WebKit\.WebContent)(?:[-_.]|$)' -or
                            ($targetStem -and $cand -match ("(?i)^" + [regex]::Escape($targetStem) + "(?:[-_.]|$)"))
                        ) {
                            $matched = $true
                            break
                        }
                    }
                    if (-not $matched) { continue }

                    $procLabel = if ($body -and $body.procName) { [string]$body.procName } elseif ($hdr -and $hdr.app_name) { [string]$hdr.app_name } elseif ($hdr -and $hdr.name) { [string]$hdr.name } else { $f.BaseName }
                    $bugType = if ($hdr -and $hdr.bug_type) { [string]$hdr.bug_type } else { "unknown" }
                    $detailParts = [System.Collections.Generic.List[string]]::new()
                    if ($body -and $body.exception) {
                        $excType = if ($body.exception.type) { [string]$body.exception.type } else { "" }
                        $excSig = if ($body.exception.signal) { [string]$body.exception.signal } else { "" }
                        if ($excType -or $excSig) {
                            $detailParts.Add(("{0} {1}" -f $excType, $excSig).Trim())
                        }
                    }
                    if ($body -and $body.termination) {
                        $termNs = if ($body.termination.namespace) { [string]$body.termination.namespace } else { "" }
                        $termInd = if ($body.termination.indicator) { [string]$body.termination.indicator } else { "" }
                        if ($termNs -or $termInd) {
                            $detailParts.Add(("termination={0}" -f (@($termNs, $termInd) | Where-Object { $_ }) -join "/"))
                        }
                    }
                    $detailSummary = if ($detailParts.Count -gt 0) { $detailParts -join ", " } else { "crash report" }
                    $events += ("[{0}] DiagnosticReport ({1}, bug_type={2}): {3} ({4})" -f $tsUtc.ToString("o"), $procLabel, $bugType, $detailSummary, $f.Name)
                } catch {
                    Write-Warning ("Get-RecentCrashEvents failed to parse {0}: {1}" -f $f.Name, $_)
                }
            }
        } catch {
            Write-Warning ("Get-RecentCrashEvents macOS scan failed: {0}" -f $_)
        }
        return $events
    }
    $events = @()
    try {
        $raw = Get-WinEvent -FilterHashtable @{
            LogName = 'Application'
            StartTime = $Since
        } -ErrorAction SilentlyContinue | Where-Object {
            ($_.ProviderName -in @('Application Error', 'Windows Error Reporting', '.NET Runtime')) -and
            ($_.Message -match [regex]::Escape($TargetExeName) -or $_.Message -match 'binance-copy-monitor')
        } | Select-Object -First 5
        foreach ($ev in $raw) {
            $events += "[$($ev.TimeCreated.ToString('o'))] $($ev.ProviderName) (Id=$($ev.Id)): $($ev.Message -replace '\s+', ' ')"
        }
    } catch {
        Write-Warning ("Get-RecentCrashEvents failed: {0}" -f $_)
    }
    return $events
}

function Get-SandboxExitDiagnostics {
    param(
        [Parameter(Mandatory = $true)][string]$RepoRoot,
        [int]$Port = 9333
    )
    $inst = Get-SandboxInstance -RepoRoot $RepoRoot -Port $Port
    $lastPid = if ($inst -and $inst.pid) { [int]$inst.pid } else { 0 }
    $exePath = if ($inst -and $inst.exe_path) { [string]$inst.exe_path } else { "" }
    $stderrPath = if ($inst -and ($inst.PSObject.Properties.Name -contains 'stderr_log')) { [string]$inst.stderr_log } else { "" }
    $stdoutPath = if ($inst -and ($inst.PSObject.Properties.Name -contains 'stdout_log')) { [string]$inst.stdout_log } else { "" }

    $panicPattern = "panicked at|there is no reactor running|fatal runtime error"
    $stderrFull = ""
    $stderrTail = ""
    $panicSnippet = ""
    if ($stderrPath -and (Test-Path -LiteralPath $stderrPath)) {
        try {
            $stderrFull = [string](Get-Content -LiteralPath $stderrPath -Raw -Encoding UTF8 -ErrorAction SilentlyContinue)
            $errLines = @($stderrFull -split "`r?`n" | Where-Object { -not [string]::IsNullOrWhiteSpace($_) })
            if ($errLines.Count -gt 0) {
                $panicIdx = -1
                for ($idx = $errLines.Count - 1; $idx -ge 0; $idx--) {
                    if ($errLines[$idx] -match $panicPattern) {
                        $panicIdx = $idx
                        break
                    }
                }
                if ($panicIdx -ge 0) {
                    $panicSnippet = $errLines[$panicIdx].Trim()
                }
                $tailStart = [Math]::Max(0, $errLines.Count - 20)
                $stderrTail = ($errLines[$tailStart..($errLines.Count - 1)] -join " | ").Trim()
            }
        } catch {
            Write-Warning ("Failed to read sandbox stderr log: {0}" -f $_)
        }
    }
    $stdoutTail = ""
    if ($stdoutPath -and (Test-Path -LiteralPath $stdoutPath)) {
        try {
            $stdoutTail = ((Get-Content -LiteralPath $stdoutPath -Tail 12 -Encoding UTF8 -ErrorAction SilentlyContinue) -join " | ").Trim()
        } catch {
            Write-Warning ("Failed to read sandbox stdout log: {0}" -f $_)
        }
    }

    $hasPanic = [bool]($stderrFull -match $panicPattern)
    $since = (Get-Date).AddMinutes(-15)
    if ($inst -and $inst.started_at) {
        $parsedStart = ConvertTo-UtcDateTime -Value $inst.started_at
        if ($null -ne $parsedStart) {
            $since = $parsedStart.ToLocalTime().AddSeconds(-5)
        } else {
            Write-Warning ("Failed to parse sandbox started_at: {0}" -f $inst.started_at)
        }
    }
    $exeName = if ($exePath) { [System.IO.Path]::GetFileName($exePath) } else { "binance-copy-monitor.exe" }
    $winEvents = @(Get-RecentCrashEvents -TargetExeName $exeName -Since $since)
    $hasCrash = ($winEvents.Count -gt 0)

    $parts = [System.Collections.Generic.List[string]]::new()
    $parts.Add(("Sandbox process exited during/after scenarios (port={0})" -f $Port))
    if ($hasPanic) { $parts.Add("PanicDetected=true") }
    if ($panicSnippet -and (-not $stderrTail.Contains($panicSnippet))) {
        $clippedPanic = if ($panicSnippet.Length -gt 300) { $panicSnippet.Substring(0, 300) } else { $panicSnippet }
        $parts.Add(("Panic: {0}" -f $clippedPanic))
    }
    if ($stderrTail) {
        $clippedErr = if ($stderrTail.Length -gt 600) { $stderrTail.Substring($stderrTail.Length - 600) } else { $stderrTail }
        $parts.Add(("Stderr: {0}" -f $clippedErr))
    }
    if ($stdoutTail) {
        $clippedOut = if ($stdoutTail.Length -gt 350) { $stdoutTail.Substring($stdoutTail.Length - 350) } else { $stdoutTail }
        $parts.Add(("Stdout: {0}" -f $clippedOut))
    }
    if ($winEvents.Count -gt 0) {
        $evLabel = if (Test-IsWindowsHost) { "WindowsEventLogs" } else { "CrashReports" }
        $parts.Add(("{0}: {1}" -f $evLabel, ($winEvents -join " ; ")))
    }

    return [pscustomobject]@{
        LastPid = $lastPid
        Port = $Port
        HasPanic = $hasPanic
        HasCrash = $hasCrash
        StderrTail = $stderrTail
        StdoutTail = $stdoutTail
        WindowsEventLogs = $winEvents
        Summary = ($parts -join " | ")
    }
}

function Stop-SandboxProcess {
    param(
        [Parameter(Mandatory = $true)][string]$RepoRoot,
        [int]$Port = 9333,
        [int]$WaitSeconds = 15,
        [int]$TargetPid = 0,
        [scriptblock]$CheckAliveOverride = $null
    )
    $isWinHost = Test-IsWindowsHost
    $rec = Get-SandboxInstance -RepoRoot $RepoRoot -Port $Port
    $targetPids = New-Object 'System.Collections.Generic.HashSet[int]'
    if ($TargetPid -gt 0) {
        $tpProc = Get-Process -Id $TargetPid -ErrorAction SilentlyContinue
        if ($tpProc -and -not $tpProc.HasExited) {
            $isBcm = (Test-BcmProcessName -Proc $tpProc) -or ((-not $isWinHost) -and $rec -and ([int]$rec.pid -eq $TargetPid))
            if ($isBcm) {
                [void]$targetPids.Add($TargetPid)
                Stop-Process -Id $TargetPid -Force -ErrorAction SilentlyContinue
            }
        }
    }
    $proc = Get-SandboxProcess -RepoRoot $RepoRoot -Port $Port
    if ($proc -and ($Port -eq 9333 -or ($null -eq $rec) -or ($rec.port -eq $Port))) {
        [void]$targetPids.Add([int]$proc.Id)
        Stop-Process -Id $proc.Id -Force -ErrorAction SilentlyContinue
    }
    if ($Port -eq 9333) {
        foreach ($orphan in (Get-SandboxExeProcesses -RepoRoot $RepoRoot)) {
            [void]$targetPids.Add([int]$orphan.ProcessId)
            Stop-Process -Id ([int]$orphan.ProcessId) -Force -ErrorAction SilentlyContinue
        }
    }

    $wvPattern = "dogfood-runs[\\/]webview2-{0}(?:[\\/\s`"']|$)" -f $Port
    $wvProcs = if ($isWinHost) {
        @(Get-CimInstance Win32_Process -Filter "Name='msedgewebview2.exe'" -ErrorAction SilentlyContinue |
            Where-Object { $_.CommandLine -match $wvPattern })
    } else {
        @()
    }
    foreach ($wv in $wvProcs) {
        if ($Port -ne 9333 -and $wv.ParentProcessId) {
            $parentCim = Get-CimInstance Win32_Process -Filter ("ProcessId={0}" -f [int]$wv.ParentProcessId) -ErrorAction SilentlyContinue
            if ($parentCim -and $parentCim.Name -eq "binance-copy-monitor.exe" -and (Test-SandboxExePath -ExecutablePath $parentCim.ExecutablePath -RepoRoot $RepoRoot)) {
                [void]$targetPids.Add([int]$parentCim.ProcessId)
                Stop-Process -Id ([int]$parentCim.ProcessId) -Force -ErrorAction SilentlyContinue
            }
        }
        [void]$targetPids.Add([int]$wv.ProcessId)
        Stop-Process -Id ([int]$wv.ProcessId) -Force -ErrorAction SilentlyContinue
    }

    $inspectAlive = {
        param([int]$CheckPort, [System.Collections.Generic.HashSet[int]]$KnownPids, [string]$Pattern)
        if ($null -ne $CheckAliveOverride) {
            return (& $CheckAliveOverride $CheckPort $KnownPids)
        }
        $apps = if ($KnownPids.Count -gt 0) {
            @(Get-Process -ErrorAction SilentlyContinue |
                Where-Object { $KnownPids.Contains([int]$_.Id) -and -not $_.HasExited })
        } else { @() }
        $wvs = if (Test-IsWindowsHost) {
            @(Get-CimInstance Win32_Process -Filter "Name='msedgewebview2.exe'" -ErrorAction SilentlyContinue |
                Where-Object { $_.CommandLine -match $Pattern })
        } else {
            @()
        }
        return [pscustomobject]@{
            AliveApp = $apps
            AliveWv = $wvs
        }
    }

    $initial = & $inspectAlive $Port $targetPids $wvPattern
    if ($targetPids.Count -eq 0 -and $initial.AliveApp.Count -eq 0 -and $initial.AliveWv.Count -eq 0) {
        return
    }

    # Wait until sandbox & WebView2 processes fully release EBWebView file locks before relaunching
    $deadline = (Get-Date).AddSeconds([Math]::Max(1, $WaitSeconds))
    $state = $initial
    while ((Get-Date) -lt $deadline) {
        $state = & $inspectAlive $Port $targetPids $wvPattern
        if ($state.AliveApp.Count -eq 0 -and $state.AliveWv.Count -eq 0) {
            return
        }
        foreach ($remApp in $state.AliveApp) {
            Stop-Process -Id ([int]$remApp.Id) -Force -ErrorAction SilentlyContinue
        }
        foreach ($remWv in $state.AliveWv) {
            Stop-Process -Id ([int]$remWv.ProcessId) -Force -ErrorAction SilentlyContinue
        }
        Start-Sleep -Milliseconds 200
    }

    # Final escalation pass with taskkill /T /F (Windows) or kill -KILL (Unix) and strict post-timeout verification
    $state = & $inspectAlive $Port $targetPids $wvPattern
    if ($state.AliveApp.Count -gt 0 -or $state.AliveWv.Count -gt 0) {
        if ($null -eq $CheckAliveOverride) {
            foreach ($remApp in $state.AliveApp) {
                if ($isWinHost) {
                    & taskkill /PID ([int]$remApp.Id) /T /F 2>$null | Out-Null
                } else {
                    & kill -KILL ([int]$remApp.Id) 2>$null | Out-Null
                }
            }
            foreach ($remWv in $state.AliveWv) {
                if ($isWinHost) {
                    & taskkill /PID ([int]$remWv.ProcessId) /T /F 2>$null | Out-Null
                } else {
                    & kill -KILL ([int]$remWv.ProcessId) 2>$null | Out-Null
                }
            }
            Start-Sleep -Milliseconds 500
            $state = & $inspectAlive $Port $targetPids $wvPattern
        }
        if ($state.AliveApp.Count -gt 0 -or $state.AliveWv.Count -gt 0) {
            $appIds = (@($state.AliveApp | ForEach-Object { $_.Id }) -join ',')
            $wvIds = (@($state.AliveWv | ForEach-Object { $_.ProcessId }) -join ',')
            throw "Stop-SandboxProcess timed out after ${WaitSeconds}s waiting for sandbox locks to release (app PIDs=[$appIds], msedgewebview2 PIDs=[$wvIds])"
        }
    }
}

function Test-SandboxExePath {
    param(
        [string]$ExecutablePath,
        [Parameter(Mandatory = $true)][string]$RepoRoot
    )
    if ([string]::IsNullOrWhiteSpace($ExecutablePath) -or [string]::IsNullOrWhiteSpace($RepoRoot)) {
        return $false
    }
    try {
        $binRoot = [System.IO.Path]::GetFullPath(([System.IO.Path]::Combine($RepoRoot, "dogfood-runs", "bin"))).TrimEnd('\', '/') + [System.IO.Path]::DirectorySeparatorChar
        $normExe = [System.IO.Path]::GetFullPath($ExecutablePath)
        return $normExe.StartsWith($binRoot, [StringComparison]::OrdinalIgnoreCase)
    } catch {
        return $false
    }
}

function Test-UnixProcessHasSandboxEnv {
    param([int]$ProcessId)
    if (Test-IsWindowsHost -or $ProcessId -le 0) { return $false }
    try {
        $procEnvPath = "/proc/$ProcessId/environ"
        if (Test-Path -LiteralPath $procEnvPath) {
            $rawEnv = [System.IO.File]::ReadAllText($procEnvPath, [System.Text.Encoding]::UTF8)
            return ($rawEnv -match '(?:^|\0)BCM_PROFILE=dogfood')
        }
        $psEnv = (& ps eww -p $ProcessId 2>$null | Out-String)
        return ($psEnv -match '\bBCM_PROFILE=dogfood')
    } catch {
        return $false
    }
}

function Get-SandboxExeProcesses {
    param([Parameter(Mandatory = $true)][string]$RepoRoot)
    $knownInstPids = New-Object 'System.Collections.Generic.HashSet[int]'
    foreach ($inst in (Get-AllSandboxInstances -RepoRoot $RepoRoot)) {
        if ($inst.pid) { [void]$knownInstPids.Add([int]$inst.pid) }
    }
    if (-not (Test-IsWindowsHost)) {
        return @(Get-UnixProcessTable |
            Where-Object {
                (Test-SandboxExePath -ExecutablePath $_.ExecutablePath -RepoRoot $RepoRoot) -or
                ($knownInstPids.Contains([int]$_.ProcessId)) -or
                (($_.ExecutablePath -match '(?:^|[\\/])binance-copy-monitor$') -and (Test-UnixProcessHasSandboxEnv -ProcessId ([int]$_.ProcessId)))
            })
    }
    $wvParentIds = New-Object 'System.Collections.Generic.HashSet[int]'
    foreach ($wv in @(Get-CimInstance Win32_Process -Filter "Name='msedgewebview2.exe'" -ErrorAction SilentlyContinue |
        Where-Object { $_.CommandLine -match 'dogfood-runs[\\/]webview2-\d+' })) {
        if ($wv.ParentProcessId) { [void]$wvParentIds.Add([int]$wv.ParentProcessId) }
    }
    return @(Get-CimInstance Win32_Process -Filter "Name='binance-copy-monitor.exe'" -ErrorAction SilentlyContinue |
        Where-Object {
            (Test-SandboxExePath -ExecutablePath $_.ExecutablePath -RepoRoot $RepoRoot) -or
            ($knownInstPids.Contains([int]$_.ProcessId)) -or
            ($wvParentIds.Contains([int]$_.ProcessId))
        })
}

function Test-AiUserLockFileRecent {
    param(
        [Parameter(Mandatory = $true)][string]$LockPath,
        [Parameter(Mandatory = $true)][int]$MaxAgeMinutes
    )
    try {
        if (-not (Test-Path -LiteralPath $LockPath)) {
            return $false
        }
        $item = Get-Item -LiteralPath $LockPath -Force -ErrorAction Stop
        $fileAgeMin = ((Get-Date).ToUniversalTime() - $item.LastWriteTimeUtc).TotalMinutes
        return ($fileAgeMin -ge -5 -and $fileAgeMin -le $MaxAgeMinutes)
    } catch [System.Management.Automation.ItemNotFoundException], [System.IO.FileNotFoundException], [System.IO.DirectoryNotFoundException] {
        return $false
    } catch {
        Write-Warning ("AI-USER-LOCK-STAT-WARN: failed to inspect lock file mtime ({0}); treating as non-recent" -f $_)
        return $false
    }
}

function Test-AiUserLockActive {
    param(
        [Parameter(Mandatory = $true)][string]$RepoRoot,
        [int]$MaxAgeMinutes = 30
    )
    $lockPath = Join-Path (Join-Path (Join-Path $RepoRoot "dogfood-runs") "ai-user") ".ai-user.lock"
    if (-not (Test-Path -LiteralPath $lockPath)) {
        return $false
    }
    $rawLockText = $null
    $lastReadErr = $null
    for ($readAttempt = 1; $readAttempt -le 3; $readAttempt++) {
        try {
            $rawLockText = [System.IO.File]::ReadAllText($lockPath, [System.Text.Encoding]::UTF8)
            $lastReadErr = $null
            break
        } catch {
            $lastReadErr = $_
            if ($readAttempt -lt 3) { Start-Sleep -Milliseconds 100 }
        }
    }
    if ($null -ne $lastReadErr) {
        Write-Warning ("AI-USER-LOCK-READ-WARN (fail-closed): {0}" -f $lastReadErr)
        return $true
    }
    try {
        $info = $rawLockText | ConvertFrom-Json -ErrorAction Stop
        if (-not $info -or [string]::IsNullOrWhiteSpace([string]$info.conversationId) -or -not $info.acquiredAtUtc) {
            if (Test-AiUserLockFileRecent -LockPath $lockPath -MaxAgeMinutes $MaxAgeMinutes) {
                Write-Warning "AI-USER-LOCK-INVALID-WARN (fail-closed): missing fields in recent .ai-user.lock"
                return $true
            }
            return $false
        }
        $rawTs = $info.acquiredAtUtc
        $acquiredUtc = if ($rawTs -is [DateTime]) {
            if ($rawTs.Kind -eq [DateTimeKind]::Unspecified) {
                [DateTime]::SpecifyKind($rawTs, [DateTimeKind]::Utc)
            } else {
                $rawTs.ToUniversalTime()
            }
        } elseif ($rawTs -is [DateTimeOffset]) {
            $rawTs.UtcDateTime
        } else {
            $s = [string]$rawTs
            if ($s -notmatch '(Z|[+-]\d{2}:?\d{2})$') {
                $parsed = [DateTime]::MinValue
                if ([DateTime]::TryParse($s, [System.Globalization.CultureInfo]::InvariantCulture, [System.Globalization.DateTimeStyles]::AssumeUniversal -bor [System.Globalization.DateTimeStyles]::AdjustToUniversal, [ref]$parsed)) {
                    $parsed
                } else {
                    if (Test-AiUserLockFileRecent -LockPath $lockPath -MaxAgeMinutes $MaxAgeMinutes) {
                        Write-Warning "AI-USER-LOCK-TIMESTAMP-WARN (fail-closed): unparseable acquiredAtUtc in recent .ai-user.lock"
                        return $true
                    }
                    return $false
                }
            } else {
                [DateTimeOffset]::Parse($s).UtcDateTime
            }
        }
        $ageMin = ((Get-Date).ToUniversalTime() - $acquiredUtc).TotalMinutes
        if ($ageMin -lt -5 -or $ageMin -gt $MaxAgeMinutes) {
            return $false
        }
        $convId = [string]$info.conversationId
        if ($env:ANTIGRAVITY_LS_ADDRESS -and $env:ANTIGRAVITY_CSRF_TOKEN -and ($convId -notlike "pid-*")) {
            try {
                $addr = [string]$env:ANTIGRAVITY_LS_ADDRESS
                $baseOrigin = if ($addr -match '^https?://') { $addr.TrimEnd('/') } else { "http://$addr" }
                $baseUrl = "$baseOrigin/product.v1.ConversationService"
                $headers = @{
                    "Content-Type"             = "application/json"
                    "Connect-Protocol-Version" = "1"
                    "x-antigravity-csrf-token" = $env:ANTIGRAVITY_CSRF_TOKEN
                }
                $body = @{ conversationId = $convId } | ConvertTo-Json -Compress
                $conv = $null
                $lastLsErr = $null
                for ($attempt = 1; $attempt -le 2; $attempt++) {
                    try {
                        $conv = Invoke-RestMethod -Method Post -Uri "$baseUrl/GetConversation" -Headers $headers -Body $body -TimeoutSec 3
                        $lastLsErr = $null
                        break
                    } catch {
                        $lastLsErr = $_
                        if ($attempt -lt 2) { Start-Sleep -Milliseconds 300 }
                    }
                }
                if ($null -ne $lastLsErr) { throw $lastLsErr }
                $hasNested = ($null -ne $conv) -and ($conv.PSObject.Properties.Name -contains "conversation") -and ($null -ne $conv.conversation)
                $convObj = if ($hasNested) { $conv.conversation } else { $conv }
                $hasState = ($null -ne $convObj) -and ($convObj.PSObject.Properties.Name -contains "state") -and ($null -ne $convObj.state)
                if ($hasState) {
                    $runState = if ($convObj.state.PSObject.Properties.Name -contains "runState") { [string]$convObj.state.runState } else { "" }
                    if (-not [string]::IsNullOrWhiteSpace($runState) -and $runState -ne "RUN_STATE_RUNNING") {
                        $waitingBg = $false
                        if ($runState -eq "RUN_STATE_IDLE") {
                            $homeRoot = if ($env:USERPROFILE) { $env:USERPROFILE } else { $env:HOME }
                            $brainRoot = if ($env:BCM_BRAIN_ROOT) { $env:BCM_BRAIN_ROOT } else { [System.IO.Path]::Combine($homeRoot, ".gemini", "antigravity", "brain") }
                            $tp = [System.IO.Path]::Combine($brainRoot, $convId, ".system_generated", "logs", "transcript.jsonl")
                            if (Test-Path -LiteralPath $tp) {
                                $lines = @(Get-Content -LiteralPath $tp -Tail 30 -Encoding UTF8 -ErrorAction SilentlyContinue)
                                $runningTasks = [System.Collections.Generic.HashSet[string]]::new()
                                $aborted = $false
                                foreach ($line in $lines) {
                                    if ([string]::IsNullOrWhiteSpace($line)) { continue }
                                    try { $step = $line | ConvertFrom-Json -ErrorAction Stop } catch { continue }
                                    $src = [string]$step.source; $typ = [string]$step.type; $st = [string]$step.status; $cnt = [string]$step.content
                                    if ($src -eq "SYSTEM" -and $typ -eq "SYSTEM_MESSAGE") {
                                        if ($cnt -match 'stopped due to server restart|CANCELED') { $aborted = $true; $runningTasks.Clear(); continue }
                                        if ($cnt -match 'sender=[^\s]+/(task-\d+)' -and $cnt -notmatch 'still running') { [void]$runningTasks.Remove($matches[1]) }
                                        continue
                                    }
                                    if ($st -eq "RUNNING" -and $cnt -match 'task id:\s*"?[^"/\s]+/(task-\d+)"?') {
                                        $aborted = $false; [void]$runningTasks.Add($matches[1])
                                    }
                                }
                                if (-not $aborted -and $runningTasks.Count -gt 0) { $waitingBg = $true }
                            }
                        }
                        if (-not $waitingBg -and ($runState -ne "RUN_STATE_IDLE" -or $ageMin -ge 3)) {
                            return $false
                        }
                    }
                }
            } catch {
                $homeRoot = if ($env:USERPROFILE) { $env:USERPROFILE } else { $env:HOME }
                $brainRoot = if ($env:BCM_BRAIN_ROOT) { $env:BCM_BRAIN_ROOT } else { [System.IO.Path]::Combine($homeRoot, ".gemini", "antigravity", "brain") }
                $tpFallback = [System.IO.Path]::Combine($brainRoot, $convId, ".system_generated", "logs", "transcript.jsonl")
                if (Test-Path -LiteralPath $tpFallback) {
                    $tpAgeMin = ((Get-Date).ToUniversalTime() - (Get-Item -LiteralPath $tpFallback).LastWriteTimeUtc).TotalMinutes
                    if ($tpAgeMin -gt 10) { return $false }
                } elseif ($ageMin -gt 10) {
                    return $false
                }
            }
        }
        return $true
    } catch {
        if (Test-AiUserLockFileRecent -LockPath $lockPath -MaxAgeMinutes $MaxAgeMinutes) {
            Write-Warning ("AI-USER-LOCK-PARSE-WARN (fail-closed): {0}" -f $_)
            return $true
        }
        Write-Warning ("AI-USER-LOCK-PARSE-WARN (stale, ignoring): {0}" -f $_)
        return $false
    }
}
