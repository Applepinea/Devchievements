/**
 * IndexedDB storage for browser-side events.
 *
 * # Why the store is opened lazily and memoised
 *
 * An MV3 service worker can be stopped between messages (spec 17.7 / 27.4). Opening
 * the database once per message is cheap and removes a whole class of "the
 * connection died with the worker" bugs; caching the promise makes it cheap enough.
 */

import type { BrowserEvent, EventType } from "../events.ts";
import type { OutboxEntry, OutboxStore } from "../outbox.ts";
import type { EventStore } from "./store.ts";

const DB_NAME = "devchievements";
// 3: the outbox store (spec 36.1). Earlier versions are upgraded in place; the events
// store and its indexes are kept as they are.
const DB_VERSION = 3;
const STORE = "events";
const OUTBOX = "outbox";
const EVENT_TYPES: readonly EventType[] = [
  "commit_created",
  "release_published",
  "pull_request_opened",
  "pull_request_merged",
  "issue_opened",
  "issue_closed",
];

let opening: Promise<IDBDatabase> | null = null;

function open(): Promise<IDBDatabase> {
  if (opening) return opening;
  opening = new Promise((resolve, reject) => {
    const request = indexedDB.open(DB_NAME, DB_VERSION);
    request.onupgradeneeded = () => {
      const db = request.result;
      const transaction = request.transaction;
      if (!transaction) return;
      const store = db.objectStoreNames.contains(STORE)
        ? transaction.objectStore(STORE)
        : db.createObjectStore(STORE, { keyPath: "eventId" });
      if (!store.indexNames.contains("by_occurred_at")) {
        store.createIndex("by_occurred_at", "occurredAt");
      }
      if (!store.indexNames.contains("by_event_type")) {
        store.createIndex("by_event_type", "eventType");
      }
      if (!db.objectStoreNames.contains(OUTBOX)) {
        db.createObjectStore(OUTBOX, { keyPath: "eventId" });
      }
    };
    request.onsuccess = () => {
      const db = request.result;
      db.onversionchange = () => {
        db.close();
        opening = null;
      };
      resolve(db);
    };
    request.onerror = () => {
      // Remembering the failure would break storage until the worker restarts.
      opening = null;
      reject(request.error);
    };
  });
  return opening;
}

export class IndexedDbEventStore implements EventStore {
  async add(event: BrowserEvent): Promise<boolean> {
    const db = await open();
    return new Promise((resolve, reject) => {
      const tx = db.transaction(STORE, "readwrite");
      const store = tx.objectStore(STORE);
      const req = store.add(event);
      // A duplicate key is the normal "already recorded" case, not a failure.
      req.onerror = (err) => {
        err.preventDefault();
        err.stopPropagation();
        resolve(false);
      };
      req.onsuccess = () => resolve(true);
      tx.onabort = () => reject(tx.error);
    });
  }

  async get(eventId: string): Promise<BrowserEvent | null> {
    const db = await open();
    return new Promise((resolve, reject) => {
      const req = db.transaction(STORE, "readonly").objectStore(STORE).get(eventId);
      req.onsuccess = () => resolve((req.result as BrowserEvent | undefined) ?? null);
      req.onerror = () => reject(req.error);
    });
  }

  async all(): Promise<BrowserEvent[]> {
    const db = await open();
    return new Promise((resolve, reject) => {
      const tx = db.transaction(STORE, "readonly");
      const req = tx.objectStore(STORE).index("by_occurred_at").getAll();
      req.onsuccess = () => resolve(req.result as BrowserEvent[]);
      req.onerror = () => reject(req.error);
    });
  }

  async counts(): Promise<Record<EventType, number>> {
    const counts: Record<EventType, number> = {
      commit_created: 0,
      release_published: 0,
      pull_request_opened: 0,
      pull_request_merged: 0,
      issue_opened: 0,
      issue_closed: 0,
    };
    const db = await open();
    return new Promise((resolve, reject) => {
      const tx = db.transaction(STORE, "readonly");
      const index = tx.objectStore(STORE).index("by_event_type");
      for (const eventType of EVENT_TYPES) {
        const request = index.count(eventType);
        request.onsuccess = () => {
          counts[eventType] = request.result;
        };
        request.onerror = () => reject(request.error);
      }
      tx.oncomplete = () => resolve(counts);
      tx.onerror = () => reject(tx.error);
      tx.onabort = () => reject(tx.error);
    });
  }
}

/** The outbox, in the same database as the events it refers to. */
export class IndexedDbOutboxStore implements OutboxStore {
  async enqueue(entry: OutboxEntry): Promise<boolean> {
    const db = await open();
    return new Promise((resolve, reject) => {
      const tx = db.transaction(OUTBOX, "readwrite");
      const req = tx.objectStore(OUTBOX).add(entry);
      // An existing entry is "already queued", not a failure.
      req.onerror = (err) => {
        err.preventDefault();
        err.stopPropagation();
        resolve(false);
      };
      req.onsuccess = () => resolve(true);
      tx.onabort = () => reject(tx.error);
    });
  }

  async put(entry: OutboxEntry): Promise<void> {
    const db = await open();
    return new Promise((resolve, reject) => {
      const tx = db.transaction(OUTBOX, "readwrite");
      tx.objectStore(OUTBOX).put(entry);
      tx.oncomplete = () => resolve();
      tx.onerror = () => reject(tx.error);
      tx.onabort = () => reject(tx.error);
    });
  }

  async all(): Promise<OutboxEntry[]> {
    const db = await open();
    return new Promise((resolve, reject) => {
      const req = db.transaction(OUTBOX, "readonly").objectStore(OUTBOX).getAll();
      req.onsuccess = () => resolve(req.result as OutboxEntry[]);
      req.onerror = () => reject(req.error);
    });
  }

  /** Delete entries queued before `cutoff`, together with their events. */
  async prune(cutoff: number): Promise<number> {
    const expired = (await this.all()).filter((entry) => entry.queuedAt < cutoff);
    if (expired.length === 0) return 0;
    const db = await open();
    return new Promise((resolve, reject) => {
      const tx = db.transaction([STORE, OUTBOX], "readwrite");
      for (const entry of expired) {
        tx.objectStore(STORE).delete(entry.eventId);
        tx.objectStore(OUTBOX).delete(entry.eventId);
      }
      tx.oncomplete = () => resolve(expired.length);
      tx.onabort = () => reject(tx.error);
    });
  }
}
