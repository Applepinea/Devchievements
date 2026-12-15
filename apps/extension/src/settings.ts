/**
 * The extension's own preferences (spec 36.1 "browser-side settings").
 *
 * Kept tiny on purpose: everything about achievements, sounds and notifications is
 * the desktop app's (ADR-0018). What belongs here is what only the browser decides:
 * whether to look at GitHub pages at all, and whether to say so when the desktop app
 * cannot be reached.
 */

export interface ExtensionSettings {
  /** Look at GitHub pages and report activity. */
  detectionEnabled: boolean;
  /** Show one browser notification when detections start queueing. */
  offlineNotice: boolean;
}

export const DEFAULT_SETTINGS: ExtensionSettings = {
  detectionEnabled: true,
  offlineNotice: true,
};

/** Merge whatever was stored with the defaults, ignoring anything malformed. */
export function normaliseSettings(stored: unknown): ExtensionSettings {
  const value = (stored ?? {}) as Partial<Record<keyof ExtensionSettings, unknown>>;
  return {
    detectionEnabled:
      typeof value.detectionEnabled === "boolean"
        ? value.detectionEnabled
        : DEFAULT_SETTINGS.detectionEnabled,
    offlineNotice:
      typeof value.offlineNotice === "boolean" ? value.offlineNotice : DEFAULT_SETTINGS.offlineNotice,
  };
}
