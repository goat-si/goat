// @vitest-environment jsdom
import { act, createElement } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { LogLine } from "../host/wire.ts";
import type { ServerProviderEntry } from "../providers/wire.ts";

const host = vi.hoisted(() => ({
  lines: {} as Record<string, LogLine[]>,
  caughtUp: {} as Record<string, boolean>,
  outbox: [] as Array<{ clientRequestId: string; status: string; error?: string }>,
  sendMessage: vi.fn(),
}));

vi.mock("../host/HostProvider.tsx", () => ({
  useClient: () => ({ sendMessage: host.sendMessage }),
  useThreadView: (threadId: string | null) => ({ lines: threadId ? host.lines[threadId] ?? [] : [], caughtUp: threadId ? host.caughtUp[threadId] ?? true : false }),
  useHostSelector: (selector: (state: { outbox: typeof host.outbox }) => unknown) => selector({ outbox: host.outbox }),
}));

import { MANUAL_COMPACTION_START_TIMEOUT_MS, useManualCompaction } from "./useManualCompaction.ts";

(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;

const provider = { probe: { slashCommands: [{ name: "compact" }] } } as ServerProviderEntry;
let root: Root | null = null;
let container: HTMLDivElement | null = null;

function accepted(requestId: string): LogLine {
  return {
    v: 1,
    seq: 1,
    at: "2026-12-03T00:00:00Z",
    type: "input.accepted",
    inputId: "input-1",
    from: { type: "human" },
    mode: "followup",
    text: "/compact",
    clientRequestId: requestId,
  } as unknown as LogLine;
}

function renderHook(initialThread = "thread-a") {
  type Result = ReturnType<typeof useManualCompaction>;
  let latest: Result | null = null;
  function Probe({ threadId }: { threadId: string }) {
    latest = useManualCompaction({ threadId, provider, disabledReason: null });
    return null;
  }
  container = document.createElement("div");
  document.body.appendChild(container);
  root = createRoot(container);
  act(() => root!.render(createElement(Probe, { threadId: initialThread })));
  return {
    read: () => latest!,
    compact: () => act(() => latest!.onCompact!()),
    switchThread: (threadId: string) => act(() => root!.render(createElement(Probe, { threadId }))),
  };
}

beforeEach(() => {
  vi.useFakeTimers();
  host.sendMessage.mockReturnValue({ clientRequestId: "request-1" });
});

afterEach(() => {
  if (root) act(() => root!.unmount());
  container?.remove();
  root = null;
  container = null;
  host.lines = {};
  host.caughtUp = {};
  host.outbox = [];
  host.sendMessage.mockReset();
  vi.useRealTimers();
});

describe("useManualCompaction timing", () => {
  it("sends the footer action through the normal followup input path", () => {
    const hook = renderHook();
    hook.compact();
    expect(host.sendMessage).toHaveBeenCalledOnce();
    expect(host.sendMessage).toHaveBeenCalledWith({ threadId: "thread-a" }, "/compact", "followup");
  });

  it("reports a start timeout after fifteen seconds", () => {
    const hook = renderHook();
    hook.compact();
    expect(hook.read().compacting).toBe(true);
    act(() => vi.advanceTimersByTime(MANUAL_COMPACTION_START_TIMEOUT_MS));
    expect(hook.read().compacting).toBe(false);
    expect(hook.read().compactError).toContain("did not start compaction");
  });

  it("ignores the click timer once the host accepts the request", () => {
    const hook = renderHook();
    hook.compact();
    host.lines["thread-a"] = [accepted("request-1")];
    hook.switchThread("thread-a");
    act(() => vi.advanceTimersByTime(MANUAL_COMPACTION_START_TIMEOUT_MS));
    expect(hook.read().compacting).toBe(true);
    expect(hook.read().compactError).toBeNull();
  });

  it("does not time out an accepted thread while another thread is shown", () => {
    const hook = renderHook();
    hook.compact();
    host.lines["thread-a"] = [accepted("request-1")];
    hook.switchThread("thread-b");
    act(() => vi.advanceTimersByTime(MANUAL_COMPACTION_START_TIMEOUT_MS));
    expect(hook.read().compactError).toBeNull();
    hook.switchThread("thread-a");
    expect(hook.read().compacting).toBe(true);
    expect(hook.read().compactError).toBeNull();
  });

  it("shows the other thread as available without losing the first pending request", () => {
    const hook = renderHook();
    hook.compact();
    hook.switchThread("thread-b");
    expect(hook.read().compacting).toBe(false);
    expect(hook.read().compactDisabled).toBe(false);
    hook.switchThread("thread-a");
    expect(hook.read().compacting).toBe(true);
  });

  it("keeps independent compactions pending when starting on another thread", () => {
    host.sendMessage.mockReturnValueOnce({ clientRequestId: "request-a" }).mockReturnValueOnce({ clientRequestId: "request-b" });
    const hook = renderHook();
    hook.compact();
    hook.switchThread("thread-b");
    hook.compact();
    expect(host.sendMessage).toHaveBeenCalledTimes(2);
    expect(hook.read().compacting).toBe(true);
    hook.switchThread("thread-a");
    expect(hook.read().compacting).toBe(true);
  });

  it("waits for replay to catch up before reporting a timeout after returning", () => {
    const hook = renderHook();
    hook.compact();
    hook.switchThread("thread-b");
    act(() => vi.advanceTimersByTime(MANUAL_COMPACTION_START_TIMEOUT_MS));
    host.caughtUp["thread-a"] = false;
    hook.switchThread("thread-a");
    expect(hook.read().compactError).toBeNull();
    expect(hook.read().compacting).toBe(true);
    host.lines["thread-a"] = [accepted("request-1")];
    host.caughtUp["thread-a"] = true;
    hook.switchThread("thread-a");
    expect(hook.read().compactError).toBeNull();
    expect(hook.read().compacting).toBe(true);
  });
});
