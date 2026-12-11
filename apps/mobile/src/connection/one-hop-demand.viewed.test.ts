import {
  EnvironmentRegistry,
  Goat2PenConnectionTarget,
  getViewedEnvironment,
  setViewedEnvironment,
  type ConnectionCatalogEntry,
} from "@goat2/client-runtime/connection";
import { EnvironmentId } from "@goat2/contracts";
import * as Effect from "effect/Effect";
import * as SubscriptionRef from "effect/SubscriptionRef";
import { afterEach, describe, expect, it, vi } from "vite-plus/test";

// governor-instance loads the secure-store catalog backend.
vi.mock("react-native", () => ({ Platform: { OS: "ios" } }));
vi.mock("expo-secure-store", () => ({
  deleteItemAsync: vi.fn(),
  getItemAsync: vi.fn(),
  setItemAsync: vi.fn(),
}));

import { createMobileSocketGovernor } from "./mobile-socket-governor";
import { syncMobileRegistryDemandEffect, type MobileDemandSyncInput } from "./one-hop-demand-loop";

const env = (index: number) => EnvironmentId.make(`pen-env-${index}`);

function penEntry(index: number): ConnectionCatalogEntry {
  return {
    target: new Goat2PenConnectionTarget({
      environmentId: env(index),
      label: `Machine ${index}`,
      connectionId: `pen:node-${index}`,
      nodeId: `node-${index}`,
      noisePub: "pub",
      relays: ["wss://relay.example"],
      phoneKeyRef: `key-${index}`,
    }),
    enabled: true,
  } as unknown as ConnectionCatalogEntry;
}

function sync(input: MobileDemandSyncInput) {
  return Effect.gen(function* () {
    const entries = yield* SubscriptionRef.make<ReadonlyMap<EnvironmentId, ConnectionCatalogEntry>>(
      new Map([1, 2, 3].map((index) => [env(index), penEntry(index)])),
    );
    const demands: unknown[] = [];
    const registry = {
      entries,
      setActiveDemand: (demand: unknown) => Effect.sync(() => void demands.push(demand)),
    } as unknown as EnvironmentRegistry.EnvironmentRegistry["Service"];
    yield* syncMobileRegistryDemandEffect(input, { governor: createMobileSocketGovernor() }).pipe(
      Effect.provideService(EnvironmentRegistry.EnvironmentRegistry, registry),
    );
    return demands;
  });
}

afterEach(() => setViewedEnvironment(null));

describe("viewed environment follows the resolved demand", () => {
  it("is the focused machine when one is focused", async () => {
    await Effect.runPromise(
      sync({ homeEnvironmentId: env(1), focusedEnvironmentId: env(2), focusedNodeId: "node-2" }),
    );
    expect(getViewedEnvironment()).toBe(env(2));
  });

  it("is the focused machine resolved from its Pen node", async () => {
    await Effect.runPromise(
      sync({ homeEnvironmentId: env(1), focusedEnvironmentId: null, focusedNodeId: "node-3" }),
    );
    expect(getViewedEnvironment()).toBe(env(3));
  });

  it("falls back to home when nothing is focused", async () => {
    setViewedEnvironment(env(2));
    await Effect.runPromise(
      sync({ homeEnvironmentId: env(1), focusedEnvironmentId: null, focusedNodeId: null }),
    );
    expect(getViewedEnvironment()).toBe(env(1));
  });

  it("falls back to home when the focused machine's socket was evicted", async () => {
    await Effect.runPromise(
      sync({
        homeEnvironmentId: env(1),
        focusedEnvironmentId: env(2),
        focusedNodeId: "node-2",
        evictedDirectNodeId: "node-2",
      }),
    );
    expect(getViewedEnvironment()).toBe(env(1));
  });

  it("is cleared when there is neither home nor focus", async () => {
    setViewedEnvironment(env(2));
    await Effect.runPromise(
      sync({ homeEnvironmentId: null, focusedEnvironmentId: null, focusedNodeId: null }),
    );
    expect(getViewedEnvironment()).toBeNull();
  });
});

