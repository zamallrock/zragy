#!/bin/sh
# ZRagy POSIX launcher: fast-path for prebuilt bin/ or cached Desktop binaries,
# with SHA-256 verified GitHub Release download / local cargo build fallback.
set -eu

if [ $# -lt 1 ]; then
    echo "usage: $0 <zragy|zragy-hook|zragy-mcp|--bootstrap> [args...]" >&2
    exit 1
fi

BIN="$1"
shift
case "$BIN" in
    zragy|zragy-hook|zragy-mcp|--bootstrap) ;;
    *)
        echo "zragy: invalid binary target '$BIN'" >&2
        exit 1
        ;;
esac

SCRIPT_DIR=$(CDPATH= cd -- "$(dirname -- "$0")" && pwd)
PLUGIN_DIR=$(CDPATH= cd -- "$SCRIPT_DIR/.." && pwd)
H="${HOME:-/data/user/0/com.agy.zr/files}"
CACHE_BIN="$H/.config/zragy/bin"
LOCK_DIR="$H/.config/zragy/.bootstrap.lock"

VER="dev"
if [ -f "$PLUGIN_DIR/plugin.json" ]; then
    PARSED_VER=$(sed -n 's/.*"version"[[:space:]]*:[[:space:]]*"\([^"]*\)".*/\1/p' "$PLUGIN_DIR/plugin.json" | head -n 1)
    if [ -n "$PARSED_VER" ]; then
        case "$PARSED_VER" in
            *[!0-9A-Za-z._-]*) VER="dev" ;;
            *) VER="$PARSED_VER" ;;
        esac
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
    export ZRAGY_PLUGIN_DIR="$PLUGIN_DIR"
    exec "$PLUGIN_DIR/bin/$BIN$EXE" "$@"
fi

# Fast path 2: cached Desktop binaries matching current plugin version
if [ "$BIN" != "--bootstrap" ] && [ -x "$CACHE_BIN/$BIN$EXE" ]; then
    CACHED_VER=""
    if [ -f "$CACHE_BIN/.version" ]; then
        CACHED_VER=$(tr -d '\r\n' < "$CACHE_BIN/.version" 2>/dev/null || true)
    fi
    if [ "$CACHED_VER" = "$VER" ]; then
        export ZRAGY_PLUGIN_DIR="$PLUGIN_DIR"
        exec "$CACHE_BIN/$BIN$EXE" "$@"
    fi
fi

# Non-blocking guard for zragy-hook so the hook timeout never fires on cold start
if [ "$BIN" = "zragy-hook" ]; then
    sh "$PLUGIN_DIR/scripts/zragy-run.sh" --bootstrap >/dev/null 2>&1 &
    printf '{}\n'
    exit 0
fi

verify_sha256() {
    SUMS_FILE="$1"
    ASSET_NAME="$2"
    TARGET_FILE="$3"

    EXPECTED=$(awk -v asset="$ASSET_NAME" '{
        f = $2
        sub(/^\*/, "", f)
        if (f == asset) { print tolower($1); exit }
    }' "$SUMS_FILE" 2>/dev/null || true)

    case "$EXPECTED" in
        [0-9a-f][0-9a-f][0-9a-f][0-9a-f][0-9a-f][0-9a-f][0-9a-f][0-9a-f]*)
            if [ "${#EXPECTED}" -ne 64 ]; then
                echo "zragy: invalid SHA-256 entry for $ASSET_NAME" >&2
                return 1
            fi
            ;;
        *)
            echo "zragy: SHA-256 entry missing for $ASSET_NAME" >&2
            return 1
            ;;
    esac

    ACTUAL=""
    if command -v sha256sum >/dev/null 2>&1; then
        ACTUAL=$(sha256sum "$TARGET_FILE" | awk '{print tolower($1)}')
    elif command -v shasum >/dev/null 2>&1; then
        ACTUAL=$(shasum -a 256 "$TARGET_FILE" | awk '{print tolower($1)}')
    elif command -v openssl >/dev/null 2>&1; then
        ACTUAL=$(openssl dgst -sha256 "$TARGET_FILE" | awk '{print tolower($NF)}')
    elif command -v powershell >/dev/null 2>&1; then
        ACTUAL=$(TARGET_FILE="$TARGET_FILE" powershell -NoProfile -Command '(Get-FileHash -LiteralPath $env:TARGET_FILE -Algorithm SHA256).Hash.ToLower()' 2>/dev/null | tr -d '\r\n' || true)
    fi

    if [ -z "$ACTUAL" ] || [ "$ACTUAL" != "$EXPECTED" ]; then
        echo "zragy: SHA-256 verification failed for $ASSET_NAME" >&2
        return 1
    fi
    return 0
}

clear_stale_lock() {
    if [ ! -d "$LOCK_DIR" ]; then
        return 0
    fi
    OLD_PID=""
    if [ -f "$LOCK_DIR/pid" ]; then
        OLD_PID=$(tr -d ' \r\n\t' < "$LOCK_DIR/pid" 2>/dev/null || true)
    fi
    if [ -n "$OLD_PID" ]; then
        case "$OLD_PID" in
            *[!0-9]*) OLD_PID="" ;;
        esac
    fi
    if [ -n "$OLD_PID" ] && ! kill -0 "$OLD_PID" 2>/dev/null; then
        rm -rf "$LOCK_DIR" 2>/dev/null || true
        return 0
    fi
    if command -v find >/dev/null 2>&1; then
        STALE=$(find "$LOCK_DIR" -maxdepth 0 -mmin +5 2>/dev/null || true)
        if [ -n "$STALE" ]; then
            rm -rf "$LOCK_DIR" 2>/dev/null || true
        fi
    fi
}

bootstrap_binaries() {
    mkdir -p "$H/.config/zragy" "$CACHE_BIN"
    chmod 700 "$H/.config/zragy" "$CACHE_BIN" 2>/dev/null || true

    # Atomic directory lock with stale PID / age recovery (wait up to 90s)
    WAITED=0
    LOCKED=0
    while [ "$WAITED" -lt 90 ]; do
        clear_stale_lock
        if mkdir "$LOCK_DIR" 2>/dev/null; then
            printf '%s\n' "$$" > "$LOCK_DIR/pid" 2>/dev/null || true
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

    TMP_WORK=""
    TMP_BUILD=""
    trap 'rm -rf "$LOCK_DIR" ${TMP_WORK:+"$TMP_WORK"} ${TMP_BUILD:+"$TMP_BUILD"} 2>/dev/null || true' EXIT INT TERM

    # Re-check cache after acquiring lock
    if [ -x "$CACHE_BIN/zragy$EXE" ] && [ -x "$CACHE_BIN/zragy-hook$EXE" ] && [ -x "$CACHE_BIN/zragy-mcp$EXE" ]; then
        CACHED_VER=""
        if [ -f "$CACHE_BIN/.version" ]; then
            CACHED_VER=$(tr -d '\r\n' < "$CACHE_BIN/.version" 2>/dev/null || true)
        fi
        if [ "$CACHED_VER" = "$VER" ]; then
            rm -rf "$LOCK_DIR" 2>/dev/null || true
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

    # Source 1: SHA-256 verified GitHub Release archive inside private 0700 staging dir
    if [ "$VER" != "dev" ] && [ -n "$OS" ] && [ -n "$ARCH" ] && command -v curl >/dev/null 2>&1 && { [ "$OS" != "linux" ] || [ "$IS_ANDROID_BIONIC" -eq 0 ]; }; then
        if command -v mktemp >/dev/null 2>&1; then
            TMP_WORK=$(mktemp -d "$H/.config/zragy/.dl.XXXXXX")
        else
            TMP_WORK="$H/.config/zragy/.dl-$$-$(date +%s 2>/dev/null || echo 0)"
            (umask 077 && mkdir "$TMP_WORK")
        fi
        chmod 700 "$TMP_WORK" 2>/dev/null || true
        SUMS_URL="https://github.com/zamallrock/zragy/releases/download/v${VER}/SHA256SUMS.txt"
        TMP_SUMS="$TMP_WORK/SHA256SUMS.txt"

        if [ "$OS" = "windows" ]; then
            ASSET="zragy-${OS}-${ARCH}.zip"
            URL="https://github.com/zamallrock/zragy/releases/download/v${VER}/${ASSET}"
            TMP_ZIP="$TMP_WORK/zragy.zip"
            if curl -q -fsSL --proto '=https' --proto-redir '=https' --tlsv1.2 --connect-timeout 5 --max-time 30 "$SUMS_URL" -o "$TMP_SUMS" >&2 \
                && curl -q -fsSL --proto '=https' --proto-redir '=https' --tlsv1.2 --connect-timeout 5 --max-time 30 "$URL" -o "$TMP_ZIP" >&2 \
                && verify_sha256 "$TMP_SUMS" "$ASSET" "$TMP_ZIP"; then
                EXTRACTED=0
                if command -v unzip >/dev/null 2>&1 && unzip -oq "$TMP_ZIP" -d "$TMP_WORK" >&2; then
                    EXTRACTED=1
                elif command -v tar >/dev/null 2>&1 && tar -xf "$TMP_ZIP" -C "$TMP_WORK" >&2; then
                    EXTRACTED=1
                elif command -v powershell >/dev/null 2>&1 && TMP_ZIP="$TMP_ZIP" TMP_WORK="$TMP_WORK" powershell -NoProfile -Command 'Expand-Archive -Force -LiteralPath $env:TMP_ZIP -DestinationPath $env:TMP_WORK' >&2; then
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
            ASSET="zragy-${OS}-${ARCH}.tar.gz"
            URL="https://github.com/zamallrock/zragy/releases/download/v${VER}/${ASSET}"
            TMP_TGZ="$TMP_WORK/zragy.tar.gz"
            if curl -q -fsSL --proto '=https' --proto-redir '=https' --tlsv1.2 --connect-timeout 5 --max-time 30 "$SUMS_URL" -o "$TMP_SUMS" >&2 \
                && curl -q -fsSL --proto '=https' --proto-redir '=https' --tlsv1.2 --connect-timeout 5 --max-time 30 "$URL" -o "$TMP_TGZ" >&2 \
                && verify_sha256 "$TMP_SUMS" "$ASSET" "$TMP_TGZ"; then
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
            if [ -n "${CARGO_TARGET_DIR:-}" ]; then
                BUILD_DIR="$CARGO_TARGET_DIR"
            else
                if command -v mktemp >/dev/null 2>&1; then
                    TMP_BUILD=$(mktemp -d "$H/.config/zragy/.build.XXXXXX")
                else
                    TMP_BUILD="$H/.config/zragy/.build-$$-$(date +%s 2>/dev/null || echo 0)"
                    (umask 077 && mkdir "$TMP_BUILD")
                fi
                chmod 700 "$TMP_BUILD" 2>/dev/null || true
                BUILD_DIR="$TMP_BUILD"
            fi
            LOCK_FLAG=""
            if [ -f "$PLUGIN_DIR/Cargo.lock" ]; then
                LOCK_FLAG="--locked"
            fi
            echo "zragy: building native binaries via cargo (--release)..." >&2
            if "$CARGO_BIN" build --release $LOCK_FLAG --manifest-path "$PLUGIN_DIR/Cargo.toml" --target-dir "$BUILD_DIR" >&2; then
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
            if [ -n "$TMP_BUILD" ]; then
                rm -rf "$TMP_BUILD"
                TMP_BUILD=""
            fi
        fi
    fi

    rm -rf "$LOCK_DIR" 2>/dev/null || true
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
    export ZRAGY_PLUGIN_DIR="$PLUGIN_DIR"
    exec "$CACHE_BIN/$BIN$EXE" "$@"
fi

echo "zragy: binary '$BIN' not found. Install Rust (cargo) or download a release binary into $CACHE_BIN" >&2
exit 1
