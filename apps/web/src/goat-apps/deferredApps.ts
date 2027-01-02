// The entry's side of GOAT Apps: the store, its API and every app view are the appsShell.tsx chunk. It loads after the
// first frame, or with the start route when apps were pinned last time, so their pins wait only for the host's list.
import { createElement, Fragment, useSyncExternalStore, type ComponentProps } from "react";
import { isHostedWeb } from "../hosted/hostedHttp.ts";
import type { Transport } from "../host/transport.ts";
import type { UiState } from "../ui-state/uiState.ts";
import type { GoatAppsStoreSnapshot } from "./GoatAppsStore.ts";
import type { AppsUi, RailAppsModel, SetUi } from "./railApps.tsx";

type AppsShell = typeof import("./appsShell.tsx").appsShell;

/** The hosted web reaches its host over Pen, where a host has no routes for apps, so it shows nothing of them. */
export const appsOffered = () => !isHostedWeb();

const PINNED_KEY = "goat2-apps-pinned";
type View = { readonly shell: AppsShell; readonly state: GoatAppsStoreSnapshot };
let view: View | null = null;
/** The view that the rail, and with it the whole workspace, draws again for: only what it shows of apps, and none at first. */
let railView: View | null = null;
let loading: Promise<AppsShell> | null = null;
/** The draft of the composer on screen, for apps that attach a chip without naming one. */
let activeDraftKey: string | null = null;
const listeners = new Set<() => void>();
const notify = () => { for (const listener of listeners) listener(); };

function show(shell: AppsShell): void {
  const state = shell.store.getSnapshot();
  view = { shell, state };
  const shown = railView?.state;
  if (shown ? shown.installed !== state.installed || shown.openTabIds !== state.openTabIds : state.installed.length > 0) railView = view;
  if (state.loaded && !state.error) rememberPins(state.installed.some((app) => app.railPinned || app.sidebarPinned));
  notify();
}

function rememberPins(pinned: boolean): void {
  try {
    if (pinned) localStorage.setItem(PINNED_KEY, "1");
    else localStorage.removeItem(PINNED_KEY);
  } catch {
    // Without storage the next start loads the chunk after its first frame.
  }
}

function load(): Promise<AppsShell> {
  loading ??= import("./appsShell.tsx").then(
    ({ appsShell }) => {
      appsShell.store.subscribe(() => show(appsShell));
      appsShell.chips.subscribeAppComposerChips(notify);
      if (activeDraftKey) appsShell.chips.setActiveComposerDraftKey(activeDraftKey);
      show(appsShell);
      return appsShell;
    },
    (error: unknown) => {
      loading = null;
      throw error;
    },
  );
  return loading;
}

export function preloadStartApps(ui: Pick<UiState, "railApps">): Promise<unknown> | null {
  try {
    return ui.railApps?.length || localStorage.getItem(PINNED_KEY) ? load() : null;
  } catch {
    return null;
  }
}

/** Follows the installed apps from now on. A chunk that did not load is fetched again when the host reconnects. */
export function followInstalledApps(transport: Transport | undefined, ui: AppsUi): () => void {
  if (!appsOffered()) return () => undefined;
  let stop: (() => void) | null = null;
  let ended = false;
  const start = (shell: AppsShell) => {
    if (!ended) stop ??= shell.follow(transport, ui);
  };
  const fetchShell = () => void load().then(start, () => undefined);
  if (view) start(view.shell);
  else fetchShell();
  const stopRetry = transport?.onState((state) => { if (state === "open" && !stop) fetchShell(); });
  return () => {
    ended = true;
    stopRetry?.();
    stop?.();
  };
}

const subscribe = (listener: () => void) => {
  listeners.add(listener);
  return () => { listeners.delete(listener); };
};
const readView = () => view;
const readRailView = () => railView;

export function useRailApps(ui: Pick<UiState, "railApps" | "threadId">, setUi: SetUi): RailAppsModel {
  const apps = useSyncExternalStore(subscribe, readRailView, readRailView);
  if (apps && appsOffered()) return apps.shell.railAppsModel(apps.state, ui, setUi);
  if (!appsOffered()) return { pinnedIds: [], pinnedIconIds: [], popoverProps: {}, addRailIcons: () => undefined };
  const pinnedIds = ui.railApps ?? [];
  return { pinnedIds, pinnedIconIds: [], popoverProps: { railApps: pinnedIds, onBrowseApps: () => setUi({ mode: "apps" }) }, addRailIcons: () => undefined };
}

export function DeferredSidebarApps(props: ComponentProps<AppsShell["SidebarApps"]>) {
  const apps = useSyncExternalStore(subscribe, readView, readView);
  return apps && appsOffered() && createElement(apps.shell.SidebarApps, props);
}

/** The running pages of apps, and the question before an update, in one place above every mode of the window. */
export function DeferredAppPages() {
  const apps = useSyncExternalStore(subscribe, readView, readView);
  return apps && appsOffered() && createElement(Fragment, null, createElement(apps.shell.GoatAppPages), createElement(apps.shell.ReleaseUpdateDialog));
}

const hasChips = (draftKey: string) => (view?.shell.chips.getAppComposerChips(draftKey).length ?? 0) > 0;

export function useHasAppChips(draftKey: string): boolean {
  const read = () => hasChips(draftKey);
  return useSyncExternalStore(subscribe, read, read);
}

/** The chips attached to a draft (null: the one on screen), above the message. */
export function DeferredAppChips({ draftKey }: { readonly draftKey: string | null }) {
  const apps = useSyncExternalStore(subscribe, readView, readView);
  const read = () => {
    const key = draftKey ?? activeDraftKey;
    return key && hasChips(key) ? key : null;
  };
  const shown = useSyncExternalStore(subscribe, read, read);
  return apps && shown && createElement(apps.shell.AppComposerChipStrip, { draftKey: shown });
}

export function setActiveAppDraft(draftKey: string): void {
  activeDraftKey = draftKey;
  view?.shell.chips.setActiveComposerDraftKey(draftKey);
}

/** The message with its draft's chips written above it, as it is sent. */
export function withAppChips(draftKey: string, message: string): string {
  if (!view || !hasChips(draftKey)) return message;
  const { chips } = view.shell;
  const block = chips.formatAppComposerChipsForSend(chips.getAppComposerChips(draftKey));
  return message.trim() ? block + "\n\n" + message : block;
}

export const clearAppChips = (draftKey: string) => view?.shell.chips.clearAppComposerChips(draftKey);
