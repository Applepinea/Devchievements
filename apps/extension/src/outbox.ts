/**
 * The extension's own outbox (spec 36.1, within ADR-0018).
 *
 * # What problem this solves
 *
 * The extension only detects; the desktop app judges. When the desktop app is not
 * running, a detection used to be stored locally and then never sent again: the
 * merge you made while the app was closed simply never counted. Each detection now
 * gets an outbox entry that is retried until the desktop app accepts it.
 *
 * # Why delivery is at-least-once and that is fine
 *
 * The desktop side deduplicates by event id and by (repository, sha), so sending a
 * detection twice cannot count it twice. Losing one is the only real failure, so the
 * policy errs on the side of sending again.
 *
 * # Time
 *
 * Every function takes `now` as an argument (AGENTS.md 5: no direct clock reads in
 * logic); the service worker is the one place that reads the clock.
 */

/** One detection waiting to reach the desktop app. */
export interface OutboxEntry {
  eventId: string;
  /** When it was first queued. */
  queuedAt: number;
  /** Failed delivery attempts so far. */
  attempts: number;
  /** Earliest time the next attempt may run. */
  nextAttemptAt: number;
  /** Why the last attempt failed, for the popup. */
  lastError: string | null;
  /** When the desktop app accepted it; null while pending. */
  deliveredAt: number | null;
}

/** Backoff after the n-th failure: 1, 2, 4, ... minutes, at most an hour. */
export function retryDelayMs(attempts: number): number {
  const minutes = Math.min(60, 2 ** Math.max(0, attempts - 1));
  return minutes * 60_000;
}

/**
 * How long a detection is retried. After this the desktop app would only record it
 * silently anyway (spec 16.3), and a month-old entry is more likely a host that will
 * never be installed than a temporary outage.
 */
export const GIVE_UP_AFTER_MS = 30 * 24 * 60 * 60_000;

/**
 * How long a detection stays in the browser. The desktop app keeps the real record and
 * recognises a repeat, so a page seen again after this is simply sent once more.
 */
export const KEEP_FOR_MS = 365 * 24 * 60 * 60_000;

/** A fresh entry for a new detection, due immediately. */
export function queued(eventId: string, now: number): OutboxEntry {
  return {
    eventId,
    queuedAt: now,
    attempts: 0,
    nextAttemptAt: now,
    lastError: null,
    deliveredAt: null,
  };
}

/** The entry after a successful delivery. */
export function delivered(entry: OutboxEntry, now: number): OutboxEntry {
  return { ...entry, deliveredAt: now, lastError: null };
}

/** The entry after a failed attempt, with its next attempt scheduled. */
export function failed(entry: OutboxEntry, now: number, reason: string): OutboxEntry {
  const attempts = entry.attempts + 1;
  return {
    ...entry,
    attempts,
    lastError: reason,
    nextAttemptAt: now + retryDelayMs(attempts),
  };
}

/** Whether an entry should be attempted now. */
export function isDue(entry: OutboxEntry, now: number): boolean {
  return (
    entry.deliveredAt === null &&
    entry.nextAttemptAt <= now &&
    now - entry.queuedAt <= GIVE_UP_AFTER_MS
  );
}

/** Whether an entry is still waiting (due or not). */
export function isPending(entry: OutboxEntry, now: number): boolean {
  return entry.deliveredAt === null && now - entry.queuedAt <= GIVE_UP_AFTER_MS;
}

/** What the popup shows about the queue. */
export interface OutboxSummary {
  pending: number;
  delivered: number;
  expired: number;
  lastError: string | null;
  lastDeliveredAt: number | null;
}

export function summarise(entries: readonly OutboxEntry[], now: number): OutboxSummary {
  let pending = 0;
  let deliveredCount = 0;
  let expired = 0;
  let lastError: string | null = null;
  let lastErrorAt = -1;
  let lastDeliveredAt: number | null = null;
  for (const entry of entries) {
    if (entry.deliveredAt !== null) {
      deliveredCount += 1;
      if (lastDeliveredAt === null || entry.deliveredAt > lastDeliveredAt) {
        lastDeliveredAt = entry.deliveredAt;
      }
    } else if (isPending(entry, now)) {
      pending += 1;
      if (entry.lastError && entry.nextAttemptAt > lastErrorAt) {
        lastError = entry.lastError;
        lastErrorAt = entry.nextAttemptAt;
      }
    } else {
      expired += 1;
    }
  }
  return { pending, delivered: deliveredCount, expired, lastError, lastDeliveredAt };
}

/** Where outbox entries live. */
export interface OutboxStore {
  /** Add an entry unless one exists for the event; returns whether it was added. */
  enqueue(entry: OutboxEntry): Promise<boolean>;
  /** Replace an entry. */
  put(entry: OutboxEntry): Promise<void>;
  /** Every entry. */
  all(): Promise<OutboxEntry[]>;
}

/** In-memory store for tests. */
export class MemoryOutboxStore implements OutboxStore {
  private readonly entries = new Map<string, OutboxEntry>();

  async enqueue(entry: OutboxEntry): Promise<boolean> {
    if (this.entries.has(entry.eventId)) return false;
    this.entries.set(entry.eventId, entry);
    return true;
  }

  async put(entry: OutboxEntry): Promise<void> {
    this.entries.set(entry.eventId, entry);
  }

  async all(): Promise<OutboxEntry[]> {
    return [...this.entries.values()];
  }
}

/** How one attempt went. */
export type Attempt = { delivered: true } | { delivered: false; reason: string };

/**
 * Attempt every due entry once, oldest first, at most `limit` of them.
 *
 * Stops after the first failure that says the host is missing: the remaining entries
 * would fail the same way, and trying each would only make the popup slower.
 */
export async function flush(
  store: OutboxStore,
  send: (eventId: string) => Promise<Attempt>,
  now: number,
  limit = 25,
): Promise<{ delivered: number; failed: number }> {
  const due = (await store.all())
    .filter((entry) => isDue(entry, now))
    .sort((a, b) => a.queuedAt - b.queuedAt)
    .slice(0, limit);
  let deliveredCount = 0;
  let failedCount = 0;
  for (const entry of due) {
    const attempt = await send(entry.eventId);
    if (attempt.delivered) {
      await store.put(delivered(entry, now));
      deliveredCount += 1;
    } else {
      await store.put(failed(entry, now, attempt.reason));
      failedCount += 1;
      if (isHostMissing(attempt.reason)) break;
    }
  }
  return { delivered: deliveredCount, failed: failedCount };
}

/** Whether a failure means the desktop app (or its host) is not reachable at all. */
export function isHostMissing(reason: string): boolean {
  const text = reason.toLowerCase();
  return (
    text.includes("not found") ||
    text.includes("host closed") ||
    text.includes("exited") ||
    text.includes("forbidden")
  );
}
