// @vitest-environment jsdom
import { act, createElement } from "react";
import { formatPinnedWorktreeInstructions, type FleetSnapshot, type HostSettings, type MachineRef } from "@goat2/contracts-rs";
import worktreeAgentRulesFixture from "../../../packages/contracts-rs/test/worktreeAgentRules.fixture.json";
import { createRoot } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { HostClient } from "./host/client.ts";
import { demoWorld, withWorktreeCleanup } from "./host/demoWorld.ts";
import { FakeHost } from "./host/fakeHost.ts";
import { HostProvider, type HostContextValue } from "./host/HostProvider.tsx";
import { memoryStorage } from "./host/outbox.ts";
import type { ConnectionState, Transport } from "./host/transport.ts";
import type { ClientFrame, HostFrame } from "./host/wire.ts";
import { loadWebLocale, setWebLocaleForTest } from "./i18n/index.ts";
import { SETTINGS_STORAGE_PATH } from "./settings/SettingsMode.tsx";
import { DEFAULT_HOST_SETTINGS } from "./settings/scopedHostSettings.ts";
import { SettingsScopeProvider } from "./settings/settingsScope.tsx";
import { SETTINGS_GROUPS, settingsSection } from "./settings/SettingsNav.tsx";
import { DiskUsageSection } from "./settings/storage/DiskUsageSection.tsx";
import { WorktreeCleanupPreviewPanel } from "./settings/storage/WorktreeCleanupPreviewPanel.tsx";
import { WorktreeSettingsSection } from "./settings/storage/WorktreeSettingsSection.tsx";
import { resolveV1Navigation } from "./ui-state/v1Navigation.ts";
import { LIVE_SETTINGS_SEARCH_ITEMS, searchSettings } from "./components/settings/settingsSearch.ts";
import { setGoat2Location } from "./npm-shims/tanstack-react-router.tsx";
import { installDiskUsagePort } from "./diskUsage.ts";
import { V1I18n } from "./i18n.tsx";
import { StorageSettingsScreen } from "./StorageSettingsScreen.tsx";
import { WorktreeAgentRulesPreview } from "./WorktreeAgentRulesPreview.tsx";
import { installCleanupPort, installStorageCleanupSettingsWrite } from "./worktreeCleanup.tsx";

(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;

let cleanupRender: (() => void) | null = null;
let activeClient: HostClient | null = null;

async function flushUi(ticks = 6) {
  for (let i = 0; i < ticks; i += 1) {
    await act(async () => {
      await new Promise((resolve) => setTimeout(resolve, 0));
    });
  }
}

class RefusingSettingsTransport implements Transport {
  state: ConnectionState = "open";
  received: ClientFrame[] = [];
  private stateCbs = new Set<(state: ConnectionState) => void>();
  private frameCbs = new Set<(frame: HostFrame) => void>();

  send(frame: ClientFrame): void {
    this.received.push(frame);
    if (frame.type === "subscribe_settings") {
      queueMicrotask(() => {
        for (const cb of this.frameCbs) {
          cb({
            type: "error",
            subId: frame.subId,
            code: "not_available" as never,
            message: "Settings feed is not available on this host.",
          });
        }
      });
    } else if (frame.type === "subscribe_storage_cleanup") {
      queueMicrotask(() => {
        for (const cb of this.frameCbs) {
          cb({
            type: "error",
            subId: frame.subId,
            code: "not_available" as never,
            message: "Storage cleanup is not available on this host.",
          });
        }
      });
    }
  }

  onFrame(cb: (frame: HostFrame) => void): () => void {
    this.frameCbs.add(cb);
    return () => this.frameCbs.delete(cb);
  }

  onState(cb: (state: ConnectionState) => void): () => void {
    this.stateCbs.add(cb);
    return () => this.stateCbs.delete(cb);
  }

  close(): void {
    this.state = "closed";
    for (const cb of this.stateCbs) cb("closed");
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

function wireCleanupPort(client: HostClient) {
  installCleanupPort({
    watch: (cb) => client.watchStorageCleanup(cb as unknown as Parameters<HostClient["watchStorageCleanup"]>[0]),
    respond: async (input) => {
      const result = await client.respondWorktreeCleanupPreview(input);
      if (!result.ok) throw new Error(result.error?.message ?? "Worktree cleanup failed.");
    },
  });
  installStorageCleanupSettingsWrite(async (patch) => {
    const result = await client.updateStorageCleanupSettings(patch);
    if (!result.ok) throw new Error(result.error?.message ?? "Worktree cleanup settings failed.");
  });
}

/** The confirmation is portaled to the body, outside the rendered container. */
const cleanupDialog = () => document.body.querySelector<HTMLElement>("[data-storage-cleanup-confirm]");
const buttonIn = (root: ParentNode | null, label: string) =>
  [...(root?.querySelectorAll("button") ?? [])].find((btn) => btn.textContent?.trim() === label);

async function press(button: HTMLButtonElement | undefined) {
  expect(button).toBeDefined();
  await act(async () => { button?.click(); });
  await flushUi();
}

async function renderStorageScreen(client: HostClient | null) {
  const container = document.createElement("div");
  document.body.appendChild(container);
  const root = createRoot(container);
  const screen = createElement(
    V1I18n,
    null,
    createElement(StorageSettingsScreen, {
      diskUsageSection: createElement(DiskUsageSection),
      renderWorktreeSection: (leadingRow) =>
        createElement(WorktreeSettingsSection as React.ComponentType<{ leadingRow: React.ReactNode }>, { leadingRow }),
      previewPanel: createElement(WorktreeCleanupPreviewPanel),
    }),
  );
  act(() => {
    root.render(
      client ? createElement(HostProvider, { value: makeHostContext(client) } as Parameters<typeof HostProvider>[0], screen) : screen,
    );
  });
  cleanupRender = () => {
    act(() => root.unmount());
    container.remove();
  };
  await flushUi();
  return container;
}

beforeEach(() => {
  setGoat2Location({ pathname: SETTINGS_STORAGE_PATH, hash: "", search: {}, state: {} });
  if (typeof globalThis.ResizeObserver === "undefined") {
    globalThis.ResizeObserver = class {
      observe() {}
      unobserve() {}
      disconnect() {}
    };
  }
  if (typeof Element !== "undefined" && typeof Element.prototype.getAnimations !== "function") {
    Element.prototype.getAnimations = () => [];
  }
  if (typeof window.matchMedia !== "function") {
    Object.defineProperty(window, "matchMedia", {
      configurable: true,
      writable: true,
      value: vi.fn(() => ({
        matches: false,
        media: "",
        onchange: null,
        addEventListener: () => {},
        removeEventListener: () => {},
        addListener: () => {},
        removeListener: () => {},
        dispatchEvent: () => true,
      })),
    });
  }
});

afterEach(() => {
  cleanupRender?.();
  cleanupRender = null;
  installDiskUsagePort(null);
  installStorageCleanupSettingsWrite(null);
  installCleanupPort(null);
  activeClient?.close();
  activeClient = null;
  vi.restoreAllMocks();
  document.body.innerHTML = "";
  setWebLocaleForTest(null);
});

describe("Settings › Storage (Neon W8)", () => {
  it("wires /settings/storage to live Memory & Storage in SettingsNav, v1Navigation, and CommandPalette search while keeping Snapshots separate", () => {
    const storage = settingsSection(SETTINGS_STORAGE_PATH);
    expect(storage).not.toBeNull();
    expect(storage?.path).toBe("/settings/memory-storage");
    expect(storage?.label).toBe("Memory & Storage");
    expect(storage?.live).toBe(true);

    const workspaceGroup = SETTINGS_GROUPS.find((g) => g.label === "Workspace");
    expect(workspaceGroup?.sections.map((s) => s.path)).toContain("/settings/memory-storage");
    expect(settingsSection("/settings/snap-shot")?.live).toBe(true);

    const navPatch = resolveV1Navigation(
      { pathname: "/settings/storage", search: { machine: "local" } },
      { bots: [], projects: [] },
    );
    expect(navPatch).toEqual({
      mode: "settings",
      settingsPath: "/settings/storage",
      settingsSearch: { machine: "local" },
    });

    expect(
      searchSettings("Open storage settings", LIVE_SETTINGS_SEARCH_ITEMS).some(
        (item) => item.to === SETTINGS_STORAGE_PATH,
      ),
    ).toBe(true);
    expect(
      searchSettings("worktree cleanup", LIVE_SETTINGS_SEARCH_ITEMS).some(
        (item) => item.to === SETTINGS_STORAGE_PATH,
      ),
    ).toBe(true);
    expect(
      searchSettings("Worktree location", LIVE_SETTINGS_SEARCH_ITEMS).some(
        (item) => item.targetId === "storage-worktrees-location",
      ),
    ).toBe(true);
    expect(
      searchSettings("Artifacts and logs", LIVE_SETTINGS_SEARCH_ITEMS).some(
        (item) => item.targetId === "storage-artifacts",
      ),
    ).toBe(true);
  });

  it("mounts P5-U2 WorktreeSettingsSection + GOAT 1's 4 missing sections in verbatim v1 order with no duplicate Worktrees heading", async () => {
    const fake = new FakeHost(demoWorld(), { now: () => "2026-11-30T12:00:00.000Z" });
    const client = new HostClient(fake, { outbox: memoryStorage(), cache: null, demo: "test" });
    activeClient = client;
    wireCleanupPort(client);

    const container = await renderStorageScreen(client);

    expect(container.textContent).toContain(
      "Where worktrees live, when they are cleaned up, and artifacts and logs.",
    );

    // Verify exact top-to-bottom section heading order and zero duplicate "Worktrees" headings.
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

    // 1. Disk usage (calm unavailable, zero fake numbers/buttons)
    const diskUsage = container.querySelector("#storage-disk-usage");
    expect(diskUsage).not.toBeNull();
    expect(diskUsage?.textContent).toContain("Free space");
    expect(diskUsage?.textContent).toContain("GOAT folders");
    expect(diskUsage?.textContent).toContain("not available on this host yet");
    expect(diskUsage?.querySelectorAll("button")).toHaveLength(0);

    // 2. Worktree location is Row 1 INSIDE #storage-worktrees (before WorktreeRetentionRows / Delete worktrees with deleted threads)
    const worktreesLocation = container.querySelector("#storage-worktrees-location");
    const worktreesSection = container.querySelector("#storage-worktrees");
    if (!worktreesLocation || !worktreesSection) {
      throw new Error("Expected worktrees location row and worktrees section");
    }
    expect(worktreesSection.contains(worktreesLocation)).toBe(true);
    const worktreeRows = [...worktreesSection.querySelectorAll('[data-slot="settings-row"]')];
    expect(worktreeRows[0]).toBe(worktreesLocation);
    expect(worktreesLocation.textContent).toContain("Worktree location");
    expect(worktreesLocation.textContent).toContain(
      "Worktree location is not available on this host yet.",
    );
    expect(worktreesLocation.querySelectorAll("input, button")).toHaveLength(0);

    // P5-U2 WorktreeSettingsSection live rows (including Keep worktrees with local changes from 8f866e7d658)
    const worktreeRowTitles = worktreeRows.map((row) => row.querySelector("h3")?.textContent?.trim());
    expect(worktreeRowTitles[0]).toBe("Worktree location");
    expect(worktreeRowTitles.indexOf("Worktree location")).toBeLessThan(
      worktreeRowTitles.indexOf("Keep the most recently used worktrees"),
    );
    expect(worktreeRowTitles.indexOf("Worktree location")).toBeLessThan(
      worktreeRowTitles.indexOf("Delete worktrees with deleted threads"),
    );
    expect(worktreesSection.textContent).toContain("Keep the most recently used worktrees");
    expect(worktreesSection.textContent).toContain("Clean up when a thread is archived");
    expect(worktreesSection.textContent).toContain("Clean up worktrees with uncommitted changes");
    expect(worktreesSection.textContent).toContain("Keep snapshots for");
    expect(worktreesSection.textContent).toContain("Preview before automatic cleanup");
    expect(worktreesSection.textContent).toContain("Delete worktrees with deleted threads");
    expect(worktreesSection.textContent).toContain("Clean up worktrees unused for");
    expect(worktreesSection.textContent).toContain("Delete settled worktrees");
    expect(worktreesSection.textContent).toContain("Delete merged worktrees");
    expect(worktreesSection.textContent).toContain("Delete unchanged worktrees");
    expect(worktreesSection.textContent).toContain("Keep worktrees with local changes");
    expect(worktreeRowTitles.at(-1)).toBe("Keep worktrees with local changes");

    // 3. Artifacts and logs (calm unavailable, zero fake retention controls)
    const artifacts = container.querySelector("#storage-artifacts");
    expect(artifacts).not.toBeNull();
    expect(artifacts?.textContent).toContain("Delete old browser artifacts");
    expect(artifacts?.textContent).toContain("Delete old rotated logs");
    expect(artifacts?.textContent).toContain("not available on this host yet");
    expect(artifacts?.querySelectorAll("input, button")).toHaveLength(0);

    // 4. Cleanup: calm unavailable when subscribe_storage_cleanup answers not_available
    expect(container.querySelector("#storage-cleanup")).not.toBeNull();
    expect(container.querySelector("[data-cleanup-unavailable]")).not.toBeNull();
    expect(container.textContent).toContain(
      "Cleanup runner and history are not available on this host yet.",
    );
    expect(container.querySelector("#storage-cleanup-last-run")).toBeNull();
    const deleteNow = [...container.querySelectorAll("button")].find(
      (btn) => btn.textContent?.trim() === "Delete now",
    );
    expect(deleteNow).toBeDefined();
    expect(deleteNow?.disabled).toBe(true);

    // 5. Database (calm unavailable, zero fake numbers/buttons)
    const database = container.querySelector("#storage-database");
    expect(database).not.toBeNull();
    expect(database?.textContent).toContain("Reclaim freed database space");
    expect(database?.textContent).toContain("not available on this host yet");
    expect(database?.querySelectorAll("button")).toHaveLength(0);

    // Toggling a live worktree switch (owned by P5-U2 WorktreeSettingsSection) persists via update_settings.
    const mergedSwitch = container.querySelector<HTMLElement>(
      '[role="switch"][aria-label="Delete merged worktrees"]',
    );
    expect(mergedSwitch).not.toBeNull();
    expect(mergedSwitch?.getAttribute("aria-checked")).toBe("true");

    await act(async () => {
      mergedSwitch?.click();
    });
    await flushUi();

    expect(fake.received).toContainEqual(
      expect.objectContaining({
        type: "update_settings",
        storageCleanup: { worktreeOnMerge: false },
      }),
    );
    expect(mergedSwitch?.getAttribute("aria-checked")).toBe("false");
  });

  it("mounts P5-U2 WorktreeCleanupPreviewPanel inside #storage-cleanup and handles run_storage_cleanup not_available calmly", async () => {
    const fake = new FakeHost(withWorktreeCleanup(demoWorld(), true), {
      now: () => "2026-11-30T12:00:00.000Z",
    });
    const client = new HostClient(fake, { outbox: memoryStorage(), cache: null, demo: "test" });
    activeClient = client;
    wireCleanupPort(client);

    const container = await renderStorageScreen(client);

    const cleanupSection = container.querySelector("#storage-cleanup");
    expect(cleanupSection).not.toBeNull();
    expect(cleanupSection?.textContent).toContain("Worktree cleanup preview");
    expect(cleanupSection?.textContent).toContain("3 worktrees match the cleanup rules below.");
    expect(cleanupSection?.textContent).toContain("Clean up now");
    expect(cleanupSection?.textContent).toContain("Turn off");

    // Last run folded section renders when cleanup feed delivers a report.
    expect(container.querySelector("#storage-cleanup-last-run")).not.toBeNull();

    // Clicking Delete now when FakeHost answers run_storage_cleanup with not_available shows calm inline status without crashing.
    const deleteNow = [...container.querySelectorAll("button")].find(
      (btn) => btn.textContent?.trim() === "Delete now",
    );
    expect(deleteNow).toBeDefined();
    expect(deleteNow?.disabled).toBe(false);

    await press(deleteNow);
    // Delete now only asks, naming the machine and the rules; Cancel sends nothing.
    expect(cleanupDialog()?.textContent).toMatch(/Clean up worktrees on this (?:Mac|PC|computer)\?/);
    // A screen reader reads the rules with the question.
    const description = document.getElementById(cleanupDialog()?.getAttribute("aria-describedby") ?? "");
    expect(description?.querySelectorAll("li").length).toBeGreaterThan(0);
    expect(cleanupDialog()?.querySelectorAll("li").length).toBeGreaterThan(0);
    expect(fake.received.some((frame) => frame.type === "run_storage_cleanup")).toBe(false);
    await press(buttonIn(cleanupDialog(), "Cancel"));
    await vi.waitFor(() => expect(cleanupDialog()).toBeNull());
    expect(fake.received.some((frame) => frame.type === "run_storage_cleanup")).toBe(false);

    await press(deleteNow);
    await press(buttonIn(cleanupDialog(), "Delete now"));

    expect(fake.received).toContainEqual(
      expect.objectContaining({ type: "run_storage_cleanup" }),
    );
    expect(container.textContent).toContain("Manual cleanup is not available on this host yet.");
    expect(deleteNow?.disabled).toBe(true);
  });

  // Owner report 2026-12-07 (same class as the cleanup preview): the host answers run_storage_cleanup after the whole
  // run, so on a busy host the client's 15 s bound reported a failure and re-enabled Delete now mid-run.
  it("keeps Delete now on Deleting… without a failure while a slow host is still running the cleanup", async () => {
    class SlowRunHost extends FakeHost {
      holding = true;
      runs = 0;
      private held: ClientFrame[] = [];
      override send(frame: ClientFrame) {
        if (frame.type === "run_storage_cleanup") {
          this.runs += 1;
          if (this.holding) { this.held.push(frame); return; }
        }
        // Unanswered too, so the test can see the client's ordinary bound run out.
        if (this.holding && frame.type === "respond_worktree_cleanup_preview") return;
        super.send(frame);
      }
      finish() { this.holding = false; for (const frame of this.held.splice(0)) super.send(frame); }
    }
    const fake = new SlowRunHost(withWorktreeCleanup(demoWorld(), true), { now: () => "2026-11-30T12:00:00.000Z" });
    const client = new HostClient(fake, { outbox: memoryStorage(), cache: null, demo: "test" });
    client.commandTimeoutMs = 50; // stands in for the 15 s bound a busy host's run outlasts
    activeClient = client;
    wireCleanupPort(client);
    const container = await renderStorageScreen(client);
    const button = () => [...container.querySelectorAll("button")].find((btn) => /^(Delete now|Deleting…)$/.test(btn.textContent?.trim() ?? ""));
    await press(button());
    expect(fake.runs).toBe(0);
    await press(buttonIn(cleanupDialog(), "Delete now"));
    expect(button()?.textContent?.trim()).toBe("Deleting…");
    expect(await client.respondWorktreeCleanupPreview({ previewId: "preview-demo", response: "seen" })).toMatchObject({ ok: false, error: { code: "unknown_outcome" } });
    await flushUi();
    expect(container.textContent).not.toContain("No answer from the host yet");
    expect(button()?.textContent?.trim()).toBe("Deleting…");
    expect(button()?.disabled).toBe(true);
    expect(fake.runs).toBe(1);
    await act(async () => { fake.finish(); });
    await flushUi();
    expect(button()?.textContent?.trim()).toBe("Delete now");
    expect(container.textContent).not.toContain("No answer from the host yet");
    expect(fake.runs).toBe(1);
  });

  describe("cleanup confirmation scope and rules", () => {
    const MAC_B: MachineRef = { nodeId: "node-mac-b", name: "Mac B" };
    const MAC_C: MachineRef = { nodeId: "node-mac-c", name: "Mac C" };
    const RULES = { ...DEFAULT_HOST_SETTINGS.storageCleanup, worktreeAfterDays: 30, worktreeOnMerge: true, worktreeCleanupPreview: false };

    /** A home host with two more machines; records which machine each cleanup goes to. */
    function scopedClient(settings: Partial<HostSettings> = {}, localOnline = true) {
      const local: MachineRef = { nodeId: "node-mac-a", name: "Mac A" };
      const row = (machine: MachineRef, path: "direct" | null, state: "online" | "offline" = "online") =>
        ({ status: { machine, state, path, directRoute: null, lastSeenAt: null }, cached: false }) as FleetSnapshot["machines"][number];
      const machines = [...(localOnline ? [row(local, null)] : []), row(MAC_B, "direct"), row(MAC_C, "direct")];
      const live = { ...DEFAULT_HOST_SETTINGS, storageCleanup: RULES, ...settings };
      const runs: Array<string> = [];
      let snapshot = { connection: "open", everConnected: true };
      const listeners = new Set<() => void>();
      const capability = (cb: (value: boolean) => void) => { cb(true); return () => {}; };
      const off = (cb: (value: boolean) => void) => { cb(false); return () => {}; };
      const feed = { ready: true, report: null, run: null, refusal: null };
      const client = {
        getSnapshot: () => snapshot,
        subscribe: (cb: () => void) => { listeners.add(cb); return () => listeners.delete(cb); },
        setDocumentHidden: () => {},
        hasRemoteSettingsCapability: () => true,
        watchRemoteSettingsCapability: capability,
        watchHostCapability: (_field: string, cb: (value: boolean) => void) => capability(cb),
        watchHostStatus: (cb: (status: object) => void) => { cb({ remoteSettings: true, remoteStorage: true }); return () => {}; },
        watchStorageMeasureCapability: off,
        watchStorageCompactCapability: off,
        watchFleet: (cb: (value: object) => void) => { cb({ snapshot: { machines }, unavailable: null }); return () => {}; },
        watchSettings: (cb: (value: HostSettings) => void) => { cb(live); return () => {}; },
        watchMachineSettings: (_machine: MachineRef, cb: (value: object) => void) => { cb({ status: "live", settings: live, error: null }); return () => {}; },
        watchStorageCleanup: (cb: (value: object) => void) => { cb(feed); return () => {}; },
        watchMachineStorageCleanup: (_machine: MachineRef, cb: (value: object) => void) => { cb(feed); return () => {}; },
        runStorageCleanup: async (machine?: MachineRef) => { runs.push(machine?.name ?? "local"); return { type: "command_result", reqId: "run", ok: true, value: {} }; },
      } as unknown as HostClient;
      const connection = async (next: "open" | "connecting") => {
        snapshot = { connection: next, everConnected: true };
        await act(async () => { for (const cb of listeners) cb(); });
        await flushUi();
      };
      return { client, runs, connection };
    }

    function mount(client: HostClient) {
      const container = document.createElement("div");
      document.body.appendChild(container);
      const root = createRoot(container);
      cleanupRender = () => { act(() => root.unmount()); container.remove(); };
      const show = async (selectedMachineId: string | null) => {
        await act(async () => {
          root.render(
            <HostProvider value={makeHostContext(client)}>
              <V1I18n>
                <SettingsScopeProvider pathname={SETTINGS_STORAGE_PATH} selectedMachineId={selectedMachineId} onSelectMachine={() => {}}>
                  <StorageSettingsScreen diskUsageSection={null} renderWorktreeSection={() => null} previewPanel={null} />
                </SettingsScopeProvider>
              </V1I18n>
            </HostProvider>,
          );
        });
        await flushUi();
      };
      return { container, show };
    }

    it("names the selected machine, runs there, and stays closed after switching away and back", async () => {
      const { client, runs } = scopedClient();
      const { container, show } = mount(client);
      await show(MAC_B.nodeId);
      await press(buttonIn(container, "Delete now"));
      expect(cleanupDialog()?.textContent).toContain("Clean up worktrees on Mac B?");
      expect([...cleanupDialog()!.querySelectorAll("li")].map((li) => li.textContent)).toContain("Days without activity: 30 or more");

      await show(MAC_C.nodeId);
      await vi.waitFor(() => expect(cleanupDialog()).toBeNull());
      await show(MAC_B.nodeId);
      expect(cleanupDialog()).toBeNull();
      expect(runs).toEqual([]);

      await press(buttonIn(container, "Delete now"));
      await press(buttonIn(cleanupDialog(), "Delete now"));
      expect(runs).toEqual(["Mac B"]);
    });

    it("names the one machine a run goes to when no local machine is online and none is selected", async () => {
      const { client, runs } = scopedClient({}, false);
      const { container, show } = mount(client);
      await show(null);
      await press(buttonIn(container, "Delete now"));
      const title = cleanupDialog()?.textContent ?? "";
      await press(buttonIn(cleanupDialog(), "Delete now"));
      expect(runs).toHaveLength(1);
      expect(title).toContain(`Clean up worktrees on ${runs[0]}?`);
    });

    it("does not reopen after the connection drops and comes back", async () => {
      const { client, runs, connection } = scopedClient();
      const { container, show } = mount(client);
      await show("node-mac-a");
      await press(buttonIn(container, "Delete now"));
      expect(cleanupDialog()).not.toBeNull();
      await connection("connecting");
      await connection("open");
      expect(cleanupDialog()).toBeNull();
      expect(runs).toEqual([]);
    });

    it.each([
      ["any-local-files", true, "Worktrees with local files are kept."],
      ["a-newer-rule", true, "Worktrees with local files are kept."],
      ["uncommitted-changes", true, "saved in a snapshot first"],
      ["uncommitted-changes", false, "Worktrees with edits or untracked files are kept."],
      ["tracked-changes", false, "Only worktrees with edited tracked files are kept. New files are saved in a snapshot first."],
    ])("says what happens to local files for %s with snapshots %s", async (worktreeKeepWhen, worktreeSnapshotChanges, line) => {
      const { client } = scopedClient({ storageCleanup: { ...RULES, worktreeKeepWhen, worktreeSnapshotChanges, worktreeCleanupPreview: true } });
      const { container, show } = mount(client);
      await show(MAC_B.nodeId);
      await press(buttonIn(container, "Delete now"));
      expect(cleanupDialog()?.textContent).toContain(line);
      expect(cleanupDialog()?.textContent).toContain("The cleanup preview is on.");
    });

    it("follows the machine's own cleanup override: its rules when custom, nothing to run when off", async () => {
      const custom = scopedClient({ worktreeCleanup: { mode: "custom", rules: { ...RULES, worktreeAfterDays: 7, worktreeOnMerge: false } } });
      const first = mount(custom.client);
      await first.show(MAC_B.nodeId);
      await press(buttonIn(first.container, "Delete now"));
      expect(cleanupDialog()?.textContent).toContain("Days without activity: 7 or more");
      expect(cleanupDialog()?.textContent).not.toContain("The pull request is merged");
      cleanupRender?.();

      const second = mount(scopedClient({ worktreeCleanup: { mode: "off" } }).client);
      await second.show(MAC_B.nodeId);
      expect(buttonIn(second.container, "Delete now")?.disabled).toBe(true);
      expect(second.container.textContent).toContain("Cleanup is turned off for this machine");
    });
  });

  it("renders v1's calm unavailable state without crashes or fake numbers when subscribe_settings answers not_available", async () => {
    const transport = new RefusingSettingsTransport();
    const client = new HostClient(transport, { outbox: memoryStorage(), cache: null, demo: null });
    activeClient = client;

    const container = await renderStorageScreen(client);

    expect(container.querySelector("[data-storage-unavailable]")).not.toBeNull();
    expect(container.textContent).toContain("Storage settings are not available on this host.");
    expect(container.querySelector("#storage-worktrees")).toBeNull();
    expect(container.querySelector("#storage-worktrees-location")).toBeNull();
    expect(container.querySelectorAll('[role="switch"]')).toHaveLength(0);
  });

  it("shows GOAT 2's own Storage strings in Korean", async () => {
    setWebLocaleForTest("ko");
    await loadWebLocale("ko");
    const fake = new FakeHost(demoWorld(), { now: () => "2026-11-30T12:00:00.000Z" });
    const client = new HostClient(fake, { outbox: memoryStorage(), cache: null, demo: "test" });
    activeClient = client;
    wireCleanupPort(client);

    const container = await renderStorageScreen(client);

    expect(container.querySelector("#storage-disk-usage")?.textContent).toContain(
      "이 호스트에서는 아직 디스크 여유 공간을 확인할 수 없어요.",
    );
    expect(container.querySelector("#storage-database")?.textContent).toContain(
      "이 호스트에서는 아직 데이터베이스 저장 공간을 확인할 수 없어요.",
    );
  });

  it("previews the pinned worktree agent rules the host injects, in English and Korean", async () => {
    const fake = new FakeHost(demoWorld(), { now: () => "2026-11-30T12:00:00.000Z" });
    const client = new HostClient(fake, { outbox: memoryStorage(), cache: null, demo: "test" });
    activeClient = client;
    wireCleanupPort(client);
    // The host's formatter (goat2-host-worktree agent_rules.rs) is tested against the same fixture.
    const fixture = worktreeAgentRulesFixture as { cases: Array<{ projectRules: string[]; expected: string }> };
    const builtInOnly = fixture.cases.find((c) => c.projectRules.length === 0);
    if (!builtInOnly) throw new Error("fixture has no built-in-only case");
    for (const c of fixture.cases) expect(formatPinnedWorktreeInstructions(c.projectRules)).toBe(c.expected);

    const container = await renderStorageScreen(client);
    const section = container.querySelector("#storage-worktree-rules");
    expect(section?.querySelector("h2")?.textContent).toBe("Worktree agent rules");
    const preview = section?.querySelector("pre[data-worktree-rules-preview]");
    expect(preview?.textContent).toBe(builtInOnly.expected);
    expect(preview?.getAttribute("aria-label")).toBe("Preview of the worktree agent rules");
    expect(section?.textContent).toContain("A repository can add its own rules under worktree.agentRules in goat.json.");
    expect(section?.querySelectorAll("input, button, textarea")).toHaveLength(0);
    expect(section?.querySelector("[data-worktree-rules-remote]")).toBeNull();

    cleanupRender?.();
    cleanupRender = null;
    setWebLocaleForTest("ko");
    await loadWebLocale("ko");
    const korean = await renderStorageScreen(client);
    const koSection = korean.querySelector("#storage-worktree-rules");
    expect(koSection?.querySelector("h2")?.textContent).toBe("워크트리 에이전트 규칙");
    expect(koSection?.textContent).toContain("goat.json의 worktree.agentRules에");
    expect(koSection?.querySelector("pre")?.textContent).toBe(builtInOnly.expected);
  });

  it("notes on a remote machine's Storage page that the preview shows this version's rules", async () => {
    const container = document.createElement("div");
    document.body.appendChild(container);
    const root = createRoot(container);
    act(() => root.render(createElement(WorktreeAgentRulesPreview, { remote: true })));
    cleanupRender = () => {
      act(() => root.unmount());
      container.remove();
    };
    expect(container.querySelector("[data-worktree-rules-remote]")?.textContent).toBe(
      "The selected machine adds the rules of the GOAT version it runs; this preview shows this version's rules.",
    );
    expect(container.querySelector("pre[data-worktree-rules-preview]")?.textContent).toBe(formatPinnedWorktreeInstructions([]));
    act(() => root.render(createElement(WorktreeAgentRulesPreview, { remote: false })));
    expect(container.querySelector("[data-worktree-rules-remote]")).toBeNull();
  });

  it("renders calm unavailable state when mounted without a HostProvider", async () => {
    const container = await renderStorageScreen(null);

    expect(container.querySelector("[data-storage-unavailable]")).not.toBeNull();
    expect(container.textContent).toContain("Storage settings are not available on this host.");
    expect(container.querySelector("#storage-worktrees")).toBeNull();
    expect(container.querySelector("#storage-worktrees-location")).toBeNull();
    expect(container.querySelectorAll('[role="switch"]')).toHaveLength(0);
  });

  it("surfaces inline error from P5-U2 WorktreeSettingsSection without crashing when update_settings answers not_available", async () => {
    const fake = new FakeHost(demoWorld(), { now: () => "2026-11-30T12:00:00.000Z" });
    const client = new HostClient(fake, { outbox: memoryStorage(), cache: null, demo: "test" });
    activeClient = client;
    wireCleanupPort(client);

    const container = await renderStorageScreen(client);

    vi.spyOn(client, "updateStorageCleanupSettings").mockResolvedValue({
      type: "command_result",
      reqId: "req-1",
      ok: false,
      error: {
        code: "not_available" as never,
        reason: "not_available",
        message: "Storage cleanup settings are not available.",
        retryable: false,
      },
    });

    const unchangedSwitch = container.querySelector<HTMLElement>(
      '[role="switch"][aria-label="Delete unchanged worktrees"]',
    );
    expect(unchangedSwitch).not.toBeNull();
    expect(unchangedSwitch?.getAttribute("aria-checked")).toBe("false");

    await act(async () => {
      unchangedSwitch?.click();
    });
    await flushUi();

    expect(container.textContent).toContain("Storage cleanup settings are not available.");
    expect(unchangedSwitch?.getAttribute("aria-checked")).toBe("false");
  });

  it("mounts P5-U2 live DiskUsageSection without duplicating Disk usage when host_status.disk is reported", async () => {
    const fake = new FakeHost(demoWorld(), { now: () => "2026-11-30T12:00:00.000Z" });
    const client = new HostClient(fake, { outbox: memoryStorage(), cache: null, demo: "test" });
    activeClient = client;
    wireCleanupPort(client);
    installDiskUsagePort({
      watch: (cb) => {
        cb({
          type: "host_status",
          subId: "test",
          pressure: {
            level: "ok",
            since: "2026-11-30T12:00:00.000Z",
            reasons: [],
            loadPerCore: null,
            eventLoopDelayMs: null,
          },
          disk: {
            level: "warning",
            since: "2026-11-30T12:00:00.000Z",
            availableBytes: 20_000_000_000,
            totalBytes: 100_000_000_000,
          },
          admission: { running: 0, waiting: 0, waitingThreadIds: [], maxRuns: null },
        });
        return () => {};
      },
    });

    const container = await renderStorageScreen(client);

    const diskSections = container.querySelectorAll("#storage-disk-usage");
    expect(diskSections).toHaveLength(1);
    expect(diskSections[0]?.textContent).toContain("Running low");
    expect(diskSections[0]?.textContent).toContain("Storage scanning is not available on this host yet.");
  });
});
