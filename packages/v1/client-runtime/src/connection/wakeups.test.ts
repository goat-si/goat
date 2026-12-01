import { describe, expect, it } from "@effect/vitest";
import {
  QUIET_RESUME_MS,
  resetsRetryBackoff,
  shouldProbeActiveSocket,
  shouldResubscribeAfterWakeup,
} from "./wakeups.ts";

describe("connection wakeups", () => {
  it("exports QUIET_RESUME_MS = 5_000", () => {
    expect(QUIET_RESUME_MS).toBe(5_000);
  });

  it("never triggers full shell resubscribe on application-active-probe", () => {
    expect(shouldResubscribeAfterWakeup("application-active-probe")).toBe(false);
    expect(shouldResubscribeAfterWakeup("network-changed")).toBe(false);
    expect(shouldResubscribeAfterWakeup("suspend")).toBe(false);
    expect(shouldResubscribeAfterWakeup("credentials-changed")).toBe(false);
  });

  it("enforces active-only probing on foreground and network wakeups", () => {
    expect(shouldProbeActiveSocket("application-active-probe", true)).toBe(true);
    expect(shouldProbeActiveSocket("application-active-long", true)).toBe(true);
    expect(shouldProbeActiveSocket("network-changed", true)).toBe(true);
    expect(shouldProbeActiveSocket("suspend", true)).toBe(false);
    expect(shouldProbeActiveSocket("application-active-probe", false)).toBe(false);
    expect(shouldProbeActiveSocket("application-active-long", false)).toBe(false);
    expect(shouldProbeActiveSocket("network-changed", false)).toBe(false);
  });

  it("resets retry backoff on foreground and network wakeups only", () => {
    expect(resetsRetryBackoff("application-active-probe")).toBe(true);
    expect(resetsRetryBackoff("application-active-long")).toBe(true);
    expect(resetsRetryBackoff("network-changed")).toBe(true);
    expect(resetsRetryBackoff("suspend")).toBe(false);
    expect(resetsRetryBackoff("credentials-changed")).toBe(false);
  });
});
