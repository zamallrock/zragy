@echo off
setlocal enabledelayedexpansion

set "SCRIPT_DIR=%~dp0"
for %%I in ("%SCRIPT_DIR%..") do set "PLUGIN_DIR=%%~fI"
if defined USERPROFILE (
    set "CACHE_BIN=%USERPROFILE%\.config\zragy\bin"
) else (
    set "CACHE_BIN=%HOME%\.config\zragy\bin"
)

set "VER=1.3.3-zr"
if exist "%PLUGIN_DIR%\plugin.json" (
    for /f "usebackq delims=" %%V in (`powershell -NoProfile -Command "$p = $env:PLUGIN_DIR + '\plugin.json'; (Get-Content -Raw -LiteralPath $p | ConvertFrom-Json).version" 2^>nul`) do (
        if not "%%V"=="" set "VER=%%V"
    )
)

if not exist "%CACHE_BIN%" mkdir "%CACHE_BIN%" 2>nul
set "URL=https://github.com/zamallrock/zragy/releases/download/v%VER%/zragy-windows-x86_64.zip"
set "TMP_WORK=%TEMP%\zragy-setup-%RANDOM%"
mkdir "%TMP_WORK%" 2>nul
set "TMP_ZIP=%TMP_WORK%\zragy.zip"

echo [1/3] Downloading ZRagy v%VER% Windows binaries...
powershell -NoProfile -ExecutionPolicy Bypass -Command "try { [Net.ServicePointManager]::SecurityProtocol = [Net.SecurityProtocolType]::Tls12; Invoke-WebRequest -Uri $env:URL -OutFile $env:TMP_ZIP -UseBasicParsing; Expand-Archive -Force -LiteralPath $env:TMP_ZIP -DestinationPath $env:TMP_WORK; exit 0 } catch { exit 1 }"
if errorlevel 1 (
    rmdir /s /q "%TMP_WORK%" 2>nul
    echo ERROR: Failed to download %URL% 1>&2
    exit /b 1
)

for %%B in (zragy zragy-hook zragy-mcp) do (
    if exist "%TMP_WORK%\%%B.exe" move /y "%TMP_WORK%\%%B.exe" "%CACHE_BIN%\%%B.exe" >nul
)
powershell -NoProfile -ExecutionPolicy Bypass -Command "$utf8 = [System.Text.UTF8Encoding]::new($false); [System.IO.File]::WriteAllText((Join-Path $env:CACHE_BIN '.version'), ($env:VER + \"`n\"), $utf8)"
rmdir /s /q "%TMP_WORK%" 2>nul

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
