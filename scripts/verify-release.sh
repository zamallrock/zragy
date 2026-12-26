#!/usr/bin/env bash
set -euo pipefail

# ZRagy pre-release verification gate (local-only in zragy repo; never copy to Android pack/).
# Checks:
#   1. cargo check --all-targets + cargo test --quiet + $HOME / Android plugin isolation
#   2. Strict Desktop vs Android hooks/timeout/content separation
#   3. Version consistency across Desktop and Android manifests
#   4. 4-way binary SHA-256 verification (release, installed Android, pack/bin, zragy.zip)
#   5. Git tracked sensitive-file & secret scan

REQUIRE_ALL=0
if [[ "${1:-}" == "--require-all" ]]; then
  REQUIRE_ALL=1
fi

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
REPO_DIR="$(cd "$SCRIPT_DIR/.." && pwd)"

if [[ -d "/data/user/0/com.agy.zr/files/usr" ]]; then
  export PREFIX="${PREFIX:-/data/user/0/com.agy.zr/files/usr}"
  export PATH="$PREFIX/bin:/data/user/0/com.agy.zr/files/runtime/bin:$PATH"
  export HOME="${HOME:-/data/user/0/com.agy.zr/files}"
  export CARGO_TARGET_DIR="${CARGO_TARGET_DIR:-$PREFIX/tmp/zragy-target}"
  export GIT_CONFIG_NOSYSTEM=1
  export GIT_EXEC_PATH="$PREFIX/libexec/git-core"
  export SSL_CERT_FILE="$PREFIX/etc/tls/cert.pem"
else
  export CARGO_TARGET_DIR="${CARGO_TARGET_DIR:-$REPO_DIR/target}"
fi

ANDROID_INST="${ZRAGY_ANDROID_INST:-/data/user/0/com.agy.zr/files/.gemini/config/plugins/zragy}"
ANDROID_PLUGINS="${ZRAGY_ANDROID_PLUGINS:-$REPO_DIR/../antigravity-android-zr-plugins}"

echo "=== ZRagy Release Gate ==="
echo "REPO_DIR        : $REPO_DIR"
echo "CARGO_TARGET_DIR: $CARGO_TARGET_DIR"
echo "ANDROID_INST    : $ANDROID_INST"
echo "ANDROID_PLUGINS : $ANDROID_PLUGINS"

# ---------------------------------------------------------------------------
# [1/5] Cargo check + tests + $HOME / Android installed plugin isolation
# ---------------------------------------------------------------------------
echo ""
echo "[1/5] Running cargo check, cargo test, and \$HOME isolation check..."

snapshot_android() {
  python3 - "$ANDROID_INST" <<'PY'
import hashlib, json, os, sys

inst = sys.argv[1]
if not os.path.isdir(inst):
    print(json.dumps({"present": False}))
    raise SystemExit(0)

skills_dir = os.path.join(inst, "skills")
skills = sorted(os.listdir(skills_dir)) if os.path.isdir(skills_dir) else []
hooks_path = os.path.join(inst, "hooks.json")
hooks_sha = None
if os.path.isfile(hooks_path):
    h = hashlib.sha256()
    with open(hooks_path, "rb") as f:
        h.update(f.read())
    hooks_sha = h.hexdigest()

print(json.dumps({"present": True, "skills": skills, "hooks_sha": hooks_sha}, sort_keys=True))
PY
}

BEFORE_SNAP="$(snapshot_android)"
(
  cd "$REPO_DIR"
  cargo check --all-targets
  cargo test --quiet
)
AFTER_SNAP="$(snapshot_android)"

if [[ "$BEFORE_SNAP" != "$AFTER_SNAP" ]]; then
  echo "FAIL [1/5]: Android installed plugin state changed during cargo test!" >&2
  echo "  BEFORE: $BEFORE_SNAP" >&2
  echo "  AFTER : $AFTER_SNAP" >&2
  exit 1
fi
echo "PASS [1/5]: cargo check + cargo test passed; \$HOME / Android plugin state untouched."

# ---------------------------------------------------------------------------
# [2/5] Strict Desktop vs Android separation
# ---------------------------------------------------------------------------
echo ""
echo "[2/5] Checking Desktop vs Android separation..."
python3 - "$REPO_DIR" "$ANDROID_PLUGINS" "$ANDROID_INST" <<'PY'
import json, os, sys, zipfile

repo_dir, android_plugins, android_inst = sys.argv[1:4]

def load_json(path):
    with open(path, "r", encoding="utf-8") as f:
        return json.load(f)

def fail(msg):
    print(f"FAIL [2/5]: {msg}", file=sys.stderr)
    raise SystemExit(1)

# Desktop repo checks
desktop_hooks = load_json(os.path.join(repo_dir, "hooks.json"))
pre = desktop_hooks.get("zragy", {}).get("PreInvocation", [])
if not pre or pre[0].get("timeout") != 180:
    fail(f"Desktop hooks.json must have timeout == 180 (got {pre})")
if "zragy-run.sh" not in str(pre[0].get("command", "")):
    fail(f"Desktop hooks.json command must reference zragy-run.sh (got {pre[0].get('command')})")

load_json(os.path.join(repo_dir, "plugin.json"))
load_json(os.path.join(repo_dir, "mcp_config.json"))

setup_cmd_path = os.path.join(repo_dir, "scripts", "zragy-setup.cmd")
with open(setup_cmd_path, "r", encoding="utf-8") as f:
    setup_cmd = f.read()
if "timeout = 180" not in setup_cmd:
    fail("scripts/zragy-setup.cmd must contain 'timeout = 180'")

release_yml_path = os.path.join(repo_dir, ".github", "workflows", "release.yml")
with open(release_yml_path, "r", encoding="utf-8") as f:
    release_yml = f.read()
if '"timeout": 180' not in release_yml:
    fail('.github/workflows/release.yml must contain \'"timeout": 180\'')

forbidden_tokens = ("scripts/", "zragy-run.sh", "zragy-login", "zragy-logout", "zragy-setup", "docs/")

# Android sibling pack & zip checks
android_root = os.path.join(android_plugins, "plugins", "zragy")
if os.path.isdir(android_root):
    pack_dir = os.path.join(android_root, "pack")
    if os.path.isdir(pack_dir):
        ph = load_json(os.path.join(pack_dir, "hooks.json"))
        ppre = ph.get("zragy", {}).get("PreInvocation", [])
        if not ppre or ppre[0].get("command") != "./bin/zragy-hook" or ppre[0].get("timeout") != 180:
            fail(f"Android pack/hooks.json invalid: {ppre}")
        for root, dirs, files in os.walk(pack_dir):
            for name in dirs + files:
                rel = os.path.relpath(os.path.join(root, name), pack_dir).replace("\\", "/")
                if os.path.isdir(os.path.join(root, name)):
                    rel_check = rel + "/"
                else:
                    rel_check = rel
                for tok in forbidden_tokens:
                    if tok in rel_check:
                        fail(f"Forbidden Android pack entry '{rel}' matches '{tok}'")

    zip_path = os.path.join(android_root, "zragy.zip")
    if os.path.isfile(zip_path):
        with zipfile.ZipFile(zip_path, "r") as zf:
            bad_crc = zf.testzip()
            if bad_crc is not None:
                fail(f"zragy.zip CRC error on {bad_crc}")
            names = zf.namelist()
            for n in names:
                for tok in forbidden_tokens:
                    if tok in n:
                        fail(f"Forbidden zragy.zip entry '{n}' matches '{tok}'")
            if "hooks.json" not in names:
                fail("zragy.zip missing hooks.json")
            zh = json.loads(zf.read("hooks.json").decode("utf-8"))
            zpre = zh.get("zragy", {}).get("PreInvocation", [])
            if not zpre or zpre[0].get("command") != "./bin/zragy-hook" or zpre[0].get("timeout") != 180:
                fail(f"zragy.zip hooks.json invalid: {zpre}")
            for b in ("zragy", "zragy-hook", "zragy-mcp"):
                entry = f"bin/{b}"
                if entry not in names:
                    fail(f"zragy.zip missing {entry}")
                mode = (zf.getinfo(entry).external_attr >> 16) & 0o777
                if mode != 0o755:
                    fail(f"zragy.zip {entry} mode is {oct(mode)}, expected 0o755")

# Installed Android plugin checks
if os.path.isdir(android_inst):
    ih = load_json(os.path.join(android_inst, "hooks.json"))
    ipre = ih.get("zragy", {}).get("PreInvocation", [])
    if not ipre or ipre[0].get("command") != "./bin/zragy-hook" or ipre[0].get("timeout") != 180:
        fail(f"Installed Android hooks.json invalid: {ipre}")
    for bad in ("scripts", os.path.join("skills", "zragy-login"), os.path.join("skills", "zragy-logout"), os.path.join("skills", "zragy-setup")):
        if os.path.exists(os.path.join(android_inst, bad)):
            fail(f"Forbidden path present in installed Android plugin: {bad}")

# catalog.json ZRagy hooksJson timeout check
cat_path = os.path.join(android_plugins, "catalog.json")
if os.path.isfile(cat_path):
    cat = load_json(cat_path)
    zdetail = cat.get("details", {}).get("antigravity-android-zr/plugin/zragy", {})
    hooks_str = zdetail.get("plugin", {}).get("hooksJson", "")
    if not hooks_str:
        fail("catalog.json ZRagy plugin.hooksJson is missing")
    ch = json.loads(hooks_str)
    cpre = ch.get("zragy", {}).get("PreInvocation", [])
    if not cpre or cpre[0].get("timeout") != 180:
        fail(f"catalog.json ZRagy hooksJson must have timeout == 180 (got {cpre})")

print("PASS [2/5]: Desktop vs Android separation verified (timeouts=180, no cross-leaks, bin mode 0o755).")
PY

# ---------------------------------------------------------------------------
# [3/5] Version consistency
# ---------------------------------------------------------------------------
echo ""
echo "[3/5] Checking version consistency..."
python3 - "$REPO_DIR" "$ANDROID_PLUGINS" "$ANDROID_INST" <<'PY'
import json, os, re, sys

repo_dir, android_plugins, android_inst = sys.argv[1:4]

def fail(msg):
    print(f"FAIL [3/5]: {msg}", file=sys.stderr)
    raise SystemExit(1)

def read_text(path):
    with open(path, "r", encoding="utf-8") as f:
        return f.read()

cargo_toml = read_text(os.path.join(repo_dir, "Cargo.toml"))
m = re.search(r'^version\s*=\s*"([^"]+)"', cargo_toml, re.MULTILINE)
if not m:
    fail("Could not find version in Cargo.toml")
ver = m.group(1)

# zragy/plugin.json
pver = json.loads(read_text(os.path.join(repo_dir, "plugin.json"))).get("version")
if pver != ver:
    fail(f"zragy/plugin.json version={pver} != {ver}")

# zragy/Cargo.lock
cargo_lock = read_text(os.path.join(repo_dir, "Cargo.lock"))
ml = re.search(r'name\s*=\s*"zragy"\s+version\s*=\s*"([^"]+)"', cargo_lock)
if not ml or ml.group(1) != ver:
    fail(f"zragy/Cargo.lock version={ml.group(1) if ml else None} != {ver}")

# zragy/README.md dynamic release badge & asset cache-bust
readme = read_text(os.path.join(repo_dir, "README.md"))
if "img.shields.io/github/v/release/zamallrock/zragy" not in readme or f"?v={ver}" not in readme:
    fail(f"zragy/README.md missing dynamic release badge or ?v={ver}")

# zragy/README.id.md dynamic release badge & asset cache-bust
readme_id_path = os.path.join(repo_dir, "README.id.md")
if not os.path.isfile(readme_id_path):
    fail("zragy/README.id.md is missing")
readme_id = read_text(readme_id_path)
if "img.shields.io/github/v/release/zamallrock/zragy" not in readme_id or f"?v={ver}" not in readme_id:
    fail(f"zragy/README.id.md missing dynamic release badge or ?v={ver}")

# zragy/docs/index.html (GitHub Pages)
docs_html_path = os.path.join(repo_dir, "docs", "index.html")
if not os.path.isfile(docs_html_path):
    fail("zragy/docs/index.html is missing")
docs_html = read_text(docs_html_path)
if f'"softwareVersion": "{ver}"' not in docs_html or f"releases/tag/v{ver}" not in docs_html:
    fail(f"zragy/docs/index.html missing softwareVersion or releases/tag/v{ver}")

# zragy/scripts/zragy-setup.cmd
setup_cmd = read_text(os.path.join(repo_dir, "scripts", "zragy-setup.cmd"))
if f'set "VER={ver}"' not in setup_cmd:
    fail(f'zragy/scripts/zragy-setup.cmd missing set "VER={ver}"')

# zragy/tests/core_tests.rs
core_tests = read_text(os.path.join(repo_dir, "tests", "core_tests.rs"))
if f'assert_eq!(plugin_ver, "{ver}");' not in core_tests:
    fail(f'zragy/tests/core_tests.rs missing assert_eq!(plugin_ver, "{ver}");')

# Android sibling repo
if os.path.isdir(android_plugins):
    pack_pj = os.path.join(android_plugins, "plugins", "zragy", "pack", "plugin.json")
    if os.path.isfile(pack_pj):
        pv = json.loads(read_text(pack_pj)).get("version")
        if pv != ver:
            fail(f"pack/plugin.json version={pv} != {ver}")

    pack_rm = os.path.join(android_plugins, "plugins", "zragy", "pack", "README.md")
    if os.path.isfile(pack_rm):
        prm = read_text(pack_rm)
        if f"v{ver}" not in prm or f"?v={ver}" not in prm:
            fail(f"pack/README.md missing v{ver} / ?v={ver}")

    root_rm = os.path.join(android_plugins, "README.md")
    if os.path.isfile(root_rm):
        rm_lines = [ln for ln in read_text(root_rm).splitlines() if "**ZRagy**" in ln or "(`zragy`)" in ln]
        if not rm_lines or not any(f"`{ver}`" in ln for ln in rm_lines):
            fail(f"antigravity-android-zr-plugins/README.md ZRagy row missing `{ver}`")

    cat_path = os.path.join(android_plugins, "catalog.json")
    if os.path.isfile(cat_path):
        cat = json.loads(read_text(cat_path))
        zragy_versions = []
        def walk_cat(obj, path="root"):
            if isinstance(obj, dict):
                ident = str(obj.get("id") or obj.get("name") or obj.get("slug") or "")
                is_zragy = ident.lower() == "zragy" or "plugins/zragy/" in json.dumps(obj.get("download", "")) or "plugins/zragy/" in str(obj.get("logo", ""))
                if is_zragy:
                    for key in ("version", "pluginVersion"):
                        if key in obj:
                            zragy_versions.append((f"{path}.{key}", obj[key]))
                            if obj[key] != ver:
                                fail(f"catalog.json {path}.{key}={obj[key]} != {ver}")
                    for key in ("logo", "url"):
                        val = obj.get(key)
                        if isinstance(val, str) and "plugins/zragy/" in val and "?v=" in val:
                            if f"?v={ver}" not in val:
                                fail(f"catalog.json {path}.{key}={val} does not match ?v={ver}")
                for k, v in obj.items():
                    walk_cat(v, f"{path}.{k}")
            elif isinstance(obj, list):
                for i, v in enumerate(obj):
                    walk_cat(v, f"{path}[{i}]")
        walk_cat(cat)
        if not zragy_versions:
            fail("catalog.json had no ZRagy version entries")

# Installed Android plugin manifest
inst_pj = os.path.join(android_inst, "plugin.json")
if os.path.isfile(inst_pj):
    iv = json.loads(read_text(inst_pj)).get("version")
    if iv != ver:
        fail(f"installed Android plugin.json version={iv} != {ver}")

print(f"PASS [3/5]: Version {ver} matches across all Desktop and Android manifests.")
PY

# ---------------------------------------------------------------------------
# [4/5] 4-way binary SHA-256 verification
# ---------------------------------------------------------------------------
echo ""
echo "[4/5] Checking binary SHA-256 consistency..."
python3 - "$CARGO_TARGET_DIR" "$ANDROID_INST" "$ANDROID_PLUGINS" "$REQUIRE_ALL" <<'PY'
import hashlib, os, sys, zipfile

target_dir, android_inst, android_plugins, req_all = sys.argv[1], sys.argv[2], sys.argv[3], sys.argv[4] == "1"

def fail(msg):
    print(f"FAIL [4/5]: {msg}", file=sys.stderr)
    raise SystemExit(1)

def sha_file(path):
    h = hashlib.sha256()
    with open(path, "rb") as f:
        for chunk in iter(lambda: f.read(65536), b""):
            h.update(chunk)
    return h.hexdigest()

def sha_bytes(data):
    return hashlib.sha256(data).hexdigest()

zip_path = os.path.join(android_plugins, "plugins", "zragy", "zragy.zip")
zf = zipfile.ZipFile(zip_path, "r") if os.path.isfile(zip_path) else None

try:
    for b in ("zragy", "zragy-hook", "zragy-mcp"):
        found = {}
        rel_bin = os.path.join(target_dir, "release", b)
        if os.path.isfile(rel_bin):
            found["release"] = sha_file(rel_bin)
        inst_bin = os.path.join(android_inst, "bin", b)
        if os.path.isfile(inst_bin):
            found["installed"] = sha_file(inst_bin)
        pack_bin = os.path.join(android_plugins, "plugins", "zragy", "pack", "bin", b)
        if os.path.isfile(pack_bin):
            found["pack"] = sha_file(pack_bin)
        if zf is not None and f"bin/{b}" in zf.namelist():
            found["zip"] = sha_bytes(zf.read(f"bin/{b}"))

        if req_all and len(found) < 4:
            fail(f"{b}: --require-all set but only {len(found)}/4 locations present: {list(found.keys())}")
        if not found:
            print(f"  SKIP {b}: no built binaries found yet")
            continue
        unique = set(found.values())
        if len(unique) != 1:
            fail(f"{b}: SHA-256 mismatch across locations: {found}")
        digest = next(iter(unique))
        print(f"  OK {b}: {len(found)}/4 matched sha256={digest}")
finally:
    if zf is not None:
        zf.close()

print("PASS [4/5]: All present binaries match SHA-256.")
PY

# ---------------------------------------------------------------------------
# [5/5] Git tracked sensitive-file & secret scan
# ---------------------------------------------------------------------------
echo ""
echo "[5/5] Running quick Git tracked secret scan..."
python3 - "$REPO_DIR" "$ANDROID_PLUGINS" <<'PY'
import os, re, subprocess, sys

repos = [sys.argv[1]]
if os.path.isdir(os.path.join(sys.argv[2], ".git")):
    repos.append(sys.argv[2])

def fail(msg):
    print(f"FAIL [5/5]: {msg}", file=sys.stderr)
    raise SystemExit(1)

forbidden_names = {
    "PROGRESS.md",
    "STATE.json",
    ".netrc",
    "_netrc",
    "hosts.yml",
    ".local-secrets",
    "cookies.txt",
    "id_rsa",
    "id_dsa",
    "id_ecdsa",
    "id_ed25519",
}
forbidden_exts = (".keystore", ".jks", ".pass")
skip_exts = (".png", ".jpg", ".jpeg", ".webp", ".gif", ".zip", ".tar", ".gz", ".exe")

secret_patterns = [
    ("google_psid_cookie", re.compile(r"__Secure-1PSID=(?!FAKE_|dummy_|orig_)[A-Za-z0-9._-]{20,}")),
    ("github_classic_token", re.compile(r"gh[po]_[A-Za-z0-9]{20,}")),
    ("github_fine_token", re.compile(r"github_pat_[A-Za-z0-9_]{20,}")),
    ("private_key_block", re.compile("-----BEGIN " + r"(?:RSA |EC |OPENSSH |DSA )?PRIVATE KEY-----")),
    ("google_api_key", re.compile(r"AIza[0-9A-Za-z_-]{35}")),
]

total_files = 0
for idx, repo in enumerate(repos):
    out = subprocess.check_output(["git", "-C", repo, "ls-files"], text=True)
    is_plugins_repo = idx == 1
    for rel in out.splitlines():
        if not rel:
            continue
        total_files += 1
        base = os.path.basename(rel)
        if base in forbidden_names or rel.lower().endswith(forbidden_exts):
            fail(f"Forbidden sensitive file tracked in {repo}: {rel}")
        norm = rel.replace("\\", "/")
        if is_plugins_repo and not (
            norm in ("README.md", "catalog.json") or norm.startswith("plugins/zragy/")
        ):
            continue
        if norm.endswith(skip_exts) or "/pack/bin/" in f"/{norm}":
            continue
        full = os.path.join(repo, rel)
        if not os.path.isfile(full):
            continue
        try:
            with open(full, "r", encoding="utf-8") as f:
                content = f.read()
        except (UnicodeDecodeError, OSError):
            continue
        for label, pat in secret_patterns:
            if pat.search(content):
                fail(f"Potential secret ({label}) in {repo}/{rel}")

print(f"PASS [5/5]: Scanned {total_files} tracked files across {len(repos)} repo(s); no secrets found.")
PY

echo ""
echo "ALL 5/5 RELEASE GATES PASSED."
