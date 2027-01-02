# 发布 1.0.0 的步骤

标「你」的只能由仓库所有者完成。

## 1. 更新签名密钥（你，可选）

1.0.0 没有应用内更新，不配密钥也能发布，只是不生成 `.sig` 和 `latest.json`。打算以后支持应用内更新时再做：

1. 在仓库外生成一对发布密钥：`cargo tauri signer generate -w <仓库外路径>/devchievements-release.key`。
   不要用本机的开发密钥，它的口令写在仓库里。
2. 把新公钥写进 `apps/desktop/src-tauri/tauri.conf.json` 的 `plugins.updater.pubkey`。
3. 在 GitHub 仓库的 Settings → Secrets and variables → Actions 添加：
   - `TAURI_SIGNING_PRIVATE_KEY`
   - `TAURI_SIGNING_PRIVATE_KEY_PASSWORD`

公钥和私钥必须配对，否则已安装的版本会拒绝更新。

## 2. 在 Windows 上验证（你）

- `node scripts/verify.mjs`
- `cmd /c "scripts\dev\build-desktop.bat test --bins"`
- `scripts/e2e/` 重点：`full-loop`、`wizard`、`ui-pages`、`builder-form`、`cross-repository`、`sound-preview`、`installer`、`upgrade`
- 用旧数据库的副本启动一次，确认升级正常

## 3. 合并并打标签（你）

合并到 `main`、CI 通过后，推送标签 `v1.0.0`。

## 4. 流水线自动完成

`release.yml` 会跑检查、构建 NSIS 安装包（含浏览器扩展与通信程序），附上扩展 zip 和 `SHA256SUMS.txt`，并建立**草稿**发布。配了签名密钥时还会有 `.sig` 和 `latest.json`。

## 5. 公开（你）

1. 从草稿下载安装包，在干净的 Windows 上装一次。
2. 确认附件里有安装包、扩展 zip 和 `SHA256SUMS.txt`。
3. 把 `CHANGELOG.md` 里的「未发布」改成日期，再公开草稿。公开时会生成标签并再次触发流水线，它发现版本已公开就不再构建。

## 已知影响

- 没有 Authenticode 证书，SmartScreen 会提示。更新签名 `.sig` 不能替代它。
- 没有应用内更新，用户下载新安装包覆盖安装。
