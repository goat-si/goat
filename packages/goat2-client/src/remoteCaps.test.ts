import { REMOTE_THREAD_OPS, remoteThreadOp, type RemoteHostCapability } from "@goat2/contracts-rs";
import { describe, expect, it } from "vitest";
import {
  REMOTE_HOST_CAPABILITY_FLAGS,
  extractRemoteHostCapabilities,
  type RemoteHostCapabilities,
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

  it("covers every flag REMOTE_THREAD_OPS gates on, so each forwarded op opens with its own flag", () => {
    // Compile-time: the extraction carries every RemoteHostCapability remoteThreadOp reads.
    const caps: Readonly<Record<RemoteHostCapability, boolean>> & RemoteHostCapabilities = extractRemoteHostCapabilities(null);
    expect(caps).toBeDefined();
    const gated = Object.entries(REMOTE_THREAD_OPS).flatMap(([type, op]) =>
      op.remote === "owner" && "since" in op && op.since !== undefined ? [[type, op.since] as const] : [],
    );
    expect(gated.length).toBeGreaterThan(0);
    for (const [type, since] of gated) {
      expect(remoteThreadOp(type, extractRemoteHostCapabilities(null))?.remote).toBe("unsupported");
      expect(remoteThreadOp(type, extractRemoteHostCapabilities({ [since]: true }))?.remote).toBe("owner");
    }
  });
});
