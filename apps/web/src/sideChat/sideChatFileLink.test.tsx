// @vitest-environment jsdom
// Clicking a file hyperlink inside a Side Chat must open a new File tab in the parent thread's
// mounted Right Panel (beside the Side Chat tab) instead of writing to an orphaned side-chat key.
import { act, createElement } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, expect, it, vi } from "vitest";
import { ThreadId } from "@goat2/contracts";
import { scopeThreadRef, scopedThreadKey } from "@goat2/client/scoped-refs";
import type { LogLine, ThreadCard } from "@goat2/contracts-rs";
import { GOAT2_ENVIRONMENT_ID } from "../environment.ts";
import { demoWorld } from "../host/demoWorld.ts";
import { item as makeItem, line as makeLine } from "../host/fakeHost.ts";
import { HostClient } from "../host/client.ts";
import { HostProvider } from "../host/HostProvider.tsx";
import { memoryStorage } from "../host/outbox.ts";
import { threadKey } from "../host/threadIdentity.ts";
import { selectThreadRightPanelState, useRightPanelStore } from "../rightPanelStore.ts";
import { V1I18n } from "../surfaces.ts";
import { V1ThreadTimeline } from "../timeline/V1ThreadTimeline.tsx";

vi.mock("@legendapp/list/react", () => ({
  LegendList: (props: {
    data?: ReadonlyArray<unknown>;
    renderItem?: (info: { item: unknown; index: number }) => unknown;
    ListFooterComponent?: unknown;
  }) =>
    createElement(
      "div",
      { "data-mock-legend-list": "" },
      ...(props.data ?? []).map((item, index) =>
        createElement("div", { key: index }, props.renderItem?.({ item, index }) as never),
      ),
      typeof props.ListFooterComponent === "function"
        ? createElement(props.ListFooterComponent as React.ComponentType)
        : (props.ListFooterComponent as never) ?? null,
    ),
}));

(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;
if (typeof window !== "undefined" && typeof window.matchMedia !== "function") {
  Object.defineProperty(window, "matchMedia", {
    writable: true,
    value: (query: string) => ({
      matches: false,
      media: query,
      onchange: null,
      addListener: () => {},
      removeListener: () => {},
      addEventListener: () => {},
      removeEventListener: () => {},
      dispatchEvent: () => false,
    }),
  });
}
if (typeof globalThis.ResizeObserver === "undefined") {
  globalThis.ResizeObserver = class {
    observe() {}
    unobserve() {}
    disconnect() {}
  } as unknown as typeof ResizeObserver;
}

class FakeTransport {
  state = "open" as const;
  sent: Array<Record<string, unknown>> = [];
  private cbs = new Set<(frame: unknown) => void>();
  send(frame: unknown) { this.sent.push(frame as Record<string, unknown>); }
  onFrame(cb: (frame: unknown) => void) { this.cbs.add(cb); return () => { this.cbs.delete(cb); }; }
  onState() { return () => {}; }
  emit(frame: unknown) { for (const cb of this.cbs) cb(frame); }
  close() {}
}

const baseCard = demoWorld().threads["t-copy"]!.card;
const makeCard = (id: string, patch: Partial<ThreadCard> = {}): ThreadCard =>
  ({ ...baseCard, id, title: id, archivedAt: null, sideChatOf: null, parent: null, machine: null, ...patch }) as ThreadCard;

const assistantMessageLines = (threadId: string, text: string): LogLine[] => [
  makeLine(1, "2026-12-16T08:30:00Z", {
    type: "run.started",
    runId: "run_side_1",
    inputIds: [],
    generation: 1,
    engineRef: { driver: "codex", id: "sess-side-1" },
  }),
  makeLine(2, "2026-12-16T08:30:01Z", {
    type: "item.completed",
    runId: "run_side_1",
    engineLocator: null,
    item: makeItem(threadId, "run_side_1", "item_1", "2026-12-16T08:30:01Z", {
      type: "assistant_message",
      phase: "final_answer",
      messageId: "msg_1",
      text,
      streaming: false,
    }),
  }),
  makeLine(3, "2026-12-16T08:30:02Z", {
    type: "run.finished",
    runId: "run_side_1",
    outcome: "completed",
  }),
];

let cleanup: (() => void) | null = null;
afterEach(() => {
  cleanup?.();
  cleanup = null;
  useRightPanelStore.setState({ byThreadKey: {} });
});

function mountSideTimeline(options: {
  readonly parentCard: ThreadCard;
  readonly sideCard: ThreadCard;
  readonly text: string;
  readonly passExplicitPanelThreadId: boolean;
}) {
  const transport = new FakeTransport();
  const client = new HostClient(transport as never, { outbox: memoryStorage(), cache: null, demo: null });
  const parentThreadKey = threadKey(options.parentCard.id, options.parentCard.machine);
  const sideThreadKey = threadKey(options.sideCard.id, options.sideCard.machine);
  const parentRef = scopeThreadRef(GOAT2_ENVIRONMENT_ID, ThreadId.make(parentThreadKey));
  const sideRef = scopeThreadRef(GOAT2_ENVIRONMENT_ID, ThreadId.make(sideThreadKey));

  // Pre-open the Side Chat tab in the parent thread's Right Panel (mirrors real UI).
  useRightPanelStore.getState().openSideChat(parentRef, { threadId: sideThreadKey, title: "Side 1" });

  const host = document.createElement("div");
  document.body.appendChild(host);
  const root = createRoot(host);
  const lines = assistantMessageLines(options.sideCard.id, options.text);

  act(() => {
    root.render(
      createElement(
        HostProvider,
        { value: { client, desktop: false, build: null, now: () => new Date("2026-12-16T08:30:00Z") }, children:
          createElement(V1I18n, {
            children: createElement(V1ThreadTimeline, {
              threadId: sideThreadKey,
              ...(options.passExplicitPanelThreadId ? { panelThreadId: parentThreadKey } : {}),
              cwd: "/repo",
              lines,
              streaming: {},
              onOpenThread: vi.fn(),
            }),
          }),
        },
      ),
    );
  });

  const cardsSub = transport.sent.find((frame) => frame.type === "subscribe_cards");
  if (cardsSub) {
    act(() => {
      transport.emit({ type: "card_changed", subId: cardsSub.subId, card: options.parentCard });
      transport.emit({ type: "card_changed", subId: cardsSub.subId, card: options.sideCard });
      transport.emit({ type: "cards_caught_up", subId: cardsSub.subId, cursor: { epoch: "e1", cardSeq: 2 } });
    });
  }

  cleanup = () => {
    act(() => root.unmount());
    host.remove();
    client.close();
  };
  return { client, host, parentRef, sideRef, sideThreadKey };
}

it("clicking a file:// hyperlink in a Side Chat opens a new File tab in the parent thread's Right Panel", async () => {
  const parentCard = makeCard("main-1", { engine: { ...baseCard.engine, cwd: "/repo" } });
  const sideCard = makeCard("side-1", { sideChatOf: "main-1", engine: { ...baseCard.engine, cwd: "/repo" } });
  const { host, parentRef, sideRef } = mountSideTimeline({
    parentCard,
    sideCard,
    text: "Inspect [notes.md](file:///repo/docs/notes.md#L12) for details.",
    passExplicitPanelThreadId: true,
  });

  const linkButton = host.querySelector<HTMLButtonElement>("button[data-markdown-file-link]");
  expect(linkButton).not.toBeNull();

  await act(async () => {
    linkButton!.click();
    await Promise.resolve();
  });

  const parentPanel = selectThreadRightPanelState(useRightPanelStore.getState().byThreadKey, parentRef);
  expect(parentPanel.isOpen).toBe(true);
  expect(parentPanel.activeSurfaceId).toBe("file:docs/notes.md");
  expect(parentPanel.surfaces.map((s) => s.kind)).toEqual(["side-chat", "file"]);
  const fileSurface = parentPanel.surfaces.find((s) => s.kind === "file");
  expect(fileSurface).toMatchObject({ kind: "file", relativePath: "docs/notes.md", revealLine: 12 });

  // Nothing was written to an orphaned side-chat panel entry.
  expect(useRightPanelStore.getState().byThreadKey[scopedThreadKey(sideRef)]).toBeUndefined();
});

it("falls back to card.sideChatOf automatically even when panelThreadId is omitted, including remote Side Chats", async () => {
  const MACHINE = { nodeId: "studio-node", name: "mac-studio" };
  const parentCard = makeCard("remote-1", { machine: MACHINE, engine: { ...baseCard.engine, cwd: "/repo" } });
  const sideCard = makeCard("side-9", { machine: MACHINE, sideChatOf: "remote-1", engine: { ...baseCard.engine, cwd: "/repo" } });
  const { client, host, parentRef, sideRef, sideThreadKey } = mountSideTimeline({
    parentCard,
    sideCard,
    text: "See [app.ts](file:///repo/src/app.ts#L7).",
    passExplicitPanelThreadId: false,
  });

  await vi.waitFor(() => {
    expect(client.getSnapshot().state.cards[sideThreadKey]).toBeDefined();
    expect(host.querySelector('button[data-markdown-file-link="src/app.ts"]')).not.toBeNull();
  });
  const linkButton = host.querySelector<HTMLButtonElement>('button[data-markdown-file-link="src/app.ts"]');
  expect(linkButton).not.toBeNull();

  await act(async () => {
    linkButton!.click();
    await Promise.resolve();
  });

  const parentPanel = selectThreadRightPanelState(useRightPanelStore.getState().byThreadKey, parentRef);
  expect(parentPanel.isOpen).toBe(true);
  expect(parentPanel.activeSurfaceId).toBe("file:src/app.ts");
  expect(parentPanel.surfaces.map((s) => s.kind)).toEqual(["side-chat", "file"]);
  expect(useRightPanelStore.getState().byThreadKey[scopedThreadKey(sideRef)]).toBeUndefined();
});

it("clicking an absolute file:// hyperlink outside the workspace in a Side Chat opens a new File tab in the parent Right Panel", async () => {
  const parentCard = makeCard("main-2", { engine: { ...baseCard.engine, cwd: "/repo" } });
  const sideCard = makeCard("side-2", { sideChatOf: "main-2", engine: { ...baseCard.engine, cwd: "/repo" } });
  const { host, parentRef, sideRef } = mountSideTimeline({
    parentCard,
    sideCard,
    text: "Open [summary.md](file:///tmp/notes/summary.md#L5).",
    passExplicitPanelThreadId: true,
  });

  const linkButton = host.querySelector<HTMLButtonElement>("button[data-markdown-file-link]");
  expect(linkButton).not.toBeNull();

  await act(async () => {
    linkButton!.click();
    await Promise.resolve();
  });

  const parentPanel = selectThreadRightPanelState(useRightPanelStore.getState().byThreadKey, parentRef);
  expect(parentPanel.isOpen).toBe(true);
  expect(parentPanel.activeSurfaceId).toBe("file:/tmp/notes/summary.md");
  expect(parentPanel.surfaces.map((s) => s.kind)).toEqual(["side-chat", "file"]);
  expect(parentPanel.surfaces.find((s) => s.kind === "file")).toMatchObject({
    kind: "file",
    relativePath: "/tmp/notes/summary.md",
    revealLine: 5,
  });
  expect(useRightPanelStore.getState().byThreadKey[scopedThreadKey(sideRef)]).toBeUndefined();
});
