import assert from "node:assert/strict";
import { describe, it } from "node:test";
import { createCuaSafetyBridge } from "./cuaSafetyBridge.ts";
import {
  makeFakePowerMonitor,
  makeFakeGlobalShortcut,
  makeFakePowerGuard,
  makeControllableNdjsonStream,
  flushMicrotasks,
} from "./tests/cuaSafetyBridgeTestkit.ts";

describe("cuaSafetyBridge escape tap", () => {
  // NEW-P1-ESC: a bare global Escape cannot tell the driver's synthesized Esc from a person's, so
  // on macOS it must stay unregistered whenever the helper's own tap (which can) is available,
  // including when the host reports the tap only after a session is already active.
  it("never holds a bare Escape on macOS while the helper's native tap is available, also when it arrives mid-session", async () => {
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
    bridge.start();
    bridge.updateHost({ port: 3873, token: "tok-esc" });
    await flushMicrotasks();
    const active = { active: true, emergencyStopped: false, sessionLocked: false };

    // Active with the helper's tap from the first line: Escape is never registered.
    ndjson.pushState({ ...active, escapeTapAvailable: true });
    await flushMicrotasks();
    assert.equal(guard.activeMode(), "prevent-display-sleep");
    assert.deepEqual(globalShortcut.registerCalls, []);
    assert.equal(bridge.snapshot().escapeCapability.reason, "native_tap");

    // Until the running helper's overlay channel reports its panic-chord tap (an older helper never
    // does, a failed tapCreate reports false), the fallback registers the non-conflicting panic
    // chord (NEVER bare Escape).
    ndjson.pushState({ ...active, escapeTapAvailable: false });
    await flushMicrotasks();
    assert.equal(globalShortcut.isRegistered?.("Escape"), false);
    assert.equal(globalShortcut.isRegistered?.("CommandOrControl+Shift+Escape"), true);

    // The helper tap becomes available while the session stays active: panic chord is released at once.
    ndjson.pushState({ ...active, escapeTapAvailable: true });
    await flushMicrotasks();
    assert.equal(globalShortcut.isRegistered?.("CommandOrControl+Shift+Escape"), false);
    assert.deepEqual(globalShortcut.unregisterCalls, ["CommandOrControl+Shift+Escape"]);
    assert.equal(bridge.snapshot().escapeRegistered, false);
    assert.equal(bridge.snapshot().escapeCapability.nativeTapAvailable, true);

    // Repeated active lines keep it released; the session is still guarded and nothing stopped it.
    ndjson.pushState({ ...active, escapeTapAvailable: true });
    await flushMicrotasks();
    assert.deepEqual(globalShortcut.registerCalls, ["CommandOrControl+Shift+Escape"]);
    assert.equal(guard.activeMode(), "prevent-display-sleep");
    assert.ok(!posts.includes("/lifecycle/cua/emergency-stop"));

    bridge.dispose();
  });
});
