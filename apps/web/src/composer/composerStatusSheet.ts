import { useWebT, webT } from "../i18n/index.ts";
import { effectiveThreadCwd } from "../host/threadCwd.ts";
// One-shot session status summary sheet opened by `/status` in the composer (U-23c).
// Uses an external store (`useSyncExternalStore`) so the sheet stays ephemeral, zero-effect,
// and cleanly scoped per active thread.
import {
  createElement,
  useSyncExternalStore,
  type KeyboardEvent,
  type ReactElement,
} from "react";
import type {
  ServerProviderEntry,
  ThreadCard,
  ThreadTokenUsageSnapshot,
} from "@goat2/contracts-rs";
import type { ConnectionState } from "../host/transport.ts";
import { InfoIcon, XIcon } from "../components/solar";

export interface ComposerStatusSnapshot {
  readonly providerModel: string;
  readonly machine: string;
  readonly workspace: string;
  readonly contextUsage: string;
}

export function composerStatusScopeKey(
  threadId: string | null | undefined,
  isBot?: boolean,
): string {
  if (isBot) return "bot";
  return threadId ? `thread:${threadId}` : "thread:new";
}

function formatCompactTokens(tokens: number): string {
  if (!Number.isFinite(tokens) || tokens < 0) return "0";
  if (tokens >= 1_000_000) {
    const millions = tokens / 1_000_000;
    return `${millions >= 10 ? millions.toFixed(0) : millions.toFixed(1).replace(/\.0$/, "")}M`;
  }
  if (tokens >= 1_000) {
    const thousands = tokens / 1_000;
    return `${thousands >= 100 ? thousands.toFixed(0) : thousands.toFixed(1).replace(/\.0$/, "")}k`;
  }
  return String(Math.round(tokens));
}

function formatContextUsageSummary(usage: ThreadTokenUsageSnapshot | null | undefined): string {
  if (!usage || !Number.isFinite(usage.usedTokens)) {
    return webT("context.unreported");
  }
  const used = Math.max(0, usage.usedTokens);
  const max =
    typeof usage.maxTokens === "number" && Number.isFinite(usage.maxTokens) && usage.maxTokens > 0
      ? usage.maxTokens
      : null;
  if (max !== null) {
    const pct = Math.min(100, Math.max(0, (used / max) * 100));
    const pctText = pct < 10 ? `${pct.toFixed(1).replace(/\.0$/, "")}%` : `${Math.round(pct)}%`;
    return webT("composer.usagePercent", { percent: pctText, used: formatCompactTokens(used), max: formatCompactTokens(max) });
  }
  if (used > 0) {
    return webT(used === 1 ? "composer.usageTokensOne" : "composer.usageTokensOther", { count: formatCompactTokens(used) });
  }
  return webT("context.unreported");
}

function resolveProviderModelLabel(
  card: ThreadCard | null | undefined,
  providers: ReadonlyArray<ServerProviderEntry> | null | undefined,
): string {
  const engineInstanceId =
    card?.engine?.providerInstanceId?.trim() ||
    card?.engine?.modelSelection?.instanceId?.trim() ||
    "";
  const engineModel = card?.engine?.modelSelection?.model?.trim() || "";

  if (engineInstanceId || engineModel) {
    const matchedProvider = providers?.find((entry) => entry.instanceId === engineInstanceId);
    const providerLabel =
      matchedProvider?.displayName?.trim() ||
      matchedProvider?.accountName?.trim() ||
      matchedProvider?.driver?.trim() ||
      engineInstanceId;
    if (providerLabel && engineModel) {
      return `${providerLabel} · ${engineModel}`;
    }
    return engineModel || providerLabel || webT("composer.defaultModel");
  }

  const fallbackProvider =
    providers?.find((entry) => entry.enabled && entry.probe?.status !== "disabled") ??
    providers?.find((entry) => entry.enabled);
  if (fallbackProvider) {
    const providerLabel =
      fallbackProvider.displayName?.trim() ||
      fallbackProvider.accountName?.trim() ||
      fallbackProvider.driver?.trim() ||
      fallbackProvider.instanceId;
    const fallbackModel =
      fallbackProvider.probe?.models?.find((model) => !model.isLegacy)?.slug?.trim() ||
      fallbackProvider.probe?.models?.[0]?.slug?.trim() ||
      "";
    return fallbackModel ? `${providerLabel} · ${fallbackModel}` : providerLabel;
  }

  return webT("composer.defaultModel");
}

function resolveMachineLabel(input: {
  readonly card?: ThreadCard | null | undefined;
  readonly connection?: ConnectionState | null | undefined;
  readonly demo?: string | null | undefined;
}): string {
  const machineName =
    input.card?.machine?.name?.trim() || input.card?.machine?.nodeId?.trim() || "";
  if (machineName) return machineName;
  if (input.demo) return webT("composer.demoHost");
  if (input.connection === "closed") return webT("common.machinesStatusOffline");
  if (input.connection === "connecting") return webT("common.machinesStatusReconnecting");
  return webT("composer.localMachine");
}

function resolveWorkspaceLabel(
  card: ThreadCard | null | undefined,
  cwd: string | null,
): string {
  const ws = card?.workspace;
  const branch = ws?.branch?.trim() || "";
  const path =
    effectiveThreadCwd(card)?.trim() ||
    cwd?.trim() ||
    "";
  const isWorktree = Boolean(ws?.worktreePath && ws.mode === "worktree");

  if (branch && path) {
    return `${branch} · ${path}`;
  }
  if (branch) {
    return isWorktree ? webT("composer.branchWorktree", { branch }) : branch;
  }
  if (path) {
    return path;
  }
  return webT("composer.noWorkspace");
}

export function buildComposerStatusSnapshot(input: {
  readonly threadId: string | null;
  readonly cwd: string | null;
  readonly providers?: ReadonlyArray<ServerProviderEntry> | null | undefined;
  readonly card?: ThreadCard | null | undefined;
  readonly contextUsage?: ThreadTokenUsageSnapshot | null | undefined;
  readonly connection?: ConnectionState | null | undefined;
  readonly demo?: string | null | undefined;
  readonly override?: Partial<ComposerStatusSnapshot> | null | undefined;
}): ComposerStatusSnapshot {
  const override = input.override;
  const usage = input.contextUsage ?? input.card?.contextUsage ?? null;
  // Keep the captured host data stable but format it when read, so an open sheet follows language changes.
  return {
    get providerModel() {
      return override?.providerModel ?? resolveProviderModelLabel(input.card, input.providers);
    },
    get machine() {
      return override?.machine ?? resolveMachineLabel({ card: input.card, connection: input.connection, demo: input.demo });
    },
    get workspace() {
      return override?.workspace ?? resolveWorkspaceLabel(input.card, input.cwd);
    },
    get contextUsage() {
      return override?.contextUsage ?? formatContextUsageSummary(usage);
    },
  };
}

interface ActiveStatusSheet {
  readonly scopeKey: string;
  readonly snapshot: ComposerStatusSnapshot;
}

let activeSheet: ActiveStatusSheet | null = null;
const listeners = new Set<() => void>();

function emit(): void {
  for (const listener of listeners) {
    listener();
  }
}

function subscribe(listener: () => void): () => void {
  listeners.add(listener);
  return () => {
    listeners.delete(listener);
  };
}

export function openComposerStatusSheet(scopeKey: string, snapshot: ComposerStatusSnapshot): void {
  activeSheet = { scopeKey, snapshot };
  emit();
}

export function closeComposerStatusSheet(scopeKey?: string): void {
  if (!activeSheet) return;
  if (scopeKey !== undefined && activeSheet.scopeKey !== scopeKey) return;
  activeSheet = null;
  emit();
}

export function hasOpenComposerStatusSheet(scopeKey?: string): boolean {
  if (!activeSheet) return false;
  return scopeKey === undefined || activeSheet.scopeKey === scopeKey;
}

export function useComposerStatusSheet(scopeKey: string): ComposerStatusSnapshot | null {
  return useSyncExternalStore(
    subscribe,
    () => (activeSheet && activeSheet.scopeKey === scopeKey ? activeSheet.snapshot : null),
    () => null,
  );
}

export function __resetComposerStatusSheetForTests(): void {
  activeSheet = null;
  emit();
}

function renderStatusField(
  fieldKey: string,
  label: string,
  value: string,
): ReactElement {
  return createElement(
    "div",
    { key: fieldKey, className: "min-w-0" },
    createElement("dt", { className: "text-xs font-medium text-muted-foreground" }, label),
    createElement(
      "dd",
      {
        "data-composer-status-field": fieldKey,
        className: "truncate text-foreground",
      },
      value,
    ),
  );
}

export function ComposerStatusSheet(props: { readonly scopeKey: string }): ReactElement | null {
  const t = useWebT();
  const snapshot = useComposerStatusSheet(props.scopeKey);
  if (!snapshot) return null;

  const handleKeyDown = (event: KeyboardEvent<HTMLDivElement>) => {
    if (event.key === "Escape") {
      event.preventDefault();
      event.stopPropagation();
      closeComposerStatusSheet(props.scopeKey);
    }
  };

  return createElement(
    "div",
    {
      role: "region",
      "aria-label": t("composer.sessionStatus"),
      "data-composer-status-sheet": "true",
      tabIndex: -1,
      onKeyDown: handleKeyDown,
      className:
        "mb-2 rounded-xl border border-border bg-popover px-3 py-2.5 text-xs text-popover-foreground shadow-sm",
    },
    createElement(
      "div",
      { className: "mb-2 flex items-center justify-between gap-2" },
      createElement(
        "div",
        { className: "flex items-center gap-1.5 font-medium text-foreground" },
        createElement(InfoIcon, {
          className: "size-3.5 shrink-0 text-muted-foreground",
          "aria-hidden": "true",
        }),
        createElement("span", null, t("composer.sessionStatus")),
      ),
      createElement(
        "button",
        {
          type: "button",
          "aria-label": t("composer.dismissStatus"),
          "data-composer-status-dismiss": "true",
          onClick: () => closeComposerStatusSheet(props.scopeKey),
          className:
            "inline-flex size-5 items-center justify-center rounded-md text-muted-foreground transition-colors hover:bg-accent hover:text-accent-foreground focus-visible:outline-none focus-visible:ring-1 focus-visible:ring-ring",
        },
        createElement(XIcon, { className: "size-3.5", "aria-hidden": "true" }),
      ),
    ),
    createElement(
      "dl",
      { className: "grid grid-cols-1 gap-x-4 gap-y-1.5 sm:grid-cols-2" },
      renderStatusField("model", t("settings.projects.modelLabel"), snapshot.providerModel),
      renderStatusField("machine", t("fleet.table.colMachine"), snapshot.machine),
      renderStatusField("workspace", t("details.workspace"), snapshot.workspace),
      renderStatusField("context", t("composer.context"), snapshot.contextUsage),
    ),
  );
}
