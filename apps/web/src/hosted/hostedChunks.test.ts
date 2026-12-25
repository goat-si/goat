import { readFileSync } from "node:fs";
import { KEY_LENGTH } from "@goat2/pen-protocol/client/crypto";
import { describe, expect, it, vi } from "vitest";
import { HOSTED_KEY_LENGTH } from "./hostedAuth.ts";
import { importWithRetry } from "./hostedChunks.ts";

describe("hosted chunks", () => {
  it("tries a chunk again after a dropped request, then gives up with the last error", async () => {
    const flaky = vi.fn<() => Promise<string>>().mockRejectedValueOnce(new Error("dropped")).mockResolvedValue("module");
    await expect(importWithRetry(flaky, [0, 0])).resolves.toBe("module");
    expect(flaky).toHaveBeenCalledTimes(2);
    const gone = vi.fn<() => Promise<string>>().mockRejectedValue(new Error("gone"));
    await expect(importWithRetry(gone, [0, 0])).rejects.toThrow("gone");
    expect(gone).toHaveBeenCalledTimes(3);
  });

  it("checks host keys against the protocol's key length without loading its crypto", () => {
    expect(HOSTED_KEY_LENGTH).toBe(KEY_LENGTH);
    const source = readFileSync(new URL("./hostedAuth.ts", import.meta.url), "utf8");
    expect(source).not.toMatch(/^import (?!type )[^;]*client\/crypto"/mu);
  });
});
