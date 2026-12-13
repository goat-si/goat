// RED->GREEN Chromium browser verification for OS-native surface material, typography, scrollbars,
// selection, and keycap shortcut formatting across data-platform="darwin" | "win32" | "linux" | "web".
import "../app.css";
import "../index.css";
import "../lift-entry.css";
import { afterEach, describe, expect, it } from "vitest";
import { syncDocumentPlatformAttribute } from "../lib/platform.ts";
import { formatPlatformShortcutLabel, formatPlatformShortcutParts } from "../shortcuts/platformShortcuts.ts";
import { formatSnapShotShortcutLabel } from "../desktop/snapShot.ts";
import {
  SCROLL_HOVER_ATTRIBUTE,
  SCROLLING_ATTRIBUTE,
} from "../shell/overlayScrollbars.ts";

const cleanup: Array<() => void> = [];

afterEach(() => {
  for (const fn of cleanup.splice(0)) fn();
  const root = document.documentElement;
  root.removeAttribute("data-platform");
  root.removeAttribute("data-desktop-client");
  root.removeAttribute("data-desktop-window-material");
  root.removeAttribute("data-appearance-preset");
  root.removeAttribute("data-high-contrast");
  root.classList.remove("dark");
  root.style.removeProperty("-webkit-font-smoothing");
  root.style.removeProperty("--font-sans");
  root.style.removeProperty("--goat2-font-sans");
  root.style.removeProperty("--font-mono");
  root.style.removeProperty("--goat2-font-mono");
});

function mount<K extends keyof HTMLElementTagNameMap>(
  tag: K,
  attrs: Record<string, string> = {},
  style: Partial<CSSStyleDeclaration> = {},
  parent: HTMLElement = document.body,
): HTMLElementTagNameMap[K] {
  const el = document.createElement(tag);
  for (const [key, value] of Object.entries(attrs)) el.setAttribute(key, value);
  Object.assign(el.style, style);
  parent.append(el);
  cleanup.push(() => el.remove());
  return el;
}

describe("OS-native CSS tokens & rendering (Chromium)", () => {
  it("applies OS-native font stacks and smoothing across darwin, win32, linux, and web (including [data-v1])", () => {
    const root = document.documentElement;
    // Simulate applyAppearanceFontVariables() setting inline fontSmoothing=true on <html>.
    root.style.setProperty("-webkit-font-smoothing", "antialiased");
    const v1 = mount("div", { "data-v1": "" });
    const v1Text = mount("p", {}, {}, v1);
    const code = mount("code", {}, {}, document.body);

    syncDocumentPlatformAttribute(document, { platform: "darwin" });
    expect(root.getAttribute("data-platform")).toBe("darwin");
    expect(root.hasAttribute("data-desktop-client")).toBe(true);
    expect(getComputedStyle(document.body).fontFamily).toContain("SF Pro Text");
    expect(getComputedStyle(document.body).fontFamily).toContain("Apple SD Gothic Neo");
    expect(getComputedStyle(v1Text).fontFamily).toContain("SF Pro Text");
    expect(getComputedStyle(code).fontFamily).toContain("SF Mono");
    expect(getComputedStyle(root).getPropertyValue("-webkit-font-smoothing")).toBe("antialiased");

    syncDocumentPlatformAttribute(document, { platform: "win32" });
    expect(root.getAttribute("data-platform")).toBe("win32");
    expect(getComputedStyle(document.body).fontFamily).toContain("Segoe UI Variable Text");
    expect(getComputedStyle(document.body).fontFamily).toContain("Malgun Gothic");
    expect(getComputedStyle(v1Text).fontFamily).toContain("Segoe UI Variable Text");
    expect(getComputedStyle(code).fontFamily).toContain("Consolas");
    // Windows ClearType must override inline antialiased smoothing on <html>.
    expect(getComputedStyle(root).getPropertyValue("-webkit-font-smoothing")).toBe("auto");
    expect(getComputedStyle(document.body).getPropertyValue("-webkit-font-smoothing")).toBe("auto");

    syncDocumentPlatformAttribute(document, { platform: "linux" });
    expect(root.getAttribute("data-platform")).toBe("linux");
    expect(getComputedStyle(document.body).fontFamily).toContain("Noto Sans KR");
    expect(getComputedStyle(document.body).fontFamily).toContain("Noto Sans CJK KR");
    expect(getComputedStyle(v1Text).fontFamily).toContain("Noto Sans KR");
    expect(getComputedStyle(code).fontFamily).toContain("JetBrains Mono");
    expect(getComputedStyle(root).getPropertyValue("-webkit-font-smoothing")).toBe("auto");
    expect(
      parseFloat(getComputedStyle(document.body).lineHeight) /
        parseFloat(getComputedStyle(document.body).fontSize),
    ).toBeGreaterThanOrEqual(1.54);

    syncDocumentPlatformAttribute(document, { platform: "web" });
    expect(root.getAttribute("data-platform")).toBe("web");
    expect(getComputedStyle(document.body).fontFamily).toContain("Inter Variable");
    expect(getComputedStyle(v1Text).fontFamily).toContain("Inter Variable");

    // User custom font override must still beat OS defaults.
    root.style.setProperty("--font-sans", '"Custom Sans", sans-serif');
    root.style.setProperty("--goat2-font-sans", '"Custom Sans", sans-serif');
    expect(getComputedStyle(document.body).fontFamily).toContain("Custom Sans");
    expect(getComputedStyle(v1Text).fontFamily).toContain("Custom Sans");
  });

  it("applies thin scrollbars on win32 and linux without layout shift while preserving darwin/web overlay behavior and [data-v1] 6px bars", () => {
    const scroller = mount("div", {}, { height: "120px", width: "220px", overflowY: "auto" });
    mount("div", {}, { height: "1600px" }, scroller);
    const v1 = mount("div", { "data-v1": "" }, { height: "120px", width: "220px", overflowY: "auto" });
    mount("div", {}, { height: "1600px" }, v1);
    const rail = mount("div", { "data-rail-nav-scroll": "" }, { height: "120px", width: "44px", overflowY: "auto" });
    mount("div", {}, { height: "1600px" }, rail);

    for (const platform of ["darwin", "web"] as const) {
      syncDocumentPlatformAttribute(document, { platform });
      expect(getComputedStyle(scroller).scrollbarWidth, platform).toBe("auto");
      expect(getComputedStyle(rail).scrollbarWidth, platform).toBe("none");
    }

    for (const platform of ["win32", "linux"] as const) {
      syncDocumentPlatformAttribute(document, { platform });
      expect(getComputedStyle(scroller).scrollbarWidth, platform).toBe("thin");
      const restWidth = scroller.clientWidth;
      scroller.setAttribute(SCROLL_HOVER_ATTRIBUTE, "");
      expect(scroller.clientWidth, `${platform} no gutter shift on hover`).toBe(restWidth);
      expect(getComputedStyle(scroller).scrollbarColor, `${platform} shows neutral thumb on hover`).not.toBe(
        "rgba(0, 0, 0, 0) rgba(0, 0, 0, 0)",
      );
      scroller.removeAttribute(SCROLL_HOVER_ATTRIBUTE);
      scroller.setAttribute(SCROLLING_ATTRIBUTE, "");
      expect(scroller.clientWidth, `${platform} no gutter shift while scrolling`).toBe(restWidth);
      scroller.removeAttribute(SCROLLING_ATTRIBUTE);

      // [data-v1] keeps scrollbar-color: auto and scrollbar-width: auto so 6px ::-webkit-scrollbar rules stay active.
      expect(getComputedStyle(v1).scrollbarColor, `${platform} [data-v1]`).toBe("auto");
      expect(getComputedStyle(v1).scrollbarWidth, `${platform} [data-v1]`).toBe("auto");
      expect(getComputedStyle(rail).scrollbarWidth, `${platform} hidden rail`).toBe("none");
    }
  });

  it("enforces OS-native window material tokens, crisp win32/linux outer frame, zero backdrop-filter blur on win32/linux, and clean [data-main-well]", () => {
    const root = document.documentElement;
    const shell = mount("div", { "data-host-shell": "" });
    const well = mount("div", { "data-main-well": "" }, {}, shell);
    const v1 = mount("div", { "data-v1": "" }, {}, well);
    const dialogBackdrop = mount("div", { "data-slot": "dialog-backdrop", class: "dialog-backdrop" }, {}, v1);
    const dropdownGlass = mount("div", { class: "dropdown-glass" }, {}, v1);
    const alertGlass = mount("div", { class: "alert-glass" }, {}, v1);
    const composerShell = mount("div", { "data-slot": "composer-shell" }, {}, v1);

    root.setAttribute("data-appearance-preset", "liquid-glass");

    syncDocumentPlatformAttribute(document, { platform: "darwin" });
    root.setAttribute("data-desktop-window-material", "macos-glass");
    expect(getComputedStyle(root).getPropertyValue("--goat2-platform-material").trim()).toBe("macos-vibrancy");
    expect(getComputedStyle(root).getPropertyValue("--goat2-window-corner-radius").trim()).toBe("10px");
    expect(getComputedStyle(well).backdropFilter).toBe("none");
    expect(getComputedStyle(well).boxShadow).toBe("none");

    syncDocumentPlatformAttribute(document, { platform: "win32" });
    root.setAttribute("data-desktop-window-material", "windows-mica");
    expect(getComputedStyle(root).getPropertyValue("--goat2-platform-material").trim()).toBe("windows-fluent");
    expect(getComputedStyle(root).getPropertyValue("--goat2-window-corner-radius").trim()).toBe("8px");
    expect(getComputedStyle(dialogBackdrop).backdropFilter).toBe("none");
    expect(getComputedStyle(dropdownGlass).backdropFilter).toBe("none");
    expect(getComputedStyle(alertGlass).backdropFilter).toBe("none");
    expect(getComputedStyle(alertGlass).backgroundImage).toBe("none");
    expect(getComputedStyle(composerShell, "::before").backdropFilter).toBe("none");
    expect(getComputedStyle(shell, "::after").borderTopStyle).toBe("solid");
    expect(getComputedStyle(well).backdropFilter).toBe("none");
    expect(getComputedStyle(well).boxShadow).toBe("none");

    syncDocumentPlatformAttribute(document, { platform: "linux" });
    root.setAttribute("data-desktop-window-material", "macos-glass");
    expect(getComputedStyle(root).getPropertyValue("--goat2-platform-material").trim()).toBe("linux-gtk");
    expect(getComputedStyle(root).getPropertyValue("--goat2-window-corner-radius").trim()).toBe("0px");
    expect(getComputedStyle(dialogBackdrop).backdropFilter).toBe("none");
    expect(getComputedStyle(dropdownGlass).backdropFilter).toBe("none");
    expect(getComputedStyle(alertGlass).backdropFilter).toBe("none");
    expect(getComputedStyle(alertGlass).backgroundImage).toBe("none");
    expect(getComputedStyle(composerShell, "::before").backdropFilter).toBe("none");
    expect(getComputedStyle(document.body).backgroundColor).not.toBe("rgba(0, 0, 0, 0)");
    expect(getComputedStyle(shell, "::after").borderTopStyle).toBe("solid");
    expect(getComputedStyle(well).backdropFilter).toBe("none");
    expect(getComputedStyle(well).boxShadow).toBe("none");

    syncDocumentPlatformAttribute(document, { platform: "web" });
    expect(root.hasAttribute("data-desktop-client")).toBe(false);
    expect(getComputedStyle(root).getPropertyValue("--goat2-platform-material").trim()).toBe("web-standard");
  });

  it("branches shortcut keycap labels and kbd styling cleanly per data-platform with zero stray macOS glyphs on win32/linux", () => {
    const root = document.documentElement;
    const kbd = mount("kbd", { "data-slot": "kbd" });

    syncDocumentPlatformAttribute(document, { platform: "darwin" });
    expect(formatPlatformShortcutParts("CommandOrControl+Alt+Shift+K")).toEqual(["⌘", "⌥", "⇧", "K"]);
    expect(formatPlatformShortcutLabel("CommandOrControl+Shift+2")).toBe("⌘⇧2");
    expect(formatSnapShotShortcutLabel("CommandOrControl+Shift+2", true)).toBe("⌘⇧2");

    for (const platform of ["win32", "linux"] as const) {
      syncDocumentPlatformAttribute(document, { platform });
      const parts = formatPlatformShortcutParts("CommandOrControl+Alt+Shift+K");
      const label = formatPlatformShortcutLabel("CommandOrControl+Shift+2");
      expect(parts).toEqual(["Ctrl", "Alt", "Shift", "K"]);
      expect(label).toBe("Ctrl+Shift+2");
      expect(label).not.toMatch(/[⌘⌥⇧⌃]/);
      expect(formatSnapShotShortcutLabel("CommandOrControl+Shift+2", false)).toBe("Ctrl+Shift+2");
      expect(getComputedStyle(kbd).whiteSpace).toBe("nowrap");
      expect(getComputedStyle(kbd).paddingLeft).toBe("5px");
    }

    // Light, Dark, and High-Contrast selection tokens stay distinct and non-empty.
    syncDocumentPlatformAttribute(document, { platform: "win32" });
    const lightSelection = getComputedStyle(root).getPropertyValue("--goat2-selection-bg").trim();
    root.classList.add("dark");
    const darkSelection = getComputedStyle(root).getPropertyValue("--goat2-selection-bg").trim();
    root.setAttribute("data-high-contrast", "true");
    const hcSelection = getComputedStyle(root).getPropertyValue("--goat2-selection-bg").trim();
    expect(lightSelection).not.toBe("");
    expect(darkSelection).not.toBe(lightSelection);
    expect(hcSelection).not.toBe(darkSelection);
  });
});
