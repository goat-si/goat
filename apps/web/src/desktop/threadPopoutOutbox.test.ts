// @vitest-environment jsdom
import { afterEach, describe, expect, it, vi } from "vitest";
import type { DesktopThreadPopoutRef, DesktopThreadPopoutsBridge } from "../env.d.ts";
import { memoryStorage, Outbox, type OutboxEntry } from "../host/outbox.ts";
import { localStorageOutbox } from "../host/outbox.ts";
import { startThreadPopoutOutboxAdoption, threadPopoutOutboxKey } from "./threadPopoutOutbox.ts";

const entry = (clientRequestId: string, status: OutboxEntry["status"], threadId = "t-pop"): OutboxEntry => ({
  clientRequestId,
  target: { threadId },
  text: "typed in the popout",
  mode: "followup",
  reqIds: status === "queued" ? [] : ["r-" + clientRequestId],
  status,
  error: null,
  createdAt: "2026-12-12T00:00:00.000Z",
});
let id = 0;
const ids = () => "main-" + id++;

afterEach(() => window.localStorage.clear());

describe("thread popout outboxes", () => {
  it("keeps a popout's messages apart from the main window's, and the main window takes them over when it closes", async () => {
    const main = new Outbox(localStorageOutbox(), ids);
    main.add({ threadId: "t-main" }, "typed in the main window", "followup");
    // The popout's own client saves its list under its own key: the main window's list is never overwritten.
    const ref: DesktopThreadPopoutRef = { threadId: "t-pop", machineId: "node-b" };
    const popout = new Outbox(localStorageOutbox(threadPopoutOutboxKey(ref)), () => "pop-1");
    popout.add({ threadId: "t-pop" }, "typed in the popout", "followup");
    expect(JSON.parse(window.localStorage.getItem("goat2.outbox.v1") ?? "[]")).toHaveLength(1);

    let closed: ((ref: DesktopThreadPopoutRef) => void) | undefined;
    const bridge: DesktopThreadPopoutsBridge = {
      open: vi.fn(), close: vi.fn(), dock: vi.fn(),
      list: vi.fn(async () => [ref]),
      onClosed: (listener) => {
        closed = listener;
        return () => (closed = undefined);
      },
    };
    const stop = startThreadPopoutOutboxAdoption({ outbox: main }, bridge);
    await Promise.resolve();
    expect(main.list().map((e) => e.text)).toEqual(["typed in the main window"]); // still open: still the popout's

    closed?.(ref);
    expect(main.list().map((e) => e.text)).toEqual(["typed in the main window", "typed in the popout"]);
    expect(window.localStorage.getItem(threadPopoutOutboxKey(ref))).toBeNull();
    expect(JSON.parse(window.localStorage.getItem("goat2.outbox.v1") ?? "[]")).toHaveLength(2);
    stop();
    expect(closed).toBeUndefined();
  });

  it("takes over, at start, the outboxes of popouts that closed while the main window was away", async () => {
    const gone: DesktopThreadPopoutRef = { threadId: "t-gone", machineId: null };
    const open: DesktopThreadPopoutRef = { threadId: "t-open", machineId: null };
    window.localStorage.setItem(threadPopoutOutboxKey(gone), JSON.stringify([entry("g-1", "sending", "t-gone"), { junk: true }]));
    window.localStorage.setItem(threadPopoutOutboxKey(open), JSON.stringify([entry("o-1", "queued", "t-open")]));
    const store = memoryStorage();
    const main = new Outbox(store, ids);
    const bridge: DesktopThreadPopoutsBridge = { open: vi.fn(), close: vi.fn(), dock: vi.fn(), list: vi.fn(async () => [open]) };
    startThreadPopoutOutboxAdoption({ outbox: main }, bridge);
    await Promise.resolve();
    await Promise.resolve();
    expect(main.list().map((e) => [e.clientRequestId, e.status])).toEqual([["g-1", "unconfirmed"]]);
    expect(window.localStorage.getItem(threadPopoutOutboxKey(gone))).toBeNull();
    expect(window.localStorage.getItem(threadPopoutOutboxKey(open))).not.toBeNull();
  });
});
