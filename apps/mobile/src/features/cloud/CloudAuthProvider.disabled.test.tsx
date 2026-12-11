import { act, createElement } from "react";
import { createRoot } from "react-dom/client";
import { expect, it, vi } from "vite-plus/test";
import { managedRelaySessionAtom, setManagedRelaySession } from "@goat2/client-runtime/relay";
import { appAtomRegistry } from "../../state/atom-registry";
import {
  releaseAgentAwarenessRelayTokenProvider,
  setAgentAwarenessRelayTokenProvider,
} from "../agent-awareness/remoteRegistration";

vi.mock("../../lib/runtime", () => ({
  runtime: {
    runPromiseExit: vi.fn(),
  },
}));

vi.mock("../../connection/catalog", () => ({
  environmentCatalog: {
    removeRelayEnvironments: {},
  },
}));

vi.mock("./cloud-drafts", () => ({ removeCloudEnvironments: {} }));
vi.mock("../../state/use-composer-drafts", () => ({
  getComposerCloudAccountId: vi.fn(async () => null),
  restoreCloudComposerDrafts: vi.fn(async () => undefined),
}));

vi.mock("../agent-awareness/remoteRegistration", () => ({
  setAgentAwarenessRelayTokenProvider: vi.fn(),
  releaseAgentAwarenessRelayTokenProvider: vi.fn(),
  unregisterAgentAwarenessDeviceForCurrentUser: vi.fn(),
}));

it("mounts local children without token reads and clears in-memory relay session while retaining persisted registration", async () => {
  const readClerkToken = vi.fn(async () => "old-token");
  setManagedRelaySession(appAtomRegistry, { accountId: "old-account", readClerkToken });
  const { CloudAuthProvider, installCloudAccountService } = await import("./CloudAuthProvider");
  const container = document.createElement("div");
  const root = createRoot(container);
  try {
    const dispose = installCloudAccountService();
    await act(() =>
      root.render(createElement(CloudAuthProvider, null, createElement("span", null, "Local app"))),
    );
    expect(container.textContent).toBe("Local app");
    expect(readClerkToken).not.toHaveBeenCalled();
    expect(releaseAgentAwarenessRelayTokenProvider).toHaveBeenCalled();
    expect(setAgentAwarenessRelayTokenProvider).not.toHaveBeenCalled();
    expect(appAtomRegistry.get(managedRelaySessionAtom)).toBeNull();
    dispose();
  } finally {
    await act(() => root.unmount());
  }
});
