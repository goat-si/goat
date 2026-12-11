// @vitest-environment jsdom
// P0-02.2 (GOAT 1 #3633): removing a hub also removes every computer this device reaches only through it, with the
// computer's drafts and unsent messages (watchRemovedHubProxyRoutes -> registry removeRoute -> removeLocked ->
// environment-owned-data cleanup). The confirmation has to say so.
import { EnvironmentId } from "@goat2/contracts";
import {
  BearerConnectionTarget,
  HubProxyConnectionProfile,
  HubProxyConnectionTarget,
  RelayConnectionTarget,
  type ConnectionCatalogEntry,
} from "@goat2/client-runtime/connection";
import * as Option from "effect/Option";
import { act, createElement } from "react";
import { createRoot } from "react-dom/client";
import { beforeEach, describe, expect, it, vi } from "vite-plus/test";

const HUB = EnvironmentId.make("hub");
const STUDIO = EnvironmentId.make("studio");
const LAB = EnvironmentId.make("lab");
const LAPTOP = EnvironmentId.make("laptop");

const mocks = vi.hoisted(() => ({
  alert: vi.fn(),
  remove: vi.fn(),
  catalogValueAtom: { label: "catalog-value" },
  entries: new Map<unknown, unknown>(),
  environments: [] as Array<Record<string, unknown>>,
  press: null as null | ((environmentId: unknown) => void),
}));

vi.mock("../components/ui/Dialog", () => ({ alert: mocks.alert }));
vi.mock("@goat2/client/goat-connect", () => ({ isGoatConnectEnabled: () => false }));
vi.mock("../features/cloud/publicConfig", () => ({ hasCloudPublicConfig: () => false }));
vi.mock("@effect/atom-react", () => ({ useAtomValue: () => null }));
vi.mock("@react-navigation/native", () => ({ useNavigation: () => ({ navigate: vi.fn() }) }));
vi.mock("../features/connection/useConnectionController", () => ({
  useConnectionController: () => ({ removeEnvironment: mocks.remove }),
}));
vi.mock("./workspace", () => ({
  useWorkspaceConnectionState: () => ({ connectionState: "ready", connectionError: null }),
  useWorkspaceEnvironments: () => mocks.environments,
}));
vi.mock("./atom-registry", () => ({
  appAtomRegistry: {
    get: (atom: unknown) =>
      atom === mocks.catalogValueAtom ? { isReady: true, entries: mocks.entries } : null,
    set: vi.fn(),
  },
}));
vi.mock("../connection/catalog", () => ({
  environmentCatalog: { catalogValueAtom: mocks.catalogValueAtom },
}));
vi.mock("./presentation", () => ({ environmentPresentations: { presentationAtom: {} } }));
vi.mock("./session", () => ({ environmentSession: { preparedConnectionValueAtom: {} } }));
vi.mock("./server", () => ({ serverEnvironment: { configValueAtom: {} } }));
vi.mock("./remote-environment-projections", () => ({
  createRemoteEnvironmentProjectionAtoms: () => ({
    runtimeStateAtom: () => ({}),
    savedConnectionAtom: () => ({}),
  }),
}));

import { useRemoteConnections } from "./use-remote-environment-registry";

(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;

function throughHub(environmentId: EnvironmentId, label: string): ConnectionCatalogEntry {
  const connectionId = `hub:hub:${environmentId}`;
  return {
    target: new HubProxyConnectionTarget({ environmentId, label, connectionId }),
    profile: Option.some(
      new HubProxyConnectionProfile({
        connectionId,
        environmentId,
        label,
        hubEnvironmentId: HUB,
        hubConnectionId: "primary",
        nodeId: environmentId,
      }),
    ),
    enabled: true,
  };
}

function summary(environmentId: EnvironmentId, environmentLabel: string) {
  return {
    environmentId,
    environmentLabel,
    displayUrl: "",
    isRelayManaged: false,
    isEnabled: true,
    connectionState: "connected",
    connectionError: null,
    connectionErrorTraceId: null,
  };
}

function Probe() {
  mocks.press = useRemoteConnections().onRemoveEnvironmentPress as (environmentId: unknown) => void;
  return null;
}

async function pressRemove(environmentId: EnvironmentId): Promise<string> {
  const host = document.createElement("div");
  const root = createRoot(host);
  await act(async () => {
    root.render(createElement(Probe));
  });
  mocks.press?.(environmentId);
  act(() => root.unmount());
  expect(mocks.alert).toHaveBeenCalledTimes(1);
  return String(mocks.alert.mock.calls[0]?.[1] ?? "");
}

beforeEach(() => {
  mocks.alert.mockReset();
  mocks.remove.mockReset();
  const laptop = throughHub(LAPTOP, "Laptop");
  mocks.entries = new Map<unknown, unknown>([
    [HUB, { target: new RelayConnectionTarget({ environmentId: HUB, label: "Home hub" }), profile: Option.none(), enabled: true }],
    [STUDIO, throughHub(STUDIO, "Studio")],
    [LAB, throughHub(LAB, "Lab")],
    // Laptop also has a direct route, so it stays when the hub goes.
    [
      LAPTOP,
      {
        ...laptop,
        alternateRoutes: [
          {
            target: new BearerConnectionTarget({ environmentId: LAPTOP, label: "Laptop", connectionId: "direct" }),
            profile: Option.none(),
          },
        ],
      },
    ],
  ]);
  mocks.environments = [
    summary(HUB, "Home hub"),
    summary(STUDIO, "Studio"),
    summary(LAB, "Lab"),
    summary(LAPTOP, "Laptop"),
  ];
});

describe("removing an environment on the phone", () => {
  it("names the computers reachable only through a removed hub and says their drafts and unsent messages go too", async () => {
    const message = await pressRemove(HUB);
    expect(message).toContain("Forget Home hub and its cached threads on this device.");
    expect(message).toContain("Studio and Lab");
    expect(message).toContain("drafts and unsent messages");
    expect(message).not.toContain("Laptop");
  });

  it("keeps the plain wording for a computer nothing depends on", async () => {
    const message = await pressRemove(STUDIO);
    expect(message).toBe(
      "Forget Studio and its cached threads on this device. Switch it off instead to keep it saved.",
    );
  });
});
