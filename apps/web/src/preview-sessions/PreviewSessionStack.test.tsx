// @vitest-environment jsdom
import { act } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, expect, it, vi } from "vitest";

const localMachine = vi.hoisted(() => ({ name: null as string | null }));
const hostedTab = vi.hoisted(() => ({
  current: null as { readonly threadId: string; readonly tabId: string; readonly runtimeTabId: string; readonly overlay: null } | null,
}));
vi.mock("../browser/localMachineName", () => ({ useLocalMachineName: () => localMachine.name }));
vi.mock("../browser/hostedBrowserTabs.ts", () => ({
  useGoat2HostedBrowserTab: () => hostedTab.current,
}));

import { BrowserEnginePill } from "../browser/BrowserEnginePill.tsx";
import { PreviewSessionCards, resumePhysicalDevice, type PreviewCard } from "./PreviewSessionStack.tsx";
import { DEVICE_CARD_EXPANDED_WIDTH, DEVICE_CARD_WIDTH_PX, deviceSessionsToPreviewCards } from "./DevicePreviewCard.tsx";
import { usePreviewSessionStack } from "./previewSessionStackStore.ts";
import { stopDesktopComputerUse } from "./surfaceStopControls.ts";
import { useEscEmergencyStop } from "../cua/ComputerUseEscStopNotice.tsx";
import type { DeviceServiceState } from "@goat2/contracts";

(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;
const container = document.createElement("div");
const root = createRoot(container);
afterEach(() => { act(() => root.render(null)); vi.unstubAllGlobals(); vi.restoreAllMocks(); localMachine.name = null; hostedTab.current = null; });

const card: PreviewCard = { id: "app", target: "Notes", thread: "Draft", status: "working", kind: "desktop" };
const props = { cards: [card], stopped: false, onStop: vi.fn(), onTakeOver: vi.fn(), onResume: vi.fn() };

it("does not send Android waitAuth resume to the iOS endpoint", async () => {
  const resume = vi.fn().mockResolvedValue({});
  const refresh = vi.fn();
  const android: PreviewCard = { ...card, kind: "device", deviceId: "android-1", devicePhysical: true, devicePlatform: "android" };
  await resumePhysicalDevice(android, resume, refresh);
  expect(resume).not.toHaveBeenCalled();
  expect(refresh).toHaveBeenCalledTimes(1);
  await resumePhysicalDevice({ ...android, devicePlatform: "ios" }, resume, refresh);
  expect(resume).toHaveBeenCalledTimes(1);
});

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

it("wipes the latest screenshot while control is paused", async () => {
  const picture = { ...card, image: "https://example.test/screen.png" };
  await act(async () => root.render(<PreviewSessionCards {...props} cards={[picture]} stopped />));
  expect(container.querySelector("img")).toBeNull();
  expect(container.textContent).toContain("Paused, you’re in control");
});

it("shows a browser picture with no thread identity", async () => {
  const browser: PreviewCard = { id: "tab", target: "example.test", thread: "Draft", status: "working", kind: "browser", image: "https://example.test/screen.png" };
  await act(async () => root.render(<PreviewSessionCards {...props} cards={[browser]} />));
  expect(container.querySelector('[data-browser-card-mask="unknown"]')).toBeNull();
  expect(container.querySelector("img")?.getAttribute("src")).toBe(browser.image);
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

it("collapses an expanded preview card on bare Escape and never stops browser or desktop cards on bare Escape", async () => {
  const browserCard: PreviewCard = { id: "tab-1", threadId: "t-b", target: "example.test", thread: "Web task", status: "working", kind: "browser" };
  const stop = vi.fn();
  document.body.append(container);
  try {
    await act(async () => root.render(<PreviewSessionCards {...props} cards={[browserCard]} onStop={stop} />));
    const article = container.querySelector<HTMLElement>("article")!;
    const expandBtn = container.querySelector<HTMLButtonElement>('[aria-label="Expand"]')!;
    expandBtn.focus();

    // Non-expanded focused browser card: bare Escape NEVER stops the browser session.
    await act(async () => {
      expandBtn.dispatchEvent(new KeyboardEvent("keydown", { key: "Escape", bubbles: true, cancelable: true }));
    });
    expect(stop).not.toHaveBeenCalled();

    // Expanded focused browser card: bare Escape collapses without stopping; a second bare Escape still does not stop.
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
    expect(stop).not.toHaveBeenCalled();

    // Explicit Stop button stops the browser session.
    const stopBtn = container.querySelector<HTMLButtonElement>('[aria-label="Stop"]')!;
    await act(async () => stopBtn.click());
    expect(stop).toHaveBeenCalledTimes(1);
    expect(stop).toHaveBeenCalledWith(browserCard);

    // Desktop card focused & non-expanded: bare Escape does NOT call onStop.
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

it("ignores bare Escape on mixed browser/desktop cards and routes panic chord to host-wide emergency stop", async () => {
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
    // 1. Mixed same-thread: bare Escape triggers neither stop; panic chord triggers host-wide emergency stop.
    await act(async () => root.render(<MixedHarness cards={[browserCard, desktopCard]} stopped={false} />));
    const browserArticle = [...container.querySelectorAll<HTMLElement>("article")].find((a) => a.textContent?.includes("example.test"))!;
    const browserExpand = browserArticle.querySelector<HTMLButtonElement>('[aria-label="Expand"]')!;
    browserExpand.focus();
    await act(async () => {
      browserExpand.dispatchEvent(new KeyboardEvent("keydown", { key: "Escape", bubbles: true, cancelable: true }));
    });
    expect(emergencyStop).not.toHaveBeenCalled();
    expect(stopBrowser).not.toHaveBeenCalled();

    await act(async () => {
      browserExpand.dispatchEvent(
        new KeyboardEvent("keydown", { key: "Escape", code: "Escape", metaKey: true, shiftKey: true, bubbles: true, cancelable: true }),
      );
    });
    expect(emergencyStop).toHaveBeenCalledWith("keyboard");
    expect(stopBrowser).not.toHaveBeenCalled();

    // 2. Cross-thread: panic chord stops background desktop without stopping browser card.
    emergencyStop.mockClear();
    stopBrowser.mockClear();
    await act(async () => root.render(<MixedHarness cards={[browserCard]} desktopActive={true} stopped={false} />));
    const singleExpand = container.querySelector<HTMLButtonElement>('[aria-label="Expand"]')!;
    singleExpand.focus();
    await act(async () => {
      singleExpand.dispatchEvent(
        new KeyboardEvent("keydown", { key: ".", code: "Period", metaKey: true, bubbles: true, cancelable: true }),
      );
    });
    expect(emergencyStop).toHaveBeenCalledWith("keyboard");
    expect(stopBrowser).not.toHaveBeenCalled();

    // 3. Once desktop is emergency-stopped (`stopped={true}`), bare Escape still does not stop the browser card.
    emergencyStop.mockClear();
    await act(async () => root.render(<MixedHarness cards={[browserCard]} desktopActive={true} stopped={true} />));
    const afterStopExpand = container.querySelector<HTMLButtonElement>('[aria-label="Expand"]')!;
    afterStopExpand.focus();
    await act(async () => {
      afterStopExpand.dispatchEvent(new KeyboardEvent("keydown", { key: "Escape", bubbles: true, cancelable: true }));
    });
    expect(emergencyStop).not.toHaveBeenCalled();
    expect(stopBrowser).not.toHaveBeenCalled();
  } finally {
    container.remove();
  }
});

it("shows logo-only engine/device popovers in the hover layer and hides the bottom boilerplate", async () => {
  localMachine.name = "mac-studio";
  const browserCard: PreviewCard = { id: "tab", target: "example.test", thread: "Draft", status: "working", kind: "browser" };
  document.body.append(container);
  try {
    await act(async () => root.render(<PreviewSessionCards {...props} cards={[browserCard, card]} />));
    const [browserArticle, desktopArticle] = [...container.querySelectorAll("article")];
    expect(browserArticle?.textContent).not.toContain("Use Stop in the thread composer to end the turn.");
    const browserPill = browserArticle?.querySelector<HTMLButtonElement>("[data-browser-engine-pill]");
    expect(browserPill?.getAttribute("data-browser-engine-pill")).toBe("builtin");
    expect(browserPill?.textContent).toBe("");
    expect(browserPill?.getAttribute("aria-label")).toBe("GOAT browser · mac-studio");
    expect(browserArticle?.querySelector("[data-browser-engine-remote-dot]")).toBeNull();
    expect(desktopArticle?.querySelector("[data-browser-engine-pill]")).toBeNull();
    expect(desktopArticle?.querySelector('[data-card-session-info="desktop"]')?.getAttribute("aria-label")).toBe("Desktop · mac-studio");

    // Clicking the browser logo opens the info popover with engine, scope, machine, and thread.
    await act(async () => browserPill?.click());
    const popover = document.querySelector("[data-browser-engine-popover]");
    expect(popover?.textContent).toContain("GOAT browser");
    expect(popover?.textContent).toContain("This Mac");
    expect(popover?.textContent).toContain("mac-studio");
    expect(popover?.textContent).toContain("Draft");

    // Hover-corner overlay stays hidden at rest and reveals on card hover/focus.
    const hoverLayer = browserArticle?.querySelector("[data-card-hover-controls]");
    expect(hoverLayer?.className).toContain("opacity-100");
    await act(async () => browserPill?.click());
    expect(browserArticle?.querySelector("[data-card-hover-controls]")?.className).toContain("opacity-0");
    expect(browserArticle?.querySelector("[data-card-hover-controls]")?.className).toContain("group-hover/card:opacity-100");
    expect(browserArticle?.querySelector("[data-card-hover-controls]")?.className).toContain("group-focus-within/card:opacity-100");

    // Unified Take over on browser cards routes to onTakeOver.
    const takeBrowser = vi.fn();
    await act(async () => root.render(<PreviewSessionCards {...props} cards={[browserCard]} onTakeOver={takeBrowser} />));
    await act(async () => container.querySelector<HTMLButtonElement>('[aria-label="Take over"]')?.click());
    expect(takeBrowser).toHaveBeenCalledWith(browserCard);

    // A stopped (pinned) browser card keeps its logo-only engine popover button and never renders Resume or Take over.
    await act(async () => container.querySelector<HTMLButtonElement>('[aria-label="Pin"]')?.click());
    await act(async () => root.render(<PreviewSessionCards {...props} cards={[]} />));
    expect(container.querySelector("article [data-browser-engine-pill]")?.getAttribute("aria-label")).toBe("GOAT browser · mac-studio");
    expect(container.querySelector('article [aria-label="Resume"]')).toBeNull();
    expect(container.querySelector('article [aria-label="Take over"]')).toBeNull();
  } finally {
    container.remove();
  }
});

it("never renders Resume or invokes onResume on stopped/pinned browser cards (even when desktop emergency stop is active) or non-emergency-stopped pinned desktop cards", async () => {
  const onResume = vi.fn();
  const browserCard: PreviewCard = { id: "tab-stopped", target: "example.test", thread: "Draft", status: "working", kind: "browser" };
  const desktopCard: PreviewCard = { id: "app-stopped", target: "Notes", thread: "Draft", status: "working", kind: "desktop" };

  // Pin both cards while active, then end both runs (cards=[] -> pinned cards transition to status="stopped").
  await act(async () => root.render(<PreviewSessionCards {...props} cards={[browserCard, desktopCard]} onResume={onResume} />));
  const pinButtons = [...container.querySelectorAll<HTMLButtonElement>('[aria-label="Pin"]')];
  expect(pinButtons).toHaveLength(2);
  for (const pinButton of pinButtons) {
    await act(async () => pinButton.click());
  }

  // With desktop emergency stop inactive (stopped=false), neither pinned stopped card renders Resume or Take over.
  await act(async () => root.render(<PreviewSessionCards {...props} cards={[]} stopped={false} onResume={onResume} />));
  expect(container.querySelectorAll("article")).toHaveLength(2);
  expect(container.querySelector('[aria-label="Resume"]')).toBeNull();
  expect(container.querySelector('[aria-label="Take over"]')).toBeNull();

  // Even when desktop CUA emergency stop is active (stopped=true), a stopped/pinned browser card MUST NOT render Resume.
  const [stoppedBrowserCard] = [{ ...browserCard, status: "stopped" as const }];
  await act(async () => root.render(<PreviewSessionCards {...props} cards={[stoppedBrowserCard]} stopped={true} onResume={onResume} />));
  const browserArticle = [...container.querySelectorAll("article")].find((a) => a.textContent?.includes("example.test"));
  expect(browserArticle?.querySelector('[aria-label="Resume"]')).toBeNull();
  expect(browserArticle?.querySelector('[aria-label="Take over"]')).toBeNull();
  expect(onResume).not.toHaveBeenCalled();
});

it("hides BrowserEnginePill for local default toolbar and renders logo-only trigger with popover for external or remote engines", async () => {
  document.body.append(container);
  try {
    // 1. Local default builtin in toolbar -> completely hidden (0px).
    await act(async () => root.render(<BrowserEnginePill engine="builtin" device="mac-studio" />));
    expect(container.innerHTML).toBe("");

    // 2. External engine (Aside) -> logo-only button with zero inline text, no remote dot, popover with EngineChoice.
    await act(async () =>
      root.render(
        <BrowserEnginePill
          engine="aside"
          device="mac-studio"
          choice={{
            device: "mac-studio",
            engine: "aside",
            reason: "Preferred signed-in browser",
            attempts: [{ engine: "aside", ok: true }],
          }}
        />,
      ),
    );
    const asideBtn = container.querySelector<HTMLButtonElement>('[data-browser-engine-pill="aside"]');
    expect(asideBtn).not.toBeNull();
    expect(asideBtn?.textContent).toBe("");
    expect(asideBtn?.getAttribute("aria-label")).toBe("Aside · mac-studio");
    expect(container.querySelector("[data-browser-engine-remote-dot]")).toBeNull();
    await act(async () => asideBtn?.click());
    const asidePop = document.querySelector("[data-browser-engine-popover]");
    expect(asidePop?.textContent).toContain("Aside");
    expect(asidePop?.textContent).toContain("This Mac");
    expect(asidePop?.textContent).toContain("mac-studio");
    expect(asidePop?.textContent).toContain("Preferred signed-in browser");

    // 3. Remote builtin -> logo-only button + sky-blue corner dot + Remote scope in popover.
    await act(async () => root.render(<BrowserEnginePill key="remote" engine="builtin" device="linux-box" isRemote />));
    const remoteBtn = container.querySelector<HTMLButtonElement>('[data-browser-engine-pill="builtin"]');
    expect(remoteBtn).not.toBeNull();
    expect(remoteBtn?.textContent).toBe("");
    expect(remoteBtn?.getAttribute("aria-label")).toBe("GOAT browser · linux-box");
    expect(remoteBtn?.querySelector("[data-browser-engine-remote-dot]")).not.toBeNull();
    await act(async () => remoteBtn?.click());
    const remotePop = document.querySelector("[data-browser-engine-popover]");
    expect(remotePop?.textContent).toContain("GOAT browser");
    expect(remotePop?.textContent).toContain("Remote");
    expect(remotePop?.textContent).toContain("linux-box");
  } finally {
    container.remove();
  }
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
  expect(container.querySelector('[data-status-tone="waiting"]')?.className).toContain("bg-warning");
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
  const workingDot = container.querySelector<HTMLElement>('[data-status-tone="working"]');
  expect(workingDot?.className).toContain("border-foreground");
  expect(workingDot?.className).toContain("motion-safe:animate-status-pulse");
  expect(workingDot?.className).not.toContain("bg-emerald-500");
  expect(workingDot?.style.animationPlayState).toBe("var(--visible-animation-state, paused)");
  const stopBtn = container.querySelector<HTMLButtonElement>('button[aria-label="Stop"]');
  expect(stopBtn?.className).toContain("hover:bg-(--danger-fill)");
  expect(stopBtn?.className).toContain("hover:text-(--fg-on-danger)");
  expect(stopBtn?.className).not.toContain("hover:text-foreground");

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

it("renders portrait phone mini-popup cards (156px, 9:16), forwards wheel scroll via non-passive shield, and wires Stop/Open/Resume", async () => {
  const deviceCard: PreviewCard = {
    id: "device-ios-1",
    threadId: "t-phone",
    target: "iPhone 18 Pro",
    thread: "Mobile checkout",
    status: "working",
    kind: "device",
    deviceId: "00008130-IOS",
    deviceHostId: "local",
    devicePlatform: "ios",
    devicePhysical: true,
    image: "https://example.test/phone-frame.png",
  };
  const onStop = vi.fn();
  const onTakeOver = vi.fn();
  const onResume = vi.fn();

  document.body.append(container);
  try {
    await act(async () =>
      root.render(
        <PreviewSessionCards
          cards={[deviceCard]}
          stopped={false}
          onStop={onStop}
          onTakeOver={onTakeOver}
          onResume={onResume}
        />,
      ),
    );

    const article = container.querySelector<HTMLElement>('article[data-card-kind="device"]')!;
    expect(article).not.toBeNull();
    expect(article.getAttribute("data-card-orientation")).toBe("portrait");
    expect(article.style.width).toBe(`${DEVICE_CARD_WIDTH_PX}px`);
    expect(article.querySelector('[data-card-app-icon="device"]')).not.toBeNull();
    expect(article.querySelector("img")?.getAttribute("src")).toBe("https://example.test/phone-frame.png");
    expect(article.innerHTML).toContain("aspect-[9/16]");

    // Non-passive wheel shield prevents default and forwards deltas to the stack scroll container.
    const scroller = container.querySelector<HTMLElement>("[data-agent-cards-scroll]")!;
    const scrollBySpy = vi.fn();
    scroller.scrollBy = scrollBySpy;
    const shield = article.querySelector<HTMLElement>("[data-device-card-shield]")!;
    expect(shield).not.toBeNull();
    const wheel = new WheelEvent("wheel", { deltaX: 4, deltaY: 32, bubbles: true, cancelable: true });
    act(() => {
      shield.dispatchEvent(wheel);
    });
    expect(wheel.defaultPrevented).toBe(true);
    expect(scrollBySpy).toHaveBeenCalledWith({ left: 4, top: 32 });

    // Clicking the shield focuses/opens the device surface.
    await act(async () => shield.click());
    expect(onTakeOver).toHaveBeenCalledWith(deviceCard);

    // Open & Stop corner controls work independently; Expand grows cleanly to portrait expanded width.
    onTakeOver.mockClear();
    await act(async () => article.querySelector<HTMLButtonElement>('[aria-label="Open"]')?.click());
    expect(onTakeOver).toHaveBeenCalledWith(deviceCard);
    await act(async () => article.querySelector<HTMLButtonElement>('[aria-label="Stop"]')?.click());
    expect(onStop).toHaveBeenCalledWith(deviceCard);
    await act(async () => article.querySelector<HTMLButtonElement>('[aria-label="Expand"]')?.click());
    expect(article.getAttribute("data-expanded")).toBe("true");
    expect(article.style.width).toBe(DEVICE_CARD_EXPANDED_WIDTH);

    // Desktop CUA emergency stop does not conflate into device pause; working device stays Working with Open.
    await act(async () =>
      root.render(
        <PreviewSessionCards
          cards={[deviceCard]}
          stopped={true}
          onStop={onStop}
          onTakeOver={onTakeOver}
          onResume={onResume}
        />,
      ),
    );
    const workingDuringDesktopStop = container.querySelector<HTMLElement>('article[data-card-kind="device"]')!;
    expect(workingDuringDesktopStop.getAttribute("aria-label")).toBe("iPhone 18 Pro: Working");
    expect(workingDuringDesktopStop.querySelector('[aria-label="Open"]')).not.toBeNull();
    expect(workingDuringDesktopStop.querySelector('[aria-label="Resume"]')).toBeNull();

    // Remote device card forwards isRemote to DeviceSessionInfoButton (corner indicator dot).
    await act(async () =>
      root.render(
        <PreviewSessionCards
          cards={[{ ...deviceCard, deviceHostId: "mac-studio" }]}
          stopped={false}
          onStop={onStop}
          onTakeOver={onTakeOver}
          onResume={onResume}
        />,
      ),
    );
    const remoteInfoBtn = container.querySelector<HTMLButtonElement>('[data-card-session-info="device"]')!;
    expect(remoteInfoBtn).not.toBeNull();
    expect(remoteInfoBtn.querySelector("[data-browser-engine-remote-dot]")).not.toBeNull();

    // Paused device card offers Resume instead of Open.
    await act(async () =>
      root.render(
        <PreviewSessionCards
          cards={[{ ...deviceCard, status: "paused" }]}
          stopped={false}
          onStop={onStop}
          onTakeOver={onTakeOver}
          onResume={onResume}
        />,
      ),
    );
    await act(async () => container.querySelector<HTMLButtonElement>('[aria-label="Resume"]')?.click());
    expect(onResume).toHaveBeenCalledTimes(1);

    // DeviceSession -> PreviewCard mapper preserves platform, physical flag, and device-owned pause state.
    const mapped = deviceSessionsToPreviewCards({
      threadTitleById: () => "Mobile checkout",
      state: {
        hosts: [],
        hostStatus: "ready",
        hostStatuses: {},
        devices: [
          {
            hostId: "local",
            id: "00008130-IOS",
            platform: "ios",
            name: "Jun iPhone",
            version: "iOS 27.0",
            booted: true,
            physical: true,
          },
        ],
        sessions: [
          {
            threadId: "t-phone" as never,
            hostId: "local" as never,
            deviceId: "00008130-IOS" as never,
            platform: "ios",
            openedAt: "2026-12-06T00:00:00Z",
          },
        ],
        onboardingCompleted: true,
        agentAccessEnabled: true,
        hubBasePath: "/api/device-hub",
        revision: 1,
      },
    });
    expect(mapped).toHaveLength(1);
    expect(mapped[0]).toMatchObject({
      kind: "device",
      target: "Jun iPhone",
      thread: "Mobile checkout",
      deviceId: "00008130-IOS",
      devicePlatform: "ios",
      devicePhysical: true,
      status: "working",
    });
  } finally {
    container.remove();
  }
});

it("keeps a locally hosted browser tab on NativeBrowserPicture when status is stopped with keepLive true", async () => {
  class FakeIntersectionObserver {
    observe() {}
    disconnect() {}
    unobserve() {}
  }
  class FakeResizeObserver {
    observe() {}
    disconnect() {}
    unobserve() {}
  }
  vi.stubGlobal("IntersectionObserver", FakeIntersectionObserver);
  vi.stubGlobal("ResizeObserver", FakeResizeObserver);
  hostedTab.current = {
    threadId: "t-hosted",
    tabId: "tab-1",
    runtimeTabId: '["goat2-local","t-hosted",null,"tab-1"]',
    overlay: null,
  };
  const stoppedKeepLiveCard: PreviewCard = {
    id: "hosted-stopped-keep-live",
    threadId: "t-hosted",
    tabId: "tab-1",
    target: "v.daum.net",
    thread: "Browse",
    status: "stopped",
    keepLive: true,
    kind: "browser",
  };
  await act(async () => root.render(<PreviewSessionCards {...props} cards={[stoppedKeepLiveCard]} />));
  expect(container.querySelector("[data-native-browser-picture]")).not.toBeNull();

  // Once keepLive is false (e.g. ended/pinned card), NativeBrowserPicture unmounts cleanly.
  await act(async () =>
    root.render(<PreviewSessionCards {...props} cards={[{ ...stoppedKeepLiveCard, keepLive: false }]} />),
  );
  expect(container.querySelector("[data-native-browser-picture]")).toBeNull();
});

it("a remote desktop card names its machine, ignores this machine's emergency stop, ignores bare Escape, and stops via its Stop button", async () => {
  localMachine.name = "lidge";
  const machine = { nodeId: "mac-studio", name: "Mac Studio" };
  const remote: PreviewCard = { ...card, id: "remote-app", threadId: ':remote:["mac-studio","rt"]', machine };
  const onStop = vi.fn();
  await act(async () => root.render(<PreviewSessionCards {...props} cards={[remote]} onStop={onStop} stopped />));
  const info = container.querySelector<HTMLElement>('[data-card-session-info="desktop"]');
  expect(info?.getAttribute("aria-label")).toContain("Mac Studio");
  expect(info?.querySelector("[data-browser-engine-remote-dot]")).not.toBeNull();
  // This machine's stop does not pause another machine's desktop: no Resume, Take over and Stop stay.
  expect(container.querySelector('[aria-label="Resume"]')).toBeNull();
  expect(container.querySelector('[aria-label="Take over"]')).not.toBeNull();
  expect(container.querySelector('[aria-label="Stop"]')).not.toBeNull();
  await act(async () => root.render(<PreviewSessionCards {...props} cards={[remote]} onStop={onStop} desktopActive={false} />));
  const article = container.querySelector<HTMLElement>('article[data-card-kind="desktop"]');
  await act(async () => article?.dispatchEvent(new KeyboardEvent("keydown", { key: "Escape", bubbles: true })));
  expect(onStop).not.toHaveBeenCalled();
  const stopBtn = article?.querySelector<HTMLButtonElement>('[aria-label="Stop"]');
  await act(async () => stopBtn?.click());
  expect(onStop).toHaveBeenCalledWith(remote);
});

it("stops a remote desktop on its own machine and a local one on this host", () => {
  const machine = { nodeId: "mac-studio", name: "Mac Studio" };
  const command = vi.fn().mockResolvedValue({ ok: true });
  const stopComputerUse = vi.fn().mockResolvedValue({ ok: true });
  const onError = vi.fn();
  stopDesktopComputerUse({ command, stopComputerUse }, "Stopped by user", onError, machine);
  expect(command).toHaveBeenCalledWith({ type: "stop_computer_use", reason: "Stopped by user", machine });
  expect(stopComputerUse).not.toHaveBeenCalled();
  stopDesktopComputerUse({ command, stopComputerUse }, "Stopped by user", onError);
  expect(stopComputerUse).toHaveBeenCalledWith("Stopped by user");
  expect(command).toHaveBeenCalledTimes(1);
});

it("bare Escape on a remote desktop card does not stop it while this host's desktop is active", async () => {
  const machine = { nodeId: "mac-studio", name: "Mac Studio" };
  const remote: PreviewCard = { ...card, id: "remote-app", threadId: ':remote:["mac-studio","rt"]', machine };
  const onStop = vi.fn();
  await act(async () => root.render(<PreviewSessionCards {...props} cards={[card, remote]} onStop={onStop} desktopActive />));
  const article = container.querySelectorAll<HTMLElement>('article[data-card-kind="desktop"]')[1];
  await act(async () => article?.dispatchEvent(new KeyboardEvent("keydown", { key: "Escape", bubbles: true })));
  expect(onStop).not.toHaveBeenCalled();
});

it("Track 6A-3: a browser card's pill shows the recorded engine, its EngineChoice and the card's machine", async () => {
  localMachine.name = "mac-studio";
  const choice = { device: "linux-box", engine: "aside", reason: "Signed in to the site in Aside", attempts: [{ engine: "aside", ok: true }] };
  const remote: PreviewCard = {
    id: "tab-r", target: "example.test", thread: "Remote task", status: "working", kind: "browser",
    engine: "aside", engineChoice: choice, machine: { nodeId: "node-b", name: "linux-box" },
  };
  document.body.append(container);
  try {
    await act(async () => root.render(<PreviewSessionCards {...props} cards={[remote]} />));
    const pill = container.querySelector<HTMLButtonElement>("article [data-browser-engine-pill]");
    expect(pill?.getAttribute("data-browser-engine-pill")).toBe("aside");
    expect(pill?.getAttribute("data-browser-engine-remote")).toBe("true");
    expect(pill?.getAttribute("aria-label")).toBe("Aside · linux-box");
    await act(async () => pill?.click());
    const popover = document.querySelector("[data-browser-engine-popover]");
    expect(popover?.textContent).toContain("Signed in to the site in Aside");
    expect(popover?.textContent).toContain("Remote");
  } finally {
    container.remove();
  }
});


it("lets a popover or dialog above an expanded card answer Escape first, and collapses the card only on an Escape nothing else owns", async () => {
  await act(async () => root.render(<PreviewSessionCards {...props} />));
  document.body.appendChild(container);
  try {
    const article = () => container.querySelector("article")!;
    const escapeOn = async (target: EventTarget) => act(async () => {
      target.dispatchEvent(new KeyboardEvent("keydown", { key: "Escape", code: "Escape", bubbles: true, cancelable: true }));
    });
    await act(async () => container.querySelector<HTMLButtonElement>('[aria-label="Expand"]')!.click());
    expect(article().getAttribute("data-expanded")).toBe("true");

    // The card's own session-info popover: the first Escape closes it and leaves the card expanded.
    await act(async () => container.querySelector<HTMLButtonElement>('[data-card-session-info="desktop"]')!.click());
    const popover = () => document.querySelector('[role="dialog"]');
    expect(popover()).not.toBeNull();
    await escapeOn(document.activeElement ?? document.body);
    expect(popover()).toBeNull();
    expect(article().getAttribute("data-expanded")).toBe("true");

    // Open again with focus left on its trigger: still the popover's Escape, never the card's.
    const trigger = container.querySelector<HTMLButtonElement>('[data-card-session-info="desktop"]')!;
    await act(async () => trigger.click());
    expect(popover()).not.toBeNull();
    trigger.focus();
    await escapeOn(trigger);
    expect(article().getAttribute("data-expanded")).toBe("true");
    if (popover()) await escapeOn(popover()!);
    expect(popover()).toBeNull();

    // An app dialog opened over the card (focus inside it) owns Escape too.
    const dialog = document.createElement("div");
    dialog.setAttribute("role", "dialog");
    const field = document.createElement("input");
    dialog.appendChild(field);
    let dialogEscapes = 0;
    dialog.addEventListener("keydown", (event) => { if (event.key === "Escape") dialogEscapes += 1; });
    document.body.appendChild(dialog);
    field.focus();
    await escapeOn(field);
    expect(dialogEscapes).toBe(1);
    expect(article().getAttribute("data-expanded")).toBe("true");
    dialog.remove();

    // A menu open elsewhere in the app (focus left outside it) closes on its own Escape first.
    const menu = document.createElement("div");
    menu.setAttribute("role", "menu");
    menu.setAttribute("data-open", "");
    document.body.appendChild(menu);
    (document.activeElement as HTMLElement | null)?.blur();
    await escapeOn(document.body);
    expect(article().getAttribute("data-expanded")).toBe("true");
    menu.remove();

    // With nothing above it, the next Escape collapses the card.
    await escapeOn(document.body);
    expect(article().getAttribute("data-expanded")).toBe("false");
  } finally {
    container.remove();
  }
});

const phoneState = (overrides: Partial<DeviceServiceState> = {}): DeviceServiceState => ({
  hosts: [], hostStatus: "ready", hostStatuses: {}, devices: [], onboardingCompleted: true, agentAccessEnabled: true,
  hubBasePath: "/api/device-hub", revision: 1,
  sessions: [{ threadId: "t-phone" as never, hostId: "local" as never, deviceId: "SIM-1" as never, platform: "ios", openedAt: "2026-12-06T00:00:00Z" }],
  ...overrides,
});
const phoneCards = (state: DeviceServiceState) => deviceSessionsToPreviewCards({ state, threadTitleById: () => "Mobile checkout" });
const sim = { hostId: "local", id: "SIM-1", platform: "ios", name: "iPhone 18 Pro", version: "27", booted: true, physical: false } as DeviceServiceState["devices"][number];

it("a missing device is not working, and has ended only when its host listed every device", () => {
  expect(phoneCards(phoneState({ devices: [sim] }))[0]).toMatchObject({ status: "working", target: "iPhone 18 Pro" });
  expect(phoneCards(phoneState())[0]).toMatchObject({ status: "stopped", ended: true });
  const unsure: Partial<DeviceServiceState>[] = [
    { hostStatus: "starting" },
    { hostStatuses: { ["local" as never]: { status: "failed" } } },
    { hostStatuses: { ["local" as never]: { status: "ready", incompletePlatforms: ["ios"] } } },
  ];
  for (const state of unsure) {
    const [card] = phoneCards(phoneState(state));
    expect(card?.status, JSON.stringify(state)).toBe("stopped");
    expect(card?.ended, JSON.stringify(state)).toBeUndefined();
  }
});

it("fades an ended device card after 1.5 s, keeps a pinned one, and brings the card back with its device", async () => {
  vi.useFakeTimers();
  usePreviewSessionStack.setState({ shown: {}, hidden: {}, faded: {}, expanded: {}, pinned: {}, narrow: false });
  const render = (state: DeviceServiceState) => act(async () => root.render(<PreviewSessionCards {...props} threadId="t-phone" cards={phoneCards(state)} />));
  const articles = () => container.querySelectorAll("article");
  try {
    await render(phoneState());
    expect(articles()[0]?.getAttribute("data-auto-dismissing")).toBe("true");
    expect(container.querySelector('[aria-label="Open"]')).toBeNull();
    await act(async () => { vi.advanceTimersByTime(1_400); });
    expect(articles()).toHaveLength(1);
    await act(async () => { vi.advanceTimersByTime(150); });
    expect(articles()).toHaveLength(0);

    await render(phoneState({ devices: [sim] }));
    expect(articles()).toHaveLength(1);
    expect(usePreviewSessionStack.getState().hidden["t-phone"]).toEqual([]);

    await act(async () => container.querySelector<HTMLButtonElement>('[aria-label="Pin"]')?.click());
    await render(phoneState());
    await act(async () => { vi.advanceTimersByTime(5_000); });
    expect(articles()).toHaveLength(1);
  } finally {
    vi.useRealTimers();
    usePreviewSessionStack.setState({ shown: {}, hidden: {}, faded: {}, expanded: {}, pinned: {}, narrow: false });
  }
});

it("does not fade a stopped device card whose host could not list every device, or bring back a card the person closed", async () => {
  vi.useFakeTimers();
  usePreviewSessionStack.setState({ shown: {}, hidden: {}, faded: {}, expanded: {}, pinned: {}, narrow: false });
  const render = (state: DeviceServiceState) => act(async () => root.render(<PreviewSessionCards {...props} threadId="t-phone" cards={phoneCards(state)} />));
  try {
    await render(phoneState({ hostStatus: "starting" }));
    await act(async () => { vi.advanceTimersByTime(5_000); });
    expect(container.querySelectorAll("article")).toHaveLength(1);
    await act(async () => container.querySelector<HTMLButtonElement>('[aria-label="Close"]')?.click());
    await render(phoneState({ devices: [sim] }));
    expect(container.querySelectorAll("article")).toHaveLength(0);
  } finally {
    vi.useRealTimers();
    usePreviewSessionStack.setState({ shown: {}, hidden: {}, faded: {}, expanded: {}, pinned: {}, narrow: false });
  }
});
