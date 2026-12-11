// @vitest-environment jsdom
// GOAT 2 row menus (owner 2026-12-11): 14px glyphs and one icon column per level, so a row whose icon name the menu
// does not draw (Clear session's, before nodes.ts knew rotate-ccw) never starts its label left of its siblings.
import { afterEach, describe, expect, it } from "vitest";
import { dismissContextMenu, showContextMenuFallback } from "./contextMenuFallback.ts";

afterEach(() => dismissContextMenu(false));

const rows = () => [...document.querySelectorAll<HTMLButtonElement>('[data-context-menu="true"] [role^="menuitem"]')];

describe("context menu icon column", () => {
  it("draws 14px glyphs and keeps an empty slot for a row without a known glyph", () => {
    void showContextMenuFallback([
      { id: "pin", label: "Pin thread", icon: "pin" },
      { id: "clear", label: "Clear session", icon: "no-such-glyph" },
      { id: "plain", label: "Plain row" },
    ]);
    const [pin, clear, plain] = rows();
    expect(pin?.firstElementChild?.tagName.toLowerCase()).toBe("svg");
    expect(pin?.firstElementChild?.getAttribute("class")).toContain("sm:size-3.5");
    for (const row of [clear, plain]) {
      expect(row?.firstElementChild?.getAttribute("data-context-menu-icon-slot"), row?.textContent ?? "").toBe("true");
    }
  });

  it("adds no slot to a menu where no row has a glyph", () => {
    void showContextMenuFallback([
      { id: "a", label: "Fork thread" },
      { id: "b", label: "Fork thread in new worktree" },
    ]);
    for (const row of rows()) expect(row.querySelector("[data-context-menu-icon-slot]")).toBeNull();
  });

  it("knows every glyph the thread row menu names, including Clear session's rotate-ccw", async () => {
    const { CONTEXT_MENU_ICONS } = await import("./components/solar/nodes.ts");
    for (const name of ["rotate-ccw", "more-horizontal", "link"]) expect(CONTEXT_MENU_ICONS[name], name).toBeDefined();
  });
});
