// The pages of apps that run in this window, each for one thread or for the Apps page. A page lives as long as its tab
// (rightPanelStore.ts, GoatAppsStore.openTabIds), its app and its thread, whether it is on screen or not, and within the
// limits of appPageLimits.ts. GoatAppPages.tsx draws them in one fixed place, because an iframe that moves loads again.
import { create } from "zustand";
import { browserMemoryToneStore } from "../browser/browserMemoryPressure.ts";
import { BROWSER_REQUEST_GRACE_MS } from "../browser/browserWarmSet.ts";
import { useBrowserSurfaceStore } from "../browser/browserSurfaceStore.ts";
import type { HostClient } from "../host/client.ts";
import { cardsSettled } from "../host/store.ts";
import { cardsSubscribeOf } from "../lib/cardsSubscribe.ts";
import { goatAppSurfaceId } from "../rightPanelContentTabs.ts";
import { useRightPanelStore } from "../rightPanelStore.ts";
import { GOAT2_NEW_THREAD_DRAFT_ID } from "../newThreadDraft.ts";
import { parseScopedThreadKey } from "../scopedThreadKey.ts";
import { appPageLimits, appPagesToEnd, MAX_APP_PAGES_OF_OLDER_HOST, type AppPageUse } from "./appPageLimits.ts";
import { goatAppsStore } from "./GoatAppsStore.ts";
import { hasLostReach, reachOf, type InstalledGoatApp } from "./types.ts";
import type { Unsaved } from "./unsavedInput.ts";

/** Where the full tabs of the Apps page are. Every other place is the key of a right panel. */
export const APPS_PAGE = "apps-page";
/** An archive can be undone. The terminals of the thread wait as long (thread_change.rs). */
export const ARCHIVE_GRACE_MS = 60_000;

export interface AppPage {
  readonly id: string;
  readonly place: string;
  /** The thread of this host whose agents use the page. Null: no agent does, or it is the one of the Apps page. */
  readonly threadId: string | null;
  /** The app as the host had it when it opened the page on screen, and the number of that page here. */
  readonly app: InstalledGoatApp;
  readonly load: number;
}

interface AppPagesState {
  readonly pages: Readonly<Record<string, AppPage>>;
  /** Pages that GOAT ended by itself, until their thread said so. */
  readonly ended: Readonly<Record<string, AppPage & { readonly unsaved: Unsaved }>>;
  /** Pages that the person left just now. They are not drawn for a moment, so that they cannot take the focus back. */
  readonly left: Readonly<Record<string, number>>;
  /** Pages that came back from that. They had no area, and until an app fitted itself into it again the person does not see it. */
  readonly back: Readonly<Record<string, number>>;
}

export const useAppPages = create<AppPagesState>()(() => ({ pages: {}, ended: {}, left: {}, back: {} }));

export const appPageId = (place: string, appId: string) => "goat-app:" + place + ":" + appId;

/**
 * The version and the rights that a page was loaded with. The host ends the page when one of them changes.
 * With an older host, which gives no revisions, another order of the addresses counts too.
 */
export const pageKey = (app: InstalledGoatApp) => JSON.stringify([app.manifest.id, app.bundleId, app.source.commitSha,
  app.permissions.storage, app.permissions.composerChip, app.revision === undefined ? reachOf(app) : reachOf(app).toSorted(),
  app.sidecarConsentAccepted, Boolean(app.manifest.runtime.remoteMcp)]);

/** After a press Chromium lets a page take the focus for five seconds, also when the person is elsewhere by then. */
const MAY_FOCUS_MS = 5_500;

/** A few frames. */
const FITS_MS = 120;

function marks(what: "left" | "back", id: string, until: number): void {
  if (until <= Date.now()) return;
  useAppPages.setState((state) => ({ ...state, [what]: { ...state[what], [id]: until } }));
  // The person can have gone and come once more by then.
  setTimeout(() => useAppPages.setState((state) => (state[what][id] === until ? { ...state, [what]: without(state[what], id) } : state)), until - Date.now());
}

/** What is known of a page beside what is drawn of it. */
interface Use {
  pressedAt: number;
  askedAt: number;
  usedAt: number;
  run: unknown;
  unsaved: Unsaved;
  hadCard: boolean;
  archivedAt: number | null;
  /** The host ended it, and only another load brings it back. */
  isDead: boolean;
  /** Its document is gone too, so nobody can type into it. */
  isGone: boolean;
}
const uses = new Map<string, Use>();
const newUse = (): Use => ({ pressedAt: 0, askedAt: Date.now(), usedAt: Date.now(), run: null, unsaved: "no", hadCard: false, archivedAt: null, isDead: false, isGone: false });
let loads = 0;

type Cards = Readonly<Record<string, { readonly activeRunId?: unknown; readonly status?: string; readonly archivedAt?: string | null; readonly machine?: unknown } | undefined>>;
let client: HostClient | null = null;
const cards = (): Cards => (client?.getSnapshot().state.cards ?? {}) as Cards;
const threadOf = (place: string) => parseScopedThreadKey(place)?.threadId ?? null;

/** Gives an app its page in a place, unless it runs there. */
export function askForAppPage(place: string, appId: string): void {
  const id = appPageId(place, appId);
  const use = uses.get(id);
  if (use) use.askedAt = Date.now();
  if (useAppPages.getState().pages[id]) return;
  const app = goatAppsStore.getSnapshot().installed.find((each) => each.manifest.id === appId);
  if (!app?.manifest.ui) return;
  // The host knows whether the thread is there. This window may not have heard of it yet.
  const shown = threadOf(place);
  // ":" is in the key of a job, a cloud session and a thread of another machine, and never in the id of a thread here.
  const own = shown !== null && shown !== GOAT2_NEW_THREAD_DRAFT_ID && !shown.includes(":") ? shown : null;
  uses.set(id, newUse());
  const page = { id, place, threadId: own, app, load: ++loads };
  useAppPages.setState(({ pages }) => ({ pages: { ...pages, [id]: page } }));
}

function loadsAgain(id: string): void {
  const use = uses.get(id);
  if (use) Object.assign(use, { unsaved: "no", isDead: false, isGone: false });
}

/** Loads a page again with the app as it is now. */
export function reloadAppPage(id: string): void {
  const page = useAppPages.getState().pages[id];
  const app = goatAppsStore.getSnapshot().installed.find((each) => each.manifest.id === page?.app.manifest.id);
  if (!page || !app) return;
  loadsAgain(id);
  useAppPages.setState(({ pages }) => ({ pages: app.manifest.ui ? { ...pages, [id]: { ...page, app, load: ++loads } } : without(pages, id) }));
}

let isHeld = false;

/**
 * The app as the host opened this page with, which this window may not have heard of yet. The page and the list change in
 * one step: with only one of them changed, the page would seem to have lost or gained an address and load again.
 */
export function appPageOpened(id: string, load: number, app: InstalledGoatApp): void {
  isHeld = true;
  try {
    useAppPages.setState(({ pages }) => (pages[id]?.load === load ? { pages: { ...pages, [id]: { ...pages[id], app } } } : {}));
    goatAppsStore.show(app);
  } finally {
    isHeld = false;
  }
  settle();
}

export function forgetEndedAppPage(id: string): void {
  useAppPages.setState(({ ended }) => ({ ended: without(ended, id) }));
}

export const unsavedInputOf = (id: string): Unsaved => uses.get(id)?.unsaved ?? "no";

const isLoaded = (id: string, load: number) => useAppPages.getState().pages[id]?.load === load;

/** A write of the page before can still end after the page loaded again. It says nothing about the new one. */
export function noteUnsavedInput(id: string, load: number, unsaved: Unsaved): void {
  const use = uses.get(id);
  if (!use || use.isGone || !isLoaded(id, load)) return;
  if (unsaved !== "no") use.pressedAt = Date.now();
  use.unsaved = unsaved;
  use.usedAt = Date.now();
  if (unsaved === "no") settle();
}

/** The page is gone from the screen, because its document did not come or went. The thread says so when words went with it. */
export function noteAppPageFailed(id: string, load: number): void {
  const page = useAppPages.getState().pages[id];
  const use = uses.get(id);
  if (!page || !use || page.load !== load) return;
  if (use.unsaved === "yes") useAppPages.setState(({ ended }) => ({ ended: { ...ended, [id]: { ...page, unsaved: "yes" } } }));
  Object.assign(use, { unsaved: "no", isDead: true, isGone: true });
}

/** The page cannot answer any more: it left its own document, or the host ended it. */
export function noteAppPageDead(id: string, load: number): void {
  const use = uses.get(id);
  if (use && isLoaded(id, load)) use.isDead = true;
}

/** Whether a page is of no use to an agent, because its app changed or the host ended it. Loading it again helps. */
export function isAppPageOutdated(id: string): boolean {
  const page = useAppPages.getState().pages[id];
  const app = goatAppsStore.getSnapshot().installed.find((each) => each.manifest.id === page?.app.manifest.id);
  return page !== undefined && (uses.get(id)?.isDead === true || (app !== undefined && pageKey(app) !== pageKey(page.app)));
}

/** An agent's call reached the page. */
export function noteAppPageCall(id: string): void {
  const use = uses.get(id);
  const page = useAppPages.getState().pages[id];
  if (!use || !page) return;
  use.usedAt = Date.now();
  use.run = page.threadId ? cards()[page.threadId]?.activeRunId ?? null : null;
}

function without<T>(record: Readonly<Record<string, T>>, id: string): Readonly<Record<string, T>> {
  if (!(id in record)) return record;
  const { [id]: _gone, ...rest } = record;
  return rest;
}

function hasTab({ place, app }: AppPage): boolean {
  const { id } = app.manifest;
  if (place === APPS_PAGE) return goatAppsStore.getSnapshot().openTabIds.includes(id);
  return useRightPanelStore.getState().byThreadKey[place]?.surfaces.some((surface) => surface.id === goatAppSurfaceId(id)) ?? false;
}

/** Whether the thread of a page is deleted, or archived for so long that nobody undoes it. */
function isThreadGone(page: AppPage, now: number): boolean {
  const thread = threadOf(page.place);
  const card = thread === null ? undefined : cards()[thread];
  const use = uses.get(page.id);
  if (!use) return false;
  if (card) use.hadCard = true;
  use.archivedAt = card?.archivedAt ? use.archivedAt ?? now : null;
  if (use.archivedAt !== null) return now - use.archivedAt >= ARCHIVE_GRACE_MS;
  // While the window reads its threads again, none of them is there for a moment.
  return !card && use.hadCard && client !== null && cardsSettled(client.getSnapshot().state);
}

/** The page after its app changed. Null: it goes. */
function afterChange(page: AppPage, installed: InstalledGoatApp, agreed: number): AppPage | null {
  const changed = pageKey(page.app) !== pageKey(installed);
  // An older host gives no revisions and does not say what it opened a page with. There any difference counts.
  const lostReach = installed.revision === undefined ? String(reachOf(page.app)) !== String(reachOf(installed)) : hasLostReach(page.app, installed);
  // Someone else's change leaves the page and what was typed there. A page that lost an address goes at once.
  if (lostReach || (changed && (page.app.revision ?? Infinity) < agreed)) {
    loadsAgain(page.id);
    return installed.manifest.ui ? { ...page, app: installed, load: ++loads } : null;
  }
  // The page is right for this revision too, so nothing that was agreed to until now can load it again later.
  return !changed && page.app !== installed ? { ...page, app: installed } : page;
}

function useOf(page: AppPage): AppPageUse {
  const { byTabId, activityByTabId } = useBrowserSurfaceStore.getState();
  const use = uses.get(page.id) ?? newUse();
  const isOnScreen = byTabId[page.id]?.visible === true;
  if (isOnScreen) use.usedAt = Date.now();
  const thread = threadOf(page.place);
  const card = thread === null ? undefined : cards()[thread];
  const isThreadRunning = Boolean(card?.activeRunId) || card?.status === "running";
  return {
    id: page.id, askedAt: use.askedAt, usedAt: use.usedAt, unsaved: use.unsaved, isThreadRunning,
    isBusy: isOnScreen || (activityByTabId[page.id] ?? 0) > 0,
    isUsedInTurn: use.run !== null && use.run === card?.activeRunId,
  };
}

let timer: ReturnType<typeof setTimeout> | undefined;

/** Ends the pages that have no reason to go on. */
function settle(): void {
  if (isHeld) return;
  const { installed, loaded, agreed, hostKnowsThreads } = goatAppsStore.getSnapshot();
  const { pages: before, ended: endedBefore } = useAppPages.getState();
  let pages = before;
  let ended = endedBefore;
  const now = Date.now();
  for (const page of Object.values(before)) {
    const { id } = page.app.manifest;
    const app = installed.find((each) => each.manifest.id === id);
    const unsaved = unsavedInputOf(page.id);
    const isGone = isThreadGone(page, now);
    const hasPlace = app !== undefined && hasTab(page) && !isGone;
    const next = hasPlace ? afterChange(page, app, agreed.get(id) ?? 0) : null;
    if (next !== page) pages = next ? { ...pages, [page.id]: next } : without(pages, page.id);
    // Nobody was asked, so the thread has to say it.
    const wasAsked = (page.app.revision ?? Infinity) < (agreed.get(id) ?? 0);
    if (isGone || (unsaved === "yes" && (hasPlace ? next?.load !== page.load && !wasAsked : !loaded))) ended = { ...ended, [page.id]: { ...page, unsaved } };
  }
  const limits = appPageLimits(browserMemoryToneStore(client).getSnapshot());
  const inUse = Object.values(pages).map(useOf);
  for (const id of appPagesToEnd(inUse, now, limits, hostKnowsThreads ? undefined : MAX_APP_PAGES_OF_OLDER_HOST)) {
    const page = pages[id];
    if (page) ended = { ...ended, [id]: { ...page, unsaved: unsavedInputOf(id) } };
    pages = without(pages, id);
  }
  for (const page of Object.values(ended)) if (!hasTab(page)) ended = without(ended, page.id);
  for (const id of uses.keys()) if (!pages[id]) uses.delete(id);
  if (pages !== before || ended !== endedBefore) useAppPages.setState({ pages, ended });
  clearTimeout(timer);
  const undone = [...uses.values()].flatMap(({ archivedAt }) => (archivedAt === null ? [] : [archivedAt + ARCHIVE_GRACE_MS]));
  const idle = inUse.filter((use) => !use.isBusy).flatMap((use) => [use.usedAt + limits.idleMs, use.askedAt + BROWSER_REQUEST_GRACE_MS]);
  const due = [...undone, ...idle].filter((at) => at > now);
  if (due.length) timer = setTimeout(settle, Math.min(...due) - now + 1);
}

/** Follows what the pages depend on until the returned stop runs, which ends them all. */
export function startAppPages(host: HostClient | null): () => void {
  client = host;
  const memory = browserMemoryToneStore(host);
  const stops = [
    goatAppsStore.subscribe(settle),
    useRightPanelStore.subscribe((now, before) => { if (now.byThreadKey !== before.byThreadKey) settle(); }),
    useBrowserSurfaceStore.subscribe((now, before) => {
      let changed = false;
      for (const [id, use] of uses) {
        const left = before.byTabId[id]?.visible === true && !now.byTabId[id]?.visible;
        if (left) { use.usedAt = Date.now(); marks("left", id, use.pressedAt + MAY_FOCUS_MS); }
        else if (now.byTabId[id]?.visible && !before.byTabId[id]?.visible && useAppPages.getState().left[id] !== undefined) marks("back", id, Date.now() + FITS_MS);
        changed ||= left || now.byTabId[id]?.visible !== before.byTabId[id]?.visible || now.activityByTabId[id] !== before.activityByTabId[id];
      }
      if (changed) settle();
    }),
    useAppPages.subscribe((now, before) => { if (now.pages !== before.pages) settle(); }),
    memory.subscribe(settle),
    host ? cardsSubscribeOf(host)(settle) : () => undefined,
  ];
  settle();
  return () => {
    for (const stop of stops) stop();
    clearTimeout(timer);
    // The window draws everything again when its host started again. What was not stored is gone then, and the thread says so.
    const lost = Object.values(useAppPages.getState().pages).filter(({ id }) => unsavedInputOf(id) === "yes");
    uses.clear();
    useAppPages.setState(({ ended }) => ({ pages: {}, left: {}, back: {}, ended: { ...ended, ...Object.fromEntries(lost.map((page) => [page.id, { ...page, unsaved: "yes" as const }])) } }));
    if (client === host) client = null;
  };
}
