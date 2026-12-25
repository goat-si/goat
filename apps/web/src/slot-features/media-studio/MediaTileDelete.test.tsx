// @vitest-environment jsdom
// Deleting a picture from its tile: the question opens on Cancel, so Enter twice, or a held Enter, deletes nothing.
import { act, createElement } from "react";
import { createRoot } from "react-dom/client";
import { expect, it, vi } from "vitest";
import type { MediaLibraryItem } from "@goat2/client";
import type { MediaGalleryActions } from "./MediaGallery.tsx";
import { TileActions } from "./MediaStudioOnDemand.tsx";

(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;

it("Enter twice on Delete deletes nothing and comes back to Delete; the question itself still deletes", () => {
  const onDelete = vi.fn();
  const container = document.body.appendChild(document.createElement("div"));
  const root = createRoot(container);
  const item = { id: "m1", kind: "image", saved: false } as unknown as MediaLibraryItem;
  act(() => root.render(createElement(TileActions, { item, actions: { onDelete } as unknown as MediaGalleryActions, hostedTooLarge: false })));
  const focused = () => document.activeElement?.getAttribute("data-media-action");
  /** Enter on the focused button, as the browser does it. */
  const enter = () => act(() => (document.activeElement as HTMLElement).click());
  container.querySelector<HTMLElement>("[data-media-action=delete]")!.focus();
  enter();
  expect(container.textContent).toContain("Delete?");
  expect(focused()).toBe("delete-cancel");
  enter();
  expect(onDelete).not.toHaveBeenCalled();
  expect(focused()).toBe("delete");
  enter();
  act(() => container.querySelector<HTMLElement>("[data-media-action=delete-confirm]")!.click());
  expect(onDelete).toHaveBeenCalledExactlyOnceWith(item);
  act(() => root.unmount());
  container.remove();
});
