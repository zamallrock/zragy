@echo off
setlocal enabledelayedexpansion

set "SCRIPT_DIR=%~dp0"
for %%I in ("%SCRIPT_DIR%..") do set "PLUGIN_DIR=%%~fI"
if defined USERPROFILE (
    set "CACHE_BIN=%USERPROFILE%\.config\zragy\bin"
) else (
    set "CACHE_BIN=%HOME%\.config\zragy\bin"
)

set "VER=1.3.10-zr"
if exist "%PLUGIN_DIR%\plugin.json" (
    for /f "usebackq delims=" %%V in (`powershell -NoProfile -Command "$p = Join-Path $env:PLUGIN_DIR 'plugin.json'; $v = [string](Get-Content -Raw -LiteralPath $p | ConvertFrom-Json).version; if ($v -match '^[0-9A-Za-z._-]+$') { $v }" 2^>nul`) do (
        if not "%%V"=="" set "VER=%%V"
    )
)

if not exist "%CACHE_BIN%" mkdir "%CACHE_BIN%" 2>nul
set "ASSET=zragy-windows-x86_64.zip"
set "URL=https://github.com/zamallrock/zragy/releases/download/v%VER%/%ASSET%"
set "SUMS_URL=https://github.com/zamallrock/zragy/releases/download/v%VER%/SHA256SUMS.txt"

echo [1/3] Downloading and verifying ZRagy v%VER% Windows binaries...
powershell -NoProfile -ExecutionPolicy Bypass -Command "try { [Net.ServicePointManager]::SecurityProtocol = [Net.ServicePointManager]::SecurityProtocol -bor [Net.SecurityProtocolType]::Tls12; $work = Join-Path $env:CACHE_BIN ('.tmp-' + [Guid]::NewGuid().ToString('N')); New-Item -ItemType Directory -Force -Path $work | Out-Null; $zip = Join-Path $work $env:ASSET; $sums = Join-Path $work 'SHA256SUMS.txt'; Invoke-WebRequest -Uri $env:SUMS_URL -OutFile $sums -UseBasicParsing -TimeoutSec 30; Invoke-WebRequest -Uri $env:URL -OutFile $zip -UseBasicParsing -TimeoutSec 30; $line = Get-Content -LiteralPath $sums | Where-Object { $_ -match ('^[0-9a-fA-F]{64}\s+\*?' + [regex]::Escape($env:ASSET) + '$') } | Select-Object -First 1; if (-not $line) { throw 'SHA-256 entry missing' }; $expected = ($line -split '\s+')[0].ToLower(); $actual = (Get-FileHash -LiteralPath $zip -Algorithm SHA256).Hash.ToLower(); if ($actual -ne $expected) { throw 'SHA-256 mismatch' }; Expand-Archive -Force -LiteralPath $zip -DestinationPath $work; foreach ($b in 'zragy','zragy-hook','zragy-mcp') { $src = Join-Path $work ($b + '.exe'); if (-not (Test-Path -LiteralPath $src)) { throw ('Missing binary: ' + $b) }; Move-Item -Force -LiteralPath $src -Destination (Join-Path $env:CACHE_BIN ($b + '.exe')) }; Remove-Item -Recurse -Force -LiteralPath $work; exit 0 } catch { Write-Error $_; if ($work -and (Test-Path -LiteralPath $work)) { Remove-Item -Recurse -Force -LiteralPath $work }; exit 1 }"
if errorlevel 1 (
    echo ERROR: Failed to download or verify %URL% 1>&2
    exit /b 1
)

powershell -NoProfile -ExecutionPolicy Bypass -Command "$utf8 = [System.Text.UTF8Encoding]::new($false); [System.IO.File]::WriteAllText((Join-Path $env:CACHE_BIN '.version'), ($env:VER + \"`n\"), $utf8)"

echo [2/3] Configuring hooks.json and mcp_config.json for native Windows execution...
set "HOOK_EXE=%CACHE_BIN%\zragy-hook.exe"
set "MCP_EXE=%CACHE_BIN%\zragy-mcp.exe"
powershell -NoProfile -ExecutionPolicy Bypass -Command "$utf8 = [System.Text.UTF8Encoding]::new($false); $hook = $env:HOOK_EXE; if ($hook -match '\s') { $hookCmd = '\"' + $hook + '\"' } else { $hookCmd = $hook }; $mcp = $env:MCP_EXE; $hooksJson = @{ zragy = @{ PreInvocation = @(@{ type = 'command'; command = $hookCmd; timeout = 180 }) } } | ConvertTo-Json -Depth 6; $mcpJson = @{ mcpServers = @{ zragy = @{ command = $mcp; args = @() } } } | ConvertTo-Json -Depth 6; [System.IO.File]::WriteAllText((Join-Path $env:PLUGIN_DIR 'hooks.json'), $hooksJson, $utf8); [System.IO.File]::WriteAllText((Join-Path $env:PLUGIN_DIR 'mcp_config.json'), $mcpJson, $utf8)"
if errorlevel 1 (
    echo ERROR: Failed to update hooks.json / mcp_config.json 1>&2
    exit /b 1
)

echo [3/3] Done! Restart Antigravity Desktop, then run /zragy-status or /zragy-login.
exit /b 0
