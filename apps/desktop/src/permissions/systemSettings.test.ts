import assert from "node:assert/strict";
import { it } from "node:test";
import type { MacPermissionTarget } from "./MacPermissionHelper.ts";
import {
  closePermissionGuideIpc,
  macosControlPaneInfo,
  macosControlPaneKind,
  openPermissionGuide,
  openSystemSettings,
  systemSettingsUrl,
  SYSTEM_SETTINGS_URLS,
} from "./systemSettings.ts";

it("maps only named system panes", () => {
  for (const [pane, url] of Object.entries(SYSTEM_SETTINGS_URLS)) assert.equal(systemSettingsUrl(pane), url);
  for (const pane of ["__proto__", "toString", "unknown", SYSTEM_SETTINGS_URLS.accessibility, null]) assert.equal(systemSettingsUrl(pane), null);
});

// macOS 27.0–27.2 renamed Accessibility to Device Control and Data Access; macOS 27.3+ moved
// app-control grants to System & App Protection Override (manual + add).
it("maps macOS <27, 27.0-27.2, and 27.3+ control pane guidance and URLs", async () => {
  const root = "x-apple.systempreferences:com.apple.preference.security";
  for (const v of [undefined, null, "", "26.4", "garbage"]) {
    assert.equal(macosControlPaneKind(v), "accessibility", String(v));
    assert.deepEqual(macosControlPaneInfo(v), {
      kind: "accessibility",
      settingsPaneName: "Accessibility",
      url: SYSTEM_SETTINGS_URLS.accessibility,
      requiresManualAdd: false,
    });
    assert.equal(systemSettingsUrl("accessibility", v), SYSTEM_SETTINGS_URLS.accessibility, String(v));
  }
  for (const v of ["27.0", "27.1", "27.2.1"]) {
    assert.equal(macosControlPaneKind(v), "device-control-and-data-access", v);
    assert.deepEqual(macosControlPaneInfo(v), {
      kind: "device-control-and-data-access",
      settingsPaneName: "Device Control and Data Access",
      url: SYSTEM_SETTINGS_URLS.accessibility,
      requiresManualAdd: false,
    });
    assert.equal(systemSettingsUrl("accessibility", v), SYSTEM_SETTINGS_URLS.accessibility, v);
  }
  for (const v of ["27.3", "27.3.1", "28.0"]) {
    assert.equal(macosControlPaneKind(v), "system-and-app-protection", v);
    assert.deepEqual(macosControlPaneInfo(v), {
      kind: "system-and-app-protection",
      settingsPaneName: "System & App Protection Override",
      url: root,
      requiresManualAdd: true,
    });
    assert.equal(systemSettingsUrl("accessibility", v), root, v);
  }
  assert.equal(systemSettingsUrl("screen-recording", "27.3"), SYSTEM_SETTINGS_URLS["screen-recording"]);
  const opened: string[] = [];
  const deps = { trustedInvoke: () => true, platform: "darwin", macosVersion: "27.3", openExternal: async (url: string) => { opened.push(url); } };
  assert.equal(await openSystemSettings({}, "accessibility", deps), true);
  assert.deepEqual(opened, [root]);
});

it("only opens an allowed pane for a trusted main frame on macOS", async () => {
  const opened: string[] = [];
  const deps = { trustedInvoke: (event: { trusted: boolean; guest: boolean }) => event.trusted && !event.guest, platform: "darwin", openExternal: async (url: string) => { opened.push(url); } };
  assert.equal(await openSystemSettings({ trusted: false, guest: false }, "accessibility", deps), false);
  assert.equal(await openSystemSettings({ trusted: true, guest: true }, "accessibility", deps), false);
  assert.equal(await openSystemSettings({ trusted: true, guest: false }, "accessibility", { ...deps, platform: "linux" }), false);
  assert.equal(await openSystemSettings({ trusted: true, guest: false }, "unknown", deps), false);
  assert.deepEqual(opened, []);
  assert.equal(await openSystemSettings({ trusted: true, guest: false }, "accessibility", deps), true);
  assert.deepEqual(opened, [SYSTEM_SETTINGS_URLS.accessibility]);
});

// Shows the floating permission guide only after opening Accessibility or Screen Recording.
it("shows the guide only after opening either supported pane", async () => {
  const calls: string[] = [];
  const deps = { trustedInvoke: () => true, platform: "darwin", openExternal: async () => {}, showGuide: async (pane: "accessibility" | "screen-recording") => { calls.push(pane); } };
  for (const pane of ["accessibility", "screen-recording", "microphone", "unknown"]) await openSystemSettings({}, pane, deps);
  assert.deepEqual(calls, ["accessibility", "screen-recording"]);
});

it("guide IPC allows only the two panes from a trusted macOS frame", async () => {
  const calls: string[] = [];
  const deps = { trustedInvoke: (event: { trusted: boolean }) => event.trusted, platform: "darwin", openExternal: async (url: string) => { calls.push(url); }, showGuide: async (pane: "accessibility" | "screen-recording") => { calls.push(pane); } };
  assert.equal(await openPermissionGuide({ trusted: false }, "accessibility", deps), false);
  assert.equal(await openPermissionGuide({ trusted: true }, "microphone", deps), false);
  assert.equal(await openPermissionGuide({ trusted: true }, "accessibility", { ...deps, platform: "linux" }), false);
  assert.deepEqual(calls, []);
  assert.equal(await openPermissionGuide({ trusted: true }, "screen-recording", deps), true);
  assert.deepEqual(calls, [SYSTEM_SETTINGS_URLS["screen-recording"], "screen-recording"]);
});

it("passes validated helper targets, falls back when target is omitted, and fails closed on untrusted or invalid targets", async () => {
  const helperTarget: MacPermissionTarget = {
    bundlePath: "/Users/test/.goat2-dev/computer-use-helper/GOAT Computer Use.app",
    name: "GOAT Computer Use",
  };
  const opened: string[] = [];
  const guides: Array<{ pane: string; target: MacPermissionTarget | undefined }> = [];
  const deps = {
    trustedInvoke: () => true,
    platform: "darwin",
    openExternal: async (url: string) => { opened.push(url); },
    showGuide: async (pane: "accessibility" | "screen-recording", target?: MacPermissionTarget) => {
      guides.push({ pane, target });
    },
    resolveTarget: (raw: unknown) => {
      if (raw === undefined) return { ok: true as const, target: helperTarget };
      if (typeof raw === "object" && raw !== null && (raw as { bundlePath?: unknown }).bundlePath === helperTarget.bundlePath) {
        return { ok: true as const, target: helperTarget };
      }
      return { ok: false as const };
    },
  };

  // Explicit valid helper target reaches openExternal and showGuide.
  assert.equal(await openPermissionGuide({}, "accessibility", deps, { bundlePath: helperTarget.bundlePath, name: helperTarget.name }), true);
  assert.deepEqual(opened, [SYSTEM_SETTINGS_URLS.accessibility]);
  assert.deepEqual(guides, [{ pane: "accessibility", target: helperTarget }]);

  // Omitted target resolves through resolveTarget fallback.
  assert.equal(await openSystemSettings({}, "screen-recording", deps), true);
  assert.deepEqual(opened, [SYSTEM_SETTINGS_URLS.accessibility, SYSTEM_SETTINGS_URLS["screen-recording"]]);
  assert.deepEqual(guides, [
    { pane: "accessibility", target: helperTarget },
    { pane: "screen-recording", target: helperTarget },
  ]);

  // Untrusted/invalid target fails closed before opening System Settings or showing guide.
  assert.equal(await openPermissionGuide({}, "accessibility", deps, { bundlePath: "/tmp/Evil.app" }), false);
  assert.equal(await openSystemSettings({}, "screen-recording", deps, "not-an-object"), false);
  // Non-guide panes reject any target argument.
  assert.equal(await openSystemSettings({}, "microphone", deps, { bundlePath: helperTarget.bundlePath }), false);
  // Missing resolveTarget fails closed if a target argument is supplied.
  assert.equal(
    await openPermissionGuide(
      {},
      "accessibility",
      { trustedInvoke: () => true, platform: "darwin", openExternal: deps.openExternal, showGuide: deps.showGuide },
      { bundlePath: helperTarget.bundlePath },
    ),
    false,
  );
  assert.equal(opened.length, 2);
  assert.equal(guides.length, 2);
});

it("closePermissionGuideIpc checks trusted invoke and darwin platform", () => {
  let closed = 0;
  const closeGuide = () => { closed++; };
  assert.equal(closePermissionGuideIpc({ trusted: false }, { trustedInvoke: (e) => e.trusted, platform: "darwin", closeGuide }), false);
  assert.equal(closePermissionGuideIpc({ trusted: true }, { trustedInvoke: (e) => e.trusted, platform: "linux", closeGuide }), false);
  assert.equal(closed, 0);
  assert.equal(closePermissionGuideIpc({ trusted: true }, { trustedInvoke: (e) => e.trusted, platform: "darwin", closeGuide }), true);
  assert.equal(closed, 1);
});
