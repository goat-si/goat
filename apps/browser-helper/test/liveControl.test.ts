import { describe, expect, it } from "vitest";
import { createManager } from "./fakeBrowserFixture.ts";

describe("browser-helper human live-view takeover and input", () => {
  it("enforces takeover lease, blocks agent ops while controlled, probes editable, blocks dangerous keys, and releases held input", async () => {
    const { manager, harness } = createManager();
    const opened = await manager.handleTabRequest({
      id: "lc-open-1",
      threadKey: "env:t1",
      request: { op: "open", url: "https://app.example/dashboard" },
    });
    const ref = opened.outcome.kind === "ok" ? opened.outcome.tabRef : undefined;
    const page = harness.pages[0];
    expect(ref).toBeDefined();
    expect(page).toBeDefined();
    if (!ref || !page) return;

    // 1. human_input before takeover refuses not_in_control.
    const beforeTake = await manager.handleTabRequest({
      id: "lc-in-before",
      threadKey: "env:t1",
      request: { op: "human_input", tabRef: ref, event: { type: "text", text: "hello" } },
    });
    expect(beforeTake.outcome).toEqual({ kind: "refused", reason: "not_in_control" });

    // 2. human_take_control acquires takeover and blocks agent ops with user_in_control.
    const taken = await manager.handleTabRequest({
      id: "lc-take",
      threadKey: "env:t1",
      request: { op: "human_take_control", tabRef: ref },
    });
    expect(taken.outcome).toEqual({ kind: "ok", value: { viewportWidth: 1440, viewportHeight: 900 } });

    const blockedAgentClick = await manager.handleTabRequest({
      id: "lc-agent-blocked",
      threadKey: "env:t1",
      request: { op: "click", tabRef: ref, target: { kind: "point", x: 10, y: 10 } },
    });
    expect(blockedAgentClick.outcome).toEqual({ kind: "refused", reason: "user_in_control" });

    // live_frame without allowHumanOwner is blocked, with allowHumanOwner succeeds.
    page.liveFrameHook = async () => ({ jpeg: Buffer.from([0xff, 0xd8, 0xff, 0xd9]), width: 720, height: 450 });
    const lfBlocked = await manager.handleTabRequest({
      id: "lc-lf-no",
      threadKey: "env:t1",
      request: { op: "live_frame", tabRef: ref, allowHumanOwner: false },
    });
    expect(lfBlocked.outcome).toEqual({ kind: "refused", reason: "user_in_control" });
    const lfAllowed = await manager.handleTabRequest({
      id: "lc-lf-yes",
      threadKey: "env:t1",
      request: { op: "live_frame", tabRef: ref, allowHumanOwner: true },
    });
    expect(lfAllowed.outcome.kind).toBe("ok");

    // 3. Probe editable, dangerous key rejection, held key/mouse + CJK text insert.
    page.probeEditableHook = (x, y) => x === 120 && y === 240;
    const probeYes = await manager.handleTabRequest({
      id: "lc-probe-1",
      threadKey: "env:t1",
      request: { op: "human_input", tabRef: ref, event: { type: "probe", x: 120, y: 240 } },
    });
    expect(probeYes.outcome).toEqual({ kind: "ok", value: { editable: true } });

    const badShortcut = await manager.handleTabRequest({
      id: "lc-bad-key",
      threadKey: "env:t1",
      request: { op: "human_input", tabRef: ref, event: { type: "key", action: "down", key: "q", code: "KeyQ", modifiers: 4 } },
    });
    expect(badShortcut.outcome).toEqual({ kind: "refused", reason: "params_not_allowed" });

    await manager.handleTabRequest({
      id: "lc-mouse-down",
      threadKey: "env:t1",
      request: {
        op: "human_input",
        tabRef: ref,
        event: { type: "mouse", action: "down", x: 80, y: 90, button: "left", buttons: 1, clickCount: 1, modifiers: 0 },
      },
    });
    await manager.handleTabRequest({
      id: "lc-key-down",
      threadKey: "env:t1",
      request: {
        op: "human_input",
        tabRef: ref,
        event: { type: "key", action: "down", key: "Meta", code: "MetaLeft", keyCode: 91, modifiers: 4 },
      },
    });
    await manager.handleTabRequest({
      id: "lc-text",
      threadKey: "env:t1",
      request: { op: "human_input", tabRef: ref, event: { type: "text", text: "한글입력" } },
    });
    expect(page.cdpCalls.some((c) => c.method === "Input.insertText" && c.params?.["text"] === "한글입력")).toBe(true);

    // 4. human_release_control releases held MetaLeft & left mouse button and restores agent access.
    page.cdpCalls.length = 0;
    const released = await manager.handleTabRequest({
      id: "lc-release",
      threadKey: "env:t1",
      request: { op: "human_release_control", tabRef: ref },
    });
    expect(released.outcome.kind).toBe("ok");
    expect(
      page.cdpCalls.some((c) => c.method === "Input.dispatchKeyEvent" && c.params?.["type"] === "keyUp" && c.params?.["code"] === "MetaLeft"),
    ).toBe(true);
    expect(
      page.cdpCalls.some((c) => c.method === "Input.dispatchMouseEvent" && c.params?.["type"] === "mouseReleased" && c.params?.["button"] === "left"),
    ).toBe(true);

    const afterRelease = await manager.handleTabRequest({
      id: "lc-in-after",
      threadKey: "env:t1",
      request: { op: "human_input", tabRef: ref, event: { type: "text", text: "no" } },
    });
    expect(afterRelease.outcome).toEqual({ kind: "refused", reason: "not_in_control" });

    await manager.shutdown();
  });
});
