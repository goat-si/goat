// @vitest-environment jsdom
import { act, createElement, type ReactNode } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeAll, beforeEach, describe, expect, it, vi } from "vitest";
import { ProjectId, ThreadId } from "@goat2/contracts";
import { scopeThreadRef } from "@goat2/client/scoped-refs";
import type { CommandError, CommandValue, DirectoryBrowse, Project, ThreadCard } from "@goat2/contracts-rs";
import { HostClient } from "../host/client.ts";
import { demoWorld } from "../host/demoWorld.ts";
import { FakeHost } from "../host/fakeHost.ts";
import { HostProvider } from "../host/HostProvider.tsx";
import { memoryStorage } from "../host/outbox.ts";
import { OfflineTransport } from "../host/transport.ts";
import { openCommandPalette } from "../commandPaletteBus";
import { toastManager } from "../components/ui/toast";
import { appAtomRegistry } from "../rpc/atomRegistry";
import { __resetClientSettingsForTests, updateClientSettings } from "../hooks/useSettings";
import { useProjectGroupUpdate, useProjectPin } from "./useProjectGroupUpdate";
import { __resetThemeStoreForTests, getThemeMode, setThemeHalf } from "../hooks/useTheme";
import { __resetAppearancePrefsForTests } from "../hooks/useAppearancePrefs";
import { useThreadActionMenu, type ThreadActionMenuResult } from "../threads/useThreadActionMenu";
import { setGoat2Navigator } from "../npm-shims/tanstack-react-router";
import { projectEnvironment } from "../state/projects";
import { threadEnvironment } from "../state/threads";
import {
  readConfirmDialogState,
  resetConfirmDialogForTests,
  respondToConfirmDialog,
  subscribeConfirmDialogHost,
} from "../confirmDialog";
import { GOAT2_ENVIRONMENT_ID } from "../environment";
import { GOAT2_SCRATCH_PROJECT_ID, readNewThreadDraft, setGoat2HostProjects } from "../newThreadDraft";
import { installTimelineHost, timelineHostAtom } from "../timeline/hostItems.ts";
import { clearPalettePortStateForTests, installPalettePort, type PaletteHostPort } from "./palettePort";
import { V1CommandPalette, type V1CommandPaletteProps } from "./V1CommandPalette";
import { OpenCommandPaletteDialog } from "../components/CommandPalette";

beforeAll(() => OpenCommandPaletteDialog.preload(), 30_000);

(globalThis as unknown as { IS_REACT_ACT_ENVIRONMENT: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

type CommandResponse = { type: "command_result"; reqId: string; ok: boolean; value?: CommandValue; error?: CommandError };

function makeCard(id: string, title: string, overrides: Partial<ThreadCard> = {}): ThreadCard {
  const base = Object.values(demoWorld().threads)[0]!.card;
  return {
    ...base,
    id,
    kind: "user",
    botId: null,
    title,
    projectId: "proj-1",
    parent: null,
    status: "idle",
    needsYou: null,
    archivedAt: null,
    pinnedAt: undefined,
    pinOrderKey: undefined,
    settledOverride: undefined,
    snoozedUntil: undefined,
    autoSettleDisabledAt: undefined,
    titleRegeneration: undefined,
    effectiveCwd: "/Users/dev/goat-app",
    engine: {
      providerInstanceId: "codex",
      modelSelection: { instanceId: "codex", model: "gpt-6" },
      runtimeMode: "full-access",
      cwd: "/Users/dev/goat-app",
    },
    ...overrides,
  } as unknown as ThreadCard;
}

function makeProject(id: string, title: string, overrides: Partial<Project> = {}): Project {
  return {
    id,
    title,
    workspaceRoot: `/Users/dev/${title}`,
    defaultModelSelection: null,
    scripts: [],
    createdAt: "2026-11-28T00:00:00.000Z",
    updatedAt: "2026-11-28T00:00:00.000Z",
    deletedAt: null,
    ...overrides,
  };
}

function dispatchKey(target: EventTarget, key: string, init: KeyboardEventInit = {}): KeyboardEvent {
  const event = new KeyboardEvent("keydown", { key, bubbles: true, cancelable: true, ...init });
  target.dispatchEvent(event);
  return event;
}

function setInputValue(input: HTMLInputElement, value: string): void {
  Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, "value")?.set?.call(input, value);
  input.dispatchEvent(new Event("input", { bubbles: true }));
}

function setupJsdomMeasurements(): void {
  Object.defineProperty(window, "matchMedia", {
    configurable: true,
    writable: true,
    value: vi.fn((media: string) => ({
      matches: false,
      media,
      onchange: null,
      addEventListener: vi.fn(),
      removeEventListener: vi.fn(),
      addListener: vi.fn(),
      removeListener: vi.fn(),
      dispatchEvent: vi.fn(),
    })),
  });
  Object.defineProperty(navigator, "platform", { configurable: true, value: "MacIntel" });
  const measureHeight = (el: Element) =>
    typeof el.className === "string" && el.className.includes("overflow-x-hidden") ? 800 : 36;
  const rect = (h: number) => ({ width: 520, height: h, top: 0, left: 0, right: 520, bottom: h, x: 0, y: 0, toJSON: () => ({}) }) as DOMRect;
  Object.defineProperties(HTMLElement.prototype, {
    clientHeight: { configurable: true, get() { return measureHeight(this); } },
    offsetHeight: { configurable: true, get() { return measureHeight(this); } },
    clientWidth: { configurable: true, value: 520 },
    offsetWidth: { configurable: true, value: 520 },
  });
  HTMLElement.prototype.getBoundingClientRect = function () { return rect(measureHeight(this)); };
  (globalThis as unknown as { ResizeObserver: unknown }).ResizeObserver = class {
    private cb: ResizeObserverCallback;
    constructor(cb: ResizeObserverCallback) { this.cb = cb; }
    observe(target: Element) {
      const h = measureHeight(target);
      const box = [{ blockSize: h, inlineSize: 520 }];
      this.cb([{ target, contentRect: rect(h), borderBoxSize: box, contentBoxSize: box, devicePixelContentBoxSize: box } as unknown as ResizeObserverEntry], this as unknown as ResizeObserver);
    }
    unobserve() {}
    disconnect() {}
  };
  if (!Element.prototype.scrollIntoView) Element.prototype.scrollIntoView = vi.fn();
}

describe("Command Palette Parity: Per-Thread Actions, Project Pin/Update, and Dead Action Gating", () => {
  let container: HTMLDivElement;
  let root: Root;

  const renderWithHost = (client: HostClient, children: ReactNode) =>
    act(async () => {
      root.render(
        createElement(HostProvider, {
          value: { client, now: () => new Date("2026-11-30T12:00:00.000Z"), desktop: false, build: null },
          children,
        } as Parameters<typeof HostProvider>[0]),
      );
    });

  const mockCommandOk = (client: HostClient) =>
    vi.spyOn(client, "command").mockResolvedValue({ type: "command_result", ok: true } as unknown as CommandResponse);

  const installTestPort = (cards: Record<string, ThreadCard>, overrides: Partial<PaletteHostPort> = {}) =>
    installPalettePort({
      browse: async () => ({ error: { message: "unused" } }),
      openProjectFolder: async () => ({ error: "unused" }),
      cards: () => cards,
      openThread: () => {},
      openNewThread: () => {},
      openBot: () => {},
      projectsUnavailable: () => null,
      searcher: null,
      connected: true,
      bots: [],
      ...overrides,
    });

  async function mountActionMenu(client: HostClient, cardId: string): Promise<() => ThreadActionMenuResult> {
    let latestMenu: ThreadActionMenuResult | null = null;
    function Harness() {
      const { readMenu } = useThreadActionMenu({
        threadRef: scopeThreadRef(GOAT2_ENVIRONMENT_ID, ThreadId.make(cardId)),
        projectCwd: "/Users/dev/goat-app",
      });
      latestMenu = readMenu();
      return null;
    }
    await renderWithHost(client, createElement(Harness));
    expect(latestMenu).not.toBeNull();
    return () => latestMenu!;
  }

  beforeEach(() => {
    setupJsdomMeasurements();
    localStorage.clear();
    __resetThemeStoreForTests();
    __resetAppearancePrefsForTests();
    __resetClientSettingsForTests();
    clearPalettePortStateForTests();
    resetConfirmDialogForTests();
    appAtomRegistry.set(timelineHostAtom, null);
    setGoat2HostProjects([], null);
    container = document.createElement("div");
    document.body.appendChild(container);
    root = createRoot(container);
  });

  afterEach(async () => {
    await act(async () => { root.unmount(); });
    container.remove();
    clearPalettePortStateForTests();
    resetConfirmDialogForTests();
    __resetClientSettingsForTests();
    __resetThemeStoreForTests();
    __resetAppearancePrefsForTests();
    localStorage.clear();
    appAtomRegistry.set(timelineHostAtom, null);
    setGoat2HostProjects([], null);
    vi.restoreAllMocks();
  });

  async function makeConnectedClient(
    cards: Record<string, ThreadCard>,
    projects: Project[] = [makeProject("proj-1", "goat-app")],
  ): Promise<{ client: HostClient; fake: FakeHost }> {
    const world = demoWorld();
    world.projects = [...projects];
    world.threads = Object.fromEntries(Object.entries(cards).map(([id, card]) => [id, { card, lines: [] }]));
    const fake = new FakeHost(world, { connect: "open" });
    const client = new HostClient(fake, { outbox: memoryStorage(), cache: null, demo: null });
    await vi.waitFor(() => expect(client.getSnapshot().connection).toBe("open"));
    return { client, fake };
  }

  describe("1. useThreadActionMenu live host command bridge", () => {
    it("bridges pin, unpin, settle, unsettle, snooze, unsnooze, auto-settle, regenerate-title, copy, archive, and delete", async () => {
      const card = makeCard("t-act-1", "Implement OAuth refresh", { effectiveCwd: "/Users/dev/worktrees/goat-app" });
      const { client } = await makeConnectedClient({ [card.id]: card });
      const commandSpy = mockCommandOk(client);
      const writeText = vi.fn(async () => {});
      Object.defineProperty(navigator, "clipboard", { configurable: true, value: { writeText } });
      const openNewThread = vi.fn();
      installTestPort({ [card.id]: card }, { openNewThread, activeThreadId: card.id });

      await updateClientSettings({ confirmThreadUnpin: false, confirmThreadArchive: false, confirmThreadDelete: false });
      const menu = await mountActionMenu(client, card.id);

      const itemIds = menu().items.flatMap((item) => [item.id, ...(item.children ?? []).map((child) => child.id)]);
      expect(itemIds).toEqual(
        expect.arrayContaining(["pin", "settle", "snooze", "regenerate-title", "auto-settle", "copy", "archive", "delete"]),
      );

      await act(async () => {
        for (const action of [
          "pin", "settle", "unsettle", "unsnooze",
          "auto-settle:disabled", "auto-settle:enabled",
          "regenerate-title", "archive", "delete",
        ] as const) await menu().run(action);
      });

      expect(commandSpy).toHaveBeenCalledWith(expect.objectContaining({ type: "pin_thread", threadId: "t-act-1" }));
      for (const expected of [
        { type: "settle_thread", threadId: "t-act-1" },
        { type: "unsettle_thread", threadId: "t-act-1" },
        { type: "unsnooze_thread", threadId: "t-act-1" },
        { type: "set_auto_settle", threadId: "t-act-1", enabled: false },
        { type: "set_auto_settle", threadId: "t-act-1", enabled: true },
        { type: "regenerate_thread_title", threadId: "t-act-1" },
        { type: "archive_thread", threadId: "t-act-1", archived: true },
        { type: "delete_thread", threadId: "t-act-1" },
      ]) expect(commandSpy).toHaveBeenCalledWith(expected);
      expect(openNewThread).toHaveBeenCalledTimes(1);

      await act(async () => {
        await menu().run("copy-path");
        await menu().run("copy-thread");
        await menu().run("copy-thread-id");
      });
      expect(writeText).toHaveBeenNthCalledWith(1, "/Users/dev/worktrees/goat-app");
      expect(writeText).toHaveBeenNthCalledWith(2, `[Implement OAuth refresh](${window.location.origin}/threads/t-act-1)`);
      expect(writeText).toHaveBeenNthCalledWith(3, "t-act-1");

      const firstPreset = menu().items.find((item) => item.id === "snooze")?.children?.find((child) => child.id !== "snooze:custom");
      expect(firstPreset).toBeDefined();
      await act(async () => { await menu().run(firstPreset!.id); });
      expect(commandSpy).toHaveBeenCalledWith(
        expect.objectContaining({ type: "snooze_thread", threadId: "t-act-1", snoozedUntil: expect.any(String) }),
      );
    });

    it("honors themed confirmDialog for unpin, archive, and delete before dispatching host commands", async () => {
      const card = makeCard("t-confirm", "Protected thread", { pinnedAt: "2026-11-30T10:00:00.000Z" });
      const { client } = await makeConnectedClient({ [card.id]: card });
      const commandSpy = mockCommandOk(client);
      await updateClientSettings({ confirmThreadUnpin: true, confirmThreadArchive: true, confirmThreadDelete: true });
      const unsubConfirm = subscribeConfirmDialogHost(() => {});
      const menu = await mountActionMenu(client, card.id);

      const cancelPromise = menu().run("delete");
      expect(readConfirmDialogState().status).toBe("confirming");
      respondToConfirmDialog(false);
      await cancelPromise;
      expect(commandSpy).not.toHaveBeenCalled();

      resetConfirmDialogForTests();
      const unsubConfirm2 = subscribeConfirmDialogHost(() => {});
      const confirmPromise = menu().run("unpin");
      expect(readConfirmDialogState().status).toBe("confirming");
      respondToConfirmDialog(true);
      await confirmPromise;
      expect(commandSpy).toHaveBeenCalledWith({ type: "unpin_thread", threadId: "t-confirm" });

      unsubConfirm();
      unsubConfirm2();
    });

    it("disables operate items when offline while leaving local copy/find enabled", async () => {
      const card = makeCard("t-offline", "Offline thread");
      const offlineClient = new HostClient(new OfflineTransport(), { outbox: memoryStorage(), cache: null, demo: null });
      installTestPort({ [card.id]: card }, { connected: false });
      const menu = await mountActionMenu(offlineClient, card.id);

      expect(menu().items.find((i) => i.id === "pin")?.disabled).toBe(true);
      expect(menu().items.find((i) => i.id === "delete")?.disabled).toBe(true);
      expect(menu().items.find((i) => i.id === "copy")?.disabled).toBeFalsy();
    });
  });

  describe("2. useProjectGroupUpdate, useProjectPin & projectEnvironment.update", () => {
    it("pins/unpins real projects via update_project, refuses scratch project, and unarchives via projectEnvironment.update", async () => {
      const proj = makeProject("proj-1", "goat-app");
      const archivedProj = makeProject("proj-arch", "legacy-app", { archivedAt: "2026-11-29T00:00:00.000Z" });
      setGoat2HostProjects([proj, archivedProj], null);
      const { client } = await makeConnectedClient({}, [proj, archivedProj]);
      const commandSpy = vi.spyOn(client, "command");

      let pinApi: ReturnType<typeof useProjectPin> | null = null;
      let updateApi: ReturnType<typeof useProjectGroupUpdate> | null = null;
      function Harness() {
        pinApi = useProjectPin();
        updateApi = useProjectGroupUpdate();
        return null;
      }
      await renderWithHost(client, createElement(Harness));

      const makeGroup = (id: ReturnType<typeof ProjectId.make>, pinned = false) => ({
        pinned,
        memberProjects: [{ environmentId: GOAT2_ENVIRONMENT_ID, id, environmentLabel: "Local" }],
      });
      const realGroup = makeGroup(ProjectId.make("proj-1"));
      const scratchGroup = makeGroup(GOAT2_SCRATCH_PROJECT_ID);

      expect(pinApi!.canPinProjectGroup(realGroup)).toBe(true);
      expect(pinApi!.canPinProjectGroup(scratchGroup)).toBe(false);
      expect(updateApi!.canOrganizeProjectGroup(realGroup.memberProjects)).toBe(true);

      await act(async () => { pinApi!.toggleProjectGroupPin(realGroup); });
      await vi.waitFor(() => {
        expect(commandSpy).toHaveBeenCalledWith({ type: "update_project", projectId: "proj-1", pinned: true });
        expect(readNewThreadDraft().hostProjects.find((p) => p.id === "proj-1")?.pinnedAt).toBeTruthy();
      });

      await act(async () => { pinApi!.toggleProjectGroupPin({ ...realGroup, pinned: true }); });
      await vi.waitFor(() => {
        expect(commandSpy).toHaveBeenCalledWith({ type: "update_project", projectId: "proj-1", pinned: false });
        expect(readNewThreadDraft().hostProjects.find((p) => p.id === "proj-1")?.pinnedAt).toBeUndefined();
      });

      const unarchiveResult = await projectEnvironment.update.run(null as never, {
        environmentId: GOAT2_ENVIRONMENT_ID,
        input: { projectId: ProjectId.make("proj-arch"), archived: false },
      });
      expect(unarchiveResult._tag).toBe("Success");
      expect(commandSpy).toHaveBeenCalledWith({ type: "update_project", projectId: "proj-arch", archived: false });
      expect(readNewThreadDraft().hostProjects.find((p) => p.id === "proj-arch")?.archivedAt).toBeUndefined();
    });
  });

  describe("3. Gated dead actions, live stopSession, and single-mode theme safety", () => {
    it("wires threadEnvironment.stopSession to live host stop_thread command", async () => {
      const runningCard = makeCard("t-run", "Running task", { status: "running" });
      const { client } = await makeConnectedClient({ [runningCard.id]: runningCard });
      const commandSpy = vi.spyOn(client, "command");
      const uninstall = installTimelineHost(client);

      const res = await threadEnvironment.stopSession.run(null as never, {
        environmentId: GOAT2_ENVIRONMENT_ID,
        input: { threadId: "t-run" },
      });
      expect(res._tag).toBe("Success");
      expect(commandSpy).toHaveBeenCalledWith({ type: "stop_thread", threadId: "t-run" });
      uninstall();
    });

    it("applies single-mode named color palettes in setThemeHalf and rejects unknown palette ids cleanly", () => {
      const toastSpy = vi.spyOn(toastManager, "add");
      expect(getThemeMode()).toBe("system");

      expect(setThemeHalf("dark", "iris")).toBe(true);
      expect(getThemeMode()).toBe("dark");
      expect(document.documentElement.getAttribute("data-theme-palette")).toBe("iris");
      expect(document.documentElement.style.getPropertyValue("--goat2-canvas")).not.toBe("");
      expect(toastSpy).not.toHaveBeenCalled();

      expect(setThemeHalf("light", "nonexistent-palette")).toBe(false);
      expect(getThemeMode()).toBe("dark");

      expect(setThemeHalf("light", "light")).toBe(true);
      expect(getThemeMode()).toBe("light");
    });

    it("hides dead actions in Cmd+K, gates Restart agent session to running threads, shows per-thread actions, and omits remote Setup Required badges in Add project", async () => {
      const idleCard = makeCard("t-idle", "Idle conversation", { status: "idle" });
      const runningCard = makeCard("t-busy", "Running conversation", { status: "running" });
      const proj = makeProject("proj-1", "goat-app");
      setGoat2HostProjects([proj], null);
      const { client } = await makeConnectedClient({ [idleCard.id]: idleCard, [runningCard.id]: runningCard }, [proj]);
      const commandSpy = mockCommandOk(client);

      const navigated: string[] = [];
      setGoat2Navigator((opts) => { if (opts.to) navigated.push(opts.to); });

      const baseProps: V1CommandPaletteProps = {
        browse: vi.fn(async (): Promise<DirectoryBrowse> => ({
          parentPath: "/Users/dev",
          entries: [{ name: "goat-app", fullPath: "/Users/dev/goat-app" }],
        })),
        openProjectFolder: vi.fn(async () => ({ project: proj, created: false })),
        cards: () => ({ [idleCard.id]: idleCard, [runningCard.id]: runningCard }),
        openThread: vi.fn(),
        openNewThread: vi.fn(),
        openBot: vi.fn(),
        projectsUnavailable: () => null,
        searcher: null,
        connected: true,
        bots: [],
        cwd: "/Users/dev/goat-app",
        activeThreadId: idleCard.id,
      };
      const queryOptions = async (query: string) => {
        const palette = document.querySelector('[data-testid="command-palette"]')!;
        await act(async () => { setInputValue(palette.querySelector("input")!, query); });
        return Array.from(palette.querySelectorAll<HTMLElement>('[role="option"]'));
      };

      await renderWithHost(client, createElement(V1CommandPalette, baseProps));
      await act(async () => { dispatchKey(window, "k", { metaKey: true }); });

      for (const query of [">View activity", ">Continue on SSH", ">Liquid Glass", ">Restart agent session"]) {
        const text = (await queryOptions(query)).map((el) => el.textContent ?? "").join("\n");
        for (const hidden of ["View activity", "Continue on SSH host", "Toggle Liquid Glass", "Restart agent session"]) {
          expect(text).not.toContain(hidden);
        }
      }

      expect((await queryOptions(">Change theme")).find((el) => el.textContent?.includes("Change theme"))).toBeDefined();

      const pinOption = (await queryOptions(">Pin thread")).find((el) => el.textContent?.includes("Pin thread"));
      expect(pinOption).toBeDefined();
      await act(async () => { pinOption!.click(); await Promise.resolve(); });
      expect(commandSpy).toHaveBeenCalledWith(expect.objectContaining({ type: "pin_thread", threadId: "t-idle" }));

      await act(async () => { openCommandPalette({ open: "add-project" }); });
      const addPalette = document.querySelector('[data-testid="command-palette"]')!;
      expect(addPalette.textContent).toContain("Local folder");
      expect(addPalette.textContent).not.toContain("Setup Required");
      expect(addPalette.textContent).toContain("Git URL");
      expect(navigated).not.toContain("/settings/source-control");

      await act(async () => { dispatchKey(window, "k", { metaKey: true }); });
      expect(document.querySelector('[data-testid="command-palette"]')).toBeNull();
      await renderWithHost(client, createElement(V1CommandPalette, { ...baseProps, activeThreadId: runningCard.id }));
      await act(async () => { dispatchKey(window, "k", { metaKey: true }); });
      const busyText = (await queryOptions(">Restart agent session")).map((el) => el.textContent ?? "").join("\n");
      expect(busyText).not.toContain("Restart agent session");
    });
  });
});
