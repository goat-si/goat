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
import { Alert, AlertDescription, AlertTitle } from "./components/ui/alert.tsx";
import { dismissContextMenu, showContextMenuFallback } from "./contextMenuFallback.ts";
import { installV1ContextMenuPortal } from "./contextMenuPortal.ts";

const cleanups: Array<() => void> = [];

afterEach(() => {
  dismissContextMenu(false);
  const root = document.documentElement;
  root.classList.remove("dark");
  root.removeAttribute("data-high-contrast");
  root.removeAttribute("data-appearance-preset");
  root.removeAttribute("data-liquid-glass");
  root.removeAttribute("data-glass-solid");
  root.removeAttribute("data-desktop-glass-opaque");
  root.removeAttribute("data-platform");
  root.removeAttribute("data-dark-brightness");
  root.style.removeProperty("--dark-lift");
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
        { className: "dropdown-glass rounded-xl shadow-(--shadow-popover)", "data-test-toast": "" },
        createElement("button", { type: "button", "data-slot": "toast-close" }, "×"),
      ),
    ),
    createElement(
      Alert,
      { "data-test-default-alert": "" } as Record<string, unknown>,
      createElement(AlertTitle, null, "Workspace note"),
      createElement(AlertDescription, null, "Opaque tonal surface."),
    ),
    createElement(
      Alert,
      { surface: "glass", variant: "warning", "data-test-glass-alert": "" } as Record<string, unknown>,
      createElement(AlertTitle, null, "Provider degraded"),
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

describe("GOAT 2 Recessed Precision overlays, Liquid Glass isolation & unified menus", () => {
  it("renders 100% opaque Light overlays (#FFFFFF), zero default backdrop-filter, concentric 12/8 menu geometry, 13px rows, 12px shortcuts, and real Alert tonal surface", async () => {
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
    expect(menuStyle.borderRadius).toBe("14px");
    expect(menuStyle.backdropFilter).toBe("none");
    expect(menuStyle.backgroundColor).toBe("rgb(255, 255, 255)");

    const menuInner = menu.querySelector<HTMLElement>(":scope > div")!;
    expect(getComputedStyle(menuInner).padding).toBe("4px");

    const menuItem = document.querySelector<HTMLElement>('[data-slot="menu-item"]')!;
    expect(getComputedStyle(menuItem).borderRadius).toBe("10px");
    expect(getComputedStyle(menuItem).fontSize).toBe("13px");
    expect(getComputedStyle(menuItem).minHeight).toBe("28px");

    const selectItem = document.querySelector<HTMLElement>('[data-slot="select-item"]')!;
    expect(getComputedStyle(selectItem).borderRadius).toBe("10px");
    expect(getComputedStyle(selectItem).fontSize).toBe("13px");

    const commandItem = document.querySelector<HTMLElement>('[data-slot="command-item"]')!;
    expect(getComputedStyle(commandItem).borderRadius).toBe("10px");

    const separator = document.querySelector<HTMLElement>('[data-slot="menu-separator"]')!;
    expect(getComputedStyle(separator).height).toBe("1px");

    const shortcut = document.querySelector<HTMLElement>('[data-slot="menu-shortcut"]')!;
    expect(getComputedStyle(shortcut).borderTopWidth).toBe("0px");
    expect(getComputedStyle(shortcut).boxShadow).toBe("none");
    expect(getComputedStyle(shortcut).fontSize).toBe("12px");

    const kbd = document.querySelector<HTMLElement>('[data-slot="kbd"]')!;
    expect(getComputedStyle(kbd).borderTopWidth).toBe("0px");
    expect(getComputedStyle(kbd).boxShadow).toBe("none");
    expect(getComputedStyle(kbd).fontSize).toBe("12px");

    const dialog = document.querySelector<HTMLElement>('[data-slot="dialog-popup"]')!;
    const dialogStyle = getComputedStyle(dialog);
    expect(dialogStyle.borderRadius).toBe("16px");
    expect(dialogStyle.backdropFilter).toBe("none");
    expect(dialogStyle.backgroundColor).toBe("rgb(255, 255, 255)");

    const palette = document.querySelector<HTMLElement>('[data-slot="command-dialog-popup"]')!;
    expect(getComputedStyle(palette).borderRadius).toBe("16px");
    expect(getComputedStyle(palette).backgroundColor).toBe("rgb(255, 255, 255)");

    const tooltip = document.querySelector<HTMLElement>('[data-slot="tooltip-popup"]')!;
    const tooltipStyle = getComputedStyle(tooltip);
    expect(tooltipStyle.borderRadius).toBe("6px");
    expect(tooltipStyle.backgroundColor).toBe("rgb(255, 255, 255)");
    expect(tooltipStyle.backdropFilter).toBe("none");

    const toast = document.querySelector<HTMLElement>("[data-test-toast]")!;
    const toastStyle = getComputedStyle(toast);
    expect(toastStyle.borderRadius).toBe("14px");
    expect(toastStyle.backdropFilter).toBe("none");
    expect(toastStyle.backgroundColor).toBe("rgb(255, 255, 255)");

    const toastClose = document.querySelector<HTMLElement>('[data-slot="toast-close"]')!;
    expect(getComputedStyle(toastClose).backdropFilter).toBe("none");
    expect(getComputedStyle(toastClose).backgroundColor).toBe("rgb(255, 255, 255)");

    const backdrop = document.querySelector<HTMLElement>('[data-slot="dialog-backdrop"]')!;
    expect(getComputedStyle(backdrop).backgroundColor).toBe("rgba(0, 0, 0, 0.24)");
    expect(getComputedStyle(backdrop).backdropFilter).toBe("none");

    const defaultAlert = document.querySelector<HTMLElement>("[data-test-default-alert]")!;
    expect(getComputedStyle(defaultAlert).backgroundColor).toBe("rgb(245, 246, 248)");

    const glassAlert = document.querySelector<HTMLElement>("[data-test-glass-alert]")!;
    expect(getComputedStyle(glassAlert).backdropFilter).toBe("none");
    expect(getComputedStyle(glassAlert).backgroundColor).toMatch(
      /^(?:rgb\(\d+,\s*\d+,\s*\d+\)|color\(srgb [\d.]+ [\d.]+ [\d.]+\))$/,
    );

    const modelPanel = document.querySelector<HTMLElement>("[data-model-panel]")!;
    expect(getComputedStyle(modelPanel).backgroundColor).toBe("rgb(255, 255, 255)");
    expect(getComputedStyle(modelPanel).borderRadius).toBe("12px");
  });

  it("renders 100% opaque Recessed Precision Dark overlays (#363940) across brightness levels, zero backdrop-filter, and crisp RailMorePopover", async () => {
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
    expect(getComputedStyle(menu).backgroundColor).toBe("rgb(54, 57, 64)");
    expect(getComputedStyle(menu).backdropFilter).toBe("none");

    const popover = document.querySelector<HTMLElement>('[data-slot="popover-popup"]')!;
    expect(getComputedStyle(popover).backgroundColor).toBe("rgb(54, 57, 64)");
    expect(getComputedStyle(popover, "::before").boxShadow).toBe("none");

    const dialog = document.querySelector<HTMLElement>('[data-slot="dialog-popup"]')!;
    expect(getComputedStyle(dialog).backgroundColor).toBe("rgb(54, 57, 64)");
    expect(getComputedStyle(dialog).backdropFilter).toBe("none");

    const palette = document.querySelector<HTMLElement>('[data-slot="command-dialog-popup"]')!;
    expect(getComputedStyle(palette).backgroundColor).toBe("rgb(54, 57, 64)");
    expect(getComputedStyle(palette, "::before").boxShadow).toBe("none");

    const tooltip = document.querySelector<HTMLElement>('[data-slot="tooltip-popup"]')!;
    expect(getComputedStyle(tooltip).backgroundColor).toBe("rgb(54, 57, 64)");
    expect(getComputedStyle(tooltip, "::before").boxShadow).toBe("none");

    const toast = document.querySelector<HTMLElement>("[data-test-toast]")!;
    expect(getComputedStyle(toast).backgroundColor).toBe("rgb(54, 57, 64)");
    expect(getComputedStyle(toast).backdropFilter).toBe("none");

    const backdrop = document.querySelector<HTMLElement>('[data-slot="dialog-backdrop"]')!;
    expect(getComputedStyle(backdrop).backgroundColor).toBe("rgba(0, 0, 0, 0.52)");
    expect(getComputedStyle(backdrop).backdropFilter).toBe("none");

    const defaultAlert = document.querySelector<HTMLElement>("[data-test-default-alert]")!;
    expect(getComputedStyle(defaultAlert).backgroundColor).toBe("rgb(16, 17, 20)");

    const glassAlert = document.querySelector<HTMLElement>("[data-test-glass-alert]")!;
    expect(getComputedStyle(glassAlert).backdropFilter).toBe("none");
    expect(getComputedStyle(glassAlert).backgroundColor).toMatch(
      /^(?:rgb\(\d+,\s*\d+,\s*\d+\)|color\(srgb [\d.]+ [\d.]+ [\d.]+\))$/,
    );

    const modelPanel = document.querySelector<HTMLElement>("[data-model-panel]")!;
    expect(getComputedStyle(modelPanel).backgroundColor).toBe("rgb(54, 57, 64)");

    const railMore = document.querySelector<HTMLElement>("[data-rail-more-popover]")!;
    expect(getComputedStyle(railMore).backgroundColor).toBe("rgb(54, 57, 64)");
    expect(getComputedStyle(railMore).borderRadius).toBe("14px");

    // FE-COLOR-RESTRAINT-01: RailMorePopover switch uses monochrome ink (#F1F2F5), never chromatic blue.
    const railSwitch = railMore.querySelector<HTMLElement>('[data-rail-toggle="fleet"]')!;
    expect(getComputedStyle(railSwitch).backgroundColor).toBe("rgb(241, 242, 245)");

    // Dark brightness lift keeps overlays 100% opaque (alpha 255, no rgba() or / alpha channel).
    document.documentElement.setAttribute("data-dark-brightness", "100");
    document.documentElement.style.setProperty("--dark-lift", "100%");
    const liftedBg = getComputedStyle(menu).backgroundColor;
    expect(liftedBg).toMatch(/^(?:rgb\(\d+,\s*\d+,\s*\d+\)|color\(srgb [\d.]+ [\d.]+ [\d.]+\))$/);
    expect(liftedBg).not.toBe("rgb(54, 57, 64)");

    // FE-TYPO-FLOOR-01: every section header and control inside RailMorePopover is >= 12px.
    for (const el of railMore.querySelectorAll<HTMLElement>("section, button, span, div")) {
      const size = Number.parseFloat(getComputedStyle(el).fontSize);
      if (Number.isFinite(size) && size > 0) {
        expect(size).toBeGreaterThanOrEqual(12);
      }
    }
  });

  it("isolates Liquid Glass translucency & backdrop-filter strictly behind explicit opt-in and blocks it on win32/linux/solid/high-contrast", async () => {
    await page.viewport(1280, 800);
    document.documentElement.classList.add("dark");
    mount(createElement(OverlaySurfaceFixture));
    await expect.poll(() => document.querySelector('[data-slot="menu-popup"]')).not.toBeNull();

    const menu = document.querySelector<HTMLElement>('[data-slot="menu-popup"]')!;
    const backdrop = document.querySelector<HTMLElement>('[data-slot="dialog-backdrop"]')!;
    const glassAlert = document.querySelector<HTMLElement>("[data-test-glass-alert]")!;

    // Default: zero blur, 100% opaque.
    expect(getComputedStyle(menu).backdropFilter).toBe("none");
    expect(getComputedStyle(backdrop).backdropFilter).toBe("none");
    expect(getComputedStyle(glassAlert).backdropFilter).toBe("none");

    // Simulated opt-in via data-appearance-preset="liquid-glass".
    document.documentElement.setAttribute("data-appearance-preset", "liquid-glass");
    expect(getComputedStyle(menu).backdropFilter).toContain("blur(");
    expect(getComputedStyle(backdrop).backdropFilter).toContain("blur(");
    expect(getComputedStyle(glassAlert).backdropFilter).toContain("blur(");

    // Blocked on win32, linux, solid guard, and high-contrast.
    for (const [attr, val] of [
      ["data-platform", "win32"],
      ["data-platform", "linux"],
      ["data-glass-solid", ""],
      ["data-desktop-glass-opaque", ""],
      ["data-high-contrast", "true"],
    ] as const) {
      document.documentElement.setAttribute(attr, val);
      expect(getComputedStyle(menu).backdropFilter, `${attr}=${val}`).toBe("none");
      expect(getComputedStyle(backdrop).backdropFilter, `${attr}=${val}`).toBe("none");
      expect(getComputedStyle(glassAlert).backdropFilter, `${attr}=${val}`).toBe("none");
      document.documentElement.removeAttribute(attr);
    }

    // Simulated opt-in via data-liquid-glass="true" (and off when "false").
    document.documentElement.removeAttribute("data-appearance-preset");
    document.documentElement.setAttribute("data-liquid-glass", "true");
    expect(getComputedStyle(menu).backdropFilter).toContain("blur(");
    document.documentElement.setAttribute("data-liquid-glass", "false");
    expect(getComputedStyle(menu).backdropFilter).toBe("none");
  });

  it("renders contextMenuFallback with unified menu-popup/menu-item slots, zero inline ad-hoc CSS, and exact Light/Dark Recessed Precision tokens", async () => {
    await page.viewport(1280, 800);
    installV1ContextMenuPortal();
    document.documentElement.classList.remove("dark");

    void showContextMenuFallback(
      [
        { id: "pin", label: "Pin thread", icon: "pin", detail: "⌘P" },
        {
          id: "move",
          label: "Move",
          icon: "folder-tree",
          separatorBefore: true,
          children: [{ id: "move-under-thread", label: "Move under thread…", icon: "git-branch" }],
        },
        { id: "delete", label: "Delete", icon: "trash", destructive: true, separatorBefore: true },
      ],
      { x: 120, y: 120 },
    );

    await expect.poll(() => document.querySelector('[data-context-menu="true"]')).not.toBeNull();
    const menu = document.querySelector<HTMLElement>('[data-context-menu="true"]')!;
    expect(menu.dataset.slot).toBe("menu-popup");
    expect(menu.style.borderRadius).toBe("");
    expect(menu.style.background).toBe("");

    const menuStyle = getComputedStyle(menu);
    expect(menuStyle.backgroundColor).toBe("rgb(255, 255, 255)");
    expect(menuStyle.backdropFilter).toBe("none");
    expect(menuStyle.borderRadius).toBe("14px");

    const inner = menu.querySelector<HTMLElement>('[data-slot="menu-content"]')!;
    expect(getComputedStyle(inner).padding).toBe("4px");

    const pinBtn = menu.querySelector<HTMLButtonElement>('[data-slot="menu-item"]')!;
    expect(pinBtn.style.background).toBe("");
    expect(pinBtn.style.fontSize).toBe("");
    const pinStyle = getComputedStyle(pinBtn);
    expect(pinStyle.borderRadius).toBe("10px");
    expect(pinStyle.fontSize).toBe("13px");
    expect(pinBtn.getBoundingClientRect().height).toBeGreaterThanOrEqual(28);
    expect(pinBtn.getBoundingClientRect().height).toBeLessThanOrEqual(30);

    const shortcut = menu.querySelector<HTMLElement>('[data-slot="menu-shortcut"]')!;
    expect(getComputedStyle(shortcut).fontSize).toBe("12px");
    expect(getComputedStyle(shortcut).borderTopWidth).toBe("0px");

    document.documentElement.classList.add("dark");
    expect(getComputedStyle(menu).backgroundColor).toBe("rgb(54, 57, 64)");
  });

  it("applies GOAT 2 standalone modal grammar (.goat2-modal-backdrop/.goat2-modal-dialog) with opaque defaults", async () => {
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
    expect(getComputedStyle(standaloneBackdrop).backdropFilter).toBe("none");
    expect(getComputedStyle(standaloneDialog).backgroundColor).toBe("rgb(255, 255, 255)");
    expect(getComputedStyle(standaloneDialog).borderRadius).toBe("16px");
    expect(getComputedStyle(title).fontSize).toBe("16px");
    expect(getComputedStyle(title).fontWeight).toBe("600");

    document.documentElement.classList.add("dark");
    expect(getComputedStyle(standaloneBackdrop).backgroundColor).toBe("rgba(0, 0, 0, 0.52)");
    expect(getComputedStyle(standaloneDialog).backgroundColor).toBe("rgb(54, 57, 64)");
  });
});
