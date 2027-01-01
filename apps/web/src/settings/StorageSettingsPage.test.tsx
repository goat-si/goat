// @vitest-environment jsdom
import { createTestDom, installSettingsLayout } from "../test/virtualListLayout.ts";
import { act } from "react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { FleetSnapshot, HostSettings, MachineRef } from "@goat2/contracts-rs";
import { HostClient } from "../host/client.ts";
import { demoWorld } from "../host/demoWorld.ts";
import { FakeHost } from "../host/fakeHost.ts";
import { HostProvider, type HostContextValue } from "../host/HostProvider.tsx";
import { memoryStorage } from "../host/outbox.ts";
import { DEFAULT_HOST_SETTINGS } from "./scopedHostSettings.ts";
import { SettingsScopeProvider } from "./settingsScope.tsx";
import { V1Boundary } from "../surfaces.ts";
import { V1WorktreeTableSection } from "../WorktreeTableSection.tsx";
import { SETTINGS_STORAGE_PATH, StorageSettingsMain } from "./StorageSettingsPage.tsx";

(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;

const dom = createTestDom();
let activeClient: HostClient | null = null;

async function flushUi(ticks = 8) {
  for (let i = 0; i < ticks; i += 1) {
    await act(async () => {
      await new Promise((resolve) => setTimeout(resolve, 0));
    });
  }
}

function makeHostContext(client: HostClient): HostContextValue {
  return {
    client,
    now: () => new Date("2026-11-30T12:00:00.000Z"),
    desktop: false,
    build: null,
  };
}

beforeEach(() => {
  installSettingsLayout();
  if (typeof Element !== "undefined" && typeof Element.prototype.getAnimations !== "function") {
    Element.prototype.getAnimations = () => [];
  }
});

afterEach(() => {
  dom.cleanup();
  activeClient?.close();
  activeClient = null;
  vi.restoreAllMocks();
  document.body.innerHTML = "";
});

async function mountStorageSettingsMain(client: HostClient) {
  const { host: container, root } = dom.mount();
  act(() => {
    root.render(
      <HostProvider value={makeHostContext(client)}>
        <StorageSettingsMain />
      </HostProvider>,
    );
  });
  await flushUi();
  return container;
}

describe("StorageSettingsMain WorktreeTableSection integration", () => {
  it("renders WorktreeTableSection right after Worktrees when the host serves worktree inventory", async () => {
    const fake = new FakeHost(demoWorld(), { now: () => "2026-11-30T12:00:00.000Z" });
    fake.enableWorktreeInventoryScene(true);
    const client = new HostClient(fake, { outbox: memoryStorage(), cache: null, demo: "test" });
    activeClient = client;

    const container = await mountStorageSettingsMain(client);

    await vi.waitFor(() => {
      expect(container.textContent).toContain("Worktrees on this Mac");
    });

    const headings = [...container.querySelectorAll("section > div h2")].map((h) =>
      h.textContent?.trim(),
    );
    expect(headings).toEqual([
      "Disk usage",
      "Worktrees",
      "Worktrees on this Mac",
      "Worktree agent rules",
      "Artifacts and logs",
      "Cleanup",
      "Database",
    ]);

    expect(container.querySelector('[data-worktree-path="/demo/project"]')).not.toBeNull();
    expect(container.querySelector('[data-worktree-path="/demo/project/clean"]')).not.toBeNull();
    expect(container.textContent).toContain("Main checkout");
    expect(container.textContent).toContain("Snapshots");
    expect(
      [...container.querySelectorAll("button")].some((btn) => btn.textContent?.trim() === "Refresh"),
    ).toBe(true);
  });

  it("omits the worktree table section cleanly when the host does not serve worktree inventory", async () => {
    const fake = new FakeHost(demoWorld(), { now: () => "2026-11-30T12:00:00.000Z" });
    const client = new HostClient(fake, { outbox: memoryStorage(), cache: null, demo: "test" });
    activeClient = client;

    const container = await mountStorageSettingsMain(client);

    const headings = [...container.querySelectorAll("section > div h2")].map((h) =>
      h.textContent?.trim(),
    );
    expect(headings).toEqual([
      "Disk usage",
      "Worktrees",
      "Worktree agent rules",
      "Artifacts and logs",
      "Cleanup",
      "Database",
    ]);
    expect(container.textContent).not.toContain("Worktrees on this Mac");
  });

  it("hides local worktrees and shows a local-only notice when scoped to a remote machine", async () => {
    const localMachine: MachineRef = { nodeId: "node-local", name: "Mac A" };
    const remoteMachine: MachineRef = { nodeId: "node-mac-b", name: "Mac B" };
    const row = (machine: MachineRef, path: "direct" | null) =>
      ({ status: { machine, state: "online", path, directRoute: null, lastSeenAt: null }, cached: false }) as FleetSnapshot["machines"][number];
    const machines = [row(localMachine, null), row(remoteMachine, "direct")];
    const live: HostSettings = { ...DEFAULT_HOST_SETTINGS };
    const listWorktrees = vi.fn(async () => ({
      type: "command_result", reqId: "wt-list", ok: true,
      value: {
        worktrees: [{ path: "/local/project/clean", repository: "/local/project", branch: "feat/local", main: false, missing: false, managed: true, threads: [], dirtyCount: 0, aheadCount: 0, projectId: "p-1", sizeBytes: 1024, lastUsedAt: "2026-11-30T11:00:00.000Z", cleanup: null }],
        snapshots: [], truncated: false,
      },
    }));
    const on = (cb: (v: boolean) => void) => { cb(true); return () => {}; };
    const off = (cb: (v: boolean) => void) => { cb(false); return () => {}; };
    const feed = { ready: true, report: null, run: null, refusal: null };
    const client = {
      getSnapshot: () => ({ connection: "open", everConnected: true }),
      subscribe: () => () => {},
      setDocumentHidden: () => {},
      hasRemoteSettingsCapability: () => true,
      watchRemoteSettingsCapability: on,
      watchHostCapability: (_field: string, cb: (v: boolean) => void) => on(cb),
      watchHostStatus: (cb: (s: object) => void) => { cb({ remoteSettings: true, remoteStorage: true }); return () => {}; },
      watchStorageMeasureCapability: off,
      watchStorageCompactCapability: off,
      watchFleet: (cb: (v: object) => void) => { cb({ snapshot: { machines }, unavailable: null }); return () => {}; },
      watchSettings: (cb: (v: HostSettings) => void) => { cb(live); return () => {}; },
      watchMachineSettings: (_m: MachineRef, cb: (v: object) => void) => { cb({ status: "live", settings: live, error: null }); return () => {}; },
      watchStorageCleanup: (cb: (v: object) => void) => { cb(feed); return () => {}; },
      watchMachineStorageCleanup: (_m: MachineRef, cb: (v: object) => void) => { cb(feed); return () => {}; },
      listWorktrees,
      removeWorktree: vi.fn(),
    } as unknown as HostClient;

    const { host: container, root } = dom.mount();
    act(() => {
      root.render(
        <HostProvider value={makeHostContext(client)}>
          <SettingsScopeProvider pathname={SETTINGS_STORAGE_PATH} selectedMachineId={remoteMachine.nodeId} onSelectMachine={() => {}}>
            <StorageSettingsMain />
            <div data-direct-table-probe=""><V1Boundary><V1WorktreeTableSection /></V1Boundary></div>
          </SettingsScopeProvider>
        </HostProvider>,
      );
    });
    await vi.waitFor(() => { expect(container.querySelector("[data-disk-usage-remote]")).not.toBeNull(); });
    expect(container.querySelector('[data-worktree-path="/local/project/clean"]')).toBeNull();
    expect(container.querySelector("[data-direct-table-probe]")?.textContent).toBe("");
    expect(listWorktrees).not.toHaveBeenCalled();
    expect(container.querySelector("[data-worktrees-remote-only]")?.textContent).toContain("Mac B");
  });
});
