# 更新签名与 latest.json

- **公钥**：`tdeeeg-updater.pub`（Tauri 的 `updater.pubkey` 同一格式：整份 base64 字符串）。
- **私钥**：不入库。GitHub Actions Secrets `TAURI_SIGNING_PRIVATE_KEY` 与
  `TAURI_SIGNING_PRIVATE_KEY_PASSWORD` 保存；本地备份在 `~/.tauri/tdeeeg-updater.key`
  与同目录的 `.key.password`，**不要提交**。
- **发布时**：`.github/workflows/build.yml` 的 `publish` job 用 tauri-cli 的
  `signer sign` 给各平台产物签名，再由 `make_latest_json.py` 写出 `latest.json`
  并随 Release 资产上传。

`latest.json` 与 Tauri updater 格式一致：`version` / `notes` / `pub_date` /
`platforms.<target>.{signature,url}`。`signature` 是 `<file>.sig` 文件内容（base64
编码的 minisign 签名），可用上面公钥配合 `minisign` 兼容实现（例如 Rust 的
`minisign-verify`）验证下载产物。

平台键：`windows-x86_64`、`windows-x86_64-nsis`（setup.exe），
`windows-x86_64-portable`（zip），`linux-x86_64` / `linux-x86_64-deb`、
`linux-aarch64` / `linux-aarch64-deb`，`darwin-aarch64`（portable tar.gz）/
`darwin-aarch64-dmg`，`android-arm64-v8a`（apk）。

本地重跑（需 tauri-cli 2.x 与私钥）：

```powershell
$env:TAURI_SIGNING_PRIVATE_KEY = Get-Content -Raw "$env:USERPROFILE\.tauri\tdeeeg-updater.key"
$env:TAURI_SIGNING_PRIVATE_KEY_PASSWORD = Get-Content -Raw "$env:USERPROFILE\.tauri\tdeeeg-updater.key.password"
python packaging/updater/make_latest_json.py --release-dir release --tag v0.3.0 `
  --repo CatMoeCircle/tdeeeg/tdeeeg --signer cargo-tauri --notes-file release-notes.md
```
