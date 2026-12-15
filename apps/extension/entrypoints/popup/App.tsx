/**
 * The popup (spec 36.1, within ADR-0018).
 *
 * Four views, each from real data and none invented:
 *  - Activity: what this browser detected, from IndexedDB;
 *  - Status: is the desktop app hearing about what this browser sees? (the outbox);
 *  - Achievements: the desktop app's own summary, live or the last one cached;
 *  - Settings: the two things only the browser decides.
 *
 * The extension never unlocks anything itself, so "Achievements" is read-only and
 * says when it is showing a cached copy.
 */

import { useCallback, useEffect, useState } from "react";

import type { BrowserEvent } from "../../src/events.ts";
import type {
  EventsResult,
  RetryResult,
  SnapshotResult,
  StatsResult,
  StatusResult,
} from "../../src/messages.ts";
import type { ExtensionSettings } from "../../src/settings.ts";

type Tab = "status" | "achievements" | "activity" | "settings";

function send<T>(message: unknown): Promise<T> {
  return new Promise((resolve, reject) => {
    chrome.runtime.sendMessage(message, (response: T) => {
      const error = chrome.runtime.lastError;
      if (error) reject(new Error(error.message));
      else resolve(response);
    });
  });
}

function when(ms: number | null | undefined): string {
  return ms ? new Date(ms).toLocaleString() : "never";
}

const KIND: Record<BrowserEvent["eventType"], string> = {
  commit_created: "commit",
  release_published: "release",
  pull_request_opened: "PR opened",
  pull_request_merged: "PR merged",
  issue_opened: "issue",
  issue_closed: "issue closed",
};

export default function App() {
  // Activity first: it is what the popup always showed, and the toolbar badge already
  // says when something is waiting, which is when Status matters.
  const [tab, setTab] = useState<Tab>("activity");
  const [stats, setStats] = useState<StatsResult | null>(null);
  const [events, setEvents] = useState<BrowserEvent[] | null>(null);
  const [status, setStatus] = useState<StatusResult | null>(null);
  const [snapshot, setSnapshot] = useState<SnapshotResult | null>(null);
  const [notice, setNotice] = useState("");
  const [error, setError] = useState<string | null>(null);

  const load = useCallback(async () => {
    try {
      const [s, e, st] = await Promise.all([
        send<StatsResult>({ type: "devch:stats" }),
        send<EventsResult>({ type: "devch:events" }),
        send<StatusResult>({ type: "devch:status" }),
      ]);
      setStats(s);
      setEvents(e.events);
      setStatus(st);
    } catch (err) {
      setError(err instanceof Error ? err.message : String(err));
    }
  }, []);

  useEffect(() => {
    void load();
  }, [load]);

  useEffect(() => {
    if (tab !== "achievements" || snapshot) return;
    send<SnapshotResult>({ type: "devch:snapshot" }).then(setSnapshot, (err: unknown) =>
      setError(err instanceof Error ? err.message : String(err)),
    );
  }, [tab, snapshot]);

  const retry = async () => {
    setNotice("");
    const result = await send<RetryResult>({ type: "devch:retry" });
    setNotice(
      result.delivered > 0
        ? `Sent ${result.delivered} to the desktop app.`
        : result.failed > 0
          ? "Still not reachable: " + (result.outbox.lastError ?? "unknown reason")
          : "Nothing was due.",
    );
    await load();
  };

  const saveSettings = async (next: ExtensionSettings) => {
    setStatus(await send<StatusResult>({ type: "devch:settings", settings: next }));
  };

  if (error) {
    return (
      <main className="popup-shell">
        <h1>Devchievements</h1>
        <p className="error">Could not read the store: {error}</p>
      </main>
    );
  }

  if (!stats || !events || !status) {
    return (
      <main className="popup-shell">
        <h1>Devchievements</h1>
        <p className="muted">Loading...</p>
      </main>
    );
  }

  return (
    <main className="popup-shell">
      <h1>Devchievements</h1>
      <nav className="tabs">
        {(["activity", "status", "achievements", "settings"] as const).map((name) => (
          <button
            key={name}
            className={tab === name ? "tab active" : "tab"}
            onClick={() => setTab(name)}
            data-testid={"tab-" + name}
          >
            {name === "status"
              ? "Status" + (status.outbox.pending > 0 ? " (" + status.outbox.pending + ")" : "")
              : name === "achievements"
                ? "Achievements"
                : name === "activity"
                  ? "Activity"
                  : "Settings"}
          </button>
        ))}
      </nav>

      {tab === "status" ? (
        <section>
          <p data-testid="connection">
            {status.outbox.pending === 0
              ? "Everything this browser saw has reached the desktop app."
              : `${status.outbox.pending} detection(s) waiting for the desktop app.`}
          </p>
          {status.outbox.lastError && status.outbox.pending > 0 ? (
            <p className="muted">Last problem: {status.outbox.lastError}</p>
          ) : null}
          <dl className="stats">
            <div>
              <dt>Waiting</dt>
              <dd data-testid="pending">{status.outbox.pending}</dd>
            </div>
            <div>
              <dt>Delivered</dt>
              <dd data-testid="delivered">{status.outbox.delivered}</dd>
            </div>
            <div>
              <dt>Given up</dt>
              <dd>{status.outbox.expired}</dd>
            </div>
          </dl>
          <p className="muted">Last delivery: {when(status.outbox.lastDeliveredAt)}</p>
          <button onClick={() => void retry()} disabled={status.outbox.pending === 0}>
            Send now
          </button>
          {notice ? <p className="muted">{notice}</p> : null}
          <p className="muted small">
            The extension only detects. The desktop app counts, unlocks and celebrates, so
            it needs to be running to hear about what you do on GitHub.
          </p>
        </section>
      ) : null}

      {tab === "achievements" ? (
        <section>
          {!snapshot ? (
            <p className="muted">Asking the desktop app...</p>
          ) : !snapshot.snapshot ? (
            <p className="muted" data-testid="no-snapshot">
              No summary yet: {snapshot.reason ?? "the desktop app has not answered"}.
            </p>
          ) : (
            <>
              <p className="muted">
                {snapshot.live ? "From the desktop app, " : "Last known, "}
                as of {when(snapshot.snapshot.generatedAt)}
                {snapshot.live ? "" : " (" + (snapshot.reason ?? "not reachable") + ")"}
              </p>
              <dl className="stats">
                <div>
                  <dt>Commits</dt>
                  <dd>{snapshot.snapshot.totals.commits}</dd>
                </div>
                <div>
                  <dt>Best streak</dt>
                  <dd>{snapshot.snapshot.totals.longestStreakDays}</dd>
                </div>
                <div>
                  <dt>PRs merged</dt>
                  <dd>{snapshot.snapshot.totals.pullRequestsMerged}</dd>
                </div>
              </dl>
              <h2>
                Unlocked{" "}
                {snapshot.snapshot.achievements.filter((a) => a.unlocked).length} /{" "}
                {snapshot.snapshot.achievements.length}
              </h2>
              <ul className="achievements" data-testid="achievements">
                {snapshot.snapshot.achievements.map((a) => (
                  <li key={a.id} className={(a.unlocked ? "unlocked " : "") + "rarity-" + a.rarity}>
                    <strong>{a.name ?? "Hidden achievement"}</strong>
                    <span className="muted">{a.description ?? "Unlock to reveal"}</span>
                    <span className="tag">{a.unlocked ? "unlocked" : a.rarity}</span>
                  </li>
                ))}
              </ul>
            </>
          )}
        </section>
      ) : null}

      {tab === "activity" ? (
        <section>
          <dl className="stats">
            <div>
              <dt>Commits</dt>
              <dd data-testid="commits">{stats.commits}</dd>
            </div>
            <div>
              <dt>Releases</dt>
              <dd data-testid="releases">{stats.releases}</dd>
            </div>
            <div>
              <dt>Total</dt>
              <dd data-testid="total">{stats.events}</dd>
            </div>
          </dl>

          <h2>Recent activity</h2>
          {events.length === 0 ? (
            <p className="muted" data-testid="empty">
              Nothing recorded yet. Open a commit page on GitHub with the extension enabled.
            </p>
          ) : (
            <ul className="events" data-testid="events">
              {events
                .slice(-10)
                .reverse()
                .map((event) => (
                  <li key={event.eventId}>
                    <span className="kind">{KIND[event.eventType]}</span>
                    <span className="repo">{event.canonicalRepositoryId.replace("github:", "")}</span>
                    <span className="id">{event.commitSha ?? event.externalId}</span>
                    <span className="date">{event.localDate}</span>
                  </li>
                ))}
            </ul>
          )}
        </section>
      ) : null}

      {tab === "settings" ? (
        <section>
          <label className="check">
            <input
              type="checkbox"
              checked={status.settings.detectionEnabled}
              onChange={(e) =>
                void saveSettings({ ...status.settings, detectionEnabled: e.target.checked })
              }
            />
            Detect activity on GitHub pages
          </label>
          <label className="check">
            <input
              type="checkbox"
              checked={status.settings.offlineNotice}
              onChange={(e) =>
                void saveSettings({ ...status.settings, offlineNotice: e.target.checked })
              }
            />
            Tell me once when the desktop app cannot be reached
          </label>
          <p className="muted small">
            Sounds, popups, privacy and achievements are set in the desktop app. Only
            what happens in this browser is set here.
          </p>
        </section>
      ) : null}
    </main>
  );
}
