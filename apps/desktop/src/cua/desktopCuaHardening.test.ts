import assert from "node:assert/strict";
import { describe, it } from "node:test";
import { classifyHelperGrantRead, detectLinuxDisplayServer } from "./helperReadiness.ts";
import { createCuaSafetyBridge } from "./cuaSafetyBridge.ts";
import {
  makeFakePowerMonitor, makeFakeGlobalShortcut, makeFakePowerGuard, makeControllableNdjsonStream, flushMicrotasks,
} from "./tests/cuaSafetyBridgeTestkit.ts";

describe("Desktop CUA Linux unavailability & display detection (Workstream 3c)", () => {
  it("recognizes TTY Wayland compositor sockets instead of misclassifying as headless", () => {
    assert.equal(detectLinuxDisplayServer({ XDG_SESSION_TYPE: "tty", SWAYSOCK: "/run/user/1000/sway-ipc.sock" }), "wayland");
    assert.equal(detectLinuxDisplayServer({ XDG_SESSION_TYPE: "tty", HYPRLAND_INSTANCE_SIGNATURE: "sig1" }), "wayland");
    assert.equal(detectLinuxDisplayServer({ XDG_SESSION_TYPE: "tty", NIRI_SOCKET: "/run/user/1000/niri.sock" }), "wayland");
    assert.equal(detectLinuxDisplayServer({ XDG_SESSION_TYPE: "tty" }), "headless");
  });
  it("preserves Linux unavailability reasons end-to-end instead of returning false ready or generic copy", () => {
    for (const [statusCode, diagnosticReason] of [
      ["no_display", "Neither WAYLAND_DISPLAY nor DISPLAY is set"],
      ["dbus_session_unavailable", "DBUS_SESSION_BUS_ADDRESS socket missing"],
      ["xdg_runtime_dir_invalid", "XDG_RUNTIME_DIR mode is 0755 instead of 0700"],
      ["wayland_session_unsupported", "GNOME 50 Wayland compositor unsupported"],
      ["wayland_backend_disabled", "Wayland backend disabled by policy"],
      ["display_unavailable", "X11 listener socket /tmp/.X11-unix/X0 unreachable"],
    ] as const) {
      const classified = classifyHelperGrantRead({
        platform: "linux", displayServer: "wayland", statusCode, diagnosticReason,
        accessibility: false, screenRecording: false,
      });
      assert.equal(classified.kind, "display_unavailable", statusCode);
      assert.equal(classified.summary, diagnosticReason, statusCode);
    }
  });
});

describe("cuaSafetyBridge escape tap", () => {
  // A bare Escape cannot distinguish synthesized keys from human input.
  it("never holds a bare Escape on macOS while the helper's native tap is available, also when it arrives mid-session", async (t) => {
    const globalShortcut = makeFakeGlobalShortcut();
    const { guard } = makeFakePowerGuard();
    const ndjson = makeControllableNdjsonStream();
    const posts: string[] = [];
    const bridge = createCuaSafetyBridge({
      powerMonitor: makeFakePowerMonitor(),
      globalShortcut,
      powerGuard: guard,
      platform: "darwin",
      fetch: async (input) => {
        const url = new URL(typeof input === "string" ? input : input.toString());
        if (url.pathname === "/lifecycle/cua/events") return new Response(ndjson.stream, { status: 200 });
        posts.push(url.pathname);
        return new Response(JSON.stringify({ ok: true }), { status: 200 });
      },
    });
    t.after(() => bridge.dispose());
    bridge.start();
    bridge.updateHost({ port: 3873, token: "tok-esc" });
    await flushMicrotasks();
    const chord = "CommandOrControl+Shift+Escape";
    const update = async (escapeTapAvailable: boolean) => {
      ndjson.pushState({ active: true, emergencyStopped: false, sessionLocked: false, escapeTapAvailable });
      await flushMicrotasks();
      assert.equal(guard.activeMode(), "prevent-display-sleep");
      assert.equal(globalShortcut.isRegistered?.("Escape"), false);
      assert.equal(globalShortcut.isRegistered?.(chord), !escapeTapAvailable);
    };

    await update(true);
    assert.deepEqual(globalShortcut.registerCalls, []);
    assert.equal(bridge.snapshot().escapeCapability.reason, "native_tap");
    await update(false);
    await update(true);
    assert.deepEqual(globalShortcut.unregisterCalls, [chord]);
    assert.equal(bridge.snapshot().escapeRegistered, false);
    assert.equal(bridge.snapshot().escapeCapability.nativeTapAvailable, true);
    await update(true);
    assert.deepEqual(globalShortcut.registerCalls, [chord]);
    assert.ok(!posts.includes("/lifecycle/cua/emergency-stop"));
  });
});
