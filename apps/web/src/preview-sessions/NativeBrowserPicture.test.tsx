// @vitest-environment jsdom
import { act } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import { useBrowserSurfaceStore } from "../browser/browserSurfaceStore.ts";
import type { Goat2HostedBrowserTab } from "../browser/Goat2BrowserHost.tsx";
import { AGENT_CARDS_SCROLL_ATTRIBUTE, NativeBrowserPicture } from "./NativeBrowserPicture.tsx";

vi.mock("../browser/BrowserSurfaceSlot", () => ({
  BrowserSurfaceSlot: (props: { readonly onPresentedChange?: (presented: boolean) => void }) => {
    // Immediately mark presented in tests so the portal overlay mounts.
    queueMicrotask(() => props.onPresentedChange?.(true));
    return <div data-fake-surface-slot="" />;
  },
}));

vi.mock("../browser/BrowserAgentCursorOverlay", () => ({
  BrowserAgentCursorOverlay: () => <div data-fake-cursor-overlay="" className="pointer-events-none" />,
}));

(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;

class FakeIntersectionObserver {
  private readonly cb: IntersectionObserverCallback;
  constructor(cb: IntersectionObserverCallback) {
    this.cb = cb;
  }
  observe(target: Element) {
    this.cb([{ isIntersecting: true, intersectionRatio: 1, target } as IntersectionObserverEntry], this as unknown as IntersectionObserver);
  }
  disconnect() {}
  unobserve() {}
}

beforeEach(() => {
  vi.stubGlobal("IntersectionObserver", FakeIntersectionObserver);
  useBrowserSurfaceStore.setState({
    byTabId: {
      "rt-1": {
        rect: { x: 10, y: 20, width: 240, height: 150 },
        visible: true,
        zIndex: 41,
        cornerRadius: 8,
        fitSourceContent: true,
        passive: true,
        content: null,
      } as unknown as ReturnType<typeof useBrowserSurfaceStore.getState>["byTabId"][string],
    },
    activityByTabId: {},
  });
});

afterEach(() => {
  vi.unstubAllGlobals();
  vi.restoreAllMocks();
  document.body.innerHTML = "";
  useBrowserSurfaceStore.setState({ byTabId: {}, activityByTabId: {} });
});

function hosted(controller: "agent" | "none" | "human"): Goat2HostedBrowserTab {
  return {
    threadId: "t1",
    tabId: "tab-1",
    runtimeTabId: "rt-1",
    hold: null,
    overlay: {
      unresponsive: false,
      responsivenessKnown: true,
      capturing: false,
      captureKnown: true,
      hasWebContents: true,
      navStatus: { _tag: "Success", url: "https://naver.com", title: "NAVER" },
      canGoBack: false,
      canGoForward: false,
      loading: false,
      zoomFactor: 1,
      pictureInPicture: false,
      colorScheme: "system",
      audioMuted: false,
      audible: false,
      controller,
      favicon: null,
    },
  } as unknown as Goat2HostedBrowserTab;
}

it("renders a pointer-events-auto shield over passive mini-popup, prevents wheel scrolling the webview, forwards wheel to stack, and absorbs clicks (BD-212)", async () => {
  const scrollBy = vi.fn();
  const stack = document.createElement("aside");
  stack.setAttribute(AGENT_CARDS_SCROLL_ATTRIBUTE, "");
  stack.scrollBy = scrollBy;
  const article = document.createElement("article");
  article.tabIndex = -1;
  stack.append(article);
  document.body.append(stack);

  const onShieldClick = vi.fn();
  const onStop = vi.fn();
  const root = createRoot(article);
  try {
    await act(async () => {
      root.render(
        <NativeBrowserPicture
          hosted={hosted("agent")}
          live
          layoutVersion="v1|card"
          onShieldClick={onShieldClick}
          fallback={<div>fallback</div>}
          controls={() => (
            <button type="button" aria-label="Stop" onClick={onStop}>
              Stop
            </button>
          )}
        />,
      );
      await Promise.resolve();
    });

    const overlay = document.querySelector<HTMLElement>("[data-agent-card-overlay]");
    const shield = document.querySelector<HTMLElement>("[data-agent-card-shield]");
    expect(overlay).not.toBeNull();
    expect(shield).not.toBeNull();
    expect(overlay?.style.zIndex).toBe("42");
    expect(shield?.className).toContain("pointer-events-auto");

    // Non-passive wheel listener calls preventDefault() and forwards deltas to [data-agent-cards-scroll].
    const wheelEvent = new WheelEvent("wheel", { deltaX: 4, deltaY: 120, bubbles: true, cancelable: true });
    shield!.dispatchEvent(wheelEvent);
    expect(wheelEvent.defaultPrevented).toBe(true);
    expect(scrollBy).toHaveBeenCalledWith({ left: 4, top: 120 });

    // Pointerdown / click on the shield are absorbed (never leak to webview) and invoke onShieldClick.
    const pointerDown = new Event("pointerdown", { bubbles: true, cancelable: true });
    shield!.dispatchEvent(pointerDown);
    expect(pointerDown.defaultPrevented).toBe(true);

    await act(async () => {
      shield!.click();
    });
    expect(onShieldClick).toHaveBeenCalledTimes(1);

    // Corner controls remain clickable above the shield.
    const stopBtn = overlay!.querySelector<HTMLButtonElement>('button[aria-label="Stop"]')!;
    await act(async () => {
      stopBtn.click();
    });
    expect(onStop).toHaveBeenCalledTimes(1);
    expect(onShieldClick).toHaveBeenCalledTimes(1);
  } finally {
    await act(async () => root.unmount());
  }
});

it("clicks expand control smoothly when mini-popup shield is clicked without onShieldClick, and omits shield only when large + human", async () => {
  const stack = document.createElement("aside");
  stack.setAttribute(AGENT_CARDS_SCROLL_ATTRIBUTE, "");
  const article = document.createElement("article");
  stack.append(article);
  document.body.append(stack);

  const onExpand = vi.fn();
  const root = createRoot(article);
  try {
    await act(async () => {
      root.render(
        <NativeBrowserPicture
          hosted={hosted("none")}
          live
          layoutVersion="v1|card"
          fallback={<div>fallback</div>}
          controls={() => (
            <button type="button" aria-label="Expand" aria-expanded={false} onClick={onExpand}>
              Expand
            </button>
          )}
        />,
      );
      await Promise.resolve();
    });

    const shield = document.querySelector<HTMLElement>("[data-agent-card-shield]");
    expect(shield).not.toBeNull();
    await act(async () => {
      shield!.click();
    });
    expect(onExpand).toHaveBeenCalledTimes(1);

    // Large + human controller omits the passive shield.
    await act(async () => {
      root.render(
        <NativeBrowserPicture
          hosted={hosted("human")}
          live
          large
          layoutVersion="v1|large"
          fallback={<div>fallback</div>}
          controls={() => null}
        />,
      );
      await Promise.resolve();
    });
    expect(document.querySelector("[data-agent-card-shield]")).toBeNull();
  } finally {
    await act(async () => root.unmount());
  }
});
