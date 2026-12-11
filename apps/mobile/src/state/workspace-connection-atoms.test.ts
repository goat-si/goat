import { describe, expect, it } from "@effect/vitest";
import {
  PrimaryConnectionTarget,
  type EnvironmentPresentation,
  type NetworkStatus,
} from "@goat2/client-runtime/connection";
import type { EnvironmentCatalogState } from "@goat2/client-runtime/state/connections";
import type { EnvironmentShellSummary } from "@goat2/client-runtime/state/shell";
import { EnvironmentId, type ServerConfig } from "@goat2/contracts";
import * as Option from "effect/Option";
import { Atom, AtomRegistry } from "effect/reactivity";

import { createWorkspaceConnectionAtoms } from "./workspace-connection-atoms";
import { projectWorkspaceEnvironment, projectWorkspaceState } from "./workspaceModel";

const ID = EnvironmentId.make("environment-1");
function presentation(): EnvironmentPresentation {
  return {
    entry: {
      target: new PrimaryConnectionTarget({
        environmentId: ID,
        label: "Mac",
        httpBaseUrl: "https://example.test",
        wsBaseUrl: "wss://example.test",
      }),
      enabled: true,
      profile: Option.none(),
    },
    connection: { phase: "connected", error: null, traceId: null },
    serverConfig: null,
    refusedRouteIds: [],
  };
}
function harness() {
  const source = Atom.make<EnvironmentPresentation | null>(presentation());
  const catalog = Atom.make<EnvironmentCatalogState>({
    isReady: true,
    entries: new Map([[ID, presentation().entry]]),
  });
  const network = Atom.make<NetworkStatus>("online");
  const atoms = createWorkspaceConnectionAtoms({
    catalogValueAtom: catalog,
    networkStatusValueAtom: network,
    presentationAtom: () => source,
  });
  const registry = AtomRegistry.make();
  return { source, catalog, network, registry, ...atoms };
}

describe("workspace connection subscriptions", () => {
  it("keeps connection consumers stable across shell and provider updates", () => {
    const h = harness();
    const shell = Atom.make<EnvironmentShellSummary>({
      hasSnapshot: true,
      hasSynchronizingShell: false,
      hasCachedShell: false,
      hasLiveShell: true,
      firstError: null,
    });
    const broadState = Atom.make((get) =>
      projectWorkspaceState({
        isReady: get(h.catalog).isReady,
        networkStatus: get(h.network),
        environments: [projectWorkspaceEnvironment(ID, get(h.source)!)],
        shellSummary: get(shell),
        hasSyncingConnectedEnvironment: false,
      }),
    );
    const initial = h.registry.get(h.stateAtom);
    const initialEnvironments = h.registry.get(h.environmentsAtom);
    let broadChanges = 0;
    let connectionChanges = 0;
    const stopBroad = h.registry.subscribe(broadState, () => broadChanges++);
    const stopNarrow = h.registry.subscribe(h.stateAtom, () => connectionChanges++);
    try {
      for (let index = 0; index < 20; index++) {
        h.registry.set(shell, {
          ...h.registry.get(shell),
          hasSynchronizingShell: index % 2 === 0,
        });
        h.registry.get(broadState);
        h.registry.get(h.stateAtom);
      }
      expect(broadChanges).toBe(20);
      expect(connectionChanges).toBe(0);
      for (let index = 0; index < 4; index++) {
        const config = { cwd: `/workspace-${index}` } as ServerConfig;
        h.registry.set(h.source, { ...presentation(), serverConfig: config });
        expect(h.registry.get(h.source)?.serverConfig).toBe(config);
        expect(h.registry.get(h.stateAtom)).toBe(initial);
        expect(h.registry.get(h.environmentsAtom)).toBe(initialEnvironments);
      }
      expect(connectionChanges).toBe(0);
    } finally {
      stopBroad();
      stopNarrow();
      h.registry.dispose();
    }
  });

  it("binds connection status strictly to Socket #1 (Home/Hub) + focused/pinned machines across 30 hosts", () => {
    const registry = AtomRegistry.make();
    const network = Atom.make<NetworkStatus>("online");
    const ids = Array.from({ length: 30 }, (_, index) => EnvironmentId.make(`host-${index}`));
    const sources = new Map<EnvironmentId, Atom.Writable<EnvironmentPresentation | null>>();
    const entries = new Map(
      ids.map((id, index) => {
        const entry = {
          target: new PrimaryConnectionTarget({
            environmentId: id,
            label: `Host ${index}`,
            httpBaseUrl: `https://host-${index}.example.test`,
            wsBaseUrl: `wss://host-${index}.example.test`,
          }),
          enabled: true,
          profile: Option.none(),
        };
        sources.set(
          id,
          Atom.make<EnvironmentPresentation | null>({
            entry,
            // Host 0 (Home/Hub) and Host 1 (focused) are connected; 28 sleeping hosts are reconnecting/error!
            connection:
              index < 2
                ? { phase: "connected", error: null, traceId: null }
                : {
                    phase: index % 2 === 0 ? "reconnecting" : "error",
                    error: `Host ${index} sleeping`,
                    traceId: null,
                  },
            serverConfig: null,
            refusedRouteIds: [],
          }),
        );
        return [id, entry] as const;
      }),
    );

    const catalog = Atom.make<EnvironmentCatalogState>({ isReady: true, entries });
    const primaryIds = Atom.make<ReadonlyArray<EnvironmentId>>([ids[0]!, ids[1]!]);
    const atoms = createWorkspaceConnectionAtoms({
      catalogValueAtom: catalog,
      networkStatusValueAtom: network,
      presentationAtom: (id) => sources.get(id)!,
      primaryEnvironmentIdsAtom: primaryIds,
    });

    try {
      const state = registry.get(atoms.stateAtom);
      expect(state.hasConnections).toBe(true);
      expect(state.hasReadyEnvironment).toBe(true);
      expect(state.hasConnectingEnvironment).toBe(false);
      expect(state.connectingEnvironments).toEqual([]);
      expect(state.connectionState).toBe("connected");
      expect(state.connectionError).toBeNull();

      // When focused Host 1 degrades while Home Host 0 also reconnects, primary state reflects it.
      for (const primaryId of [ids[0]!, ids[1]!]) {
        const current = registry.get(sources.get(primaryId)!)!;
        registry.set(sources.get(primaryId)!, {
          ...current,
          connection: { phase: "reconnecting", error: "Hub unreachable", traceId: null },
        });
      }
      const degraded = registry.get(atoms.stateAtom);
      expect(degraded.hasReadyEnvironment).toBe(false);
      expect(degraded.hasConnectingEnvironment).toBe(true);
      expect(degraded.connectingEnvironments).toHaveLength(2);
    } finally {
      registry.dispose();
    }
  });
});
