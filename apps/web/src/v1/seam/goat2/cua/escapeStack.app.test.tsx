// @vitest-environment jsdom
// The Escape stack (ui-state/escapeStack.ts) end to end: the app's own window listeners (the CUA emergency stop tier in the
// capture phase, the daily shortcuts' stop_turn in the bubble phase) with real popovers on screen.
import { act, createElement } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, describe, expect, it, vi } from "vitest";
import { blankCard } from "../../../../host/fakeHost.ts";
import type { ThreadCard } from "../../../../host/wire.ts";
import { ContextUsageRing } from "../../../../threads/ContextUsageRing.tsx";
import { Popover } from "@base-ui/react/popover";
import { useEscEmergencyStop } from "./ComputerUseEscStopNotice.tsx";
import { escapeOwnedAbove, openEscapeOwner } from "../../../../ui-state/escapeStack.ts";
import { DEFAULT_UI } from "../../../../ui-state/uiState.ts";
import { dispatchDailyShortcut } from "../../../../ui-state/v1ShortcutsDispatch.ts";

(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;

let teardown: Array<() => void> = [];
afterEach(() => {
  for (const fn of teardown.reverse()) fn();
  teardown = [];
  document.body.innerHTML = "";
});

function render(node: ReturnType<typeof createElement>): Root {
  const host = document.createElement("div");
  document.body.appendChild(host);
  const root = createRoot(host);
  act(() => root.render(node));
  teardown.push(() => act(() => root.unmount()));
  return root;
}

function CuaRunning({ onStop }: { onStop: () => void }) {
  useEscEmergencyStop({ active: true, capture: true, onEmergencyStop: onStop });
  return null;
}

/** A running turn in the open thread, computer use active: the listeners the workspace installs. */
function app() {
  const command = vi.fn().mockResolvedValue(undefined);
  const emergencyStop = vi.fn();
  const running: ThreadCard = {
    ...blankCard("t1", "thread", "t1", "2026-12-10T00:00:00Z", { botId: null, parent: null, model: "m", cwd: "~" }),
    status: "running",
    activeRunId: "run-1",
  };
  const deps = {
    state: { ui: { ...DEFAULT_UI, mode: "threads" as const, threadId: "t1" }, rows: [], main: null, bot: null, cards: { t1: running }, projects: [] },
    client: { command },
    setUi: vi.fn(),
    toggleSidebar: vi.fn(),
    doc: document,
    platform: "MacIntel",
    confirmDialogActive: false,
  };
  const onKey = (event: KeyboardEvent) => void dispatchDailyShortcut(event, deps);
  window.addEventListener("keydown", onKey);
  teardown.push(() => window.removeEventListener("keydown", onKey));
  render(createElement(CuaRunning, { onStop: emergencyStop }));
  const stoppedTurn = () => command.mock.calls.some(([c]) => (c as { type?: string } | undefined)?.type === "stop_thread");
  return { emergencyStop, stoppedTurn };
}

const escape = (patch: KeyboardEventInit = {}) => new KeyboardEvent("keydown", { key: "Escape", code: "Escape", bubbles: true, cancelable: true, ...patch });

describe("Escape stack (W4-3)", () => {
  it("closes only an open Base UI popover while computer use runs: no emergency stop, no stop_turn", () => {
    const { emergencyStop, stoppedTurn } = app();
    // The popup as components/ui/popover.tsx renders it (Base UI Popover, data-slot="popover-popup").
    render(
      createElement(Popover.Root, { defaultOpen: true },
        createElement(Popover.Trigger, null, "Open"),
        createElement(Popover.Portal, null,
          createElement(Popover.Positioner, null,
            createElement(Popover.Popup, { "data-slot": "popover-popup" } as Record<string, unknown>, createElement("button", { id: "inside" }, "Inside"))))),
    );
    const popup = document.querySelector('[data-slot="popover-popup"]');
    expect(popup).not.toBeNull();
    expect(openEscapeOwner(document)).not.toBeNull();
    act(() => { (document.getElementById("inside") ?? document.body).dispatchEvent(escape()); });
    expect(emergencyStop).not.toHaveBeenCalled();
    expect(stoppedTurn()).toBe(false);
    expect(openEscapeOwner(document)).toBeNull();
    // With nothing above it, the next Escape reaches tier 8 and stops the turn (never computer use: #4688).
    act(() => { document.body.dispatchEvent(escape()); });
    expect(stoppedTurn()).toBe(true);
    expect(emergencyStop).not.toHaveBeenCalled();
  });

  it("never stops the turn while a Base UI select, combobox or autocomplete popup is open", () => {
    for (const slot of ["select-popup", "combobox-popup", "autocomplete-popup"]) {
      const { stoppedTurn } = app();
      document.body.insertAdjacentHTML("beforeend", `<button id="trigger">Pick</button><div data-slot="${slot}" role="listbox" data-open=""><div role="option">One</div></div>`);
      const trigger = document.getElementById("trigger")!;
      trigger.focus();
      act(() => { trigger.dispatchEvent(escape()); });
      expect({ slot, stopped: stoppedTurn() }).toEqual({ slot, stopped: false });
      for (const fn of teardown.reverse()) fn();
      teardown = [];
      document.body.innerHTML = "";
    }
  });

  it("does not let the ContextUsageRing's Escape leak to stop_turn", () => {
    const { emergencyStop, stoppedTurn } = app();
    render(createElement(ContextUsageRing, { usage: { usedTokens: 5, maxTokens: 10 } }));
    act(() => document.querySelector<HTMLButtonElement>("[data-context-usage-ring] button")!.click());
    expect(document.querySelector("[data-context-usage-popover]")).not.toBeNull();
    act(() => { document.body.dispatchEvent(escape()); });
    expect(document.querySelector("[data-context-usage-popover]")).toBeNull();
    expect(stoppedTurn()).toBe(false);
    expect(emergencyStop).not.toHaveBeenCalled();
  });

  it("stops computer use on Cmd+. from inside a ProseMirror editor that handles its own keys, and never stops the turn", () => {
    const { emergencyStop, stoppedTurn } = app();
    const editor = document.createElement("div");
    editor.className = "ProseMirror";
    editor.contentEditable = "true";
    editor.setAttribute("data-goat2-composer-editor", "true");
    // The editor's own keymap takes every key it sees (ProseMirror's keydown handler on its element).
    editor.addEventListener("keydown", (event) => { event.preventDefault(); event.stopPropagation(); });
    document.body.appendChild(editor);
    editor.focus();
    act(() => { editor.dispatchEvent(new KeyboardEvent("keydown", { key: ".", code: "Period", metaKey: true, bubbles: true, cancelable: true })); });
    expect(emergencyStop).toHaveBeenCalledTimes(1);
    expect(stoppedTurn()).toBe(false);
    // Also over an open popover: the panic chord always wins.
    document.body.insertAdjacentHTML("beforeend", '<div data-slot="popover-popup" role="dialog"></div>');
    act(() => { editor.dispatchEvent(new KeyboardEvent("keydown", { key: ".", code: "Period", metaKey: true, bubbles: true, cancelable: true })); });
    expect(emergencyStop).toHaveBeenCalledTimes(2);
  });

  it("names the owner above the page: a dialog before a popover, hints and closed popups never", () => {
    document.body.innerHTML = '<div data-slot="tooltip-popup">hint</div><div data-slot="menu-popup" data-closed=""></div><div role="tooltip">tip</div>';
    expect(openEscapeOwner(document)).toBeNull();
    document.body.insertAdjacentHTML("beforeend", '<div data-composer-trigger-menu="true"><button id="row">@file</button></div>');
    expect(openEscapeOwner(document)).toBe("popover");
    expect(escapeOwnedAbove(document.getElementById("row"), document)).toBe(true);
    document.body.insertAdjacentHTML("beforeend", '<div role="dialog" aria-modal="true"></div>');
    expect(openEscapeOwner(document)).toBe("modal");
  });
});

