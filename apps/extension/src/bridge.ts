/**
 * The bridge to the desktop companion (spec 18).
 *
 * # The rule this file encodes
 *
 * The extension only DETECTS. Judgement and presentation belong to the desktop app,
 * which owns the rules and the single database (spec 18.2). So a page report is
 * forwarded to the Native Messaging host, and only if that is unavailable does the
 * extension keep a local copy -- losing a detection is worse than storing one twice,
 * because the desktop side deduplicates anyway.
 *
 * # Why the fallback is not "Browser Only mode"
 *
 * Storing locally keeps the dashboard honest about what was seen. It does not unlock
 * achievements, because doing that in the browser would mean a second rule set.
 */

import type { BrowserEvent } from "./events.ts";

/** The host name registered with the browser. */
export const NATIVE_HOST = "com.devchievements.host";

/** What the host replies. */
interface HostAck {
  stored?: boolean;
  reason?: string;
}

/** Result of trying to forward one event. */
export type BridgeOutcome =
  | { delivered: true }
  | { delivered: false; reason: string };

/**
 * Translate one observed event into the host's wire shape.
 *
 * This used to read `eventType === "commit_created" ? "commit" : "release"`,
 * which sent every pull request, issue and release as a `release` with whatever
 * `externalId` happened to be. Measured on 2026-11-18: a merged pull request
 * arrived as `ReleasePublished` with tag `pr:5` -- the wrong event, and it would
 * have unlocked a release achievement. The six types are mapped explicitly now, and
 * the fields the host validates (`number`, `merged`, `closed`) are always present so
 * a payload is never judged on a field the bridge forgot to send.
 */
export function payloadFor(event: BrowserEvent): Record<string, unknown> {
  const base = {
    kind: "browser_github",
    event_id: event.eventId,
    repository_id: event.canonicalRepositoryId,
    occurred_ms: event.occurredAt,
    // Who made it. The desktop side refuses to attribute activity without this
    // rather than counting somebody else's work (spec 7).
    author_login: event.authorLogin,
  };

  // `externalId` carries "pr:<n>" / "issue:<n>" / the tag / the sha, depending on
  // the type; the host wants the bare number for pull requests and issues.
  const numeric = () => {
    const match = /(\d+)\s*$/.exec(event.externalId ?? "");
    return match ? Number(match[1]) : undefined;
  };

  switch (event.eventType) {
    case "commit_created":
      return { ...base, activity: "commit", commit_sha: event.commitSha };
    case "release_published":
      return { ...base, activity: "release", external_id: event.externalId };
    case "pull_request_opened":
      return { ...base, activity: "pull_request", number: numeric(), merged: false };
    case "pull_request_merged":
      return { ...base, activity: "pull_request", number: numeric(), merged: true };
    case "issue_opened":
      return { ...base, activity: "issue", number: numeric(), closed: false };
    case "issue_closed":
      return { ...base, activity: "issue", number: numeric(), closed: true };
  }
}

/** The host answers in milliseconds; one that does not must not block the queue. */
const HOST_TIMEOUT_MS = 15_000;

/**
 * Forward one event to the desktop companion.
 *
 * Never throws: a missing host is an expected state (the app may not be installed),
 * and the caller must be able to fall back without a try/catch around every call.
 */
export function forward(event: BrowserEvent): Promise<BridgeOutcome> {
  return new Promise((resolve) => {
    let port: chrome.runtime.Port;
    try {
      port = chrome.runtime.connectNative(NATIVE_HOST);
    } catch (error) {
      resolve({ delivered: false, reason: String(error) });
      return;
    }

    let settled = false;
    const finish = (outcome: BridgeOutcome) => {
      if (settled) return;
      settled = true;
      clearTimeout(timer);
      try {
        port.disconnect();
      } catch {
        // Already gone; nothing to do.
      }
      resolve(outcome);
    };
    const timer = setTimeout(
      () => finish({ delivered: false, reason: "the host did not answer" }),
      HOST_TIMEOUT_MS,
    );

    // connectNative does not report failure synchronously: the port dies instead.
    port.onDisconnect.addListener(() => {
      const message = chrome.runtime.lastError?.message ?? "host closed the port";
      finish({ delivered: false, reason: message });
    });

    port.onMessage.addListener((reply: HostAck) => {
      if (reply?.stored) {
        finish({ delivered: true });
      } else {
        finish({ delivered: false, reason: reply?.reason ?? "host refused the report" });
      }
    });

    port.postMessage({
      type: "devch:github_event",
      payload: payloadFor(event),
    });
  });
}

/** The desktop app's summary, as the native host hands it over (ADR-0025). */
export interface DesktopSnapshot {
  version: number;
  generatedAt: number;
  totals: {
    commits: number;
    longestStreakDays: number;
    repositories: number;
    pullRequestsMerged: number;
    releases: number;
    issuesOpened: number;
  };
  achievements: {
    id: string;
    /** Null while hidden and locked: the popup must not spoil it. */
    name: string | null;
    description: string | null;
    rarity: string;
    hidden: boolean;
    unlocked: boolean;
    unlockedAt: number | null;
    source: "builtin" | "user";
  }[];
}

/** What asking the desktop app produced. */
export type SnapshotOutcome =
  | { snapshot: DesktopSnapshot }
  | { snapshot: null; reason: string };

/**
 * Read a host reply to a summary query.
 *
 * Checked field by field rather than cast: the file is written by another program,
 * and a popup that renders `undefined` is worse than one that says it has nothing.
 */
export function parseSnapshotReply(reply: unknown): SnapshotOutcome {
  const value = (reply ?? {}) as { snapshot?: unknown; reason?: unknown };
  const snapshot = value.snapshot as Partial<DesktopSnapshot> | null | undefined;
  if (
    snapshot &&
    typeof snapshot === "object" &&
    snapshot.version === 1 &&
    typeof snapshot.generatedAt === "number" &&
    snapshot.totals &&
    Array.isArray(snapshot.achievements)
  ) {
    return { snapshot: snapshot as DesktopSnapshot };
  }
  return {
    snapshot: null,
    reason: typeof value.reason === "string" ? value.reason : "no summary from the desktop app",
  };
}

/** Ask the desktop app (through the host) for its summary. Never throws. */
export function query(): Promise<SnapshotOutcome> {
  return new Promise((resolve) => {
    let port: chrome.runtime.Port;
    try {
      port = chrome.runtime.connectNative(NATIVE_HOST);
    } catch (error) {
      resolve({ snapshot: null, reason: String(error) });
      return;
    }
    let settled = false;
    const finish = (outcome: SnapshotOutcome) => {
      if (settled) return;
      settled = true;
      clearTimeout(timer);
      try {
        port.disconnect();
      } catch {
        // Already gone.
      }
      resolve(outcome);
    };
    const timer = setTimeout(
      () => finish({ snapshot: null, reason: "the host did not answer" }),
      HOST_TIMEOUT_MS,
    );
    port.onDisconnect.addListener(() => {
      finish({
        snapshot: null,
        reason: chrome.runtime.lastError?.message ?? "host closed the port",
      });
    });
    port.onMessage.addListener((reply: unknown) => finish(parseSnapshotReply(reply)));
    port.postMessage({ type: "devch:query" });
  });
}
