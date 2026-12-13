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
});
