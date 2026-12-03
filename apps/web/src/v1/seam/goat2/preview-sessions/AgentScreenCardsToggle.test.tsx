// @vitest-environment jsdom
import { act } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, expect, it, vi } from "vitest";
import { AgentScreenCardsToggle } from "./AgentScreenCardsToggle.tsx";
import { PreviewSessionCards, type PreviewCard } from "./PreviewSessionStack.tsx";
import { usePreviewSessionStack } from "./previewSessionStackStore.ts";

const state = vi.hoisted(() => ({ cards: [] as Array<{ id: string; threadId: string; target: string; thread: string; status: "working"; kind: "desktop" | "browser" | "unresolved" }>, stop: vi.fn() }));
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
  expect(host.querySelector('[aria-label="Stop desktop computer use"]')).not.toBeNull();
  expect(host.querySelector("[data-agent-screen-toggle]")).toBeNull();
  await click('[aria-label="Stop desktop computer use"]'); expect(state.stop).toHaveBeenCalled();
});

it("hides desktop stop for browser-only sessions and retains it for mixed sessions", async () => {
  const browser = { ...card, id: "tab", kind: "browser" as const };
  state.cards = [browser];
  await act(async () => root.render(<AgentScreenCardsToggle threadId="one" />));
  expect(host.querySelector('[aria-label="Stop desktop computer use"]')).toBeNull();
  expect(host.querySelector('[data-agent-screen-toggle]')).not.toBeNull();
  state.cards = [browser, card];
  await act(async () => root.render(<AgentScreenCardsToggle threadId="one" />));
  expect(host.querySelector('[aria-label="Stop desktop computer use"]')?.getAttribute("title")).toContain("browser sessions continue");
});

it("shows the unresolved card toggle without offering desktop stop", async () => {
  state.cards = [{ ...card, kind: "unresolved", target: "" }];
  await act(async () => root.render(<AgentScreenCardsToggle threadId="one" />));
  expect(host.querySelector('[aria-label="Stop desktop computer use"]')).toBeNull();
  expect(host.querySelector('[data-agent-screen-toggle]')).not.toBeNull();
});

it("keeps browser Stop while desktop emergency stop does not pause or take over the browser", async () => {
  const browser = { ...card, id: "tab", kind: "browser" as const };
  const stop = vi.fn();
  await act(async () => root.render(<PreviewSessionCards cards={[browser, card]} stopped onStop={stop} onTakeOver={() => {}} onResume={() => {}} />));
  const articles = host.querySelectorAll("article");
  expect(articles[0]?.textContent).toContain("Use Stop in the thread composer to end the turn.");
  expect(articles[0]?.querySelector('[aria-label="Take over"]')).toBeNull();
  expect(articles[0]?.querySelector('[aria-label="Resume"]')).toBeNull();
  expect(articles[1]?.querySelector('[aria-label="Resume"]')).not.toBeNull();
  await act(async () => articles[0]?.querySelector<HTMLButtonElement>('[aria-label="Stop"]')?.click());
  expect(stop).toHaveBeenCalledWith(browser);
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

it("closes a pinned card after its session stops", async () => {
  await act(async () => root.render(<PreviewSessionCards threadId="one" cards={[card]} stopped={false} onStop={() => {}} onTakeOver={() => {}} onResume={() => {}} />));
  await click('[aria-label="Pin"]');
  await act(async () => root.render(<PreviewSessionCards threadId="one" cards={[]} stopped={false} onStop={() => {}} onTakeOver={() => {}} onResume={() => {}} />));
  expect(host.querySelector("article")).not.toBeNull();
  await click('[aria-label="Close"]');
  expect(host.querySelector("article")).toBeNull();
});

it("remembers the expanded card per thread across remounts", async () => {
  const view = <PreviewSessionCards threadId="one" cards={[card]} stopped={false} onStop={() => {}} onTakeOver={() => {}} onResume={() => {}} />;
  await act(async () => root.render(view));
  await click('[aria-label="Expand"]');
  expect(host.querySelector('[data-expanded="true"]')).not.toBeNull();
  await act(async () => root.render(null));
  await act(async () => root.render(view));
  expect(host.querySelector('[data-expanded="true"]')).not.toBeNull();
});
