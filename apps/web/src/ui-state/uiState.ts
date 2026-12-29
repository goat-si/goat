// Local UI state (docs/structure/20_data.md ui-state.json: visits, read marks, pin order). Kept in
// localStorage until the host serves ui-state.json; never thread history.
import { useSyncExternalStore } from "react";
import { cloudThreadKey } from "@goat2/client";
import type { MachineRef } from "@goat2/contracts-rs";
import { capReadPositions, MAX_READ_POSITIONS } from "../threads/readState.ts";
import {
  moveGoat2RailDestination,
  resetGoat2RailPrefs,
  setGoat2RailDestinationShown,
  type Goat2RailDestinationId,
  type Goat2RailPrefs,
} from "../railPrefsEntry.ts";

/** A cloud session and the machine that holds it (null: this one). */
export interface CloudSessionRef { readonly id: string; readonly machine: MachineRef | null }

export interface UiState {
  mode: "bots" | "threads" | "settings" | "inbox" | "fleet" | "usage" | "routines" | "pulls" | "artifacts" | "media" | "terminals";
  /** Fleet's tab (Table, Devices, Routing, Analysis); Table by default. */
  fleetTab?: "table" | "devices" | "routing" | "analysis";
  botId: string;
  sidebarOpen: boolean;
  panelOpen: boolean;
  /** Worker thread open in the right panel (bot mode). */
  panelThreadId: string | null;
  /** Thread shown alongside a bot conversation. */
  splitThreadId?: string | null;
  /** Thread open in thread mode. */
  threadId: string | null;
  /** External job open in thread mode (external-jobs/): no thread is open then, so threadId is null. */
  externalJobId?: string | null;
  /** Cloud session open in thread mode (cloud-agents/): it is no thread of a host, so threadId is null then. */
  cloudSessionRef?: CloudSessionRef | null;
  /** Native agent open in the main column, scoped to its parent thread. */
  nativeAgent?: { parentThreadId: string; key: string } | null;
  pinned: string[];
  /** Bots added to the rail from "…" (the main bot is always there). */
  railBots: string[];
  /** Left rail destination order & visibility preferences (G23 Item D / destinationRail.logic.ts). */
  railPrefs?: { order: string[]; shown: string[]; hidden: string[] };
  /** No longer written (read state is readPositions); pruned to {} after a full card sync. */
  readMarks: Record<string, string>;
  /** Where this client last read each thread: its card's appliedSeq and latestAnswerExcerpt (threads/readState.ts). */
  readPositions?: Record<string, { seq: number; excerpt: string }>;
  /** A thread's latestAnswerExcerpt when first seen here, while the host keeps no read state (threads/readState.ts). */
  firstSeenAnswers?: Record<string, string>;
  /** This client's first full card sync happened: threads first seen after it start from no answer (readState.ts). */
  readBaselineDone?: boolean;
  /** The host keeps read state (it accepted a mark_read or flagged a card unread): its card.unread decides. */
  hostReadState?: boolean;
  /** Thread mode's Threads fold (docs/structure/72): collapsed by default, remembered per person (v1 settled shelf). */
  threadsFoldOpen?: boolean;
  /** Thread mode's Snoozed shelf (owner decision:04058a1b, v1 SNOOZED_SHELF_EXPANDED_KEY): collapsed by default. */
  snoozedShelfOpen?: boolean;
  /** Settings page path in settings mode (v1 SettingsPath, e.g. "/settings/providers") and its search (?instanceId=). */
  settingsPath?: string | undefined;
  settingsSearch?: Record<string, string> | undefined;
  /** Providers switched off from their detail page; they stay in the Providers list (providers/view.ts isAdded). */
  providersKeptOff?: string[];
  /** Providers removed from the list here (switched off; the wire has no delete) until added again. */
  providersHidden?: string[];
  /** A bot just made with New bot: the sidebar offers to pin it (one click, reversible) instead of pinning it silently. */
  pinSuggestion?: string | null;
  /** The bot chat a Connect Hub, Suggested or Settings link left from: kept for compatibility alongside returnContext. */
  returnTo?: BotReturnTarget | null;
  /** Universal return target captured automatically on entering Settings (or Routines from a bot) for 1-step Esc/back return. */
  returnContext?: SettingsReturnContext | null;
  /** Suggested cards (bot inspector) the person hid with Hide, by suggestion id. */
  hiddenBotSuggestions?: string[];
  /** The bot whose New routine opened Routines: its new-routine form opens bound to that bot's chat. Routines only. */
  routineDraftBotId?: string | null;
  /** The computer whose routines Routines shows (its node id); null or absent shows every computer's. */
  routinesMachineId?: string | null;
}

/** ':' cannot be part of a local thread id (goat2-client threadIdentity), so a job's key never names a thread. */
export const JOB_KEY_PREFIX = "external-job:";
/** The key of a cloud session: its sidebar row, its right panel and its draft. */
export const cloudSessionKey = (ref: CloudSessionRef): string => cloudThreadKey(ref.machine?.nodeId ?? null, ref.id);
/** Whose right panel shows in thread mode: the open thread's, job's or cloud session's, or New chat's (null). */
export const panelKeyOf = (ui: Pick<UiState, "threadId" | "externalJobId" | "cloudSessionRef">): string | null =>
  ui.cloudSessionRef ? cloudSessionKey(ui.cloudSessionRef) : ui.externalJobId ? JOB_KEY_PREFIX + ui.externalJobId : ui.threadId;
/** New chat shows only while nothing else is open in thread mode. */
export const isNewChatOpen = (ui: Pick<UiState, "mode" | "threadId" | "externalJobId" | "cloudSessionRef">): boolean =>
  ui.mode === "threads" && ui.threadId === null && !ui.externalJobId && !ui.cloudSessionRef;

/** Where the return banner leads: the bot chat the person was in. */
export interface BotReturnTarget {
  readonly botId: string;
}

/** Universal return context captured when entering Settings from any operating workspace. */
export interface SettingsReturnContext {
  readonly mode: Exclude<UiState["mode"], "settings">;
  readonly botId?: string | null;
  readonly threadId?: string | null;
  readonly externalJobId?: string | null;
  readonly cloudSessionRef?: CloudSessionRef | null;
  readonly fleetTab?: UiState["fleetTab"];
}

/** Capture the active operating workspace before transitioning into Settings. */
export function buildReturnContext(state: UiState): SettingsReturnContext | null {
  if (state.mode === "settings") return state.returnContext ?? null;
  return {
    mode: state.mode,
    ...(state.mode === "bots" ? { botId: state.botId } : {}),
    ...(state.mode === "threads" ? { threadId: state.threadId, ...(state.externalJobId ? { externalJobId: state.externalJobId } : {}), ...(state.cloudSessionRef ? { cloudSessionRef: state.cloudSessionRef } : {}) } : {}),
    ...(state.mode === "fleet" && state.fleetTab ? { fleetTab: state.fleetTab } : {}),
  };
}

/** Build the UiState patch that restores a previously captured returnContext in one step. */
export function buildReturnPatch(ctx: SettingsReturnContext | null | undefined): Partial<UiState> {
  const mode = ctx?.mode ?? "threads";
  return {
    mode,
    ...(ctx && mode === "threads" ? { threadId: ctx.threadId ?? null, externalJobId: ctx.externalJobId ?? null, cloudSessionRef: ctx.cloudSessionRef ?? null } : {}),
    ...(mode === "bots" ? { ...(ctx?.botId ? { botId: ctx.botId } : {}), panelThreadId: null } : {}),
    ...(mode === "fleet" && ctx?.fleetTab ? { fleetTab: ctx.fleetTab } : {}),
    returnContext: null,
    returnTo: null,
  };
}

/** Modes that keep a return target: the connection, fleet, and settings flows opened from a workspace. */
const RETURN_MODES: ReadonlySet<UiState["mode"]> = new Set(["settings", "routines", "fleet"]);

export const DEFAULT_UI: UiState = {
  mode: "bots", botId: "main", sidebarOpen: true, panelOpen: true, panelThreadId: null, threadId: null,
  pinned: [], railBots: [], readMarks: {},
};

/** Trailing debounce window for UiStore localStorage writes (P1-1: avoids sync serialization on every set()). */
export const UI_STORE_PERSIST_DEBOUNCE_MS = 300;

const pendingPersistByKey = new Map<string, () => void>();
let unloadBound = false;

function flushAllPendingUiStores(): void {
  for (const flush of [...pendingPersistByKey.values()]) flush();
}

function bindGlobalUnloadFlush(): void {
  if (unloadBound || typeof window === "undefined") return;
  unloadBound = true;
  window.addEventListener("pagehide", flushAllPendingUiStores);
  window.addEventListener("beforeunload", flushAllPendingUiStores);
}

type Listener = () => void;
export class UiStore {
  private state: UiState;
  private listeners = new Set<Listener>();
  private readonly key: string | null;
  private persistTimer: ReturnType<typeof setTimeout> | null = null;
  private persistDirty = false;
  constructor(initial: Partial<UiState>, key: string | null) {
    this.key = key;
    let saved: Partial<UiState> = {};
    if (key) {
      pendingPersistByKey.get(key)?.();
      try {
        saved = JSON.parse(localStorage.getItem(key) ?? "{}");
      } catch {
        saved = {};
      }
      if (saved.hostReadState === true && saved.readPositions) {
        const capped = capReadPositions(saved.readPositions, MAX_READ_POSITIONS);
        if (capped && capped !== saved.readPositions) saved = { ...saved, readPositions: capped };
      }
      if (saved.mode === "fleet") {
        const legacyTab = saved.fleetTab;
        const migratedPath = legacyTab === "devices" ? "/settings/devices" : "/settings/fleet";
        const migratedSearch =
          legacyTab === "routing" || legacyTab === "analysis"
            ? { ...(saved.settingsSearch ?? {}), tab: legacyTab }
            : saved.settingsSearch;
        saved = {
          ...saved,
          mode: "settings",
          settingsPath: migratedPath,
          ...(migratedSearch ? { settingsSearch: migratedSearch } : {}),
        };
      }
    }
    this.state = { ...DEFAULT_UI, ...saved, ...initial };
  }
  get = () => this.state;
  subscribe = (l: Listener) => { this.listeners.add(l); return () => { this.listeners.delete(l); }; };
  flush = () => {
    if (this.persistTimer !== null) {
      clearTimeout(this.persistTimer);
      this.persistTimer = null;
    }
    if (this.key && pendingPersistByKey.get(this.key) === this.flush) {
      pendingPersistByKey.delete(this.key);
    }
    if (!this.persistDirty || !this.key) return;
    this.persistDirty = false;
    try { localStorage.setItem(this.key, JSON.stringify(this.state)); } catch { /* ignore */ }
  };
  private schedulePersist(): void {
    if (!this.key) return;
    const prior = pendingPersistByKey.get(this.key);
    if (prior && prior !== this.flush) prior();
    this.persistDirty = true;
    bindGlobalUnloadFlush();
    pendingPersistByKey.set(this.key, this.flush);
    if (this.persistTimer !== null) clearTimeout(this.persistTimer);
    this.persistTimer = setTimeout(this.flush, UI_STORE_PERSIST_DEBOUNCE_MS);
  }
  set = (patch: Partial<UiState> | ((s: UiState) => Partial<UiState>)) => {
    const p = typeof patch === "function" ? patch(this.state) : patch;
    // Nothing to change: no write of the whole state, and nobody draws again.
    if (Object.keys(p).length === 0) return;
    const leavingThread = (p.threadId !== undefined && p.threadId !== this.state.threadId) || (p.mode !== undefined && p.mode !== this.state.mode);
    const enteringSettings = p.mode === "settings" && this.state.mode !== "settings" && p.returnContext === undefined;
    const capturedReturnContext = enteringSettings ? buildReturnContext(this.state) : undefined;
    // Going anywhere but Settings or Routines ends the return trip, so a later visit to Settings never offers a stale way back.
    const leavingReturnModes = p.mode !== undefined && !RETURN_MODES.has(p.mode);
    const leavingReturnFlow = leavingReturnModes && p.returnTo === undefined && this.state.returnTo != null;
    const clearingReturnContext = leavingReturnModes && p.returnContext === undefined && this.state.returnContext != null;
    // A bot's new-routine draft belongs to the visit that opened Routines; any other destination drops it.
    const leavingRoutineDraft = p.mode !== undefined && p.mode !== "routines" && p.routineDraftBotId === undefined && this.state.routineDraftBotId != null;
    this.state = {
      ...this.state,
      // Naming a thread, or none (New chat), leaves an open job or cloud session.
      ...(p.threadId !== undefined ? { externalJobId: null, cloudSessionRef: null } : {}),
      ...(leavingThread && p.nativeAgent === undefined ? { nativeAgent: null } : {}),
      ...(capturedReturnContext !== undefined ? { returnContext: capturedReturnContext } : {}),
      ...(leavingReturnFlow ? { returnTo: null } : {}),
      ...(clearingReturnContext ? { returnContext: null } : {}),
      ...(leavingRoutineDraft ? { routineDraftBotId: null } : {}),
      ...p,
    };
    this.schedulePersist();
    for (const l of this.listeners) l();
  };
}

export const addToRail = (s: UiState, botId: string): Partial<UiState> => (s.railBots.includes(botId) ? {} : { railBots: [...s.railBots, botId] });
export const removeFromRail = (s: UiState, botId: string): Partial<UiState> => ({ railBots: s.railBots.filter((id) => id !== botId) });
export const setRailItemShown = (s: UiState, id: Goat2RailDestinationId, shown: boolean): Partial<UiState> => ({
  railPrefs: setGoat2RailDestinationShown(s.railPrefs as Goat2RailPrefs | undefined, id, shown),
});
export const moveRailItem = (s: UiState, id: Goat2RailDestinationId, delta: -1 | 1): Partial<UiState> => ({
  railPrefs: moveGoat2RailDestination(s.railPrefs as Goat2RailPrefs | undefined, id, delta),
});
export const resetRailPrefs = (): Partial<UiState> => ({
  railPrefs: resetGoat2RailPrefs(),
});

export function useUi(store: UiStore): [UiState, UiStore["set"]] {
  const state = useSyncExternalStore(store.subscribe, store.get);
  // store.set is a class-field arrow: one identity per store.
  return [state, store.set];
}
