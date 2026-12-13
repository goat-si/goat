import type { EnvironmentThreadShell } from "@goat2/client-runtime/state/models";
import type {
  ModelSelection,
  ServerProvider,
  ThreadTokenUsageSnapshot,
} from "@goat2/contracts";
import { useEffect, useSyncExternalStore } from "react";
import { Pressable, View } from "react-native";
import { SymbolView } from "../../components/ui/AppSymbol";
import { AppText as Text } from "../../components/ui/AppText";
import { useSafeGT } from "../../i18n/safeGT";
import type { RemoteClientConnectionState } from "../../lib/connection";

export interface MobileComposerStatusSnapshot {
  readonly providerModel: string;
  readonly machine: string;
  readonly workspace: string;
  readonly contextUsage: string;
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

export function formatMobileContextUsageSummary(
  usage: Pick<ThreadTokenUsageSnapshot, "usedTokens" | "maxTokens"> | null | undefined,
): string {
  if (!usage || !Number.isFinite(usage.usedTokens)) {
    return "No usage reported yet";
  }
  const used = Math.max(0, usage.usedTokens);
  const max =
    typeof usage.maxTokens === "number" && Number.isFinite(usage.maxTokens) && usage.maxTokens > 0
      ? usage.maxTokens
      : null;
  if (max !== null) {
    const pct = Math.min(100, Math.max(0, (used / max) * 100));
    const pctText = pct < 10 ? `${pct.toFixed(1).replace(/\.0$/, "")}%` : `${Math.round(pct)}%`;
    return `${pctText} used (${formatCompactTokens(used)} / ${formatCompactTokens(max)} tokens)`;
  }
  if (used > 0) {
    return `${formatCompactTokens(used)} tokens used`;
  }
  return "No usage reported yet";
}

export function buildMobileComposerStatusSnapshot(input: {
  readonly selectedThread: Pick<
    EnvironmentThreadShell,
    "modelSelection" | "branch" | "worktreePath"
  >;
  readonly reportedModelSelection?: ModelSelection | null;
  readonly selectedProviderStatus: Pick<ServerProvider, "displayName" | "driver" | "instanceId"> | null;
  readonly providers?: ReadonlyArray<Pick<ServerProvider, "displayName" | "driver" | "instanceId">> | null;
  readonly environmentLabel: string | null;
  readonly connectionState: RemoteClientConnectionState;
  readonly projectCwd: string | null;
  readonly contextUsage?: Pick<ThreadTokenUsageSnapshot, "usedTokens" | "maxTokens"> | null;
}): MobileComposerStatusSnapshot {
  const effectiveSelection = input.reportedModelSelection ?? input.selectedThread.modelSelection;
  const matchedProvider =
    input.providers?.find((entry) => entry.instanceId === effectiveSelection.instanceId) ??
    (input.selectedProviderStatus?.instanceId === effectiveSelection.instanceId
      ? input.selectedProviderStatus
      : null);
  const providerLabel =
    matchedProvider?.displayName?.trim() ||
    matchedProvider?.driver?.trim() ||
    String(effectiveSelection.instanceId).trim();
  const modelSlug = effectiveSelection.model.trim();
  const providerModel =
    providerLabel && modelSlug
      ? `${providerLabel} · ${modelSlug}`
      : modelSlug || providerLabel || "Default model";

  const trimmedEnv = input.environmentLabel?.trim() || "";
  const isOffline =
    input.connectionState === "offline" ||
    input.connectionState === "error" ||
    input.connectionState === "unsupported";
  const isReconnecting =
    input.connectionState === "connecting" || input.connectionState === "reconnecting";
  const machine = trimmedEnv
    ? isOffline
      ? `${trimmedEnv} (offline)`
      : isReconnecting
        ? `${trimmedEnv} (reconnecting…)`
        : trimmedEnv
    : isOffline
      ? "Offline"
      : isReconnecting
        ? "Reconnecting…"
        : "Connected host";

  const branch = input.selectedThread.branch?.trim() || "";
  const effectiveCwd = input.selectedThread.worktreePath?.trim() || input.projectCwd?.trim() || "";
  const workspace =
    branch && effectiveCwd
      ? `${branch} · ${effectiveCwd}`
      : branch || effectiveCwd || "No workspace";

  return {
    providerModel,
    machine,
    workspace,
    contextUsage: formatMobileContextUsageSummary(input.contextUsage),
  };
}

interface ActiveMobileStatusSheet {
  readonly scopeKey: string;
  readonly snapshot: MobileComposerStatusSnapshot;
}

let activeSheet: ActiveMobileStatusSheet | null = null;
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

export function openMobileComposerStatusSheet(
  scopeKey: string,
  snapshot: MobileComposerStatusSnapshot,
): void {
  activeSheet = { scopeKey, snapshot };
  emit();
}

export function closeMobileComposerStatusSheet(scopeKey?: string): void {
  if (!activeSheet) return;
  if (scopeKey !== undefined && activeSheet.scopeKey !== scopeKey) return;
  activeSheet = null;
  emit();
}

export function useMobileComposerStatusSheet(
  scopeKey: string,
): MobileComposerStatusSnapshot | null {
  return useSyncExternalStore(
    subscribe,
    () => (activeSheet && activeSheet.scopeKey === scopeKey ? activeSheet.snapshot : null),
    () => null,
  );
}

export function __resetMobileComposerStatusSheetForTests(): void {
  activeSheet = null;
  emit();
}

function StatusField(props: { readonly label: string; readonly value: string }) {
  return (
    <View className="min-w-0 gap-0.5">
      <Text className="text-xs font-goat-medium text-foreground-muted">{props.label}</Text>
      <Text className="text-xs text-foreground" numberOfLines={2}>
        {props.value}
      </Text>
    </View>
  );
}

/**
 * Ephemeral one-shot session status sheet opened by `/status` in the mobile composer.
 */
export function ComposerStatusSheet(props: { readonly scopeKey: string }) {
  const gt = useSafeGT();
  const snapshot = useMobileComposerStatusSheet(props.scopeKey);
  useEffect(() => () => closeMobileComposerStatusSheet(props.scopeKey), [props.scopeKey]);
  if (!snapshot) return null;

  return (
    <View
      accessibilityRole="summary"
      accessibilityLabel={gt("Session status")}
      className="mb-2 rounded-[20px] border border-border bg-card px-3.5 py-3"
    >
      <View className="mb-2.5 flex-row items-center justify-between gap-2">
        <View className="flex-row items-center gap-1.5">
          <SymbolView
            name="info.circle"
            size={14}
            tintColorClassName="accent-icon-muted"
            type="monochrome"
          />
          <Text className="text-xs font-goat-semibold text-foreground">{gt("Session status")}</Text>
        </View>
        <Pressable
          accessibilityRole="button"
          accessibilityLabel={gt("Dismiss status")}
          hitSlop={12}
          onPress={() => closeMobileComposerStatusSheet(props.scopeKey)}
          className="-me-1 p-1 active:opacity-60"
        >
          <SymbolView
            name="xmark"
            size={14}
            tintColorClassName="accent-icon-muted"
            type="monochrome"
          />
        </Pressable>
      </View>
      <View className="gap-2">
        <StatusField label={gt("Model")} value={snapshot.providerModel} />
        <StatusField label={gt("Machine")} value={snapshot.machine} />
        <StatusField label={gt("Workspace")} value={snapshot.workspace} />
        <StatusField label={gt("Context")} value={snapshot.contextUsage} />
      </View>
    </View>
  );
}
