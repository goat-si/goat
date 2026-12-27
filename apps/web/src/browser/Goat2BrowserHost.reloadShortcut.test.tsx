// @vitest-environment jsdom
// Cmd+Shift+R (macOS) / Ctrl+Shift+R pressed while focus is in the Browser panel's own chrome (address bar, toolbar,
// find bar, tab strip) hard-reloads the page: the app-root listener consumes the keydown, so the desktop's
// View > Force Reload accelerator, which reloads the whole GOAT window, never sees it. Cmd/Ctrl+R refreshes the page the
// same way. Outside the panel, and for a chord the person bound to a command, the app keeps the key.
import { act } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, beforeEach, expect, it, vi } from "vitest";

vi.mock("../components/preview/previewBridge", () => ({
  previewBridge: {
    setForwardedShortcuts: async () => undefined,
    onStateChange: () => () => undefined,
    onOpenLink: () => () => undefined,
    onAgentTab: () => () => undefined,
    closeTab: async () => undefined,
  },
}));

vi.mock("./HostedBrowserWebview", () => ({
  HostedBrowserWebview: () => null,
}));

const { DEFAULT_PREVIEW_FORWARDED_SHORTCUTS, Goat2BrowserHost } = await import("./Goat2BrowserHost.tsx");
const { subscribePreviewAction } = await import("../components/preview/previewActionBus.ts");
const { removeLocalKeybindingRule, upsertLocalKeybindingRule } = await import("../keybindingsStore.ts");

(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;

const cleanups: Array<() => void | Promise<void>> = [];
const actions: string[] = [];

beforeEach(async () => {
  cleanups.push(subscribePreviewAction((action) => actions.push(action)));
  const container = document.createElement("div");
  document.body.append(container);
  const root = createRoot(container);
  await act(async () => {
    root.render(<Goat2BrowserHost />);
  });
  cleanups.push(async () => {
    await act(async () => root.unmount());
    container.remove();
  });
});

afterEach(async () => {
  for (const cleanup of cleanups.splice(0).reverse()) await cleanup();
  actions.length = 0;
  vi.restoreAllMocks();
});

function usePlatform(platform: string) {
  vi.spyOn(navigator, "platform", "get").mockReturnValue(platform);
}

/** A right panel showing a loaded Browser tab, with its address bar and a toolbar button. */
function mountBrowserPanel() {
  const panel = document.createElement("div");
  panel.setAttribute("data-preview-panel-mode", "inline");
  const view = document.createElement("div");
  view.setAttribute("data-preview-view", "");
  view.setAttribute("data-goat2-browser-tab", "tab-1");
  view.setAttribute("data-browser-runtime-tab", "runtime-1");
  const address = document.createElement("input");
  address.setAttribute("data-preview-url-input", "");
  const refresh = document.createElement("button");
  view.append(address, refresh);
  panel.append(view);
  document.body.append(panel);
  cleanups.push(() => panel.remove());
  return { address, refresh };
}

function press(target: HTMLElement, init: KeyboardEventInit): KeyboardEvent {
  const event = new KeyboardEvent("keydown", { key: "R", code: "KeyR", bubbles: true, cancelable: true, ...init });
  act(() => {
    target.dispatchEvent(event);
  });
  return event;
}

it("hard-reloads the panel's page on Cmd+Shift+R in the address bar or toolbar on macOS and keeps it from the app", () => {
  usePlatform("MacIntel");
  const { address, refresh } = mountBrowserPanel();
  address.focus();
  expect(press(address, { metaKey: true, shiftKey: true }).defaultPrevented).toBe(true);
  expect(actions).toEqual(["hard-reload"]);

  refresh.focus();
  expect(press(refresh, { metaKey: true, shiftKey: true }).defaultPrevented).toBe(true);
  expect(actions).toEqual(["hard-reload", "hard-reload"]);

  // Cmd+R refreshes the page instead of reloading the app.
  expect(press(refresh, { key: "r", metaKey: true }).defaultPrevented).toBe(true);
  expect(actions).toEqual(["hard-reload", "hard-reload", "refresh"]);

  // A held chord stays consumed without reloading again.
  expect(press(refresh, { metaKey: true, shiftKey: true, repeat: true }).defaultPrevented).toBe(true);
  expect(actions).toHaveLength(3);

  // Ctrl+Shift+R is not the macOS chord.
  expect(press(refresh, { ctrlKey: true, shiftKey: true }).defaultPrevented).toBe(false);
  expect(actions).toHaveLength(3);
});

it("uses Ctrl+Shift+R on Windows and Linux", () => {
  usePlatform("Linux x86_64");
  const { address } = mountBrowserPanel();
  address.focus();
  expect(press(address, { ctrlKey: true, shiftKey: true }).defaultPrevented).toBe(true);
  expect(press(address, { metaKey: true, shiftKey: true }).defaultPrevented).toBe(false);
  expect(press(address, { ctrlKey: true, shiftKey: true, altKey: true }).defaultPrevented).toBe(false);
  expect(actions).toEqual(["hard-reload"]);
});

it("leaves the chord to the app when focus is outside the Browser panel", () => {
  usePlatform("MacIntel");
  mountBrowserPanel();
  const composer = document.createElement("textarea");
  document.body.append(composer);
  cleanups.push(() => composer.remove());
  composer.focus();
  expect(press(composer, { metaKey: true, shiftKey: true }).defaultPrevented).toBe(false);
  expect(press(composer, { key: "r", metaKey: true }).defaultPrevented).toBe(false);
  expect(actions).toEqual([]);
});

it("leaves the chord to a keybinding the person bound to it", () => {
  usePlatform("MacIntel");
  const rule = { command: "rightPanel.toggle", key: "mod+shift+r" } as const;
  expect(upsertLocalKeybindingRule(rule).ok).toBe(true);
  cleanups.push(() => {
    removeLocalKeybindingRule(rule);
  });
  const { address } = mountBrowserPanel();
  address.focus();
  expect(press(address, { metaKey: true, shiftKey: true }).defaultPrevented).toBe(false);
  expect(actions).toEqual([]);
});

it("zooms the page, never the app, from the panel's chrome, and leaves the chat's zoom chords to the app", () => {
  usePlatform("MacIntel");
  const { address } = mountBrowserPanel();
  address.focus();
  for (const init of [{ key: "=", code: "Equal" }, { key: "+", code: "Equal", shiftKey: true }, { key: "-", code: "Minus" }, { key: "0", code: "Digit0" }]) {
    expect(press(address, { metaKey: true, ...init }).defaultPrevented).toBe(true);
  }
  expect(actions).toEqual(["zoom-in", "zoom-in", "zoom-out", "reset-zoom"]);
  const composer = document.createElement("textarea");
  document.body.append(composer);
  cleanups.push(() => composer.remove());
  composer.focus();
  expect(press(composer, { key: "=", code: "Equal", metaKey: true }).defaultPrevented).toBe(false);
  expect(actions).toHaveLength(4);
});

it("forwards the + key out of a focused page with and without Shift", () => {
  const zoomIn = DEFAULT_PREVIEW_FORWARDED_SHORTCUTS.filter(({ command }) => command === "preview.zoomIn").map(({ shortcut }) => [shortcut.key, shortcut.shiftKey]);
  expect(zoomIn).toEqual([["=", false], ["+", false], ["=", true]]);
});
