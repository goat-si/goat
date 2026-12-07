// @vitest-environment jsdom
// P1-04.1 (GOAT 1 #3367): the bot's right panel keeps what the person typed when the window crosses the bot home's
// docked/sheet breakpoint. GOAT 1 keeps an open Home open across its window gate (v1 goatBotLayout.ts:212-246,
// GoatBotChatView.memory.browser.test.tsx:811-899), with the typed wording kept (v1 useRetainedNoteWordings.ts). Here
// the panel is the inspector and its Library search box holds the typed text. The panel is open by default in GOAT 2,
// so narrowing hides it instead of covering the chat; opening it shows the sheet as it was left.
import { act } from "react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { click, mountBotHome, setUpDom, tearDown, waitFor } from "./botHomeAppHarness.tsx";

vi.setConfig({ testTimeout: 30_000 });

const q = (root: ParentNode, sel: string) => root.querySelector<HTMLElement>(sel);

/** A window whose width can cross the bot home breakpoint: matchMedia answers and tells its listeners. */
function resizableWindow() {
  let narrow = false;
  const listeners = new Set<() => void>();
  Object.defineProperty(window, "matchMedia", {
    writable: true,
    configurable: true,
    value: vi.fn().mockImplementation((query: string) => ({
      // The sidebar's 768px query and the bot panel's own sheet query (botPanelLayout.ts) both answer "narrow".
      get matches() { return query.startsWith("(max-width:") && narrow; },
      media: query, onchange: null,
      addEventListener: (_: string, cb: () => void) => { if (query.startsWith("(max-width:")) listeners.add(cb); },
      removeEventListener: (_: string, cb: () => void) => { listeners.delete(cb); },
      addListener: () => {}, removeListener: () => {}, dispatchEvent: () => true,
    })),
  });
  return async (next: boolean) => {
    narrow = next;
    await act(async () => { for (const cb of [...listeners]) cb(); });
  };
}

function typeInto(input: HTMLInputElement, value: string) {
  Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, "value")?.set?.call(input, value);
  input.dispatchEvent(new Event("input", { bubbles: true }));
}

beforeEach(setUpDom);
afterEach(tearDown);

describe("the bot's right panel across the docked/sheet breakpoint", () => {
  it("keeps the open tab and the typed search when the window narrows, the sheet opens, and the window widens back", async () => {
    const resize = resizableWindow();
    const { container } = await mountBotHome({ botId: "reviewer", panelOpen: true });
    const panel = await waitFor(() => q(container, '[data-bot-inspector="reviewer"]'), "the docked inspector");
    await click(q(panel, '[data-inspector-tab="library"]'), "the Library tab");
    const search = await waitFor(() => q(container, "[data-library-search]") as HTMLInputElement | null, "the Library search box");
    await act(async () => typeInto(search, "release notes"));
    expect(search.value).toBe("release notes");

    await resize(true);
    // Narrow: the chat has the window; the panel is out of sight and covers nothing.
    expect(q(container, '[data-right-panel-overlay="true"]')).toBeNull();
    expect(q(container, "[data-right-panel-scrim]")).toBeNull();
    expect(q(container, '[data-bot-inspector="reviewer"]')?.closest("[hidden]")).not.toBeNull();
    // Opening the panel shows its sheet, still on Library with the words typed.
    await click(q(container, '[aria-label="Toggle right panel"]'), "the panel toggle");
    const sheet = await waitFor(() => q(container, '[data-right-panel-overlay="true"]'), "the panel in its sheet");
    expect(sheet.closest("[hidden]")).toBeNull();
    expect(q(sheet, '[data-inspector-tab="library"]')?.getAttribute("aria-selected")).toBe("true");
    expect((q(sheet, "[data-library-search]") as HTMLInputElement | null)?.value).toBe("release notes");

    await resize(false);
    // Wide again with the sheet open: docked beside the chat, holding the same.
    expect(q(container, '[data-right-panel-overlay="true"]')).toBeNull();
    const docked = q(container, '[data-bot-inspector="reviewer"]');
    expect(docked?.closest("[hidden]")).toBeNull();
    expect(q(docked!, '[data-inspector-tab="library"]')?.getAttribute("aria-selected")).toBe("true");
    expect((q(container, "[data-library-search]") as HTMLInputElement | null)?.value).toBe("release notes");
  });

  it("a panel the person closed stays closed when the window narrows (guard)", async () => {
    const resize = resizableWindow();
    const { container } = await mountBotHome({ botId: "reviewer", panelOpen: false });
    await waitFor(() => q(container, "[data-bot-timeline], [data-transcript]"), "the bot chat");
    expect(q(container, '[data-bot-inspector="reviewer"]')).toBeNull();
    await resize(true);
    expect(q(container, '[data-right-panel-overlay="true"]')).toBeNull();
    expect(q(container, '[data-bot-inspector="reviewer"]')).toBeNull();
  });
});
