// @vitest-environment jsdom
// Everything a person can open from a Side Chat (file links, artifact chips, media, attachments, turn diffs) must open a
// tab in the right panel that is on screen, the parent thread's, beside the Side Chat tab. The side thread's own key has
// no mounted panel while it is a tab, so a write there is a click that does nothing.
import { act, createElement } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, expect, it, vi } from "vitest";
import { ThreadId, type ScopedThreadRef } from "@goat2/contracts";
import { scopeThreadRef, scopedThreadKey } from "@goat2/client/scoped-refs";
import type { LogLine, ThreadCard } from "@goat2/contracts-rs";
import { GOAT2_ENVIRONMENT_ID } from "../environment.ts";
import { demoWorld } from "../host/demoWorld.ts";
import { item as makeItem, line as makeLine } from "../host/fakeHost.ts";
import { HostClient } from "../host/client.ts";
import { HostProvider } from "../host/HostProvider.tsx";
import { setGoat2FilesClient } from "../files/hostFiles.ts";
import { memoryStorage } from "../host/outbox.ts";
import { threadKey } from "../host/threadIdentity.ts";
import { holdMountedPanel } from "../rightPanel/mountedPanels.ts";
import { PanelThreadContext, usePanelThreadId, usePanelThreadRef } from "../rightPanel/panelThreadContext.ts";
import { selectThreadDiffPanelSelection, useDiffPanelStore } from "../diffPanelStore.ts";
import { ViewedToolImages } from "../components/chat/ViewedToolImages.tsx";
import { TimelineRowCtx } from "../components/chat/timelineRowContext.ts";
import { selectThreadRightPanelState, useRightPanelStore } from "../rightPanelStore.ts";
import { rememberSavedArtifact } from "../artifacts/savedArtifacts.ts";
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

/** One finished run whose items are given by the caller. */
const runLines = (threadId: string, items: ReadonlyArray<Record<string, unknown>>): LogLine[] => [
  makeLine(1, "2026-12-16T08:30:00Z", { type: "input.accepted", inputId: "in_1", mode: "steer", text: "Write it up", attachments: [], from: { kind: "user" }, clientRequestId: "req_1" }),
  makeLine(2, "2026-12-16T08:30:00Z", { type: "run.started", runId: "run_side_1", inputIds: ["in_1"], generation: 1, engineRef: { driver: "codex", id: "sess-side-1" } }),
  ...items.map((body, index) =>
    makeLine(index + 3, "2026-12-16T08:30:01Z", {
      type: "item.completed",
      runId: "run_side_1",
      engineLocator: null,
      item: makeItem(threadId, "run_side_1", "item_" + (index + 1), "2026-12-16T08:30:01Z", body as never),
    }),
  ),
  makeLine(items.length + 3, "2026-12-16T08:30:02Z", { type: "run.finished", runId: "run_side_1", outcome: "completed" }),
];
const answer = (text: string) => ({ type: "assistant_message", phase: "final_answer", messageId: "msg_1", text, streaming: false });

let cleanup: (() => void) | null = null;
afterEach(() => {
  cleanup?.();
  cleanup = null;
  useRightPanelStore.setState({ byThreadKey: {} });
  vi.useRealTimers();
});

function mountSideTimeline(options: {
  readonly parentCard: ThreadCard;
  readonly sideCard: ThreadCard;
  readonly text?: string;
  readonly lines?: LogLine[];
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

  // The thread view around the timeline draws this panel (ThreadMode useMountedPanel).
  const releasePanel = holdMountedPanel(options.passExplicitPanelThreadId ? parentThreadKey : sideThreadKey);

  const host = document.createElement("div");
  document.body.appendChild(host);
  const root = createRoot(host);
  setGoat2FilesClient(client);
  const lines = options.lines ?? assistantMessageLines(options.sideCard.id, options.text ?? "");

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
    setGoat2FilesClient(null);
    releasePanel();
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

const localPair = (id: string) => ({
  parentCard: makeCard("main-" + id, { engine: { ...baseCard.engine, cwd: "/repo" } }),
  sideCard: makeCard("side-" + id, { sideChatOf: "main-" + id, engine: { ...baseCard.engine, cwd: "/repo" } }),
});
const panelOf = (ref: Parameters<typeof selectThreadRightPanelState>[1]) =>
  selectThreadRightPanelState(useRightPanelStore.getState().byThreadKey, ref);
/** A workspace search the test answers when it wants to. */
function heldSearch(client: HostClient) {
  let answer!: (path: string) => void;
  vi.spyOn(client, "workspaceSearchEntries").mockReturnValue(new Promise((resolve) => {
    answer = (path) => resolve({ type: "command_result", ok: true, value: { workspaceSearchEntries: { entries: [{ path, kind: "file" }], truncated: false } } } as never);
  }));
  return (path: string) => act(async () => {
    answer(path);
    await vi.advanceTimersByTimeAsync(10);
  });
}
const click = (element: HTMLElement | null) => act(async () => {
  expect(element).not.toBeNull();
  element!.click();
  await Promise.resolve();
});

it.each([
  ["an absolute path with a line", "[codex-resume-argv.ts](/other/codex/src/codex-resume-argv.ts#L20)", "/other/codex/src/codex-resume-argv.ts", 20],
  ["an absolute path with a line range", "[native-sessions.md](/other/codex/docs/native-sessions.md#L97-L100)", "/other/codex/docs/native-sessions.md", 97],
  ["a file:// range", "[native-sessions.md](file:///other/codex/docs/native-sessions.md#L97-L100)", "/other/codex/docs/native-sessions.md", 97],
  ["an inline code path", "`/other/codex/src/codex-resume-argv.ts:20`", "/other/codex/src/codex-resume-argv.ts", 20],
  ["a file:// range inside the workspace", "[notes.md](file:///repo/docs/notes.md#L97-L100)", "docs/notes.md", 97],
])("opens %s from a Side Chat beside it, at its line", async (_name, text, path, line) => {
  const { host, parentRef, sideRef } = mountSideTimeline({ ...localPair("range"), text, passExplicitPanelThreadId: true });
  await click(host.querySelector<HTMLElement>("button[data-markdown-file-link]"));
  expect(panelOf(parentRef).activeSurfaceId).toBe("file:" + path);
  expect(panelOf(parentRef).surfaces.at(-1)).toMatchObject({ kind: "file", relativePath: path, revealLine: line });
  // The same link again keeps one tab and reveals its line again.
  await click(host.querySelector<HTMLElement>("button[data-markdown-file-link]"));
  expect(panelOf(parentRef).surfaces.map((s) => s.kind)).toEqual(["side-chat", "file"]);
  expect(panelOf(parentRef).surfaces.at(-1)).toMatchObject({ revealRequestId: 2 });
  expect(panelOf(sideRef).surfaces).toEqual([]);
});

it("opens a relative link soon after the click while the workspace search has not answered, then shows the file it names", async () => {
  const { host, parentRef, client } = mountSideTimeline({ ...localPair("slow"), text: "See `http.ts:20`.", passExplicitPanelThreadId: true });
  const answerSearch = heldSearch(client);
  vi.useFakeTimers();
  await click(host.querySelector<HTMLElement>("button[data-markdown-file-link]"));
  await act(() => vi.advanceTimersByTimeAsync(1000));
  expect(panelOf(parentRef).activeSurfaceId).toBe("file:http.ts");

  await answerSearch("src/cloud/http.ts");
  expect(panelOf(parentRef).surfaces.map((s) => s.id)).toEqual(["side-chat:side-slow", "file:src/cloud/http.ts"]);
  expect(panelOf(parentRef).activeSurfaceId).toBe("file:src/cloud/http.ts");
});

it("leaves the person where they are when a late search answer arrives after they went back to the Side Chat", async () => {
  const { host, parentRef, client } = mountSideTimeline({ ...localPair("back"), text: "See `http.ts:20`.", passExplicitPanelThreadId: true });
  const answerSearch = heldSearch(client);
  vi.useFakeTimers();
  await click(host.querySelector<HTMLElement>("button[data-markdown-file-link]"));
  await act(() => vi.advanceTimersByTimeAsync(1000));
  act(() => useRightPanelStore.getState().activateSurface(parentRef, "side-chat:side-back"));
  await answerSearch("src/cloud/http.ts");
  expect(panelOf(parentRef).activeSurfaceId).toBe("side-chat:side-back");
});

it("does not pull the person out of a tab they opened while the search was still running", async () => {
  const { host, parentRef, client } = mountSideTimeline({ ...localPair("away"), text: "See `http.ts:20`.", passExplicitPanelThreadId: true });
  const answerSearch = heldSearch(client);
  vi.useFakeTimers();
  await click(host.querySelector<HTMLElement>("button[data-markdown-file-link]"));
  act(() => useRightPanelStore.getState().open(parentRef, "diff"));
  await act(() => vi.advanceTimersByTimeAsync(1000));
  await answerSearch("src/cloud/http.ts");
  expect(panelOf(parentRef).activeSurfaceId).toBe("diff");
  expect(panelOf(parentRef).surfaces.some((s) => s.kind === "file")).toBe(false);
});

it("opens a media file link from a Side Chat as a tab", async () => {
  const { host, parentRef, sideRef } = mountSideTimeline({ ...localPair("media"), text: "Look at [shot.png](/other/shots/shot.png).", passExplicitPanelThreadId: true });
  await click(host.querySelector<HTMLElement>("button[data-markdown-file-link]"));
  expect(panelOf(parentRef).activeSurfaceId).toBe("file:/other/shots/shot.png");
  expect(panelOf(sideRef).surfaces).toEqual([]);
});

const artifactItem = {
  type: "dynamic_tool", toolName: "mcp__goat__goat_artifact_create", input: { title: "Flicker report", kind: "html", clientRequestId: "a1" }, outputOmitted: true,
  outputMeta: { artifact: { artifactId: "art_1", version: 2, kind: "html", title: "Flicker report" } },
};

it.each([null, { nodeId: "studio-node", name: "mac-studio" }])("opens a turn's artifact chip beside the Side Chat (machine %o)", async (machine) => {
  const pair = localPair("art");
  const { client, host, parentRef, sideRef, sideThreadKey } = mountSideTimeline({
    parentCard: { ...pair.parentCard, machine } as ThreadCard,
    sideCard: { ...pair.sideCard, machine } as ThreadCard,
    lines: runLines("side-art", [artifactItem, answer("Saved.")]),
    passExplicitPanelThreadId: true,
  });
  await vi.waitFor(() => {
    expect(client.getSnapshot().state.cards[sideThreadKey]).toBeDefined();
    expect(host.querySelector('[data-artifact-chip="art_1"] [data-artifact-chip-detail]')?.textContent).toContain(machine?.name ?? "v2");
  });
  await click(host.querySelector<HTMLElement>('[data-artifact-chip="art_1"]'));
  expect(panelOf(parentRef).surfaces.map((s) => s.kind)).toEqual(["side-chat", "artifact"]);
  // The artifact stays the one on the machine that ran the side thread.
  expect(panelOf(parentRef).surfaces.at(-1)).toMatchObject({ artifactId: "art_1", version: 2, machine });
  expect(panelOf(parentRef).activeSurfaceId).toBe(panelOf(parentRef).surfaces.at(-1)!.id);
  expect(panelOf(sideRef).surfaces).toEqual([]);

  act(() => useRightPanelStore.getState().activateSurface(parentRef, panelOf(parentRef).surfaces[0]!.id));
  await click(host.querySelector<HTMLElement>('[data-artifact-chip="art_1"]'));
  expect(panelOf(parentRef).surfaces).toHaveLength(2);
  expect(panelOf(parentRef).activeSurfaceId).toBe(panelOf(parentRef).surfaces[1]!.id);
});

it("opens the chip of a page saved as an artifact beside the Side Chat, found by the side thread that saved it", async () => {
  rememberSavedArtifact("side-saved", "page-1", { artifactId: "art_saved", machine: null, version: 1, title: "Saved page", kind: "html" });
  const { host, parentRef, sideRef } = mountSideTimeline({
    ...localPair("saved"),
    lines: runLines("side-saved", [
      { type: "dynamic_tool", toolName: "mcp__goat__goat_html_render", input: { title: "Page" }, outputOmitted: true, outputMeta: { htmlRender: { attachmentId: "page-1", title: "Page", height: 240 } } },
      answer("Done."),
    ]),
    passExplicitPanelThreadId: true,
  });
  await vi.waitFor(() => expect(host.querySelector('[data-artifact-chip="art_saved"]')).not.toBeNull());
  await click(host.querySelector<HTMLElement>('[data-artifact-chip="art_saved"]'));
  expect(panelOf(parentRef).surfaces.at(-1)).toMatchObject({ kind: "artifact", artifactId: "art_saved" });
  expect(panelOf(sideRef).surfaces).toEqual([]);
});

it("keeps a main thread's artifact chip in its own panel", async () => {
  const card = makeCard("main-own", { engine: { ...baseCard.engine, cwd: "/repo" } });
  const { host, sideRef } = mountSideTimeline({
    parentCard: makeCard("other"), sideCard: card, lines: runLines("main-own", [artifactItem, answer("Saved.")]), passExplicitPanelThreadId: false,
  });
  await vi.waitFor(() => expect(host.querySelector('[data-artifact-chip="art_1"]')).not.toBeNull());
  await click(host.querySelector<HTMLElement>('[data-artifact-chip="art_1"]'));
  expect(panelOf(sideRef).surfaces.map((s) => s.kind)).toEqual(["artifact"]);
});

it("opens a file attached to a Side Chat message, kept under the side thread that holds it", async () => {
  const pair = localPair("att");
  const { host, parentRef, sideRef } = mountSideTimeline({
    ...pair,
    lines: [
      makeLine(1, "2026-12-16T08:30:00Z", {
        type: "input.accepted", inputId: "in_1", mode: "steer", text: "Read this", from: { kind: "user" }, clientRequestId: "req_1",
        attachments: [{ id: "att_1", type: "file", name: "report.md", mimeType: "text/markdown", sizeBytes: 12 }],
      } as never),
      makeLine(2, "2026-12-16T08:30:00Z", { type: "run.started", runId: "run_side_1", inputIds: ["in_1"], generation: 1, engineRef: { driver: "codex", id: "s" } }),
      makeLine(3, "2026-12-16T08:30:02Z", { type: "run.finished", runId: "run_side_1", outcome: "completed" }),
    ],
    passExplicitPanelThreadId: true,
  });
  await click([...host.querySelectorAll<HTMLElement>("button")].find((button) => button.getAttribute("aria-label")?.startsWith("Preview report.md")) ?? null);
  expect(panelOf(parentRef).surfaces.at(-1)).toMatchObject({ kind: "file", id: "attachment:att_1", threadId: "side-att" });
  expect(panelOf(parentRef).activeSurfaceId).toBe("attachment:att_1");
  expect(panelOf(sideRef).surfaces).toEqual([]);
});

it("shows the Side Chat's own turn in Changes, and Changes opened for the main thread is the main thread's again", () => {
  const ref = scopeThreadRef(GOAT2_ENVIRONMENT_ID, ThreadId.make("main-diff"));
  const store = useRightPanelStore.getState();
  store.openDiff(ref, "side-diff");
  expect(panelOf(ref).surfaces).toEqual([{ id: "diff", kind: "diff", threadId: "side-diff" }]);
  store.open(ref, "diff");
  expect(panelOf(ref).surfaces).toEqual([{ id: "diff", kind: "diff" }]);
  // The diff shortcut on a side chat's Changes turns to the main thread's first, then hides the panel.
  store.openDiff(ref, "side-diff");
  store.toggle(ref, "diff");
  expect(panelOf(ref)).toMatchObject({ isOpen: true, surfaces: [{ id: "diff", kind: "diff" }] });
  expect(panelOf(ref).surfaces[0]).not.toHaveProperty("threadId");
  store.toggle(ref, "diff");
  expect(panelOf(ref).isOpen).toBe(false);
  store.openAgents(ref, "agent-1", "side-diff");
  expect(panelOf(ref).surfaces.at(-1)).toMatchObject({ kind: "agents", selectedAgentKey: "agent-1", threadId: "side-diff" });
  store.open(ref, "agents");
  expect(panelOf(ref).surfaces.at(-1)).toEqual({ id: "agents", kind: "agents" });
});

function PanelProbe({ threadRef, onRefs }: { readonly threadRef: ScopedThreadRef | undefined; readonly onRefs: (value: unknown) => void }) {
  onRefs([usePanelThreadRef(threadRef)?.threadId ?? null, usePanelThreadId(threadRef?.threadId ?? null)]);
  return null;
}

it("sends openers to the panel around them, to their own thread without one, and nowhere without a thread", () => {
  const side = scopeThreadRef(GOAT2_ENVIRONMENT_ID, ThreadId.make("side-x"));
  const seen: unknown[] = [];
  const root = createRoot(document.createElement("div"));
  const probe = (threadRef: ScopedThreadRef | undefined) => createElement(PanelProbe, { threadRef, onRefs: (value) => seen.push(value) });
  for (const node of [createElement(PanelThreadContext, { value: "main-x" }, probe(side)), probe(side), createElement(PanelThreadContext, { value: "main-x" }, probe(undefined))]) {
    act(() => root.render(node));
  }
  expect(seen).toEqual([["main-x", "main-x"], ["side-x", "side-x"], [null, null]]);
  act(() => root.unmount());
});

it("opens a turn's changed file from a Side Chat in Changes for the side thread that ran the turn", async () => {
  const { host, parentRef, sideRef } = mountSideTimeline({
    ...localPair("turn"),
    lines: runLines("side-turn", [
      { type: "file_change", fileName: "src/app.ts", additions: 3, deletions: 1, changes: [{ operation: "update", path: "src/app.ts" }] },
      answer("Changed it."),
    ]),
    passExplicitPanelThreadId: true,
  });
  const buttonWith = (text: string) => [...host.querySelectorAll<HTMLElement>("button")].find((button) => button.textContent?.includes(text)) ?? null;
  await click(buttonWith("1 file changed"));
  await click(buttonWith("Open diff"));
  expect(panelOf(parentRef).activeSurfaceId).toBe("diff");
  expect(panelOf(parentRef).surfaces.at(-1)).toEqual({ id: "diff", kind: "diff", threadId: "side-turn" });
  const selection = (ref: ScopedThreadRef) => selectThreadDiffPanelSelection(useDiffPanelStore.getState().byThreadKey, ref);
  expect(selection(sideRef).kind).not.toBe("branch");
  expect(selection(parentRef)).toEqual({ kind: "branch", baseRef: null });
  expect(panelOf(sideRef).surfaces).toEqual([]);
});

it("opens a generated image's details in the panel around the Side Chat and keeps the thread that made it", async () => {
  const side = scopeThreadRef(GOAT2_ENVIRONMENT_ID, ThreadId.make("side-gen"));
  const main = scopeThreadRef(GOAT2_ENVIRONMENT_ID, ThreadId.make("main-gen"));
  const host = document.createElement("div");
  document.body.appendChild(host);
  const root = createRoot(host);
  const toolImages = [{ threadId: "side-gen", itemId: "img-1", index: 0, label: "A goat", mediaGen: { kind: "image", status: "completed", attachmentId: "gen_1", prompt: "A goat" } }];
  const rowContext = { threadRef: side, workspaceRoot: "/repo", onImageExpand: vi.fn() };
  cleanup = () => { act(() => root.unmount()); host.remove(); };
  act(() => root.render(
    createElement(PanelThreadContext, { value: "main-gen" },
      createElement(TimelineRowCtx.Provider, { value: rowContext as never }, createElement(ViewedToolImages, { toolImages: toolImages as never }))),
  ));
  await click(host.querySelector<HTMLElement>("[data-media-gen-inspect]"));
  expect(panelOf(main).surfaces).toEqual([expect.objectContaining({ kind: "media", attachmentId: "gen_1", threadId: "side-gen" })]);
  expect(panelOf(side).surfaces).toEqual([]);
});
