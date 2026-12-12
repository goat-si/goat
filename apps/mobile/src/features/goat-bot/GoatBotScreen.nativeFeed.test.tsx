// @vitest-environment jsdom
import "./goatBotScreenTestHarness";
import type { GoatBotRow } from "@goat2/client-runtime/goatBot";
import { act } from "react";
import { afterEach, expect, it, vi } from "vite-plus/test";

vi.mock("./useGoatBotSettingsSheet", () => ({ useGoatBotSettingsSheet: () => undefined }));
vi.mock("./GoatBotHeroFace", () => ({ GoatBotHeroFace: () => null }));
// The chat switcher (#4246) reads chat titles from the thread store.
vi.mock("../../state/entities", () => ({ useThreadShell: () => null }));
// PRD Part 12: this launch runs the GOAT Bot chat on the native thread feed.
vi.mock("../../perf/part12Flags", () => ({ part12Flags: () => ({ "mobile.feedBot": "native" }) }));
vi.mock("../../state/workspace", () => ({ useWorkspaceState: () => ({ environments: [] }) }));
const nativeFeed = vi.hoisted(() => ({ mounted: 0 }));
vi.mock("../../../modules/goat-thread-feed/src/GoatThreadFeedView.tsx", () => ({
  GoatThreadFeedView: () => {
    nativeFeed.mounted += 1;
    return <div data-testid="native-feed" />;
  },
}));

import { bot, list, render, screenSession, setupComposer } from "./goatBotScreenTestHarness";
import { GoatBotScreen } from "./GoatBotScreen";

const reply = (id: string, extra: Partial<Extract<GoatBotRow, { kind: "bot" }>> = {}): GoatBotRow => ({
  ...bot,
  id,
  tone: "reply",
  text: "Reply " + id,
  options: [],
  ...extra,
});
const linkedView = () => vi.stubGlobal("expo", { getViewConfig: (name: string) => (name === "GoatThreadFeed" ? {} : null) });
const settle = () =>
  act(async () => {
    for (let tick = 0; tick < 10; tick += 1) await Promise.resolve();
  });

afterEach(() => {
  vi.unstubAllGlobals();
  list.scrollToIndex.mockClear();
  nativeFeed.mounted = 0;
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
