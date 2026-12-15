import { readFileSync } from "node:fs";

// The version comes from package.json rather than being repeated here. It said 0.0.0
// while the desktop app said 0.1.0, and the Store rejects a 0.0.0 version outright.
import { defineConfig } from "wxt";

// The public key pins the extension id for unpacked builds. Without it the id is
// derived from the install path, so allowed_origins in the Native Messaging host
// manifest could never match a stable value.
const extensionKey = readFileSync(new URL("./extension-key.pub", import.meta.url), "utf8").trim();

/**
 * Devchievements extension: detects GitHub activity and hands it to the desktop
 * app, which judges it (ADR-0018). The popup shows delivery state, the desktop app's
 * summary and the extension's own settings.
 *
 * WHY THE CSP IS EXPLICIT: Manifest V3 forbids `unsafe-eval` by default, and
 * WebAssembly.instantiate() is treated as eval-like. So the extension_manifest
 * MUST declare `'wasm-unsafe-eval'`; relying on defaults silently breaks WASM.
 */
export default defineConfig({
  modules: ["@wxt-dev/module-react"],
  manifest: {
    name: "Devchievements",
    description: "Achievements for Developers",
    version: JSON.parse(
      readFileSync(new URL("./package.json", import.meta.url), "utf8")
    ).version,
    key: extensionKey,
    // Declared explicitly because without an icons block the toolbar shows a blank
    // button and the Store listing has no icon to show. Generated from the same
    // source artwork as the desktop application.
    icons: {
      16: "icon-16.png",
      32: "icon-32.png",
      48: "icon-48.png",
      128: "icon-128.png",
    },
    // No <all_urls>: spec 27.2 limits us to verifiable GitHub activity.
    // nativeMessaging is what makes chrome.runtime.connectNative exist at all;
    // without it the bridge to the desktop companion silently cannot be built.
    // alarms: the outbox retries on a schedule that survives the worker being
    // stopped (spec 36.1); a setTimeout would die with the worker.
    permissions: ["storage", "notifications", "nativeMessaging", "alarms"],
    host_permissions: ["https://github.com/*"],
    // Explicit CSP so 'wasm-unsafe-eval' is provably present and testable.
    content_security_policy: {
      extension_pages:
        "script-src 'self' 'wasm-unsafe-eval'; object-src 'self'",
    },
    // Distinct dev vs store IDs matter for Native Messaging allowlisting
    // (spec 18.4). The dev key is generated locally and never used for release.
    // Content scripts are declared by WXT from entrypoints/*.content.ts. Hand-
    // writing the manifest entry pointed at a file the build never produced, so the
    // browser refused to install the extension at all (measured: "cannot load
    // JavaScript content-scripts/github.js").
  },
});
