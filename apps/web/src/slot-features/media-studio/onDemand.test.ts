import { expect, it, vi } from "vitest";
import { onDemand } from "./onDemand.ts";

it("fetches once, tells its listeners, and fetches again only after a failure", async () => {
  const fetchChunk = vi.fn<() => Promise<string>>().mockRejectedValueOnce(new Error("offline")).mockResolvedValue("chunk");
  const chunk = onDemand(fetchChunk);
  const listener = vi.fn();
  const stop = chunk.subscribe(listener);
  const first = chunk.load();
  expect(chunk.load()).toBe(first);
  await expect(first).rejects.toThrow("offline");
  expect(chunk.read()).toEqual({ value: null, failed: true });
  await expect(chunk.load()).resolves.toBe("chunk");
  expect(chunk.read()).toEqual({ value: "chunk", failed: false });
  expect(listener).toHaveBeenCalledTimes(2);
  stop();
  await chunk.load();
  expect(fetchChunk).toHaveBeenCalledTimes(2);
});
