import { EnvironmentId, type ExecutionEnvironmentCapabilities } from "@goat2/contracts";
import { describe, expect, it } from "vite-plus/test";

import { isMemoryReachable, memoryPaletteAvailable } from "./memoryReachability.logic";

const v1Memory = { memory: { protocolVersion: 1 } } as ExecutionEnvironmentCapabilities;
const noMemory = {} as ExecutionEnvironmentCapabilities;
const v1Env = EnvironmentId.make("v1-host");
const goat2Env = EnvironmentId.make("goat2-host");

describe("isMemoryReachable", () => {
  it("opens Memory on a v1 host that speaks memory protocol 1", () => {
    expect(
      isMemoryReachable({ capabilities: v1Memory, isGoat2Pen: false, phoneCapabilities: [] }),
    ).toBe(true);
  });

  it("opens Memory on a GOAT 2 host that advertises host_memory", () => {
    expect(
      isMemoryReachable({
        capabilities: noMemory,
        isGoat2Pen: true,
        phoneCapabilities: ["usage_ledger", "host_memory"],
      }),
    ).toBe(true);
  });

  it("hides Memory on a GOAT 2 host without host_memory", () => {
    expect(
      isMemoryReachable({
        capabilities: noMemory,
        isGoat2Pen: true,
        phoneCapabilities: ["usage_ledger"],
      }),
    ).toBe(false);
  });

  it("hides Memory when neither applies, including host_memory on a non-GOAT 2 route", () => {
    expect(isMemoryReachable({ capabilities: noMemory, isGoat2Pen: false, phoneCapabilities: [] })).toBe(false);
    expect(isMemoryReachable({ capabilities: null, isGoat2Pen: false, phoneCapabilities: [] })).toBe(false);
    expect(
      isMemoryReachable({ capabilities: noMemory, isGoat2Pen: false, phoneCapabilities: ["host_memory"] }),
    ).toBe(false);
  });
});

describe("memoryPaletteAvailable", () => {
  const configs = new Map([
    [v1Env, { environment: { capabilities: v1Memory } }],
    [goat2Env, { environment: { capabilities: noMemory } }],
  ]);

  it("offers Memory for the active GOAT 2 environment when it serves host memory", () => {
    expect(
      memoryPaletteAvailable({
        activeEnvironmentId: goat2Env,
        configs,
        goat2HostMemoryIds: new Set([goat2Env]),
      }),
    ).toBe(true);
    expect(
      memoryPaletteAvailable({ activeEnvironmentId: goat2Env, configs, goat2HostMemoryIds: new Set() }),
    ).toBe(false);
  });

  it("keeps the v1 check for the active environment", () => {
    expect(
      memoryPaletteAvailable({ activeEnvironmentId: v1Env, configs, goat2HostMemoryIds: new Set() }),
    ).toBe(true);
  });

  it("offers Memory without an active thread when any environment can open it", () => {
    const goat2Only = new Map([[goat2Env, { environment: { capabilities: noMemory } }]]);
    expect(
      memoryPaletteAvailable({
        activeEnvironmentId: null,
        configs: goat2Only,
        goat2HostMemoryIds: new Set([goat2Env]),
      }),
    ).toBe(true);
    expect(
      memoryPaletteAvailable({ activeEnvironmentId: null, configs: goat2Only, goat2HostMemoryIds: new Set() }),
    ).toBe(false);
    expect(
      memoryPaletteAvailable({ activeEnvironmentId: null, configs, goat2HostMemoryIds: new Set() }),
    ).toBe(true);
  });
});
