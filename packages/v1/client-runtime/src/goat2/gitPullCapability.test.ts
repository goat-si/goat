import { describe, expect, it } from "@effect/vitest";
import { clearGitPullCapability, getGitPullCapability, registerGitPullCapability, setGitPullCapability, subscribeGitPullCapability } from "./gitPullCapability.ts";

describe("Git pull capability", () => {
  it("fails closed and clears only the connection that owns the current value", () => {
    const old = {}, current = {};
    let changes = 0;
    const stop = subscribeGitPullCapability(() => { changes++; });
    expect(getGitPullCapability("host-a")).toBe(false);
    registerGitPullCapability("host-a", old);
    setGitPullCapability("host-a", old, true);
    expect(getGitPullCapability("host-a")).toBe(true);
    registerGitPullCapability("host-a", current);
    setGitPullCapability("host-a", old, true);
    clearGitPullCapability("host-a", old);
    expect(getGitPullCapability("host-a")).toBe(false);
    setGitPullCapability("host-a", current, true);
    clearGitPullCapability("host-a", current);
    expect(getGitPullCapability("host-a")).toBe(false);
    expect(changes).toBe(5);
    stop();
  });
});
