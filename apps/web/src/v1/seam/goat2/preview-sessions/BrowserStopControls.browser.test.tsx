import { act } from "react";
import { createRoot } from "react-dom/client";
import { expect, it, vi } from "vitest";
import { PreviewSessionCards, type PreviewCard } from "./PreviewSessionStack.tsx";
import { AgentScreenCardsToggle } from "./AgentScreenCardsToggle.tsx";

const state = vi.hoisted(() => ({ cards: [] as PreviewCard[], desktopActive: false, stop: vi.fn(), command: vi.fn() }));
vi.mock("./useComputerUseSessions.ts", () => ({ useComputerUseSessions: () => ({ cards: state.cards, desktopActive: state.desktopActive, stopped: false, client: { stopComputerUse: state.stop, command: state.command } }) }));
vi.mock("../../assets/assetUrls.ts", () => ({ useAssetUrls: () => [], useAssetUrlState: () => ({ _tag: "Failure" }) }));

it("shows only working controls for browser, mixed, and desktop sessions", async () => {
  const host = document.createElement("div"); document.body.append(host); const root = createRoot(host);
  const browser: PreviewCard = { id: "browser", threadId: "t", target: "Browser", thread: "Thread", kind: "browser", status: "working" };
  const desktop: PreviewCard = { id: "desktop", threadId: "t", target: "Notes", thread: "Thread", kind: "desktop", status: "working" };
  const stop = vi.fn();
  const show = async (cards: PreviewCard[], desktopActive: boolean) => { state.cards = cards; state.desktopActive = desktopActive; await act(async () => root.render(<><AgentScreenCardsToggle threadId="t" /><PreviewSessionCards cards={cards} desktopActive={desktopActive} stopped={false} onStop={stop} onTakeOver={() => {}} onResume={() => {}} /></>)); };
  try {
    await show([browser], false);
    expect(host.innerText).not.toContain("Use Stop in the thread composer to end the turn.");
    expect(host.innerText).not.toContain("Esc to stop");
    expect(host.querySelector('[aria-label="Stop all screen sessions"]')).not.toBeNull();
    expect(host.querySelector('[aria-label="Take over"]')).not.toBeNull();
    await act(async () => host.querySelector<HTMLButtonElement>('[aria-label="Stop"]')!.click());
    expect(stop).toHaveBeenCalledWith(browser);
    await show([browser, desktop], true);
    expect(host.querySelector('[aria-label="Stop all screen sessions"]')).not.toBeNull();
    expect(host.querySelectorAll('[aria-label="Take over"]')).toHaveLength(2);
    await show([desktop], true);
    expect(host.querySelector('[aria-label="Stop desktop computer use"]')).not.toBeNull();
    expect(host.querySelector('[aria-label="Take over"]')).not.toBeNull();
  } finally { await act(async () => root.unmount()); host.remove(); }
});
