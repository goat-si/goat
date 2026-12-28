// @vitest-environment jsdom
import { act, createElement } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, describe, expect, it, vi } from "vitest";
import { SplitThreadLayout } from "../bot-home/SplitThreadLayout.tsx";
import { useEscEmergencyStop } from "../cua/ComputerUseEscStopNotice.tsx";
import { readDomShortcutContext, resolveDailyShortcut } from "./shortcuts.ts";
import { liveDailyShortcutLookup } from "./v1ShortcutsDispatch.ts";

(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;

let cleanup: (() => void) | null = null;

afterEach(() => {
  cleanup?.();
  cleanup = null;
  document.body.innerHTML = "";
});

function keyEvent(key: string, over: Partial<KeyboardEventInit> & { keyCode?: number } = {}) {
  return {
    key,
    code: over.code ?? (key.length === 1 ? `Key${key.toUpperCase()}` : key),
    metaKey: over.metaKey ?? false,
    ctrlKey: over.ctrlKey ?? false,
    altKey: over.altKey ?? false,
    shiftKey: over.shiftKey ?? false,
    repeat: over.repeat ?? false,
    isComposing: over.isComposing ?? false,
    keyCode: over.keyCode,
  };
}

describe("shortcut overlay & Escape hygiene (#144 audit)", () => {
  it("ignores inline [role='listbox'] and closing [data-closed] popups in readDomShortcutContext, while modal listboxes still block Cmd+N", () => {
    const inlineListbox = document.createElement("div");
    inlineListbox.setAttribute("role", "listbox");
    document.body.appendChild(inlineListbox);

    const closedPopover = document.createElement("div");
    closedPopover.setAttribute("data-slot", "popover-popup");
    closedPopover.setAttribute("data-closed", "");
    document.body.appendChild(closedPopover);

    const closedDialog = document.createElement("div");
    closedDialog.setAttribute("role", "dialog");
    closedDialog.setAttribute("data-closed", "");
    document.body.appendChild(closedDialog);

    const ctx = readDomShortcutContext({ target: document.body }, {
      confirmDialogActive: false,
      canStopTurn: true,
      platform: "MacIntel",
      doc: document,
    });
    expect(ctx.hasOverlay).toBe(false);
    expect(resolveDailyShortcut(keyEvent("n", { metaKey: true, code: "KeyN" }), ctx, liveDailyShortcutLookup)).toEqual({
      type: "new_thread",
    });

    // Modal listbox with aria-modal="true" still blocks.
    const modalListbox = document.createElement("div");
    modalListbox.setAttribute("role", "listbox");
    modalListbox.setAttribute("aria-modal", "true");
    document.body.appendChild(modalListbox);
    const modalCtx = readDomShortcutContext({ target: document.body }, {
      confirmDialogActive: false,
      canStopTurn: true,
      platform: "MacIntel",
      doc: document,
    });
    expect(modalCtx.hasOverlay).toBe(true);
    expect(resolveDailyShortcut(keyEvent("n", { metaKey: true, code: "KeyN" }), modalCtx, liveDailyShortcutLookup)).toBeNull();
  });

  it("CUA panic chords stop with a RightPanelSheet, Toast, hidden popup, inline listbox or open popover mounted, and bare Escape never stops", () => {
    const onStop = vi.fn();
    function Harness() {
      useEscEmergencyStop({ active: true, onEmergencyStop: onStop });
      return createElement("div", { "data-cua-harness": "" });
    }
    const container = document.createElement("div");
    document.body.appendChild(container);
    const root = createRoot(container);
    act(() => root.render(createElement(Harness)));
    cleanup = () => {
      act(() => root.unmount());
      container.remove();
    };

    // Sheet popup, toast popup, hidden popup, and inline listbox never block the panic chords.
    const sheet = document.createElement("div");
    sheet.setAttribute("data-slot", "sheet-popup");
    const toast = document.createElement("div");
    toast.setAttribute("data-slot", "toast-popup");
    const hiddenPopup = document.createElement("div");
    hiddenPopup.setAttribute("data-slot", "popover-popup");
    hiddenPopup.setAttribute("hidden", "");
    const inlineListbox = document.createElement("div");
    inlineListbox.setAttribute("role", "listbox");
    const option = document.createElement("button");
    inlineListbox.appendChild(option);
    document.body.append(sheet, toast, hiddenPopup, inlineListbox);

    // #4688: bare Escape is never an emergency stop and stays unhandled for whatever owns it.
    const bareEscape = new KeyboardEvent("keydown", { key: "Escape", bubbles: true, cancelable: true });
    act(() => {
      option.dispatchEvent(bareEscape);
    });
    expect(onStop).not.toHaveBeenCalled();
    expect(bareEscape.defaultPrevented).toBe(false);

    act(() => {
      option.dispatchEvent(new KeyboardEvent("keydown", { key: "Escape", code: "Escape", ctrlKey: true, shiftKey: true, bubbles: true, cancelable: true }));
    });
    expect(onStop).toHaveBeenCalledTimes(1);
    expect(onStop).toHaveBeenLastCalledWith("keyboard");

    // A visible popover keeps bare Escape (it closes the popover), and the panic chords still stop.
    const openPopover = document.createElement("div");
    openPopover.setAttribute("data-slot", "popover-popup");
    document.body.appendChild(openPopover);
    const popoverEscape = new KeyboardEvent("keydown", { key: "Escape", bubbles: true, cancelable: true });
    act(() => {
      window.dispatchEvent(popoverEscape);
    });
    expect(onStop).toHaveBeenCalledTimes(1);
    expect(popoverEscape.defaultPrevented).toBe(false);
    act(() => {
      window.dispatchEvent(new KeyboardEvent("keydown", { key: ".", code: "Period", metaKey: true, bubbles: true, cancelable: true }));
    });
    expect(onStop).toHaveBeenCalledTimes(2);
    act(() => {
      window.dispatchEvent(new KeyboardEvent("keydown", { key: "Escape", code: "Escape", metaKey: true, shiftKey: true, bubbles: true, cancelable: true }));
    });
    expect(onStop).toHaveBeenCalledTimes(3);
  });

  it("allows SplitThreadLayout Escape inside inline [data-state='open'] and [role='listbox'] while still guarding popovers and dialogs", () => {
    const onClose = vi.fn();
    const container = document.createElement("div");
    document.body.appendChild(container);
    const root = createRoot(container);
    act(() => {
      root.render(
        createElement(SplitThreadLayout, {
          split: true,
          chat: createElement("div", null, "Chat"),
          onClose,
          panel: createElement(
            "div",
            null,
            createElement(
              "div",
              { "data-state": "open" },
              createElement("button", { type: "button", "data-inline-disclosure": "" }, "Inside collapsible"),
            ),
            createElement(
              "div",
              { role: "listbox" },
              createElement("button", { type: "button", "data-inline-listbox-item": "" }, "Option"),
            ),
            createElement(
              "div",
              { "data-slot": "popover-popup" },
              createElement("button", { type: "button", "data-popover-btn": "" }, "Inside popover"),
            ),
          ),
        }),
      );
    });
    cleanup = () => {
      act(() => root.unmount());
      container.remove();
    };

    // Inside popover: Escape must NOT close the split pane.
    const popoverBtn = container.querySelector<HTMLButtonElement>("[data-popover-btn]")!;
    act(() => {
      popoverBtn.dispatchEvent(new KeyboardEvent("keydown", { key: "Escape", bubbles: true, cancelable: true }));
    });
    expect(onClose).not.toHaveBeenCalled();

    // Inside inline [data-state="open"] collapsible or [role="listbox"]: Escape closes the split pane.
    const disclosureBtn = container.querySelector<HTMLButtonElement>("[data-inline-disclosure]")!;
    act(() => {
      disclosureBtn.dispatchEvent(new KeyboardEvent("keydown", { key: "Escape", bubbles: true, cancelable: true }));
    });
    expect(onClose).toHaveBeenCalledTimes(1);

    const listboxItem = container.querySelector<HTMLButtonElement>("[data-inline-listbox-item]")!;
    act(() => {
      listboxItem.dispatchEvent(new KeyboardEvent("keydown", { key: "Escape", bubbles: true, cancelable: true }));
    });
    expect(onClose).toHaveBeenCalledTimes(2);
  });
});
