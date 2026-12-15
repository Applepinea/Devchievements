/**
 * Message shapes shared by the content script, the service worker and the UI.
 *
 * One definition, imported by every side, so a field rename cannot silently break
 * the channel.
 */

import type { DesktopSnapshot } from "./bridge.ts";
import type { BrowserEvent } from "./events.ts";
import type { OutboxSummary } from "./outbox.ts";
import type { ExtensionSettings } from "./settings.ts";

/** What the content script observed on a page. */
export interface PageFactsMessage {
  type: "devch:page";
  url: string;
  meta: Record<string, string>;
  text: Record<string, string>;
  /** Attribute values by selector, e.g. an author link's href. */
  attributes: Record<string, string>;
}

/** Response to a page report. */
export interface PageFactsResult {
  stored: boolean;
  reason?: string;
  event?: BrowserEvent;
}

/** Ask the service worker what it holds. */
export interface StatsMessage {
  type: "devch:stats";
}

/** What the service worker reports. */
export interface StatsResult {
  events: number;
  commits: number;
  releases: number;
  pullRequestsMerged: number;
  issuesOpened: number;
}

/** Ask the service worker for the stored events. */
export interface EventsMessage {
  type: "devch:events";
}

/** What the service worker reports. */
export interface EventsResult {
  events: BrowserEvent[];
}

/** Ask for the delivery state: the outbox and the last answer from the desktop. */
export interface StatusMessage {
  type: "devch:status";
}

export interface StatusResult {
  outbox: OutboxSummary;
  settings: ExtensionSettings;
}

/** Try every queued detection now instead of waiting for the next alarm. */
export interface RetryMessage {
  type: "devch:retry";
}

export interface RetryResult {
  delivered: number;
  failed: number;
  outbox: OutboxSummary;
}

/** Ask the desktop app for its summary (achievements and totals). */
export interface SnapshotMessage {
  type: "devch:snapshot";
}

export interface SnapshotResult {
  /** The summary, live or the last one cached. */
  snapshot: DesktopSnapshot | null;
  /** True when the desktop app answered just now; false for a cached copy. */
  live: boolean;
  /** Why there is no live answer, if there is not. */
  reason: string | null;
}

/** Change the extension's own settings. */
export interface SettingsMessage {
  type: "devch:settings";
  settings: ExtensionSettings;
}

export type ExtensionMessage =
  | PageFactsMessage
  | StatsMessage
  | EventsMessage
  | StatusMessage
  | RetryMessage
  | SnapshotMessage
  | SettingsMessage;
