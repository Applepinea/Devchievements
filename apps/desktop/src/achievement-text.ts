/**
 * Localised names for the built-in catalogue, the daily ranks and the rarities.
 *
 * # Why this lives in the UI and is keyed by id
 *
 * The Rust catalogue is the source of truth for ids, rules and the English text, and
 * the popup and the gallery both receive ids. Translating by id here means a renamed
 * English title can never silently break a translation, and Rust never needs to know
 * which language the window is showing (the "system" setting is resolved by the
 * webview, not by Rust).
 *
 * `crates/achievements` has a test that fails when a built-in id is missing from
 * this file, so a new achievement cannot ship untranslated.
 *
 * User achievements are never translated: their name is whatever the user wrote.
 */

import { currentLanguage, t, tf } from "./i18n";

interface Text {
  name: string;
  description: string;
}

const ZH: Record<string, Text> = {
  first_commit: { name: "第一次提交", description: "完成你的第一次提交。" },
  commits_10: { name: "渐入佳境", description: "累计 10 次提交。" },
  commits_100: { name: "百次提交", description: "累计 100 次提交。" },
  commits_1000: { name: "千次提交", description: "累计 1000 次提交。" },
  first_release: { name: "首次发布", description: "发布你的第一个 Release。" },
  first_pr_merged: { name: "已合并", description: "你的第一个 PR 被合并。" },
  streak_7: { name: "一周不断", description: "连续 7 天保持活跃。" },
  streak_30: { name: "整月坚持", description: "连续 30 天保持活跃。" },
  streak_365: { name: "代码之年", description: "连续 365 天保持活跃。" },
  commits_500: { name: "五百壮举", description: "累计 500 次提交。" },
  legendary_day: { name: "传说之日", description: "一天之内提交 20 次。" },
  marathon_day: { name: "提交马拉松", description: "一天之内提交 50 次。你睡觉了吗？" },
  streak_3: { name: "热身完毕", description: "连续 3 天保持活跃。" },
  streak_100: { name: "百日代码", description: "连续 100 天保持活跃。" },
  repositories_3: { name: "杂耍大师", description: "在 3 个不同的仓库里提交。" },
  repositories_10: { name: "舰队司令", description: "在 10 个不同的仓库里提交。" },
  night_owl: { name: "夜猫子", description: "在午夜到凌晨 5 点之间提交。" },
  early_bird: { name: "早起的鸟儿", description: "在早上 5 点到 7 点之间提交。" },
  weekend_warrior: { name: "周末战士", description: "在周六或周日提交。" },
  new_year_commit: { name: "新年新气象", description: "在元旦当天提交。" },
  prs_merged_10: { name: "团队之星", description: "累计 10 个 PR 被合并。" },
  prs_merged_50: { name: "合并大师", description: "累计 50 个 PR 被合并。" },
  releases_10: { name: "发布老手", description: "累计发布 10 个 Release。" },
  first_issue: { name: "问题报告员", description: "提出你的第一个 Issue。" },
  first_repository: { name: "你好，世界", description: "创建你的第一个仓库。" },
  stars_given_10: { name: "观星者", description: "给 10 个仓库点 Star。" },
  commit_complete: { name: "提交完成", description: "每一次提交都再记一笔。" },
  "daily:common": { name: "普通的一天", description: "" },
  "daily:uncommon": { name: "罕见的一天", description: "" },
  "daily:rare": { name: "稀有的一天", description: "" },
  "daily:epic": { name: "史诗的一天", description: "" },
  "daily:legendary": { name: "传说级的一天", description: "" },
};

/** The name of an achievement or daily rank in the current language. */
export function achievementName(id: string, fallback: string): string {
  if (currentLanguage() === "en") return fallback;
  return ZH[id]?.name ?? fallback;
}

/** The description of a built-in achievement in the current language. */
export function achievementDescription(id: string, fallback: string): string {
  if (currentLanguage() === "en") return fallback;
  const text = ZH[id]?.description;
  return text ? text : fallback;
}

/** A rarity or daily rank key (`rare`) as a word in the current language. */
export function rarityName(key: string | null | undefined): string {
  switch ((key ?? "").toLowerCase()) {
    case "common":
      return t("Common");
    case "uncommon":
      return t("Uncommon");
    case "rare":
      return t("Rare");
    case "epic":
      return t("Epic");
    case "legendary":
      return t("Legendary");
    default:
      return key ?? "";
  }
}

/** Why an achievement unlocked (spec 13.4), as words. */
export function unlockSourceName(source: string | null | undefined): string {
  switch (source) {
    case "realtime":
      return t("live");
    case "delayed":
      return t("delayed");
    case "backfill":
      return t("from history");
    case "import":
      return t("imported");
    default:
      return source ?? "";
  }
}

/** The line under a popup title when nothing else was merged into it. */
export function rarityUnlockedLine(key: string): string {
  return tf("{rarity} unlocked", { rarity: rarityName(key) });
}
