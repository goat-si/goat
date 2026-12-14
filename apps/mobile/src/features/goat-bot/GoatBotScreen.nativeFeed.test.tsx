// @vitest-environment jsdom
import "./goatBotScreenTestHarness";
import type { GoatBotRow } from "@goat2/client-runtime/goatBot";
import { HeaderHeightContext } from "@react-navigation/elements";
import { act, useImperativeHandle } from "react";
import { Platform } from "react-native";
import { afterEach, expect, it, vi } from "vite-plus/test";

vi.mock("./useGoatBotSettingsSheet", () => ({ useGoatBotSettingsSheet: () => undefined }));
vi.mock("./GoatBotHeroFace", () => ({ GoatBotHeroFace: () => null }));
// The chat switcher (#4246) reads chat titles from the thread store.
vi.mock("../../state/entities", () => ({ useThreadShell: () => null }));
// PRD Part 12: this launch runs the GOAT Bot chat on the native thread feed.
vi.mock("../../perf/part12Flags", () => ({ part12Flags: () => ({ "mobile.feedBot": "native" }) }));
vi.mock("../../native/native-glass", () => ({ NATIVE_LIQUID_GLASS_SUPPORTED: true }));
vi.mock("../../state/workspace", () => ({ useWorkspaceState: () => ({ environments: [] }) }));
const nativeFeed = vi.hoisted(() => ({ mounted: 0, top: undefined as number | undefined }));
const historyState = vi.hoisted(() => ({
  edge: null as null | ((event: unknown) => void),
  scroll: null as null | ((event: unknown) => void),
  revision: 0,
  controls: undefined as
    | undefined
    | {
        readonly cursor?: string | null;
        readonly hasMoreHistory: boolean;
        readonly loading: boolean;
        readonly error: string | null;
        readonly onLoadEarlier: () => void;
        readonly onLoadThrough: (entryId: string) => Promise<boolean>;
      },
}));
vi.mock("./useGoatBotHistoryControls", () => ({
  useGoatBotHistoryControls: () => historyState.controls,
}));
vi.mock("../../../modules/goat-thread-feed/src/GoatThreadFeedView.tsx", () => ({
  GoatThreadFeedView: (props: {
    contentInsetTop?: number; ref: React.Ref<unknown>;
    onHistoryEdge: typeof historyState.edge; onScrollPositionChange: typeof historyState.scroll;
  }) => {
    historyState.edge = props.onHistoryEdge;
    historyState.scroll = props.onScrollPositionChange;
    useImperativeHandle(props.ref, () => ({
      prepareForHistory: async () => ({ rowId: "one", top: 22 }),
      applyRowBatch: async () => ({ accepted: true }),
    }), []);
    nativeFeed.mounted += 1;
    nativeFeed.top = props.contentInsetTop;
    return <div data-testid="native-feed" />;
  },
}));

import { bot, list, render, screenSession, setupComposer } from "./goatBotScreenTestHarness";
import { GoatBotScreen } from "./GoatBotScreen";
import * as mapper from "./goatBotNativeRowMapper";
import defaultThemeVariables from "../../../generated-uniwind-default-theme-variables.json";

const reply = (id: string, extra: Partial<Extract<GoatBotRow, { kind: "bot" }>> = {}): GoatBotRow => ({
  ...bot,
  id,
  tone: "reply",
  text: "Reply " + id,
  options: [],
  ...extra,
});
const linkedView = () => vi.stubGlobal("expo", { modules: { GoatThreadFeed: { get historyRevision() { return historyState.revision; } } }, getViewConfig: (name: string) => (name === "GoatThreadFeed" ? {} : null) });
const settle = () =>
  act(async () => {
    await import("./GoatBotNativeFeed");
    for (let tick = 0; tick < 10; tick += 1) await Promise.resolve();
  });

afterEach(() => {
  vi.unstubAllGlobals();
  list.scrollToIndex.mockClear();
  list.props = null;
  nativeFeed.mounted = 0;
  nativeFeed.top = undefined;
  vi.restoreAllMocks();
  historyState.controls = undefined;
  historyState.revision = 0;
});

it("carries the glass header from the empty RN chat into the first native message", async () => {
  linkedView();
  setupComposer();
  const theme = mapper.goatBotNativeFeedTheme(defaultThemeVariables.light, 16);
  vi.spyOn(mapper, "goatBotNativeFeedTheme").mockReturnValue(theme);
  screenSession.rows = [];
  const chat = (height: number) => (
    <HeaderHeightContext.Provider value={height}>
      <GoatBotScreen visible />
    </HeaderHeightContext.Provider>
  );
  const view = await render(chat(118));
  try {
    await settle();
    expect(list.props).toMatchObject({
      contentInsetAdjustmentBehavior: "automatic",
      contentInsetStartAdjustment: 118,
      scrollToOverflowEnabled: true,
    });
    screenSession.rows = [{
      kind: "user", id: "first", text: "Hi", createdAt: "2026-12-14T04:04:00Z",
      sendKey: null, requestKey: null, delivery: { state: "sent" },
      firstInGroup: true, groupPosition: "single", showReceipt: false,
    }];
    await view.rerender(chat(118));
    expect(nativeFeed.top).toBe(118);
    await view.rerender(chat(64));
    expect(nativeFeed.top).toBe(64);
    screenSession.availability = "offline";
    await view.rerender(chat(64));
    expect(nativeFeed.top).toBe(0);
  } finally {
    screenSession.availability = "ready";
    screenSession.rows = [];
    await view.unmount();
  }
});

it("allows the RN fallback to scroll to the measured header only on iOS", async () => {
  vi.stubGlobal("expo", undefined);
  setupComposer();
  screenSession.rows = [reply("one")];
  const chat = () => (
    <HeaderHeightContext.Provider value={118}>
      <GoatBotScreen visible />
    </HeaderHeightContext.Provider>
  );
  const view = await render(chat());
  try {
    expect(list.props?.contentInsetStartAdjustment).toBe(118);
    Platform.OS = "android";
    await view.rerender(chat());
    expect(list.props?.contentInsetStartAdjustment).toBe(0);
    expect(list.props?.scrollToOverflowEnabled).toBeFalsy();
  } finally {
    Platform.OS = "ios";
    await view.unmount();
  }
});

it("scrolls a chat an alert opened to the alert's row, on the RN list, with the native feed linked", async () => {
  linkedView();
  setupComposer();
  screenSession.rows = [reply("earlier"), reply("ask", { answerQuestionId: "req-1", options: ["Yes", "No"] }), reply("later")];
  const view = await render(<GoatBotScreen visible attentionRequest="req-1" />);
  try {
    await settle();
    expect(list.scrollToIndex).toHaveBeenCalledWith(expect.objectContaining({ index: 1 }));
    expect(nativeFeed.mounted).toBe(0);
    // The alert is handled; the visit stays on the RN list.
    await view.rerender(<GoatBotScreen visible />);
    await settle();
    expect(nativeFeed.mounted).toBe(0);
    expect(((list.props?.data ?? []) as GoatBotRow[]).map((row) => row.id)).toEqual(["earlier", "ask", "later"]);
  } finally {
    await view.unmount();
  }
});

it("draws the RN list directly in a build without the native feed view", async () => {
  vi.stubGlobal("expo", undefined);
  setupComposer();
  screenSession.rows = [reply("one"), reply("two")];
  const view = await render(<GoatBotScreen visible />);
  try {
    // No lazy chunk to wait for: the list is there on the first render.
    expect(((list.props?.data ?? []) as GoatBotRow[]).map((row) => row.id)).toEqual(["one", "two"]);
    await settle();
    expect(nativeFeed.mounted).toBe(0);
  } finally {
    await view.unmount();
  }
});

it("keeps the RN list when the native feed cannot take the palette", async () => {
  linkedView();
  setupComposer();
  screenSession.rows = [reply("one"), reply("two")];
  const view = await render(<GoatBotScreen visible />);
  try {
    await settle();
    // The harness palette names two colors; the native theme refuses it rather than guess the rest.
    expect(nativeFeed.mounted).toBe(0);
    expect(((list.props?.data ?? []) as GoatBotRow[]).map((row) => row.id)).toEqual(["one", "two"]);
  } finally {
    await view.unmount();
  }
});

it("keeps a chat with earlier history on an older build on the RN list so scroll-up auto-load works without a pinned header", async () => {
  linkedView();
  setupComposer();
  screenSession.rows = [reply("one"), reply("two")];
  historyState.controls = {
    cursor: "goat2:before:50",
    hasMoreHistory: true,
    loading: false,
    error: null,
    onLoadEarlier: vi.fn(),
    onLoadThrough: async () => true,
  };
  const view = await render(<GoatBotScreen visible />);
  try {
    // Renders the RN list directly on the first render without waiting for LazyGoatBotNativeFeed.
    expect(nativeFeed.mounted).toBe(0);
    expect(((list.props?.data ?? []) as GoatBotRow[]).map((row) => row.id)).toEqual(["one", "two"]);
    expect(list.props?.ListHeaderComponent).not.toBeNull();
    // Even after all earlier history loads, the same conversation stays on the RN list without flipping.
    historyState.controls = undefined;
    await view.rerender(<GoatBotScreen visible />);
    await settle();
    expect(nativeFeed.mounted).toBe(0);
    expect(((list.props?.data ?? []) as GoatBotRow[]).map((row) => row.id)).toEqual(["one", "two"]);
  } finally {
    await view.unmount();
  }
});

it("keeps a supported chat with earlier history native on revision 1", async () => {
  linkedView();
  setupComposer();
  historyState.revision = 1;
  vi.spyOn(mapper, "goatBotNativeFeedTheme").mockReturnValue(mapper.goatBotNativeFeedTheme(defaultThemeVariables.light, 16));
  screenSession.rows = [reply("one"), reply("two")];
  historyState.controls = {
    cursor: "before", hasMoreHistory: true, loading: false, error: null,
    onLoadEarlier: vi.fn(), onLoadThrough: async () => true,
  };
  const view = await render(<GoatBotScreen visible />);
  try {
    await settle();
    expect(nativeFeed.mounted).toBeGreaterThan(0);
    expect(list.props).toBeNull();
  } finally {
    await view.unmount();
  }
});

it("keeps RN history stable while Bot Home filters work and the tail advances", async () => {
  vi.stubGlobal("expo", undefined);
  setupComposer();
  screenSession.supportsTaskThreads = true;
  const history = Array.from({ length: 110 }, (_, i) => reply("history-" + i, {
    firstInGroup: true, groupPosition: "single",
  }));
  const chat = (i: number) => {
    // buildGoatBotTimeline projects fresh objects when a tool completes.
    screenSession.rows = [...history.map((row) => ({ ...row })), reply("tail", { text: "Streaming " + i })];
    return <GoatBotScreen visible />;
  };
  list.headerRender.mockClear();
  list.editorRender.mockClear();
  list.rowRender.mockClear();
  const view = await render(chat(0));
  try {
    expect(list.rowRender).toHaveBeenCalledWith("history-0");
    expect(list.headerRender).toHaveBeenCalled();
    expect(list.editorRender).toHaveBeenCalled();
    list.rowRender.mockClear();
    list.headerRender.mockClear();
    list.editorRender.mockClear();
    for (let i = 1; i <= 15; i++) await view.rerender(chat(i));
    expect.soft(list.headerRender).not.toHaveBeenCalled();
    expect(view.container.textContent).toContain("Streaming 15");
    expect.soft(list.editorRender.mock.calls.length).toBe(0);
    expect(list.rowRender).toHaveBeenCalledTimes(15);
    expect(list.rowRender.mock.calls.every(([id]) => id === "tail")).toBe(true);
  } finally {
    await view.unmount();
    screenSession.supportsTaskThreads = false;
  }
});

it("resumes RN end-follow after native paging, returning to the bottom and receiving a table", async () => {
  linkedView();
  setupComposer();
  historyState.revision = 1;
  vi.spyOn(mapper, "goatBotNativeFeedTheme").mockReturnValue(mapper.goatBotNativeFeedTheme(defaultThemeVariables.light, 16));
  screenSession.rows = [reply("one"), reply("two")];
  const load = vi.fn();
  historyState.controls = {
    cursor: "p", hasMoreHistory: true, loading: false, error: null,
    onLoadEarlier: load, onLoadThrough: async () => true,
  };
  const view = await render(<GoatBotScreen visible />);
  try {
    await settle();
    await act(async () => historyState.edge!({ nativeEvent: { action: "earlier", rowId: "one", top: 22, atStart: true } }));
    expect(load).toHaveBeenCalledOnce();
    screenSession.rows = [reply("earlier"), ...screenSession.rows];
    historyState.controls = undefined;
    await view.rerender(<GoatBotScreen visible />);
    await act(async () => historyState.scroll!({ nativeEvent: { pinned: true } }));
    screenSession.rows = [...screenSession.rows, reply("rich", { text: "| A | B |\n| --- | --- |\n| 1 | 2 |" })];
    await view.rerender(<GoatBotScreen visible />);
    expect(list.props).toMatchObject({ initialScrollAtEnd: true, maintainScrollAtEnd: true });
  } finally {
    await view.unmount();
  }
});
