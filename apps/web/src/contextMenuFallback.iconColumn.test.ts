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
    for (const name of ["rotate-ccw", "more-horizontal", "link", "folder-tree"]) expect(CONTEXT_MENU_ICONS[name], name).toBeDefined();
  });

  it("emits unified data-slot attributes, strips inline ad-hoc styles, and flips nested level-2 submenus at the right edge", async () => {
    Object.defineProperty(window, "innerWidth", { configurable: true, value: 420 });
    Object.defineProperty(window, "innerHeight", { configurable: true, value: 600 });

    void showContextMenuFallback(
      [
        { id: "hdr", label: "Group", header: true },
        { id: "pin", label: "Pin thread", icon: "pin", detail: "⌘P" },
        { id: "off", label: "Disabled row", disabled: true, detail: "Unavailable" },
        { id: "radio-on", label: "Follow settings", checked: true },
        { id: "radio-off", label: "Never", checked: false },
        {
          id: "move",
          label: "Move",
          icon: "folder-tree",
          separatorBefore: true,
          children: [
            {
              id: "top-menu",
              label: "Add to section",
              icon: "folder",
              children: [{ id: "top-new", label: "New section" }],
            },
          ],
        },
        { id: "delete", label: "Delete", icon: "trash", destructive: true, separatorBefore: true },
      ],
      { x: 180, y: 80 },
    );

    const root = document.querySelector<HTMLDivElement>('[data-context-menu="true"][data-level="0"]')!;
    expect(root.dataset.slot).toBe("menu-popup");
    expect(root.style.left).toBe("180px");
    expect(root.style.top).toBe("80px");
    expect(root.style.borderRadius).toBe("");
    expect(root.style.background).toBe("");
    expect(root.querySelector('[data-slot="menu-content"]')).not.toBeNull();
    expect(root.querySelector('[data-slot="menu-label"]')?.textContent).toBe("Group");
    expect(root.querySelector('[data-slot="menu-separator"]')).not.toBeNull();

    const [pin, off, radioOn, radioOff, move, del] = rows();
    expect(pin?.dataset.slot).toBe("menu-item");
    expect(pin?.style.background).toBe("");
    expect(pin?.querySelector('[data-slot="menu-shortcut"]')?.textContent).toBe("⌘P");
    expect(pin?.hasAttribute("data-disabled")).toBe(false);

    expect(off?.hasAttribute("data-disabled")).toBe(true);
    expect(off?.querySelector('[data-slot="menu-item-detail"]')?.textContent).toBe("Unavailable");
    expect(off?.querySelector('[data-slot="menu-shortcut"]')).toBeNull();

    expect(radioOn?.dataset.slot).toBe("menu-radio-item");
    expect(radioOn?.hasAttribute("data-checked")).toBe(true);
    expect(radioOff?.hasAttribute("data-checked")).toBe(false);

    expect(move?.dataset.slot).toBe("menu-sub-trigger");
    expect(move?.hasAttribute("data-popup-open")).toBe(false);
    expect(del?.dataset.variant).toBe("destructive");

    // Hover keeps inline styles clean (CSS owns hover styling, MOTION-HOVER-01).
    pin?.dispatchEvent(new MouseEvent("mouseenter", { bubbles: false }));
    expect(pin?.style.background).toBe("");

    // Open level 1 (Move) -> level 2 (Add to section) and verify right-edge flip at level 2.
    move!.getBoundingClientRect = () => ({ left: 260, right: 340, top: 140, bottom: 168, width: 80, height: 28, x: 260, y: 140, toJSON: () => ({}) });
    move!.dispatchEvent(new MouseEvent("mouseenter", { bubbles: false }));
    expect(move?.hasAttribute("data-popup-open")).toBe(true);

    const level1 = document.querySelector<HTMLDivElement>('[data-context-menu="true"][data-level="1"]')!;
    expect(level1.dataset.slot).toBe("menu-sub-content");
    const addToSection = level1.querySelector<HTMLButtonElement>('[data-slot="menu-sub-trigger"]')!;
    addToSection.getBoundingClientRect = () => ({ left: 320, right: 410, top: 140, bottom: 168, width: 90, height: 28, x: 320, y: 140, toJSON: () => ({}) });
    addToSection.dispatchEvent(new MouseEvent("mouseenter", { bubbles: false }));
    expect(addToSection.hasAttribute("data-popup-open")).toBe(true);

    const level2 = document.querySelector<HTMLDivElement>('[data-context-menu="true"][data-level="2"]')!;
    expect(level2.dataset.slot).toBe("menu-sub-content");
    level2.getBoundingClientRect = () => ({ left: 414, right: 574, top: 140, bottom: 176, width: 160, height: 36, x: 414, y: 140, toJSON: () => ({}) });
    await new Promise(requestAnimationFrame);
    // roomLeft = 320 - 4 = 316, width = 160 -> flipped left = 316 - 160 = 156px
    expect(Number.parseFloat(level2.style.left)).toBeLessThan(320);

    // Moving back to a leaf on level 0 closes submenus and clears data-popup-open.
    pin?.dispatchEvent(new MouseEvent("mouseenter", { bubbles: false }));
    expect(document.querySelector('[data-context-menu="true"][data-level="1"]')).toBeNull();
    expect(move?.hasAttribute("data-popup-open")).toBe(false);
  });
});
