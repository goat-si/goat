import { describe, expect, it, vi } from "vitest";
import { observeFreshIdentity, readFreshIdentityObserved, watchFreshIdentityObserved } from "./freshIdentitySignal.ts";

describe("fresh identity observation", () => {
  it("retains an observed unconfirmed identity through unavailable states, isolates clients, and clears on confirmed identity", () => {
    const client = {}, other = {};
    const changed = vi.fn();
    const stop = watchFreshIdentityObserved(client, changed);
    observeFreshIdentity(client, true);
    observeFreshIdentity(client, null);
    expect(readFreshIdentityObserved(client)).toBe(true);
    expect(readFreshIdentityObserved(other)).toBe(false);
    expect(changed).toHaveBeenCalledTimes(1);
    observeFreshIdentity(client, false);
    expect(readFreshIdentityObserved(client)).toBe(false);
    expect(changed).toHaveBeenCalledTimes(2);
    stop();
  });
});
