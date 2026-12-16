import { useSyncExternalStore } from "react";
import {
  buildCodexHooksListCommand,
  buildCodexHooksUpdateCommand,
  buildSelectedTrustUpdates,
  buildToggleEnabledUpdate,
  buildTrustAllUpdates,
  codexHooksSnapshotSignature,
  hooksNeedingReview,
  readCodexHooksResult,
  type CodexHooksCommandScope,
} from "@goat2/client";
import type {
  CodexHookMetadata,
  CodexHookStateUpdate,
  CodexHooksResult,
} from "@goat2/contracts-rs";
import type { HostClient } from "../host/client.ts";
import { localizeHostError } from "../i18n/hostErrors.ts";
import { webT } from "../i18n/index.ts";

export type CodexHooksLoadState = "idle" | "loading" | "ready" | "error";

export interface CodexHooksStoreSnapshot {
  readonly loadState: CodexHooksLoadState;
  readonly result: CodexHooksResult | null;
  readonly busyAction: string | null;
  readonly error: string | null;
  readonly dismissedSignature: string | null;
  readonly lastDisabledHookId: string | null;
}

const EMPTY_SNAPSHOT: CodexHooksStoreSnapshot = {
  loadState: "idle",
  result: null,
  busyAction: null,
  error: null,
  dismissedSignature: null,
  lastDisabledHookId: null,
};

interface ScopeRecord {
  readonly scope: CodexHooksCommandScope;
  readonly machineKey: string;
  readonly listeners: Set<() => void>;
  snapshot: CodexHooksStoreSnapshot;
  inFlightList: Promise<void> | null;
  reqSeq: number;
  refreshSignal: string | null;
}

interface ClientStore {
  readonly scopes: Map<string, ScopeRecord>;
}

const clientStores = new WeakMap<HostClient, ClientStore>();
const emptySubscribe = () => () => {};
const emptySnapshot = () => EMPTY_SNAPSHOT;

function getClientStore(client: HostClient): ClientStore {
  const existing = clientStores.get(client);
  if (existing) return existing;
  const created: ClientStore = { scopes: new Map() };
  clientStores.set(client, created);
  return created;
}

export function codexHooksScopeKey(scope: CodexHooksCommandScope): string {
  const machineKey = scope.machine?.nodeId ?? "";
  const instanceKey = scope.instanceId ?? "";
  const threadKey = scope.threadId ?? "";
  const cwdKey = scope.cwd ?? "";
  return `${machineKey}|${instanceKey}|${threadKey}|${cwdKey}`;
}

function getOrCreateRecord(client: HostClient, scope: CodexHooksCommandScope): ScopeRecord {
  const store = getClientStore(client);
  const key = codexHooksScopeKey(scope);
  const existing = store.scopes.get(key);
  if (existing) return existing;
  const record: ScopeRecord = {
    scope,
    machineKey: scope.machine?.nodeId ?? "",
    listeners: new Set(),
    snapshot: EMPTY_SNAPSHOT,
    inFlightList: null,
    reqSeq: 0,
    refreshSignal: null,
  };
  store.scopes.set(key, record);
  return record;
}

function emitRecord(record: ScopeRecord, patch: Partial<CodexHooksStoreSnapshot>): void {
  record.snapshot = { ...record.snapshot, ...patch };
  for (const listener of [...record.listeners]) listener();
}

export function refreshCodexHooksScope(
  client: HostClient,
  scope: CodexHooksCommandScope,
  forceRefresh = false,
): Promise<void> {
  const record = getOrCreateRecord(client, scope);
  if (!forceRefresh && record.inFlightList) return record.inFlightList;
  const seq = ++record.reqSeq;
  emitRecord(record, {
    loadState: record.snapshot.result ? record.snapshot.loadState : "loading",
    busyAction: forceRefresh ? "reload" : record.snapshot.busyAction,
    error: null,
  });
  const cmd = buildCodexHooksListCommand({ ...scope, forceRefresh });
  const run = (async () => {
    try {
      const res = await client.command(cmd);
      if (record.reqSeq !== seq) return;
      if (!res.ok) {
        emitRecord(record, {
          loadState: "error",
          busyAction: forceRefresh ? null : record.snapshot.busyAction,
          error: localizeHostError(res.error?.message ?? webT("codexHooks.notice.loadFailed")),
        });
        return;
      }
      const parsed = readCodexHooksResult(res.value);
      if (!parsed) {
        emitRecord(record, {
          loadState: "error",
          busyAction: forceRefresh ? null : record.snapshot.busyAction,
          error: webT("codexHooks.notice.loadFailed"),
        });
        return;
      }
      emitRecord(record, {
        loadState: "ready",
        result: parsed,
        busyAction: forceRefresh ? null : record.snapshot.busyAction,
        error: null,
      });
    } catch (err) {
      if (record.reqSeq !== seq) return;
      emitRecord(record, {
        loadState: "error",
        busyAction: forceRefresh ? null : record.snapshot.busyAction,
        error: localizeHostError(err instanceof Error ? err.message : String(err)),
      });
    } finally {
      if (record.reqSeq === seq) record.inFlightList = null;
    }
  })();
  record.inFlightList = run;
  return run;
}

/** Refreshes sibling scopes on the same machine after a trust/enablement mutation so banners and Settings stay synced. */
function refreshSiblingScopes(
  client: HostClient,
  machineKey: string,
  excludeKey: string,
): void {
  const store = clientStores.get(client);
  if (!store) return;
  for (const [key, record] of store.scopes) {
    if (key === excludeKey || record.machineKey !== machineKey) continue;
    if (record.listeners.size > 0) {
      void refreshCodexHooksScope(client, record.scope, true);
    } else {
      record.snapshot = { ...record.snapshot, loadState: "idle" };
    }
  }
}

export async function applyCodexHooksUpdates(
  client: HostClient,
  scope: CodexHooksCommandScope,
  updates: ReadonlyArray<CodexHookStateUpdate>,
  options: { readonly actionKey: string; readonly disabledHookId?: string | null },
): Promise<CodexHooksResult | null> {
  if (updates.length === 0) return null;
  const record = getOrCreateRecord(client, scope);
  if (record.snapshot.busyAction !== null) return null;
  const seq = ++record.reqSeq;
  emitRecord(record, {
    busyAction: options.actionKey,
    error: null,
  });
  try {
    const res = await client.command(buildCodexHooksUpdateCommand(scope, updates));
    if (record.reqSeq !== seq) return null;
    if (!res.ok) {
      emitRecord(record, {
        busyAction: null,
        error: localizeHostError(res.error?.message ?? webT("codexHooks.notice.failed")),
      });
      return null;
    }
    const parsed = readCodexHooksResult(res.value);
    if (!parsed) {
      emitRecord(record, {
        busyAction: null,
        error: webT("codexHooks.notice.failed"),
      });
      return null;
    }
    emitRecord(record, {
      loadState: "ready",
      result: parsed,
      busyAction: null,
      error: null,
      lastDisabledHookId:
        parsed.status === "ok" && options.disabledHookId
          ? options.disabledHookId
          : record.snapshot.lastDisabledHookId,
    });
    if (parsed.status === "ok") {
      refreshSiblingScopes(client, record.machineKey, codexHooksScopeKey(scope));
    }
    return parsed;
  } catch (err) {
    emitRecord(record, {
      busyAction: null,
      error: localizeHostError(err instanceof Error ? err.message : String(err)),
    });
    return null;
  }
}

export function dismissCodexHooksBannerForScope(
  client: HostClient,
  scope: CodexHooksCommandScope,
  signature: string,
): void {
  const record = getOrCreateRecord(client, scope);
  emitRecord(record, { dismissedSignature: signature });
}

/** A new hook refusal in the thread (the signal changed after the first render): list the scope again once. */
export function signalCodexHooksRefresh(client: HostClient, scope: CodexHooksCommandScope, signal: string): void {
  const record = getOrCreateRecord(client, scope);
  const previous = record.refreshSignal;
  record.refreshSignal = signal;
  if (previous !== null && previous !== signal) {
    queueMicrotask(() => {
      if (record.refreshSignal === signal && record.listeners.size > 0) void refreshCodexHooksScope(client, scope, true);
    });
  }
}

export interface UseCodexHooksHandle {
  readonly snapshot: CodexHooksStoreSnapshot;
  readonly pendingReviewHooks: ReadonlyArray<CodexHookMetadata>;
  readonly pendingBannerHooks: ReadonlyArray<CodexHookMetadata>;
  readonly bannerSignature: string;
  readonly isBannerDismissed: boolean;
  readonly reload: () => Promise<void>;
  readonly trustAll: (hooks?: ReadonlyArray<CodexHookMetadata>) => Promise<CodexHooksResult | null>;
  readonly trustSelected: (selectedIds: ReadonlySet<string>) => Promise<CodexHooksResult | null>;
  readonly trustOne: (hook: CodexHookMetadata) => Promise<CodexHooksResult | null>;
  readonly toggleEnabled: (hook: CodexHookMetadata, enabled: boolean) => Promise<CodexHooksResult | null>;
  readonly dismissBanner: () => void;
}

/**
 * External-store React hook (`useSyncExternalStore`, zero `useEffect`) for Codex hooks discovery & approval.
 * When `enabled` is false (non-Codex thread, strict-MCP thread, or host without `codexHooks` capability),
 * no RPC is sent and an idle snapshot is returned.
 */
export function useCodexHooks(
  client: HostClient | null,
  scope: CodexHooksCommandScope | null,
  enabled: boolean,
): UseCodexHooksHandle {
  const activeClient = enabled && scope ? client : null;
  const activeScope = enabled && client ? scope : null;

  const subscribe = (notify: () => void) => {
    if (!activeClient || !activeScope) return emptySubscribe();
    const record = getOrCreateRecord(activeClient, activeScope);
    record.listeners.add(notify);
    if (record.snapshot.loadState === "idle" && record.inFlightList === null) {
      queueMicrotask(() => {
        if (record.listeners.size > 0 && record.snapshot.loadState === "idle" && record.inFlightList === null) {
          void refreshCodexHooksScope(activeClient, activeScope, false);
        }
      });
    }
    return () => {
      record.listeners.delete(notify);
    };
  };

  const getSnapshot = () => {
    if (!activeClient || !activeScope) return EMPTY_SNAPSHOT;
    return getOrCreateRecord(activeClient, activeScope).snapshot;
  };

  const snapshot = useSyncExternalStore(subscribe, getSnapshot, emptySnapshot);
  const entries = snapshot.result?.entries ?? [];
  const pendingReviewHooks = hooksNeedingReview(entries, { enabledOnly: false });
  const pendingBannerHooks = hooksNeedingReview(entries, { enabledOnly: true });
  const bannerSignature = codexHooksSnapshotSignature(pendingBannerHooks);
  const isBannerDismissed =
    bannerSignature.length > 0 && snapshot.dismissedSignature === bannerSignature;

  return {
    snapshot,
    pendingReviewHooks,
    pendingBannerHooks,
    bannerSignature,
    isBannerDismissed,
    reload: async () => {
      if (!activeClient || !activeScope) return;
      await refreshCodexHooksScope(activeClient, activeScope, true);
    },
    trustAll: async (hooksOverride) => {
      if (!activeClient || !activeScope) return null;
      const updates = buildTrustAllUpdates(hooksOverride ?? pendingReviewHooks);
      return applyCodexHooksUpdates(activeClient, activeScope, updates, { actionKey: "trust-all" });
    },
    trustSelected: async (selectedIds) => {
      if (!activeClient || !activeScope) return null;
      const updates = buildSelectedTrustUpdates(pendingReviewHooks, selectedIds);
      return applyCodexHooksUpdates(activeClient, activeScope, updates, { actionKey: "trust-selected" });
    },
    trustOne: async (hook) => {
      if (!activeClient || !activeScope) return null;
      const updates = buildTrustAllUpdates([hook]);
      return applyCodexHooksUpdates(activeClient, activeScope, updates, {
        actionKey: `trust:${hook.hookId}`,
      });
    },
    toggleEnabled: async (hook, nextEnabled) => {
      if (!activeClient || !activeScope) return null;
      const update = buildToggleEnabledUpdate(hook, nextEnabled);
      if (!update) return null;
      return applyCodexHooksUpdates(activeClient, activeScope, [update], {
        actionKey: `toggle:${hook.hookId}`,
        disabledHookId: nextEnabled ? null : hook.hookId,
      });
    },
    dismissBanner: () => {
      if (!activeClient || !activeScope || !bannerSignature) return;
      dismissCodexHooksBannerForScope(activeClient, activeScope, bannerSignature);
    },
  };
}
