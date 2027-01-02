/**
 * MV3 service worker.
 *
 * Responsibilities (spec 36.1 within ADR-0018: the extension detects, the desktop
 * app judges):
 *  - turn reported page facts into events using the shared extractor;
 *  - persist them in IndexedDB with dedup by event id;
 *  - queue each detection in the outbox and retry until the desktop app accepts it;
 *  - show the queue on the toolbar badge, and say once when the desktop app cannot
 *    be reached;
 *  - answer the popup: local activity, delivery state, the desktop app's summary,
 *    and the extension's own settings.
 *
 * Nothing here may live in module scope alone: the worker can be stopped between
 * messages (spec 17.7), which is why every piece of state is in IndexedDB or
 * chrome.storage, and why a periodic alarm -- not a timer -- drives the retries.
 */

import { forward, query, type DesktopSnapshot } from "../../src/bridge.ts";
import { extract } from "../../src/github/extract.ts";
import { flush, KEEP_FOR_MS, queued, summarise, type Attempt } from "../../src/outbox.ts";
import { normaliseSettings, type ExtensionSettings } from "../../src/settings.ts";
import { IndexedDbEventStore, IndexedDbOutboxStore } from "../../src/storage/idb.ts";
import type {
  ExtensionMessage,
  EventsResult,
  PageFactsResult,
  RetryResult,
  SnapshotResult,
  StatsResult,
  StatusResult,
} from "../../src/messages.ts";

const store = new IndexedDbEventStore();
const outbox = new IndexedDbOutboxStore();

const FLUSH_ALARM = "devch-flush";
const SETTINGS_KEY = "settings";
const SNAPSHOT_KEY = "snapshot";
const OFFLINE_NOTICE_KEY = "offlineNoticeShown";

// The one place the extension reads the clock (AGENTS.md 5): every function below
// receives the time from here.
const now = () => Date.now();

async function settings(): Promise<ExtensionSettings> {
  const stored = await chrome.storage.local.get(SETTINGS_KEY);
  return normaliseSettings(stored[SETTINGS_KEY]);
}

/** Send one queued detection, looking the event up by id. */
async function send(eventId: string): Promise<Attempt> {
  const event = await store.get(eventId);
  if (!event) return { delivered: false, reason: "the detection is no longer stored" };
  return forward(event);
}

/** Show how many detections are waiting, or nothing when none are. */
async function updateBadge(pending: number): Promise<void> {
  await chrome.action.setBadgeText({ text: pending > 0 ? String(Math.min(pending, 99)) : "" });
  await chrome.action.setBadgeBackgroundColor({ color: "#b7791f" });
}

/**
 * Tell the user, once per outage, that detections are queueing.
 *
 * Once, because the alarm retries every few minutes and a notification per attempt
 * would be noise; the flag is cleared by the next successful delivery.
 */
async function noticeOffline(pending: number, reason: string | null): Promise<void> {
  const prefs = await settings();
  if (!prefs.offlineNotice || pending === 0) return;
  const shown = await chrome.storage.local.get(OFFLINE_NOTICE_KEY);
  if (shown[OFFLINE_NOTICE_KEY] === true) return;
  await chrome.storage.local.set({ [OFFLINE_NOTICE_KEY]: true });
  chrome.notifications.create("devch-offline", {
    type: "basic",
    iconUrl: chrome.runtime.getURL("icon-128.png"),
    title: "Devchievements",
    message:
      pending === 1
        ? "The desktop app is not reachable. 1 detection is queued and will be sent when it is running."
        : `The desktop app is not reachable. ${pending} detections are queued and will be sent when it is running.`,
    contextMessage: reason ?? undefined,
  });
}

/** Try everything that is due, then refresh the badge and the outage notice. */
async function flushOutbox(): Promise<RetryResult> {
  const result = await flush(outbox, send, now());
  const summary = summarise(await outbox.all(), now());
  await updateBadge(summary.pending);
  if (result.delivered > 0) {
    await chrome.storage.local.set({ [OFFLINE_NOTICE_KEY]: false });
  }
  if (result.failed > 0 && result.delivered === 0) {
    await noticeOffline(summary.pending, summary.lastError);
  }
  return { ...result, outbox: summary };
}

async function handlePage(message: Extract<ExtensionMessage, { type: "devch:page" }>): Promise<PageFactsResult> {
  if (!(await settings()).detectionEnabled) {
    return { stored: false, reason: "detection is paused in the extension settings" };
  }

  const extraction = extract({
    url: message.url,
    meta: (name: string) => message.meta[name] ?? null,
    text: (selector: string) => message.text[selector] ?? null,
    // The content script records one value per selector, and each selector maps to
    // exactly one attribute. Hardcoding "href" here dropped `data-state`, which is
    // what tells a merged pull request from an open one.
    attribute: (selector: string, _name: string) => message.attributes?.[selector] ?? null,
  });

  if (extraction.kind === "ignored") {
    // Logged, because "the extension does nothing" and "the page is not activity"
    // look identical from outside. This is the line that says which.
    console.info("[devchievements] ignored:", extraction.reason, message.url);
    return { stored: false, reason: extraction.reason };
  }

  // Record locally, queue, and send. The local copy is what this browser saw; the
  // outbox is the promise that the desktop app will hear about it even if it is not
  // running right now. No achievement is unlocked here (ADR-0018).
  const stored = await store.add(extraction.event);
  await outbox.enqueue(queued(extraction.event.eventId, now()));
  const round = await flushOutbox();

  const entry = (await outbox.all()).find((e) => e.eventId === extraction.event.eventId);
  const delivered = entry?.deliveredAt !== null && entry?.deliveredAt !== undefined;
  console.info(
    "[devchievements] event",
    extraction.event.eventType,
    extraction.event.eventId,
    delivered ? "delivered" : "queued: " + (entry?.lastError ?? "waiting"),
    "outbox pending=" + round.outbox.pending,
  );

  return {
    stored,
    event: extraction.event,
    reason: delivered ? undefined : (entry?.lastError ?? "queued"),
  };
}

async function handleEvents(): Promise<EventsResult> {
  return { events: await store.all() };
}

async function handleStats(): Promise<StatsResult> {
  const counts = await store.counts();
  return {
    events:
      counts.commit_created +
      counts.release_published +
      counts.pull_request_opened +
      counts.pull_request_merged +
      counts.issue_opened +
      counts.issue_closed,
    commits: counts.commit_created,
    releases: counts.release_published,
    pullRequestsMerged: counts.pull_request_merged,
    issuesOpened: counts.issue_opened,
  };
}

async function handleStatus(): Promise<StatusResult> {
  return { outbox: summarise(await outbox.all(), now()), settings: await settings() };
}

/**
 * The desktop app's summary. A live answer is cached, so the popup can still show
 * the last known state -- labelled as such -- while the desktop app is closed.
 */
async function handleSnapshot(): Promise<SnapshotResult> {
  const outcome = await query();
  if (outcome.snapshot) {
    await chrome.storage.local.set({ [SNAPSHOT_KEY]: outcome.snapshot });
    return { snapshot: outcome.snapshot, live: true, reason: null };
  }
  const cached = await chrome.storage.local.get(SNAPSHOT_KEY);
  return {
    snapshot: (cached[SNAPSHOT_KEY] as DesktopSnapshot | undefined) ?? null,
    live: false,
    reason: outcome.reason,
  };
}

async function handleSettings(next: ExtensionSettings): Promise<StatusResult> {
  await chrome.storage.local.set({ [SETTINGS_KEY]: normaliseSettings(next) });
  return handleStatus();
}

export default defineBackground(() => {
  chrome.runtime.onMessage.addListener((message: ExtensionMessage, _sender, sendResponse) => {
    let work: Promise<unknown>;
    switch (message?.type) {
      case "devch:page":
        work = handlePage(message);
        break;
      case "devch:stats":
        work = handleStats();
        break;
      case "devch:events":
        work = handleEvents();
        break;
      case "devch:status":
        work = handleStatus();
        break;
      case "devch:retry":
        work = flushOutbox();
        break;
      case "devch:snapshot":
        work = handleSnapshot();
        break;
      case "devch:settings":
        work = handleSettings(message.settings);
        break;
      default:
        work = Promise.resolve({ stored: false, reason: "unknown message" });
    }

    // Returning true keeps the response channel open for the async work.
    work.then(sendResponse, (error) => sendResponse({ stored: false, reason: String(error) }));
    return true;
  });

  // Retries survive the worker being stopped: an alarm wakes it, a timer would not.
  chrome.alarms.create(FLUSH_ALARM, { periodInMinutes: 5 });
  chrome.alarms.onAlarm.addListener((alarm) => {
    if (alarm.name === FLUSH_ALARM) void flushOutbox();
  });
  // The browser starting is also when the desktop app is most likely to be back.
  chrome.runtime.onStartup.addListener(() => {
    void outbox
      .prune(now() - KEEP_FOR_MS)
      .catch((error: unknown) => console.warn("[devchievements] cleanup failed", error))
      .then(flushOutbox);
  });
  console.info("[devchievements] service worker ready");
});
