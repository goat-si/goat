import "./app.css";
import "./index.css";
import "./lift-entry.css";
import "./popup/popupPolish.css";
import { createElement, useRef } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, describe, expect, it } from "vitest";
import { page } from "vitest/browser";
import { AnchoredPopup } from "./popup/AnchoredPopup.tsx";
import { RailMorePopover } from "./sidebar/RailMorePopover.tsx";
import { V1I18n } from "./i18n.tsx";

const cleanups: Array<() => void> = [];

afterEach(() => {
  document.documentElement.classList.remove("dark");
  document.documentElement.removeAttribute("data-high-contrast");
  for (const cleanup of cleanups.splice(0)) cleanup();
});

function mount(node: ReturnType<typeof createElement>): HTMLElement {
  const host = document.createElement("div");
  document.body.append(host);
  const root = createRoot(host);
  root.render(node);
  cleanups.push(() => {
    root.unmount();
    host.remove();
  });
  return host;
}

function OverlaySurfaceFixture() {
  const anchor = useRef<HTMLDivElement | null>(null);
  return createElement(
    "div",
    { "data-v1": "" },
    createElement(
      "div",
      {
        "data-slot": "popover-popup",
        className:
          "dropdown-glass relative rounded-lg before:pointer-events-none before:absolute before:inset-0 before:shadow-[0_1px_rgb(0_0_0/4%)] dark:before:shadow-[0_-1px_rgb(255_255_255/6%)]",
      },
      createElement(
        "button",
        {
          type: "button",
          "data-slot": "button",
          className:
            "relative border before:pointer-events-none before:absolute before:inset-0 before:shadow-[0_1px_rgb(0_0_0/4%)] dark:before:shadow-[0_-1px_rgb(255_255_255/6%)]",
        },
        "Action",
      ),
    ),
    createElement(
      "div",
      { "data-slot": "menu-popup", className: "dropdown-glass rounded-lg" },
      createElement(
        "div",
        { className: "p-1" },
        createElement(
          "div",
          { "data-slot": "menu-item", className: "rounded-sm" },
          "Settings",
          createElement("kbd", { "data-slot": "menu-shortcut" }, "⌘,"),
        ),
        createElement("div", { "data-slot": "menu-separator", className: "mx-2 my-1 h-px" }),
      ),
    ),
    createElement(
      "div",
      { "data-slot": "select-popup", className: "rounded-lg" },
      createElement(
        "div",
        { className: "dropdown-glass rounded-lg" },
        createElement(
          "div",
          { "data-slot": "select-list", className: "p-1" },
          createElement("div", { "data-slot": "select-item", className: "rounded-sm" }, "Option A"),
        ),
      ),
    ),
    createElement(
      "div",
      {
        "data-slot": "tooltip-popup",
        className:
          "relative rounded-md border bg-popover before:pointer-events-none before:absolute before:inset-0 before:shadow-[0_1px_rgb(0_0_0/4%)] dark:before:shadow-[0_-1px_rgb(255_255_255/6%)]",
      },
      createElement("div", { "data-slot": "tooltip-viewport", className: "px-2 py-1" }, "Hint"),
    ),
    createElement("div", { "data-slot": "dialog-backdrop", className: "dialog-backdrop" }),
    createElement(
      "div",
      { "data-slot": "dialog-popup", className: "dialog-glass rounded-2xl border" },
      createElement("div", { "data-slot": "dialog-footer", className: "border-t" }),
    ),
    createElement("div", { "data-slot": "alert-dialog-popup", className: "dialog-glass rounded-2xl border" }),
    createElement(
      "div",
      { "data-slot": "command-dialog-popup", className: "dialog-glass rounded-2xl border" },
      createElement(
        "div",
        { className: "contents" },
        createElement("div", { className: "relative" }, createElement("input", { "data-slot": "autocomplete-input" })),
        createElement(
          "div",
          { "data-slot": "command-list" },
          createElement("div", { "data-slot": "command-item", className: "rounded-sm" }, "Jump to thread"),
        ),
        createElement(
          "div",
          { "data-slot": "command-footer" },
          createElement("kbd", { "data-slot": "kbd" }, "Esc"),
        ),
      ),
    ),
    createElement(
      "div",
      { "data-slot": "toast-viewport" },
      createElement(
        "div",
        { className: "dropdown-glass rounded-lg shadow-xl shadow-black/25", "data-test-toast": "" },
        createElement("button", { type: "button", "data-slot": "toast-close" }, "×"),
      ),
    ),
    createElement("div", { ref: anchor, style: { position: "fixed", left: 200, top: 200, width: 40, height: 28 } }),
    createElement(AnchoredPopup, {
      anchor,
      placement: { side: "bottom", align: "start", gap: 6 },
      children: createElement("div", {
        "data-model-panel": "",
        style: {
          backgroundColor: "var(--goat2-popover)",
          borderRadius: 12,
          boxShadow: "var(--goat2-shadow-popover)",
          width: 240,
          height: 120,
        },
      }),
    }),
  );
}

describe("GOAT 2 elevated popup & overlay polish (Light Carbon & OLED Dark)", () => {
  it("eliminates bevel pseudo-shadows and frosted blur across popups, menus, dialogs, tooltips, toasts, and Command Palette in Light Carbon", async () => {
    await page.viewport(1280, 800);
    document.documentElement.classList.remove("dark");
    mount(createElement(OverlaySurfaceFixture));

    await expect.poll(() => document.querySelector('[data-slot="command-dialog-popup"]')).not.toBeNull();

    for (const selector of [
      '[data-slot="popover-popup"]',
      '[data-slot="menu-popup"]',
      '[data-slot="select-popup"]',
      '[data-slot="tooltip-popup"]',
      '[data-slot="dialog-popup"]',
      '[data-slot="alert-dialog-popup"]',
      '[data-slot="command-dialog-popup"]',
      '[data-slot="popover-popup"] [data-slot="button"]',
    ]) {
      const el = document.querySelector<HTMLElement>(selector)!;
      expect(el, selector).not.toBeNull();
      const before = getComputedStyle(el, "::before");
      expect(before.boxShadow, `${selector} ::before shadow`).toBe("none");
      expect(before.content, `${selector} ::before content`).toBe("none");
    }

    const menu = document.querySelector<HTMLElement>('[data-slot="menu-popup"]')!;
    const menuStyle = getComputedStyle(menu);
    expect(menuStyle.borderRadius).toBe("12px");
    expect(menuStyle.backdropFilter).toBe("none");
    expect(menuStyle.backgroundColor).toMatch(/^(?:rgba?\(255,\s*255,\s*255|color\(srgb 1 1 1)/);

    const menuInner = menu.querySelector<HTMLElement>(":scope > div")!;
    expect(getComputedStyle(menuInner).padding).toBe("6px");

    const menuItem = document.querySelector<HTMLElement>('[data-slot="menu-item"]')!;
    expect(getComputedStyle(menuItem).borderRadius).toBe("7px");

    const selectItem = document.querySelector<HTMLElement>('[data-slot="select-item"]')!;
    expect(getComputedStyle(selectItem).borderRadius).toBe("7px");

    const commandItem = document.querySelector<HTMLElement>('[data-slot="command-item"]')!;
    expect(getComputedStyle(commandItem).borderRadius).toBe("7px");

    const separator = document.querySelector<HTMLElement>('[data-slot="menu-separator"]')!;
    expect(getComputedStyle(separator).height).toBe("1px");

    const shortcut = document.querySelector<HTMLElement>('[data-slot="menu-shortcut"]')!;
    expect(getComputedStyle(shortcut).borderTopWidth).toBe("0px");
    expect(getComputedStyle(shortcut).boxShadow).toBe("none");

    const kbd = document.querySelector<HTMLElement>('[data-slot="kbd"]')!;
    expect(getComputedStyle(kbd).borderTopWidth).toBe("0px");
    expect(getComputedStyle(kbd).boxShadow).toBe("none");

    const dialog = document.querySelector<HTMLElement>('[data-slot="dialog-popup"]')!;
    const dialogStyle = getComputedStyle(dialog);
    expect(dialogStyle.borderRadius).toBe("14px");
    expect(dialogStyle.backdropFilter).toBe("none");
    expect(dialogStyle.backgroundColor).toBe("rgb(255, 255, 255)");

    const palette = document.querySelector<HTMLElement>('[data-slot="command-dialog-popup"]')!;
    expect(getComputedStyle(palette).borderRadius).toBe("14px");
    expect(getComputedStyle(palette).backgroundColor).toBe("rgb(255, 255, 255)");

    const tooltip = document.querySelector<HTMLElement>('[data-slot="tooltip-popup"]')!;
    const tooltipStyle = getComputedStyle(tooltip);
    expect(tooltipStyle.borderRadius).toBe("8px");
    expect(tooltipStyle.backgroundColor).toBe("rgb(255, 255, 255)");
    expect(tooltipStyle.backdropFilter).toBe("none");

    const toast = document.querySelector<HTMLElement>("[data-test-toast]")!;
    const toastStyle = getComputedStyle(toast);
    expect(toastStyle.borderRadius).toBe("12px");
    expect(toastStyle.backdropFilter).toBe("none");
    expect(toastStyle.backgroundColor).toBe("rgb(255, 255, 255)");

    const backdrop = document.querySelector<HTMLElement>('[data-slot="dialog-backdrop"]')!;
    expect(getComputedStyle(backdrop).backgroundColor).toBe("rgba(0, 0, 0, 0.24)");

    const modelPanel = document.querySelector<HTMLElement>("[data-model-panel]")!;
    expect(getComputedStyle(modelPanel).backgroundColor).toBe("rgb(255, 255, 255)");
    expect(getComputedStyle(modelPanel).borderRadius).toBe("12px");
  });

  it("renders harmonized OLED Dark elevated carbon surfaces (#202023 / #1B1B1E / #27272B) with zero bevels and crisp RailMorePopover", async () => {
    await page.viewport(1280, 800);
    document.documentElement.classList.add("dark");
    mount(
      createElement(
        V1I18n,
        null,
        createElement(OverlaySurfaceFixture),
        createElement(RailMorePopover, {
          bots: [{ botId: "main", name: "GOAT", line: "Assistant", role: "main", face: createElement("span") }],
          railBots: [],
          onPinBot: () => {},
          onUnpinBot: () => {},
          destinations: [
            { id: "fleet", label: "Fleet", shown: true, live: true, icon: createElement("span"), onOpen: () => {} },
          ],
          onToggleDestination: () => {},
          onMoveDestination: () => {},
          onResetDestinations: () => {},
          isCustomized: false,
          onClose: () => {},
        }),
      ),
    );

    await expect.poll(() => document.querySelector("[data-rail-more-popover]")).not.toBeNull();

    const menu = document.querySelector<HTMLElement>('[data-slot="menu-popup"]')!;
    expect(getComputedStyle(menu).backgroundColor).toBe("rgb(32, 32, 35)");
    expect(getComputedStyle(menu).backdropFilter).toBe("none");

    const popover = document.querySelector<HTMLElement>('[data-slot="popover-popup"]')!;
    expect(getComputedStyle(popover).backgroundColor).toBe("rgb(32, 32, 35)");
    expect(getComputedStyle(popover, "::before").boxShadow).toBe("none");

    const dialog = document.querySelector<HTMLElement>('[data-slot="dialog-popup"]')!;
    expect(getComputedStyle(dialog).backgroundColor).toBe("rgb(27, 27, 30)");
    expect(getComputedStyle(dialog).backdropFilter).toBe("none");

    const palette = document.querySelector<HTMLElement>('[data-slot="command-dialog-popup"]')!;
    expect(getComputedStyle(palette).backgroundColor).toBe("rgb(27, 27, 30)");
    expect(getComputedStyle(palette, "::before").boxShadow).toBe("none");

    const tooltip = document.querySelector<HTMLElement>('[data-slot="tooltip-popup"]')!;
    expect(getComputedStyle(tooltip).backgroundColor).toBe("rgb(39, 39, 43)");
    expect(getComputedStyle(tooltip, "::before").boxShadow).toBe("none");

    const toast = document.querySelector<HTMLElement>("[data-test-toast]")!;
    expect(getComputedStyle(toast).backgroundColor).toBe("rgb(32, 32, 35)");
    expect(getComputedStyle(toast).backdropFilter).toBe("none");

    const backdrop = document.querySelector<HTMLElement>('[data-slot="dialog-backdrop"]')!;
    expect(getComputedStyle(backdrop).backgroundColor).toBe("rgba(0, 0, 0, 0.52)");

    const modelPanel = document.querySelector<HTMLElement>("[data-model-panel]")!;
    expect(getComputedStyle(modelPanel).backgroundColor).toBe("rgb(32, 32, 35)");

    const railMore = document.querySelector<HTMLElement>("[data-rail-more-popover]")!;
    expect(getComputedStyle(railMore).backgroundColor).toBe("rgb(32, 32, 35)");
    expect(getComputedStyle(railMore).borderRadius).toBe("12px");

    // FE-COLOR-RESTRAINT-01: RailMorePopover switch uses monochrome ink, never chromatic blue.
    const railSwitch = railMore.querySelector<HTMLElement>('[data-rail-toggle="fleet"]')!;
    expect(getComputedStyle(railSwitch).backgroundColor).toBe("rgb(241, 242, 244)");

    // FE-TYPO-FLOOR-01: every section header and control inside RailMorePopover is >= 12px.
    for (const el of railMore.querySelectorAll<HTMLElement>("section, button, span, div")) {
      const size = Number.parseFloat(getComputedStyle(el).fontSize);
      if (Number.isFinite(size) && size > 0) {
        expect(size).toBeGreaterThanOrEqual(12);
      }
    }
  });

  it("applies GOAT 2 standalone modal grammar (.goat2-modal-backdrop/.goat2-modal-dialog) and opacity-only backdrop transitions", async () => {
    await page.viewport(1280, 800);
    document.documentElement.classList.remove("dark");
    mount(
      createElement(
        "div",
        { className: "goat2-modal-backdrop", "data-test-standalone-backdrop": "" },
        createElement(
          "div",
          { role: "dialog", "aria-modal": "true", className: "goat2-modal-dialog", "data-test-standalone-dialog": "" },
          createElement("div", { className: "goat2-modal-header" }, createElement("h2", { className: "goat2-modal-title" }, "Confirm action")),
          createElement("div", { className: "goat2-modal-body" }, "Body copy"),
          createElement("div", { className: "goat2-modal-footer" }, createElement("button", { type: "button", className: "goat2-modal-btn", "data-variant": "primary" }, "Confirm")),
        ),
      ),
    );

    await expect.poll(() => document.querySelector("[data-test-standalone-dialog]")).not.toBeNull();

    const standaloneBackdrop = document.querySelector<HTMLElement>("[data-test-standalone-backdrop]")!;
    const standaloneDialog = document.querySelector<HTMLElement>("[data-test-standalone-dialog]")!;
    const title = standaloneDialog.querySelector<HTMLElement>(".goat2-modal-title")!;
    expect(getComputedStyle(standaloneBackdrop).backgroundColor).toBe("rgba(0, 0, 0, 0.24)");
    expect(getComputedStyle(standaloneDialog).backgroundColor).toBe("rgb(255, 255, 255)");
    expect(getComputedStyle(standaloneDialog).borderRadius).toBe("14px");
    expect(getComputedStyle(title).fontSize).toBe("16px");
    expect(getComputedStyle(title).fontWeight).toBe("600");

    document.documentElement.classList.add("dark");
    expect(getComputedStyle(standaloneBackdrop).backgroundColor).toBe("rgba(0, 0, 0, 0.52)");
    expect(getComputedStyle(standaloneDialog).backgroundColor).toBe("rgb(27, 27, 30)");
  });
});
