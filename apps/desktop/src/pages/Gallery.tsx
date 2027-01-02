import { useCallback, useEffect, useState } from "react";
import {
  getDailyRank,
  getGallery,
  getRepeatableAchievements,
  markViewed,
  type DailyRankView,
  type GalleryItem,
  type RepeatableAchievementItem,
} from "../ipc";
import { dateTime } from "../format";
import { t, tf } from "../i18n";
import {
  achievementDescription,
  achievementName,
  rarityName,
  unlockSourceName,
} from "../achievement-text";

/** Built-ins are translated by id; a user's own text is shown as they wrote it. */
function nameOf(item: { id: string; name: string; source?: string }): string {
  return item.source === "user" ? item.name : achievementName(item.id, item.name);
}

function descriptionOf(item: { id: string; description: string; source?: string }): string {
  return item.source === "user"
    ? item.description
    : achievementDescription(item.id, item.description);
}

// The new marker must cover realtime, delayed, backfill and silent unlocks
// (spec 34.2), so it keys off viewed_at rather than off how the unlock arrived.
//
// Repeatable achievements are a separate list on purpose. Their triggers are not
// unlocks: the first one must not turn the card into a "done" goal, and the
// gallery's unviewed counter must keep meaning "permanent unlocks you haven't seen".
export default function Gallery() {
  const [items, setItems] = useState<GalleryItem[] | null>(null);
  const [repeatables, setRepeatables] = useState<RepeatableAchievementItem[] | null>(null);
  const [daily, setDaily] = useState<DailyRankView | null>(null);
  const [error, setError] = useState<string | null>(null);

  const load = useCallback(
    () =>
      Promise.all([getGallery(), getRepeatableAchievements(), getDailyRank()]).then(
        ([permanent, repeatable, rank]) => {
          setItems(permanent);
          setRepeatables(repeatable);
          setDaily(rank);
        },
        (e: unknown) => setError(e instanceof Error ? e.message : String(e)),
      ),
    [],
  );

  useEffect(() => {
    void load();
  }, [load]);

  if (error) return <p className="error">{error}</p>;
  if (!items || !repeatables || !daily) {
    return <p className="muted">{t("Loading...")}</p>;
  }

  const fresh = items.filter((i) => i.unlocked && !i.viewed);

  const reveal = async () => {
    await markViewed(fresh.map((i) => i.id));
    await load();
  };

  return (
    <>
      <div className="row spread">
        <h2>{t("Achievements")}</h2>
        {fresh.length > 0 ? (
          <button onClick={() => void reveal()}>
            {tf("Mark {n} as seen", { n: fresh.length })}
          </button>
        ) : null}
      </div>

      <h3>{t("Permanent achievements")}</h3>
      <ul className="grid">
        {items.map((item) => {
          const revealed = item.unlocked || !item.hidden;
          return (
            <li
              key={item.id}
              className={(item.unlocked ? "card unlocked" : "card") + " rarity-" + item.rarity}
              data-testid={"achievement-" + item.id}
            >
              <div className="row spread">
                <strong>{revealed ? nameOf(item) : t("Hidden achievement")}</strong>
                <span>
                  {item.source === "user" ? <span className="badge">{t("yours")}</span> : null}
                  {item.unlocked && !item.viewed ? (
                    <span className="badge">{t("new")}</span>
                  ) : null}
                </span>
              </div>
              <p className="muted">{revealed ? descriptionOf(item) : t("Unlock to reveal")}</p>
              {!item.unlocked && item.progress ? (
                <div
                  className="progress"
                  role="progressbar"
                  aria-valuemin={0}
                  aria-valuemax={item.progress[1]}
                  aria-valuenow={Math.min(item.progress[0], item.progress[1])}
                  title={item.progress[0] + " / " + item.progress[1]}
                  aria-label={tf("{current} of {target}", {
                    current: item.progress[0],
                    target: item.progress[1],
                  })}
                >
                  <div
                    className="progress-fill"
                    style={{
                      width:
                        Math.min(100, (100 * item.progress[0]) / Math.max(1, item.progress[1])) +
                        "%",
                    }}
                  />
                </div>
              ) : null}
              <p className="tiny">
                {item.unlocked
                  ? rarityName(item.rarity) +
                    " · " +
                    unlockSourceName(item.unlockSource) +
                    " · " +
                    dateTime(item.unlockedAt)
                  : rarityName(item.rarity) +
                    " · " +
                    (item.progress
                      ? tf("{current} of {target}", {
                          current: item.progress[0],
                          target: item.progress[1],
                        })
                      : item.needsBrowser
                        ? t("needs extension")
                        : t("locked"))}
              </p>
            </li>
          );
        })}
      </ul>

      <h3>{t("Repeatable achievements")}</h3>
      <ul className="grid">
        {repeatables.map((item) => (
          <li key={"repeatable:" + item.id} className="card unlocked">
            <div className="row spread">
              <strong>{achievementName(item.id, item.name)}</strong>
              <span className="badge">{rarityName(item.rarity)}</span>
            </div>
            <p className="muted">{achievementDescription(item.id, item.description)}</p>
            <p className="tiny">
              {item.triggerCount > 0
                ? tf("Completed {n} times", { n: item.triggerCount })
                : t("Not completed yet")}
            </p>
            {item.events.length > 0 ? (
              <details>
                <summary className="tiny">{t("Trigger history")}</summary>
                <ul className="list">
                  {item.events.map((event) => (
                    <li key={event.id} className="tiny">
                      {dateTime(event.unlockedAt)} · {event.repository} ·{" "}
                      <span className="mono">{event.triggeringEventId}</span>
                    </li>
                  ))}
                </ul>
              </details>
            ) : null}
          </li>
        ))}
      </ul>

      <h3>{t("Daily rank")}</h3>
      <div className="card unlocked">
        <div className="row spread">
          <strong>{daily.rank ? rarityName(daily.rank) : t("No rank yet")}</strong>
          <span className="tiny">{daily.localDate}</span>
        </div>
        <p className="muted">
          {tf("{n} commits today", { n: daily.commits })}
        </p>
        {daily.nextRank && daily.nextThreshold !== null ? (
          <p className="tiny">
            {tf("Next: {rank} at {n}", {
              rank: rarityName(daily.nextRank),
              n: daily.nextThreshold,
            })}
          </p>
        ) : null}
        <p className="tiny">
          {t("Daily rank is tracked separately from achievements.")}
        </p>
      </div>
    </>
  );
}
