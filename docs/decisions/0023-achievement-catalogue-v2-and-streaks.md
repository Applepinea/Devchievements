# ADR-0023：成就目录第 2 版、连续天数投影与历史补算

- **状态**：Accepted（2026-12-14 实现）
- **日期**：2026-12-14
- **相关规范章节**：§12（`local_date` 冻结、连续天数按 `local_date` 去重）、§13.1–13.5、§14.2、AGENTS.md §11（不可逆迁移需备份、改变统计规则需用户确认）
- **取代 / 被取代**：补充 ADR-0021、ADR-0022
- **影响**：schema 5 → 6；内置永久成就 9 → 26；`CATALOGUE_VERSION = 2`

## 背景

1. `streak_7` / `streak_30` / `streak_365` 有规则无数据：`StateSnapshot` 没有连续天数，`engine.rs` 把它硬编码为 0，三个成就永远不会解锁（STATUS T2）。
2. 规范 §13.2 列了 PR、Issue、仓库、连续天数和隐藏成就几类，§13.3 还以「Legendary Day 固定 20 次」为例，但目录里只有 9 个成就，Issue 类一个都没有，`issue_opened_count` 列存在却无人维护。
3. 用户（2026-12-14）要求「参考 GitHub 官方成就和 Steam 成就的风格」补充新成就。
4. 排查时发现一个与 T1 同类的真实缺陷：`daily_commit_count` 投影把**用户当天总数**写进了**单仓库**的日行。A 仓库 3 次、B 仓库 2 次时 B 的日行记成 5，活动页对日行求和显示 14（应为 6），`MAX(daily_rank)` 又按字母序比较等级名（`uncommon` > `rare`）。

## 决定

1. **连续天数是投影。** `schema_meta.longest_streak_days` 存历史最长值，只增不减（写入用 SQL `MAX`）。每次计数提交时，适配层读取该事件 `local_date` 前后的活跃日（`daily_global_projection`，各最多 400 天，窗口被占满时退回全量读取），算出**包含该日**的连续段长度交给 Engine。双向读取保证 Spool 迟到、历史导入等乱序到达时结果与顺序到达一致。
2. **Engine 只做比较。** `StateSnapshot` 增加 `longest_streak_days`、`streak_through_event_day`、`repositories_with_commits`、`event_repository_has_commits`、`commit_moment`；Engine 计算新的最长值并在变大时发出 `longest_streak_days` 状态变更。`Engine::commit_statistics()` 公开同一份统计，存储层判定用户规则时复用，不再各算一份。
3. **新增 17 个内置成就**（第 2 版目录），只使用本产品确实记录的数据：
   - 提交：`commits_500`；单日：`legendary_day`（20，规范 §13.3 原例）、`marathon_day`（50，隐藏）；
   - 连续：`streak_3`、`streak_100`；广度：`repositories_3`、`repositories_10`；
   - 时间（按事件自身时区的墙钟时间，不受日界线影响）：`night_owl`、`early_bird`（均隐藏）、`weekend_warrior`、`new_year_commit`（隐藏）；
   - GitHub：`prs_merged_10`、`prs_merged_50`、`releases_10`、`first_issue`、`first_repository`、`stars_given_10`。
   名称是原创的，不使用 GitHub 的徽章名或任何商标（AGENTS.md §1）。前 9 个成就的 ID 与条件不变，由测试钉住。
4. **`IssueOpened` 成为浏览器计数活动。** 计数列早已存在，只是没人写。
5. **目录变大时静默补算历史。** `migrate()` 发现 `builtin_catalogue_version` 低于当前值且库里有事件时，按官方统计判一次全部内置成就；按单次提交判定的成就逐条事件判一次。写入 `unlock_source = 'backfill'`，**不写 Outbox**（规范 §13.4）。全新数据库只记录版本号。
6. **修复单仓库日行。** 改为逐条 `+1`；schema 6 的迁移从事件日志重算有事件支撑的单仓库日行（无事件支撑的行保留，不删除），并从全局日表重算最长连续天数。活动页改读 `daily_global_projection`。迁移前照旧自动 `VACUUM INTO` 备份。

## 代价与已知限制

- 单仓库日行的重算与 `rebuild_from_events` 口径相同：按 `CommitCreated` 事件计数。旧版本中被判为空提交的事件在重算时也会计入单仓库日行（事件负载没有保存该判定）。全局日表与成就统计不受影响。
- 时间类成就只能从有时间的提交得到；补算会逐条读取 `CommitCreated` 事件一次。
- 超过 400 天的连续段需要一次全量读取，仍然正确，只是慢一些。

## 验证

`crates/core`（时区工具 5 项、Engine 9 项）、`crates/achievements`（目录与条件 10 项、翻译覆盖 1 项）、`crates/storage`（单仓库日行、第 7 天解锁、迟到一天连接两段、凌晨两点、Issue、升级补算 6 项）。
