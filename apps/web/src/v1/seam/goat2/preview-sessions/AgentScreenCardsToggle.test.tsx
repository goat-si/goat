// @vitest-environment jsdom
import { act } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, expect, it, vi } from "vitest";
import { AgentScreenCardsToggle } from "./AgentScreenCardsToggle.tsx";
import { PreviewSessionCards, type PreviewCard } from "./PreviewSessionStack.tsx";
import { usePreviewSessionStack } from "./previewSessionStackStore.ts";

const state = vi.hoisted(() => ({ cards: [] as Array<{ id: string; threadId: string; target: string; thread: string; status: "working"; kind: "desktop" }>, stop: vi.fn() }));
vi.mock("./useComputerUseSessions.ts", () => ({ useComputerUseSessions: () => ({ cards: state.cards, stopped: false, client: { stopComputerUse: state.stop } }) }));
vi.mock("../../assets/assetUrls.ts", () => ({ useAssetUrls: () => [], useAssetUrlState: () => ({ _tag: "Failure" }) }));
(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;
const host = document.createElement("div"); document.body.append(host); const root = createRoot(host);
afterEach(() => { act(() => root.render(null)); state.cards = []; usePreviewSessionStack.setState({ shown: {}, hidden: {}, expanded: {} }); });
const card: PreviewCard & { threadId: string; status: "working"; kind: "desktop" } = { id: "s", threadId: "one", target: "Calendar", thread: "Thread", status: "working", kind: "desktop" };
const click = async (selector: string) => { await act(async () => host.querySelector<HTMLButtonElement>(selector)?.click()); };

it("hides the list toggle without sessions and offers host stop across threads", async () => {
  await act(async () => root.render(<AgentScreenCardsToggle threadId="one" />));
  expect(host.querySelector("[data-agent-screen-toggle]")).toBeNull();
  state.cards = [{ ...card, threadId: "other" }];
  await act(async () => root.render(<AgentScreenCardsToggle threadId="one" />));
  expect(host.querySelector('[aria-label="Stop all agents on screen"]')).not.toBeNull();
  expect(host.querySelector("[data-agent-screen-toggle]")).toBeNull();
  await click('[aria-label="Stop all agents on screen"]'); expect(state.stop).toHaveBeenCalled();
});

it("hides and restores a closed card and remembers shown choice per thread", async () => {
  state.cards = [card];
  function View() {
    const shown = usePreviewSessionStack((s) => s.shown.one !== false);
    return <><AgentScreenCardsToggle threadId="one" />{shown && <PreviewSessionCards threadId="one" cards={[card]} stopped={false} onStop={() => {}} onTakeOver={() => {}} onResume={() => {}} />}</>;
  }
  await act(async () => root.render(<View />));
  await click('[aria-label="Close"]'); expect(host.querySelector("article")).toBeNull();
  expect(host.querySelector("[data-agent-screen-toggle]")?.getAttribute("aria-pressed")).toBe("false");
  await click("[data-agent-screen-toggle]"); expect(host.querySelector("article")).not.toBeNull();
  await click("[data-agent-screen-toggle]"); expect(host.querySelector("article")).toBeNull();
  expect(usePreviewSessionStack.getState().shown.one).toBe(false);
  await click("[data-agent-screen-toggle]"); expect(host.querySelector("article")).not.toBeNull();
});

it("allows a deliberate reveal when the conversation gutter is narrow", async () => {
  state.cards = [card];
  usePreviewSessionStack.setState({ shown: {}, hidden: {}, narrow: { one: true }, revealed: {} });
  await act(async () => root.render(<AgentScreenCardsToggle threadId="one" />));
  expect(host.querySelector("[data-agent-screen-toggle]")?.getAttribute("aria-pressed")).toBe("false");
  await click("[data-agent-screen-toggle]");
  expect(usePreviewSessionStack.getState().revealed.one).toBe(true);
  expect(host.querySelector("[data-agent-screen-toggle]")?.getAttribute("aria-pressed")).toBe("true");
  await click("[data-agent-screen-toggle]");
  expect(usePreviewSessionStack.getState().revealed.one).toBe(false);
});

it("hiding a temporary narrow reveal preserves the wide preference", async () => {
  usePreviewSessionStack.setState({ shown: { one: true }, narrow: { one: true }, revealed: {} });
  state.cards = [card];
  await act(async () => root.render(<AgentScreenCardsToggle threadId="one" />));
  await click("[data-agent-screen-toggle]"); await click("[data-agent-screen-toggle]");
  expect(usePreviewSessionStack.getState().shown.one).toBe(true);
  expect(usePreviewSessionStack.getState().revealed.one).toBe(false);
});
