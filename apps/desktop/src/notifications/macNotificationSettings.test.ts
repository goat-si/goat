import assert from "node:assert/strict";
import { execFileSync } from "node:child_process";
import { mkdtempSync, readFileSync, rmSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { it } from "node:test";
import { cleanHostTestEnv } from "../test-fixtures/cleanTestEnv.ts";
import { probeDesktopNotificationStatus } from "./desktopNotificationStatus.ts";
import { createMacNotificationReader, type MacNotificationReading } from "./macNotificationSettings.ts";

const source = join(import.meta.dirname, "../../native/notification-status/NotificationStatus.m");
const probe = (reading: MacNotificationReading | null) =>
  probeDesktopNotificationStatus({
    platform: "darwin", supported: true, appUserModelId: "si.goat.goat2", currentDesktop: undefined,
    run: async () => assert.fail("macOS starts no program"),
    readMac: async () => reading,
  });
const on: MacNotificationReading = { authorization: 2, alert: 2, alertStyle: 1, focused: null };

it("maps what macOS answers for this app", async () => {
  const granted = { state: "granted", reason: null, canOpenSettings: true };
  const appOff = { state: "denied", reason: "app-off", canOpenSettings: true };
  const unknown = { state: "unknown", reason: "os-unreadable", canOpenSettings: true };
  assert.deepEqual(await probe(on), granted);
  assert.deepEqual(await probe({ ...on, focused: false }), granted);
  assert.deepEqual(await probe({ ...on, authorization: 1 }), appOff);
  assert.deepEqual(await probe({ ...on, alert: 1 }), appOff);
  assert.deepEqual(await probe({ ...on, alertStyle: 0 }), appOff, "style None shows no banner");
  assert.deepEqual(await probe({ ...on, focused: true }), { state: "muted", reason: "do-not-disturb", canOpenSettings: true });
  assert.deepEqual(await probe({ ...on, authorization: 1, focused: true }), appOff, "off wins over Focus");
  assert.deepEqual(await probe({ ...on, authorization: 0 }), unknown, "never asked is not an answer");
  assert.deepEqual(await probe({ ...on, authorization: 3 }), unknown, "provisional delivers quietly, without banners");
  assert.deepEqual(await probe({ ...on, authorization: 99 }), unknown);
  assert.deepEqual(await probe(null), unknown);
});

it("reads through the add-on of a packaged app only, once per question, and never throws", async () => {
  const loads: string[] = [];
  const answer = { bundled: true, read: true, authorization: 2, alert: 2, alertStyle: 1, focused: true };
  const reader = (over: Partial<Parameters<typeof createMacNotificationReader>[0]> = {}) =>
    createMacNotificationReader({
      isPackaged: true, resourcesPath: "/App/Contents/Resources",
      load: (path) => { loads.push(path); return { read: async () => answer }; },
      ...over,
    });
  const read = reader();
  assert.deepEqual(await read(), { authorization: 2, alert: 2, alertStyle: 1, focused: true });
  await read();
  assert.deepEqual(loads, ["/App/Contents/Resources/bin/goat2-notification-status.node"], "the add-on loads once");
  assert.equal(await reader({ isPackaged: false })(), null);
  assert.equal(loads.length, 1, "a dev run loads nothing");
  assert.equal(await reader({ load: () => { throw new Error("not signed"); } })(), null);
  for (const odd of [null, "x", {}, { bundled: false, read: false }, { ...answer, authorization: "2" }, { ...answer, alert: 1.5 }]) {
    assert.equal(await reader({ load: () => ({ read: async () => odd }) })(), null);
  }
  assert.equal(await reader({ load: () => ({ read: async () => { throw new Error("gone"); } }) })(), null);
  assert.equal(await reader({ timeoutMs: 5, load: () => ({ read: () => new Promise(() => undefined) }) })(), null, "macOS never answering is unknown");
  assert.deepEqual(await reader({ load: () => ({ read: async () => ({ ...answer, focused: undefined }) }) })(), { authorization: 2, alert: 2, alertStyle: 1, focused: null });
});

it("never asks for a permission", () => {
  const code = readFileSync(source, "utf8").replace(/\/\/.*$/gmu, "");
  assert.doesNotMatch(code, /requestAuthorization|addNotificationRequest|setNotificationCategories/u);
  assert.match(code, /getNotificationSettingsWithCompletionHandler/u);
});

it("the real add-on loads outside an app bundle without raising", { skip: process.platform === "darwin" ? false : "macOS only" }, () => {
  const dir = mkdtempSync(join(tmpdir(), "goat2-notification-status-"));
  try {
    const addon = join(dir, "status.node");
    execFileSync("xcrun", [
      "clang", "-bundle", "-fobjc-arc", "-fvisibility=hidden", "-O2", "-Wall", "-Werror", "-mmacosx-version-min=13.0",
      "-framework", "Foundation", "-framework", "UserNotifications", "-framework", "Intents", "-undefined", "dynamic_lookup", source, "-o", addon,
    ]);
    const script = "const m={exports:{}};process.dlopen(m,process.argv[1]);m.exports.read().then((v)=>console.log(JSON.stringify(v)))";
    const out = execFileSync(process.execPath, ["-e", script, addon], { encoding: "utf8", env: cleanHostTestEnv(), timeout: 30_000 });
    assert.deepEqual(JSON.parse(out), { bundled: false, read: false });
  } finally {
    rmSync(dir, { recursive: true, force: true });
  }
});
