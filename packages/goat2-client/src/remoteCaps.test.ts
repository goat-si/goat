import { describe, expect, it } from "vitest";
import {
  REMOTE_HOST_CAPABILITY_FLAGS,
  extractRemoteHostCapabilities,
} from "./remoteCaps.ts";

describe("extractRemoteHostCapabilities", () => {
  it("reads each flag on its own, and only a literal true", () => {
    for (const flag of REMOTE_HOST_CAPABILITY_FLAGS) {
      const caps = extractRemoteHostCapabilities({ [flag]: true });
      expect(Object.entries(caps).filter(([, on]) => on).map(([name]) => name)).toEqual([flag]);
      expect(extractRemoteHostCapabilities({ [flag]: false })[flag]).toBe(false);
      expect(extractRemoteHostCapabilities({ [flag]: "true" })[flag]).toBe(false);
      expect(extractRemoteHostCapabilities({ [flag]: 1 })[flag]).toBe(false);
    }
  });

  it("reads a missing status or an older host's status as no forwarding", () => {
    for (const status of [null, undefined, {}]) {
      expect(Object.values(extractRemoteHostCapabilities(status)).every((on) => on === false)).toBe(true);
    }
  });
});
