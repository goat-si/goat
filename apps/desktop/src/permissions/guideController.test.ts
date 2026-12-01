import assert from "node:assert/strict";
import { mkdirSync, rmSync, statSync, symlinkSync } from "node:fs";
import { homedir } from "node:os";
import { join } from "node:path";
import { it } from "node:test";
import { createGuideController, isTrustedGuideTarget, ownGuideBundle } from "./guideController.ts";
import { systemSettingsUrl } from "./systemSettings.ts";

for (const permission of ["accessibility", "screen-recording"] as const) it(`creates the ${permission} guide before opening settings`, async () => {
  const events: string[] = [];
  const c = createGuideController({ helper: { close() {}, async show() { events.push("show"); return true; } }, platform: "darwin", packaged: true,
    executable: "/Applications/GOAT.app/Contents/MacOS/GOAT", preload: "", icons: [], granted: () => false,
    resolveTarget: (path: string) => path, targetAvailable: () => true,
    openSettings: async (permission: "accessibility" | "screen-recording") => { events.push(systemSettingsUrl(permission)!); } });
    assert.deepEqual(await c.showPermissionGuide(permission, permission, "host", { target: { bundlePath: "/Helper.app", name: "Helper" } }), { shown: true });
    assert.deepEqual(events, ["show", systemSettingsUrl(permission)]);
});

it("returns shown when deadline passes while opening settings", async () => {
  let expired = false, opens = 0;
  const c = createGuideController({ helper: { close() {}, async show() { return true; } }, platform: "darwin", packaged: true,
    executable: "/Applications/GOAT.app/Contents/MacOS/GOAT", preload: "", icons: [], granted: () => false,
    resolveTarget: (path: string) => path, targetAvailable: () => true,
    openSettings: async () => { opens++; expired = true; } });
  assert.deepEqual(await c.showPermissionGuide("id", "accessibility", "host", { target: { bundlePath: "/Helper.app", name: "Helper" }, expired: () => expired }), { shown: true });
  assert.equal(opens, 1);
});

it("returns shown when deadline passes immediately after guide creation", async () => {
  let expired = false, opens = 0;
  const c = createGuideController({ helper: { close() {}, async show() { expired = true; return true; } }, platform: "darwin", packaged: true,
    executable: "/Applications/GOAT.app/Contents/MacOS/GOAT", preload: "", icons: [], granted: () => false,
    resolveTarget: (path: string) => path, targetAvailable: () => true, openSettings: async () => { opens++; } });
  assert.deepEqual(await c.showPermissionGuide("id", "accessibility", "host", { target: { bundlePath: "/Helper.app", name: "Helper" }, expired: () => expired }), { shown: true });
  assert.equal(opens, 1);
});

it("returns shown and logs when opening settings fails after guide creation", async () => {
  const events: string[] = [];
  const c = createGuideController({ helper: { close() {}, async show() { events.push("show"); return true; } }, platform: "darwin", packaged: true,
    executable: "/Applications/GOAT.app/Contents/MacOS/GOAT", preload: "", icons: [], granted: () => false,
    resolveTarget: (path: string) => path, targetAvailable: () => true, openSettings: async () => { events.push("open"); throw new Error("open failed"); } });
  assert.deepEqual(await c.showPermissionGuide("id", "accessibility", "host", { target: { bundlePath: "/Helper.app", name: "Helper" } }), { shown: true });
  assert.deepEqual(events, ["show", "open"]);
});

it("does not open settings when guide creation fails", async () => {
  let opens = 0;
  const c = createGuideController({ helper: { close() {}, async show() { return false; } }, platform: "darwin", packaged: true,
    executable: "/Applications/GOAT.app/Contents/MacOS/GOAT", preload: "", icons: [], granted: () => false,
    resolveTarget: (path: string) => path, targetAvailable: () => true, openSettings: async () => { opens++; } });
  assert.deepEqual(await c.showPermissionGuide("id", "accessibility", "host", { target: { bundlePath: "/Helper.app", name: "Helper" } }), { refused: true, reason: "unavailable" });
  assert.equal(opens, 0);
});

it("does not open settings for unauthorized, unavailable, or expired targets", async () => {
  let opens = 0, shows = 0;
  const base = { helper: { close() {}, async show() { shows++; return true; } }, platform: "darwin", packaged: true,
    executable: "/Applications/GOAT.app/Contents/MacOS/GOAT", preload: "", icons: [], granted: () => false,
    openSettings: async () => { opens++; }, targetAvailable: () => true };
  const target = { bundlePath: "/Helper.app", name: "Helper" };
  assert.deepEqual(await createGuideController({ ...base, resolveTarget: () => null }).showPermissionGuide("a", "accessibility", "host", { target }), { refused: true, reason: "not_authorized" });
  assert.deepEqual(await createGuideController({ ...base, resolveTarget: p => p, targetAvailable: () => false }).showPermissionGuide("b", "accessibility", "host", { target }), { refused: true, reason: "unavailable" });
  assert.deepEqual(await createGuideController({ ...base, resolveTarget: p => p }).showPermissionGuide("c", "accessibility", "host", { target, expired: () => true }), { refused: true, reason: "expired" });
  assert.equal(opens, 0); assert.equal(shows, 0);
});

it("authorizes only an existing helper within the app, or the app for local requests", () => {
  const root = join(homedir(), ".cache/goat2/scratch/desktop_permguide", `guide-test-${process.pid}`);
  const app = join(root, "GOAT.app"), helper = join(app, "Contents/Helpers/Helper.app"), outside = join(root, "Outside.app");
  mkdirSync(helper, { recursive: true }); mkdirSync(outside); mkdirSync(join(app, "Contents/Helpers/NotApp"));
  try {
    symlinkSync(outside, join(app, "Contents/Helpers/Escape.app"));
    const exe = join(app, "Contents/MacOS/GOAT"); assert.equal(ownGuideBundle(exe), app);
    for (const source of ["host", "local"] as const) {
      assert.equal(isTrustedGuideTarget(helper, source, exe), true);
      for (const bad of [join(app, "Contents/Helpers/Escape.app"), join(app, "Contents/Helpers/../../../Outside.app"), join(app, "Contents/Helpers/Missing.app"), join(app, "Contents/Helpers/NotApp")]) assert.equal(isTrustedGuideTarget(bad, source, exe), false, bad);
    }
    assert.equal(isTrustedGuideTarget(app, "local", exe), true); assert.equal(isTrustedGuideTarget(app, "host", exe), false);
  } finally { rmSync(root, { recursive: true, force: true }); }
});
it("returns granted, replaces guides, closes only matching IDs, and refuses unsupported and unauthorized calls", async () => {
  const app = "/Applications/GOAT.app", target = { bundlePath: app, name: "GOAT" };
  let grant = true, closes = 0, shows = 0, probe: () => boolean | Promise<boolean> = () => false;
  const helper = { close() { closes++; }, async show(_p: unknown, _pre: unknown, _owner: unknown, _icons: unknown, check: typeof probe) { shows++; probe = check; return true; } };
  const base = { helper, platform: "darwin", packaged: true, executable: `${app}/Contents/MacOS/GOAT`, preload: "preload", icons: [], granted: () => grant, targetAvailable: () => true, resolveTarget: (path: string, source: "host" | "local") => path === app && source === "local" ? path : null };
  const c = createGuideController(base);
  assert.deepEqual(await c.showPermissionGuide("one", "accessibility", "local"), { already_granted: true }); assert.equal(shows, 0);
  grant = false; assert.deepEqual(await c.showPermissionGuide("one", "accessibility", "local"), { shown: true }); assert.equal(await probe(), false);
  grant = true; assert.equal(await probe(), true); grant = false;
  const beforeReplace = closes;
  assert.deepEqual(await c.showPermissionGuide("two", "screen-recording", "local", { target }), { shown: true });
  assert.equal(closes, beforeReplace + 1);
  const before = closes; c.closePermissionGuide("one"); assert.equal(closes, before); c.closePermissionGuide("two"); assert.equal(closes, before + 1);
  assert.deepEqual(await c.showPermissionGuide("bad", "accessibility", "host", { target }), { refused: true, reason: "not_authorized" });
  const dev = createGuideController({ ...base, packaged: false });
  assert.deepEqual(await dev.showPermissionGuide("dev", "accessibility", "local"), { refused: true, reason: "unsupported" });
  const off = createGuideController({ ...base, platform: "linux" });
  assert.deepEqual(await off.showPermissionGuide("off", "accessibility", "local"), { refused: true, reason: "unsupported" });
});
it("does not poll GOAT grants for a helper target", async () => {
  const root = join(homedir(), ".cache/goat2/scratch/desktop_permguide", `guide-helper-${process.pid}`);
  const app = join(root, "GOAT.app"), target = join(app, "Contents/Helpers/Helper.app"); mkdirSync(target, { recursive: true });
  try {
    let probe: () => boolean | Promise<boolean> = () => true, calls = 0;
    const c = createGuideController({ helper: { close() {}, async show(_p, _pre, _owner, _icons, check) { probe = check; return true; } }, platform: "darwin", packaged: false,
      executable: `${app}/Contents/MacOS/GOAT`, preload: "preload", icons: [], granted: () => { calls++; return true; } });
    assert.deepEqual(await c.showPermissionGuide("helper", "accessibility", "host", { target: { bundlePath: target, name: "Helper" } }), { shown: true });
    assert.equal(await probe(), false); assert.equal(calls, 0);
  } finally { rmSync(root, { recursive: true, force: true }); }
});

it("does not reopen a guide after its pending grant check was superseded", async () => {
  let release!: (granted: boolean) => void; const pending = new Promise<boolean>(resolve => { release = resolve; }); let shows = 0;
  const c = createGuideController({ helper: { close() {}, async show() { shows++; return true; } }, platform: "darwin", packaged: true,
    executable: "/Applications/GOAT.app/Contents/MacOS/GOAT", preload: "preload", icons: [], granted: () => false, resolveTarget: (path: string) => path });
  const first = c.showPermissionGuide("old", "accessibility", "local", { isGranted: () => pending });
  assert.deepEqual(await c.showPermissionGuide("new", "accessibility", "local"), { shown: true });
  release(false); assert.deepEqual(await first, { refused: true, reason: "unavailable" }); assert.equal(shows, 1);
});

it("keeps the active guide when a replacement is refused", async () => {
  let closes = 0;
  const deps = { helper: { close() { closes++; }, async show() { return true; } }, platform: "darwin", packaged: false,
    executable: "/Applications/GOAT.app/Contents/MacOS/GOAT", preload: "", icons: [], granted: () => false, targetAvailable: () => true, resolveTarget: (path: string, source: "host" | "local") => source === "local" ? path : null };
  const c = createGuideController(deps);
  const target = { bundlePath: "/Applications/GOAT.app", name: "GOAT" };
  assert.deepEqual(await c.showPermissionGuide("old", "accessibility", "local", { target }), { shown: true });
  const before = closes;
  assert.deepEqual(await c.showPermissionGuide("bad", "accessibility", "host", { target }), { refused: true, reason: "not_authorized" });
  assert.deepEqual(await c.showPermissionGuide("unsupported", "accessibility", "local"), { refused: true, reason: "unsupported" });
  assert.equal(closes, before);
  c.closePermissionGuide("old"); assert.equal(closes, before + 1);
});

it("passes the validated real path to the helper", async () => {
  const root = join(homedir(), ".cache/goat2/scratch/desktop_permguide", `guide-real-${process.pid}`);
  const app = join(root, "GOAT.app"), real = join(app, "Contents/Helpers/Real.app"), alias = join(app, "Contents/Helpers/Alias.app");
  mkdirSync(real, { recursive: true }); symlinkSync(real, alias);
  try {
    let received = "";
    const c = createGuideController({ helper: { close() {}, async show(_p, _pre, _o, _i, _g, target) { received = target?.bundlePath ?? ""; return true; } }, platform: "darwin", packaged: true,
      executable: `${app}/Contents/MacOS/GOAT`, preload: "", icons: [], granted: () => false });
    assert.deepEqual(await c.showPermissionGuide("id", "accessibility", "host", { target: { bundlePath: alias, name: "Helper" } }), { shown: true });
    assert.equal(received, real);
  } finally { rmSync(root, { recursive: true, force: true }); }
});

it("returns unavailable when the target vanishes during validation", async () => {
  const root = join(homedir(), ".cache/goat2/scratch/desktop_permguide", `guide-gone-${process.pid}`);
  const app = join(root, "GOAT.app"), target = join(app, "Contents/Helpers/Helper.app"); mkdirSync(target, { recursive: true });
  try {
    const c = createGuideController({ helper: { close() {}, async show() { statSync(target); return true; } }, platform: "darwin", packaged: true,
      executable: `${app}/Contents/MacOS/GOAT`, preload: "", icons: [], granted: () => false,
      resolveTarget: (path: string) => { rmSync(target, { recursive: true }); return path; } });
    assert.deepEqual(await c.showPermissionGuide("id", "accessibility", "host", { target: { bundlePath: target, name: "Helper" } }), { refused: true, reason: "unavailable" });
  } finally { rmSync(root, { recursive: true, force: true }); }
});

it("returns unavailable when helper.show throws", async () => {
  const c = createGuideController({ helper: { close() {}, async show() { throw new Error("show failed"); } }, platform: "darwin", packaged: true,
    executable: "/Applications/GOAT.app/Contents/MacOS/GOAT", preload: "", icons: [], granted: () => false, resolveTarget: (path: string) => path });
  assert.deepEqual(await c.showPermissionGuide("id", "accessibility", "local"), { refused: true, reason: "unavailable" });
});

it("refuses when deadline passes during grant check", async () => {
  let expired = false, shows = 0;
  const c = createGuideController({ helper: { close() {}, async show() { shows++; return true; } }, platform: "darwin", packaged: true,
    executable: "/Applications/GOAT.app/Contents/MacOS/GOAT", preload: "", icons: [], granted: async () => { expired = true; return false; }, resolveTarget: (path: string) => path });
  assert.deepEqual(await c.showPermissionGuide("id", "accessibility", "local", { expired: () => expired } as never), { refused: true, reason: "expired" });
  assert.equal(shows, 0);
});
