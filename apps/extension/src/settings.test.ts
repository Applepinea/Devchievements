import assert from "node:assert/strict";
import test from "node:test";

import { DEFAULT_SETTINGS, normaliseSettings } from "./settings.ts";

test("missing settings are the defaults", () => {
  assert.deepEqual(normaliseSettings(undefined), DEFAULT_SETTINGS);
});

test("a malformed field falls back on its own", () => {
  assert.deepEqual(normaliseSettings({ detectionEnabled: "no", offlineNotice: false }), {
    detectionEnabled: true,
    offlineNotice: false,
  });
});
