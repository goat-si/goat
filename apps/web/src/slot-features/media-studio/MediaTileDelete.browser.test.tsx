// Deleting a picture from its tile, with real keys: the question opens on Cancel, so Enter twice or a held Enter deletes nothing.
import { act, createElement } from "react";
import { createRoot } from "react-dom/client";
import { expect, it, vi } from "vitest";
import { userEvent } from "vitest/browser";
import type { MediaLibraryItem } from "@goat2/client";
import type { MediaGalleryActions } from "./MediaGallery.tsx";
import { TileActions } from "./MediaStudioOnDemand.tsx";

(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;

it("Enter twice or held on Delete deletes nothing; the question itself still deletes", async () => {
  const onDelete = vi.fn();
  const container = document.body.appendChild(document.createElement("div"));
  const root = createRoot(container);
  const item = { id: "m1", kind: "image", saved: false } as unknown as MediaLibraryItem;
  act(() => root.render(createElement(TileActions, { item, actions: { onDelete } as unknown as MediaGalleryActions, hostedTooLarge: false })));
  const focused = () => document.activeElement?.getAttribute("data-media-action");
  const keys = (text: string) => act(async () => { await userEvent.keyboard(text); });
  try {
    container.querySelector<HTMLElement>("[data-media-action=delete]")!.focus();
    await keys("{Enter}");
    expect(container.textContent).toContain("Delete?");
    await keys("{Enter}");
    expect(onDelete).not.toHaveBeenCalled();
    expect(focused(), "Cancel gives the focus back").toBe("delete");
    await keys("{Enter>6/}");
    expect(onDelete, "a held Enter").not.toHaveBeenCalled();
    if (focused() === "delete") await keys("{Enter}");
    expect(focused()).toBe("delete-cancel");
    await keys("{Shift>}{Tab}{/Shift}");
    expect(focused()).toBe("delete-confirm");
    await keys("{Enter}");
    expect(onDelete).toHaveBeenCalledExactlyOnceWith(item);
  } finally {
    act(() => root.unmount());
    container.remove();
  }
});
