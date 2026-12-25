// @vitest-environment jsdom
// The running-job card is a chunk of its own: when it does not load, the gallery says so once and waits for the person.
import { act } from "react";
import { createRoot } from "react-dom/client";
import { expect, it, vi } from "vitest";
import type { MediaPendingJob } from "@goat2/client";

const chunk = vi.hoisted(() => ({ fetches: 0 }));
vi.mock("./onDemand.ts", async (original) => {
  const actual = await original<typeof import("./onDemand.ts")>();
  return {
    ...actual,
    onDemand: <T,>(fetchChunk: () => Promise<T>) =>
      actual.onDemand(() => {
        if (!String(fetchChunk).includes("MediaPendingTile")) return fetchChunk();
        chunk.fetches += 1;
        // A bound, so that a loop fails this test and does not hang it.
        return chunk.fetches > 20 ? new Promise<T>(() => {}) : Promise.reject(new Error("offline"));
      }),
  };
});
import { MediaGallery, preloadMediaPendingTile, type MediaGalleryActions } from "./MediaGallery.tsx";

(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;
vi.stubGlobal("ResizeObserver", class { observe() {} unobserve() {} disconnect() {} });
vi.stubGlobal("IntersectionObserver", class { observe() {} unobserve() {} disconnect() {} });

it("asks for the card once, and again only when the person points at the stage", async () => {
  const host = document.body.appendChild(document.createElement("div"));
  const root = createRoot(host);
  const job = { id: "job-1", status: "running", aspectRatio: "1:1", prompt: "a cat" } as unknown as MediaPendingJob;
  const settle = async () => { for (let i = 0; i < 30; i += 1) await act(async () => { await Promise.resolve(); }); };
  const draw = () => act(async () => root.render(<MediaGallery items={[]} pending={[job]} actions={{} as MediaGalleryActions} picking={false} newestId={null} onReachEnd={() => undefined} />));
  await draw();
  await settle();
  expect(chunk.fetches).toBe(1);
  expect(host.querySelector("[data-media-pending-placeholder]")).not.toBeNull();
  await draw();
  await settle();
  expect(chunk.fetches).toBe(1);
  await act(async () => preloadMediaPendingTile());
  await settle();
  expect(chunk.fetches).toBe(2);
  await act(async () => root.unmount());
  host.remove();
});
