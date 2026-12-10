// @vitest-environment jsdom
import { afterEach, expect, it, vi } from "vitest";
import { generateImageViaApi } from "./api.ts";

afterEach(() => {
  delete window.goat2Host;
  vi.restoreAllMocks();
});

it("forwards cancellation to the generation fetch", async () => {
  window.goat2Host = { wsUrl: "ws://127.0.0.1:41234/ws", token: "test" };
  const controller = new AbortController();
  const fetchMock = vi.spyOn(globalThis, "fetch").mockImplementation((_url, init) =>
    new Promise((_resolve, reject) => {
      init?.signal?.addEventListener("abort", () => reject(new DOMException("Aborted", "AbortError")));
    }),
  );
  const pending = generateImageViaApi("thr_1", { prompt: "test" }, controller.signal);
  expect(fetchMock.mock.calls[0]?.[1]?.signal).toBe(controller.signal);
  controller.abort();
  await expect(pending).rejects.toMatchObject({ name: "AbortError" });
});
