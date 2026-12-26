// @vitest-environment jsdom
import { EnvironmentId, ThreadId } from "@goat2/contracts";
import { act } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

type StateListener = (tabId: string, state: Record<string, unknown>) => void;

const mocks = vi.hoisted(() => ({
  listeners: new Set<StateListener>(),
}));

vi.mock("~/components/preview/previewBridge", () => ({
  previewBridge: {
    createTab: vi.fn(async () => undefined),
    closeTab: vi.fn(async () => undefined),
    registerWebview: vi.fn(async () => undefined),
    setShown: vi.fn(async () => undefined),
    onStateChange: (fn: StateListener) => {
      mocks.listeners.add(fn);
      return () => mocks.listeners.delete(fn);
    },
  },
}));

vi.mock("~/components/preview/usePreviewBridge", () => ({
  usePreviewBridge: () => undefined,
}));

vi.mock("~/hooks/useSettings", () => ({
  useClientSettingsHydrated: () => true,
}));

vi.mock("~/hooks/useViewportSize", () => ({
  useViewportSize: () => ({ width: 1280, height: 800 }),
}));

vi.mock("./browserRecording", () => ({
  useActiveBrowserRecordingTabIds: () => new Set<string>(),
}));

vi.mock("./previewWebviewConfigState", () => ({
  usePreviewWebviewConfig: () => ({
    partition: "persist:goat2-browser",
    webPreferences: "contextIsolation=yes",
    preloadUrl: null,
  }),
}));

vi.mock("./useBrowserLayoutZoomFactor", () => ({
  useBrowserLayoutZoomFactor: (z: number) => z,
}));

vi.mock("./desktopTabLifetime", () => ({
  POSTER_PAINT_TIMEOUT_MS: 500,
  acquireDesktopTab: () => ({
    ready: Promise.resolve(),
    requestWarmth: () => undefined,
    hibernate: async () => false,
    isHibernated: () => false,
    hasReservation: () => false,
    release: () => undefined,
  }),
  withDesktopTab: (_id: string, fn: () => unknown) => fn(),
}));

import { createGuestFocusShield } from "./guestFocusShield";
import { HostedBrowserWebview } from "./HostedBrowserWebview";

(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;

beforeEach(() => {
  if (typeof HTMLElement.prototype.scrollTo !== "function") {
    HTMLElement.prototype.scrollTo = () => undefined;
  }
});

afterEach(() => {
  mocks.listeners.clear();
});

const TAB = "env-1:thr-1:tab-1";

/** The host window as the person sees it: a composer they type in, and the agent's tab. */
async function setup() {
  const container = document.createElement("div");
  const composer = document.createElement("textarea");
  document.body.append(composer, container);
  const root = createRoot(container);
  await act(async () => {
    root.render(
      <HostedBrowserWebview
        threadRef={{ environmentId: EnvironmentId.make("env-1"), threadId: ThreadId.make("thr-1") }}
        tabId="tab-1"
        runtimeTabId={TAB}
        initialUrl="https://example.com/"
        viewport={{ _tag: "freeform", width: 1280, height: 800 }}
        fixedAgentViewport
        pictureInPicture={false}
        profileId={undefined}
        zoomFactor={1}
      />,
    );
  });
  const webview = container.querySelector("webview") as HTMLElement & { getWebContentsId?: () => number };
  webview.getWebContentsId = () => 501;
  // Electron's <webview> takes focus; jsdom's unknown element needs a tabindex for that.
  webview.tabIndex = 0;
  const state = (keyboardShielded: boolean) =>
    act(async () => {
      for (const listener of [...mocks.listeners]) {
        listener(TAB, {
          tabId: TAB,
          webContentsId: 501,
          navStatus: { kind: "Success", url: "https://example.com/", title: "Example" },
          controller: "none",
          ...(keyboardShielded ? { keyboardShielded: true } : {}),
        });
      }
    });
  return {
    composer,
    webview,
    state,
    async [Symbol.asyncDispose]() {
      await act(async () => root.unmount());
      container.remove();
      composer.remove();
    },
  };
}

describe("HostedBrowserWebview keyboard focus while an agent holds the tab", () => {
  it("returns focus an agent's click took to where the person was typing, and closes none of their menus", async () => {
    await using h = await setup();
    // The shield is known before the guest registered: it comes from the listener that exists from mount.
    await h.state(true);
    let dismissed = 0;
    h.webview.addEventListener("pointerdown", () => (dismissed += 1));
    h.composer.value = "half a sentence";
    h.composer.focus();
    h.composer.setSelectionRange(4, 4);
    h.webview.focus();
    // The page reports the agent's press as it reports a person's.
    const pressed = () => h.webview.dispatchEvent(Object.assign(new Event("ipc-message"), { channel: "preview:pointer-down" }));
    pressed();
    expect(document.activeElement).toBe(h.composer);
    expect(h.composer.selectionStart).toBe(4);
    expect(dismissed).toBe(0);
    await h.state(false);
    pressed();
    expect(dismissed).toBe(1);
  });

  it("lets go of focus when there is nowhere to return it", async () => {
    await using h = await setup();
    await h.state(true);
    h.webview.focus();
    expect(document.activeElement).toBe(document.body);
    h.composer.focus();
    h.composer.addEventListener("blur", () => h.composer.remove(), { once: true });
    h.webview.focus();
    expect(document.activeElement).toBe(document.body);
  });

  it("keeps focus the person gave the page, then drops it without sending their typing to the composer once the agent acts", async () => {
    await using h = await setup();
    h.composer.focus();
    await h.state(false);
    h.webview.focus();
    expect(document.activeElement).toBe(h.webview);
    await h.state(true);
    expect(document.activeElement).toBe(document.body);
  });

  it("needs no focus event of the webview, which Electron does not send every time", async () => {
    await using h = await setup();
    await h.state(true);
    h.webview.addEventListener("focus", (event) => event.stopImmediatePropagation(), true);
    const silent = (event: Event) => event.stopImmediatePropagation();
    window.addEventListener("focus", silent, true);
    try {
      // Nothing was focused before: only the window notices.
      h.webview.focus();
      window.dispatchEvent(new Event("blur"));
      expect(document.activeElement).toBe(h.webview);
      await vi.waitFor(() => expect(document.activeElement).toBe(document.body));
      h.composer.focus();
      h.webview.focus();
      expect(document.activeElement).toBe(h.webview);
      await vi.waitFor(() => expect(document.activeElement).toBe(h.composer));
    } finally {
      window.removeEventListener("focus", silent, true);
    }
  });

  it("returns focus to the person's own tab they are typing in, never to the composer they used before it", async () => {
    await using h = await setup();
    await h.state(true);
    // Another tab's page, whose focus events Electron does not always send.
    const own = document.createElement("webview") as HTMLElement;
    own.tabIndex = 0;
    document.body.append(own);
    const silent = (event: Event) => event.stopImmediatePropagation();
    for (const type of ["focus", "focusin"]) window.addEventListener(type, silent, true);
    try {
      h.composer.focus();
      own.focus();
      window.dispatchEvent(new Event("blur"));
      let settled = false;
      setTimeout(() => (settled = true), 0); // discipline-allow: test-fixed-sleep runs right after the shield's own zero timer
      await vi.waitFor(() => expect(settled).toBe(true));
      h.webview.focus();
      // Electron keeps sending the keys to the agent's page unless that page lets go before the other one is focused.
      const letGo = vi.spyOn(h.webview, "blur");
      const taken = vi.spyOn(own, "focus");
      await h.state(true);
      expect(document.activeElement).toBe(own);
      expect(letGo.mock.invocationCallOrder[0]).toBeLessThan(taken.mock.invocationCallOrder[0]!);
    } finally {
      for (const type of ["focus", "focusin"]) window.removeEventListener(type, silent, true);
      own.remove();
    }
  });

  it("finds the way back to the person when two agents' tabs take focus in turn", () => {
    const composer = document.createElement("textarea");
    const tabs = [document.createElement("webview"), document.createElement("webview")] as HTMLElement[];
    for (const tab of tabs) tab.tabIndex = 0;
    document.body.append(composer, ...tabs);
    composer.focus();
    const shields = tabs.map((tab) => createGuestFocusShield(tab, false));
    const [first, second] = shields;
    // The second tab becomes an agent's while the first page still has the focus the person gave it.
    tabs[0]!.focus();
    second!.guestFocused();
    first!.setShielded(true);
    second!.setShielded(true);
    expect(document.activeElement).toBe(document.body);
    tabs[1]!.focus();
    second!.guestFocused();
    expect(document.activeElement).toBe(document.body);
    composer.focus();
    tabs[0]!.focus();
    tabs[1]!.focus();
    second!.setShielded(true);
    expect(document.activeElement).toBe(composer);
    for (const shield of shields) shield.dispose();
    for (const element of [composer, ...tabs]) element.remove();
  });

  it("returns focus taken while the window was in the background when the desktop repeats the state after the press", async () => {
    await using h = await setup();
    await h.state(true);
    h.composer.focus();
    const silent = (event: Event) => event.stopImmediatePropagation();
    for (const type of ["focus", "focusout", "blur"]) window.addEventListener(type, silent, true);
    h.webview.focus();
    for (const type of ["focus", "focusout", "blur"]) window.removeEventListener(type, silent, true);
    expect(document.activeElement).toBe(h.webview);
    await h.state(true);
    expect(document.activeElement).toBe(h.composer);
  });
});
