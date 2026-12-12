// The capability gate: whether the connected host offers what a feature requires. A feature that requires nothing is
// ready before the host has said anything, so it never waits on the host's first status.
import type { FeatureRequirements } from "./manifest.ts";

/** What the host advertised: its capability flags that are on, and its contracts version (0 when it names none). */
export interface HostHello {
  readonly capabilities: ReadonlySet<string>;
  readonly contractsVersion: number;
}

export type FeatureGate =
  /** The feature requires something and the host has not advertised yet. */
  | { readonly status: "unknown" }
  | { readonly status: "ready" }
  | {
      readonly status: "host-too-old";
      readonly missingCapabilities: readonly string[];
      readonly contractsMin: number;
      readonly hostContractsVersion: number;
    };

export function gateFeature(requires: FeatureRequirements, hello: HostHello | null): FeatureGate {
  if (requires.hostCapabilities.length === 0 && requires.contractsMin <= 0) return { status: "ready" };
  if (hello === null) return { status: "unknown" };
  const missingCapabilities = requires.hostCapabilities.filter((capability) => !hello.capabilities.has(capability));
  if (missingCapabilities.length === 0 && hello.contractsVersion >= requires.contractsMin) return { status: "ready" };
  return { status: "host-too-old", missingCapabilities, contractsMin: requires.contractsMin, hostContractsVersion: hello.contractsVersion };
}
