// @vitest-environment jsdom
import { describe, expect, it, vi } from "vitest";
import { DEFAULT_UI } from "./uiState.ts";
import { dispatchDailyShortcut } from "./v1ShortcutsDispatch.ts";

describe("needs-answer shortcut on mounted panes", () => {
  it("cycles request controls without changing the layout", () => {
    document.body.innerHTML = `<div data-goat2-composer><textarea id="draft">keep me</textarea><div data-chat-composer-top-drawer="true"><button id="first">Answer</button></div></div><div data-goat2-composer inert><div data-chat-composer-top-drawer="true"><button id="hidden">Answer</button></div></div><div data-goat2-composer><button>Not waiting</button></div><div data-goat2-composer><div data-chat-composer-top-drawer="true"><button id="second">Answer</button></div></div>`;
    const setUi = vi.fn();
    const deps = { state: { ui: { ...DEFAULT_UI, mode: "threads" as const }, rows: [], main: null, bot: null, cards: {}, projects: [] }, client: { command: vi.fn() }, setUi, toggleSidebar: vi.fn(), doc: document, platform: "Linux" };
    const press = () => dispatchDailyShortcut(new KeyboardEvent("keydown", { key: "U", code: "KeyU", ctrlKey: true, shiftKey: true, bubbles: true, cancelable: true }), deps);
    expect(press()).toBe(true);
    expect(document.activeElement?.id).toBe("first");
    expect(press()).toBe(true);
    expect(document.activeElement?.id).toBe("second");
    expect(press()).toBe(true);
    expect(document.activeElement?.id).toBe("first");
    expect(setUi).not.toHaveBeenCalled();
    expect(document.querySelector<HTMLTextAreaElement>("#draft")?.value).toBe("keep me");
  });

  it("opens inbox through a custom binding", () => {
    document.body.innerHTML = "";
    const setUi = vi.fn();
    const deps = { state: { ui: { ...DEFAULT_UI, mode: "threads" as const }, rows: [], main: null, bot: null, cards: {}, projects: [] }, client: { command: vi.fn() }, setUi, toggleSidebar: vi.fn(), doc: document, platform: "Linux", lookup: { resolveCommand: () => "inbox.open" } };
    expect(dispatchDailyShortcut(new KeyboardEvent("keydown", { key: "i", ctrlKey: true, cancelable: true }), deps)).toBe(true);
    expect(setUi).toHaveBeenCalledWith({ mode: "inbox" });
  });
});
