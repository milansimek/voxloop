<#
.SYNOPSIS
    VoxLoop installer for Windows 10/11.

.DESCRIPTION
    Downloads the latest VoxLoop desktop installer (NSIS x64) and optionally
    installs the `voxloop.exe` CLI + agent SKILL.md from GitHub Releases.

.EXAMPLE
    irm https://raw.githubusercontent.com/milansimek/voxloop/main/scripts/install.ps1 | iex

.EXAMPLE
    & ([scriptblock]::Create((irm https://raw.githubusercontent.com/milansimek/voxloop/main/scripts/install.ps1))) -ServerUrl "https://voice.example.ts.net" -Token "secret"
#>
[CmdletBinding()]
param(
    [string]$Version = $(if ($env:VOXLOOP_VERSION) { $env:VOXLOOP_VERSION } else { "latest" }),
    [string]$ServerUrl = $env:VOXLOOP_SERVER,
    [string]$Token = $env:VOXLOOP_TOKEN,
    [switch]$SkipDesktop,
    [switch]$SkipCli,
    [switch]$Silent
)

$ErrorActionPreference = "Stop"
[Net.ServicePointManager]::SecurityProtocol = [Net.SecurityProtocolType]::Tls12

if ($env:VOXLOOP_SKIP_DESKTOP -eq "1") { $SkipDesktop = $true }
if ($env:VOXLOOP_SKIP_CLI -eq "1")     { $SkipCli = $true }

$Repo = if ($env:VOXLOOP_REPO) { $env:VOXLOOP_REPO } else { "milansimek/voxloop" }
$InstallBinDir = Join-Path $env:LOCALAPPDATA "VoxLoop\bin"
$TempDir = Join-Path ([System.IO.Path]::GetTempPath()) ("voxloop-install-" + [Guid]::NewGuid().ToString("N").Substring(0, 8))
New-Item -ItemType Directory -Path $TempDir -Force | Out-Null

function Write-Info([string]$Msg) { Write-Host "[voxloop] $Msg" -ForegroundColor Cyan }
function Write-Ok([string]$Msg)   { Write-Host "[ok] $Msg" -ForegroundColor Green }
function Write-Warn([string]$Msg) { Write-Host "[warn] $Msg" -ForegroundColor Yellow }

function Get-ReleaseMetadata {
    $apiUrl = if ($Version -eq "latest") {
        "https://api.github.com/repos/$Repo/releases/latest"
    } else {
        "https://api.github.com/repos/$Repo/releases/tags/$Version"
    }

    Write-Info "Fetching release metadata from $Repo ($Version)..."
    $headers = @{
        "Accept"     = "application/vnd.github+json"
        "User-Agent" = "voxloop-installer"
    }
    if ($env:GITHUB_TOKEN) {
        $headers["Authorization"] = "Bearer $($env:GITHUB_TOKEN)"
    }
    return Invoke-RestMethod -Uri $apiUrl -Headers $headers -Method Get
}

function Find-Asset($Release, [string]$Pattern) {
    foreach ($asset in $Release.assets) {
        if ($asset.name -match $Pattern) {
            return $asset
        }
    }
    return $null
}

function Verify-Sha256($Release, [string]$FilePath, [string]$AssetName) {
    $shaAsset = Find-Asset $Release ("^" + [Regex]::Escape("$AssetName.sha256") + "$")
    if (-not $shaAsset) { return }

    $shaPath = Join-Path $TempDir "$AssetName.sha256"
    try {
        Invoke-WebRequest -Uri $shaAsset.browser_download_url -OutFile $shaPath -UseBasicParsing -Headers @{ "User-Agent" = "voxloop-installer" }
        $expected = (Get-Content -Path $shaPath -Raw).Trim().Split()[0].ToLowerInvariant()
        if (-not $expected) { return }
        $actual = (Get-FileHash -Path $FilePath -Algorithm SHA256).Hash.ToLowerInvariant()
        if ($expected -ne $actual) {
            throw "SHA-256 mismatch for $AssetName (expected $expected, got $actual)"
        }
        Write-Ok "Verified SHA-256 for $AssetName"
    } catch {
        if ($_.Exception.Message -like "SHA-256 mismatch*") { throw }
        Write-Warn "Skipping checksum verification for ${AssetName}: $($_.Exception.Message)"
    }
}

function Add-ToUserPath([string]$Dir) {
    $current = [Environment]::GetEnvironmentVariable("Path", "User")
    $entries = @()
    if ($current) {
        $entries = $current.Split(";") | Where-Object { $_ -and $_.Trim() -ne "" }
    }
    $already = $entries | Where-Object { $_.TrimEnd("\") -ieq $Dir.TrimEnd("\") }
    if (-not $already) {
        $newPath = (($entries + $Dir) -join ";")
        [Environment]::SetEnvironmentVariable("Path", $newPath, "User")
        Write-Ok "Added $Dir to user PATH"
    } else {
        Write-Ok "$Dir is already in user PATH"
    }
    if (-not (($env:Path.Split(";")) | Where-Object { $_.TrimEnd("\") -ieq $Dir.TrimEnd("\") })) {
        $env:Path = "$Dir;$env:Path"
    }
}

function Install-AgentSkills([string]$Tag) {
    $skillPath = Join-Path $TempDir "SKILL.md"
    $downloaded = $false
    foreach ($ref in @($Tag, "main")) {
        if (-not $ref) { continue }
        $rawUrl = "https://raw.githubusercontent.com/$Repo/$ref/skill/SKILL.md"
        try {
            Invoke-WebRequest -Uri $rawUrl -OutFile $skillPath -UseBasicParsing -Headers @{ "User-Agent" = "voxloop-installer" }
            $downloaded = $true
            break
        } catch {
            continue
        }
    }
    if (-not $downloaded) {
        Write-Warn "Could not download skill/SKILL.md; skipping agent skill installation."
        return
    }

    $agentsSkillDir = Join-Path $env:USERPROFILE ".agents\skills\voxloop"
    New-Item -ItemType Directory -Path $agentsSkillDir -Force | Out-Null
    Copy-Item -Path $skillPath -Destination (Join-Path $agentsSkillDir "SKILL.md") -Force
    Write-Ok "Installed agent skill: $agentsSkillDir\SKILL.md"

    $claudeRoot = Join-Path $env:USERPROFILE ".claude"
    if (Test-Path $claudeRoot) {
        $claudeSkillDir = Join-Path $claudeRoot "skills\voxloop"
        New-Item -ItemType Directory -Path $claudeSkillDir -Force | Out-Null
        Copy-Item -Path $skillPath -Destination (Join-Path $claudeSkillDir "SKILL.md") -Force
        Write-Ok "Installed Claude Code skill: $claudeSkillDir\SKILL.md"
    }
}

try {
    $release = Get-ReleaseMetadata
    $tag = $release.tag_name
    Write-Ok "Resolved release $tag"

    if (-not $SkipCli) {
        $cliAsset = Find-Asset $release "^voxloop-windows-x86_64\.zip$"
        if ($cliAsset) {
            $zipPath = Join-Path $TempDir $cliAsset.name
            Write-Info "Downloading voxloop CLI ($($cliAsset.name))..."
            Invoke-WebRequest -Uri $cliAsset.browser_download_url -OutFile $zipPath -UseBasicParsing -Headers @{ "User-Agent" = "voxloop-installer" }
            Verify-Sha256 $release $zipPath $cliAsset.name

            $extractDir = Join-Path $TempDir "voxloop"
            Expand-Archive -Path $zipPath -DestinationPath $extractDir -Force
            $cliExe = Get-ChildItem -Path $extractDir -Filter "voxloop.exe" -Recurse | Select-Object -First 1
            if (-not $cliExe) {
                throw "voxloop.exe was not found inside $($cliAsset.name)"
            }

            New-Item -ItemType Directory -Path $InstallBinDir -Force | Out-Null
            Copy-Item -Path $cliExe.FullName -Destination (Join-Path $InstallBinDir "voxloop.exe") -Force
            Add-ToUserPath $InstallBinDir
            Write-Ok "Installed voxloop.exe -> $InstallBinDir\voxloop.exe"

            Install-AgentSkills $tag

            if ($ServerUrl) {
                $cfgArgs = @("config", "set", "--server", $ServerUrl.TrimEnd("/"))
                if ($Token) {
                    $cfgArgs += @("--token", $Token)
                }
                & (Join-Path $InstallBinDir "voxloop.exe") @cfgArgs
                Write-Ok "Configured voxloop server URL: $ServerUrl"
            }
        } else {
            Write-Warn "No voxloop-windows-x86_64.zip asset found in release $tag; skipping CLI install."
        }
    }

    if (-not $SkipDesktop) {
        $nsisAsset = Find-Asset $release "x64-setup\.exe$"
        if (-not $nsisAsset) {
            throw "No Windows NSIS installer (*x64-setup.exe) found in release $tag."
        }

        $installerPath = Join-Path $TempDir $nsisAsset.name
        Write-Info "Downloading VoxLoop desktop installer ($($nsisAsset.name))..."
        Invoke-WebRequest -Uri $nsisAsset.browser_download_url -OutFile $installerPath -UseBasicParsing -Headers @{ "User-Agent" = "voxloop-installer" }
        Verify-Sha256 $release $installerPath $nsisAsset.name

        Write-Info "Launching VoxLoop setup wizard..."
        $procArgs = @{
            FilePath = $installerPath
            Wait     = $true
        }
        if ($Silent) {
            $procArgs["ArgumentList"] = @("/S")
        }
        Start-Process @procArgs
        Write-Ok "VoxLoop desktop installer finished."
    }

    Write-Host ""
    Write-Ok "VoxLoop installation complete!"
    if ($ServerUrl) {
        Write-Info "Open VoxLoop -> Settings -> Server URL and enter: $ServerUrl"
    } else {
        Write-Info "Open VoxLoop from the Start Menu and set your Server URL in Settings."
    }
    Write-Info "Open a new terminal window if you want to run 'voxloop' from PATH immediately."
} finally {
    if (Test-Path $TempDir) {
        Remove-Item -Path $TempDir -Recurse -Force -ErrorAction SilentlyContinue
    }
}
