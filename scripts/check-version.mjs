#!/usr/bin/env node
/**
 * scripts/check-version.mjs [tag]
 *
 * One release has one version, but it is written in eight files that different tools
 * read: the installer and the updater read tauri.conf.json, the running app reports
 * Cargo's, the browser store reads the extension's package.json. They had drifted
 * apart (0.0.0 in some, 0.1.0 in others) without anything noticing.
 *
 * tauri.conf.json is the reference, because it names the installer and is what the
 * updater compares against. Everything else has to agree with it.
 *
 * With a tag argument the tag has to be `v<version>` as well: the update feed carries
 * the built version, so a v1.2.0 release full of 1.1.0 binaries would never be offered
 * to anyone.
 *
 * On GitHub Actions it also writes `version` and `tag` as step outputs, so the release
 * workflow takes the tag from here instead of from whatever ref it was started on.
 *
 * Exit code is 1 when anything disagrees, and each line names the file to fix.
 */

import fs from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";

const repoRoot = path.resolve(path.dirname(fileURLToPath(import.meta.url)), "..");
const REFERENCE = "apps/desktop/src-tauri/tauri.conf.json";

// Normalised because a Windows checkout may have CRLF, which `$` in a regex is not.
const read = (file) => fs.readFileSync(path.join(repoRoot, file), "utf8").replace(/\r\n/g, "\n");

const jsonVersion = (file) => JSON.parse(read(file)).version;

/** `version = "..."` inside one table. Covers our own manifests, not TOML in general. */
function tomlVersion(file, table) {
  let inTable = false;
  for (const line of read(file).split("\n")) {
    const header = /^\[([^\]]+)\]\s*$/.exec(line);
    if (header) {
      inTable = header[1] === table;
      continue;
    }
    const version = inTable && /^version\s*=\s*"([^"]+)"/.exec(line);
    if (version) return version[1];
  }
  return undefined;
}

/** Lockfile entries built from this repository: those are the ones without a `source`. */
function ownPackages(file) {
  return read(file)
    .split("[[package]]")
    .slice(1)
    .filter((block) => !/^source\s*=/m.test(block))
    .map((block) => ({
      name: /^name\s*=\s*"([^"]+)"/m.exec(block)?.[1],
      version: /^version\s*=\s*"([^"]+)"/m.exec(block)?.[1],
    }));
}

const expected = jsonVersion(REFERENCE);
const problems = [];

// The MSIX version is this plus ".0" and an extension manifest takes integers only, so
// a "1.0.0-beta.1" would pass here and be rejected by both stores.
if (!/^\d+\.\d+\.\d+$/.test(expected ?? "")) {
  problems.push(REFERENCE + ": version is " + expected + ", but the stores only accept x.y.z");
}

const found = [
  ["Cargo.toml", tomlVersion("Cargo.toml", "workspace.package")],
  ["apps/desktop/src-tauri/Cargo.toml", tomlVersion("apps/desktop/src-tauri/Cargo.toml", "package")],
  ["package.json", jsonVersion("package.json")],
  ["apps/desktop/package.json", jsonVersion("apps/desktop/package.json")],
  ["apps/extension/package.json", jsonVersion("apps/extension/package.json")],
];
for (const file of ["Cargo.lock", "apps/desktop/src-tauri/Cargo.lock"]) {
  const own = ownPackages(file);
  if (own.length === 0) problems.push(file + ": lists no crate from this repository");
  for (const { name, version } of own) found.push([file + " (" + name + ")", version]);
}
for (const [where, version] of found) {
  if (version !== expected) {
    problems.push(where + ": version is " + (version ?? "missing") + ", expected " + expected);
  }
}

const tag = process.argv[2];
if (tag !== undefined && tag !== "v" + expected) {
  problems.push("tag " + tag + ": does not match the version, expected v" + expected);
}

if (problems.length > 0) {
  for (const problem of problems) console.log("  FAIL " + problem);
  console.log("\nVERSION CHECK FAILED (" + problems.length + " problems, reference: " + REFERENCE + ")");
  process.exit(1);
}

if (process.env.GITHUB_OUTPUT) {
  fs.appendFileSync(process.env.GITHUB_OUTPUT, "version=" + expected + "\ntag=v" + expected + "\n");
}
console.log(
  "VERSION CHECK PASSED: " + expected + " in " + (found.length + 1) + " places" + (tag ? ", tag " + tag : "")
);
