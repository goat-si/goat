import { describe, expect, it } from "vitest";
import { HostClient } from "./client.ts";
import { memoryStorage } from "./outbox.ts";
import type { ConnectionState, Transport } from "./transport.ts";
import type { ClientFrame, HostFrame } from "./wire.ts";
import { noteBrowserOwner, notePersonInput, reloadPersonHoldsForTests, usePersonHeldBrowserTabs } from "../v1/seam/goat2/browser/personHold.ts";
import {
  extractBrowserTabIdFromCursorTargetId,
  extractRuntimeTabId,
  isBrowserTabCursorTargetId,
  isDesktopComputerUseCursor,
  selectPrimaryDesktopAgentCursor,
} from "./agentCursor.ts";

class ScriptedTransport implements Transport {
  state: ConnectionState = "connecting";
  sent: ClientFrame[] = [];
  private stateListeners: Array<(s: ConnectionState) => void> = [];
  private frameListeners: Array<(f: HostFrame) => void> = [];
  onState(cb: (s: ConnectionState) => void) {
    this.stateListeners.push(cb);
    return () => {
      this.stateListeners = this.stateListeners.filter((x) => x !== cb);
    };
  }
  onFrame(cb: (f: HostFrame) => void) {
    this.frameListeners.push(cb);
    return () => {
      this.frameListeners = this.frameListeners.filter((x) => x !== cb);
    };
  }
  send(f: ClientFrame) {
    this.sent.push(f);
  }
  close() {
    this.state = "closed";
    for (const cb of [...this.stateListeners]) cb("closed");
  }
  open() {
    this.state = "open";
    for (const cb of [...this.stateListeners]) cb("open");
  }
  emit(f: HostFrame) {
    for (const cb of [...this.frameListeners]) cb(f);
  }
}

describe("HostClient multi-target agent_cursor tracking & desktop cursor selection", () => {
  it("classifies browser tab vs desktop CUA cursor targets and prioritizes active desktop phases", () => {
    const runtimeTuple = JSON.stringify(["goat2-local", "thread-1", null, "12345678-1234-1234-1234-123456789abc"]);
    const runtimeWithEpoch = JSON.stringify(["tab", "thread-1", "epoch-7", "tab-42"]);
    expect(extractRuntimeTabId(runtimeTuple)).toBe("12345678-1234-1234-1234-123456789abc");
    expect(extractRuntimeTabId(runtimeWithEpoch)).toBe("tab-42");
    expect(extractRuntimeTabId('["only","three",null]')).toBeNull();
    expect(extractRuntimeTabId('["env","thread",123,"tab"]')).toBeNull();
    expect(extractRuntimeTabId('["env","thread",null,""]')).toBeNull();
    expect(extractRuntimeTabId("[not-json")).toBeNull();

    expect(extractBrowserTabIdFromCursorTargetId(runtimeTuple)).toBe("12345678-1234-1234-1234-123456789abc");
    expect(extractBrowserTabIdFromCursorTargetId("tab:tab-9")).toBe("tab-9");
    expect(extractBrowserTabIdFromCursorTargetId("12345678-1234-1234-1234-123456789abc")).toBe(
      "12345678-1234-1234-1234-123456789abc",
    );
    expect(extractBrowserTabIdFromCursorTargetId("desktop:Notes")).toBeNull();

    expect(isBrowserTabCursorTargetId(runtimeTuple)).toBe(true);
    expect(isBrowserTabCursorTargetId(runtimeWithEpoch)).toBe(true);
    expect(isBrowserTabCursorTargetId("tab:1")).toBe(true);
    expect(isBrowserTabCursorTargetId("browser:main")).toBe(true);
    expect(isBrowserTabCursorTargetId("webview:2")).toBe(true);
    expect(isBrowserTabCursorTargetId("desktop:Notes")).toBe(false);

    const mkSnap = (
      targetId: string,
      phase: "moving" | "acting" | "thinking" | "resting" | "yielded" | "hidden" | "screen_locked" | "private_paused",
      extra: { needsYou?: boolean } = {},
    ) => ({
      identity: {
        environmentId: "local",
        runId: "r1",
        turnId: "u1",
        targetId,
        generation: 1,
        sequence: 1,
      },
      phase,
      ...extra,
    });

    expect(isDesktopComputerUseCursor(mkSnap(runtimeTuple, "acting"))).toBe(false);
    expect(isDesktopComputerUseCursor(mkSnap(runtimeWithEpoch, "moving"))).toBe(false);
    expect(isDesktopComputerUseCursor(mkSnap("tab:1", "moving"))).toBe(false);
    expect(isDesktopComputerUseCursor(mkSnap("desktop:Notes", "resting"))).toBe(false);
    expect(isDesktopComputerUseCursor(mkSnap("desktop:Notes", "hidden"))).toBe(false);
    expect(isDesktopComputerUseCursor(mkSnap("desktop:Notes", "acting"))).toBe(true);

    const yielded = mkSnap("desktop:Safari", "yielded");
    const locked = mkSnap("desktop:Mail", "screen_locked");
    const acting = mkSnap("desktop:Notes", "acting");
    const needsYou = mkSnap("desktop:Calendar", "yielded", { needsYou: true });
    const browser = mkSnap("tab:1", "moving");
    const runtimeBrowser = mkSnap(runtimeTuple, "acting");

    expect(selectPrimaryDesktopAgentCursor([runtimeBrowser])).toBeNull();
    expect(selectPrimaryDesktopAgentCursor([runtimeBrowser, browser, yielded])?.identity.targetId).toBe("desktop:Safari");
    expect(selectPrimaryDesktopAgentCursor([yielded, locked])?.identity.targetId).toBe("desktop:Mail");
    expect(selectPrimaryDesktopAgentCursor([locked, acting, yielded])?.identity.targetId).toBe("desktop:Notes");
    expect(selectPrimaryDesktopAgentCursor([acting, needsYou])?.identity.targetId).toBe("desktop:Calendar");
  });

  it("parses managed popup runtime tab ids (<4-tuple>:popup:<n>) as browser cursors, never desktop cursors", () => {
    const popupRuntimeTuple = `${JSON.stringify(["goat2-local", "thread-1", null, "12345678-1234-1234-1234-123456789abc"])}:popup:1`;
    const popupWithEpoch = `${JSON.stringify(["goat2-local", "thread-1", "epoch-4", "tab-42"])}:popup:12`;
    expect(extractRuntimeTabId(popupRuntimeTuple)).toBe("12345678-1234-1234-1234-123456789abc:popup:1");
    expect(extractRuntimeTabId(popupWithEpoch)).toBe("tab-42:popup:12");
    expect(extractBrowserTabIdFromCursorTargetId(popupRuntimeTuple)).toBe("12345678-1234-1234-1234-123456789abc:popup:1");
    expect(isBrowserTabCursorTargetId(popupRuntimeTuple)).toBe(true);
    expect(isBrowserTabCursorTargetId(popupWithEpoch)).toBe(true);
    expect(
      isDesktopComputerUseCursor({
        identity: { targetId: popupRuntimeTuple },
        phase: "acting",
      }),
    ).toBe(false);

    // Reject malformed popup suffixes.
    const baseTuple = JSON.stringify(["goat2-local", "thread-1", null, "uuid-1"]);
    expect(extractRuntimeTabId(`${baseTuple}:popup:`)).toBeNull();
    expect(extractRuntimeTabId(`${baseTuple}:popup:abc`)).toBeNull();
    expect(extractRuntimeTabId(`${baseTuple}:popup:1:extra`)).toBeNull();
    expect(extractRuntimeTabId(`${baseTuple}:other:1`)).toBeNull();
    const nestedPopupTuple = JSON.stringify(["goat2-local", "thread-1", null, "uuid-1:popup:1"]);
    expect(extractRuntimeTabId(`${nestedPopupTuple}:popup:2`)).toBeNull();
  });

  it("tracks multiple agent_cursor targets per thread so browser cursor frames never overwrite or clear active desktop CUA cursors", () => {
    const t = new ScriptedTransport();
    const client = new HostClient(t, { outbox: memoryStorage(), cache: null, demo: null });
    t.open();
    const unwatch = client.watchThread("t-multi");
    const sub = t.sent.findLast((f) => f.type === "subscribe_thread" && f.threadId === "t-multi");
    if (!sub || sub.type !== "subscribe_thread") throw new Error("missing sub");

    const mk = (
      targetId: string,
      phase: "moving" | "acting" | "thinking" | "resting" | "yielded" | "hidden" | "screen_locked" | "private_paused",
      seq: number,
      extra: { needsYou?: boolean; label?: string } = {},
    ): HostFrame => ({
      type: "agent_cursor",
      subId: sub.subId,
      threadId: "t-multi",
      snapshot: {
        identity: {
          environmentId: "local",
          runId: "r1",
          turnId: "u1",
          targetId,
          generation: 1,
          sequence: seq,
        },
        phase,
        point: { fx: 0.5, fy: 0.5 },
        label: extra.label ?? "Scout",
        ...(extra.needsYou !== undefined ? { needsYou: extra.needsYou } : {}),
      },
    });

    const receivedEvents: Array<{ targetId: string; phase: string; seq: number }> = [];
    const offOverlay = client.subscribeAgentCursor((ev) => {
      receivedEvents.push({
        targetId: ev.snapshot.identity.targetId,
        phase: ev.snapshot.phase,
        seq: ev.snapshot.identity.sequence,
      });
    });

    // 1. Desktop CUA cursor starts acting on Notes.
    t.emit(mk("desktop:Notes", "acting", 1));
    expect(client.getThreadDesktopAgentCursor("t-multi")?.identity.targetId).toBe("desktop:Notes");
    expect(client.getThreadDesktopAgentCursor("t-multi")?.phase).toBe("acting");
    expect(client.getThreadAgentCursor("t-multi")?.identity.targetId).toBe("desktop:Notes");

    // 2. Interleaved browser cursor frames (moving, acting, then hidden) must NOT overwrite or clear desktop:Notes.
    t.emit(mk("tab:1", "moving", 2));
    t.emit(mk("tab:1", "acting", 3));
    expect(client.getThreadAgentCursor("t-multi", "tab:1")?.phase).toBe("acting");
    expect(client.getThreadAgentCursor("t-multi", "desktop:Notes")?.phase).toBe("acting");
    expect(client.getThreadDesktopAgentCursor("t-multi")?.identity.targetId).toBe("desktop:Notes");
    expect(client.getThreadAgentCursor("t-multi")?.identity.targetId).toBe("desktop:Notes");
    expect(client.getThreadAgentCursors("t-multi").map((c) => c.identity.targetId)).toEqual([
      "desktop:Notes",
      "tab:1",
    ]);

    t.emit(mk("tab:1", "hidden", 4));
    expect(client.getThreadAgentCursor("t-multi", "tab:1")).toBeNull();
    expect(client.getThreadDesktopAgentCursor("t-multi")?.identity.targetId).toBe("desktop:Notes");
    expect(client.getThreadAgentCursor("t-multi")?.identity.targetId).toBe("desktop:Notes");

    // Browser overlay subscriber received every browser frame in order.
    expect(receivedEvents.filter((e) => e.targetId === "tab:1")).toEqual([
      { targetId: "tab:1", phase: "moving", seq: 2 },
      { targetId: "tab:1", phase: "acting", seq: 3 },
      { targetId: "tab:1", phase: "hidden", seq: 4 },
    ]);

    // 3. Second desktop target + active browser target: hiding desktop:Notes keeps desktop:Safari and tab:1 intact.
    t.emit(mk("tab:1", "moving", 5));
    t.emit(mk("desktop:Safari", "yielded", 6));
    expect(client.getThreadDesktopAgentCursor("t-multi")?.identity.targetId).toBe("desktop:Notes");

    t.emit(mk("desktop:Mail", "screen_locked", 7));
    expect(client.getThreadDesktopAgentCursor("t-multi")?.identity.targetId).toBe("desktop:Notes");
    t.emit(mk("desktop:Safari", "yielded", 8, { needsYou: true }));
    expect(client.getThreadDesktopAgentCursor("t-multi")?.identity.targetId).toBe("desktop:Safari");

    // Hide desktop:Notes and desktop:Mail -> desktop:Safari and tab:1 remain.
    t.emit(mk("desktop:Notes", "hidden", 9));
    t.emit(mk("desktop:Mail", "hidden", 10));
    expect(client.getThreadAgentCursor("t-multi", "desktop:Notes")).toBeNull();
    expect(client.getThreadDesktopAgentCursor("t-multi")?.identity.targetId).toBe("desktop:Safari");
    expect(client.getThreadAgentCursor("t-multi", "tab:1")?.phase).toBe("moving");

    // Hide desktop:Safari -> desktop cursor becomes null, while browser cursor tab:1 stays active and is returned by fallback getThreadAgentCursor.
    t.emit(mk("desktop:Safari", "hidden", 11));
    expect(client.getThreadDesktopAgentCursor("t-multi")).toBeNull();
    expect(client.getThreadAgentCursor("t-multi", "tab:1")?.phase).toBe("moving");
    expect(client.getThreadAgentCursor("t-multi")?.identity.targetId).toBe("tab:1");

    offOverlay();
    unwatch();
  });
});

it("accepts owners only for the current local subscription, orders them, and clears on disconnect", () => {
    const t = new ScriptedTransport(); const client = new HostClient(t, { outbox: memoryStorage(), cache: null, demo: null }); t.open();
    const unwatch = client.watchThread("t-c");
    const sub = t.sent.findLast((f) => f.type === "subscribe_thread" && f.threadId === "t-c");
    if (!sub || sub.type !== "subscribe_thread") throw new Error("missing subscription");
    const events: string[] = [];
    const off = client.subscribeBrowserOwners((event) => events.push(event.type === "browser_tab_owner" ? event.owner : event.type));
    const frame = (sequence: number, owner: string): Extract<HostFrame, { type: "browser_tab_owner" }> => ({ type: "browser_tab_owner", subId: sub.subId, threadId: "t-c", tabId: "tab", generation: 1, sequence, owner });
    t.emit(frame(2, "person"));
    t.emit(frame(1, "agent"));
    t.emit({ ...frame(3, "agent"), subId: "retired" });
    t.emit({ ...frame(4, "agent"), machine: { nodeId: "other", name: "Other" } });
    expect(events).toEqual(["browser_tab_owners_reset", "person"]);
    t.emit({ type: "browser_tab_owners_caught_up", subId: sub.subId, threadId: "t-c" });
    const replay: string[] = [];
    const offReplay = client.subscribeBrowserOwners((event) => replay.push(event.type === "browser_tab_owner" ? event.owner : event.type));
    expect(replay).toEqual(["browser_tab_owners_reset", "person", "browser_tab_owners_caught_up"]);
    t.close();
    expect(events.at(-1)).toBe("browser_tab_owners_reset");
    const late: unknown[] = []; client.subscribeBrowserOwners((event) => late.push(event))();
    expect(late).toEqual([{ type: "browser_tab_owners_reset", threadId: null }]);
    offReplay(); off(); unwatch();
  });

it("fences owner lag and clears the transient subscription error on replay", () => {
  reloadPersonHoldsForTests();
  const t = new ScriptedTransport(); const client = new HostClient(t, { outbox: memoryStorage(), cache: null, demo: null }); t.open();
  const unwatch = client.watchThread("t-c");
  const sub = t.sent.findLast((frame) => frame.type === "subscribe_thread" && frame.threadId === "t-c");
  if (!sub || sub.type !== "subscribe_thread") throw new Error("missing subscription");
  t.emit({ type: "thread_caught_up", subId: sub.subId, threadId: "t-c", cursor: { epoch: "1", seq: 1 } });
  t.emit({ type: "browser_tab_owner", subId: sub.subId, threadId: "t-c", tabId: "tab", generation: 1, sequence: 1, owner: "agent" });
  t.emit({ type: "browser_tab_owners_caught_up", subId: sub.subId, threadId: "t-c", ownerEpoch: "host" });
  const events: string[] = [];
  const off = client.subscribeBrowserOwners((event) => events.push(event.type));
  const offHold = client.subscribeBrowserOwners(noteBrowserOwner);
  expect(usePersonHeldBrowserTabs.getState().ready.has("t-c")).toBe(true);
  t.emit({ type: "error", subId: sub.subId, code: "owner_stream_lagged", message: "Browser ownership is being refreshed." });
  expect(events.at(-1)).toBe("browser_tab_owners_reset");
  expect(client.getSnapshot().state.threads["t-c"]?.subscriptionError).toBe("Browser ownership is being refreshed.");
  expect(client.getSnapshot().state.threads["t-c"]?.caughtUp).toBe(false);
  expect(usePersonHeldBrowserTabs.getState().ready.has("t-c")).toBe(false);
  expect(usePersonHeldBrowserTabs.getState().owners.tab).toBeUndefined();
  t.emit({ type: "thread_caught_up", subId: sub.subId, threadId: "t-c", cursor: { epoch: "1", seq: 1 } });
  expect(client.getSnapshot().state.threads["t-c"]?.subscriptionError).toBeNull();
  expect(client.getSnapshot().state.threads["t-c"]?.caughtUp).toBe(true);
  t.emit({ type: "browser_tab_owner", subId: sub.subId, threadId: "t-c", tabId: "tab", generation: 1, sequence: 2, owner: "person" });
  t.emit({ type: "browser_tab_owners_caught_up", subId: sub.subId, threadId: "t-c", ownerEpoch: "host" });
  expect(usePersonHeldBrowserTabs.getState().ready.has("t-c")).toBe(true);
  expect(usePersonHeldBrowserTabs.getState().owners.tab?.owner).toBe("person");
  offHold(); off(); unwatch(); client.close(); reloadPersonHoldsForTests();
});

it("keeps the old host's terminal owner lag visible as a subscription error", () => {
  const t = new ScriptedTransport(); const client = new HostClient(t, { outbox: memoryStorage(), cache: null, demo: null }); t.open();
  const unwatch = client.watchThread("t-c");
  const sub = t.sent.findLast((frame) => frame.type === "subscribe_thread" && frame.threadId === "t-c");
  if (!sub || sub.type !== "subscribe_thread") throw new Error("missing subscription");
  t.emit({ type: "error", subId: sub.subId, code: "owner_stream_lagged", message: "Old host ended the subscription." });
  expect(client.getSnapshot().state.threads["t-c"]?.subscriptionError).toBe("Old host ended the subscription.");
  unwatch(); client.close();
});

it("preserves a pending takeover across a same-host reconnect and handles a restarted epoch", () => {
  reloadPersonHoldsForTests();
  const t = new ScriptedTransport();
  const client = new HostClient(t, { outbox: memoryStorage(), cache: null, demo: null });
  const off = client.subscribeBrowserOwners(noteBrowserOwner);
  t.open();
  const unwatch = client.watchThread("t-c");
  const sub = () => {
    const found = t.sent.findLast((f) => f.type === "subscribe_thread" && f.threadId === "t-c");
    if (!found || found.type !== "subscribe_thread") throw new Error("missing subscription");
    return found.subId;
  };
  const emit = (owner: string, sequence: number) => t.emit({ type: "browser_tab_owner", subId: sub(), threadId: "t-c", tabId: "tab", generation: 1, sequence, owner });
  const ready = (ownerEpoch: string) => t.emit({ type: "browser_tab_owners_caught_up", subId: sub(), threadId: "t-c", ownerEpoch });
  emit("agent", 100); ready("host-1");
  notePersonInput("t-c", "tab", "human");
  notePersonInput("t-c", "tab", "none");
  t.close(); t.open();
  emit("agent", 100); ready("host-1");
  expect(usePersonHeldBrowserTabs.getState().local.tab).toBeDefined();
  emit("person", 101); emit("agent", 102);
  expect(usePersonHeldBrowserTabs.getState().local.tab).toBeUndefined();
  notePersonInput("t-c", "tab", "human");
  notePersonInput("t-c", "tab", "none");
  t.close(); t.open();
  emit("person", 1); ready("host-2"); emit("agent", 2);
  expect(usePersonHeldBrowserTabs.getState().local.tab).toBeUndefined();
  unwatch(); off(); client.close(); reloadPersonHoldsForTests();
});

it("fences stale listener state before replaying a restarted host to a late subscriber", () => {
  reloadPersonHoldsForTests();
  const t = new ScriptedTransport();
  const client = new HostClient(t, { outbox: memoryStorage(), cache: null, demo: null });
  t.open();
  const unwatch = client.watchThread("t-c");
  const off = client.subscribeBrowserOwners(noteBrowserOwner);
  const sub = () => {
    const found = t.sent.findLast((f) => f.type === "subscribe_thread" && f.threadId === "t-c");
    if (!found || found.type !== "subscribe_thread") throw new Error("missing subscription");
    return found.subId;
  };
  const emit = (owner: string, sequence: number) => t.emit({ type: "browser_tab_owner", subId: sub(), threadId: "t-c", tabId: "tab", generation: 1, sequence, owner });
  const ready = (ownerEpoch: string) => t.emit({ type: "browser_tab_owners_caught_up", subId: sub(), threadId: "t-c", ownerEpoch });
  emit("agent", 1); ready("host-1");
  notePersonInput("t-c", "tab", "human"); emit("person", 2); notePersonInput("t-c", "tab", "none");
  off(); t.close(); t.open();
  emit("agent", 100); ready("host-2");
  const offAgain = client.subscribeBrowserOwners(noteBrowserOwner);
  expect(usePersonHeldBrowserTabs.getState().local.tab).toBeDefined();
  unwatch(); offAgain(); client.close(); reloadPersonHoldsForTests();
});
