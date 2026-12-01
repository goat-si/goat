import { describe, expect, it } from "@effect/vitest";
import { QUIET_RESUME_MS as RUNTIME_QUIET_RESUME_MS } from "@goat/client-runtime/connection";

import {
  MOBILE_LONG_BACKGROUND_AFTER_MS,
  QUIET_RESUME_MS,
  mobileApplicationActiveWakeup,
  selectActiveSocketsToProbe,
} from "./app-state-wakeups";

describe("mobileApplicationActiveWakeup", () => {
  it("re-exports QUIET_RESUME_MS = 5_000 from @goat/client-runtime/connection", () => {
    expect(QUIET_RESUME_MS).toBe(5_000);
    expect(QUIET_RESUME_MS).toBe(RUNTIME_QUIET_RESUME_MS);
    expect(MOBILE_LONG_BACKGROUND_AFTER_MS).toBe(10_000);
  });

  it.each([
    ["inactive without background", null, 5_000, null],
    ["background just under 10 s", 0, 9_999, "application-active-probe"],
    ["background of 10 s (fast 3s probe on active <= 2 sockets)", 0, 10_000, "application-active-long"],
    ["background of 10 minutes", 0, 600_000, "application-active-long"],
  ] as const)("%s", (_case, backgroundedAtMs, activeAtMs, expected) => {
    expect(mobileApplicationActiveWakeup(backgroundedAtMs, activeAtMs)).toBe(expected);
  });
});

describe("foreground handoff wakeups", () => {
  it("downgrades long resume to application-active-probe during foreground handoff", () => {
    expect(mobileApplicationActiveWakeup(20_000, 120_000, true)).toBe("application-active-probe");
    expect(mobileApplicationActiveWakeup(20_000, 120_000, false)).toBe("application-active-long");
  });
});

describe("selectActiveSocketsToProbe", () => {
  it("probes only active sockets capped at <= 2 even with 30 environments", () => {
    const thirtyHosts = Array.from({ length: 30 }, (_, idx) => `env-${idx + 1}`);
    expect(selectActiveSocketsToProbe(thirtyHosts)).toEqual(["env-1", "env-2"]);
    expect(selectActiveSocketsToProbe(["home", "home", "direct-1", "direct-2"])).toEqual([
      "home",
      "direct-1",
    ]);
    expect(selectActiveSocketsToProbe(["home"])).toEqual(["home"]);
    expect(selectActiveSocketsToProbe([])).toEqual([]);
  });
});
