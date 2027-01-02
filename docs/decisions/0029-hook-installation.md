# ADR-0029：Hook 安装到 Git 实际使用的目录，且从不写穿已有文件

- **状态**：Accepted
- **日期**：2027-01-02
- **相关规范章节**：§9.4、§32.1
- **取代 / 被取代**：细化 [ADR-0002](0002-hook-helper-implementation.md) 的安装部分

## 背景（Context）

原实现只认 `<仓库>/.git/hooks`，并以文本方式读写已有 Hook。由此有四个已复现的问题：

- 设置了 `core.hooksPath`（例如 Husky）的仓库、linked worktree 和 submodule 装了也不会运行，或直接被拒绝；
- 已有 Hook 是符号链接时，会改写链接指向的脚本，也就是工作区里的文件；
- 升级后再安装，用户后来写的 Hook 会被覆盖；升级后卸载，不能恢复原 Hook；
- 已有 Hook 不是 UTF-8 时安装失败。

应用内也没有移除 Hook 的入口，而隐私政策写着有。

## 决策（Decision）

1. **问 Git 要目录**：`rev-parse --git-path hooks`，不自行解析配置。
2. **区分影响范围**：仓库自己的目录与被忽略的目录（Husky 的 `.husky/_`）直接安装；会被提交的目录、仓库外的目录先说明影响，用户确认后才写入。
3. **只移动，不改写**：已有 Hook 改名为 `<name>.devchievements-backup`，内容、权限、链接都不变。备份位已占用时，旧备份改名保留。新脚本先完整写好再改名到位。
4. **用户改过的脚本**：升级时另存为 `<name>.devchievements-edited-N`；卸载时原地保留并告知。
5. **链式调用**：`post-rewrite` 的标准输入同时交给 helper 与原 Hook。普通 `#!/bin/sh` 的原 Hook 在保留 `$0` 的前提下执行，Husky 靠 `$0` 判断自己是哪个 Hook；其余直接运行。
6. **已安装的仓库记入 `settings.json`**，在“仓库”页显示状态、修复和移除。它们是本机路径，不进入配置导出。

## 备选方案（Alternatives）

| 方案 | 优点 | 缺点 | 结论 |
| --- | --- | --- | --- |
| 自行读取 `core.hooksPath` | 不启动 Git | 要重做 include、条件配置和 worktree 规则 | 否 |
| 遇到共享目录一律拒绝 | 最安全 | 使用全局 `core.hooksPath` 的用户完全无法使用 | 否 |

## 后果（Consequences）

- **正面**：不会丢失用户的 Hook；Husky、worktree、submodule 可用。
- **负面 / 代价**：安装时要启动几次 Git。
- **需要复查的点**：Husky 重新生成 `.husky/_` 会覆盖我们的脚本，此时“仓库”页显示缺失，可一键修复。

## 证据（Evidence）

`cargo test -p devchievements-git-hooks`：`hooks.rs` 的单元测试，以及 `tests/hooks_with_real_git.rs` 里由真实 `git commit` / `--amend` 触发的 7 个场景（Linux）。Windows 上的 Git for Windows 尚未实测。
