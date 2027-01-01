import { afterEach, expect, it, vi } from "vitest";
import { UnsavedInput, type Unsaved } from "./unsavedInput.ts";

afterEach(() => { vi.useRealTimers(); });

it("takes what the person typed for stored only after a write of their own", async () => {
  vi.useFakeTimers();
  let now: Unsaved = "no";
  const input = new UnsavedInput((unsaved) => { now = unsaved; });
  const write = async (ok: boolean) => { input.write("doc", Promise.resolve({ ok })); await vi.advanceTimersByTimeAsync(1); return now; };
  input.input(false);
  expect(now).toBe("maybe");
  input.input(true);
  input.callStarts();
  expect(await write(true), "a write for the agent's call").toBe("yes");
  input.callEnds();
  expect(await write(true), "right after the call").toBe("yes");
  await vi.advanceTimersByTimeAsync(5_000);
  expect(await write(false)).toBe("yes");
  expect(await write(true)).toBe("no");
});
