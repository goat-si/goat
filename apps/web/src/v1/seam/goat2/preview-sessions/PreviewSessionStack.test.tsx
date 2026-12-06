// @vitest-environment jsdom
import { act } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, expect, it, vi } from "vitest";

const localMachine = vi.hoisted(() => ({ name: null as string | null }));
vi.mock("../browser/localMachineName", () => ({ useLocalMachineName: () => localMachine.name }));

import { PreviewSessionCards, type PreviewCard } from "./PreviewSessionStack.tsx";
import { usePreviewSessionStack } from "./previewSessionStackStore.ts";
import { useEscEmergencyStop } from "../cua/ComputerUseEscStopNotice.tsx";

(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;
const container = document.createElement("div");
const root = createRoot(container);
afterEach(() => { act(() => root.render(null)); vi.restoreAllMocks(); localMachine.name = null; });

const card: PreviewCard = { id: "app", target: "Notes", thread: "Draft", status: "working", kind: "desktop" };
const props = { cards: [card], stopped: false, onStop: vi.fn(), onTakeOver: vi.fn(), onResume: vi.fn() };

it("shows compact cards, expands, pins a stopped session, and removes it when unpinned", async () => {
  await act(async () => root.render(<PreviewSessionCards {...props} />));
  expect(container.textContent).toContain("Notes");
  expect(container.querySelector('[data-expanded="true"]')).toBeNull();
  await act(async () => container.querySelector<HTMLButtonElement>('[aria-label="Expand"]')?.click());
  expect(container.querySelector('[data-expanded="true"]')).not.toBeNull();
  await act(async () => container.querySelector<HTMLButtonElement>('[aria-label="Pin"]')?.click());
  await act(async () => root.render(<PreviewSessionCards {...props} cards={[]} />));
  expect(container.textContent).toContain("Stopped");
  await act(async () => container.querySelector<HTMLButtonElement>('[aria-label="Unpin"]')?.click());
  expect(container.textContent).toBe("");
});

it("sends stop and takeover separately and offers resume while stopped", async () => {
  await act(async () => root.render(<PreviewSessionCards {...props} />));
  await act(async () => container.querySelector<HTMLButtonElement>('[aria-label="Stop"]')?.click());
  await act(async () => container.querySelector<HTMLButtonElement>('[aria-label="Take over"]')?.click());
  expect(props.onStop).toHaveBeenCalledWith(card);
  expect(props.onTakeOver).toHaveBeenCalledWith(card);
  await act(async () => root.render(<PreviewSessionCards {...props} stopped />));
  await act(async () => container.querySelector<HTMLButtonElement>('[aria-label="Resume"]')?.click());
  expect(props.onResume).toHaveBeenCalled();
});

it("keeps the latest screenshot while control is paused", async () => {
  const picture = { ...card, image: "https://example.test/screen.png" };
  await act(async () => root.render(<PreviewSessionCards {...props} cards={[picture]} stopped />));
  expect(container.querySelector("img")?.getAttribute("src")).toBe(picture.image);
  expect(container.textContent).toContain("Paused, you’re in control");
});

it("masks a browser screenshot with no thread identity", async () => {
  const browser: PreviewCard = { id: "tab", target: "example.test", thread: "Draft", status: "working", kind: "browser", image: "https://example.test/screen.png" };
  await act(async () => root.render(<PreviewSessionCards {...props} cards={[browser]} />));
  expect(container.querySelector('[data-browser-card-mask="unknown"]')).not.toBeNull();
  expect(container.querySelector("img")).toBeNull();
});

it("makes controls focusable and Escape collapses without invoking actions when desktop emergency stop is inactive", async () => {
  const stop = vi.fn(); const take = vi.fn();
  const browserCard: PreviewCard = { id: "tab", target: "example.test", thread: "Draft", status: "working", kind: "browser" };
  await act(async () => root.render(<PreviewSessionCards {...props} cards={[browserCard]} onStop={stop} onTakeOver={take} />));
  const buttons = [...container.querySelectorAll("button")];
  for (const button of buttons) { expect(button.tabIndex).toBe(0); expect(button.className).toContain("focus-visible:outline"); }
  const expand = container.querySelector<HTMLButtonElement>('[aria-label="Expand"]')!;
  expect(expand.getAttribute("aria-expanded")).toBe("false");
  await act(async () => expand.click());
  expect(expand.getAttribute("aria-expanded")).toBe("true");
  const emergencyStop = vi.fn((event: KeyboardEvent) => { if (!event.defaultPrevented) stop(); });
  window.addEventListener("keydown", emergencyStop);
  await act(async () => window.dispatchEvent(new KeyboardEvent("keydown", { key: "Escape", bubbles: true, cancelable: true })));
  window.removeEventListener("keydown", emergencyStop);
  expect(stop).not.toHaveBeenCalled();
  expect(expand.getAttribute("aria-expanded")).toBe("false");
  expect(stop).not.toHaveBeenCalled(); expect(take).not.toHaveBeenCalled();
});

it("shows the v1 no-frame state and the last screen-cell image", async () => {
  await act(async () => root.render(<PreviewSessionCards {...props} />));
  expect(container.textContent).toContain("No preview");
  await act(async () => root.render(<PreviewSessionCards {...props} cards={[{ ...card, image: "https://example.test/screen.png" }]} />));
  expect(container.querySelector("img")?.getAttribute("src")).toBe("https://example.test/screen.png");
  expect(container.textContent).not.toContain("No preview");
});

it("stops a focused non-expanded browser preview on Escape, collapses first when expanded, and ignores Escape on desktop cards", async () => {
  const browserCard: PreviewCard = { id: "tab-1", threadId: "t-b", target: "example.test", thread: "Web task", status: "working", kind: "browser" };
  const stop = vi.fn();
  document.body.append(container);
  try {
    await act(async () => root.render(<PreviewSessionCards {...props} cards={[browserCard]} onStop={stop} />));
    const article = container.querySelector<HTMLElement>("article")!;
    const expandBtn = container.querySelector<HTMLButtonElement>('[aria-label="Expand"]')!;
    expandBtn.focus();

    // Non-expanded focused browser card: Escape stops the browser session.
    await act(async () => {
      expandBtn.dispatchEvent(new KeyboardEvent("keydown", { key: "Escape", bubbles: true, cancelable: true }));
    });
    expect(stop).toHaveBeenCalledTimes(1);
    expect(stop).toHaveBeenCalledWith(browserCard);

    // Expanded focused browser card: first Escape collapses without stopping; second Escape stops.
    stop.mockClear();
    await act(async () => expandBtn.click());
    expect(article.getAttribute("data-expanded")).toBe("true");
    await act(async () => {
      expandBtn.dispatchEvent(new KeyboardEvent("keydown", { key: "Escape", bubbles: true, cancelable: true }));
    });
    expect(article.getAttribute("data-expanded")).toBe("false");
    expect(stop).not.toHaveBeenCalled();

    await act(async () => {
      expandBtn.dispatchEvent(new KeyboardEvent("keydown", { key: "Escape", bubbles: true, cancelable: true }));
    });
    expect(stop).toHaveBeenCalledTimes(1);
    expect(stop).toHaveBeenCalledWith(browserCard);

    // Desktop card focused & non-expanded: Escape does NOT call per-card onStop (native/Electron CUA handles desktop Escape).
    stop.mockClear();
    await act(async () => root.render(<PreviewSessionCards {...props} cards={[card]} onStop={stop} />));
    const desktopExpand = container.querySelector<HTMLButtonElement>('[aria-label="Expand"]')!;
    desktopExpand.focus();
    await act(async () => {
      desktopExpand.dispatchEvent(new KeyboardEvent("keydown", { key: "Escape", bubbles: true, cancelable: true }));
    });
    expect(stop).not.toHaveBeenCalled();
  } finally {
    container.remove();
  }
});

it("yields focused browser Escape to host-wide desktop emergency stop when any desktop session is active (mixed same-thread or cross-thread)", async () => {
  const browserCard: PreviewCard = { id: "tab-1", threadId: "t-b", target: "example.test", thread: "Web task", status: "working", kind: "browser" };
  const desktopCard: PreviewCard = { id: "app-1", threadId: "t-other", target: "Notes", thread: "Desktop task", status: "working", kind: "desktop" };
  const stopBrowser = vi.fn();
  const emergencyStop = vi.fn();
  function MixedHarness({ cards, desktopActive, stopped }: { cards: readonly PreviewCard[]; desktopActive?: boolean; stopped: boolean }) {
    useEscEmergencyStop({ active: !stopped && (desktopActive ?? cards.some((c) => c.kind === "desktop" && c.status !== "stopped")), onEmergencyStop: emergencyStop });
    return <PreviewSessionCards {...props} cards={cards} desktopActive={desktopActive} stopped={stopped} onStop={stopBrowser} />;
  }
  document.body.append(container);
  try {
    // 1. Mixed same-thread: both browser and desktop cards mounted; focus inside browser card -> desktop emergency stop wins.
    await act(async () => root.render(<MixedHarness cards={[browserCard, desktopCard]} stopped={false} />));
    const browserArticle = [...container.querySelectorAll<HTMLElement>("article")].find((a) => a.textContent?.includes("example.test"))!;
    const browserExpand = browserArticle.querySelector<HTMLButtonElement>('[aria-label="Expand"]')!;
    browserExpand.focus();
    await act(async () => {
      browserExpand.dispatchEvent(new KeyboardEvent("keydown", { key: "Escape", bubbles: true, cancelable: true }));
    });
    expect(emergencyStop).toHaveBeenCalledWith("keyboard");
    expect(stopBrowser).not.toHaveBeenCalled();

    // 2. Cross-thread: only browser card shown in current thread, but another thread has an active desktop session (`desktopActive={true}`).
    emergencyStop.mockClear();
    stopBrowser.mockClear();
    await act(async () => root.render(<MixedHarness cards={[browserCard]} desktopActive={true} stopped={false} />));
    const singleExpand = container.querySelector<HTMLButtonElement>('[aria-label="Expand"]')!;
    singleExpand.focus();
    await act(async () => {
      singleExpand.dispatchEvent(new KeyboardEvent("keydown", { key: "Escape", bubbles: true, cancelable: true }));
    });
    expect(emergencyStop).toHaveBeenCalledWith("keyboard");
    expect(stopBrowser).not.toHaveBeenCalled();

    // 3. Once desktop is emergency-stopped (`stopped={true}`), focused browser Escape stops the browser card.
    emergencyStop.mockClear();
    await act(async () => root.render(<MixedHarness cards={[browserCard]} desktopActive={true} stopped={true} />));
    const afterStopExpand = container.querySelector<HTMLButtonElement>('[aria-label="Expand"]')!;
    afterStopExpand.focus();
    await act(async () => {
      afterStopExpand.dispatchEvent(new KeyboardEvent("keydown", { key: "Escape", bubbles: true, cancelable: true }));
    });
    expect(emergencyStop).not.toHaveBeenCalled();
    expect(stopBrowser).toHaveBeenCalledWith(browserCard);
  } finally {
    container.remove();
  }
});

it("says on a browser card which engine drives the tab and on which machine; a desktop app card has no engine pill", async () => {
  localMachine.name = "mac-studio";
  const browserCard: PreviewCard = { id: "tab", target: "example.test", thread: "Draft", status: "working", kind: "browser" };
  await act(async () => root.render(<PreviewSessionCards {...props} cards={[browserCard, card]} />));
  const [browserArticle, desktopArticle] = [...container.querySelectorAll("article")];
  expect(browserArticle?.querySelector("[data-browser-engine-pill]")?.textContent).toBe("in GOAT browser · mac-studio");
  expect(desktopArticle?.querySelector("[data-browser-engine-pill]")).toBeNull();
  // A stopped (pinned) browser card keeps saying where it ran.
  await act(async () => browserArticle?.querySelector<HTMLButtonElement>('[aria-label="Pin"]')?.click());
  await act(async () => root.render(<PreviewSessionCards {...props} cards={[]} />));
  expect(container.querySelector("article [data-browser-engine-pill]")?.textContent).toBe("in GOAT browser · mac-studio");
});

it("isolates pinned cards per thread in previewSessionStackStore and restores per-state TONE and handoffReason (DF-506, DF-509)", async () => {
  usePreviewSessionStack.setState({ shown: {}, hidden: {}, expanded: {}, pinned: {}, narrow: false });
  const cardA: PreviewCard = {
    id: "app-a",
    threadId: "thread-a",
    target: "Notes",
    bundleId: "com.apple.Notes",
    thread: "Thread A",
    status: "waiting",
    kind: "desktop",
    handoffReason: "Approve sign-in prompt in Notes",
  };
  const cardB: PreviewCard = {
    id: "app-b",
    threadId: "thread-b",
    target: "Calculator",
    thread: "Thread B",
    status: "working",
    kind: "desktop",
  };

  await act(async () => root.render(<PreviewSessionCards {...props} threadId="thread-a" cards={[cardA]} />));
  expect(container.querySelector('[data-status-tone="waiting"]')?.className).toContain("bg-amber-500");
  expect(container.querySelector('[data-handoff-reason]')?.textContent).toContain("Approve sign-in prompt in Notes");
  expect(container.querySelector('[data-card-app-icon="desktop"]')).not.toBeNull();

  // Pin cardA on thread-a.
  await act(async () => container.querySelector<HTMLButtonElement>('[aria-label="Pin"]')?.click());
  expect(Object.keys(usePreviewSessionStack.getState().pinned["thread-a"] ?? {})).toEqual(["app-a"]);

  // Switching to thread-b must NOT show thread-a's pinned card.
  await act(async () => root.render(<PreviewSessionCards {...props} threadId="thread-b" cards={[cardB]} />));
  expect(container.querySelectorAll("article")).toHaveLength(1);
  expect(container.textContent).toContain("Calculator");
  expect(container.textContent).not.toContain("Notes");
  expect(container.querySelector('[data-status-tone="working"]')?.className).toContain("bg-emerald-500");

  // Returning to thread-a after turn ends preserves cardA in dimmed stopped state.
  await act(async () => root.render(<PreviewSessionCards {...props} threadId="thread-a" cards={[]} />));
  expect(container.querySelectorAll("article")).toHaveLength(1);
  expect(container.textContent).toContain("Notes");
  expect(container.textContent).toContain("Stopped");
  expect(container.querySelector('[data-status-tone="stopped"]')?.className).toContain("bg-muted-foreground/60");
  await act(async () => {
    usePreviewSessionStack.setState({ shown: {}, hidden: {}, expanded: {}, pinned: {}, narrow: false });
  });
});
