/**
 * Tests for the extension outbox.
 *
 * Run with: node --test (Node strips the types; no build step needed).
 */

import assert from "node:assert/strict";
import test from "node:test";

import {
  GIVE_UP_AFTER_MS,
  MemoryOutboxStore,
  failed,
  flush,
  isDue,
  queued,
  retryDelayMs,
  summarise,
  type Attempt,
} from "./outbox.ts";

const MINUTE = 60_000;

test("a new detection is due at once", () => {
  assert.equal(isDue(queued("e1", 1000), 1000), true);
});

test("a failure waits longer each time, but never more than an hour", () => {
  assert.equal(retryDelayMs(1), 1 * MINUTE);
  assert.equal(retryDelayMs(2), 2 * MINUTE);
  assert.equal(retryDelayMs(3), 4 * MINUTE);
  assert.equal(retryDelayMs(20), 60 * MINUTE);
  const entry = failed(queued("e1", 0), 0, "host closed the port");
  assert.equal(isDue(entry, 59_999), false);
  assert.equal(isDue(entry, MINUTE), true);
});

test("a detection queued while the app was closed is sent once it is back", async () => {
  // The case this exists for: the merge happened, the app was not running, and the
  // detection must not be lost.
  const store = new MemoryOutboxStore();
  await store.enqueue(queued("merge-1", 0));
  let hostUp = false;
  const send = async (): Promise<Attempt> =>
    hostUp ? { delivered: true } : { delivered: false, reason: "Specified native messaging host not found." };

  assert.deepEqual(await flush(store, send, 0), { delivered: 0, failed: 1 });
  assert.equal(summarise(await store.all(), 0).pending, 1);

  hostUp = true;
  // Too early: still backing off.
  assert.deepEqual(await flush(store, send, 30_000), { delivered: 0, failed: 0 });
  assert.deepEqual(await flush(store, send, MINUTE), { delivered: 1, failed: 0 });
  const summary = summarise(await store.all(), MINUTE);
  assert.equal(summary.pending, 0);
  assert.equal(summary.delivered, 1);
  assert.equal(summary.lastDeliveredAt, MINUTE);
});

test("the same detection is queued once", async () => {
  const store = new MemoryOutboxStore();
  assert.equal(await store.enqueue(queued("e1", 0)), true);
  assert.equal(await store.enqueue(queued("e1", 5)), false);
  assert.equal((await store.all()).length, 1);
});

test("a missing host stops the round after the first failure", async () => {
  const store = new MemoryOutboxStore();
  for (let i = 0; i < 5; i++) await store.enqueue(queued("e" + i, i));
  let calls = 0;
  const send = async (): Promise<Attempt> => {
    calls += 1;
    return { delivered: false, reason: "Specified native messaging host not found." };
  };
  await flush(store, send, 10);
  assert.equal(calls, 1, "the other four would fail the same way");
});

test("a refused report does not stop the others", async () => {
  // A refusal is about one payload; the host itself is fine.
  const store = new MemoryOutboxStore();
  await store.enqueue(queued("bad", 0));
  await store.enqueue(queued("good", 1));
  const send = async (id: string): Promise<Attempt> =>
    id === "bad" ? { delivered: false, reason: "payload not understood" } : { delivered: true };
  assert.deepEqual(await flush(store, send, 10), { delivered: 1, failed: 1 });
});

test("a month-old detection is given up rather than retried forever", () => {
  const old = queued("ancient", 0);
  assert.equal(isDue(old, GIVE_UP_AFTER_MS + 1), false);
  const summary = summarise([old], GIVE_UP_AFTER_MS + 1);
  assert.equal(summary.expired, 1);
  assert.equal(summary.pending, 0);
});

test("the summary reports the most recent failure reason", () => {
  const a = failed(queued("a", 0), 0, "first");
  const b = failed(queued("b", 0), 5 * MINUTE, "second");
  assert.equal(summarise([a, b], 6 * MINUTE).lastError, "second");
});
