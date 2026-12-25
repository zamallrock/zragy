#!/bin/sh
# ZRagy POSIX launcher: fast-path for prebuilt bin/ or cached Desktop binaries,
# with automatic GitHub Release download / local cargo build fallback.
set -eu

if [ $# -lt 1 ]; then
    echo "usage: $0 <zragy|zragy-hook|zragy-mcp|--bootstrap> [args...]" >&2
    exit 1
fi

BIN="$1"
shift

SCRIPT_DIR=$(CDPATH= cd -- "$(dirname -- "$0")" && pwd)
PLUGIN_DIR=$(CDPATH= cd -- "$SCRIPT_DIR/.." && pwd)
H="${HOME:-/data/user/0/com.agy.zr/files}"
CACHE_BIN="$H/.config/zragy/bin"
LOCK_DIR="$H/.config/zragy/.bootstrap.lock"

VER="dev"
if [ -f "$PLUGIN_DIR/plugin.json" ]; then
    PARSED_VER=$(sed -n 's/.*"version"[[:space:]]*:[[:space:]]*"\([^"]*\)".*/\1/p' "$PLUGIN_DIR/plugin.json" | head -n 1)
    if [ -n "$PARSED_VER" ]; then
        VER="$PARSED_VER"
    fi
fi

OS=""
EXE=""
IS_ANDROID_BIONIC=0
case "$(uname -s 2>/dev/null || true)" in
    Linux*)
        OS="linux"
        if [ -n "${ANDROID_ROOT:-}" ] || { [ -x /system/bin/linker64 ] && [ ! -e /lib/ld-linux-aarch64.so.1 ] && [ ! -e /lib64/ld-linux-x86-64.so.2 ]; }; then
            IS_ANDROID_BIONIC=1
        fi
        ;;
    Darwin*) OS="darwin" ;;
    MINGW*|MSYS*|CYGWIN*) OS="windows"; EXE=".exe" ;;
esac

# Fast path 1: prebuilt bin/ inside the plugin directory (Android Marketplace / staged bundle)
if [ "$BIN" != "--bootstrap" ] && [ -x "$PLUGIN_DIR/bin/$BIN$EXE" ]; then
    exec "$PLUGIN_DIR/bin/$BIN$EXE" "$@"
fi

# Fast path 2: cached Desktop binaries matching current plugin version
if [ "$BIN" != "--bootstrap" ] && [ -x "$CACHE_BIN/$BIN$EXE" ]; then
    CACHED_VER=""
    if [ -f "$CACHE_BIN/.version" ]; then
        CACHED_VER=$(tr -d '\r\n' < "$CACHE_BIN/.version" 2>/dev/null || true)
    fi
    if [ "$CACHED_VER" = "$VER" ]; then
        exec "$CACHE_BIN/$BIN$EXE" "$@"
    fi
fi

# Non-blocking guard for zragy-hook so the hook timeout never fires on cold start
if [ "$BIN" = "zragy-hook" ]; then
    sh "$PLUGIN_DIR/scripts/zragy-run.sh" --bootstrap >/dev/null 2>&1 &
    printf '{}\n'
    exit 0
fi

bootstrap_binaries() {
    mkdir -p "$H/.config/zragy" "$CACHE_BIN"
    chmod 700 "$H/.config/zragy" 2>/dev/null || true

    # Atomic directory lock (wait up to 90s for another process)
    WAITED=0
    LOCKED=0
    while [ "$WAITED" -lt 90 ]; do
        if mkdir "$LOCK_DIR" 2>/dev/null; then
            LOCKED=1
            break
        fi
        sleep 1
        WAITED=$((WAITED + 1))
    done

    if [ "$LOCKED" -eq 0 ]; then
        echo "zragy: timed out waiting for bootstrap lock" >&2
        return 1
    fi

    trap 'rmdir "$LOCK_DIR" 2>/dev/null || true' EXIT INT TERM

    # Re-check cache after acquiring lock
    if [ -x "$CACHE_BIN/zragy$EXE" ] && [ -x "$CACHE_BIN/zragy-hook$EXE" ] && [ -x "$CACHE_BIN/zragy-mcp$EXE" ]; then
        CACHED_VER=""
        if [ -f "$CACHE_BIN/.version" ]; then
            CACHED_VER=$(cat "$CACHE_BIN/.version" 2>/dev/null || true)
        fi
        if [ "$CACHED_VER" = "$VER" ]; then
            rmdir "$LOCK_DIR" 2>/dev/null || true
            trap - EXIT INT TERM
            return 0
        fi
    fi

    ARCH=""
    case "$(uname -m 2>/dev/null || true)" in
        x86_64|amd64) ARCH="x86_64" ;;
        aarch64|arm64) ARCH="aarch64" ;;
    esac

    INSTALLED=0

    # Source 1: prebuilt GitHub Release archive (no Rust toolchain needed; skip glibc Linux archive on Android Bionic)
    if [ -n "$OS" ] && [ -n "$ARCH" ] && command -v curl >/dev/null 2>&1 && { [ "$OS" != "linux" ] || [ "$IS_ANDROID_BIONIC" -eq 0 ]; }; then
        TMP_BASE="${TMPDIR:-${PREFIX:+$PREFIX/tmp}}"
        TMP_BASE="${TMP_BASE:-/tmp}"
        TMP_WORK="$TMP_BASE/zragy-dl-$$"
        rm -rf "$TMP_WORK"
        mkdir -p "$TMP_WORK"
        if [ "$OS" = "windows" ]; then
            URL="https://github.com/zamallrock/zragy/releases/download/v${VER}/zragy-${OS}-${ARCH}.zip"
            TMP_ZIP="$TMP_WORK/zragy.zip"
            if curl -fsSL --connect-timeout 5 --max-time 30 "$URL" -o "$TMP_ZIP" >&2; then
                EXTRACTED=0
                if command -v unzip >/dev/null 2>&1 && unzip -oq "$TMP_ZIP" -d "$TMP_WORK" >&2; then
                    EXTRACTED=1
                elif command -v tar >/dev/null 2>&1 && tar -xf "$TMP_ZIP" -C "$TMP_WORK" >&2; then
                    EXTRACTED=1
                elif command -v powershell >/dev/null 2>&1 && powershell -NoProfile -Command "Expand-Archive -Force -Path '$TMP_ZIP' -DestinationPath '$TMP_WORK'" >&2; then
                    EXTRACTED=1
                fi
                if [ "$EXTRACTED" -eq 1 ] && [ -f "$TMP_WORK/zragy$EXE" ] && [ -f "$TMP_WORK/zragy-hook$EXE" ] && [ -f "$TMP_WORK/zragy-mcp$EXE" ]; then
                    for b in zragy zragy-hook zragy-mcp; do
                        mv -f "$TMP_WORK/$b$EXE" "$CACHE_BIN/$b$EXE.tmp"
                        chmod 755 "$CACHE_BIN/$b$EXE.tmp" 2>/dev/null || true
                        mv -f "$CACHE_BIN/$b$EXE.tmp" "$CACHE_BIN/$b$EXE"
                    done
                    printf '%s\n' "$VER" > "$CACHE_BIN/.version.tmp"
                    mv -f "$CACHE_BIN/.version.tmp" "$CACHE_BIN/.version"
                    INSTALLED=1
                fi
            fi
        elif command -v tar >/dev/null 2>&1; then
            URL="https://github.com/zamallrock/zragy/releases/download/v${VER}/zragy-${OS}-${ARCH}.tar.gz"
            TMP_TGZ="$TMP_WORK/zragy.tar.gz"
            if curl -fsSL --connect-timeout 5 --max-time 30 "$URL" -o "$TMP_TGZ" >&2; then
                if tar -xzf "$TMP_TGZ" -C "$TMP_WORK" >&2; then
                    if [ -f "$TMP_WORK/zragy" ] && [ -f "$TMP_WORK/zragy-hook" ] && [ -f "$TMP_WORK/zragy-mcp" ]; then
                        for b in zragy zragy-hook zragy-mcp; do
                            mv -f "$TMP_WORK/$b" "$CACHE_BIN/$b.tmp"
                            chmod 755 "$CACHE_BIN/$b.tmp"
                            mv -f "$CACHE_BIN/$b.tmp" "$CACHE_BIN/$b"
                        done
                        printf '%s\n' "$VER" > "$CACHE_BIN/.version.tmp"
                        mv -f "$CACHE_BIN/.version.tmp" "$CACHE_BIN/.version"
                        INSTALLED=1
                    fi
                fi
            fi
        fi
        rm -rf "$TMP_WORK"
    fi

    # Source 2: local cargo build --release fallback (zero external crates)
    if [ "$INSTALLED" -eq 0 ] && [ -f "$PLUGIN_DIR/Cargo.toml" ]; then
        CARGO_BIN=""
        if command -v cargo >/dev/null 2>&1; then
            CARGO_BIN=$(command -v cargo)
        elif [ -x "$H/.cargo/bin/cargo$EXE" ]; then
            CARGO_BIN="$H/.cargo/bin/cargo$EXE"
        fi
        if [ -n "$CARGO_BIN" ]; then
            BUILD_DIR="${CARGO_TARGET_DIR:-${PREFIX:+$PREFIX/tmp/zragy-build}}"
            BUILD_DIR="${BUILD_DIR:-${TMPDIR:-/tmp}/zragy-build}"
            echo "zragy: building native binaries via cargo (--release)..." >&2
            if "$CARGO_BIN" build --release --manifest-path "$PLUGIN_DIR/Cargo.toml" --target-dir "$BUILD_DIR" >&2; then
                if [ -f "$BUILD_DIR/release/zragy$EXE" ] && [ -f "$BUILD_DIR/release/zragy-hook$EXE" ] && [ -f "$BUILD_DIR/release/zragy-mcp$EXE" ]; then
                    for b in zragy zragy-hook zragy-mcp; do
                        cp -f "$BUILD_DIR/release/$b$EXE" "$CACHE_BIN/$b$EXE.tmp"
                        chmod 755 "$CACHE_BIN/$b$EXE.tmp" 2>/dev/null || true
                        mv -f "$CACHE_BIN/$b$EXE.tmp" "$CACHE_BIN/$b$EXE"
                    done
                    printf '%s\n' "$VER" > "$CACHE_BIN/.version.tmp"
                    mv -f "$CACHE_BIN/.version.tmp" "$CACHE_BIN/.version"
                    INSTALLED=1
                fi
            fi
        fi
    fi

    rmdir "$LOCK_DIR" 2>/dev/null || true
    trap - EXIT INT TERM

    if [ "$INSTALLED" -eq 1 ]; then
        return 0
    fi
    return 1
}

bootstrap_binaries || true

if [ "$BIN" = "--bootstrap" ]; then
    exit 0
fi

if [ -x "$CACHE_BIN/$BIN$EXE" ]; then
    exec "$CACHE_BIN/$BIN$EXE" "$@"
fi

echo "zragy: binary '$BIN' not found. Install Rust (cargo) or download a release binary into $CACHE_BIN" >&2
exit 1
