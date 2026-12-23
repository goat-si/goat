// @vitest-environment jsdom
import { act } from "react";
import { createRoot } from "react-dom/client";
import { describe, expect, it, vi } from "vitest";
import type { ThreadCard } from "../host/wire.ts";
import { SplitThreadDialog } from "./SplitThreadDialog.tsx";

(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;

describe("SplitThreadDialog", () => {
  it("sorts available threads, filters them and selects the keyed thread", () => {
    const card = (title: string, updatedAt: string, archivedAt: string | null = null) => ({ title, updatedAt, archivedAt }) as ThreadCard;
    const cards = { current: card("Current", "2026-12-04"), old: card("Old thread", "2026-12-01"), recent: card("Recent thread", "2026-12-03"), archived: card("Archived", "2026-12-05", "2026-12-05") };
    const onSelect = vi.fn(), onClose = vi.fn();
    const host = document.createElement("div"); document.body.append(host);
    const root = createRoot(host);
    act(() => root.render(<SplitThreadDialog cards={cards} currentThreadId="current" onClose={onClose} onSelect={onSelect} />));
    expect(Array.from(host.querySelectorAll("button.goat2-menu-item")).map((b) => b.textContent)).toEqual(["Recent thread", "Old thread"]);
    expect(host.querySelector("button.goat2-modal-close")?.getAttribute("aria-label")).toBeTruthy();
    const input = host.querySelector("input")!;
    act(() => { const setter = Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, "value")!.set!; setter.call(input, "old"); input.dispatchEvent(new Event("input", { bubbles: true })); });
    expect(host.textContent).not.toContain("Recent thread");
    act(() => host.querySelector<HTMLButtonElement>("button.goat2-menu-item")!.click());
    expect(onSelect).toHaveBeenCalledWith("old");
    act(() => input.dispatchEvent(new KeyboardEvent("keydown", { key: "Escape", bubbles: true })));
    expect(onClose).toHaveBeenCalledOnce();
    act(() => root.unmount()); host.remove();
  });
  it("moves the highlight with the arrows while focus stays in the search, and opens with Enter", () => {
    const card = (title: string, updatedAt: string) => ({ title, updatedAt, archivedAt: null }) as ThreadCard;
    const cards = { one: card("One", "2026-12-03"), two: card("Two", "2026-12-02"), three: card("Three", "2026-12-01") };
    const onSelect = vi.fn();
    const host = document.createElement("div"); document.body.append(host);
    const opener = document.createElement("button"); document.body.append(opener); opener.focus();
    const root = createRoot(host);
    act(() => root.render(<SplitThreadDialog cards={cards} currentThreadId={null} onClose={vi.fn()} onSelect={onSelect} />));
    const input = host.querySelector("input")!;
    const press = (key: string, init: KeyboardEventInit = {}) => act(() => { input.dispatchEvent(new KeyboardEvent("keydown", { key, bubbles: true, cancelable: true, ...init })); });
    const active = () => document.getElementById(input.getAttribute("aria-activedescendant")!)?.textContent;
    expect(active()).toBe("One");
    press("ArrowUp"); expect(active()).toBe("Three");
    press("ArrowDown"); press("ArrowDown"); expect(active()).toBe("Two");
    expect(host.querySelectorAll('[role="option"][aria-selected="true"]')).toHaveLength(1);
    expect(document.activeElement).toBe(input);
    press("Enter", { isComposing: true }); expect(onSelect).not.toHaveBeenCalled();
    press("Enter"); expect(onSelect).toHaveBeenCalledExactlyOnceWith("two");
    act(() => root.unmount());
    expect(document.activeElement).toBe(opener);
    host.remove(); opener.remove();
  });
});
