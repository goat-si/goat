// @vitest-environment jsdom
import { act } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, describe, expect, it, vi } from "vitest";
import { toastManager } from "../components/ui/toast";
import type {
  Goat2PreviewPromptRequest,
  Goat2PreviewPromptSettledEvent,
  Goat2PreviewPromptsBridge,
} from "../components/preview/previewBridge";
import {
  BrowserPromptDock,
  resetBrowserPromptsStoreForTests,
} from "./BrowserPromptDock.tsx";

(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;

let cleanup: (() => void) | null = null;

afterEach(() => {
  cleanup?.();
  cleanup = null;
  resetBrowserPromptsStoreForTests();
  vi.restoreAllMocks();
});

function setInputValue(input: HTMLInputElement, value: string): void {
  const descriptor = Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, "value");
  descriptor?.set?.call(input, value);
  input.dispatchEvent(new Event("input", { bubbles: true }));
}

describe("BrowserPromptDock (R3-A-P0-1)", () => {
  it("subscribes on mount, renders queued prompts, submits OK with edited text, cancels on Escape, and unsubscribes on unmount", async () => {
    let onRequestListener: ((req: Goat2PreviewPromptRequest) => void) | null = null;
    let onSettledListener: ((ev: Goat2PreviewPromptSettledEvent) => void) | null = null;
    const offRequest = vi.fn();
    const offSettled = vi.fn();
    const respond = vi.fn().mockResolvedValue(true);

    const firstPrompt: Goat2PreviewPromptRequest = {
      requestId: "prompt-1",
      webContentsId: 12,
      tabId: "tab-1",
      origin: "https://app.example.test",
      message: "Enter your workspace name",
      defaultPromptText: "alpha",
      createdAt: 1000,
    };
    const secondPrompt: Goat2PreviewPromptRequest = {
      requestId: "prompt-2",
      webContentsId: 12,
      tabId: "tab-1",
      origin: "https://app.example.test",
      message: "Confirm tag",
      defaultPromptText: "v1.0",
      createdAt: 1001,
    };

    const bridge: Goat2PreviewPromptsBridge = {
      respond,
      listPending: vi.fn().mockResolvedValue([firstPrompt]),
      onRequest: vi.fn((listener) => {
        onRequestListener = listener;
        return offRequest;
      }),
      onSettled: vi.fn((listener) => {
        onSettledListener = listener;
        return offSettled;
      }),
    };

    const container = document.createElement("div");
    document.body.append(container);
    const root = createRoot(container);
    cleanup = () => {
      act(() => root.unmount());
      container.remove();
    };

    await act(async () => {
      root.render(<BrowserPromptDock bridge={bridge} />);
    });

    await vi.waitFor(() => {
      const dock = container.querySelector<HTMLElement>("[data-browser-prompt-dock]");
      expect(dock).not.toBeNull();
      expect(dock?.textContent).toContain("https://app.example.test");
      expect(dock?.textContent).toContain("Enter your workspace name");
      const input = dock?.querySelector<HTMLInputElement>("[data-browser-prompt-input]");
      expect(input?.value).toBe("alpha");
    });

    // Queue a second prompt via onRequest and verify queue counter.
    await act(async () => {
      onRequestListener?.(secondPrompt);
    });
    expect(container.querySelector("[data-prompt-queue-count]")?.textContent).toBe("1 / 2");

    // Edit input value and submit via OK button.
    const input1 = container.querySelector<HTMLInputElement>("[data-browser-prompt-input]")!;
    await act(async () => {
      setInputValue(input1, "beta-workspace");
    });
    await act(async () => {
      container.querySelector<HTMLButtonElement>("[data-browser-prompt-submit]")?.click();
      await Promise.resolve();
    });

    expect(respond).toHaveBeenCalledWith("prompt-1", {
      accepted: true,
      value: "beta-workspace",
    });

    // Second prompt now renders with its own defaultPromptText initialized cleanly.
    await vi.waitFor(() => {
      const dock = container.querySelector<HTMLElement>("[data-browser-prompt-dock]");
      expect(dock?.textContent).toContain("Confirm tag");
      const input2 = dock?.querySelector<HTMLInputElement>("[data-browser-prompt-input]");
      expect(input2?.value).toBe("v1.0");
    });

    // Pressing Escape cancels the active prompt.
    const dockEl = container.querySelector<HTMLElement>("[data-browser-prompt-dock]")!;
    await act(async () => {
      dockEl.dispatchEvent(new KeyboardEvent("keydown", { key: "Escape", bubbles: true }));
      await Promise.resolve();
    });
    expect(respond).toHaveBeenCalledWith("prompt-2", { accepted: false });
    expect(container.querySelector("[data-browser-prompt-dock]")).toBeNull();

    // Settled event removes an arriving prompt cleanly.
    await act(async () => {
      onRequestListener?.({
        ...firstPrompt,
        requestId: "prompt-3",
        message: "Third prompt",
      });
    });
    expect(container.querySelector("[data-browser-prompt-dock]")).not.toBeNull();
    await act(async () => {
      onSettledListener?.({ requestId: "prompt-3", reason: "timeout" });
    });
    expect(container.querySelector("[data-browser-prompt-dock]")).toBeNull();

    // Unmounting detaches both IPC listeners (sending prompt dock inactive to Electron main).
    cleanup();
    cleanup = null;
    expect(offRequest).toHaveBeenCalledTimes(1);
    expect(offSettled).toHaveBeenCalledTimes(1);
  });

  it("surfaces a toast error and keeps the prompt open when respond rejects", async () => {
    const toastSpy = vi.spyOn(toastManager, "add").mockImplementation(() => "t-prompt-err");
    const req: Goat2PreviewPromptRequest = {
      requestId: "prompt-err",
      webContentsId: 9,
      origin: "https://fail.example.test",
      message: "Enter token",
      defaultPromptText: "",
      createdAt: 2000,
    };
    const bridge: Goat2PreviewPromptsBridge = {
      respond: vi.fn().mockRejectedValue(new Error("Prompt channel closed")),
      listPending: vi.fn().mockResolvedValue([req]),
      onRequest: vi.fn(() => () => undefined),
      onSettled: vi.fn(() => () => undefined),
    };

    const container = document.createElement("div");
    document.body.append(container);
    const root = createRoot(container);
    cleanup = () => {
      act(() => root.unmount());
      container.remove();
    };

    await act(async () => {
      root.render(<BrowserPromptDock bridge={bridge} />);
    });
    await vi.waitFor(() => {
      expect(container.querySelector("[data-browser-prompt-dock]")).not.toBeNull();
    });
    await act(async () => {
      container.querySelector<HTMLButtonElement>("[data-browser-prompt-cancel]")?.click();
      await Promise.resolve();
    });
    await vi.waitFor(() => {
      expect(toastSpy).toHaveBeenCalledWith(
        expect.objectContaining({
          type: "error",
          description: "Prompt channel closed",
        }),
      );
    });
    expect(container.querySelector("[data-browser-prompt-dock]")).not.toBeNull();
  });

  it("guards Escape against IME composition (isComposing, keyCode 229, Process) and stops plain Escape from leaking to parent handlers (#9b)", async () => {
    const respond = vi.fn().mockResolvedValue(true);
    const req: Goat2PreviewPromptRequest = {
      requestId: "prompt-ime",
      webContentsId: 12,
      origin: "https://ime.example.test",
      message: "Enter Korean text",
      defaultPromptText: "",
      createdAt: 3000,
    };
    const bridge: Goat2PreviewPromptsBridge = {
      respond,
      listPending: vi.fn().mockResolvedValue([req]),
      onRequest: vi.fn(() => () => undefined),
      onSettled: vi.fn(() => () => undefined),
    };

    const container = document.createElement("div");
    document.body.append(container);
    const root = createRoot(container);
    cleanup = () => {
      act(() => root.unmount());
      container.remove();
    };

    await act(async () => {
      root.render(<BrowserPromptDock bridge={bridge} />);
    });
    await vi.waitFor(() => {
      expect(container.querySelector("[data-browser-prompt-input]")).not.toBeNull();
    });

    const input = container.querySelector<HTMLInputElement>("[data-browser-prompt-input]")!;
    input.focus();

    // 1. isComposing: true Escape must NOT dismiss the prompt.
    await act(async () => {
      input.dispatchEvent(new KeyboardEvent("keydown", { key: "Escape", isComposing: true, bubbles: true, cancelable: true }));
      await Promise.resolve();
    });
    expect(respond).not.toHaveBeenCalled();

    // 2. macOS WebKit keyCode === 229 Escape must NOT dismiss the prompt.
    const webkitEsc = new KeyboardEvent("keydown", { key: "Escape", isComposing: false, bubbles: true, cancelable: true });
    Object.defineProperty(webkitEsc, "keyCode", { value: 229 });
    await act(async () => {
      input.dispatchEvent(webkitEsc);
      await Promise.resolve();
    });
    expect(respond).not.toHaveBeenCalled();

    // 3. key === "Process" Escape must NOT dismiss the prompt.
    await act(async () => {
      input.dispatchEvent(new KeyboardEvent("keydown", { key: "Process", code: "Escape", bubbles: true, cancelable: true }));
      await Promise.resolve();
    });
    expect(respond).not.toHaveBeenCalled();

    // 3b. Modified Escape chords (Shift+Escape, Cmd+Shift+Escape) must NOT dismiss the prompt.
    await act(async () => {
      input.dispatchEvent(new KeyboardEvent("keydown", { key: "Escape", code: "Escape", shiftKey: true, bubbles: true, cancelable: true }));
      input.dispatchEvent(new KeyboardEvent("keydown", { key: "Escape", code: "Escape", metaKey: true, shiftKey: true, bubbles: true, cancelable: true }));
      await Promise.resolve();
    });
    expect(respond).not.toHaveBeenCalled();

    // 3c. Higher-tier dialog open above: BrowserPromptDock must yield Escape (both capture layer and React onKeyDown).
    const dialog = document.createElement("div");
    dialog.setAttribute("role", "dialog");
    document.body.appendChild(dialog);
    try {
      const guardedEsc = new KeyboardEvent("keydown", { key: "Escape", code: "Escape", bubbles: true, cancelable: true });
      await act(async () => {
        input.dispatchEvent(guardedEsc);
        await Promise.resolve();
      });
      expect(respond).not.toHaveBeenCalled();
      expect(guardedEsc.defaultPrevented).toBe(false);
    } finally {
      dialog.remove();
    }

    // 4. Plain Escape dismisses the prompt and stops propagation before reaching window bubble listeners.
    const parentEscape = vi.fn();
    window.addEventListener("keydown", parentEscape);
    try {
      const plainEsc = new KeyboardEvent("keydown", { key: "Escape", code: "Escape", bubbles: true, cancelable: true });
      await act(async () => {
        input.dispatchEvent(plainEsc);
        await Promise.resolve();
      });
      expect(respond).toHaveBeenCalledWith("prompt-ime", { accepted: false });
      expect(plainEsc.defaultPrevented).toBe(true);
      expect(parentEscape).not.toHaveBeenCalled();
    } finally {
      window.removeEventListener("keydown", parentEscape);
    }
  });
});
