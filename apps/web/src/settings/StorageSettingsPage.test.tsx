// @vitest-environment jsdom
import { createTestDom, installSettingsLayout } from "../test/virtualListLayout.ts";
import { act } from "react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { HostClient } from "../host/client.ts";
import { demoWorld } from "../host/demoWorld.ts";
import { FakeHost } from "../host/fakeHost.ts";
import { HostProvider, type HostContextValue } from "../host/HostProvider.tsx";
import { memoryStorage } from "../host/outbox.ts";
import { StorageSettingsMain } from "./StorageSettingsPage.tsx";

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
});
