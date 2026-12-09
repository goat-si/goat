import assert from "node:assert/strict";
import { mkdirSync, realpathSync, rmSync, statSync, symlinkSync } from "node:fs";
import { homedir } from "node:os";
import { join } from "node:path";
import { it } from "node:test";
import {
  bundleDisplayName,
  createGuideController,
  isTrustedGuideTarget,
  ownGuideBundle,
  resolveDefaultHelperGuideTarget,
  resolveLocalGuideTarget,
  resolveTrustedGuideTarget,
  sanitizeGuideTargetName,
} from "./guideController.ts";

/**
 * A test folder under ~/.cache/goat2/scratch/<area>, named by its real path. The product resolves bundle paths with
 * realpath, and ~/.cache/goat2 can be a symlink onto another disk (on macmini it is), so expectations are built on
 * the real path too.
 */
function scratchRoot(area: string, name: string): string {
  const base = join(homedir(), ".cache/goat2/scratch", area);
  mkdirSync(base, { recursive: true });
  return join(realpathSync(base), name);
}

it("authorizes only an existing helper within the app, or the app for local requests", () => {
  const root = scratchRoot("desktop_permguide", `guide-test-${process.pid}`);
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

    // Exact managed GOAT 2 helper and adopted GOAT 1 nightly/stable helpers are authorized (non-symlinks only).
    const fakeHome = join(root, "home");
    const fakeData = join(fakeHome, ".goat2-dev");
    const managed = join(fakeData, "computer-use-helper", "GOAT Computer Use.app");
    const goat1Nightly = join(fakeHome, ".goat/desktop-nightly/userdata/computer-use-helper/GOAT Computer Use.app");
    const goat1Stable = join(fakeHome, ".goat/desktop/userdata/computer-use-helper/GOAT Computer Use.app");
    const arbitrary = join(fakeData, "computer-use-helper", "Other.app");
    for (const dir of [managed, goat1Nightly, goat1Stable, arbitrary]) mkdirSync(dir, { recursive: true });
    for (const ok of [managed, goat1Nightly, goat1Stable]) {
      assert.equal(isTrustedGuideTarget(ok, "host", exe, { homeDir: fakeHome, dataDir: fakeData }), true, ok);
    }
    assert.equal(isTrustedGuideTarget(arbitrary, "host", exe, { homeDir: fakeHome, dataDir: fakeData }), false);

    // Symlink planted at a managed/shared helper path is refused.
    const symlinkHome = join(root, "symlink-home");
    const symlinkDir = join(symlinkHome, ".goat/desktop-nightly/userdata/computer-use-helper");
    mkdirSync(symlinkDir, { recursive: true });
    symlinkSync(outside, join(symlinkDir, "GOAT Computer Use.app"));
    assert.equal(
      isTrustedGuideTarget(join(symlinkDir, "GOAT Computer Use.app"), "host", exe, { homeDir: symlinkHome, dataDir: join(symlinkHome, ".goat2-dev") }),
      false,
    );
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
  const root = scratchRoot("desktop_permguide", `guide-helper-${process.pid}`);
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
  const root = scratchRoot("desktop_permguide", `guide-real-${process.pid}`);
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
  const root = scratchRoot("desktop_permguide", `guide-gone-${process.pid}`);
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

it("resolves default helper target in exact precedence order and skips symlinks", () => {
  const root = scratchRoot("desktop_permguide", `guide-precedence-${process.pid}`);
  const app = join(root, "GOAT 2 (Dev).app");
  const exe = join(app, "Contents/MacOS/GOAT 2 (Dev)");
  const fakeHome = join(root, "home");
  const fakeData = join(fakeHome, ".goat2-dev");
  const managed = join(fakeData, "computer-use-helper", "GOAT Computer Use.app");
  const goat1Nightly = join(fakeHome, ".goat/desktop-nightly/userdata/computer-use-helper/GOAT Computer Use.app");
  const goat1Stable = join(fakeHome, ".goat/desktop/userdata/computer-use-helper/GOAT Computer Use.app");
  const bundledHelper = join(app, "Contents/Helpers/GOAT 2 Computer Use (Dev).app");
  const outside = join(root, "Outside.app");
  const opts = { homeDir: fakeHome, dataDir: fakeData };
  mkdirSync(join(app, "Contents/MacOS"), { recursive: true });
  mkdirSync(outside, { recursive: true });
  try {
    // 5. No helper on disk -> returns null (resolveLocalGuideTarget falls back to own app with undefined target).
    assert.equal(resolveDefaultHelperGuideTarget(exe, opts), null);
    assert.deepEqual(resolveLocalGuideTarget(undefined, exe, opts), { ok: true });
    assert.deepEqual(resolveLocalGuideTarget({ bundlePath: app }, exe, opts), {
      ok: true,
      target: { bundlePath: app, name: "GOAT 2 (Dev)" },
    });

    // 4. Bundled helper inside Contents/Helpers/ matching GOAT 2 Computer Use*.app
    mkdirSync(bundledHelper, { recursive: true });
    assert.deepEqual(resolveDefaultHelperGuideTarget(exe, opts), {
      bundlePath: bundledHelper,
      name: "GOAT 2 Computer Use (Dev)",
    });

    // 3. Adopted GOAT 1 stable wins over bundled helper.
    mkdirSync(goat1Stable, { recursive: true });
    assert.deepEqual(resolveDefaultHelperGuideTarget(exe, opts), {
      bundlePath: goat1Stable,
      name: "GOAT Computer Use",
    });

    // 2. Adopted GOAT 1 nightly wins over GOAT 1 stable.
    mkdirSync(goat1Nightly, { recursive: true });
    assert.deepEqual(resolveDefaultHelperGuideTarget(exe, opts), {
      bundlePath: goat1Nightly,
      name: "GOAT Computer Use",
    });

    // 1. Active dataDir managed helper wins over everything.
    mkdirSync(managed, { recursive: true });
    assert.deepEqual(resolveDefaultHelperGuideTarget(exe, opts), {
      bundlePath: managed,
      name: "GOAT Computer Use",
    });
    assert.deepEqual(resolveLocalGuideTarget(undefined, exe, opts), {
      ok: true,
      target: { bundlePath: managed, name: "GOAT Computer Use" },
    });
    assert.deepEqual(resolveLocalGuideTarget(null, exe, opts), {
      ok: true,
      target: { bundlePath: managed, name: "GOAT Computer Use" },
    });
    assert.deepEqual(resolveLocalGuideTarget({ name: "  Custom Helper  " }, exe, opts), {
      ok: true,
      target: { bundlePath: managed, name: "Custom Helper" },
    });

    // Replacing managed helper with a symlink causes precedence to skip it and fall through to GOAT 1 nightly.
    rmSync(managed, { recursive: true, force: true });
    symlinkSync(outside, managed);
    assert.deepEqual(resolveDefaultHelperGuideTarget(exe, opts), {
      bundlePath: goat1Nightly,
      name: "GOAT Computer Use",
    });
  } finally {
    rmSync(root, { recursive: true, force: true });
  }
});

it("hardens local target validation against symlinks, symlinked helper dirs, invalid paths, and bad shapes", () => {
  const root = scratchRoot("desktop_permguide", `guide-harden-${process.pid}`);
  const app = join(root, "GOAT.app");
  const realHelper = join(app, "Contents/Helpers/Real.app");
  const aliasHelper = join(app, "Contents/Helpers/Alias.app");
  const fakeHome = join(root, "home");
  const fakeData = join(fakeHome, ".goat2-dev");
  const realHelperRoot = join(root, "real-helper-root");
  const evilManaged = join(realHelperRoot, "GOAT Computer Use.app");
  const opts = { homeDir: fakeHome, dataDir: fakeData };
  const exe = join(app, "Contents/MacOS/GOAT");
  mkdirSync(realHelper, { recursive: true });
  mkdirSync(evilManaged, { recursive: true });
  mkdirSync(fakeData, { recursive: true });
  symlinkSync(realHelper, aliasHelper);
  // Symlinked computer-use-helper directory pointing to a real directory with GOAT Computer Use.app inside.
  symlinkSync(realHelperRoot, join(fakeData, "computer-use-helper"));
  try {
    // Host allows internal Contents/Helpers symlink (resolved to real path), local rejects all .app symlinks.
    assert.equal(resolveTrustedGuideTarget(aliasHelper, "host", exe, opts), realHelper);
    assert.equal(resolveTrustedGuideTarget(aliasHelper, "local", exe, opts), null);
    assert.deepEqual(resolveLocalGuideTarget({ bundlePath: aliasHelper }, exe, opts), {
      ok: false,
      reason: "not_authorized",
    });

    // Symlinked computer-use-helper directory is rejected for both host and local.
    const throughSymlinkDir = join(fakeData, "computer-use-helper", "GOAT Computer Use.app");
    assert.equal(resolveTrustedGuideTarget(throughSymlinkDir, "host", exe, opts), null);
    assert.equal(resolveTrustedGuideTarget(throughSymlinkDir, "local", exe, opts), null);
    assert.deepEqual(resolveLocalGuideTarget({ bundlePath: throughSymlinkDir }, exe, opts), {
      ok: false,
      reason: "not_authorized",
    });

    // Path shape hardening: relative, too long, control chars, non-.app, untrusted external path.
    for (const badPath of [
      "GOAT.app",
      `/${"a".repeat(4093)}.app`,
      `${realHelper}\u0000`,
      `/tmp/bad\nname.app`,
      `/tmp/bad\u2028name.app`,
      join(app, "Contents/Helpers/NotApp"),
      evilManaged,
    ]) {
      assert.equal(resolveTrustedGuideTarget(badPath, "local", exe, opts), null, badPath);
      assert.deepEqual(resolveLocalGuideTarget({ bundlePath: badPath }, exe, opts), {
        ok: false,
        reason: "not_authorized",
      });
    }

    // Invalid payload shapes fail with invalid_target.
    for (const badPayload of [
      "string",
      123,
      [],
      { bundlePath: realHelper, extra: true },
      { bundlePath: 42 },
      { name: 42 },
    ]) {
      assert.deepEqual(resolveLocalGuideTarget(badPayload, exe, opts), {
        ok: false,
        reason: "invalid_target",
      });
    }

    // Name sanitization and basename derivation.
    assert.equal(bundleDisplayName("/Applications/GOAT 2 (Dev).app"), "GOAT 2 (Dev)");
    assert.equal(bundleDisplayName("/.app"), "GOAT");
    assert.equal(sanitizeGuideTargetName("  GOAT Computer Use  "), "GOAT Computer Use");
    assert.equal(sanitizeGuideTargetName(""), null);
    assert.equal(sanitizeGuideTargetName("   "), null);
    assert.equal(sanitizeGuideTargetName("a".repeat(129)), null);
    assert.equal(sanitizeGuideTargetName("GOAT\nHelper"), null);
    assert.equal(sanitizeGuideTargetName("GOAT\u0000Helper"), null);
    assert.equal(sanitizeGuideTargetName("GOAT\u2028Helper"), null);
    assert.equal(sanitizeGuideTargetName(123), null);

    // Invalid name string falls back to bundleDisplayName when bundlePath is valid.
    assert.deepEqual(resolveLocalGuideTarget({ bundlePath: realHelper, name: "Bad\nName" }, exe, opts), {
      ok: true,
      target: { bundlePath: realHelper, name: "Real" },
    });
    assert.deepEqual(resolveLocalGuideTarget({ bundlePath: realHelper, name: "  Helper  " }, exe, opts), {
      ok: true,
      target: { bundlePath: realHelper, name: "Helper" },
    });
  } finally {
    rmSync(root, { recursive: true, force: true });
  }
});

it("closeLocalPermissionGuide closes local guides and cancels in-flight local opens without closing host guides", async () => {
  const app = "/Applications/GOAT.app";
  const helperTarget = { bundlePath: "/Applications/GOAT.app/Contents/Helpers/Helper.app", name: "Helper" };
  let closes = 0;
  let shows = 0;
  const c = createGuideController({
    helper: {
      close() { closes++; },
      async show() { shows++; return true; },
    },
    platform: "darwin",
    packaged: true,
    executable: `${app}/Contents/MacOS/GOAT`,
    preload: "preload",
    icons: [],
    granted: () => false,
    targetAvailable: () => true,
    resolveTarget: (path: string) => path,
  });

  // No-op when nothing is open.
  c.closeLocalPermissionGuide();
  assert.equal(closes, 0);

  // Active local guide is closed by closeLocalPermissionGuide.
  assert.deepEqual(await c.showPermissionGuide("local-1", "accessibility", "local", { target: helperTarget }), { shown: true });
  const closesBeforeLocalClose = closes;
  c.closeLocalPermissionGuide();
  assert.equal(closes, closesBeforeLocalClose + 1);
  // Second call is a no-op.
  c.closeLocalPermissionGuide();
  assert.equal(closes, closesBeforeLocalClose + 1);

  // Active host guide is NOT closed by closeLocalPermissionGuide.
  assert.deepEqual(await c.showPermissionGuide("host-1", "accessibility", "host", { target: helperTarget }), { shown: true });
  const closesBeforeIgnoredLocalClose = closes;
  c.closeLocalPermissionGuide();
  assert.equal(closes, closesBeforeIgnoredLocalClose);
  // Host's own closePermissionGuide still closes it.
  c.closePermissionGuide("host-1");
  assert.equal(closes, closesBeforeIgnoredLocalClose + 1);

  // Cancels an in-flight local guide open before helper.show is invoked.
  let release!: (granted: boolean) => void;
  const pending = new Promise<boolean>((resolve) => { release = resolve; });
  const showsBefore = shows;
  const inflight = c.showPermissionGuide("local-2", "accessibility", "local", { isGranted: () => pending });
  c.closeLocalPermissionGuide();
  release(false);
  assert.deepEqual(await inflight, { refused: true, reason: "unavailable" });
  assert.equal(shows, showsBefore);
});

it("polls grantedTarget and opts.isGranted for local Settings guides targeting a helper bundle", async () => {
  const root = scratchRoot("w2d", `guide-local-helper-${process.pid}`);
  const app = join(root, "GOAT.app");
  const helperTarget = join(app, "Contents/Helpers/Helper.app");
  mkdirSync(helperTarget, { recursive: true });
  try {
    let helperGranted = true;
    let probe: () => boolean | Promise<boolean> = () => false;
    let shows = 0;
    let ownGrantCalls = 0;
    let onGrantedCalls = 0;
    const probedTargets: Array<{ permission: string; bundlePath: string }> = [];

    const c = createGuideController({
      helper: {
        close() {},
        async show(_p, _pre, _o, _i, check) {
          shows++;
          probe = check;
          return true;
        },
      },
      platform: "darwin",
      packaged: false,
      executable: `${app}/Contents/MacOS/GOAT`,
      preload: "preload",
      icons: [],
      granted: () => {
        ownGrantCalls++;
        return false;
      },
      grantedTarget: (permission, bundlePath) => {
        probedTargets.push({ permission, bundlePath });
        return helperGranted;
      },
    });

    // Already granted helper target returns already_granted without opening the guide.
    assert.deepEqual(
      await c.showPermissionGuide("local-already", "accessibility", "local", {
        target: { bundlePath: helperTarget, name: "Helper" },
        onGranted: () => {
          onGrantedCalls++;
        },
      }),
      { already_granted: true },
    );
    assert.equal(shows, 0);
    assert.equal(ownGrantCalls, 0);
    assert.equal(onGrantedCalls, 1);
    assert.deepEqual(probedTargets, [{ permission: "accessibility", bundlePath: helperTarget }]);

    // Missing helper grant opens the guide and flips false -> true via probe() so MacPermissionHelper auto-closes.
    helperGranted = false;
    assert.deepEqual(
      await c.showPermissionGuide("local-missing", "screen-recording", "local", {
        target: { bundlePath: helperTarget, name: "Helper" },
        onGranted: () => {
          onGrantedCalls++;
        },
      }),
      { shown: true },
    );
    assert.equal(shows, 1);
    assert.equal(await probe(), false);
    assert.equal(onGrantedCalls, 1);

    helperGranted = true;
    assert.equal(await probe(), true);
    assert.equal(onGrantedCalls, 2);

    // Explicit opts.isGranted overrides grantedTarget on local helper guides.
    let explicitGrant = false;
    assert.deepEqual(
      await c.showPermissionGuide("local-override", "accessibility", "local", {
        target: { bundlePath: helperTarget, name: "Helper" },
        isGranted: () => explicitGrant,
      }),
      { shown: true },
    );
    assert.equal(await probe(), false);
    explicitGrant = true;
    assert.equal(await probe(), true);
  } finally {
    rmSync(root, { recursive: true, force: true });
  }
});

it("still opens a local helper guide when grantedTarget throws so unanswered state can be surfaced", async () => {
  const root = scratchRoot("w2d", `guide-unanswered-${process.pid}`);
  const app = join(root, "GOAT.app");
  const helperTarget = join(app, "Contents/Helpers/Helper.app");
  mkdirSync(helperTarget, { recursive: true });
  try {
    let probe: () => boolean | Promise<boolean> = () => false;
    const c = createGuideController({
      helper: {
        close() {},
        async show(_p, _pre, _o, _i, check) {
          probe = check;
          return true;
        },
      },
      platform: "darwin",
      packaged: false,
      executable: `${app}/Contents/MacOS/GOAT`,
      preload: "preload",
      icons: [],
      granted: () => false,
      grantedTarget: async () => {
        throw new Error("helper timed out");
      },
    });

    assert.deepEqual(
      await c.showPermissionGuide("local-err", "accessibility", "local", {
        target: { bundlePath: helperTarget, name: "Helper" },
      }),
      { shown: true },
    );
    await assert.rejects(() => Promise.resolve(probe()), /helper timed out/);

    // Without grantedTarget or opts.isGranted, a local helper guide never polls GOAT's own grants.
    let ownCalls = 0;
    const noTargetProbe = createGuideController({
      helper: {
        close() {},
        async show(_p, _pre, _o, _i, check) {
          probe = check;
          return true;
        },
      },
      platform: "darwin",
      packaged: false,
      executable: `${app}/Contents/MacOS/GOAT`,
      preload: "preload",
      icons: [],
      granted: () => {
        ownCalls++;
        return true;
      },
    });
    assert.deepEqual(
      await noTargetProbe.showPermissionGuide("local-no-probe", "accessibility", "local", {
        target: { bundlePath: helperTarget, name: "Helper" },
      }),
      { shown: true },
    );
    assert.equal(await probe(), false);
    assert.equal(ownCalls, 0);
  } finally {
    rmSync(root, { recursive: true, force: true });
  }
});

it("a data dir that is itself a symlink onto another disk still resolves its managed helper", () => {
  const root = scratchRoot("desktop_permguide", `guide-symlinked-data-${process.pid}`);
  const app = join(root, "GOAT 2 (Dev).app");
  const exe = join(app, "Contents/MacOS/GOAT 2 (Dev)");
  const fakeHome = join(root, "home");
  const elsewhere = join(root, "ssd", "goat2-dev");
  const managedReal = join(elsewhere, "computer-use-helper", "GOAT Computer Use.app");
  mkdirSync(join(app, "Contents/MacOS"), { recursive: true });
  mkdirSync(managedReal, { recursive: true });
  mkdirSync(fakeHome, { recursive: true });
  symlinkSync(elsewhere, join(fakeHome, ".goat2-dev"));
  try {
    const opts = { homeDir: fakeHome, dataDir: join(fakeHome, ".goat2-dev") };
    assert.deepEqual(resolveDefaultHelperGuideTarget(exe, opts), { bundlePath: managedReal, name: "GOAT Computer Use" });
    assert.equal(resolveTrustedGuideTarget(join(fakeHome, ".goat2-dev", "computer-use-helper", "GOAT Computer Use.app"), "host", exe, opts), managedReal);
  } finally {
    rmSync(root, { recursive: true, force: true });
  }
});

it("resolves a self target to the running app even when a Computer Use helper exists", () => {
  const root = scratchRoot("desktop_permguide", `guide-self-${process.pid}`);
  const app = join(root, "GOAT 2 (Dev).app");
  const exe = join(app, "Contents/MacOS/GOAT 2 (Dev)");
  const fakeHome = join(root, "home");
  const fakeData = join(fakeHome, ".goat2-dev");
  const managed = join(fakeData, "computer-use-helper", "GOAT Computer Use.app");
  const opts = { homeDir: fakeHome, dataDir: fakeData };
  mkdirSync(join(app, "Contents/MacOS"), { recursive: true });
  mkdirSync(managed, { recursive: true });
  try {
    // Without a target the helper wins (Computer Use callers); SnapShot asks for the app itself.
    const fallback = resolveLocalGuideTarget(undefined, exe, opts);
    assert.equal(fallback.ok ? fallback.target?.bundlePath : null, managed);
    assert.deepEqual(resolveLocalGuideTarget({ self: true }, exe, opts), {
      ok: true,
      target: { bundlePath: app, name: "GOAT 2 (Dev)" },
    });
    assert.deepEqual(resolveLocalGuideTarget({ self: true, name: "  GOAT 2  " }, exe, opts), {
      ok: true,
      target: { bundlePath: app, name: "GOAT 2" },
    });
    assert.deepEqual(resolveLocalGuideTarget({ self: true, bundlePath: managed }, exe, opts), { ok: false, reason: "invalid_target" });
    assert.deepEqual(resolveLocalGuideTarget({ self: false }, exe, opts), { ok: false, reason: "invalid_target" });
    // An unbundled dev run has no own bundle: no target, so the guide controller keeps its own-app default.
    assert.deepEqual(resolveLocalGuideTarget({ self: true }, "/usr/local/bin/electron", opts), { ok: true });
  } finally {
    rmSync(root, { recursive: true, force: true });
  }
});

it("trusts managed helper inside ~/.goat2-release for stable release channel", () => {
  const root = scratchRoot("desktop_permguide", `guide-release-channel-${process.pid}`);
  const app = join(root, "GOAT.app");
  const exe = join(app, "Contents/MacOS/GOAT");
  const fakeHome = join(root, "home");
  const releaseHelper = join(fakeHome, ".goat2-release", "computer-use-helper", "GOAT Computer Use.app");
  mkdirSync(join(app, "Contents/MacOS"), { recursive: true });
  mkdirSync(releaseHelper, { recursive: true });
  try {
    const opts = { homeDir: fakeHome, dataDir: join(fakeHome, ".goat2-dev") };
    assert.equal(resolveTrustedGuideTarget(releaseHelper, "host", exe, opts), realpathSync(releaseHelper));
  } finally {
    rmSync(root, { recursive: true, force: true });
  }
});
