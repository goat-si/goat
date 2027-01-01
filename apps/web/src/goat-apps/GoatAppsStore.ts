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

/** An agent needs the page of an app, or wants it closed. */
export interface AppPageRequest {
  /** What the host calls it. An older host gives no name and no thread. */
  readonly request: string | null;
  readonly app: InstalledGoatApp;
  readonly threadId: string | null;
  readonly open: boolean;
  /** The agent wants the person to see it, and does not only need it for a call. */
  readonly show: boolean;
}

export interface GoatAppsStoreSnapshot {
  /** The row of an app that was chosen last, and the place of the page that shows it. */
  readonly selection?: { readonly appId: string; readonly place: string; readonly item: SidebarItem; readonly seq: number } | undefined;
  readonly loaded: boolean;
  /** Whether the host knows which thread a page belongs to. */
  readonly hostKnowsThreads: boolean;
  readonly loading: boolean;
  readonly error: string | null;
  readonly installed: readonly InstalledGoatApp[];
  readonly openTabIds: readonly string[];
  readonly activeTabId: string | null;
  readonly lastSelectionChipByPage: Readonly<Record<string, { readonly label: string; readonly summary?: string }>>;
  /** By app, the revision of the last change for which the person agreed that an open page loads again. */
  readonly agreed: ReadonlyMap<string, number>;
}

const INITIAL_SNAPSHOT: GoatAppsStoreSnapshot = Object.freeze({
  loaded: false,
  hostKnowsThreads: false,
  loading: false,
  error: null,
  installed: Object.freeze([]),
  openTabIds: Object.freeze([]),
  activeTabId: null,
  lastSelectionChipByPage: Object.freeze({}),
  agreed: new Map(),
});

class GoatAppsStore {
  private owner = 0;
  private pending: unknown[] = [];
  /** Answers the agents that need a page, while a workspace is there to have it in. */
  onPageRequest: ((request: AppPageRequest) => void) | null = null;
  /** Requests for an app that this window did not know, which looks only once for it. */
  private readonly asked = new WeakSet<object>();
  /** What the host said about single apps while a list was on its way. No app: it was removed. */
  private changed = new Map<string, { readonly app?: InstalledGoatApp; readonly revision: number | undefined }>();
  /** The revision of the list on screen, and that of each removal from this window. */
  private listed = 0;
  private readonly removed = new Map<string, number>();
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
      // An open tab stays when its app changes to a version without a page, so that nobody loses what they typed there.
      const visible = new Set(patch.installed.map(a => a.manifest).filter(m => m.ui || next.openTabIds.includes(m.id)).map(m => m.id));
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
          const { apps, revision, threads } = res.value;
          const merged = new Map(apps.map(app => [app.manifest.id, app]));
          // The list can be from an earlier moment, although it came last. An older host gives no revisions.
          for (const [id, change] of this.changed) {
            if ((change.revision ?? Infinity) <= (revision ?? 0)) continue;
            if (change.app) merged.set(id, change.app);
            else merged.delete(id);
          }
          this.listed = revision ?? 0;
          this.set({ loaded: true, loading: false, error: null, hostKnowsThreads: threads, installed: [...merged.values()] });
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

  private find(appId: string) {
    return this.snapshot.installed.find(a => a.manifest.id === appId);
  }

  private replace(app: InstalledGoatApp, more: Partial<GoatAppsStoreSnapshot> = {}) {
    if (this.loadingPromise) this.changed.set(app.manifest.id, { app, revision: app.revision });
    this.set({ ...more, error: null, installed: this.snapshot.installed.map(a => a.manifest.id === app.manifest.id ? app : a) });
  }

  /** Whether this window knows something later about the app than an answer of this revision. An older host sends none. */
  private isOld(appId: string, revision = Infinity) {
    return revision < (this.find(appId)?.revision ?? Math.max(this.listed, this.removed.get(appId) ?? 0));
  }

  /** Shows what the host said about one app. `agreed`: a page that was open before this change loads again. */
  show(app: InstalledGoatApp, agreed = false): void {
    const { manifest: { id }, revision } = app;
    const yes = agreed && revision !== undefined && { agreed: new Map(this.snapshot.agreed).set(id, Math.max(revision, this.snapshot.agreed.get(id) ?? 0)) };
    // Both at once: a page that saw the yes with the app as it was before would load again and lose what was typed.
    if (this.find(id) && !this.isOld(id, revision)) this.replace(app, yes || {});
    else if (yes) this.set(yes);
  }

  /** `agreed` only when the person was asked about an open page before the request. */
  private async update(appId: string, request: Promise<InstalledResult>, sensitive = false, agreed = false): Promise<InstalledResult> {
    const generation = this.owner;
    const res = await request;
    if (generation !== this.owner) return stale;
    if (res.ok && res.value.manifest?.id !== appId) return stale;
    if (res.ok) this.show(res.value, agreed);
    else if (sensitive) return { ...res, message: webT("rail.more.sidebar.error") };
    else this.set({ error: res.message });
    return res;
  }

  refreshApp(appId: string, transport?: AppsHttpTransport | null) {
    return this.update(appId, getGoatApp(appId, transport));
  }

  configure(appId: string, { method, ...params }: BridgeChange, agreed = false) {
    return this.update(appId, callAppsRpc(method, { appId, ...params }, json => {
      const app = json.app as InstalledGoatApp | undefined;
      return app?.manifest?.id === appId && app.permissions && app.source ? app : undefined;
    }), true, agreed);
  }

  hostEvent(input: unknown) {
    if (!input || typeof input !== "object") return;
    const event = input as Record<string, unknown>;
    const pin = event.type === "goat_apps.pin_rail";
    // An older host does not say which thread asks, so its app gets a page that belongs to none.
    const older = event.type === "goat_apps.window";
    const page = older || event.type === "goat_apps.page";
    if (!pin && !page && event.type !== "goat_apps.sidebar" && event.type !== "goat_apps.changed") return;
    if (this.loadingPromise) {
      this.pending.push(input);
      return;
    }
    const app = this.snapshot.installed.find(a => a.manifest.id === event.appId);
    if (!app || event.type === "goat_apps.changed") {
      // An app can be asked for before this window has heard of it.
      if (page && !this.asked.has(input)) { this.asked.add(input); this.pending.push(input); }
      return void this.refresh();
    }
    if (page) {
      const text = (value: unknown) => typeof value === "string" ? value : null;
      if (app.manifest.ui) this.onPageRequest?.({ app, request: text(event.request), threadId: text(event.threadId), open: event.open === true, show: !older && event.show === true });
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

  selectItem(appId: string, place: string, item: SidebarItem) {
    this.set({ selection: { appId, place, item, seq: (this.snapshot.selection?.seq ?? 0) + 1 } });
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
    const { id } = app.manifest;
    // A place for a new app, unless it is gone already.
    const isNew = !this.find(id) && !this.isOld(id, app.revision);
    this.set({ loaded: true, error: null, ...(isNew && { installed: [app, ...this.snapshot.installed] }) });
    this.show(app);
    if (!input.acceptSidecarConsent || !isLevel2Runtime(app.manifest.runtime)) return res;
    if (!input.bundleId || input.bundleId !== app.bundleId) {
      return { ok: false, code: "bundle_changed", message: webT("rail.more.sidebar.error") };
    }
    return this.approveSidecarConsent(app.manifest.id, input.bundleId, false, transport);
  }

  approveSidecarConsent(appId: string, bundleId: string | undefined, agreed: boolean, transport?: AppsHttpTransport | null) {
    return this.update(appId, setAppPermissions(appId, { sidecarConsent: true, bundleId }, transport), true, agreed);
  }

  async updateSha(
    appId: string,
    commitSha: string,
    agreed = false,
    transport?: AppsHttpTransport | null,
  ): Promise<AppsApiResult<InstalledGoatApp>> {
    const generation = this.owner;
    const res = await updateAppSha({ appId, commitSha }, transport);
    if (generation !== this.owner) return stale;
    if (!res.ok) {
      this.set({ error: res.message });
      return res;
    }
    this.show(res.value, agreed);
    return res;
  }

  async uninstall(appId: string, transport?: AppsHttpTransport | null) {
    const generation = this.owner;
    const res = await uninstallGoatApp(appId, transport);
    if (generation !== this.owner) return stale;
    if (!res.ok) this.set({ error: res.message });
    // Otherwise the app was installed again meanwhile.
    else if (!this.isOld(appId, res.value.revision)) {
      this.removed.set(appId, res.value.revision ?? 0);
      if (this.loadingPromise) this.changed.set(appId, { revision: res.value.revision });
      this.closeTab(appId);
      this.set({ error: null, installed: this.snapshot.installed.filter(a => a.manifest.id !== appId) });
    }
    return res;
  }

  async updatePermissions(
    appId: string,
    permissions: Partial<Pick<GoatAppPermissions, "localAgent" | "bots" | "externalAcp" | "network">>,
    agreed: boolean,
    transport?: AppsHttpTransport | null,
  ): Promise<AppsApiResult<InstalledGoatApp>> {
    return this.update(appId, setAppPermissions(appId, { permissions }, transport), true, agreed);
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
    else if (res.value.app) this.show(res.value.app);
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

  /** `show`: the Apps page turns to this tab. */
  openTab(appId: string, show = true): void {
    const isOpen = this.snapshot.openTabIds.includes(appId);
    if (!isOpen && !this.snapshot.installed.some(a => a.manifest.id === appId && a.manifest.ui)) return;
    const openTabIds = isOpen ? this.snapshot.openTabIds : Object.freeze([...this.snapshot.openTabIds, appId]);
    this.set({ openTabIds, ...(show && { activeTabId: appId }) });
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

  noteSelectionChip(pageId: string, label: string, summary?: string): void {
    this.set({
      lastSelectionChipByPage: Object.freeze({
        ...this.snapshot.lastSelectionChipByPage,
        [pageId]: { label, ...(summary ? { summary } : {}) },
      }),
    });
  }

  reset(): void {
    this.owner++;
    this.pending.length = 0;
    this.changed.clear();
    this.listed = 0;
    this.removed.clear();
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
  pageId: string,
): { readonly label: string; readonly summary?: string } | null {
  return useSyncExternalStore(
    goatAppsStore.subscribe,
    () => goatAppsStore.getSnapshot().lastSelectionChipByPage[pageId] ?? null,
    () => null,
  );
}
