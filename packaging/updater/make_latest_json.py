#!/usr/bin/env python3
"""给发布产物签名并生成 Tauri updater 兼容的 latest.json。

签名由 tauri-cli 的 ``signer sign`` 完成（minisign / rsign 格式），私钥与
密码分别从环境变量 ``TAURI_SIGNING_PRIVATE_KEY`` /
``TAURI_SIGNING_PRIVATE_KEY_PASSWORD`` 读取。产物旁边的 ``.sig`` 文件内容就是
latest.json 里的 ``signature`` 字段。
"""

from __future__ import annotations

import argparse
import json
import subprocess
import sys
from datetime import datetime, timezone
from pathlib import Path
from urllib.parse import quote

# 平台键与 Tauri updater 的 latest.json 保持一致；Windows 的两个键沿用旧版清单。
PLATFORMS: tuple[tuple[str, str], ...] = (
    ("windows-x86_64", "tdeeeg-*-windows-x64-setup.exe"),
    ("windows-x86_64-nsis", "tdeeeg-*-windows-x64-setup.exe"),
    ("windows-x86_64-portable", "tdeeeg-*-windows-x64-portable.zip"),
    ("linux-x86_64", "tdeeeg-*-linux-x86_64-portable.tar.gz"),
    ("linux-x86_64-deb", "tdeeeg-*-linux-x86_64.deb"),
    ("linux-aarch64", "tdeeeg-*-linux-aarch64-portable.tar.gz"),
    ("linux-aarch64-deb", "tdeeeg-*-linux-aarch64.deb"),
    ("darwin-aarch64", "tdeeeg-*-macos-arm64-portable.tar.gz"),
    ("darwin-aarch64-dmg", "tdeeeg-*-macos-arm64.dmg"),
    ("android-arm64-v8a", "tdeeeg-*-android-arm64-v8a.apk"),
)


def sign_artifact(signer: str, artifact: Path, version: str) -> str:
    sig_path = artifact.with_name(artifact.name + ".sig")
    sig_path.unlink(missing_ok=True)
    result = subprocess.run(
        [signer, "signer", "sign", "--app-version", version, str(artifact)],
        capture_output=True,
        text=True,
    )
    if result.returncode != 0:
        sys.stderr.write(result.stdout)
        sys.stderr.write(result.stderr)
        raise SystemExit(f"sign failed: {artifact}")
    if not sig_path.is_file():
        raise SystemExit(f"signature missing after signing: {sig_path}")
    signature = sig_path.read_text(encoding="utf-8").strip()
    if not signature:
        raise SystemExit(f"empty signature: {sig_path}")
    return signature


def main() -> None:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--release-dir", required=True)
    parser.add_argument("--tag", required=True, help="GitHub release tag, e.g. v0.3.0")
    parser.add_argument("--repo", default="CatMoeCircle/tdeeeg/tdeeeg")
    parser.add_argument("--signer", default="cargo-tauri")
    parser.add_argument("--notes-file")
    parser.add_argument("--out")
    parser.add_argument("--version", help="默认取 tag 去掉前缀 v")
    parser.add_argument("--pub-date", help="默认当前 UTC 时间")
    args = parser.parse_args()

    version = args.version or (args.tag[1:] if args.tag.startswith("v") else args.tag)
    release_dir = Path(args.release_dir).resolve()
    if not release_dir.is_dir():
        raise SystemExit(f"release dir not found: {release_dir}")

    notes = ""
    if args.notes_file:
        notes = Path(args.notes_file).read_text(encoding="utf-8").strip()

    signatures: dict[Path, str] = {}
    platforms: dict[str, dict[str, str]] = {}
    for key, pattern in PLATFORMS:
        matches = sorted(p for p in release_dir.glob(pattern) if p.is_file())
        if not matches:
            print(f"skip {key}: no artifact matching {pattern}", file=sys.stderr)
            continue
        if len(matches) > 1:
            names = ", ".join(p.name for p in matches)
            raise SystemExit(f"ambiguous artifacts for {key}: {names}")
        artifact = matches[0]
        if artifact not in signatures:
            print(f"signing {artifact.name}", flush=True)
            signatures[artifact] = sign_artifact(args.signer, artifact, version)
        platforms[key] = {
            "signature": signatures[artifact],
            "url": (
                f"https://github.com/{args.repo}/releases/download/"
                f"{quote(args.tag, safe='')}/{quote(artifact.name, safe='')}"
            ),
        }

    if not platforms:
        raise SystemExit(f"no release artifacts found in {release_dir}")

    if args.pub_date:
        pub_date = args.pub_date
    else:
        pub_date = (
            datetime.now(timezone.utc)
            .isoformat(timespec="milliseconds")
            .replace("+00:00", "Z")
        )

    manifest = {
        "version": version,
        "notes": notes,
        "pub_date": pub_date,
        "platforms": platforms,
    }
    out = Path(args.out).resolve() if args.out else release_dir / "latest.json"
    out.write_text(json.dumps(manifest, ensure_ascii=False, indent=2) + "\n", encoding="utf-8")
    print(f"wrote {out} ({len(platforms)} platforms)")


if __name__ == "__main__":
    main()
