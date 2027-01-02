// The pages of apps that run in this window, each for one thread or for the Apps page. A page lives as long as its tab
// (rightPanelStore.ts, GoatAppsStore.openTabIds), its app and its thread, whether it is on screen or not, and within the
// limits of appPageLimits.ts, and then until it stored what was done in it last. GoatAppPages.tsx draws them in one fixed place, because an iframe that moves loads again.
import { create } from "zustand";
import { browserMemoryToneStore } from "../browser/browserMemoryPressure.ts";
import { BROWSER_REQUEST_GRACE_MS } from "../browser/browserWarmSet.ts";
import { useBrowserSurfaceStore } from "../browser/browserSurfaceStore.ts";
import type { HostClient } from "../host/client.ts";
import { cardsSettled } from "../host/store.ts";
import { cardsSubscribeOf } from "../lib/cardsSubscribe.ts";
import { goatAppSurface, goatAppSurfaceId } from "../rightPanelContentTabs.ts";
import { selectThreadRightPanelState, useRightPanelStore } from "../rightPanelStore.ts";
import { GOAT2_NEW_THREAD_DRAFT_ID } from "../newThreadDraft.ts";
import { parseScopedThreadKey } from "../scopedThreadKey.ts";
import { createKeptStore, keptPlace, keptStoreOf } from "../ui-state/keptText.ts";
import { appPageLimits, appPagesToEnd, MAX_APP_PAGES_OF_OLDER_HOST, type AppPageLimits, type AppPageUse } from "./appPageLimits.ts";
import { goatAppsStore } from "./GoatAppsStore.ts";
import { hasLostReach, reachOf, type InstalledGoatApp } from "./types.ts";
import type { LastChange, Unsaved } from "./unsavedInput.ts";

/** Where the full tabs of the Apps page are. Every other place is the key of a right panel. */
export const APPS_PAGE = "apps-page";
/** An archive can be undone. The terminals of the thread wait as long (thread_change.rs). */
export const ARCHIVE_GRACE_MS = 60_000;

/** How long a page that has to end goes on at most, and then an agent's close until it heard that something was not stored. */
const FINISH_MS = 4_000;
/** The host waits as long for a page that an agent closes (CLOSED in page.rs). */
const CLOSED_MS = 5_000;
/** How long an app may take to begin to store something, once it knows that nobody sees it any more. */
const BEGINS_MS = 300;
/** The page of an older host never confirms that it knows, and one that is stuck does not either. */
const HEARS_MS = 1_000;
/** A wait that nobody notices needs no word. */
const UNNOTICED_MS = 300;
/** When a host that did not answer hears again that a page goes on. A host that is started again is back within that time. */
const SAYS_AGAIN_MS = [0, 300, 1_000, 3_000, 10_000];

export interface AppPage {
  readonly id: string;
  readonly place: string;
  /** The thread of this host whose agents use the page. Null: no agent does, or it is the one of the Apps page. */
  readonly threadId: string | null;
  /** The app as the host had it when it opened the page on screen, and the number of that page here. */
  readonly app: InstalledGoatApp;
  readonly load: number;
}

interface EndedAppPage extends AppPage {
  readonly unsaved: Unsaved | "change";
  /** It was the tab on screen when the window was drawn again. */
  readonly wasShown?: boolean;
}

interface AppPagesState {
  readonly pages: Readonly<Record<string, AppPage>>;
  /** Pages that GOAT ended by itself, until their thread said so. */
  readonly ended: Readonly<Record<string, EndedAppPage>>;
  /** Pages that the person left just now. They are not drawn for a moment, so that they cannot take the focus back. */
  readonly left: Readonly<Record<string, number>>;
  /** Pages that came back from that. They had no area, and until an app fitted itself into it again the person does not see it. */
  readonly back: Readonly<Record<string, number>>;
  /** GOAT is about to update and waits for its apps. */
  readonly isSaving: boolean;
  /** How many changes of an app are under way that load its pages again. Nobody works in them until then, or it would be lost. */
  readonly changing: Readonly<Record<string, number>>;
}

/** Without the names that every object has, because an app can be called "constructor". */
const countsOf = (counts: Readonly<Record<string, number>> = {}): Record<string, number> => Object.assign(Object.create(null), counts);

export const useAppPages = create<AppPagesState>()(() => ({ pages: {}, ended: {}, left: {}, back: {}, isSaving: false, changing: countsOf() }));
const isChanging = (appId: string) => (useAppPages.getState().changing[appId] ?? 0) > 0;

export const appPageId = (place: string, appId: string) => "goat-app:" + place + ":" + appId;

/**
 * The version and the rights that a page was loaded with. The host ends the page when one of them changes.
 * With an older host, which gives no revisions, another order of the addresses counts too.
 */
export const pageKey = (app: InstalledGoatApp) => JSON.stringify([app.manifest.id, app.bundleId, app.source.commitSha, app.source.releaseTag, app.source.assetSha256,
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
  /** Until when it may still have to store something, and since when nothing else keeps it. */
  settlesAt: number;
  lastChange: LastChange;
  endingAt: number | null;
  /** Tells the host whether the page only finishes, which then gives it no more calls. */
  tellHost: ((finishing: boolean) => Promise<boolean | null>) | null;
  /** The page goes on, and the host did not hear it yet. It works for the person, and gets no calls until then. */
  isUnheard: boolean;
  /** Counts how often the page went on, so that only the last time speaks for it. */
  turn: number;
  /** Tells the page whether anybody sees it. Many apps store an open text field only once nobody does. */
  tellPage: ((hidden: boolean) => void) | null;
  /** Until when it may begin to store something because of that. */
  beginsBy: number;
  /** Tells the agent that closes the page that something was not stored. The page waits for it. */
  tellLost: (() => Promise<unknown>) | null;
  isTelling: boolean;
  /** The open panel showed it when its tab was closed. */
  wasShown: boolean;
}
const uses = new Map<string, Use>();
const newUse = (): Use => ({ pressedAt: 0, askedAt: Date.now(), usedAt: Date.now(), run: null, unsaved: "no", hadCard: false, archivedAt: null, isDead: false, isGone: false, settlesAt: 0, lastChange: "stored", endingAt: null, tellHost: null, isUnheard: false, turn: 0, tellPage: null, beginsBy: 0, tellLost: null, isTelling: false, wasShown: false });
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
  // A page that ends goes on then.
  if (use && use.endingAt !== null) settle();
  // An agent that asks shows that the host is there again.
  if (use?.isUnheard) void saysFinishing(id, use, false);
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
  if (use) Object.assign(use, { unsaved: "no", isDead: false, isGone: false, settlesAt: 0, lastChange: "stored" });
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

/** What the person may lose when the open pages of an app load again, in whatever thread they are. Null: none is open. */
export function unsavedInputOfApp(appId: string): Unsaved | null {
  const open = pagesOf(appId).map((use) => (use.lastChange === "refused" ? "yes" : use.unsaved));
  return open.find((each) => each === "yes") ?? open[0] ?? null;
}

const pagesOf = (appId: string) => Object.values(useAppPages.getState().pages).flatMap(({ id, app }) => (app.manifest.id === appId ? uses.get(id) ?? [] : []));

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

export function noteAppPageSettles(id: string, load: number, at: number, lastChange: LastChange): void {
  const use = uses.get(id);
  if (!use || !isLoaded(id, load)) return;
  Object.assign(use, { settlesAt: at, lastChange });
  if (use.endingAt !== null) settle();
}

export function noteAppPageHost(id: string, load: number, tellHost: (finishing: boolean) => Promise<boolean | null>): void {
  const use = uses.get(id);
  if (!use || !isLoaded(id, load)) return;
  use.tellHost = tellHost;
  if (use.endingAt !== null) void saysFinishing(id, use, true);
}

export function noteAppPageVisibility(id: string, load: number, tellPage: (hidden: boolean) => void): void {
  const use = uses.get(id);
  if (!use || !isLoaded(id, load)) return;
  use.tellPage = tellPage;
  if (use.endingAt !== null) hides(use);
}

export function noteAppPageHeard(id: string, load: number): void {
  const use = uses.get(id);
  if (!use || use.endingAt === null || !isLoaded(id, load)) return;
  use.beginsBy = Math.min(use.beginsBy, Date.now() + BEGINS_MS);
  settle();
}

/** An agent closes the page, and wants to hear when something was not stored. */
export function whenAppPageLoses(id: string, tellLost: () => Promise<unknown>): void {
  const use = uses.get(id);
  if (use) use.tellLost = tellLost;
}

/** A press may have changed something too. GOAT cannot see it, and nobody notices that a closed page waits for it. */
const PRESS_MS = 2_500;
function finishedAt({ isDead, settlesAt, pressedAt, beginsBy, endingAt, unsaved }: Use, now: number): number {
  if (isDead) return 0;
  // Words that are not stored yet may only wait for the page to hear that it is out of sight.
  const isToHear = endingAt === null && unsaved === "yes";
  return Math.min(Math.max(settlesAt, pressedAt + PRESS_MS, beginsBy, isToHear ? now + BEGINS_MS : 0), (endingAt ?? now) + FINISH_MS);
}

function hides(use: Use): void {
  use.beginsBy = Date.now() + (use.tellPage ? HEARS_MS : 0) + BEGINS_MS;
  use.tellPage?.(true);
}

/** Quiet means stored, or that there was nothing to store. An app that stores all the time is never quiet. */
const isStored = (use: Use, now: number) => use.lastChange === "stored" || (use.lastChange === "open" && use.settlesAt <= now);

function onlyFinishes(id: string, use: Use, now: number): void {
  if (use.endingAt !== null) return;
  use.endingAt = now;
  void saysFinishing(id, use, true);
  hides(use);
}

/** What a page that nothing keeps any more still does. It is out of sight then. */
function finishOf(id: string, now: number): "runs" | "stored" | "lost" {
  const use = uses.get(id);
  if (!use) return "stored";
  if (now < finishedAt(use, now)) {
    onlyFinishes(id, use, now);
    return "runs";
  }
  if (isStored(use, now)) return "stored";
  use.endingAt ??= now;
  const { tellLost } = use;
  if (tellLost) {
    Object.assign(use, { tellLost: null, isTelling: true });
    void tellLost().finally(() => { use.isTelling = false; settle(); });
  }
  return use.isTelling && now < use.endingAt + CLOSED_MS ? "runs" : "lost";
}

/** Somebody wants the page again before it ended. */
function goesOn(id: string, use: Use): void {
  Object.assign(use, { endingAt: null, beginsBy: 0, tellLost: null, isTelling: false, wasShown: false });
  use.tellPage?.(false);
  void saysFinishing(id, use, false);
}

/** Until the host heard it: it gives calls to a page that it does not know to be finishing, and none to one that goes on. */
async function saysFinishing(id: string, use: Use, finishing: boolean): Promise<void> {
  const turn = ++use.turn, load = useAppPages.getState().pages[id]?.load;
  // An agent that asks meanwhile must not start the other message, which would end this one.
  use.isUnheard = false;
  const isLast = () => use.turn === turn && (use.endingAt !== null) === finishing && useAppPages.getState().pages[id]?.load === load;
  for (const wait of SAYS_AGAIN_MS) {
    if (wait > 0) await new Promise((resolve) => setTimeout(resolve, wait));
    if (!isLast() || !use.tellHost) return;
    // A host that was started again has no such page until the page renewed its session. It says by its events when a page has ended.
    const isThere = await use.tellHost(finishing);
    if (!isLast()) return;
    use.isUnheard = !finishing && !isThere;
    if (isThere) return;
  }
}

/** The window goes: it was closed, or GOAT quits or updates. It can still stay after that. */
let isAway = false;
export const isWindowAway = () => isAway;

/** How long these pages still need at most. */
const neededBy = (pages: Iterable<Use>) => Math.max(0, ...[...pages].map((use) => finishedAt(use, Date.now()) - Date.now()));
const waits = (ms: number) => new Promise((resolve) => setTimeout(resolve, Math.min(ms, 50)));

/** The pages only store what was done in them last, and get no more calls, until the window ends or stays after all. */
async function finishWindow(): Promise<void> {
  isAway = true;
  settle();
  const from = Date.now();
  for (let left = neededBy(uses.values()); isAway && left > 0; left = neededBy(uses.values())) {
    // Seen only before an update, whose windows stay on screen until GOAT quits.
    if (Date.now() - from > UNNOTICED_MS) useAppPages.setState({ isSaving: true });
    await waits(left);
  }
  useAppPages.setState({ isSaving: false });
}

let session = goatAppsStore.generation;
// A change on the host before does not hold the pages of this one.
goatAppsStore.subscribe(() => {
  if (session === goatAppsStore.generation) return;
  session = goatAppsStore.generation;
  useAppPages.setState({ changing: countsOf() });
});

/** A change of an app that loads its pages again. They store first what was done in them last, and get no calls and no input until it is over. */
export async function storesBeforeChange<T>(appId: string, change: (isAllStored: boolean) => Promise<T>): Promise<T> {
  const counts = (by: number) => useAppPages.setState(({ changing }) => ({ changing: countsOf({ ...changing, [appId]: (changing[appId] ?? 0) + by }) }));
  const { generation } = goatAppsStore;
  counts(1);
  settle();
  try {
    // An older host still gives them calls, which must not hold this up.
    const until = Date.now() + FINISH_MS;
    for (let left = neededBy(pagesOf(appId)); left > 0 && Date.now() < until; left = neededBy(pagesOf(appId))) await waits(left);
    return await change(pagesOf(appId).every((use) => isStored(use, Date.now())));
  } finally {
    if (generation === goatAppsStore.generation) counts(-1);
    settle();
  }
}
/** The desktop app asks (finishWindows.ts). */
const beforeClose = (event: Event) => (event as CustomEvent<{ waits: Promise<void>[] }>).detail.waits.push(finishWindow());
// Also between two hosts, when no page is followed.
if (typeof window !== "undefined") window.addEventListener("goat2:shown-again", () => {
  isAway = false;
  settle();
});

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
  // A call can still reach a page that ends, and what it changes counts as much.
  if (use.endingAt !== null) use.endingAt = Date.now();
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

/** Gives an app a tab in a place and changes nothing of what the person sees there. `opens`: a panel that closed with its last tab opens again. */
export function giveAppTab(place: string, tab: { readonly appId: string; readonly title: string }, opens = false): void {
  if (place === APPS_PAGE) return goatAppsStore.openTab(tab.appId, false);
  const ref = parseScopedThreadKey(place);
  if (!ref) return;
  const surface = goatAppSurface(tab);
  useRightPanelStore.setState(({ byThreadKey }) => {
    const panel = selectThreadRightPanelState(byThreadKey, ref);
    if (panel.surfaces.some((entry) => entry.id === surface.id)) return {};
    return { byThreadKey: { ...byThreadKey, [place]: { ...panel, surfaces: [...panel.surfaces, surface], activeSurfaceId: panel.activeSurfaceId ?? surface.id, isOpen: panel.isOpen || (opens && panel.surfaces.length === 0) } } };
  });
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
    id: page.id, askedAt: use.askedAt, usedAt: use.usedAt, unsaved: use.lastChange === "refused" ? "yes" : use.unsaved, isThreadRunning,
    isBusy: isOnScreen || (activityByTabId[page.id] ?? 0) > 0,
    isUsedInTurn: use.run !== null && use.run === card?.activeRunId,
  };
}

/** One look at all pages, and what comes of it. */
interface Look {
  readonly now: number;
  pages: AppPagesState["pages"];
  ended: AppPagesState["ended"];
  /** Pages that only store what was done in them last. */
  readonly finishing: Set<string>;
  readonly lost: { readonly page: AppPage; readonly wasShown: boolean }[];
}

/** Ends a page whose tab, app or thread is gone, once it stored what was done in it last. */
function lookAtPlace(look: Look, page: AppPage): void {
  const { installed, loaded, agreed } = goatAppsStore.getSnapshot();
  const { id } = page.app.manifest;
  const app = installed.find((each) => each.manifest.id === id);
  const unsaved = unsavedInputOf(page.id);
  const isGone = isThreadGone(page, look.now);
  const hasPlace = app !== undefined && hasTab(page) && !isGone;
  // An app that is gone, or whose rights changed, ends its page at once.
  const end = !hasPlace && app !== undefined && pageKey(app) === pageKey(page.app) ? finishOf(page.id, look.now) : "stored";
  if (end === "runs") return void look.finishing.add(page.id);
  if (end === "lost") look.lost.push({ page, wasShown: uses.get(page.id)?.wasShown === true });
  const next = hasPlace ? afterChange(page, app, agreed.get(id) ?? 0) : null;
  const use = uses.get(page.id);
  if ((isAway || isChanging(id)) && next && use) {
    onlyFinishes(page.id, use, look.now);
    look.finishing.add(page.id);
  }
  if (next !== page) look.pages = next ? { ...look.pages, [page.id]: next } : without(look.pages, page.id);
  // Nobody was asked, so the thread has to say it.
  const wasAsked = (page.app.revision ?? Infinity) < (agreed.get(id) ?? 0);
  if (isGone || (unsaved === "yes" && (hasPlace ? next?.load !== page.load && !wasAsked : !loaded))) look.ended = { ...look.ended, [page.id]: { ...page, unsaved } };
}

function lookAtLimits(look: Look, inUse: readonly AppPageUse[], limits: AppPageLimits): void {
  const most = goatAppsStore.getSnapshot().hostKnowsThreads ? undefined : MAX_APP_PAGES_OF_OLDER_HOST;
  for (const id of appPagesToEnd(inUse, look.now, limits, most)) {
    const end = finishOf(id, look.now);
    if (end === "runs") {
      look.finishing.add(id);
      continue;
    }
    const page = look.pages[id];
    if (page) look.ended = { ...look.ended, [id]: { ...page, unsaved: end === "lost" ? "change" : unsavedInputOf(id) } };
    look.pages = without(look.pages, id);
  }
}

/** Pages of the Apps page that lost something, and then their tab with the list of apps. It comes back when the app is listed again. */
const withoutTab = new Set<string>();

const mayReturn = (page: EndedAppPage) => page.place === APPS_PAGE && (page.unsaved === "yes" || page.unsaved === "change");

/** Whether the person can still read it. Who closes a tab has read it. */
function isStillSaid(page: EndedAppPage): boolean {
  if (hasTab(page)) {
    withoutTab.delete(page.id);
    return true;
  }
  if (mayReturn(page) && !goatAppsStore.getSnapshot().loaded) withoutTab.add(page.id);
  return withoutTab.has(page.id);
}

function returnTabs(ended: AppPagesState["ended"]): void {
  for (const { id, app: { manifest }, wasShown } of Object.values(ended)) {
    const { loaded, installed, activeTabId } = goatAppsStore.getSnapshot();
    if (!loaded || !withoutTab.has(id) || !installed.some((each) => each.manifest.id === manifest.id)) continue;
    withoutTab.delete(id);
    goatAppsStore.openTab(manifest.id, wasShown === true && activeTabId === null);
  }
}

/** What was lost is said where it was. The tab comes back for it, or nobody would read it, unless its thread is gone. */
function show({ now, pages, ended, finishing, lost }: Look, before: AppPagesState): void {
  const told = lost.filter(({ page }) => !isThreadGone(page, now));
  let said = ended;
  for (const page of Object.values(ended)) if (!isStillSaid(page)) said = without(said, page.id);
  for (const one of lost) if (told.includes(one) || said[one.page.id]) said = { ...said, [one.page.id]: { ...one.page, unsaved: "change" } };
  for (const id of uses.keys()) if (!pages[id]) uses.delete(id);
  for (const [id, use] of uses) if (use.endingAt !== null && !finishing.has(id)) goesOn(id, use);
  isHeld = true;
  try {
    if (pages !== before.pages || said !== before.ended) useAppPages.setState({ pages, ended: said });
    for (const { page: { place, app }, wasShown } of told) giveAppTab(place, { appId: app.manifest.id, title: app.manifest.name }, wasShown);
    returnTabs(said);
  } finally {
    isHeld = false;
  }
}

let timer: ReturnType<typeof setTimeout> | undefined;

function looksAgain({ now, finishing }: Look, inUse: readonly AppPageUse[], limits: AppPageLimits): void {
  clearTimeout(timer);
  const undone = [...uses.values()].flatMap(({ archivedAt }) => (archivedAt === null ? [] : [archivedAt + ARCHIVE_GRACE_MS]));
  const idle = inUse.filter((use) => !use.isBusy).flatMap((use) => [use.usedAt + limits.idleMs, use.askedAt + BROWSER_REQUEST_GRACE_MS]);
  const finished = [...uses].flatMap(([id, use]) => (finishing.has(id) ? [use.isTelling ? (use.endingAt ?? now) + CLOSED_MS : finishedAt(use, now)] : []));
  const due = [...undone, ...idle, ...finished].filter((at) => at > now);
  if (due.length) timer = setTimeout(settle, Math.min(...due) - now + 1);
}

/** Ends the pages that have no reason to go on. */
function settle(): void {
  if (isHeld) return;
  const before = useAppPages.getState();
  const look: Look = { now: Date.now(), pages: before.pages, ended: before.ended, finishing: new Set(), lost: [] };
  for (const page of Object.values(before.pages)) lookAtPlace(look, page);
  const limits = appPageLimits(browserMemoryToneStore(client).getSnapshot());
  const inUse = Object.values(look.pages).filter(({ id }) => !look.finishing.has(id)).map(useOf);
  lookAtLimits(look, inUse, limits);
  show(look, before);
  looksAgain(look, inUse, limits);
}

/** What was not read yet when the window is drawn again waits with what the person typed elsewhere, so nobody else gets it. */
const UNREAD = keptPlace("app-pages-ended");
const withoutHost = createKeptStore<unknown>();

/** Follows what the pages depend on until the returned stop runs, which ends them all. */
export function startAppPages(host: HostClient | null): () => void {
  client = host;
  const kept = host ? keptStoreOf(host) : withoutHost;
  const unread = (kept.get(UNREAD) ?? {}) as AppPagesState["ended"];
  kept.update(UNREAD, () => undefined);
  withoutTab.clear();
  for (const page of Object.values(unread)) if (mayReturn(page) && !hasTab(page)) withoutTab.add(page.id);
  useAppPages.setState({ ended: unread });
  const memory = browserMemoryToneStore(host);
  const stops = [
    goatAppsStore.subscribe(settle),
    useRightPanelStore.subscribe((now, before) => {
      if (now.byThreadKey === before.byThreadKey) return;
      for (const page of Object.values(useAppPages.getState().pages)) {
        const panel = before.byThreadKey[page.place], use = uses.get(page.id);
        if (use && panel?.isOpen && panel.activeSurfaceId === goatAppSurfaceId(page.app.manifest.id) && !now.byThreadKey[page.place]?.isOpen && !hasTab(page)) use.wasShown = true;
      }
      settle();
    }),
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
  window.addEventListener("goat2:before-close", beforeClose);
  settle();
  return () => {
    window.removeEventListener("goat2:before-close", beforeClose);
    for (const stop of stops) stop();
    clearTimeout(timer);
    // The window draws everything again when its host started again. What was not stored is gone then, and the thread says so.
    const lost = Object.values(useAppPages.getState().pages).filter(({ id }) => unsavedInputOf(id) === "yes");
    uses.clear();
    const { activeTabId } = goatAppsStore.getSnapshot();
    const isShown = ({ place, app }: AppPage) => place === APPS_PAGE && app.manifest.id === activeTabId;
    const ended = { ...useAppPages.getState().ended, ...Object.fromEntries(lost.map((page) => [page.id, { ...page, unsaved: "yes" as const, wasShown: isShown(page) }])) };
    if (Object.keys(ended).length) kept.update(UNREAD, (earlier) => ({ ...(earlier as AppPagesState["ended"] | undefined), ...ended }));
    useAppPages.setState({ pages: {}, left: {}, back: {}, ended: {} });
    if (client === host) client = null;
  };
}
