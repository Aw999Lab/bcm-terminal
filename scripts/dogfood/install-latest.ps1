param(
    [ValidatePattern('\A(?!\.{1,2}/)(?![^/]+/\.{1,2}\z)(?!.*\.\.)[A-Za-z0-9_.-]+/[A-Za-z0-9_.-]+\z')]
    [string]$Repo = "Aw999Lab/bcm-terminal",
    [ValidatePattern('^$|^v\d+\.\d+\.\d+$')]
    [string]$Tag = "",
    [switch]$Portable,
    [switch]$Installer,
    [switch]$Force,
    [switch]$Json,
    [switch]$AllowMissingChecksums
)

$ErrorActionPreference = "Stop"

$usePortable = -not $Installer
$RepoRoot = Split-Path -Parent (Split-Path -Parent $PSScriptRoot)
. ([System.IO.Path]::Combine($PSScriptRoot, "lib", "concurrency.ps1"))
$cleanupLib = [System.IO.Path]::Combine($PSScriptRoot, "lib", "cleanup.ps1")
if (Test-Path -LiteralPath $cleanupLib) {
    . $cleanupLib
}
$isWinHost = Test-IsWindowsHost
if (-not $usePortable -and -not $isWinHost) {
    throw "-Installer mode (NSIS) is only supported on Windows; omit -Installer for sandbox portable mode."
}

function Resolve-GhDownloadTimeoutSeconds {
    $raw = $env:BCM_GH_DOWNLOAD_TIMEOUT_SECONDS
    if (-not [string]::IsNullOrWhiteSpace($raw)) {
        $parsed = 0
        if ([int]::TryParse($raw.Trim(), [ref]$parsed) -and $parsed -ge 1 -and $parsed -le 3600) {
            return $parsed
        }
    }
    return 90
}

function Format-ProcessArguments {
    param([string[]]$Arguments)
    return ($Arguments | ForEach-Object {
        $s = [string]$_
        if ($s -match '[\s"]') {
            '"' + ($s -replace '"', '\"') + '"'
        } else {
            $s
        }
    })
}

function Invoke-GhWithTimeout {
    param(
        [Parameter(Mandatory = $true)][string[]]$Arguments,
        [int]$TimeoutSeconds = 0,
        [switch]$Quiet
    )
    if ($TimeoutSeconds -le 0) {
        $TimeoutSeconds = Resolve-GhDownloadTimeoutSeconds
    }
    $ghCmd = Get-Command gh -CommandType Application -ErrorAction Stop | Select-Object -First 1
    $ghExe = if ($ghCmd.Source) { $ghCmd.Source } else { $ghCmd.Path }
    $logNonce = [Guid]::NewGuid().ToString("N").Substring(0, 8)
    $tmpRoot = [System.IO.Path]::GetTempPath()
    $outFile = Join-Path $tmpRoot ("bcm-gh-{0}-{1}.out" -f $PID, $logNonce)
    $errFile = Join-Path $tmpRoot ("bcm-gh-{0}-{1}.err" -f $PID, $logNonce)
    try {
        $startParams = @{
            FilePath = $ghExe
            ArgumentList = (Format-ProcessArguments -Arguments $Arguments)
            RedirectStandardOutput = $outFile
            RedirectStandardError = $errFile
            PassThru = $true
        }
        if ($isWinHost) {
            $startParams["NoNewWindow"] = $true
        } else {
            $startParams["RedirectStandardInput"] = "/dev/null"
        }
        $proc = Start-Process @startParams
        $finished = $proc.WaitForExit([Math]::Max(1, $TimeoutSeconds) * 1000)
        if (-not $finished) {
            try { $proc.Kill($true) } catch { try { $proc.Kill() } catch {} }
            throw ("gh {0} timed out after {1}s" -f ($Arguments -join ' '), $TimeoutSeconds)
        }
        $proc.WaitForExit()
        $exitCode = [int]$proc.ExitCode
        if (-not $Quiet) {
            if (Test-Path -LiteralPath $outFile) {
                $outText = Get-Content -LiteralPath $outFile -Raw -Encoding UTF8 -ErrorAction SilentlyContinue
                if (-not [string]::IsNullOrWhiteSpace($outText)) { Write-Host $outText.TrimEnd() }
            }
            if ($exitCode -ne 0 -and (Test-Path -LiteralPath $errFile)) {
                $errText = Get-Content -LiteralPath $errFile -Raw -Encoding UTF8 -ErrorAction SilentlyContinue
                if (-not [string]::IsNullOrWhiteSpace($errText)) { Write-Host $errText.TrimEnd() }
            }
        }
        return $exitCode
    } finally {
        Remove-Item -LiteralPath $outFile, $errFile -Force -ErrorAction SilentlyContinue
    }
}

function Assert-ReleaseAssetSha256 {
    param(
        [Parameter(Mandatory = $true)][ValidatePattern('\A(?!\.{1,2}/)(?![^/]+/\.{1,2}\z)(?!.*\.\.)[A-Za-z0-9_.-]+/[A-Za-z0-9_.-]+\z')][string]$Repo,
        [Parameter(Mandatory = $true)][string]$Tag,
        [Parameter(Mandatory = $true)][string]$DownloadDir,
        [Parameter(Mandatory = $true)][string]$AssetPath,
        [Parameter(Mandatory = $true)][string]$AssetName,
        [switch]$AllowMissingChecksums
    )
    $sumsFile = Join-Path $DownloadDir "SHA256SUMS"
    $sumsExit = Invoke-GhWithTimeout -Arguments @("release", "download", $Tag, "--repo", $Repo, "--pattern", "SHA256SUMS", "--dir", $DownloadDir) -Quiet
    if ($sumsExit -ne 0 -or -not (Test-Path -LiteralPath $sumsFile)) {
        if ($AllowMissingChecksums) {
            Write-Warning "SHA256SUMS not found in release $Tag; skipping checksum verification for $AssetName (-AllowMissingChecksums)."
            return
        }
        throw "SHA256SUMS download/verification failed for release $Tag ($AssetName); pass -AllowMissingChecksums only for legacy releases without checksums."
    }
    $lines = Get-Content -LiteralPath $sumsFile -Encoding UTF8 -ErrorAction Stop
    $expectedHash = $null
    foreach ($line in $lines) {
        if ($line -match '^\s*([0-9a-fA-F]{64})\s+\*?(.+?)\s*$') {
            if ($matches[2].Trim() -eq $AssetName) {
                $expectedHash = $matches[1].ToLowerInvariant()
                break
            }
        }
    }
    if (-not $expectedHash) {
        throw "SHA256SUMS for $Tag does not contain an entry for '$AssetName'"
    }
    $actualHash = (Get-FileHash -LiteralPath $AssetPath -Algorithm SHA256).Hash.ToLowerInvariant()
    if ($actualHash -ne $expectedHash) {
        throw "SHA256 mismatch for ${AssetName}: expected $expectedHash, got $actualHash"
    }
    Write-Host "==> Verified SHA256 for $AssetName ($actualHash)" -ForegroundColor Green
}
function Invoke-WithInstallLock {
    param(
        [Parameter(Mandatory = $true)][string]$LockPath,
        [Parameter(Mandatory = $true)][scriptblock]$Action,
        [int]$TimeoutSeconds = 120
    )
    $parent = Split-Path -Parent $LockPath
    if ($parent) {
        New-Item -ItemType Directory -Force -Path $parent | Out-Null
    }
    $deadline = (Get-Date).AddSeconds([Math]::Max(1, $TimeoutSeconds))
    $lockStream = $null
    while ($true) {
        try {
            $lockStream = [System.IO.File]::Open(
                $LockPath,
                [System.IO.FileMode]::OpenOrCreate,
                [System.IO.FileAccess]::ReadWrite,
                [System.IO.FileShare]::None
            )
            break
        } catch [System.IO.IOException] {
            if ((Get-Date) -ge $deadline) {
                throw "Timed out after ${TimeoutSeconds}s waiting for install lock '$LockPath'"
            }
            Start-Sleep -Milliseconds 150
        }
    }
    try {
        # Refresh mtime via the held descriptor so Clear-DogfoodStaleArtifacts never treats an active lock as stale on Unix
        $lockStream.SetLength(0)
        $stampBytes = [System.Text.Encoding]::UTF8.GetBytes("$PID`n")
        $lockStream.Write($stampBytes, 0, $stampBytes.Length)
        $lockStream.Flush()
        return (& $Action)
    } finally {
        if ($null -ne $lockStream) {
            if ($isWinHost) {
                $lockStream.Dispose()
                try { [System.IO.File]::Delete($LockPath) } catch {}
            } else {
                # Unlink before closing the locked descriptor on POSIX so no concurrent waiter holds an unlinked inode
                Remove-Item -LiteralPath $LockPath -Force -ErrorAction SilentlyContinue
                $lockStream.Dispose()
            }
        }
    }
}

function Test-CachedInstallOutput {
    param(
        [Parameter(Mandatory = $true)][string]$StateFile,
        [Parameter(Mandatory = $true)][string]$TargetTag,
        [Parameter(Mandatory = $true)][string]$Mode,
        [string]$ExpectedAsset = "",
        [switch]$Force
    )
    if ($Force -or -not (Test-Path $StateFile)) {
        return $null
    }
    try {
        $prev = Get-Content $StateFile -Raw -Encoding UTF8 | ConvertFrom-Json
        if ($prev.mode -and $prev.mode -ne $Mode) {
            return $null
        }
        if (-not [string]::IsNullOrWhiteSpace($ExpectedAsset) -and ([string]$prev.asset -ne $ExpectedAsset)) {
            return $null
        }
        if ($prev.tag -eq $TargetTag -and $prev.exe_path -and (Test-Path $prev.exe_path -PathType Leaf)) {
            $res = [ordered]@{
                tag = $TargetTag
                exe_path = [string]$prev.exe_path
                mode = $Mode
                skipped = $true
            }
            if ($Mode -eq "portable") {
                $res["downloaded_at"] = $prev.downloaded_at
            } else {
                $res["installed_at"] = $prev.installed_at
            }
            return $res
        }
    } catch {
        Write-Warning ("Corrupted {0} state file '{1}' will be ignored and re-installed: {2}" -f $Mode, $StateFile, $_)
    }
    return $null
}

$RunsDir = Join-Path $RepoRoot "dogfood-runs"
$TmpDir = Join-Path $RunsDir "tmp"
$BinDir = Join-Path $RunsDir "bin"
New-Item -ItemType Directory -Force -Path $RunsDir, $TmpDir, $BinDir | Out-Null

if ([string]::IsNullOrWhiteSpace($Tag)) {
    $relOut = & gh release view --repo $Repo --json tagName 2>&1
    if ($LASTEXITCODE -ne 0) {
        throw ("gh release view failed for {0}: {1}" -f $Repo, (($relOut | Out-String).Trim()))
    }
    $relJson = ($relOut | Out-String) | ConvertFrom-Json
    $targetTag = [string]$relJson.tagName
} else {
    $targetTag = $Tag.Trim()
}

if ([string]::IsNullOrWhiteSpace($targetTag) -or $targetTag -notmatch '^v\d+\.\d+\.\d+$') {
    throw "Failed to resolve valid target release tag for $Repo (got '$targetTag')"
}

function Get-BcmOsArch {
    if ($PSVersionTable.PSVersion.Major -ge 6) {
        try {
            if ([System.Runtime.InteropServices.RuntimeInformation]::OSArchitecture -eq [System.Runtime.InteropServices.Architecture]::Arm64) {
                return "arm64"
            }
            return "amd64"
        } catch {
            # Fall back to processor architecture env vars below
        }
    }
    if ($env:PROCESSOR_ARCHITECTURE -eq "ARM64" -or $env:PROCESSOR_ARCHITEW6432 -eq "ARM64") {
        return "arm64"
    }
    return "amd64"
}

if ($usePortable) {
    $StateFile = Join-Path $RunsDir "sandbox.json"
    $targetBinDir = Join-Path $BinDir $targetTag
    $osArch = Get-BcmOsArch
    if ($isWinHost) {
        $assetFileName = "BinanceCopyMonitor-v2-windows-$osArch.exe"
        $targetExe = Join-Path $targetBinDir "binance-copy-monitor.exe"
    } elseif ($IsMacOS) {
        $assetFileName = "BinanceCopyMonitor-v2-darwin-$osArch.zip"
        $targetExe = [System.IO.Path]::Combine($targetBinDir, "BCM Terminal.app", "Contents", "MacOS", "binance-copy-monitor")
    } else {
        $assetFileName = "BinanceCopyMonitor-v2-linux-$osArch"
        $targetExe = Join-Path $targetBinDir "binance-copy-monitor"
    }

    $cachedOut = Test-CachedInstallOutput -StateFile $StateFile -TargetTag $targetTag -Mode "portable" -ExpectedAsset $assetFileName -Force:$Force
    if ($null -ne $cachedOut) {
        if ($Json) { $cachedOut | ConvertTo-Json -Compress } else { Write-Output $cachedOut.exe_path }
        exit 0
    }

    $portableLockPath = Join-Path $TmpDir "install-portable.lock"
    $out = Invoke-WithInstallLock -LockPath $portableLockPath -Action {
        $lockedCached = Test-CachedInstallOutput -StateFile $StateFile -TargetTag $targetTag -Mode "portable" -ExpectedAsset $assetFileName -Force:$Force
        if ($null -ne $lockedCached) {
            return $lockedCached
        }

        New-Item -ItemType Directory -Force -Path $targetBinDir | Out-Null
        $dlNonce = [Guid]::NewGuid().ToString("N").Substring(0, 8)
        $dlDir = Join-Path $TmpDir ("portable-{0}-{1}-{2}" -f $targetTag, $PID, $dlNonce)
        if (Test-Path $dlDir) { Remove-Item -Recurse -Force $dlDir }
        New-Item -ItemType Directory -Force -Path $dlDir | Out-Null

        try {
            Write-Host "==> Downloading $targetTag portable binary ($assetFileName)..." -ForegroundColor Cyan
            $dlExit = Invoke-GhWithTimeout -Arguments @("release", "download", $targetTag, "--repo", $Repo, "--pattern", $assetFileName, "--dir", $dlDir)
            if ($dlExit -ne 0) {
                throw "gh release download failed for $targetTag portable binary ($assetFileName)"
            }

            $dlAsset = Get-ChildItem $dlDir -Filter $assetFileName | Select-Object -First 1
            if (-not $dlAsset) {
                throw "No $assetFileName found in $dlDir"
            }
            Assert-ReleaseAssetSha256 -Repo $Repo -Tag $targetTag -DownloadDir $dlDir -AssetPath $dlAsset.FullName -AssetName $dlAsset.Name -AllowMissingChecksums:$AllowMissingChecksums

            if ($IsMacOS -and $assetFileName.EndsWith(".zip")) {
                $stageDir = Join-Path $dlDir "extract"
                New-Item -ItemType Directory -Force -Path $stageDir | Out-Null
                if (Get-Command ditto -ErrorAction SilentlyContinue) {
                    & ditto -x -k $dlAsset.FullName $stageDir | Out-Null
                } else {
                    & unzip -oq $dlAsset.FullName -d $stageDir | Out-Null
                }
                if ($LASTEXITCODE -ne 0) {
                    throw "Failed to extract $assetFileName into staging directory $stageDir"
                }
                $stagedAppBundle = Join-Path $stageDir "BCM Terminal.app"
                $stagedExe = [System.IO.Path]::Combine($stagedAppBundle, "Contents", "MacOS", "binance-copy-monitor")
                if (-not (Test-Path -LiteralPath $stagedExe -PathType Leaf)) {
                    throw "Extracted macOS app binary missing at $stagedExe"
                }
                & chmod +x $stagedExe | Out-Null
                if ($LASTEXITCODE -ne 0) {
                    throw "Failed to mark extracted macOS app binary executable: $stagedExe"
                }
                $existingAppBundle = Join-Path $targetBinDir "BCM Terminal.app"
                $backupAppBundle = Join-Path $dlDir "backup.app"
                $movedOld = $false
                try {
                    if (Test-Path -LiteralPath $existingAppBundle) {
                        Move-Item -LiteralPath $existingAppBundle -Destination $backupAppBundle -Force
                        $movedOld = $true
                    }
                    Move-Item -LiteralPath $stagedAppBundle -Destination $existingAppBundle -Force
                } catch {
                    if ($movedOld -and (Test-Path -LiteralPath $backupAppBundle) -and -not (Test-Path -LiteralPath $existingAppBundle)) {
                        Move-Item -LiteralPath $backupAppBundle -Destination $existingAppBundle -Force -ErrorAction SilentlyContinue
                    }
                    throw
                }
            } else {
                Move-Item -LiteralPath $dlAsset.FullName -Destination $targetExe -Force
                if (-not $isWinHost) {
                    & chmod +x $targetExe | Out-Null
                }
            }
        } finally {
            if (Test-Path -LiteralPath $dlDir) {
                Remove-Item -LiteralPath $dlDir -Recurse -Force -ErrorAction SilentlyContinue
            }
        }

        $preserveTags = [System.Collections.Generic.List[string]]::new()
        $preserveTags.Add($targetTag)
        $allInstances = if (Get-Command Get-AllSandboxInstances -ErrorAction SilentlyContinue) {
            Get-AllSandboxInstances -RepoRoot $RepoRoot
        } else {
            $single = Get-SandboxInstance -RepoRoot $RepoRoot
            if ($single) { @($single) } else { @() }
        }
        foreach ($runningInst in $allInstances) {
            if ($runningInst -and $runningInst.pid -and $runningInst.exe_path) {
                $isRecAlive = $false
                try {
                    $aliveRec = Get-Process -Id ([int]$runningInst.pid) -ErrorAction SilentlyContinue
                    $isRecAlive = [bool]($aliveRec -and -not $aliveRec.HasExited)
                } catch {
                    $isRecAlive = $false
                }
                if ($isRecAlive) {
                    $instDir = Split-Path -Parent ([string]$runningInst.exe_path)
                    if ($IsMacOS -and $instDir -match '\.app[\\/]Contents[\\/]MacOS$') {
                        $instDir = Split-Path -Parent (Split-Path -Parent (Split-Path -Parent $instDir))
                    }
                    $runningTagDir = Split-Path -Leaf $instDir
                    if ($runningTagDir) { $preserveTags.Add($runningTagDir) }
                }
            }
        }
        if (Get-Command Get-SandboxExeProcesses -ErrorAction SilentlyContinue) {
            try {
                foreach ($sp in (Get-SandboxExeProcesses -RepoRoot $RepoRoot)) {
                    if ($sp.ExecutablePath) {
                        $spDir = Split-Path -Parent ([string]$sp.ExecutablePath)
                        if ($IsMacOS -and $spDir -match '\.app[\\/]Contents[\\/]MacOS$') {
                            $spDir = Split-Path -Parent (Split-Path -Parent (Split-Path -Parent $spDir))
                        }
                        $spTagDir = Split-Path -Leaf $spDir
                        if ($spTagDir) { $preserveTags.Add($spTagDir) }
                    }
                }
            } catch {
                # Ignore process enumeration failure during cleanup
            }
        }
        if (Get-Command Clear-DogfoodStaleArtifacts -ErrorAction SilentlyContinue) {
            Clear-DogfoodStaleArtifacts -RunsRoot $RunsDir -PreserveBinTags $preserveTags.ToArray() -PruneUnusedBins
        }

        $state = [ordered]@{
            tag = $targetTag
            exe_path = $targetExe
            asset = $assetFileName
            mode = "portable"
            downloaded_at = (Get-Date).ToUniversalTime().ToString("o")
        }
        Write-Utf8Atomic -Path $StateFile -Content ($state | ConvertTo-Json)

        return [ordered]@{
            tag = $targetTag
            exe_path = $targetExe
            mode = "portable"
            skipped = $false
            downloaded_at = $state.downloaded_at
        }
    }
    if ($Json) { $out | ConvertTo-Json -Compress } else { Write-Output $out.exe_path }
    exit 0
}

# Explicit -Installer mode (never used by default sandbox dogfooding)
$StateFile = Join-Path $RunsDir "installed.json"
$tauriConfPath = [System.IO.Path]::Combine($RepoRoot, "src-tauri", "crates", "bcm-app", "tauri.conf.json")
$productName = "BCM Terminal"
if (Test-Path $tauriConfPath) {
    $tauriConf = Get-Content $tauriConfPath -Raw -Encoding UTF8 | ConvertFrom-Json
    if ($tauriConf.productName) {
        $productName = [string]$tauriConf.productName
    }
}

function Resolve-InstalledExe {
    param([string]$Product)
    $productNames = @($Product)
    if ($Product -ne "Binance") {
        $productNames += "Binance"
    }
    $candidates = @()
    foreach ($p in $productNames) {
        $candidates += @(
            ([System.IO.Path]::Combine($env:LOCALAPPDATA, $p, "binance-copy-monitor.exe")),
            ([System.IO.Path]::Combine($env:ProgramFiles, $p, "binance-copy-monitor.exe")),
            ([System.IO.Path]::Combine(${env:ProgramFiles(x86)}, $p, "binance-copy-monitor.exe"))
        ) | Where-Object { $_ -and (Test-Path $_ -PathType Leaf) }
    }
    if ($candidates.Count -gt 0) {
        return [string]$candidates[0]
    }
    return $null
}

$cachedInstallerOut = Test-CachedInstallOutput -StateFile $StateFile -TargetTag $targetTag -Mode "installer" -Force:$Force
if ($null -ne $cachedInstallerOut) {
    if ($Json) { $cachedInstallerOut | ConvertTo-Json -Compress } else { Write-Output $cachedInstallerOut.exe_path }
    exit 0
}

$installerLockPath = Join-Path $TmpDir "install-installer.lock"
$out = Invoke-WithInstallLock -LockPath $installerLockPath -Action {
    $lockedCached = Test-CachedInstallOutput -StateFile $StateFile -TargetTag $targetTag -Mode "installer" -Force:$Force
    if ($null -ne $lockedCached) {
        return $lockedCached
    }

    $dlNonce = [Guid]::NewGuid().ToString("N").Substring(0, 8)
    $dlDir = Join-Path $TmpDir ("installer-{0}-{1}-{2}" -f $targetTag, $PID, $dlNonce)
    if (Test-Path $dlDir) { Remove-Item -Recurse -Force $dlDir }
    New-Item -ItemType Directory -Force -Path $dlDir | Out-Null

    $setupName = ""
    try {
        Write-Host "==> Downloading $targetTag Windows amd64 NSIS setup..." -ForegroundColor Cyan
        $setupExit = Invoke-GhWithTimeout -Arguments @("release", "download", $targetTag, "--repo", $Repo, "--pattern", "*windows-amd64-setup.exe", "--dir", $dlDir)
        if ($setupExit -ne 0) {
            throw "gh release download failed for $targetTag"
        }

        $setup = Get-ChildItem $dlDir -Filter "*windows-amd64-setup.exe" | Select-Object -First 1
        if (-not $setup) {
            throw "No *windows-amd64-setup.exe found in $dlDir"
        }
        $setupName = $setup.Name
        Assert-ReleaseAssetSha256 -Repo $Repo -Tag $targetTag -DownloadDir $dlDir -AssetPath $setup.FullName -AssetName $setup.Name -AllowMissingChecksums:$AllowMissingChecksums

        Write-Host "==> Installing $($setup.Name) silently (/S)..." -ForegroundColor Cyan
        $proc = Start-Process -FilePath $setup.FullName -ArgumentList "/S" -Wait -PassThru
        if ($proc.ExitCode -ne 0) {
            throw "NSIS silent install failed with exit code $($proc.ExitCode)"
        }
    } finally {
        if (Test-Path -LiteralPath $dlDir) {
            Remove-Item -LiteralPath $dlDir -Recurse -Force -ErrorAction SilentlyContinue
        }
    }

    $exePath = Resolve-InstalledExe -Product $productName
    if (Get-Command Clear-DogfoodStaleArtifacts -ErrorAction SilentlyContinue) {
        Clear-DogfoodStaleArtifacts -RunsRoot $RunsDir
    }
    if (-not $exePath) {
        throw "Installed binary binance-copy-monitor.exe not found under LOCALAPPDATA or ProgramFiles for product '$productName'"
    }

    $state = [ordered]@{
        tag = $targetTag
        exe_path = $exePath
        setup_file = $setupName
        mode = "installer"
        installed_at = (Get-Date).ToUniversalTime().ToString("o")
    }
    Write-Utf8Atomic -Path $StateFile -Content ($state | ConvertTo-Json)

    return [ordered]@{
        tag = $targetTag
        exe_path = $exePath
        mode = "installer"
        skipped = $false
        installed_at = $state.installed_at
    }
}
if ($Json) { $out | ConvertTo-Json -Compress } else { Write-Output $out.exe_path }
