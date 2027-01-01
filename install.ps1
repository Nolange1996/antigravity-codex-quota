<#
.SYNOPSIS
  One-click installer for Antigravity Codex Quota HUD plugin (Windows).
.DESCRIPTION
  Installs the native Rust MCP App plugin into %USERPROFILE%\.gemini\config\plugins\codex-quota.
  Uses a prebuilt GitHub Release binary if available (with SHA256 check), or compiles locally via Cargo.
#>
param(
    [string]$Repo = "Nolange1996/antigravity-codex-quota",
    [string]$Version = "latest",
    [switch]$BuildFromSource
)

$ErrorActionPreference = "Stop"

$pluginDir = Join-Path $env:USERPROFILE ".gemini\config\plugins\codex-quota"
$binDir = Join-Path $pluginDir "bin"
$assetsDir = Join-Path $pluginDir "assets"
$skillsDir = Join-Path $pluginDir "skills\codex-quota"
$exeTarget = Join-Path $binDir "codex-quota-mcp.exe"

Write-Host "==> Installing Antigravity Codex Quota HUD to $pluginDir" -ForegroundColor Cyan

# Check Codex CLI
$codexFound = $null
$cmd = Get-Command codex -ErrorAction SilentlyContinue
if ($cmd) { $codexFound = $cmd.Source }
if (-not $codexFound) {
    $fallback = Join-Path $env:LOCALAPPDATA "Programs\codex\codex.exe"
    if (Test-Path $fallback) { $codexFound = $fallback }
}
if ($codexFound) {
    Write-Host "    Found Codex CLI: $codexFound" -ForegroundColor Green
} else {
    Write-Warning "Codex CLI not detected in PATH. Install OpenAI Codex CLI and sign in with ChatGPT before using the plugin."
}

New-Item -ItemType Directory -Force -Path $binDir, $assetsDir, $skillsDir | Out-Null

# Safely rotate existing binary on Windows in case Antigravity currently holds a file lock on it
$oldExe = "$exeTarget.old"
if (Test-Path $oldExe) { Remove-Item $oldExe -Force -ErrorAction SilentlyContinue }
if (Test-Path $exeTarget) {
    try {
        Move-Item -Path $exeTarget -Destination $oldExe -Force
    } catch {
        Stop-Process -Name "codex-quota-mcp" -Force -ErrorAction SilentlyContinue
        Start-Sleep -Milliseconds 300
        Remove-Item $exeTarget -Force -ErrorAction SilentlyContinue
    }
}

$scriptRoot = if ($PSScriptRoot) { $PSScriptRoot } else { (Get-Location).Path }
$localCargo = Join-Path $scriptRoot "Cargo.toml"

if ($BuildFromSource -or (Test-Path $localCargo)) {
    Write-Host "==> Building native Rust binary from local source..." -ForegroundColor Cyan
    Push-Location $scriptRoot
    try {
        cargo build --release
        if ($LASTEXITCODE -ne 0) { throw "cargo build --release failed" }
        Copy-Item (Join-Path $scriptRoot "target\release\codex-quota-mcp.exe") $exeTarget -Force
        Copy-Item (Join-Path $scriptRoot "plugin\plugin.json") (Join-Path $pluginDir "plugin.json") -Force
        Copy-Item (Join-Path $scriptRoot "plugin\assets\logo.svg") (Join-Path $assetsDir "logo.svg") -Force
        Copy-Item (Join-Path $scriptRoot "plugin\skills\codex-quota\SKILL.md") (Join-Path $skillsDir "SKILL.md") -Force
        if (Test-Path (Join-Path $scriptRoot "README.md")) {
            Copy-Item (Join-Path $scriptRoot "README.md") (Join-Path $pluginDir "README.md") -Force
        }
    } finally {
        Pop-Location
    }
} else {
    $baseUrl = if ($Version -eq "latest") {
        "https://github.com/$Repo/releases/latest/download"
    } else {
        "https://github.com/$Repo/releases/download/$Version"
    }
    $rawBase = "https://raw.githubusercontent.com/$Repo/main"
    $assetName = "codex-quota-mcp-x86_64-pc-windows-msvc.exe"

    Write-Host "==> Downloading $assetName from $baseUrl ..." -ForegroundColor Cyan
    Invoke-WebRequest -UseBasicParsing -Uri "$baseUrl/$assetName" -OutFile $exeTarget

    try {
        $sums = (Invoke-WebRequest -UseBasicParsing -Uri "$baseUrl/SHA256SUMS.txt").Content
        $match = ($sums -split "`n") | Where-Object { $_ -match [regex]::Escape($assetName) } | Select-Object -First 1
        if ($match) {
            $expected = ($match.Trim() -split "\s+")[0].ToLowerInvariant()
            $actual = (Get-FileHash -Algorithm SHA256 -Path $exeTarget).Hash.ToLowerInvariant()
            if ($expected -ne $actual) {
                Remove-Item $exeTarget -Force -ErrorAction SilentlyContinue
                throw "SHA256 mismatch for $assetName (expected $expected, got $actual)"
            }
            Write-Host "    SHA256 verified OK" -ForegroundColor Green
        }
    } catch {
        Write-Warning "Skipping SHA256 verification: $($_.Exception.Message)"
    }

    Invoke-WebRequest -UseBasicParsing -Uri "$rawBase/plugin/plugin.json" -OutFile (Join-Path $pluginDir "plugin.json")
    Invoke-WebRequest -UseBasicParsing -Uri "$rawBase/plugin/assets/logo.svg" -OutFile (Join-Path $assetsDir "logo.svg")
    Invoke-WebRequest -UseBasicParsing -Uri "$rawBase/plugin/skills/codex-quota/SKILL.md" -OutFile (Join-Path $skillsDir "SKILL.md")
}

# Write mcp_config.json with the resolved absolute binary path (Antigravity expands ${PLUGIN_DATA} in args, not ${PLUGIN_ROOT} in command)
$mcpCfg = @{
    mcpServers = @{
        codex_quota = @{
            command = $exeTarget
            args = @('--data-dir=${PLUGIN_DATA}')
        }
    }
} | ConvertTo-Json -Depth 4
[System.IO.File]::WriteAllText((Join-Path $pluginDir "mcp_config.json"), $mcpCfg, (New-Object System.Text.UTF8Encoding($false)))

Write-Host "`nDone! Open Antigravity and click '+' in the side pane -> 'Codex 额度' (or ask: '查看我的 Codex 额度')." -ForegroundColor Green
