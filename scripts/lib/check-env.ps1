function ConvertTo-NormalizedDirPath {
    param([string]$PathValue)

    if ([string]::IsNullOrWhiteSpace($PathValue)) {
        return $null
    }

    $full = [System.IO.Path]::GetFullPath($PathValue)
    $root = [System.IO.Path]::GetPathRoot($full)
    if ($root -and $full.Length -gt $root.Length) {
        $full = $full.TrimEnd('\', '/')
    }
    return $full
}

function Resolve-SharedCargoTargetDir {
    param(
        [Parameter(Mandatory = $true)]
        [string]$RepoRoot,
        [string]$CurrentTargetDir = $env:CARGO_TARGET_DIR
    )

    if (-not [string]::IsNullOrWhiteSpace($CurrentTargetDir)) {
        $global:LASTEXITCODE = 0
        return $null
    }

    if ([string]::IsNullOrWhiteSpace($RepoRoot) -or -not (Test-Path -LiteralPath $RepoRoot -PathType Container)) {
        $global:LASTEXITCODE = 0
        return $null
    }

    if (-not (Get-Command git -ErrorAction SilentlyContinue)) {
        $global:LASTEXITCODE = 0
        return $null
    }

    $resolvedPathObj = Resolve-Path -LiteralPath $RepoRoot -ErrorAction SilentlyContinue | Select-Object -First 1
    if (-not $resolvedPathObj) {
        $global:LASTEXITCODE = 0
        return $null
    }
    $resolvedRepoRoot = ConvertTo-NormalizedDirPath -PathValue $resolvedPathObj.Path

    $gitDirRaw = $null
    $commonDirRaw = $null
    $gitDirExit = 1
    $commonDirExit = 1
    $prevEap = $ErrorActionPreference
    $ErrorActionPreference = "Continue"
    try {
        $gitDirRaw = (& git -C $resolvedRepoRoot rev-parse --git-dir 2>$null)
        $gitDirExit = $LASTEXITCODE
        $commonDirRaw = (& git -C $resolvedRepoRoot rev-parse --git-common-dir 2>$null)
        $commonDirExit = $LASTEXITCODE
    } catch {
        return $null
    } finally {
        $ErrorActionPreference = $prevEap
        $global:LASTEXITCODE = 0
    }

    if ($gitDirExit -ne 0 -or $commonDirExit -ne 0 -or -not $gitDirRaw -or -not $commonDirRaw) {
        return $null
    }

    $gitDirStr = ([string]($gitDirRaw | Select-Object -First 1)).Trim()
    $commonDirStr = ([string]($commonDirRaw | Select-Object -First 1)).Trim()
    if ([string]::IsNullOrWhiteSpace($gitDirStr) -or [string]::IsNullOrWhiteSpace($commonDirStr)) {
        return $null
    }

    if (-not [System.IO.Path]::IsPathRooted($gitDirStr)) {
        $gitDirStr = Join-Path $resolvedRepoRoot $gitDirStr
    }
    if (-not [System.IO.Path]::IsPathRooted($commonDirStr)) {
        $commonDirStr = Join-Path $resolvedRepoRoot $commonDirStr
    }

    $gitDirFull = ConvertTo-NormalizedDirPath -PathValue $gitDirStr
    $commonDirFull = ConvertTo-NormalizedDirPath -PathValue $commonDirStr

    $cmp = if ([System.Environment]::OSVersion.Platform -eq [System.PlatformID]::Win32NT) {
        [System.StringComparison]::OrdinalIgnoreCase
    } else {
        [System.StringComparison]::Ordinal
    }

    # Only linked worktrees of a standard non-bare main repo (.git) have git-dir != git-common-dir
    if ([string]::Equals($gitDirFull, $commonDirFull, $cmp)) {
        return $null
    }
    if (-not [string]::Equals((Split-Path -Leaf $commonDirFull), '.git', $cmp)) {
        return $null
    }

    $isBareRaw = $null
    $isBareExit = 1
    $prevEap = $ErrorActionPreference
    $ErrorActionPreference = "Continue"
    try {
        $isBareRaw = (& git -C $commonDirFull rev-parse --is-bare-repository 2>$null)
        $isBareExit = $LASTEXITCODE
    } catch {
        return $null
    } finally {
        $ErrorActionPreference = $prevEap
        $global:LASTEXITCODE = 0
    }
    if ($isBareExit -eq 0 -and ([string]($isBareRaw | Select-Object -First 1)).Trim() -eq 'true') {
        return $null
    }

    $commonParent = Split-Path -Parent $commonDirFull
    if ([string]::IsNullOrWhiteSpace($commonParent)) {
        return $null
    }
    $commonParentFull = ConvertTo-NormalizedDirPath -PathValue $commonParent
    if ([string]::Equals($commonParentFull, $resolvedRepoRoot, $cmp)) {
        return $null
    }

    return (Join-Path (Join-Path $commonParentFull "src-tauri") "target")
}

function Resolve-SccacheBaseDirs {
    param(
        [Parameter(Mandatory = $true)]
        [string]$RepoRoot,
        [string]$CurrentBaseDirs = $env:SCCACHE_BASEDIRS
    )

    if (-not [string]::IsNullOrWhiteSpace($CurrentBaseDirs)) {
        $global:LASTEXITCODE = 0
        return $null
    }

    $sharedTarget = Resolve-SharedCargoTargetDir -RepoRoot $RepoRoot -CurrentTargetDir ""
    if (-not $sharedTarget) {
        return $null
    }

    $resolvedObj = Resolve-Path -LiteralPath $RepoRoot -ErrorAction SilentlyContinue | Select-Object -First 1
    $resolvedWorktree = if ($resolvedObj) { ConvertTo-NormalizedDirPath -PathValue $resolvedObj.Path } else { $null }
    $commonParent = Split-Path -Parent (Split-Path -Parent $sharedTarget)
    if ($resolvedWorktree -and $commonParent) {
        return ($resolvedWorktree + [System.IO.Path]::PathSeparator + $commonParent)
    }
    return $commonParent
}

function Resolve-RustAffectedCrates {
    param(
        [Parameter(Mandatory = $true)]
        [string]$RepoRoot,
        [Parameter(Mandatory = $true)]
        [string[]]$ChangedCrates
    )

    $cratesRoot = Join-Path (Join-Path $RepoRoot "src-tauri") "crates"
    $reverseDeps = @{}
    $allCrates = [System.Collections.Generic.HashSet[string]]::new([System.StringComparer]::OrdinalIgnoreCase)

    if (Test-Path -LiteralPath $cratesRoot -PathType Container) {
        $crateDirs = @(Get-ChildItem -LiteralPath $cratesRoot -Directory -ErrorAction SilentlyContinue)
        foreach ($dir in $crateDirs) {
            [void]$allCrates.Add($dir.Name)
        }
        foreach ($dir in $crateDirs) {
            $crateName = $dir.Name
            $tomlPath = Join-Path $dir.FullName "Cargo.toml"
            if (-not (Test-Path -LiteralPath $tomlPath -PathType Leaf)) { continue }
            $raw = Get-Content -LiteralPath $tomlPath -Raw -Encoding UTF8 -ErrorAction SilentlyContinue
            if (-not $raw) { continue }
            foreach ($m in [regex]::Matches($raw, '(?m)^\s*([a-z0-9][a-z0-9-]*)\s*(?:\.[a-z0-9_-]+\s*)?=')) {
                $depName = $m.Groups[1].Value
                if ($depName -eq $crateName -or -not $allCrates.Contains($depName)) { continue }
                if (-not $reverseDeps.ContainsKey($depName)) {
                    $reverseDeps[$depName] = [System.Collections.Generic.HashSet[string]]::new([System.StringComparer]::OrdinalIgnoreCase)
                }
                [void]$reverseDeps[$depName].Add($crateName)
            }
        }
    }

    $affected = [System.Collections.Generic.HashSet[string]]::new([System.StringComparer]::OrdinalIgnoreCase)
    $queue = [System.Collections.Generic.Queue[string]]::new()
    foreach ($cr in $ChangedCrates) {
        if ([string]::IsNullOrWhiteSpace($cr)) { continue }
        $trimmed = $cr.Trim()
        if ($affected.Add($trimmed)) {
            $queue.Enqueue($trimmed)
        }
    }

    while ($queue.Count -gt 0) {
        $cur = $queue.Dequeue()
        if ($reverseDeps.ContainsKey($cur)) {
            foreach ($parent in $reverseDeps[$cur]) {
                if ($affected.Add($parent)) {
                    $queue.Enqueue($parent)
                }
            }
        }
    }

    return @($affected | Sort-Object)
}

function Get-HostTotalMemoryBytes {
    try {
        if ([System.GC].GetMethod('GetGCMemoryInfo', [Type[]]@())) {
            $bytes = [System.GC]::GetGCMemoryInfo().TotalAvailableMemoryBytes
            if ($bytes -gt 0) {
                return [int64]$bytes
            }
        }
    } catch {
        # Fallback below for .NET Framework / older PowerShell hosts
    }
    try {
        if (Get-Command Get-CimInstance -ErrorAction SilentlyContinue) {
            $cs = Get-CimInstance -ClassName Win32_ComputerSystem -ErrorAction SilentlyContinue | Select-Object -First 1
            if ($cs -and $cs.TotalPhysicalMemory -gt 0) {
                return [int64]$cs.TotalPhysicalMemory
            }
        }
    } catch {
        # Ignore WMI/CIM failures and fall back to conservative concurrency
    }
    return [int64]0
}

function Resolve-CheckConcurrencyLimits {
    param(
        [switch]$BgThrottle,
        [int]$ProcessorCount = 0,
        [int64]$TotalMemoryBytes = -1
    )

    $cores = if ($ProcessorCount -gt 0) { $ProcessorCount } else { [System.Environment]::ProcessorCount }
    if ($cores -lt 1) { $cores = 1 }

    if ($BgThrottle) {
        $throttled = [Math]::Min($cores, 2)
        return [pscustomobject]@{
            CargoBuildJobs   = $throttled
            VitestMaxWorkers = $throttled
        }
    }

    $memBytes = if ($TotalMemoryBytes -ge 0) { $TotalMemoryBytes } else { Get-HostTotalMemoryBytes }
    if ($memBytes -le 0) {
        $fallbackCap = [Math]::Min($cores, 4)
        return [pscustomobject]@{
            CargoBuildJobs   = $fallbackCap
            VitestMaxWorkers = $fallbackCap
        }
    }

    $memGiB = $memBytes / 1GB
    if ($memGiB -le 10) {
        return [pscustomobject]@{
            CargoBuildJobs   = [Math]::Min($cores, 2)
            VitestMaxWorkers = [Math]::Min($cores, 2)
        }
    }
    if ($memGiB -le 18) {
        return [pscustomobject]@{
            CargoBuildJobs   = [Math]::Min($cores, 4)
            VitestMaxWorkers = [Math]::Min($cores, 4)
        }
    }
    if ($memGiB -le 34) {
        return [pscustomobject]@{
            CargoBuildJobs   = [Math]::Min($cores, 8)
            VitestMaxWorkers = [Math]::Min($cores, 6)
        }
    }
    return [pscustomobject]@{
        CargoBuildJobs   = [Math]::Min($cores, 12)
        VitestMaxWorkers = [Math]::Min($cores, 8)
    }
}

function Test-SccacheEnabled {
    param(
        [Parameter(Mandatory = $true)]
        [string]$RepoRoot,
        [string]$CargoHomeDir = ""
    )

    if (Test-Path Env:RUSTC_WRAPPER) {
        $wrapper = $env:RUSTC_WRAPPER
        if ([string]::IsNullOrWhiteSpace($wrapper)) {
            return $false
        }
        return ($wrapper -match 'sccache')
    }
    if (Test-Path Env:CARGO_BUILD_RUSTC_WRAPPER) {
        $wrapper = $env:CARGO_BUILD_RUSTC_WRAPPER
        if ([string]::IsNullOrWhiteSpace($wrapper)) {
            return $false
        }
        return ($wrapper -match 'sccache')
    }

    $configDirs = @()
    if (-not [string]::IsNullOrWhiteSpace($RepoRoot)) {
        $configDirs += (Join-Path (Join-Path $RepoRoot "src-tauri") ".cargo")
        $configDirs += (Join-Path $RepoRoot ".cargo")
    }
    if (-not [string]::IsNullOrWhiteSpace($CargoHomeDir)) {
        $configDirs += $CargoHomeDir
    }

    foreach ($dir in $configDirs) {
        foreach ($name in @("config.toml", "config")) {
            $cfgPath = Join-Path $dir $name
            if (-not (Test-Path -LiteralPath $cfgPath -PathType Leaf)) { continue }
            $raw = Get-Content -LiteralPath $cfgPath -Raw -Encoding UTF8 -ErrorAction SilentlyContinue
            if ($raw -and ($raw -match '(?m)^\s*rustc-wrapper\s*=\s*([''"])(.*?)\1')) {
                return ($matches[2] -match 'sccache')
            }
        }
    }
    return $false
}
