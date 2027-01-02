# Devchievements

简体中文 | [English](README.en.md)

Achievements for Developers — 一个本地优先的开发者成就系统。

Devchievements 观察你本机的 Git 活动（以及浏览器扩展上报的 GitHub 活动），把它变成**永久成就**、
**每日等级**和**连续活跃记录**，用弹窗和提示音庆祝。所有数据默认只存在本机。

> 独立第三方软件，与 GitHub 官方没有任何隶属、认可或赞助关系。

## 安装

只支持 **Windows 10 / 11**。

1. 下载并运行 `Devchievements_1.0.0_x64-setup.exe`。它装在当前用户目录下，不需要管理员权限。
2. 安装器会检查 WebView2 运行库，缺失时自动安装；缺少 Git for Windows 时也会尝试安装。
3. 安装包没有代码签名，SmartScreen 可能拦截。确认文件来自本仓库的发布页后，点「更多信息」→「仍要运行」。

## 装完第一步

首次启动会打开向导：

1. **确认邮箱**：填你提交代码用的作者邮箱。没有邮箱时应用什么都不记，不会把别人的提交算给你。
2. **安装 Git Hook**：填一个仓库的路径。以后要加别的仓库，在设置里点「重新运行向导」。
3. **导入历史**（可选）：过去的提交按原始日期静默计入。

完成后去那个仓库提交一次，第一个成就就会解锁。之后应用默认只待在系统托盘里。

## 常见问题

**提交了却没有弹窗？** 普通提交只播一声提示音，解锁永久成就或每日等级升级时才弹窗。超过 10 分钟才处理到的提交只汇总，不单独弹窗。

**提交没有计数？** 检查三件事：提交的作者邮箱在设置里；这个仓库装过 Hook；这次提交不是空提交或合并提交，它们不计入。

**怎么卸载，数据在哪？** 从 Windows 的「应用」里卸载。数据保留在 `%LOCALAPPDATA%\devchievements`，要彻底清除就手动删掉这个文件夹。仓库里的 Hook 不会自动移除，但删掉该文件夹后它会静默退出，不影响提交。

**浏览器扩展怎么装？** 安装包自带，支持 Chrome 和 Edge。扩展还没上架，要手动加载：打开 `chrome://extensions` 或 `edge://extensions`，开启开发人员模式，选「加载解压缩的扩展」，指向「关于」页能打开的那个扩展文件夹。不装扩展不影响本地 Git 成就。

**怎么更新？** 下载新版安装包直接安装，数据和设置保留。

---

## 功能

### 永久成就（解锁一次，永不撤销）

内置目录当前有 **26 个**成就，全部按官方统计口径判定，**累计类是跨仓库合计**（Century 是「任何地方累计
100 次」）。风格参考 GitHub 主页徽章的分档和游戏成就的隐藏彩蛋，但名称都是原创的，并且只用本应用真实记录的数据。
标「隐藏」的在解锁前只显示「隐藏成就」。

| 成就 | 条件 | 稀有度 |
| --- | --- | --- |
| First Commit 第一次提交 | 第 1 次有效提交 | Common |
| Getting Started 渐入佳境 | 累计 10 次有效提交 | Common |
| Century 百次提交 | 累计 100 次 | Rare |
| Half a Thousand 五百壮举 | 累计 500 次 | Epic |
| Thousand Commits 千次提交 | 累计 1000 次 | Legendary |
| Legendary Day 传说之日 | 一天之内 20 次（固定 20，不受自定义等级阈值影响） | Epic |
| Commit Marathon 提交马拉松（隐藏） | 一天之内 50 次 | Legendary |
| Warming Up 热身完毕 | 连续 3 天活跃 | Common |
| One Week 一周不断 | 连续 7 天 | Rare |
| One Month 整月坚持 | 连续 30 天 | Epic |
| Hundred Days of Code 百日代码 | 连续 100 天 | Legendary |
| A Year of Code 代码之年（隐藏） | 连续 365 天 | Legendary |
| Juggler 杂耍大师 | 在 3 个不同仓库提交 | Uncommon |
| Fleet Captain 舰队司令 | 在 10 个不同仓库提交 | Rare |
| Night Owl 夜猫子（隐藏） | 在 0:00–5:00 之间提交 | Uncommon |
| Early Bird 早起的鸟儿（隐藏） | 在 5:00–7:00 之间提交 | Uncommon |
| Weekend Warrior 周末战士 | 在周六或周日提交 | Common |
| Fresh Start 新年新气象（隐藏） | 在 1 月 1 日提交 | Rare |
| First Release 首次发布 | 发布第 1 个 Release | Uncommon |
| Release Veteran 发布老手 | 累计 10 个 Release | Rare |
| Merged 已合并 | 第 1 个 PR 被合并 | Uncommon |
| Team Player 团队之星 | 累计 10 个 PR 被合并 | Rare |
| Merge Master 合并大师 | 累计 50 个 PR 被合并 | Epic |
| Bug Reporter 问题报告员 | 提出第 1 个 Issue | Common |
| Hello, World 你好，世界 | 创建第 1 个仓库 | Common |
| Stargazer 观星者 | 给 10 个仓库点 Star | Uncommon |

Release、PR、Issue、仓库、Star 类需要浏览器扩展；没装扩展时图鉴标为「需要扩展」，而不是一条永远为零的进度条。
连续天数按冻结的本地日期计算，迟到的提交（Spool 重放、历史导入）会正确地把前后两段连起来。
时间类成就按提交自身时区的墙钟时间判断，不受日界线影响。

升级到新目录时，已有历史会**静默补算一次**：已经满足的成就直接记为「历史补算」，不弹「刚刚解锁」。

### 可重复成就（每次触发都单独记录）

| 成就 | 条件 | 稀有度 |
| --- | --- | --- |
| Commit Complete | 每完成 1 次有效提交触发 1 次；同一个提交重复导入只记 1 次 | Common |

每次触发都会独立保存成就 ID、触发事件 ID、时间与仓库，累计次数和逐条触发历史在成就页单独展示；
它不会占用永久成就的唯一解锁记录。普通提交仍然只播轻提示音，**不额外弹窗**。

### 每日等级

按**当天所有仓库合计**的有效提交次数给一个等级（三个仓库各 3 / 2 / 1 次就是当天 6 次，不是三次独立的小额），
一天之内每升一级弹一次窗：

| 次数 | 等级 |
| --- | --- |
| 0 | 无 |
| 1 | Common 普通 |
| 2–4 | Uncommon 罕见 |
| 5–9 | Rare 稀有 |
| 10–19 | Epic 史诗 |
| 20+ | Legendary 传说 |

阈值可以在设置里改成自己的（必须逐级递增）；只影响每日等级，不影响任何内置成就。
时区默认跟随系统，也可指定；每天从几点开始可设为 00:00–06:00 之间（例如 04:00 时凌晨的提交算前一天）。

### 通知

- 普通提交只播一声轻提示音，**不弹窗**；永久成就解锁与每日等级升级才弹窗。可重复成就的触发会独立记录并计数，但不额外弹窗。
- 同一事件触发多项奖励时合并成一个弹窗（主标题取最高稀有度）。
- 事件按年龄分档：默认 10 分钟内正常通知，10 分钟–24 小时**汇总为一条**（不播声音），
  超过 24 小时只静默更新统计。两个边界都可在设置里调，汇总也可选用小窗口显示。
- 弹窗走应用自己的窗口，不使用 Windows 系统通知（见 ADR-0015）。成就名和等级名跟随界面语言（中文 / 英文）。

### 自定义

- **主题**：保存/切换/导入/导出/恢复默认的弹窗外观；主题包不得包含任何代码，导入时校验。
- **Popup Editor**：宽高、缩放、角落、边距、圆角、图标尺寸、透明度、动画、模糊、显示时长。
- **资源与音效**：导入图片（读魔数校验真实类型）与 WAV / MP3 / Ogg 音效（MP3、Ogg 在导入时转成 WAV，
  最长 30 秒）；**每个槽位可试听**，试听走真实选择路径，静音时会告诉你「选中了什么、为什么没播」。
- **事件过滤器**：按仓库/作者/时间范围筛选用户口径的统计。
- **自定义成就（Achievement Builder）**：表单或 JSON 写规则，可选 10 种指标、AND / OR、时间范围、指定仓库、
  稀有度、隐藏、可重复（每次「由不满足变为满足」时触发一次）、专属音效与图片；保存时可选择把已有历史算进去
  （已满足就静默解锁）或只从今天开始。规则可编辑，版本号随之递增，已解锁的不会被撤销。
- **历史导入**：导入已有仓库的历史提交，静默入库、幂等、可续传，日期与实时采集用同一时区和日界线。

### 浏览器扩展

扩展只负责**检测** GitHub 上的提交、PR、Issue 与 Release，判定和庆祝都在桌面应用里（ADR-0018）。
桌面应用没运行时，检测结果会排队并自动重试，工具栏角标显示待发数量；扩展弹窗里能看到投递状态、
桌面应用的成就摘要（离线时显示最后一份）和扩展自己的两个开关。

---

## 支持范围

**只支持 Windows 10 / 11。** macOS 与 Linux 不在支持范围内，这是产品决定而不是遗漏，
理由见 [ADR-0017](docs/decisions/0017-windows-only.md)。

---

## 构建

环境准备（每个新 Shell 都要做一次）：

```powershell
. .\scripts\env.ps1
```

桌面应用是**独立**的 cargo 工程（MSVC 工具链），其余 crate 走 workspace（GNU 工具链）：

```powershell
# 桌面应用（前端 + Rust）
cmd /c "scripts\dev\build-desktop.bat build"

# 安装包（NSIS）
cmd /c "scripts\dev\build-installer.bat"

# 浏览器扩展
pnpm --filter @devchievements/extension build
```

发布构建要用 `DEVCH_RELEASE=1`，并提前在环境里给出 `TAURI_SIGNING_PRIVATE_KEY` 与
`TAURI_SIGNING_PRIVATE_KEY_PASSWORD`；缺任何一个都会直接失败，不会回退到仓库里的开发密钥。

---

## 测试

一条命令验证整个仓库：

```powershell
node scripts/verify.mjs
```

它依次跑 fmt / clippy / test / build / build-wasm / 桌面端类型检查 / 桌面端前端构建 /
桌面端 Rust 构建 / 扩展构建 / 扩展单元测试，日志写入 `.verify/`。

最近一次在 Windows 上的完整实测是 2026-11-20 01:30（10 个步骤全部 PASS）。之后的改动（最近一次 2027-01-02）只在 Linux 上
跑通了 workspace 的 Rust 测试、桌面 crate 的单元测试与 Windows 目标的 clippy、两个前端的类型检查与构建、扩展单元测试；
**需要在 Windows 上重跑 `verify.mjs` 与 e2e 才算平台验证**（见 STATUS）。

另有真实的端到端脚本（真二进制、真数据库、真窗口），见 `scripts/e2e/`，例如：

```powershell
node scripts/e2e/full-loop.mjs          # git commit → hook → helper → spool → companion → sqlite → 弹窗
node scripts/e2e/ui-pages.mjs           # 真实窗口逐页打开
node scripts/e2e/csp.mjs                # 内联脚本注入被 CSP 拒绝
node scripts/e2e/theme-manager.mjs      # 主题导入/应用/导出/恢复默认
node scripts/e2e/builder-form.mjs       # 自定义成就真实解锁
```

**未验证**：Authenticode 签名无证书。CI（含多 Git 版本矩阵）已在 GitHub Actions 上跑通过一次（2026-11-20）。

---

## 隐私

- **默认全部本地。** 不上传 Git 历史、提交信息、仓库名、PR 标题或任何活动记录。
- **没有遥测**，也没有开关可以打开它。
- 诊断导出默认脱敏（仓库与路径别名化）；只有显式勾选才包含真实名称，且警告写在文件本身里。
- **Privacy Mode**：隐藏仓库名与详情，用通用文案，并同样作用于日志与诊断。
- Privacy Mode **不是加密**，不要当成加密。

---

## 文档

- [CHANGELOG.md](CHANGELOG.md) — 更新日志
- [STATUS.md](STATUS.md) — 唯一权威进度表，含每个状态对应的复现命令
- [AGENTS.md](AGENTS.md) — 本仓库的强制工程约束
- [docs/decisions/](docs/decisions/) — 架构决策记录（ADR）
- [docs/spec/](docs/spec/) — 产品规范拆分件（V2.6 修订见 `V2.6-amendments.md`）

---

## 许可证

GNU General Public License v3.0 or later（GPL-3.0-or-later）。全文见 [LICENSE](LICENSE)。
