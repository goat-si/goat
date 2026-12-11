// @vitest-environment jsdom
import { act, createElement } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

const state = vi.hoisted(() => ({
  runtime: { status: "running", everLive: true, exitCode: null as number | null, signal: null as number | null, needsYou: null as unknown, muted: false },
  surface: { blocked: [] as boolean[], atBottom: true, output: null as null | (() => void), scrolled: 0 },
}));

vi.mock("../surfaces.ts", () => ({
  useTerminalRuntime: () => state.runtime,
  useTerminalSurfacesVersion: () => 1,
  clearTerminalNeedsYou: vi.fn(),
  setTerminalMuted: vi.fn(),
  terminalSurface: () => ({
    setInputBlocked: (blocked: boolean) => state.surface.blocked.push(blocked),
    isAtBottom: () => state.surface.atBottom,
    scrollToBottom: () => { state.surface.scrolled += 1; state.surface.atBottom = true; },
    onOutput: (listener: () => void) => { state.surface.output = listener; return () => { state.surface.output = null; }; },
  }),
}));

import { TerminalPaneChrome } from "./TerminalPaneChrome.tsx";

(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

let host: HTMLDivElement;
let root: Root;
const actions = { onCancel: vi.fn(), onRetry: vi.fn(), onRestart: vi.fn(), onClose: vi.fn(), onAttachLastLines: vi.fn(), onDismissNotice: vi.fn() };

function render(reach: "online" | "reconnecting" | "offline" = "online", notice: { step: "project" | "home"; missing: string } | null = null) {
  act(() => {
    root.render(createElement(TerminalPaneChrome, { threadId: "t", terminalId: "1", reach, machineName: "studio", closeShortcut: "Ctrl+W", notice, actions,
      children: createElement("textarea", { "data-testid": "pty" }) }));
  });
}
const ux = () => host.querySelector<HTMLElement>("[data-terminal-ux]")?.dataset.terminalUx;
const bar = () => host.querySelector<HTMLElement>("[data-terminal-bar]")?.dataset.terminalBar ?? null;

beforeEach(() => {
  state.runtime = { status: "running", everLive: true, exitCode: null, signal: null, needsYou: null, muted: false };
  state.surface = { blocked: [], atBottom: true, output: null, scrolled: 0 };
  for (const fn of Object.values(actions)) fn.mockReset();
  host = document.createElement("div");
  document.body.append(host);
  root = createRoot(host);
  vi.useFakeTimers();
});

afterEach(() => {
  act(() => root.unmount());
  host.remove();
  vi.useRealTimers();
});

describe("TerminalPaneChrome", () => {
  it("live: no bar, input open", () => {
    render();
    expect(ux()).toBe("live");
    expect(bar()).toBeNull();
    expect(state.surface.blocked.at(-1)).toBe(false);
  });

  it("spawning: the spinner and Cancel appear only after 200ms", () => {
    state.runtime = { ...state.runtime, status: "starting", everLive: false };
    render();
    expect(ux()).toBe("spawning");
    expect(bar()).toBeNull();
    act(() => { vi.advanceTimersByTime(199); });
    expect(bar()).toBeNull();
    act(() => { vi.advanceTimersByTime(1); });
    expect(bar()).toBe("spawning");
    act(() => { host.querySelector<HTMLButtonElement>("[data-terminal-bar] button")?.click(); });
    expect(actions.onCancel).toHaveBeenCalledTimes(1);
  });

  it("reconnecting: freezes input (hollow cursor) under a bar with Retry now", () => {
    state.runtime = { ...state.runtime, status: "starting" };
    render();
    expect(ux()).toBe("reconnecting");
    expect(state.surface.blocked.at(-1)).toBe(true);
    act(() => { host.querySelector<HTMLButtonElement>("[data-terminal-retry]")?.click(); });
    expect(actions.onRetry).toHaveBeenCalledTimes(1);
    state.runtime = { ...state.runtime, status: "running" };
    render();
    expect(state.surface.blocked.at(-1)).toBe(false);
  });

  it("exited_ok: stays open with Restart (Enter too) and Close", () => {
    state.runtime = { ...state.runtime, status: "exited", exitCode: 0 };
    render();
    expect(bar()).toBe("exited_ok");
    expect(host.querySelector("[data-terminal-attach-last]")).toBeNull();
    const pty = host.querySelector<HTMLTextAreaElement>("[data-testid=pty]");
    act(() => { pty?.dispatchEvent(new KeyboardEvent("keydown", { key: "Enter", bubbles: true })); });
    expect(actions.onRestart).toHaveBeenCalledTimes(1);
    act(() => { host.querySelector<HTMLButtonElement>("[data-terminal-close]")?.click(); });
    expect(actions.onClose).toHaveBeenCalledTimes(1);
  });

  it("exited_error: shows the exit badge and attaches the last lines to chat", () => {
    state.runtime = { ...state.runtime, status: "exited", exitCode: 127 };
    render();
    expect(bar()).toBe("exited_error");
    expect(host.querySelector("[data-terminal-exit-badge]")?.textContent).toBe("127");
    act(() => { host.querySelector<HTMLButtonElement>("[data-terminal-attach-last]")?.click(); });
    expect(actions.onAttachLastLines).toHaveBeenCalledTimes(1);
  });

  it("host_offline: pauses input and says which machine", () => {
    render("offline");
    expect(ux()).toBe("host_offline");
    expect(bar()).toBe("host_offline");
    expect(host.textContent).toContain("studio");
    expect(state.surface.blocked.at(-1)).toBe(true);
  });

  it("shows the folder fallback notice and the New output pill only when scrolled up, without moving focus", () => {
    render("online", { step: "project", missing: "/wt/gone" });
    expect(host.querySelector("[data-terminal-bar=fallback]")?.textContent).toContain("/wt/gone");
    const before = document.activeElement;
    state.surface.atBottom = true;
    act(() => state.surface.output?.());
    expect(host.querySelector("[data-terminal-new-output]")).toBeNull();
    state.surface.atBottom = false;
    act(() => state.surface.output?.());
    expect(host.querySelector("[data-terminal-new-output]")).not.toBeNull();
    expect(document.activeElement).toBe(before);
    act(() => { host.querySelector<HTMLButtonElement>("[data-terminal-new-output]")?.click(); });
    expect(state.surface.scrolled).toBe(1);
    expect(host.querySelector("[data-terminal-new-output]")).toBeNull();
  });
});
