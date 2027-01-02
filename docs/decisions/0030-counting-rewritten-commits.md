# ADR-0030：amend 与 rebase 的各个版本算同一个提交

- **状态**：Accepted
- **日期**：2027-01-02
- **相关规范章节**：§8.1、§9.6、§9.7
- **取代 / 被取代**：取代 [ADR-0004](0004-rewrite-classification-window.md) 的等待窗口

## 背景（Context）

规范要求 amend、rebase 不重复计数，合并提交与空提交不计数。原实现没有用到 `post-rewrite` 的内容：

- 每次 amend、rebase 的每一步都算一个新提交；实时计数后再导入历史会再算一次；
- 空提交被计入；导入的合并提交与空提交在重建统计时也会被计入。

用 Git 2.43 跟踪真实命令（Linux）得到的事实：

- `post-commit` 运行时，`logs/HEAD` 最后一行已写明这次操作（`commit`、`commit (amend)`、`rebase (pick)`、`cherry-pick`……），不必等待后续 Hook；
- rebase 结束时 `post-rewrite` 给出全部“旧→新”对照，包括 reword 与 squash。ADR-0004 在 Git 2.54 / Windows 上记录的是 reword 不触发，两者不一致，Windows 上需要复测；
- `rebase --apply` 与冲突后的 `rebase --continue` 只有 `post-rewrite`，没有 `post-commit`。

## 决策（Decision）

1. **helper 只报告事实**：操作名、之前的 HEAD、是否在 rebase、是否为空提交、`post-rewrite` 的对照。由 companion 判断是否计数。
2. **计数**：`post-commit`、父提交少于两个、非空，且不是 rebase 正在重放的提交。rebase 途中用户自己 `git commit` 的新提交照常计数。cherry-pick 与 revert 计数。
3. **版本关系持久化**在 `commit_rewrites`（schema v7）。由“旧→新”连起来的提交是一组，一组只按它的起始提交计数：amend 为一个，squash 两个提交仍为两个。结果与记录到达的先后无关，也覆盖“撤销 rebase 后再做一次”。
4. **事后发现重复时**，删除多出的事件并在同一事务内重建统计。已解锁的成就保留（§13.4）。
5. **amend 一个 Hook 安装之前的提交**时，计入它原来的日期。
6. **不计数的提交不入库**：入库的提交在重建时都会被计入。

## 备选方案（Alternatives）

| 方案 | 优点 | 缺点 | 结论 |
| --- | --- | --- | --- |
| 等待窗口（ADR-0004） | 不需要新表 | 依赖时间；应用没运行时无意义；导入仍会重复 | 否 |
| 按作者时间与说明去重 | 不依赖 Hook | 会误合并同一秒的不同提交；要保存提交说明 | 否 |

## 后果（Consequences）

- **正面**：实时计数、重建、导入三者一致。
- **负面 / 代价**：rebase 之后如果 `post-rewrite` 没有触发，再导入历史会把新版本再算一次。Hook 安装之前的 rebase 不受影响，旧版本本来就不在历史里。
- 以前已经多计的提交不会自动修正，因为没有留下版本关系。
- **需要复查的点**：Windows 上的 reword。
