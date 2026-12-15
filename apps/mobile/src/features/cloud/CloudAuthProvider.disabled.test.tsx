import { act, createElement } from "react";
import { createRoot } from "react-dom/client";
import { expect, it, vi } from "vite-plus/test";
import { managedRelaySessionAtom, setManagedRelaySession } from "@goat2/client-runtime/relay";
import { appAtomRegistry } from "../../state/atom-registry";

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

vi.mock("../agent-awareness/remoteRegistration", () => {
  throw new Error("A local launch must not load push registration to detach a session");
});

it("mounts local children without token reads and clears in-memory relay session while retaining persisted registration", async () => {
  const readClerkToken = vi.fn(async () => "old-token");
  setManagedRelaySession(appAtomRegistry, { accountId: "old-account", readClerkToken });
  const { CloudAuthProvider, installCloudAccountService } = await import("./CloudAuthProvider");
  expect(appAtomRegistry.get(managedRelaySessionAtom)).toBeNull();
  setManagedRelaySession(appAtomRegistry, { accountId: "other-account", readClerkToken });
  const container = document.createElement("div");
  const root = createRoot(container);
  try {
    const dispose = installCloudAccountService();
    expect(appAtomRegistry.get(managedRelaySessionAtom)).toBeNull();
    await act(() =>
      root.render(createElement(CloudAuthProvider, null, createElement("span", null, "Local app"))),
    );
    expect(container.textContent).toBe("Local app");
    expect(readClerkToken).not.toHaveBeenCalled();
    expect(appAtomRegistry.get(managedRelaySessionAtom)).toBeNull();
    dispose();
  } finally {
    await act(() => root.unmount());
  }
});
