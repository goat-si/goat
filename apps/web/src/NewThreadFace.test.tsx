// @vitest-environment jsdom
// The new thread's face is the main bot the rail shows: GOAT's head by default, else the shape and colour the person chose.
import { act } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, expect, it, vi } from "vitest";
import { HostClient } from "./host/client.ts";
import { demoWorld } from "./host/demoWorld.ts";
import { FakeHost } from "./host/fakeHost.ts";
import { HostProvider } from "./host/HostProvider.tsx";
import { memoryStorage } from "./host/outbox.ts";
import { NewThreadFace } from "./NewThreadFace.tsx";

(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;
if (typeof globalThis.ResizeObserver === "undefined") {
  globalThis.ResizeObserver = class { observe() {} unobserve() {} disconnect() {} } as unknown as typeof ResizeObserver;
}
if (typeof window.matchMedia !== "function") {
  window.matchMedia = () => ({ matches: false, media: "", onchange: null, addListener() {}, removeListener() {}, addEventListener() {}, removeEventListener() {}, dispatchEvent: () => false }) as MediaQueryList;
}

const cleanups: Array<() => void> = [];
afterEach(() => { for (const cleanup of cleanups.splice(0)) cleanup(); });

async function mount(face: { shape: string; color: string; goat: boolean }) {
  const world = demoWorld();
  world.bots.find((bot) => bot.role === "main")!.face = face as never;
  const host = new FakeHost(world);
  const client = new HostClient(host, { outbox: memoryStorage(), cache: null, demo: null });
  const container = document.createElement("div");
  document.body.append(container);
  const root = createRoot(container);
  await act(async () => root.render(<HostProvider value={{ client, now: () => new Date(), desktop: true, build: null }}><NewThreadFace /></HostProvider>));
  cleanups.push(() => { act(() => root.unmount()); client.close(); host.close(); container.remove(); });
  await vi.waitFor(() => { if (!container.querySelector("[data-bot-face]")) throw new Error("no face yet"); });
  return container;
}

it("draws GOAT for an untouched main bot", async () => {
  const container = await mount({ shape: "goat", color: "zinc", goat: true });
  expect(container.querySelectorAll("[data-bot-face]")).toHaveLength(1);
  expect(container.querySelector('[data-face-contour="unified"]')).not.toBeNull();
});

it("draws the shape the person gave the main bot", async () => {
  const container = await mount({ shape: "cloud", color: "clay", goat: false });
  expect(container.querySelectorAll("[data-bot-face]")).toHaveLength(1);
  expect(container.querySelector('[data-face-contour="unified"]')).toBeNull();
});
