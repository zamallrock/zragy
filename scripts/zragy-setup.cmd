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
    for /f "usebackq delims=" %%V in (`powershell -NoProfile -Command "(Get-Content -Raw '%PLUGIN_DIR%\plugin.json' | ConvertFrom-Json).version" 2^>nul`) do (
        if not "%%V"=="" set "VER=%%V"
    )
)

if not exist "%CACHE_BIN%" mkdir "%CACHE_BIN%" 2>nul
set "URL=https://github.com/zamallrock/zragy/releases/download/v%VER%/zragy-windows-x86_64.zip"
set "TMP_WORK=%TEMP%\zragy-setup-%RANDOM%"
mkdir "%TMP_WORK%" 2>nul
set "TMP_ZIP=%TMP_WORK%\zragy.zip"

echo [1/3] Downloading ZRagy v%VER% Windows binaries...
powershell -NoProfile -ExecutionPolicy Bypass -Command "try { [Net.ServicePointManager]::SecurityProtocol = [Net.SecurityProtocolType]::Tls12; Invoke-WebRequest -Uri '%URL%' -OutFile '%TMP_ZIP%' -UseBasicParsing; Expand-Archive -Force -Path '%TMP_ZIP%' -DestinationPath '%TMP_WORK%'; exit 0 } catch { exit 1 }"
if errorlevel 1 (
    rmdir /s /q "%TMP_WORK%" 2>nul
    echo ERROR: Failed to download %URL% 1>&2
    exit /b 1
)

for %%B in (zragy zragy-hook zragy-mcp) do (
    if exist "%TMP_WORK%\%%B.exe" move /y "%TMP_WORK%\%%B.exe" "%CACHE_BIN%\%%B.exe" >nul
)
echo %VER%> "%CACHE_BIN%\.version"
rmdir /s /q "%TMP_WORK%" 2>nul

echo [2/3] Configuring hooks.json and mcp_config.json for native Windows execution...
set "HOOK_EXE=%CACHE_BIN%\zragy-hook.exe"
set "MCP_EXE=%CACHE_BIN%\zragy-mcp.exe"
powershell -NoProfile -ExecutionPolicy Bypass -Command ^
    "$hook = '%HOOK_EXE%'; $mcp = '%MCP_EXE%'; " ^
    "@{ zragy = @{ PreInvocation = @(@{ type = 'command'; command = $hook; timeout = 180 }) } } | ConvertTo-Json -Depth 6 | Set-Content -Path '%PLUGIN_DIR%\hooks.json' -Encoding UTF8; " ^
    "@{ mcpServers = @{ zragy = @{ command = $mcp; args = @() } } } | ConvertTo-Json -Depth 6 | Set-Content -Path '%PLUGIN_DIR%\mcp_config.json' -Encoding UTF8"
if errorlevel 1 (
    echo ERROR: Failed to update hooks.json / mcp_config.json 1>&2
    exit /b 1
)

echo [3/3] Done! Restart Antigravity Desktop, then run /zragy-status or /zragy-login.
exit /b 0
