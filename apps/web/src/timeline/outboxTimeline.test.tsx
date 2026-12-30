// @vitest-environment jsdom
import { act, useMemo } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { ChatAttachmentInput, ThreadCard } from "@goat2/contracts-rs";

const scrollToEndMock = vi.fn();
let latestMaintainScrollAtEnd: unknown;

vi.mock("@legendapp/list/react", () => ({
  LegendList: (props: {
    readonly data: ReadonlyArray<unknown>;
    readonly renderItem: (info: { readonly item: unknown; readonly index: number }) => unknown;
    readonly keyExtractor?: (item: unknown, index: number) => string;
    readonly ListFooterComponent?: unknown;
    readonly maintainScrollAtEnd?: unknown;
    readonly ref?: { current: unknown } | ((value: unknown) => void);
  }) => {
    latestMaintainScrollAtEnd = props.maintainScrollAtEnd;
    const { createElement: h, Fragment, useLayoutEffect } = require("react");
    useLayoutEffect(() => {
      const handle = {
        scrollToEnd: scrollToEndMock,
        scrollToIndex: vi.fn(),
        scrollToOffset: vi.fn(),
        getScrollableNode: () => null,
        getState: () => ({ listen: () => () => {}, scroll: 0, scrollLength: 0, contentLength: 0, isAtEnd: true }),
      };
      if (typeof props.ref === "function") props.ref(handle);
      else if (props.ref) props.ref.current = handle;
    }, [props.ref]);
    return h(
      "div",
      { "data-mock-legend-list": "" },
      props.data.map((item, index) =>
        h(Fragment, { key: props.keyExtractor ? props.keyExtractor(item, index) : String(index) }, props.renderItem({ item, index })),
      ),
      typeof props.ListFooterComponent === "function" ? h(props.ListFooterComponent) : props.ListFooterComponent ?? null,
    );
  },
}));

import { HostClient } from "../host/client.ts";
import type { CacheStorage } from "@goat2/client";
import { demoWorld } from "../host/demoWorld.ts";
import { FakeHost, line as makeLine } from "../host/fakeHost.ts";
import { HostProvider, useClient, useHostSelector, useThread, useThreadView } from "../host/HostProvider.tsx";
import { memoryStorage } from "../host/outbox.ts";
import { buildPendingTimelineMessages, hasActiveOutboxEntries } from "../host/pendingTimeline.ts";
import type { Transport } from "../host/transport.ts";
import type { ClientFrame, HostFrame } from "../host/wire.ts";
import type { WebLocale } from "../i18n/index.ts";
import { V1I18n } from "../i18n.tsx";
import { expandCapabilityChipsForSend } from "../composer/composerCapabilityContext.ts";
import { V1ThreadTimeline } from "./V1ThreadTimeline.tsx";
import { userMessageIdForRequest } from "./outboxTimeline.tsx";
import { projectGoat2Thread } from "./testing/projectGoat2Thread.ts";
import { findProjectedMatches, initialFindIndex } from "./ThreadFind.tsx";

(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;

if (typeof globalThis.ResizeObserver === "undefined") {
  globalThis.ResizeObserver = class ResizeObserver { observe() {} unobserve() {} disconnect() {} };
}
if (typeof window !== "undefined" && typeof window.matchMedia !== "function") {
  const noop = () => {};
  window.matchMedia = () =>
    ({ matches: false, media: "", onchange: null, addListener: noop, removeListener: noop, addEventListener: noop, removeEventListener: noop, dispatchEvent: () => false }) as MediaQueryList;
}

const NOW = new Date("2026-12-03T03:00:00.000Z");

const ev = (seq: number, at: string, payload: Record<string, unknown>) =>
  makeLine(seq, at, payload as Parameters<typeof makeLine>[2]);

const inputAcceptedLine = (seq: number, at: string, inputId: string, text: string, clientRequestId: string, startsRun?: boolean) =>
  ev(seq, at, { type: "input.accepted", inputId, from: { kind: "user" }, mode: "followup", text, clientRequestId, ...(startsRun ? { startsRun } : {}) });

const runStartedLine = (seq: number, at: string, runId: string, inputId: string) =>
  ev(seq, at, { type: "run.started", runId, inputIds: [inputId], engine: { provider: "codex", model: "gpt-5" } });

function makeCard(id: string, overrides: Partial<ThreadCard> = {}): ThreadCard {
  const base = Object.values(demoWorld().threads)[0]!.card;
  return { ...base, id, kind: "user", status: "idle", projectId: "proj-1", sideChatOf: undefined, ...overrides } as unknown as ThreadCard;
}

function makeSingleThreadWorld(threadId: string) {
  const world = demoWorld();
  world.threads = { [threadId]: { card: makeCard(threadId), lines: [] } };
  return world;
}

function wrapHost(host: FakeHost, onSend?: (frame: ClientFrame, forward: (f: ClientFrame) => void) => void) {
  const frameListeners = new Set<(frame: HostFrame) => void>();
  const threadSubIds = new Map<string, string>();
  const transport: Transport = {
    get state() { return host.state; },
    onState: (cb) => host.onState(cb),
    onFrame: (cb) => {
      frameListeners.add(cb);
      const off = host.onFrame(cb);
      return () => { frameListeners.delete(cb); off(); };
    },
    send: (frame) => {
      if (frame.type === "subscribe_thread") threadSubIds.set(frame.threadId, frame.subId);
      if (onSend) onSend(frame, (f) => host.send(f));
      else host.send(frame);
    },
    close: () => host.close(),
  };
  return {
    transport,
    inject: (frame: HostFrame) => { for (const cb of frameListeners) cb(frame); },
    subIdForThread: (threadId: string) => threadSubIds.get(threadId),
  };
}

function OutboxTimelineHarness({
  threadId,
  locale = "en",
  onCopyToComposer,
}: {
  readonly threadId: string;
  readonly locale?: WebLocale;
  readonly onCopyToComposer?: (text: string) => void;
}) {
  const client = useClient();
  const thread = useThread(threadId);
  const view = useThreadView(threadId);
  const snap = useHostSelector((s) => ({ outbox: s.outbox, connection: s.connection }));

  const outbox = useMemo(
    () => snap.outbox.filter((o) => o.target.threadId === threadId && !thread.acceptedClientRequestIds.has(o.clientRequestId)),
    [snap.outbox, threadId, thread.acceptedClientRequestIds],
  );
  const pending = useMemo(
    () =>
      buildPendingTimelineMessages({
        starting: thread.starting,
        outbox,
        fenced: false,
        connection: snap.connection,
        onRetry: (id) => client.resend(id),
        onCopyToComposer: (o) => onCopyToComposer?.(o.text),
        onDiscard: (id) => client.discard(id),
      }),
    [outbox, thread.starting, snap.connection, client, onCopyToComposer],
  );
  const hasActiveOutbox = hasActiveOutboxEntries(snap.connection, outbox);

  if (!view) return null;
  return (
    <V1ThreadTimeline
      threadId={threadId}
      lines={view.lines}
      streaming={view.streaming}
      streamKinds={view.streamKinds}
      running={view.running}
      pending={pending}
      starting={thread.starting.length > 0 || hasActiveOutbox}
      locale={locale}
      onOpenThread={undefined as unknown as (threadId: string) => void}
    />
  );
}

describe("Outbox immediate user bubble & reconciliation (Finding 30a)", () => {
  let container: HTMLDivElement;
  let root: Root | null = null;
  let clients: HostClient[] = [];

  beforeEach(() => {
    vi.useFakeTimers();
    scrollToEndMock.mockReset();
    container = document.createElement("div");
    document.body.appendChild(container);
    clients = [];
  });

  afterEach(() => {
    if (root) {
      act(() => { root?.unmount(); });
      root = null;
    }
    for (const c of clients) c.close();
    container.remove();
    vi.useRealTimers();
  });

  const flush = async (ms = 50) => {
    await act(async () => { await vi.advanceTimersByTimeAsync(ms); });
  };

  const mountClient = async (
    transport: Transport,
    threadId: string,
    options?: {
      readonly storage?: ReturnType<typeof memoryStorage>;
      readonly cache?: CacheStorage | null;
      readonly locale?: WebLocale;
      readonly onCopyToComposer?: (text: string) => void;
    },
  ) => {
    const client = new HostClient(transport, { outbox: options?.storage ?? memoryStorage(), cache: options?.cache ?? null, demo: null });
    client.watchCards(() => {});
    clients.push(client);
    root = createRoot(container);
    await act(async () => {
      root!.render(
        <HostProvider value={{ client, now: () => NOW, desktop: false, build: null }}>
          <V1I18n>
            <OutboxTimelineHarness
              threadId={threadId}
              {...(options?.locale ? { locale: options.locale } : {})}
              {...(options?.onCopyToComposer ? { onCopyToComposer: options.onCopyToComposer } : {})}
            />
          </V1I18n>
        </HostProvider>,
      );
    });
    await flush(50);
    return { client };
  };

  it("renders a pending bubble with attachments, context chips, Sending caption, and Working row immediately while host acceptance is delayed 5 s, then reconciles in place", async () => {
    const threadId = "t-delay";
    const host = new FakeHost(makeSingleThreadWorld(threadId), { connect: "open", startDelayMs: 500, runStepMs: 1000 });
    const held: Array<{ frame: Extract<ClientFrame, { type: "send_input" }>; forward: (f: ClientFrame) => void }> = [];
    const { transport } = wrapHost(host, (frame, forward) => {
      if (frame.type === "send_input") { held.push({ frame, forward }); return; }
      forward(frame);
    });

    const { client } = await mountClient(transport, threadId);
    const attachments: ChatAttachmentInput[] = [{ type: "file", id: "att-1", name: "spec.md", mimeType: "text/markdown", sizeBytes: 1024 }];
    const text =
      `${expandCapabilityChipsForSend("Ship the outbox bubble fix [@Browser](capability:browser)")}\n\n<review_comment filePath="src/app.ts" sectionId="hunk-1" startIndex="10" endIndex="12" rangeLabel="L10-L12">check this</review_comment>`;

    let clientRequestId = "";
    act(() => { clientRequestId = client.sendMessage({ threadId }, text, "followup", attachments).clientRequestId; });
    await flush(16);

    const expectUserBubble = () => {
      const bubbles = container.querySelectorAll('[data-message-role="user"]');
      expect(bubbles).toHaveLength(1);
      expect(bubbles[0]?.getAttribute("data-message-id")).toBe(userMessageIdForRequest(clientRequestId));
      expect(bubbles[0]?.textContent).toContain("Ship the outbox bubble fix");
      expect(bubbles[0]?.textContent).toContain("spec.md");
      expect(bubbles[0]?.querySelector('[data-capability-reference="capability_browser"]')).not.toBeNull();
      expect(bubbles[0]?.querySelector("[data-review-comment-reference]")).not.toBeNull();
    };

    expect(held).toHaveLength(1);
    expectUserBubble();
    expect(latestMaintainScrollAtEnd).toMatchObject({ on: { dataChange: true } });

    const statusRow = container.querySelector('[data-outbox="sending"]');
    expect(statusRow?.getAttribute("role")).toBe("status");
    expect(statusRow?.textContent).toBe("Sending");
    expect(container.querySelectorAll('[data-timeline-row-kind="working"]')).toHaveLength(1);

    // 5 seconds later, host accepts input (run starts 500 ms later).
    await flush(5000);
    act(() => { held[0]!.forward(held[0]!.frame); });
    await flush(50);

    expectUserBubble();
    expect(container.querySelector("[data-outbox]")).toBeNull();
    expect(container.querySelectorAll('[data-timeline-row-kind="working"]')).toHaveLength(1);

    // 500 ms later, run.started arrives: still 1 bubble with same id.
    await flush(550);
    expectUserBubble();
    expect(container.querySelector("[data-outbox]")).toBeNull();
    expect(container.querySelectorAll('[data-timeline-row-kind="working"]')).toHaveLength(1);
  });

  it("keeps the bubble on host refusal with role=alert, reason, Retry, Copy to composer, and Delete, and no Working row", async () => {
    const threadId = "t-refuse";
    const host = new FakeHost(makeSingleThreadWorld(threadId), { connect: "open" });
    let rejectNext = true;
    const seenClientRequestIds: string[] = [];
    const { transport, inject } = wrapHost(host, (frame, forward) => {
      if (frame.type === "send_input") {
        seenClientRequestIds.push(frame.clientRequestId);
        if (rejectNext) {
          rejectNext = false;
          queueMicrotask(() => {
            inject({
              type: "command_result",
              reqId: frame.reqId,
              ok: false,
              error: { code: "failed_precondition", reason: "worktree_missing", message: "The thread worktree is missing.", retryable: false },
            });
          });
        }
        return;
      }
      forward(frame);
    });

    const copied: string[] = [];
    const { client } = await mountClient(transport, threadId, { onCopyToComposer: (text) => copied.push(text) });
    act(() => { client.sendMessage({ threadId }, "Keep my draft safe", "followup"); });
    await flush(30);

    expect(container.querySelectorAll('[data-message-role="user"]')).toHaveLength(1);
    expect(container.querySelector('[data-message-role="user"]')?.textContent).toContain("Keep my draft safe");
    const failedRow = container.querySelector('[data-outbox="failed"]');
    expect(failedRow?.getAttribute("role")).toBe("alert");
    expect(failedRow?.textContent).toContain("Not sent · The thread worktree is missing.");
    expect(container.querySelectorAll('[data-timeline-row-kind="working"]')).toHaveLength(0);

    const byText = (label: string) => Array.from(failedRow!.querySelectorAll("button")).find((b) => b.textContent === label);
    expect(byText("Retry")).toBeDefined();
    expect(byText("Copy to composer")).toBeDefined();
    expect(byText("Delete")).toBeDefined();

    act(() => { byText("Copy to composer")!.click(); });
    expect(copied).toEqual(["Keep my draft safe"]);

    act(() => { byText("Retry")!.click(); });
    await flush(30);
    expect(seenClientRequestIds).toHaveLength(2);
    expect(seenClientRequestIds[1]).toBe(seenClientRequestIds[0]);
    expect(container.querySelector('[data-outbox="sending"]')?.textContent).toBe("Sending");
    expect(container.querySelectorAll('[data-timeline-row-kind="working"]')).toHaveLength(1);

    act(() => {
      inject({
        type: "command_result",
        reqId: client.getSnapshot().outbox[0]!.reqIds.at(-1)!,
        ok: false,
        error: { code: "internal", message: "Still unavailable", retryable: true },
      } as unknown as HostFrame);
    });
    await flush(30);
    const deleteBtn = Array.from(container.querySelectorAll<HTMLButtonElement>('[data-outbox="failed"] button')).find((b) => b.textContent === "Delete");
    expect(deleteBtn).toBeDefined();
    act(() => { deleteBtn!.click(); });
    await flush(30);
    expect(container.querySelectorAll('[data-message-role="user"]')).toHaveLength(0);
    expect(container.querySelector("[data-outbox]")).toBeNull();
  });

  it("shows localized Waiting for the host / Sending captions when offline or connected in Korean", async () => {
    const threadId = "t-offline";
    const host = new FakeHost(makeSingleThreadWorld(threadId), { connect: "open" });
    const { transport } = wrapHost(host, (frame, forward) => {
      if (frame.type === "send_input") return;
      forward(frame);
    });

    const { client } = await mountClient(transport, threadId, { locale: "ko" });
    act(() => { host.drop(); });
    await flush(30);
    act(() => { client.sendMessage({ threadId }, "오프라인 메시지", "followup"); });
    await flush(30);

    expect(container.querySelectorAll('[data-message-role="user"]')).toHaveLength(1);
    expect(container.querySelector('[data-outbox="queued"]')?.textContent).toBe("호스트 연결을 기다리는 중");
    expect(container.querySelectorAll('[data-timeline-row-kind="working"]')).toHaveLength(0);

    act(() => { host.reconnect(); });
    await flush(50);
    expect(container.querySelector('[data-outbox="sending"]')?.textContent).toBe("보내는 중");
    expect(container.querySelectorAll('[data-timeline-row-kind="working"]')).toHaveLength(1);
  });

  it("reloads an in-flight message before acceptance as Not confirmed, and clears it cleanly if host replays input.accepted", async () => {
    const threadId = "t-reload";
    const storage = memoryStorage();
    const world = makeSingleThreadWorld(threadId);
    const wrapped1 = wrapHost(new FakeHost(world, { connect: "open" }), (frame, forward) => {
      if (frame.type === "send_input") return;
      forward(frame);
    });

    const first = await mountClient(wrapped1.transport, threadId, { storage });
    let clientRequestId = "";
    act(() => { clientRequestId = first.client.sendMessage({ threadId }, "Before reload", "followup").clientRequestId; });
    await flush(30);
    expect(storage.saved).toHaveLength(1);
    expect(storage.saved[0]?.status).toBe("sending");

    act(() => { root?.unmount(); });
    root = null;
    first.client.close();

    const wrapped2 = wrapHost(new FakeHost(world, { connect: "open" }));
    await mountClient(wrapped2.transport, threadId, { storage });

    expect(container.querySelectorAll('[data-message-role="user"]')).toHaveLength(1);
    const unconfirmedRow = container.querySelector('[data-outbox="unconfirmed"]');
    expect(unconfirmedRow?.textContent).toContain("Not confirmed");
    expect(unconfirmedRow?.textContent).toContain("Retry");
    expect(unconfirmedRow?.textContent).toContain("Copy to composer");
    expect(unconfirmedRow?.textContent).toContain("Delete");
    expect(container.querySelectorAll('[data-timeline-row-kind="working"]')).toHaveLength(0);

    const subId = wrapped2.subIdForThread(threadId)!;
    act(() => {
      wrapped2.inject({ type: "thread_event", subId, threadId, line: inputAcceptedLine(1, "2026-12-03T03:00:00.000Z", "in-replayed", "Before reload", clientRequestId, true) });
      wrapped2.inject({ type: "thread_event", subId, threadId, line: runStartedLine(2, "2026-12-03T03:00:01.000Z", "run-replayed", "in-replayed") });
    });
    await flush(30);

    const bubbles = container.querySelectorAll('[data-message-role="user"]');
    expect(bubbles).toHaveLength(1);
    expect(bubbles[0]?.getAttribute("data-message-id")).toBe(userMessageIdForRequest(clientRequestId));
    expect(container.querySelector("[data-outbox]")).toBeNull();
    expect(container.querySelectorAll('[data-timeline-row-kind="working"]')).toHaveLength(1);
  });

  it("clears a persisted unconfirmed outbox entry on startup when cached thread lines already contain its input.accepted", async () => {
    const threadId = "t-cache-reload";
    const clientRequestId = "cr-cached-1";
    const storage = memoryStorage([
      { clientRequestId, target: { threadId }, text: "Cached accepted message", mode: "followup", reqIds: ["req-1"], status: "sending", error: null, createdAt: "2026-12-03T03:00:00.000Z" },
    ]);
    const cache: CacheStorage = {
      load: () => ({
        cards: { [threadId]: makeCard(threadId) },
        bots: {},
        lines: {
          [threadId]: [
            inputAcceptedLine(1, "2026-12-03T03:00:00.000Z", "in-c1", "Cached accepted message", clientRequestId, true),
            runStartedLine(2, "2026-12-03T03:00:01.000Z", "run-c1", "in-c1"),
          ],
        },
      }),
      save: () => {},
    };
    const wrapped = wrapHost(new FakeHost(makeSingleThreadWorld(threadId), { connect: "never" }));
    const { client } = await mountClient(wrapped.transport, threadId, { storage, cache });

    expect(client.getSnapshot().outbox).toEqual([]);
    const bubbles = container.querySelectorAll('[data-message-role="user"]');
    expect(bubbles).toHaveLength(1);
    expect(bubbles[0]?.getAttribute("data-message-id")).toBe(userMessageIdForRequest(clientRequestId));
    expect(container.querySelector("[data-outbox]")).toBeNull();
  });

  it("maps host search inputId anchors to the right user message in ThreadFind even when messageId is namespaced by clientRequestId", () => {
    const lines = [
      inputAcceptedLine(1, "2026-12-03T03:00:00.000Z", "in-first", "needle in first turn", "cr-first"),
      runStartedLine(2, "2026-12-03T03:00:01.000Z", "run-1", "in-first"),
      inputAcceptedLine(3, "2026-12-03T03:00:05.000Z", "in-second", "needle in second turn", "cr-second"),
      runStartedLine(4, "2026-12-03T03:00:06.000Z", "run-2", "in-second"),
    ];
    const projected = projectGoat2Thread({ threadId: "t-find", lines, streaming: {} });
    const matches = findProjectedMatches(projected.visibleTurnItems, "needle");
    expect(matches).toHaveLength(2);
    expect(initialFindIndex(projected.visibleTurnItems, matches, { entryId: "in-second", occurrence: 0 })).toBe(1);
    expect(initialFindIndex(projected.visibleTurnItems, matches, { entryId: userMessageIdForRequest("cr-second"), occurrence: 0 })).toBe(1);
  });
});
