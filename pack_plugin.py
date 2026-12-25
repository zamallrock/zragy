#!/usr/bin/env python3
"""Package ZRagy plugin into dist/zragy.zip (or stage a directory) with 0755 permissions on bin/*."""
import argparse
import os
import shutil
import stat
import sys
import zipfile

ROOT = os.path.dirname(os.path.abspath(__file__))
TARGET_DIR = os.environ.get("CARGO_TARGET_DIR") or os.path.join(ROOT, "target")
RELEASE_DIR = os.path.join(TARGET_DIR, "release")
DIST = os.path.join(ROOT, "dist")
OUT_ZIP = os.path.join(DIST, "zragy.zip")
EXE_SUFFIX = ".exe" if sys.platform == "win32" else ""


def collect_files():
    files = [
        ("plugin.json", "plugin.json", 0o644),
        ("hooks.json", "hooks.json", 0o644),
        ("mcp_config.json", "mcp_config.json", 0o644),
        ("LICENSE", "LICENSE", 0o644),
        ("README.md", "README.md", 0o644),
        ("README.id.md", "README.id.md", 0o644),
        ("assets/logo.png", "assets/logo.png", 0o644),
        ("rules/AGENTS.md", "rules/AGENTS.md", 0o644),
        ("scripts/zragy-run.sh", "scripts/zragy-run.sh", 0o755),
        ("scripts/zragy-setup.cmd", "scripts/zragy-setup.cmd", 0o644),
        (os.path.join(RELEASE_DIR, f"zragy{EXE_SUFFIX}"), f"bin/zragy{EXE_SUFFIX}", 0o755),
        (os.path.join(RELEASE_DIR, f"zragy-hook{EXE_SUFFIX}"), f"bin/zragy-hook{EXE_SUFFIX}", 0o755),
        (os.path.join(RELEASE_DIR, f"zragy-mcp{EXE_SUFFIX}"), f"bin/zragy-mcp{EXE_SUFFIX}", 0o755),
    ]
    skills_root = os.path.join(ROOT, "skills")
    for dp, dns, fns in os.walk(skills_root):
        dns.sort()
        for fn in sorted(fns):
            full = os.path.join(dp, fn)
            rel = os.path.relpath(full, ROOT).replace("\\", "/")
            files.append((full, rel, 0o644))
    return files


def build_zip(files):
    os.makedirs(DIST, exist_ok=True)
    tmp = OUT_ZIP + ".tmp"
    with zipfile.ZipFile(tmp, "w", compression=zipfile.ZIP_DEFLATED, compresslevel=9) as zf:
        for src_rel, arc_name, mode in files:
            src = src_rel if os.path.isabs(src_rel) else os.path.join(ROOT, src_rel)
            if not os.path.isfile(src):
                raise SystemExit(f"Missing required file: {src}")
            zi = zipfile.ZipInfo(arc_name)
            zi.date_time = (2026, 12, 22, 0, 0, 0)
            zi.compress_type = zipfile.ZIP_DEFLATED
            zi.external_attr = (stat.S_IFREG | mode) << 16
            with open(src, "rb") as f:
                zf.writestr(zi, f.read())
    os.replace(tmp, OUT_ZIP)

    with zipfile.ZipFile(OUT_ZIP, "r") as zf:
        bad = zf.testzip()
        if bad is not None:
            raise SystemExit(f"ZIP integrity check failed on {bad}")
        print(f"PACKED OK: {OUT_ZIP} ({os.path.getsize(OUT_ZIP)} bytes, {len(zf.namelist())} entries)")
        for info in zf.infolist():
            print(f"  {info.filename:32s} mode={oct((info.external_attr >> 16) & 0o777)} size={info.file_size}")


def stage_dir(files, out_dir):
    out_dir = os.path.abspath(out_dir)
    if os.path.exists(out_dir):
        shutil.rmtree(out_dir)
    os.makedirs(out_dir, exist_ok=True)
    for src_rel, arc_name, mode in files:
        src = src_rel if os.path.isabs(src_rel) else os.path.join(ROOT, src_rel)
        if not os.path.isfile(src):
            raise SystemExit(f"Missing required file: {src}")
        dst = os.path.join(out_dir, *arc_name.split("/"))
        os.makedirs(os.path.dirname(dst), exist_ok=True)
        shutil.copy2(src, dst)
        if sys.platform != "win32":
            os.chmod(dst, mode)
    print(f"STAGED OK: {out_dir} ({len(files)} files)")


def main():
    parser = argparse.ArgumentParser(description="Package ZRagy plugin archive or stage directory.")
    parser.add_argument(
        "--stage",
        metavar="DIR",
        help="Also stage the plugin bundle into DIR for Desktop 'agy plugin install DIR'.",
    )
    args = parser.parse_args()
    files = collect_files()
    build_zip(files)
    if args.stage:
        stage_dir(files, args.stage)


if __name__ == "__main__":
    main()
