// @vitest-environment jsdom
import { act } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, expect, it, vi } from "vitest";
import type { HostClient } from "../host/client.ts";
import { FinalScreenshotCard } from "./FinalScreenshotCard.tsx";

const cleanups: (() => void)[] = [];
afterEach(() => {
  for (const cleanup of cleanups.splice(0)) cleanup();
  vi.unstubAllGlobals();
  vi.useRealTimers();
});

it("shows the picture the host kept for the finished run until it is closed", async () => {
  vi.useFakeTimers();
  URL.createObjectURL = () => "blob:final";
  URL.revokeObjectURL = vi.fn();
  const fetched: string[] = [];
  vi.stubGlobal("fetch", async (url: string) => {
    fetched.push(url);
    return new Response(new Blob(["png"], { type: "image/png" }), { headers: { "Content-Type": "image/png" } });
  });
  let activeRunId: string | null = "run-1";
  let cursor: (event: unknown) => void = () => {};
  let changed = () => {};
  const client = {
    getSnapshot: () => ({ state: { cards: { "t/1": { activeRunId } } } }),
    subscribe: (listener: () => void) => ((changed = listener), () => {}),
    subscribeAgentCursor: (listener: (event: unknown) => void) => ((cursor = listener), () => {}),
  } as unknown as HostClient;
  const host = document.body.appendChild(document.createElement("div"));
  const root = createRoot(host);
  cleanups.push(() => {
    act(() => root.unmount());
    host.remove();
  });
  await act(async () => root.render(<FinalScreenshotCard client={client} threadId="t/1" />));
  expect(host.textContent).toBe("");
  cursor({ threadId: "t/1", snapshot: { phase: "acting", identity: { runId: "run-1", targetId: "desktop-app:window:7" } } });
  activeRunId = null;
  changed();
  await act(async () => vi.advanceTimersByTimeAsync(1_000));
  expect(fetched).toEqual(["/api/threads/t%2F1/computer-use/final-frame"]);
  expect(host.querySelector("img")?.getAttribute("src")).toBe("blob:final");
  await act(async () => host.querySelector("button")!.click());
  expect(host.querySelector("img")).toBeNull();
  expect(URL.revokeObjectURL).toHaveBeenCalledWith("blob:final");
});
