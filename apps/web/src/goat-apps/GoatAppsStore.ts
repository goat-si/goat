import { useSyncExternalStore } from "react";
import { composerDraftKeyForThread, NEW_THREAD_DRAFT_KEY } from "../composer/composerDraftStore.ts";
import { GOAT2_NEW_THREAD_DRAFT_ID } from "../newThreadDraft.ts";
import { parseScopedThreadKey } from "../scopedThreadKey.ts";
import {
  callAppsRpc, getGoatApp, installLocalApp, installGitHubApp, listGoatApps, publishPrepareApp, remixLocalApp,
  resolveAppsHttpTransport, setAppPermissions, uninstallGoatApp, updateAppSha, type AppsApiResult, type AppsHttpTransport,
} from "./appsApi.ts";
import { getAppComposerChips, subscribeAppComposerChips } from "./composerAppChips.ts";
import { installReleaseApp, updateReleaseApp, type ReleasePreview } from "./releaseApi.ts";
import type { BridgeChange, GoatAppPermissions, GoatAppRelease, SidebarItem, InstalledGoatApp, LocalRemixResult, PublishPrepareResult } from "./types.ts";
import { sidebarDeclaration, sidebarItems } from "./sidebarItems.ts";
import { isLevel2Runtime } from "./types.ts";
import "../i18n/groups/railMore.ts";
import { webT } from "../i18n/index.ts";

function parseSelectionPageSource(pageId: string): { readonly appId: string; readonly draftKey: string | null } | null {
  if (!pageId.startsWith("goat-app:")) return null;
  const rest = pageId.slice("goat-app:".length);
  const sep = rest.lastIndexOf(":");
  if (sep <= 0 || sep === rest.length - 1) return null;
  const place = rest.slice(0, sep);
  const appId = rest.slice(sep + 1);
  if (place === "apps-page") return { appId, draftKey: null };
  const thread = parseScopedThreadKey(place)?.threadId ?? null;
  const draftKey = composerDraftKeyForThread(thread === GOAT2_NEW_THREAD_DRAFT_ID ? null : thread);
  return { appId, draftKey };
}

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
  readonly permissionsOpenByPage: Readonly<Record<string, boolean>>;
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
  permissionsOpenByPage: Object.freeze({}),
  agreed: new Map(),
});

/** The list is one read of a small database. A host that needs longer is taken for one that does not answer. */
const LIST_PATIENCE_MS = 10_000;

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
  private readonly selectionChipSources = new Map<string, { readonly appId: string; readonly draftKey: string | null }>();
  get generation() { return this.owner; }
  private snapshot: GoatAppsStoreSnapshot = INITIAL_SNAPSHOT;
  private readonly listeners = new Set<() => void>();
  private loadingPromise: Promise<void> | null = null;
  /** Whether the list was asked for again while it was on its way, because the connection came back for example. */
  private isAskedAgain = false;

  constructor() {
    subscribeAppComposerChips(() => this.reconcileSelectionChips());
  }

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
    if (this.loadingPromise) {
      this.isAskedAgain = true;
      return this.loadingPromise;
    }
    const generation = this.owner;
    this.changed.clear();
    this.isAskedAgain = false;
    this.set({ loading: true, error: null });
    const patience = new AbortController();
    const timer = setTimeout(() => { patience.abort(); }, LIST_PATIENCE_MS);
    let isToRepeat = false;
    this.loadingPromise = listGoatApps(transport, patience.signal)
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
          return;
        }
        // Without a first list there is nothing to show, and nothing else asks for it.
        const isLate = patience.signal.aborted;
        isToRepeat = this.isAskedAgain || (isLate && !this.snapshot.loaded);
        if (!isToRepeat) this.set({ loaded: true, loading: false, error: isLate ? "The GOAT host did not answer in time." : res.message });
      })
      .finally(() => {
        clearTimeout(timer);
        if (generation !== this.owner) return;
        this.loadingPromise = null;
        this.changed.clear();
        // What waits for the list goes on waiting.
        if (isToRepeat) return this.refresh(transport);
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
    input: (({ repoUrl: string } & ({ commitSha: string; bundleId?: string | undefined } | (GoatAppRelease & { bundleId: string }))) |
      { path: string; bundleId?: string | undefined; updateDiffId?: string | undefined; isNew?: boolean | undefined }) & { acceptSidecarConsent?: boolean | undefined },
    transport = resolveAppsHttpTransport(),
    agreed = false,
  ): Promise<InstalledResult> {
    const generation = this.owner;
    const res = await ("path" in input ? installLocalApp(input, transport) : "tag" in input ? installReleaseApp(input, transport) : installGitHubApp(input, transport));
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
    this.show(app, agreed);
    if (!input.acceptSidecarConsent || !isLevel2Runtime(app.manifest.runtime)) return res;
    if (!input.bundleId || input.bundleId !== app.bundleId) {
      return { ok: false, code: "bundle_changed", message: webT("rail.more.sidebar.error") };
    }
    return generation === this.owner ? this.approveSidecarConsent(app.manifest.id, input.bundleId, agreed, transport) : stale;
  }

  approveSidecarConsent(appId: string, bundleId: string | undefined, agreed: boolean, transport?: AppsHttpTransport | null) {
    return this.update(appId, setAppPermissions(appId, { sidecarConsent: true, bundleId }, transport), true, agreed);
  }

  updateSha(appId: string, commitSha: string, agreed = false, transport?: AppsHttpTransport | null) {
    return this.update(appId, updateAppSha({ appId, commitSha }, transport), false, agreed);
  }

  /** The person agreed to this preview. */
  updateRelease(appId: string, preview: ReleasePreview, transport?: AppsHttpTransport | null) {
    return this.update(appId, updateReleaseApp(appId, preview, transport), false, true);
  }

  /** Shows on the Apps page why something did not begin. */
  refused<T extends { readonly ok: false; readonly message: string }>(res: T): T {
    this.set({ error: res.message });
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
      const nextChips = this.prunePageRecord(this.snapshot.lastSelectionChipByPage, (pageId) => pageId.endsWith(`:${appId}`));
      const nextPerms = this.prunePageRecord(this.snapshot.permissionsOpenByPage, (pageId) => pageId.endsWith(`:${appId}`));
      for (const pageId of [...this.selectionChipSources.keys()]) {
        if (pageId.endsWith(`:${appId}`)) this.selectionChipSources.delete(pageId);
      }
      this.set({
        error: null,
        installed: this.snapshot.installed.filter(a => a.manifest.id !== appId),
        ...(nextChips !== this.snapshot.lastSelectionChipByPage ? { lastSelectionChipByPage: nextChips } : {}),
        ...(nextPerms !== this.snapshot.permissionsOpenByPage ? { permissionsOpenByPage: nextPerms } : {}),
      });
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
    const fullTabPageId = `goat-app:apps-page:${appId}`;
    this.selectionChipSources.delete(fullTabPageId);
    const nextChips = this.prunePageRecord(this.snapshot.lastSelectionChipByPage, (pageId) => pageId === fullTabPageId);
    this.set({
      openTabIds: Object.freeze(openTabIds),
      activeTabId,
      ...(nextChips !== this.snapshot.lastSelectionChipByPage ? { lastSelectionChipByPage: nextChips } : {}),
    });
  }

  showHub(): void {
    this.set({ activeTabId: null });
  }

  togglePermissionsOpen(pageId: string): void {
    this.setPermissionsOpen(pageId, !this.snapshot.permissionsOpenByPage[pageId]);
  }

  setPermissionsOpen(pageId: string, open: boolean): void {
    const current = this.snapshot.permissionsOpenByPage[pageId] === true;
    if (current === open) return;
    if (open) {
      this.set({
        permissionsOpenByPage: Object.freeze({ ...this.snapshot.permissionsOpenByPage, [pageId]: true }),
      });
    } else {
      const next = this.prunePageRecord(this.snapshot.permissionsOpenByPage, (key) => key === pageId);
      this.set({ permissionsOpenByPage: next });
    }
  }

  noteSelectionChip(pageId: string, label: string, summary?: string): void {
    const parsed = parseSelectionPageSource(pageId);
    if (parsed) {
      const hasMatch = (draftKey: string) =>
        getAppComposerChips(draftKey).some((chip) => chip.appId === parsed.appId && chip.label === label);
      if (parsed.draftKey !== null && hasMatch(parsed.draftKey)) {
        this.selectionChipSources.set(pageId, parsed);
      } else if (hasMatch(NEW_THREAD_DRAFT_KEY)) {
        this.selectionChipSources.set(pageId, { appId: parsed.appId, draftKey: NEW_THREAD_DRAFT_KEY });
      } else if (parsed.draftKey === null) {
        this.selectionChipSources.set(pageId, parsed);
      } else {
        this.selectionChipSources.delete(pageId);
      }
    }
    this.set({
      lastSelectionChipByPage: Object.freeze({
        ...this.snapshot.lastSelectionChipByPage,
        [pageId]: { label, ...(summary ? { summary } : {}) },
      }),
    });
  }

  clearSelectionChip(pageId: string): void {
    this.selectionChipSources.delete(pageId);
    if (!(pageId in this.snapshot.lastSelectionChipByPage)) return;
    const next = this.prunePageRecord(this.snapshot.lastSelectionChipByPage, (key) => key === pageId);
    this.set({ lastSelectionChipByPage: next });
  }

  private prunePageRecord<T>(
    record: Readonly<Record<string, T>>,
    shouldDrop: (pageId: string) => boolean,
  ): Readonly<Record<string, T>> {
    let changed = false;
    const next: Record<string, T> = {};
    for (const [key, value] of Object.entries(record)) {
      if (shouldDrop(key)) changed = true;
      else next[key] = value;
    }
    return changed ? Object.freeze(next) : record;
  }

  private reconcileSelectionChips(): void {
    if (this.selectionChipSources.size === 0) return;
    const toDrop = new Set<string>();
    for (const [pageId, source] of this.selectionChipSources) {
      const entry = this.snapshot.lastSelectionChipByPage[pageId];
      if (!entry) {
        this.selectionChipSources.delete(pageId);
        continue;
      }
      if (source.draftKey !== null) {
        const stillAttached = getAppComposerChips(source.draftKey).some(
          (chip) => chip.appId === source.appId && chip.label === entry.label,
        );
        if (!stillAttached) toDrop.add(pageId);
      } else {
        toDrop.add(pageId);
      }
    }
    if (toDrop.size === 0) return;
    for (const pageId of toDrop) this.selectionChipSources.delete(pageId);
    const next = this.prunePageRecord(this.snapshot.lastSelectionChipByPage, (key) => toDrop.has(key));
    if (next !== this.snapshot.lastSelectionChipByPage) {
      this.set({ lastSelectionChipByPage: next });
    }
  }

  reset(): void {
    this.owner++;
    this.pending.length = 0;
    this.changed.clear();
    this.listed = 0;
    this.removed.clear();
    this.selectionChipSources.clear();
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

export function useGoatAppPermissionsOpen(pageId: string): boolean {
  return useSyncExternalStore(
    goatAppsStore.subscribe,
    () => goatAppsStore.getSnapshot().permissionsOpenByPage[pageId] === true,
    () => false,
  );
}
