// @vitest-environment jsdom
import { act } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, expect, it, vi } from "vitest";
import { PreviewSessionCards, type PreviewCard } from "./PreviewSessionStack.tsx";

(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;
const container = document.createElement("div");
const root = createRoot(container);
afterEach(() => { act(() => root.render(null)); vi.restoreAllMocks(); });

const card: PreviewCard = { id: "app", target: "Notes", thread: "Draft", status: "working", kind: "desktop" };
const props = { cards: [card], stopped: false, onStop: vi.fn(), onTakeOver: vi.fn(), onResume: vi.fn() };

it("shows compact cards, expands, pins a stopped session, and removes it when unpinned", async () => {
  await act(async () => root.render(<PreviewSessionCards {...props} />));
  expect(container.textContent).toContain("Notes");
  expect(container.querySelector('[data-expanded="true"]')).toBeNull();
  await act(async () => container.querySelector<HTMLButtonElement>('[aria-label="Expand"]')?.click());
  expect(container.querySelector('[data-expanded="true"]')).not.toBeNull();
  await act(async () => container.querySelector<HTMLButtonElement>('[aria-label="Pin"]')?.click());
  await act(async () => root.render(<PreviewSessionCards {...props} cards={[]} />));
  expect(container.textContent).toContain("Stopped");
  await act(async () => container.querySelector<HTMLButtonElement>('[aria-label="Unpin"]')?.click());
  expect(container.textContent).toBe("");
});

it("sends stop and takeover separately and offers resume while stopped", async () => {
  await act(async () => root.render(<PreviewSessionCards {...props} />));
  await act(async () => container.querySelector<HTMLButtonElement>('[aria-label="Stop"]')?.click());
  await act(async () => container.querySelector<HTMLButtonElement>('[aria-label="Take over"]')?.click());
  expect(props.onStop).toHaveBeenCalledWith(card);
  expect(props.onTakeOver).toHaveBeenCalledWith(card);
  await act(async () => root.render(<PreviewSessionCards {...props} stopped />));
  await act(async () => container.querySelector<HTMLButtonElement>('[aria-label="Resume"]')?.click());
  expect(props.onResume).toHaveBeenCalled();
});

it("keeps the latest screenshot while control is paused", async () => {
  const picture = { ...card, image: "https://example.test/screen.png" };
  await act(async () => root.render(<PreviewSessionCards {...props} cards={[picture]} stopped />));
  expect(container.querySelector("img")?.getAttribute("src")).toBe(picture.image);
  expect(container.textContent).toContain("Paused, you’re in control");
});

it("makes controls focusable and Escape collapses without invoking actions", async () => {
  const stop = vi.fn(); const take = vi.fn();
  await act(async () => root.render(<PreviewSessionCards {...props} onStop={stop} onTakeOver={take} />));
  const buttons = [...container.querySelectorAll("button")];
  for (const button of buttons) { expect(button.tabIndex).toBe(0); expect(button.className).toContain("focus-visible:outline"); }
  const expand = container.querySelector<HTMLButtonElement>('[aria-label="Expand"]')!;
  expect(expand.getAttribute("aria-expanded")).toBe("false");
  await act(async () => expand.click());
  expect(expand.getAttribute("aria-expanded")).toBe("true");
  vi.spyOn(container.querySelector<HTMLElement>('[data-expanded="true"]')!, "getBoundingClientRect").mockReturnValue({ x: 0, y: 0, left: 0, right: 240, top: 0, bottom: 200, width: 240, height: 200, toJSON: () => ({}) } as DOMRect);
  const emergencyStop = vi.fn((event: KeyboardEvent) => { if (!event.defaultPrevented) stop(); });
  window.addEventListener("keydown", emergencyStop);
  await act(async () => window.dispatchEvent(new KeyboardEvent("keydown", { key: "Escape", bubbles: true, cancelable: true })));
  window.removeEventListener("keydown", emergencyStop);
  expect(stop).not.toHaveBeenCalled();
  expect(expand.getAttribute("aria-expanded")).toBe("false");
  expect(stop).not.toHaveBeenCalled(); expect(take).not.toHaveBeenCalled();
});

it("shows the v1 no-frame state and the last screen-cell image", async () => {
  await act(async () => root.render(<PreviewSessionCards {...props} />));
  expect(container.textContent).toContain("No preview");
  await act(async () => root.render(<PreviewSessionCards {...props} cards={[{ ...card, image: "https://example.test/screen.png" }]} />));
  expect(container.querySelector("img")?.getAttribute("src")).toBe("https://example.test/screen.png");
  expect(container.textContent).not.toContain("No preview");
});

it("does not intercept Escape when an expanded stack is hidden", async () => {
  await act(async () => root.render(<PreviewSessionCards {...props} stackVisible />));
  await act(async () => container.querySelector<HTMLButtonElement>('[aria-label="Expand"]')!.click());
  await act(async () => root.render(<PreviewSessionCards {...props} stackVisible={false} />));
  const event = new KeyboardEvent("keydown", { key: "Escape", bubbles: true, cancelable: true });
  await act(async () => window.dispatchEvent(event));
  expect(event.defaultPrevented).toBe(false);
});
