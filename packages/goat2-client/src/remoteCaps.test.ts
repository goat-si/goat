import { REMOTE_THREAD_OPS, remoteThreadOp, type RemoteHostCapability } from "@goat2/contracts-rs";
import { describe, expect, it } from "vitest";
import {
  REMOTE_HOST_CAPABILITY_FLAGS,
  extractRemoteHostCapabilities,
  type RemoteHostCapabilities,
} from "./remoteCaps.ts";

// The host_status variant of the generated HostFrame union, read from the contract source: the remote* boolean fields
// it declares are the flags the host can send.
async function contractRemoteFlags(): Promise<string[]> {
  // This package builds without Node or DOM types; the test runs under Node (vitest.config.ts environment "node").
  const fs = (await import("node:fs" as string)) as { readFileSync(path: object, encoding: "utf8"): string };
  const { URL } = globalThis as unknown as { URL: new (input: string, base: string) => object };
  const url = new URL("../../contracts-rs/src/generated/HostFrame.ts", (import.meta as unknown as { url: string }).url);
  const source = fs.readFileSync(url, "utf8");
  const start = source.indexOf('{ "type": "host_status"');
  expect(start).toBeGreaterThan(-1);
  const end = source.indexOf('| { "type": ', start + 1);
  const variant = source.slice(start, end === -1 ? undefined : end);
  return [...variant.matchAll(/^(remote[A-Za-z0-9]*)\?: boolean,/gm)].map((match) => match[1]!);
}

describe("extractRemoteHostCapabilities", () => {
  it("maps every remote* boolean flag host_status declares, and nothing else", async () => {
    const declared = await contractRemoteFlags();
    expect(declared.length).toBeGreaterThan(20);
    expect([...REMOTE_HOST_CAPABILITY_FLAGS].sort()).toEqual([...declared].sort());
    expect(Object.keys(extractRemoteHostCapabilities(null)).sort()).toEqual([...declared].sort());
  });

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
