<#
.SYNOPSIS
    VaultRelay zero-compile installer for Windows (x86_64).

.DESCRIPTION
    Downloads the prebuilt VaultRelay Windows archive and SHA256SUMS.txt from
    GitHub Releases, verifies the SHA-256 checksum, extracts vaultrelay.exe to
    %LOCALAPPDATA%\vaultrelay\bin (or $env:VAULTRELAY_INSTALL_DIR), and
    idempotently adds the directory to the User PATH.

.EXAMPLE
    irm https://raw.githubusercontent.com/waterdolphinkiller/vaultrelay/main/scripts/install.ps1 | iex

.EXAMPLE
    $env:VAULTRELAY_VERSION = "v0.1.0"
    irm https://raw.githubusercontent.com/waterdolphinkiller/vaultrelay/main/scripts/install.ps1 | iex
#>

& {
    Set-StrictMode -Version Latest
    $ErrorActionPreference = 'Stop'

    # Ensure TLS 1.2 is enabled on Windows PowerShell 5.1
    try {
        [Net.ServicePointManager]::SecurityProtocol = `
            [Net.ServicePointManager]::SecurityProtocol -bor [Net.SecurityProtocolType]::Tls12
    } catch {
        # PowerShell 7+ / .NET 6+ uses OS TLS defaults
    }

    $Repo = 'waterdolphinkiller/vaultrelay'
    $Target = 'x86_64-pc-windows-msvc'
    $Asset = "vaultrelay-$Target.zip"
    $BinName = 'vaultrelay.exe'

    $Arch = $env:PROCESSOR_ARCHITECTURE
    if ($Arch -and ($Arch -notmatch '^(AMD64|x86_64|EM64T)$')) {
        Write-Warning "Detected architecture '$Arch'. Prebuilt Windows release targets x86_64 (AMD64); ARM64 Windows runs it via x64 emulation."
    }

    $InstallDir = if ($env:VAULTRELAY_INSTALL_DIR) {
        $env:VAULTRELAY_INSTALL_DIR
    } else {
        Join-Path $env:LOCALAPPDATA 'vaultrelay\bin'
    }

    $RequestedVersion = $env:VAULTRELAY_VERSION
    if ($RequestedVersion -and ($RequestedVersion -ne 'latest')) {
        $Tag = if ($RequestedVersion.StartsWith('v')) { $RequestedVersion } else { "v$RequestedVersion" }
        $BaseUrl = "https://github.com/$Repo/releases/download/$Tag"
        $VersionLabel = $Tag
    } else {
        $BaseUrl = "https://github.com/$Repo/releases/latest/download"
        $VersionLabel = 'latest'
    }

    $TempDir = Join-Path ([System.IO.Path]::GetTempPath()) ("vaultrelay-install-" + [Guid]::NewGuid().ToString('N'))

    try {
        New-Item -ItemType Directory -Path $TempDir -Force | Out-Null

        $ArchivePath = Join-Path $TempDir $Asset
        $ChecksumsPath = Join-Path $TempDir 'SHA256SUMS.txt'

        Write-Host "Installing VaultRelay ($VersionLabel) for $Target..."
        $IwrParams = @{ UseBasicParsing = $true }
        Invoke-WebRequest -Uri "$BaseUrl/$Asset" -OutFile $ArchivePath @IwrParams
        Invoke-WebRequest -Uri "$BaseUrl/SHA256SUMS.txt" -OutFile $ChecksumsPath @IwrParams

        $ExpectedHash = $null
        foreach ($Line in (Get-Content -Path $ChecksumsPath)) {
            if ($Line -match '^\s*([0-9a-fA-F]{64})\s+\*?(.+?)\s*$') {
                if ($Matches[2] -eq $Asset) {
                    $ExpectedHash = $Matches[1].ToLowerInvariant()
                    break
                }
            }
        }

        if (-not $ExpectedHash) {
            throw "Checksum entry for '$Asset' was not found in SHA256SUMS.txt."
        }

        $ActualHash = (Get-FileHash -Path $ArchivePath -Algorithm SHA256).Hash.ToLowerInvariant()
        if ($ActualHash -ne $ExpectedHash) {
            throw "SHA-256 verification failed for $Asset (expected $ExpectedHash, got $ActualHash)."
        }
        Write-Host "Verified SHA-256 checksum ($ActualHash)."

        $ExtractDir = Join-Path $TempDir 'extract'
        Expand-Archive -Path $ArchivePath -DestinationPath $ExtractDir -Force

        $ExtractedBin = Join-Path $ExtractDir $BinName
        if (-not (Test-Path -Path $ExtractedBin -PathType Leaf)) {
            throw "Expected binary '$BinName' was not found inside $Asset."
        }

        New-Item -ItemType Directory -Path $InstallDir -Force | Out-Null
        $DestBin = Join-Path $InstallDir $BinName
        Copy-Item -Path $ExtractedBin -Destination $DestBin -Force

        # Idempotently add InstallDir to User PATH
        $NormalizedInstall = $InstallDir.TrimEnd('\')
        $UserPath = [Environment]::GetEnvironmentVariable('Path', 'User')
        $UserEntries = if ($UserPath) {
            @($UserPath -split ';' | Where-Object { $_ -and $_.Trim() -ne '' })
        } else {
            @()
        }

        $AlreadyInUserPath = $false
        foreach ($Entry in $UserEntries) {
            if ($Entry.Trim().TrimEnd('\').Equals($NormalizedInstall, [StringComparison]::OrdinalIgnoreCase)) {
                $AlreadyInUserPath = $true
                break
            }
        }

        if (-not $AlreadyInUserPath) {
            $NewUserPath = (@($UserEntries) + @($InstallDir)) -join ';'
            [Environment]::SetEnvironmentVariable('Path', $NewUserPath, 'User')
            Write-Host "Added '$InstallDir' to your User PATH (restart open terminals to pick it up)."
        }

        # Also update current PowerShell session PATH so vaultrelay works immediately
        $SessionEntries = @($env:PATH -split ';' | Where-Object { $_ -and $_.Trim() -ne '' })
        $AlreadyInSession = $false
        foreach ($Entry in $SessionEntries) {
            if ($Entry.Trim().TrimEnd('\').Equals($NormalizedInstall, [StringComparison]::OrdinalIgnoreCase)) {
                $AlreadyInSession = $true
                break
            }
        }
        if (-not $AlreadyInSession) {
            $env:PATH = "$InstallDir;$env:PATH"
        }

        Write-Host ''
        try {
            $InstalledVer = (& $DestBin --version) | Select-Object -First 1
            Write-Host "Installed $InstalledVer to $DestBin"
        } catch {
            Write-Host "Installed $BinName to $DestBin"
        }

        Write-Host ''
        Write-Host 'Next step:'
        Write-Host '  vaultrelay init "$HOME\MyObsidianVault" --scope Projects,Decisions,Pitfalls'
    } finally {
        if (Test-Path -Path $TempDir) {
            Remove-Item -Path $TempDir -Recurse -Force -ErrorAction SilentlyContinue
        }
    }
}
