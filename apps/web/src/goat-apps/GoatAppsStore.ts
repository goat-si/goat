import { useSyncExternalStore } from "react";
import {
  callAppsRpc, getGoatApp, installLocalApp, installGitHubApp, listGoatApps, publishPrepareApp, remixLocalApp,
  resolveAppsHttpTransport, setAppPermissions, uninstallGoatApp, updateAppSha, type AppsApiResult, type AppsHttpTransport,
} from "./appsApi.ts";
import type { BridgeChange, GoatAppPermissions, SidebarItem, InstalledGoatApp, LocalRemixResult, PublishPrepareResult } from "./types.ts";
import { sidebarDeclaration, sidebarItems } from "./sidebarItems.ts";
import { isLevel2Runtime } from "./types.ts";
import "../i18n/groups/railMore.ts";
import { webT } from "../i18n/index.ts";

type InstalledResult = AppsApiResult<InstalledGoatApp>;
const stale = { ok: false, code: "aborted", message: "Request aborted." } as const;

/** An agent asks for an app to be shown, or closed. */
export type AppWindowRequest = { readonly app: InstalledGoatApp; readonly open: boolean; readonly slot: "tab" | "right_dock" };

export interface GoatAppsStoreSnapshot {
  readonly selection?: { readonly appId: string; readonly slot: "tab" | "right_dock"; readonly item: SidebarItem; readonly seq: number } | undefined;
  readonly loaded: boolean;
  readonly loading: boolean;
  readonly error: string | null;
  readonly installed: readonly InstalledGoatApp[];
  readonly openTabIds: readonly string[];
  readonly activeTabId: string | null;
  readonly lastSelectionChipByApp: Readonly<Record<string, { readonly label: string; readonly summary?: string }>>;
}

const INITIAL_SNAPSHOT: GoatAppsStoreSnapshot = Object.freeze({
  loaded: false,
  loading: false,
  error: null,
  installed: Object.freeze([]),
  openTabIds: Object.freeze([]),
  activeTabId: null,
  lastSelectionChipByApp: Object.freeze({}),
});

class GoatAppsStore {
  private owner = 0;
  private pending: unknown[] = [];
  /** Shows the apps that agents ask for, while a workspace is there to show them in. */
  onWindowRequest: ((request: AppWindowRequest) => void) | null = null;
  private changed = new Map<string, InstalledGoatApp | null>();
  /** The apps as the person changed them in this window, where an open page was agreed to load again. */
  private readonly agreed = new WeakSet<InstalledGoatApp>();
  isAgreed = (app: InstalledGoatApp) => this.agreed.has(app);
  get generation() { return this.owner; }
  private snapshot: GoatAppsStoreSnapshot = INITIAL_SNAPSHOT;
  private readonly listeners = new Set<() => void>();
  private loadingPromise: Promise<void> | null = null;

  subscribe = (listener: () => void): (() => void) => {
    this.listeners.add(listener);
    return () => { this.listeners.delete(listener); };
  };

  getSnapshot = (): GoatAppsStoreSnapshot => this.snapshot;

  private set(patch: Partial<GoatAppsStoreSnapshot>): void {
    const next = { ...this.snapshot, ...patch };
    if (patch.installed) {
      const old = new Map(this.snapshot.installed.map(a => [a.manifest.id, a]));
      next.installed = patch.installed.map(app => {
        const prior = old.get(app.manifest.id);
        if (!prior || prior === app) return app;
        const bundle = app.bundleId ?? app.source.commitSha;
        if (!bundle || bundle !== (prior.bundleId ?? prior.source.commitSha)) {
          if (next.selection?.appId === app.manifest.id) next.selection = undefined;
          return app;
        }
        return prior.sidebarItems && app.sidebarItems === undefined && sidebarDeclaration(app)
          ? { ...app, sidebarItems: prior.sidebarItems } : app;
      });
      const visible = new Set(patch.installed.filter(a => a.manifest.ui).map(a => a.manifest.id));
      next.openTabIds = next.openTabIds.filter(id => visible.has(id));
      if (next.activeTabId && !visible.has(next.activeTabId)) next.activeTabId = null;
      if (next.selection && !visible.has(next.selection.appId)) next.selection = undefined;
    }
    this.snapshot = next;
    for (const listener of this.listeners) listener();
  }

  async refresh(transport?: AppsHttpTransport | null): Promise<void> {
    if (this.loadingPromise) return this.loadingPromise;
    const generation = this.owner;
    this.changed.clear();
    this.set({ loading: true, error: null });
    this.loadingPromise = listGoatApps(transport)
      .then((res) => {
        if (generation !== this.owner) return;
        if (res.ok) {
          const merged = new Map(res.value.map(app => [app.manifest.id, app]));
          for (const [id, change] of this.changed) {
            if (change) merged.set(id, change);
            else merged.delete(id);
          }
          this.set({ loaded: true, loading: false, error: null, installed: [...merged.values()] });
        } else {
          this.set({ loaded: true, loading: false, error: res.message });
        }
      })
      .finally(() => {
        if (generation !== this.owner) return;
        this.loadingPromise = null;
        this.changed.clear();
        for (const frame of this.pending.splice(0)) this.hostEvent(frame);
      });
    return this.loadingPromise;
  }

  ensureLoaded(transport?: AppsHttpTransport | null): void {
    if (this.snapshot.loaded || this.snapshot.loading || this.loadingPromise) return;
    const generation = this.owner;
    queueMicrotask(() => {
      if (generation === this.owner && !this.snapshot.loaded && !this.snapshot.loading) {
        void this.refresh(transport);
      }
    });
  }

  private replace(app: InstalledGoatApp, agreed = false) {
    if (agreed) this.agreed.add(app);
    if (this.loadingPromise) this.changed.set(app.manifest.id, app);
    this.set({ error: null, installed: this.snapshot.installed.map(a => a.manifest.id === app.manifest.id ? app : a) });
  }

  private async update(appId: string, request: Promise<InstalledResult>, sensitive = false): Promise<InstalledResult> {
    const generation = this.owner;
    const res = await request;
    if (generation !== this.owner) return stale;
    if (res.ok && res.value.manifest?.id !== appId) return stale;
    if (res.ok) this.replace(res.value, sensitive);
    else if (sensitive) return { ...res, message: webT("rail.more.sidebar.error") };
    else this.set({ error: res.message });
    return res;
  }

  refreshApp(appId: string, transport?: AppsHttpTransport | null) {
    return this.update(appId, getGoatApp(appId, transport));
  }

  configure(appId: string, { method, ...params }: BridgeChange) {
    return this.update(appId, callAppsRpc(method, { appId, ...params }, json => {
      const app = json.app as InstalledGoatApp | undefined;
      return app?.manifest?.id === appId && app.permissions && app.source ? app : undefined;
    }), true);
  }

  hostEvent(input: unknown) {
    if (!input || typeof input !== "object") return;
    const event = input as Record<string, unknown>;
    const pin = event.type === "goat_apps.pin_rail";
    const window = event.type === "goat_apps.window";
    if (!pin && !window && event.type !== "goat_apps.sidebar" && event.type !== "goat_apps.changed") return;
    if (this.loadingPromise) {
      this.pending.push(input);
      return;
    }
    const app = this.snapshot.installed.find(a => a.manifest.id === event.appId);
    if (!app || event.type === "goat_apps.changed") return void this.refresh();
    if (window) {
      const slot = (event.slot ?? app.manifest.ui?.defaultSlot) === "tab" ? "tab" : "right_dock";
      if (app.manifest.ui) this.onWindowRequest?.({ app, open: event.open === true, slot });
      return;
    }
    const sidebar = event.slot === "sidebar" || event.type === "goat_apps.sidebar";
    if (typeof event.pinned === "boolean" && (sidebar || event.slot === "rail" || !event.slot)) {
      this.replace({ ...app, [sidebar ? "sidebarPinned" : "railPinned"]: event.pinned });
    }
    if (sidebar && event.items !== undefined) this.publish(app.manifest.id, event.items);
  }

  publish(appId: string, input: unknown) {
    const app = this.snapshot.installed.find(a => a.manifest.id === appId);
    const spec = app && sidebarDeclaration(app);
    const items = sidebarItems(input);
    if (!app || !spec || spec.mode === "micro_frame" || !items) return false;
    if (this.loadingPromise) {
      const owner = this.owner;
      const bundle = app.bundleId ?? app.source.commitSha;
      void this.loadingPromise.then(() => {
        const current = this.snapshot.installed.find(a => a.manifest.id === appId);
        if (this.owner === owner && current && bundle && bundle === (current.bundleId ?? current.source.commitSha)) this.publish(appId, items);
      });
    } else this.replace({ ...app, sidebarItems: items });
    return true;
  }

  selectItem(appId: string, slot: "tab" | "right_dock", item: SidebarItem) {
    this.set({ selection: { appId, slot, item, seq: (this.snapshot.selection?.seq ?? 0) + 1 } });
  }

  async install(
    input: ({ repoUrl: string; commitSha: string } | { path: string }) & {
      acceptSidecarConsent?: boolean | undefined;
      bundleId?: string | undefined;
    },
    transport = resolveAppsHttpTransport(),
  ): Promise<InstalledResult> {
    const generation = this.owner;
    const res = "path" in input ? await installLocalApp(input, transport) : await installGitHubApp(input, transport);
    if (generation !== this.owner) return stale;
    if (!res.ok) {
      this.set({ error: res.message });
      return res;
    }
    const app = res.value;
    if (this.loadingPromise) this.changed.set(app.manifest.id, app);
    this.set({ loaded: true, error: null, installed: [app, ...this.snapshot.installed.filter(a => a.manifest.id !== app.manifest.id)] });
    if (!input.acceptSidecarConsent || !isLevel2Runtime(app.manifest.runtime)) return res;
    if (!input.bundleId || input.bundleId !== app.bundleId) {
      return { ok: false, code: "bundle_changed", message: webT("rail.more.sidebar.error") };
    }
    return this.approveSidecarConsent(app.manifest.id, input.bundleId, transport);
  }

  approveSidecarConsent(appId: string, bundleId?: string, transport?: AppsHttpTransport | null) {
    return this.update(appId, setAppPermissions(appId, { sidecarConsent: true, bundleId }, transport), true);
  }

  async updateSha(
    appId: string,
    commitSha: string,
    transport?: AppsHttpTransport | null,
  ): Promise<AppsApiResult<InstalledGoatApp>> {
    const generation = this.owner;
    const res = await updateAppSha({ appId, commitSha }, transport);
    if (generation !== this.owner) return stale;
    if (!res.ok) {
      this.set({ error: res.message });
      return res;
    }
    this.replace(res.value, true);
    return res;
  }

  async uninstall(appId: string, transport?: AppsHttpTransport | null) {
    const generation = this.owner;
    const res = await uninstallGoatApp(appId, transport);
    if (generation !== this.owner) return stale;
    if (res.ok) {
      if (this.loadingPromise) this.changed.set(appId, null);
      this.closeTab(appId);
      this.set({ error: null, installed: this.snapshot.installed.filter(a => a.manifest.id !== appId) });
    } else this.set({ error: res.message });
    return res;
  }

  async updatePermissions(
    appId: string,
    permissions: Partial<Pick<GoatAppPermissions, "localAgent" | "bots" | "externalAcp" | "network">>,
    transport?: AppsHttpTransport | null,
  ): Promise<AppsApiResult<InstalledGoatApp>> {
    return this.update(appId, setAppPermissions(appId, { permissions }, transport), true);
  }

  async toggleRemix(
    appId: string,
    action: "enable" | "reset",
    transport?: AppsHttpTransport | null,
  ): Promise<AppsApiResult<{ readonly remix: LocalRemixResult; readonly app?: InstalledGoatApp | undefined }>> {
    const generation = this.owner;
    const res = await remixLocalApp(appId, action, transport);
    if (generation !== this.owner) return stale;
    if (!res.ok) this.set({ error: res.message });
    else if (res.value.app) this.replace(res.value.app, true);
    else await this.refresh(transport);
    return generation === this.owner ? res : stale;
  }

  async preparePublish(
    input: Parameters<typeof publishPrepareApp>[0],
    transport?: AppsHttpTransport | null,
  ): Promise<AppsApiResult<PublishPrepareResult>> {
    const generation = this.owner;
    const res = await publishPrepareApp(input, transport);
    return generation === this.owner ? res : stale;
  }

  openTab(appId: string): void {
    if (!this.snapshot.installed.some(a => a.manifest.id === appId && a.manifest.ui)) return;
    const openTabIds = this.snapshot.openTabIds.includes(appId)
      ? this.snapshot.openTabIds
      : Object.freeze([...this.snapshot.openTabIds, appId]);
    this.set({ openTabIds, activeTabId: appId });
  }

  closeTab(appId: string): void {
    const openTabIds = this.snapshot.openTabIds.filter((id) => id !== appId);
    const activeTabId =
      this.snapshot.activeTabId === appId ? (openTabIds[openTabIds.length - 1] ?? null) : this.snapshot.activeTabId;
    this.set({ openTabIds: Object.freeze(openTabIds), activeTabId });
  }

  showHub(): void {
    this.set({ activeTabId: null });
  }

  noteSelectionChip(appId: string, label: string, summary?: string): void {
    this.set({
      lastSelectionChipByApp: Object.freeze({
        ...this.snapshot.lastSelectionChipByApp,
        [appId]: { label, ...(summary ? { summary } : {}) },
      }),
    });
  }

  reset(): void {
    this.owner++;
    this.pending.length = 0;
    this.changed.clear();
    this.snapshot = INITIAL_SNAPSHOT;
    this.loadingPromise = null;
    for (const listener of this.listeners) listener();
  }
}

export const goatAppsStore = new GoatAppsStore();

export function useGoatAppsState(): GoatAppsStoreSnapshot {
  return useSyncExternalStore(
    goatAppsStore.subscribe,
    goatAppsStore.getSnapshot,
    goatAppsStore.getSnapshot,
  );
}

export function useGoatAppSelectionChip(
  appId: string,
): { readonly label: string; readonly summary?: string } | null {
  return useSyncExternalStore(
    goatAppsStore.subscribe,
    () => goatAppsStore.getSnapshot().lastSelectionChipByApp[appId] ?? null,
    () => null,
  );
}
