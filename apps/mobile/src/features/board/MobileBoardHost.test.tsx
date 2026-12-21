// @vitest-environment jsdom
import { act } from "react";
import { createRoot } from "react-dom/client";
import { describe, expect, it, vi } from "vite-plus/test";
import { EnvironmentId, ThreadId } from "@goat2/contracts";
const mock = vi.hoisted(() => ({
  retry: vi.fn(),
  dismiss: null as null | (() => void),
  state: { status: "loading" } as Record<string, unknown>,
}));
vi.mock("./useMobileBoard", () => ({ useMobileBoard: () => ({ boardId: "brd_thread", state: mock.state, retry: mock.retry, markRead: vi.fn() }) }));
vi.mock("../../state/entities", () => ({ useQuietThreadShells: () => [] }));
vi.mock("../../i18n/safeGT", () => ({ useSafeGT: () => (value: string) => value }));
vi.mock("react-native", () => ({ Platform: { OS: "ios" }, ActivityIndicator: () => <progress />, View: ({ children }: any) => <div>{children}</div>, Text: ({ children }: any) => <span>{children}</span>, Pressable: ({ children, onPress }: any) => <button onClick={onPress}>{children}</button> }));
vi.mock("./MobileBoardSheet", () => ({
  MobileBoardSheet: ({ visible, onDismiss, children }: any) => {
    mock.dismiss = onDismiss ?? null;
    return visible ? <section>{children}</section> : null;
  },
}));
vi.mock("./MobileBoardAdaptiveSplit", () => ({ MobileBoardAdaptiveSplit: ({ overview, detail, footer }: { overview: React.ReactNode; detail: React.ReactNode; footer?: React.ReactNode }) => <><span>split</span>{overview}{detail}{footer}</> }));
vi.mock("./MobileBoardOverview", () => ({ MobileBoardOverview: ({ onSelectChannel, onJump }: { onSelectChannel: (channel: string) => void; onJump: (seq: number) => void }) => <>
  <button type="button" onClick={() => onSelectChannel("bugs")}>Bugs</button>
  <button type="button" onClick={() => onJump(2)}>Jump</button>
</> }));
vi.mock("./MobileBoardAttention", () => ({ MobileBoardAttention: () => null }));
vi.mock("./MobileBoardTimeline", () => ({ MobileBoardTimeline: ({ selectedChannel, jumpSeq }: { selectedChannel: string; jumpSeq: number | null }) => <output>{selectedChannel}/{jumpSeq}</output> }));
vi.mock("./MobileBoardSteer", () => ({ MobileBoardSteer: () => null }));
const rescuePush = vi.hoisted(() => vi.fn());
vi.mock("./MobileBoardRescue", () => ({
  MobileBoardRescue: ({ onBeforeNavigate }: { onBeforeNavigate?: (go: () => void) => void }) => (
    <button type="button" aria-label="Rescue open thread" onClick={() => onBeforeNavigate?.(rescuePush)} />
  ),
}));
import { MobileBoardHost } from "./MobileBoardHost";
import { openBoard, useBoardEntry } from "../../lib/threadBoardEntry";
import { scopedThreadKey } from "../../lib/scopedEntities";
Object.assign(globalThis, { IS_REACT_ACT_ENVIRONMENT: true });

const environmentId = EnvironmentId.make("env");
const threadId = ThreadId.make("thread");
const key = scopedThreadKey(environmentId, threadId);
function Probe() {
  const entry = useBoardEntry(key);
  return <i>{entry === null ? "none" : `${entry.needsYou}/${entry.active}`}</i>;
}
function mount() {
  const container = document.createElement("div");
  const root = createRoot(container);
  const render = () =>
    act(() =>
      root.render(
        <>
          <MobileBoardHost environmentId={environmentId} threadId={threadId} canOperateThread />
          <Probe />
        </>,
      ),
    );
  render();
  return { container, render, probe: () => container.querySelector("i")!.textContent, unmount: () => act(() => root.unmount()) };
}

describe("MobileBoardHost", () => {
  it("draws nothing over the thread and opens its sheet through the published entry", () => {
    mock.state = { status: "loading" };
    const view = mount();
    expect(view.probe()).toBe("none");
    expect(openBoard(key)).toBe(false);
    const ask = (n: number) => ({ rootEventId: "r" + n, highest: "ask", firstSeq: n, latestSeq: n, entries: [{ eventId: "e" + n, seq: n, kind: "ask", author: { type: "member", memberId: "m" } }] });
    mock.state = { status: "ready", patch: { summary: { attentionCount: 2, activeCount: 3, readOnly: false, tombstoned: false }, members: [{ memberId: "m", threadKey: "t", active: true }], events: [], attention: [ask(1), ask(2)] } };
    view.render();
    expect(view.probe()).toBe("2/3");
    // No strip: until something opens the Board the host renders nothing at all.
    expect(view.container.querySelector("section")).toBeNull();
    expect(view.container.querySelector("button")).toBeNull();
    act(() => void openBoard(key));
    expect(view.container.querySelector("section")?.textContent).toContain("split");
    // A reload keeps the open sheet with a spinner instead of dropping it and popping it back later.
    mock.state = { status: "loading" };
    view.render();
    expect(view.container.querySelector("section progress")).not.toBeNull();
    expect(view.probe()).toBe("none");
    mock.state = { status: "ready", patch: { summary: { attentionCount: 0, activeCount: 1, readOnly: false, tombstoned: false }, members: [], events: [], attention: [] } };
    view.render();
    expect(view.container.querySelector("section")?.textContent).toContain("split");
    // A board that is gone closes the sheet.
    mock.state = { status: "none" };
    view.render();
    expect(view.container.querySelector("section")).toBeNull();
    view.unmount();
    expect(openBoard(key)).toBe(false);
  });

  it("keeps a known board in the menu after an error and offers retry in the sheet", () => {
    mock.state = { status: "error", message: "failed", boardKnown: true };
    const view = mount();
    expect(view.probe()).toBe("0/0");
    act(() => void openBoard(key));
    const button = Array.from(view.container.querySelectorAll("button")).find((item) => item.textContent === "Try again");
    expect(button).toBeDefined();
    act(() => button!.click());
    expect(mock.retry).toHaveBeenCalledOnce();
    mock.state = { status: "error", message: "failed", boardKnown: false };
    view.render();
    expect(view.probe()).toBe("none");
    view.unmount();
  });
});

it("clears a channel filter before sending an outcome jump to the timeline", () => {
  mock.state = { status: "ready", patch: { summary: { epoch: "e" }, members: [], events: [{ seq: 2, channel: "release" }], attention: [] } };
  const view = mount();
  act(() => void openBoard(key));
  const actions = view.container.querySelectorAll("button");
  act(() => actions[0]!.click());
  expect(view.container.querySelector("output")?.textContent).toBe("bugs/");
  act(() => actions[1]!.click());
  expect(view.container.querySelector("output")?.textContent).toBe("all/2");
  view.unmount();
});

it.each([
  ["not_available", "{machine} is unavailable"],
  ["remote_outdated", "Update GOAT on {machine}"],
])("offers a retry for a remote %s before the first snapshot", (code, copy) => {
  mock.state = { status: "error", code, message: "host refusal", boardKnown: false };
  const remote = ThreadId.make("goat2-remote:peer:thread");
  const container = document.createElement("div");
  const root = createRoot(container);
  try {
    act(() => root.render(<MobileBoardHost environmentId={environmentId} threadId={remote} canOperateThread />));
    act(() => { expect(openBoard(scopedThreadKey(environmentId, remote))).toBe(true); });
    expect(container.textContent).toContain(copy);
    expect(container.textContent).toContain("Try again");
  } finally { act(() => root.unmount()); }
});

it("defers Rescue Open thread navigation until the iOS Board sheet finishes dismissing", () => {
  rescuePush.mockReset();
  mock.state = {
    status: "ready",
    patch: { summary: { epoch: "e1", activeCount: 1, attentionCount: 0, readOnly: false, tombstoned: false }, members: [{ memberId: "m1", threadKey: "worker-1", active: true }], events: [], attention: [] },
  };
  const view = mount();
  try {
    act(() => void openBoard(key));
    const openBtn = view.container.querySelector<HTMLButtonElement>('button[aria-label="Rescue open thread"]');
    expect(openBtn).not.toBeNull();
    act(() => openBtn!.click());
    // Sheet closed, navigation must wait for iOS onDismiss.
    expect(view.container.querySelector("section")).toBeNull();
    expect(rescuePush).not.toHaveBeenCalled();

    expect(mock.dismiss).not.toBeNull();
    act(() => mock.dismiss?.());
    expect(rescuePush).toHaveBeenCalledTimes(1);
  } finally {
    view.unmount();
  }
});
