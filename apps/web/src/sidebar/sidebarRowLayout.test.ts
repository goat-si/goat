// @vitest-environment jsdom
import { act, createElement } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, describe, expect, it } from "vitest";
import { getSidebarRowLayout, hydrateSidebarRowLayoutFromStorage, resolveEffectiveSidebarRows, resolveSidebarRowVariant, setSidebarRowLayout, SIDEBAR_ROW_LAYOUT_STORAGE_KEY, useSidebarRowLayout } from "./sidebarRowLayout.ts";

(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;

afterEach(() => { localStorage.clear(); setSidebarRowLayout("two-line"); });

describe("sidebar row layout", () => {
  it("follows an agent's sidebarRowLayout only while the person keeps the default", () => {
    expect(resolveEffectiveSidebarRows("two-line", "slim")).toEqual({ layout: "one-line", detailLine: false });
    expect(resolveEffectiveSidebarRows("two-line", "compact")).toEqual({ layout: "auto", detailLine: false });
    expect(resolveEffectiveSidebarRows("two-line", "card")).toEqual({ layout: "two-line", detailLine: true });
    expect(resolveEffectiveSidebarRows("two-line", null)).toEqual({ layout: "two-line", detailLine: false });
    expect(resolveEffectiveSidebarRows("two-line", "three-line")).toEqual({ layout: "two-line", detailLine: false });
    expect(resolveEffectiveSidebarRows("one-line", "card")).toEqual({ layout: "one-line", detailLine: false });
    expect(resolveEffectiveSidebarRows("auto", "slim")).toEqual({ layout: "auto", detailLine: false });
  });
  for (const section of ["priority", "pinned", "active", "settled", "snoozed"] as const) {
    for (const parent of [undefined, "card", "slim"] as const) {
      it(`${section}, parent ${parent ?? "none"}: resolves all layouts`, () => {
        const auto = section === "priority" || section === "pinned" || section === "active" || (section === "settled" && parent === "card") ? "card" : "slim";
        expect(resolveSidebarRowVariant(section, parent, "auto")).toBe(auto);
        expect(resolveSidebarRowVariant(section, parent, "two-line")).toBe("card");
        expect(resolveSidebarRowVariant(section, parent, "one-line")).toBe("slim");
      });
    }
  }
  it("persists preferences, removes the default and rejects invalid stored values", () => {
    setSidebarRowLayout("one-line");
    expect(localStorage.getItem(SIDEBAR_ROW_LAYOUT_STORAGE_KEY)).toBe("one-line");
    setSidebarRowLayout("two-line");
    expect(localStorage.getItem(SIDEBAR_ROW_LAYOUT_STORAGE_KEY)).toBeNull();
    localStorage.setItem(SIDEBAR_ROW_LAYOUT_STORAGE_KEY, "wrong");
    expect(hydrateSidebarRowLayoutFromStorage()).toBe("two-line");
  });
  it("updates subscribed components on cross-tab storage events", async () => {
    const container = document.createElement("div");
    const root = createRoot(container);
    function Observer() { return createElement("span", null, useSidebarRowLayout()); }
    await act(async () => { root.render(createElement(Observer)); });
    localStorage.setItem(SIDEBAR_ROW_LAYOUT_STORAGE_KEY, "one-line");
    await act(async () => { window.dispatchEvent(new StorageEvent("storage", { key: SIDEBAR_ROW_LAYOUT_STORAGE_KEY })); });
    expect(container.textContent).toBe("one-line");
    expect(getSidebarRowLayout()).toBe("one-line");
    localStorage.removeItem(SIDEBAR_ROW_LAYOUT_STORAGE_KEY);
    await act(async () => { window.dispatchEvent(new StorageEvent("storage", { key: null })); });
    expect(container.textContent).toBe("two-line");
    await act(async () => root.unmount());
  });
});
