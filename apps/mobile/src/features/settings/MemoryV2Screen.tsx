import { useAtomValue } from "@effect/atom-react";
import type { EnvironmentId } from "@goat/contracts";
import { useState } from "react";
import { Modal, Pressable, View } from "react-native";

import { AppText as Text, AppTextInput } from "../../components/ui/AppText";
import { ScreenScrollView } from "../../components/ui/ScreenScrollView";
import { SegmentedControl } from "../../components/ui/SegmentedControl";
import { serverEnvironment } from "../../state/server";
import { useSavedRemoteConnections } from "../../state/use-remote-environment-registry";
import { SettingsActionRow } from "./components/SettingsActionRow";
import { SettingsRow } from "./components/SettingsRow";
import { SettingsSection } from "./components/SettingsSection";
import { SettingsSwitchRow } from "./components/SettingsSwitchRow";

export type MemoryV2Tab = "overview" | "history" | "configure";
export type MemoryV2Scope = "all" | "shared" | `bot:${string}`;
export type MemoryV2EpisodicRetention = "never" | "30d" | "90d";
export type MemoryV2SemanticState =
  | "disabled" | "not_downloaded" | "downloading" | "ready_warm" | "ready_unloaded" | "fallback_fts_only" | "error";
export type MemoryV2FileGroup =
  | "core" | "conflicts" | "projects" | "machines" | "companies" | "people"
  | "concepts" | "sites" | "agent" | "bots" | "episodic" | "threads" | "other";
export type MemoryV2HistoryRunKind = "dreaming" | "extraction" | "edit" | "remove" | "revert";
export type MemoryV2DreamStage = "collect" | "consolidate" | "gate" | "commit";

export interface MemoryV2FileItem {
  readonly id: string;
  readonly path: string;
  readonly title: string;
  readonly group: MemoryV2FileGroup;
  readonly botId?: string | null;
  readonly bytes: number;
  readonly updatedAt: string;
  readonly synced: boolean;
  readonly hasConflict?: boolean;
  readonly filingOnly?: boolean;
  readonly currentFacts: readonly string[];
  readonly historyEntries: readonly string[];
  readonly historyVersionCount: number;
}

export interface MemoryV2SearchHit {
  readonly path: string;
  readonly title: string;
  readonly snippet: string;
  readonly matchKind: "exact" | "semantic" | "hybrid";
}

export interface MemoryV2HistoryRunFileDiff {
  readonly path: string;
  readonly unifiedDiff: string;
  readonly factsAdded: number;
  readonly factsMovedToHistory: number;
  readonly factsRemoved: number;
}

export interface MemoryV2HistoryRun {
  readonly runId: string;
  readonly kind: MemoryV2HistoryRunKind;
  readonly at: string;
  readonly deviceLabel: string;
  readonly summary: string;
  readonly revertible: boolean;
  readonly revertedBy?: string | null;
  readonly files: readonly MemoryV2HistoryRunFileDiff[];
}

export interface MemoryV2EffectivePromptSlot {
  readonly slot: string;
  readonly path: string | null;
  readonly charsUsed: number;
  readonly charsBudget: number;
  readonly truncatedChars: number;
  readonly included: boolean;
  readonly reason?: string | null;
}

export interface MemoryV2BotConfig {
  readonly botId: string;
  readonly name: string;
  readonly excludeSharedMemory: boolean;
  readonly botMemoryCharsUsed: number;
  readonly botMemoryCharsBudget: number;
}

export interface MemoryV2SyncPeer {
  readonly deviceId: string;
  readonly name: string;
  readonly connected: boolean;
  readonly lastSyncAt: string | null;
}

export interface MemoryV2StorageBreakdown {
  readonly filesBytes: number;
  readonly historyBytes: number;
  readonly searchIndexBytes: number;
  readonly syncQueueBytes: number;
  readonly quotaBytes: number;
}

export interface MemoryV2Snapshot {
  readonly deviceLabel: string;
  readonly memoryEnabled: boolean;
  readonly hasGitDir: boolean;
  readonly syncedDeviceCount: number;
  readonly totalDeviceCount: number;
  readonly episodicRetention: MemoryV2EpisodicRetention;
  readonly dreamEnabled: boolean;
  readonly dreamRequireL1Approval: boolean;
  readonly dreamLeaderDevice: string;
  readonly isDreamLeader: boolean;
  readonly dreamLastRunAt: string | null;
  readonly dreamPendingSessions: number;
  readonly dreamStage: MemoryV2DreamStage | null;
  readonly semantic: {
    readonly enabled: boolean;
    readonly state: MemoryV2SemanticState;
    readonly modelLabel: string;
    readonly downloadPercent: number | null;
    readonly indexedSections: number;
    readonly ramBytes: number;
    readonly error: string | null;
  };
  readonly sync: {
    readonly enabled: boolean;
    readonly pendingRemovals: number;
    readonly peers: readonly MemoryV2SyncPeer[];
  };
  readonly storage: MemoryV2StorageBreakdown;
  readonly files: readonly MemoryV2FileItem[];
  readonly historyRuns: readonly MemoryV2HistoryRun[];
  readonly bots: readonly MemoryV2BotConfig[];
  readonly effectivePromptSlots: readonly MemoryV2EffectivePromptSlot[];
}

export interface MemoryV2RevertFeedback {
  readonly restoredCount: number;
  readonly skippedTombstoned: number;
  readonly mergedPaths: readonly string[];
}

export interface MemoryV2Actions {
  readonly onToggleMemory?: (enabled: boolean) => Promise<void> | void;
  readonly onChangeRetention?: (retention: MemoryV2EpisodicRetention) => Promise<void> | void;
  readonly onToggleL1Approval?: (requireApproval: boolean) => Promise<void> | void;
  readonly onToggleDreamEnabled?: (enabled: boolean) => Promise<void> | void;
  readonly onDreamNow?: () => Promise<void> | void;
  readonly onCancelDream?: () => Promise<void> | void;
  readonly onToggleSemantic?: (enabled: boolean) => Promise<void> | void;
  readonly onSemanticAction?: (action: "download" | "rebuild") => Promise<void> | void;
  readonly onToggleSync?: (enabled: boolean) => Promise<void> | void;
  readonly onSyncNow?: () => Promise<void> | void;
  readonly onToggleBotExcludeShared?: (botId: string, excluded: boolean) => Promise<void> | void;
  readonly onCompact?: () => Promise<number> | number;
  readonly onRemoveFile?: (path: string) => Promise<void> | void;
  readonly onPermanentForgetFile?: (path: string) => Promise<void> | void;
  readonly onRevertRun?: (runId: string) => Promise<MemoryV2RevertFeedback> | MemoryV2RevertFeedback;
}

export interface MemoryV2ScreenProps {
  readonly environmentId: EnvironmentId;
  readonly initialTab?: MemoryV2Tab;
  readonly snapshot?: MemoryV2Snapshot | null;
  readonly actions?: MemoryV2Actions | null;
}

export interface MemoryV2FileSection {
  readonly group: MemoryV2FileGroup;
  readonly label: string;
  readonly files: readonly MemoryV2FileItem[];
}

export interface AccessibleDiffLine {
  readonly kind: "add" | "remove" | "context";
  readonly text: string;
}

interface ConfigOverrides {
  readonly memoryEnabled?: boolean;
  readonly retention?: MemoryV2EpisodicRetention;
  readonly requireL1Approval?: boolean;
  readonly dreamEnabled?: boolean;
  readonly dreamStage?: MemoryV2DreamStage | null;
  readonly semanticEnabled?: boolean;
  readonly syncEnabled?: boolean;
  readonly botIsolation?: Readonly<Record<string, boolean>>;
}

export const FORBIDDEN_MEMORY_JARGON_PATTERN = /\b(?:journal|journals|vector|vectors|hlc|lww)\b/i;

const FILE_GROUP_ORDER: readonly MemoryV2FileGroup[] = [
  "core", "conflicts", "projects", "machines", "companies", "people",
  "concepts", "sites", "agent", "bots", "episodic", "threads", "other",
];
const FILE_GROUP_LABELS: Readonly<Record<MemoryV2FileGroup, string>> = {
  core: "Core", conflicts: "Conflicts", projects: "Projects", machines: "Machines",
  companies: "Companies", people: "People", concepts: "Concepts", sites: "Sites",
  agent: "Agent", bots: "Bots", episodic: "Recent notes", threads: "Threads", other: "Other",
};
const DREAM_STAGE_ORDER: readonly { readonly id: MemoryV2DreamStage; readonly label: string }[] = [
  { id: "collect", label: "Collect" },
  { id: "consolidate", label: "Consolidate" },
  { id: "gate", label: "Gate" },
  { id: "commit", label: "Commit" },
];
const HISTORY_FILTERS: readonly { readonly id: "all" | MemoryV2HistoryRunKind; readonly label: string }[] = [
  { id: "all", label: "All" },
  { id: "dreaming", label: "Dreaming" },
  { id: "extraction", label: "Extraction" },
  { id: "edit", label: "Edits" },
  { id: "revert", label: "Reverts" },
];
const TAB_OPTIONS: readonly { readonly value: MemoryV2Tab; readonly label: string }[] = [
  { value: "overview", label: "Overview" },
  { value: "history", label: "History" },
  { value: "configure", label: "Configure" },
];
const RETENTION_OPTIONS: readonly { readonly value: MemoryV2EpisodicRetention; readonly label: string }[] = [
  { value: "never", label: "Never" },
  { value: "30d", label: "30 days" },
  { value: "90d", label: "90 days" },
];

export function formatMemoryBytes(bytes: number): string {
  if (!Number.isFinite(bytes) || bytes <= 0) return "0 B";
  if (bytes < 1024) return `${Math.round(bytes)} B`;
  const kb = bytes / 1024;
  if (kb < 1024) return `${kb >= 10 ? Math.round(kb) : kb.toFixed(1)} KB`;
  const mb = kb / 1024;
  return `${mb >= 10 ? Math.round(mb) : mb.toFixed(1)} MB`;
}

export function formatMemoryDateLabel(value: string | null): string {
  if (!value) return "Never";
  const parsed = new Date(value);
  return Number.isNaN(parsed.getTime())
    ? value
    : parsed.toLocaleString("en-US", { month: "short", day: "numeric", hour: "numeric", minute: "2-digit" });
}

function fileMatchesScope(file: MemoryV2FileItem, scope: MemoryV2Scope): boolean {
  if (scope === "all") return true;
  if (scope === "shared") return !file.botId && file.group !== "bots" && file.group !== "threads";
  if (scope.startsWith("bot:")) {
    const targetBot = scope.slice(4);
    return file.botId === targetBot || file.path.startsWith(`bots/${targetBot}/`);
  }
  return true;
}

export function groupMemoryV2Files(
  files: readonly MemoryV2FileItem[],
  scope: MemoryV2Scope,
): readonly MemoryV2FileSection[] {
  const byGroup = new Map<MemoryV2FileGroup, MemoryV2FileItem[]>();
  for (const file of files) {
    if (!fileMatchesScope(file, scope)) continue;
    const bucket = byGroup.get(file.group);
    if (bucket) bucket.push(file);
    else byGroup.set(file.group, [file]);
  }
  return FILE_GROUP_ORDER.flatMap((group) => {
    const items = byGroup.get(group);
    return items && items.length > 0 ? [{ group, label: FILE_GROUP_LABELS[group], files: items }] : [];
  });
}

export function filterMemoryV2Search(
  files: readonly MemoryV2FileItem[],
  query: string,
  scope: MemoryV2Scope,
): readonly MemoryV2SearchHit[] {
  const trimmed = query.trim().toLowerCase();
  if (!trimmed) return [];
  return files.flatMap((file) => {
    if (!fileMatchesScope(file, scope)) return [];
    const currentMatch = file.currentFacts.find((line) => line.toLowerCase().includes(trimmed));
    const historyMatch = file.historyEntries.find((line) => line.toLowerCase().includes(trimmed));
    if (
      !file.path.toLowerCase().includes(trimmed) &&
      !file.title.toLowerCase().includes(trimmed) &&
      !currentMatch &&
      !historyMatch
    ) {
      return [];
    }
    return [
      {
        path: file.path,
        title: file.title,
        snippet: currentMatch ?? historyMatch ?? file.path,
        matchKind: currentMatch ? ("hybrid" as const) : ("exact" as const),
      },
    ];
  });
}

export function parseAccessibleDiffLines(
  unifiedDiff: string,
  showMeta: boolean,
): { readonly lines: readonly AccessibleDiffLine[]; readonly hiddenMetaCount: number } {
  const lines: AccessibleDiffLine[] = [];
  let hiddenMetaCount = 0;
  for (const rawLine of unifiedDiff.split("\n")) {
    if (!rawLine || rawLine.startsWith("---") || rawLine.startsWith("+++") || rawLine.startsWith("@@")) continue;
    if (/^[+-]\s*updated:/i.test(rawLine) && !showMeta) {
      hiddenMetaCount += 1;
      continue;
    }
    if (rawLine.startsWith("+")) lines.push({ kind: "add", text: rawLine.slice(1).trimStart() });
    else if (rawLine.startsWith("-")) lines.push({ kind: "remove", text: rawLine.slice(1).trimStart() });
    else lines.push({ kind: "context", text: rawLine.trimStart() });
  }
  return { lines, hiddenMetaCount };
}

export function groupHistoryRunsByDay(
  runs: readonly MemoryV2HistoryRun[],
  filter: "all" | MemoryV2HistoryRunKind,
): readonly { readonly dayLabel: string; readonly runs: readonly MemoryV2HistoryRun[] }[] {
  const buckets = new Map<string, MemoryV2HistoryRun[]>();
  for (const run of filter === "all" ? runs : runs.filter((entry) => entry.kind === filter)) {
    const parsed = new Date(run.at);
    const dayLabel = Number.isNaN(parsed.getTime())
      ? run.at
      : parsed.toLocaleDateString("en-US", { month: "short", day: "numeric", year: "numeric" });
    const list = buckets.get(dayLabel);
    if (list) list.push(run);
    else buckets.set(dayLabel, [run]);
  }
  return [...buckets.entries()].map(([dayLabel, groupedRuns]) => ({ dayLabel, runs: groupedRuns }));
}

export function formatSemanticStateLabel(semantic: MemoryV2Snapshot["semantic"]): string {
  switch (semantic.state) {
    case "disabled": return "Disabled (keyword search active)";
    case "not_downloaded": return "Not downloaded (keyword fallback)";
    case "downloading": return semantic.downloadPercent !== null ? `Downloading ${semantic.downloadPercent}%` : "Downloading model...";
    case "ready_warm": return `Ready (Warm, ${formatMemoryBytes(semantic.ramBytes)})`;
    case "ready_unloaded": return "Ready (Idle, loads on demand)";
    case "fallback_fts_only": return "Keyword fallback active";
    case "error": return semantic.error ? `Error: ${semantic.error}` : "Download error";
  }
}

export function buildDefaultMemoryV2Snapshot(deviceLabel: string, memoryEnabled: boolean): MemoryV2Snapshot {
  return {
    deviceLabel,
    memoryEnabled,
    hasGitDir: false,
    syncedDeviceCount: 1,
    totalDeviceCount: 1,
    episodicRetention: "90d",
    dreamEnabled: true,
    dreamRequireL1Approval: true,
    dreamLeaderDevice: deviceLabel,
    isDreamLeader: true,
    dreamLastRunAt: null,
    dreamPendingSessions: 0,
    dreamStage: null,
    semantic: {
      enabled: false,
      state: "not_downloaded",
      modelLabel: "Bekko a8m · MIT",
      downloadPercent: null,
      indexedSections: 0,
      ramBytes: 0,
      error: null,
    },
    sync: { enabled: false, pendingRemovals: 0, peers: [] },
    storage: { filesBytes: 0, historyBytes: 0, searchIndexBytes: 0, syncQueueBytes: 0, quotaBytes: 64 * 1024 * 1024 },
    files: [],
    historyRuns: [],
    bots: [],
    effectivePromptSlots: [
      { slot: "User Profile", path: "USER.md", charsUsed: 0, charsBudget: 2000, truncatedChars: 0, included: true },
      { slot: "Global Operating Rules", path: "MEMORY.md", charsUsed: 0, charsBudget: 2500, truncatedChars: 0, included: true },
      { slot: "Bot Memory", path: "bots/<botId>/MEMORY.md", charsUsed: 0, charsBudget: 2000, truncatedChars: 0, included: false, reason: "Loaded only on bot threads for the active bot." },
      { slot: "Filing Taxonomy", path: "TAXONOMY.md", charsUsed: 0, charsBudget: 0, truncatedChars: 0, included: false, reason: "Filing guide only; never injected on normal turns." },
    ],
  };
}

function resolveEffectivePromptSlots(snapshot: MemoryV2Snapshot, scope: MemoryV2Scope): readonly MemoryV2EffectivePromptSlot[] {
  if (!scope.startsWith("bot:")) return snapshot.effectivePromptSlots;
  const bot = snapshot.bots.find((entry) => entry.botId === scope.slice(4));
  if (!bot) return snapshot.effectivePromptSlots;
  return snapshot.effectivePromptSlots.map((slot) => {
    if (slot.path === "USER.md" || slot.path === "MEMORY.md") {
      return bot.excludeSharedMemory ? { ...slot, included: false, reason: "Shared account memory excluded for this bot." } : slot;
    }
    if (slot.path?.startsWith("bots/")) {
      return { ...slot, path: `bots/${bot.botId}/MEMORY.md`, charsUsed: bot.botMemoryCharsUsed, charsBudget: bot.botMemoryCharsBudget, included: true, reason: null };
    }
    return slot;
  });
}

function FilterChip({ label, selected, onPress }: { readonly label: string; readonly selected: boolean; readonly onPress: () => void }) {
  return (
    <Pressable
      accessibilityRole="button"
      accessibilityState={{ selected }}
      onPress={onPress}
      className={selected ? "rounded-full border border-foreground bg-foreground px-3 py-1.5" : "rounded-full border border-border bg-grouped-card px-3 py-1.5"}
    >
      <Text textRole="footnote" className={selected ? "font-goat-medium text-screen" : "font-goat-medium text-foreground"}>
        {label}
      </Text>
    </Pressable>
  );
}

function StorageMeterRow({ label, bytes, quotaBytes }: { readonly label: string; readonly bytes: number; readonly quotaBytes: number }) {
  const ratio = quotaBytes > 0 ? Math.min(100, Math.max(0, Math.round((bytes / quotaBytes) * 100))) : 0;
  return (
    <View className="gap-1.5 px-4 py-2.5">
      <View className="flex-row items-center justify-between gap-2">
        <Text textRole="footnote" className="text-foreground">{label}</Text>
        <Text textRole="footnote" tabular className="text-foreground-muted">{formatMemoryBytes(bytes)}</Text>
      </View>
      <View className="h-1.5 overflow-hidden rounded-full bg-subtle">
        <View className="h-full rounded-full bg-foreground-muted" style={{ width: `${ratio}%` }} />
      </View>
    </View>
  );
}

function TabularStatRow({ label, value }: { readonly label: string; readonly value: string }) {
  return (
    <View className="flex-row items-center justify-between px-4 py-3">
      <Text textRole="body" className="text-foreground">{label}</Text>
      <Text textRole="footnote" tabular className="text-foreground-muted">{value}</Text>
    </View>
  );
}

// Kept outside the component: the React Compiler cannot compile conditionals inside try blocks.
function compactNotice(freed: number): string {
  return freed > 0 ? `Compacted memory, freed ${formatMemoryBytes(freed)}` : "Compacted memory, already compact";
}

export function MemoryV2Screen({ environmentId, initialTab = "overview", snapshot: providedSnapshot, actions }: MemoryV2ScreenProps) {
  const config = useAtomValue(serverEnvironment.configValueAtom(environmentId));
  const { savedConnectionsById } = useSavedRemoteConnections();
  const deviceLabel =
    providedSnapshot?.deviceLabel ??
    savedConnectionsById[environmentId]?.environmentLabel ??
    config?.environment.label ??
    "GOAT 2 host";

  if (!providedSnapshot) {
    return (
      <ScreenScrollView contentInsetAdjustmentBehavior="automatic">
        <View className="gap-4 px-4 py-4">
          <View className="gap-1">
            <Text textRole="title" className="font-goat-semibold text-foreground">{`Memory · ${deviceLabel}`}</Text>
            <Text textRole="footnote" className="text-foreground-muted">
              Plain Markdown files that GOAT remembers across conversations.
            </Text>
          </View>
          <SettingsSection title="Not available on mobile yet">
            <View className="gap-2 px-4 py-3">
              <Text textRole="body" className="text-foreground">
                Live Memory v2 sync is not connected on mobile for this GOAT 2 host yet.
              </Text>
              <Text textRole="footnote" className="text-foreground-muted">
                Manage Memory files, recent changes, dreaming, and semantic search from GOAT 2 Desktop or Web.
              </Text>
            </View>
          </SettingsSection>
        </View>
      </ScreenScrollView>
    );
  }

  return (
    <MemoryV2ConnectedScreen
      initialTab={initialTab}
      baseSnapshot={providedSnapshot}
      deviceLabel={deviceLabel}
      actions={actions ?? null}
    />
  );
}

function MemoryV2ConnectedScreen({
  initialTab,
  baseSnapshot,
  deviceLabel,
  actions,
}: {
  readonly initialTab: MemoryV2Tab;
  readonly baseSnapshot: MemoryV2Snapshot;
  readonly deviceLabel: string;
  readonly actions: MemoryV2Actions | null;
}) {
  const [activeTab, setActiveTab] = useState<MemoryV2Tab>(initialTab);
  const [scope, setScope] = useState<MemoryV2Scope>("all");
  const [searchDraft, setSearchDraft] = useState("");
  const [submittedQuery, setSubmittedQuery] = useState("");
  const [selectedPath, setSelectedPath] = useState<string | null>(baseSnapshot.files[0]?.path ?? null);
  const [removedPaths, setRemovedPaths] = useState<readonly string[]>([]);
  const [confirmRemovePath, setConfirmRemovePath] = useState<string | null>(null);
  const [forgetTarget, setForgetTarget] = useState<MemoryV2FileItem | null>(null);
  const [notice, setNotice] = useState<string | null>(null);
  const [historyFilter, setHistoryFilter] = useState<"all" | MemoryV2HistoryRunKind>("all");
  const [expandedRunIds, setExpandedRunIds] = useState<readonly string[]>([]);
  const [showDiffMeta, setShowDiffMeta] = useState(false);
  const [confirmRevertRunId, setConfirmRevertRunId] = useState<string | null>(null);
  const [revertedRunIds, setRevertedRunIds] = useState<readonly string[]>([]);
  const [overrides, setOverrides] = useState<ConfigOverrides>({});

  const memoryEnabled = overrides.memoryEnabled ?? baseSnapshot.memoryEnabled;
  const retention = overrides.retention ?? baseSnapshot.episodicRetention;
  const requireL1Approval = overrides.requireL1Approval ?? baseSnapshot.dreamRequireL1Approval;
  const dreamEnabled = overrides.dreamEnabled ?? baseSnapshot.dreamEnabled;
  const dreamStage = overrides.dreamStage !== undefined ? overrides.dreamStage : baseSnapshot.dreamStage;
  const semanticEnabled = overrides.semanticEnabled ?? baseSnapshot.semantic.enabled;
  const syncEnabled = overrides.syncEnabled ?? baseSnapshot.sync.enabled;

  const visibleFiles = baseSnapshot.files.filter((file) => !removedPaths.includes(file.path));
  const groupedSections = groupMemoryV2Files(visibleFiles, scope);
  const searchHits = filterMemoryV2Search(visibleFiles, submittedQuery, scope);
  const selectedFile = visibleFiles.find((file) => file.path === selectedPath) ?? visibleFiles[0] ?? null;
  const effectiveBots = baseSnapshot.bots.map((bot) => ({
    ...bot,
    excludeSharedMemory: overrides.botIsolation?.[bot.botId] ?? bot.excludeSharedMemory,
  }));
  const effectiveSlots = resolveEffectivePromptSlots({ ...baseSnapshot, bots: effectiveBots }, scope);
  const historyDayGroups = groupHistoryRunsByDay(baseSnapshot.historyRuns, historyFilter);

  const runAction = async (
    handler: (() => Promise<void> | void) | undefined,
    onSuccess: () => void,
  ) => {
    if (!handler) {
      setNotice("This action is not connected to the host yet.");
      return;
    }
    try {
      await handler();
      onSuccess();
    } catch (error) {
      const message = error instanceof Error && error.message.trim().length > 0
        ? error.message.trim()
        : "The host could not complete this request.";
      setNotice(message);
    }
  };

  const handleRemoveFile = async (path: string) => {
    await runAction(
      actions?.onRemoveFile ? () => actions.onRemoveFile?.(path) : undefined,
      () => {
        setRemovedPaths((prev) => (prev.includes(path) ? prev : [...prev, path]));
        setConfirmRemovePath(null);
        setNotice(`Removed ${path}. You can restore it from History.`);
      },
    );
  };

  const handlePermanentForget = async (file: MemoryV2FileItem) => {
    await runAction(
      actions?.onPermanentForgetFile ? () => actions.onPermanentForgetFile?.(file.path) : undefined,
      () => {
        setRemovedPaths((prev) => (prev.includes(file.path) ? prev : [...prev, file.path]));
        setForgetTarget(null);
        setNotice(`Permanently forgot ${file.path}.`);
      },
    );
  };

  const handleConfirmRevert = async (run: MemoryV2HistoryRun) => {
    const handler = actions?.onRevertRun;
    if (!handler) {
      setNotice("Revert is not connected to the host yet.");
      return;
    }
    try {
      const feedback = await handler(run.runId);
      setRevertedRunIds((prev) => (prev.includes(run.runId) ? prev : [...prev, run.runId]));
      setConfirmRevertRunId(null);
      const parts = [`Reverted ${feedback.restoredCount} file(s).`];
      if (feedback.skippedTombstoned > 0) parts.push(`${feedback.skippedTombstoned} permanently forgotten item(s) stayed removed.`);
      if (feedback.mergedPaths.length > 0) parts.push(`Preserved later edits in: ${feedback.mergedPaths.join(", ")}`);
      setNotice(parts.join(" "));
    } catch (error) {
      const message = error instanceof Error && error.message.trim().length > 0
        ? error.message.trim()
        : "Could not revert this run.";
      setNotice(message);
    }
  };

  const handleCompact = async () => {
    const handler = actions?.onCompact;
    if (!handler) {
      setNotice("Compact is not connected to the host yet.");
      return;
    }
    try {
      const freed = await handler();
      setNotice(compactNotice(freed));
    } catch (error) {
      const message = error instanceof Error && error.message.trim().length > 0
        ? error.message.trim()
        : "Could not compact memory.";
      setNotice(message);
    }
  };

  return (
    <ScreenScrollView contentInsetAdjustmentBehavior="automatic">
      <View className="gap-4 px-4 py-4">
        <View className="gap-1">
          <Text textRole="title" className="font-goat-semibold text-foreground">{`Memory · ${deviceLabel}`}</Text>
          <Text textRole="footnote" className="text-foreground-muted">
            Plain Markdown files that GOAT remembers across conversations.
          </Text>
        </View>

        <SegmentedControl role="tab" options={TAB_OPTIONS} selected={activeTab} onSelect={setActiveTab} />

        {notice ? (
          <View className="flex-row items-center justify-between gap-2 rounded-2xl border border-border bg-grouped-card px-4 py-3">
            <Text textRole="footnote" className="flex-1 text-foreground">{notice}</Text>
            <Pressable accessibilityRole="button" accessibilityLabel="Dismiss notice" onPress={() => setNotice(null)}>
              <Text textRole="footnote" className="font-goat-medium text-foreground-muted">Dismiss</Text>
            </Pressable>
          </View>
        ) : null}

        {activeTab === "overview" ? (
          <View className="gap-4">
            <View className="flex-row flex-wrap gap-2">
              <FilterChip label="All" selected={scope === "all"} onPress={() => setScope("all")} />
              <FilterChip label="Shared" selected={scope === "shared"} onPress={() => setScope("shared")} />
              {effectiveBots.map((bot) => {
                const value: MemoryV2Scope = `bot:${bot.botId}`;
                return <FilterChip key={bot.botId} label={`Bot: ${bot.name}`} selected={scope === value} onPress={() => setScope(value)} />;
              })}
            </View>

            <SettingsSection title="Search memory">
              <View className="gap-2 p-3">
                <AppTextInput
                  accessibilityLabel="Search memory"
                  placeholder="Search memory..."
                  value={searchDraft}
                  onChangeText={setSearchDraft}
                  onSubmitEditing={() => setSubmittedQuery(searchDraft)}
                  returnKeyType="search"
                />
                <View className="flex-row gap-2">
                  <FilterChip label="Search" selected={false} onPress={() => setSubmittedQuery(searchDraft)} />
                  {submittedQuery.trim().length > 0 ? (
                    <FilterChip label="Clear" selected={false} onPress={() => { setSearchDraft(""); setSubmittedQuery(""); }} />
                  ) : null}
                </View>
              </View>
              {submittedQuery.trim().length > 0 ? (
                searchHits.length > 0 ? (
                  searchHits.map((hit) => (
                    <SettingsRow
                      key={hit.path}
                      icon="magnifyingglass"
                      label={hit.path}
                      value={`${hit.matchKind === "hybrid" ? "Hybrid" : hit.matchKind === "semantic" ? "Semantic" : "Exact"} · ${hit.snippet}`}
                      valuePosition="below"
                      onPress={() => setSelectedPath(hit.path)}
                    />
                  ))
                ) : (
                  <View className="px-4 py-3">
                    <Text textRole="footnote" className="text-foreground-muted">
                      No matches found. That does not prove it was never saved.
                    </Text>
                  </View>
                )
              ) : null}
            </SettingsSection>

            {groupedSections.length === 0 ? (
              <SettingsSection title="Memory files">
                <View className="gap-1 px-4 py-4">
                  <Text textRole="body" className="font-goat-medium text-foreground">No memory files yet</Text>
                  <Text textRole="footnote" className="text-foreground-muted">
                    Create USER.md or start a conversation to build memory.
                  </Text>
                </View>
              </SettingsSection>
            ) : (
              groupedSections.map((section) => (
                <SettingsSection key={section.group} title={section.label}>
                  {section.files.map((file) => (
                    <SettingsRow
                      key={file.path}
                      icon={file.group === "core" ? "doc.text" : "folder"}
                      label={file.filingOnly ? `${file.path} (filing)` : file.path}
                      value={`${formatMemoryBytes(file.bytes)} · ${file.synced ? "Synced" : "Local only"}`}
                      onPress={() => { setSelectedPath(file.path); setConfirmRemovePath(null); }}
                    />
                  ))}
                </SettingsSection>
              ))
            )}

            {selectedFile ? (
              <SettingsSection
                title={`Selected file · ${selectedFile.path}`}
                footer={`Updated ${formatMemoryDateLabel(selectedFile.updatedAt)} · ${formatMemoryBytes(selectedFile.bytes)}`}
              >
                <View className="gap-3 px-4 py-3">
                  <View className="gap-1">
                    <Text textRole="footnote" className="font-goat-semibold text-foreground-muted">Current facts</Text>
                    {selectedFile.currentFacts.length > 0 ? (
                      selectedFile.currentFacts.map((fact, idx) => (
                        <Text key={`current-${idx}`} textRole="footnote" className="text-foreground">{`- ${fact}`}</Text>
                      ))
                    ) : (
                      <Text textRole="footnote" className="text-foreground-muted">No current facts recorded in this file.</Text>
                    )}
                  </View>
                  {selectedFile.historyEntries.length > 0 ? (
                    <View className="gap-1">
                      <Text textRole="footnote" className="font-goat-semibold text-foreground-muted">History entries</Text>
                      {selectedFile.historyEntries.map((entry, idx) => (
                        <Text key={`history-${idx}`} textRole="footnote" className="text-foreground-muted">{`- ${entry}`}</Text>
                      ))}
                    </View>
                  ) : null}
                </View>

                {confirmRemovePath === selectedFile.path ? (
                  <View className="gap-2 border-t border-border px-4 py-3">
                    <Text textRole="footnote" className="text-foreground">
                      Remove this file from memory? You can restore it from History.
                    </Text>
                    <SettingsActionRow icon="trash" label="Confirm remove" tone="danger" onPress={() => { void handleRemoveFile(selectedFile.path); }} />
                    <SettingsActionRow icon="xmark" label="Cancel" onPress={() => setConfirmRemovePath(null)} />
                  </View>
                ) : (
                  <SettingsActionRow icon="trash" label="Remove" onPress={() => setConfirmRemovePath(selectedFile.path)} />
                )}
                <SettingsActionRow icon="exclamationmark.triangle" label="Permanent Forget..." tone="danger" onPress={() => setForgetTarget(selectedFile)} />
              </SettingsSection>
            ) : null}

            <SettingsSection title="Effective Prompt" footer="Exact memory slots loaded at session start and their independent character budgets.">
              {effectiveSlots.map((slot) => (
                <View key={slot.slot} className="gap-1 border-b border-border px-4 py-3">
                  <View className="flex-row items-center justify-between gap-2">
                    <Text textRole="body" className="font-goat-medium text-foreground">{slot.path ?? slot.slot}</Text>
                    <Text textRole="footnote" tabular className="text-foreground-muted">
                      {slot.included ? `${slot.charsUsed.toLocaleString("en-US")} / ${slot.charsBudget.toLocaleString("en-US")} chars` : "Excluded"}
                    </Text>
                  </View>
                  {slot.reason ? <Text textRole="footnote" className="text-foreground-muted">{slot.reason}</Text> : null}
                  {slot.truncatedChars > 0 ? (
                    <Text textRole="footnote" tabular className="text-foreground-muted">
                      {`Truncated by ${slot.truncatedChars} chars; agent can call memory.read for full file.`}
                    </Text>
                  ) : null}
                </View>
              ))}
            </SettingsSection>
          </View>
        ) : null}

        {activeTab === "history" ? (
          <View className="gap-4">
            <View className="flex-row flex-wrap gap-2">
              {HISTORY_FILTERS.map((item) => (
                <FilterChip key={item.id} label={item.label} selected={historyFilter === item.id} onPress={() => setHistoryFilter(item.id)} />
              ))}
            </View>
            {historyDayGroups.length === 0 ? (
              <SettingsSection title="Recent changes">
                <View className="px-4 py-4">
                  <Text textRole="footnote" className="text-foreground-muted">No history runs recorded yet.</Text>
                </View>
              </SettingsSection>
            ) : (
              historyDayGroups.map((dayGroup) => (
                <SettingsSection key={dayGroup.dayLabel} title={dayGroup.dayLabel}>
                  {dayGroup.runs.map((run) => {
                    const isExpanded = expandedRunIds.includes(run.runId);
                    const isReverted = Boolean(run.revertedBy) || revertedRunIds.includes(run.runId);
                    return (
                      <View key={run.runId} className="gap-2 border-b border-border px-4 py-3">
                        <View className="flex-row items-center justify-between gap-2">
                          <Text textRole="body" className="flex-1 font-goat-medium text-foreground">{run.summary}</Text>
                          {isReverted ? <Text textRole="footnote" className="text-foreground-muted">Reverted</Text> : null}
                        </View>
                        <Text textRole="footnote" tabular className="text-foreground-muted">
                          {`${run.kind} · ${formatMemoryDateLabel(run.at)} · ${run.deviceLabel} · ${run.files.length === 1 ? "1 file" : `${run.files.length} files`}`}
                        </Text>
                        <View className="flex-row flex-wrap gap-2 pt-1">
                          <FilterChip
                            label={isExpanded ? "Hide diff" : "View diff"}
                            selected={isExpanded}
                            onPress={() => setExpandedRunIds((prev) => (prev.includes(run.runId) ? prev.filter((id) => id !== run.runId) : [...prev, run.runId]))}
                          />
                          {run.revertible && !isReverted ? (
                            confirmRevertRunId === run.runId ? (
                              <>
                                <FilterChip label="Confirm revert" selected onPress={() => { void handleConfirmRevert(run); }} />
                                <FilterChip label="Cancel" selected={false} onPress={() => setConfirmRevertRunId(null)} />
                              </>
                            ) : (
                              <FilterChip label="Revert" selected={false} onPress={() => setConfirmRevertRunId(run.runId)} />
                            )
                          ) : null}
                        </View>
                        {isExpanded ? (
                          <View className="gap-2 rounded-xl border border-border bg-screen p-3">
                            {run.files.map((fileDiff) => {
                              const parsed = parseAccessibleDiffLines(fileDiff.unifiedDiff, showDiffMeta);
                              return (
                                <View key={fileDiff.path} className="gap-1">
                                  <Text textRole="footnote" className="font-goat-semibold text-foreground">{fileDiff.path}</Text>
                                  {parsed.hiddenMetaCount > 0 ? (
                                    <Pressable accessibilityRole="button" onPress={() => setShowDiffMeta((prev) => !prev)}>
                                      <Text textRole="footnote" tabular className="text-foreground-muted">
                                        {showDiffMeta ? "Hide metadata" : `Hiding ${parsed.hiddenMetaCount} timestamp metadata lines · Show metadata`}
                                      </Text>
                                    </Pressable>
                                  ) : null}
                                  {parsed.lines.map((line, index) => (
                                    <Text
                                      key={`${fileDiff.path}-${index}`}
                                      accessibilityLabel={line.kind === "add" ? `Added line: ${line.text}` : line.kind === "remove" ? `Removed line: ${line.text}` : line.text}
                                      textRole="footnote"
                                      className={line.kind === "add" ? "text-foreground" : line.kind === "remove" ? "text-danger-foreground" : "text-foreground-muted"}
                                    >
                                      {`${line.kind === "add" ? "+" : line.kind === "remove" ? "-" : " "} ${line.text}`}
                                    </Text>
                                  ))}
                                </View>
                              );
                            })}
                          </View>
                        ) : null}
                      </View>
                    );
                  })}
                </SettingsSection>
              ))
            )}
          </View>
        ) : null}

        {activeTab === "configure" ? (
          <View className="gap-4">
            <SettingsSection title="Memory & retention" footer="Control whether GOAT uses memory and how long daily notes are kept.">
              <SettingsSwitchRow
                icon="brain"
                label="Use GOAT memory in conversations"
                value={memoryEnabled}
                disabled={!actions?.onToggleMemory}
                onValueChange={(next) => {
                  void runAction(
                    actions?.onToggleMemory ? () => actions.onToggleMemory?.(next) : undefined,
                    () => setOverrides((prev) => ({ ...prev, memoryEnabled: next })),
                  );
                }}
              />
              <View className="gap-2 px-4 py-3">
                <Text textRole="footnote" className="text-foreground-muted">Keep daily notes</Text>
                <SegmentedControl
                  size="compact"
                  options={RETENTION_OPTIONS}
                  selected={retention}
                  onSelect={(next) => {
                    void runAction(
                      actions?.onChangeRetention ? () => actions.onChangeRetention?.(next) : undefined,
                      () => setOverrides((prev) => ({ ...prev, retention: next })),
                    );
                  }}
                />
              </View>
              <SettingsSwitchRow
                icon="checkmark.circle"
                label="Require approval before Dreaming edits MEMORY.md"
                subtitle="Holds global rule updates for 1-click review instead of applying automatically."
                value={requireL1Approval}
                disabled={!actions?.onToggleL1Approval}
                onValueChange={(next) => {
                  void runAction(
                    actions?.onToggleL1Approval ? () => actions.onToggleL1Approval?.(next) : undefined,
                    () => setOverrides((prev) => ({ ...prev, requireL1Approval: next })),
                  );
                }}
              />
            </SettingsSection>

            <SettingsSection
              title="Consolidation (Dreaming)"
              footer={
                baseSnapshot.isDreamLeader
                  ? "Organizes daily notes into topic pages every 24 hours after 5 or more conversations."
                  : `Managed by Home device (${baseSnapshot.dreamLeaderDevice}). Manual runs queue on Home.`
              }
            >
              <SettingsSwitchRow
                icon="sparkles"
                label="Automatic dreaming"
                value={dreamEnabled}
                disabled={!actions?.onToggleDreamEnabled}
                onValueChange={(next) => {
                  void runAction(
                    actions?.onToggleDreamEnabled ? () => actions.onToggleDreamEnabled?.(next) : undefined,
                    () => setOverrides((prev) => ({ ...prev, dreamEnabled: next })),
                  );
                }}
              />
              <SettingsRow icon="house" label="Home leader" value={baseSnapshot.dreamLeaderDevice} />
              <SettingsRow icon="clock" label="Last run" value={formatMemoryDateLabel(baseSnapshot.dreamLastRunAt)} />
              <TabularStatRow label="Pending sessions" value={`${baseSnapshot.dreamPendingSessions} sessions pending`} />
              {dreamStage ? (
                <View className="gap-2 border-t border-border px-4 py-3">
                  <View className="flex-row flex-wrap gap-2">
                    {DREAM_STAGE_ORDER.map((stage) => (
                      <Text key={stage.id} textRole="footnote" className={stage.id === dreamStage ? "font-goat-semibold text-foreground" : "text-foreground-muted"}>
                        {stage.label}
                      </Text>
                    ))}
                  </View>
                  <SettingsActionRow
                    icon="xmark"
                    label="Cancel"
                    disabled={!actions?.onCancelDream}
                    onPress={() => {
                      void runAction(
                        actions?.onCancelDream ? () => actions.onCancelDream?.() : undefined,
                        () => {
                          setOverrides((prev) => ({ ...prev, dreamStage: null }));
                          setNotice("Consolidation cancelled.");
                        },
                      );
                    }}
                  />
                </View>
              ) : (
                <SettingsActionRow
                  icon="play"
                  label="Dream now"
                  disabled={!actions?.onDreamNow}
                  onPress={() => {
                    void runAction(
                      actions?.onDreamNow ? () => actions.onDreamNow?.() : undefined,
                      () => {
                        setOverrides((prev) => ({ ...prev, dreamStage: "collect" }));
                        setNotice("Consolidation started on Home leader.");
                      },
                    );
                  }}
                />
              )}
            </SettingsSection>

            <SettingsSection
              title={`Local semantic search (${baseSnapshot.semantic.modelLabel})`}
              footer="Uses Bekko a8m (MIT) locally to recall relevant pages by meaning, with instant keyword fallback."
            >
              <SettingsSwitchRow
                icon="magnifyingglass"
                label="Semantic recall"
                value={semanticEnabled}
                disabled={!actions?.onToggleSemantic}
                onValueChange={(next) => {
                  void runAction(
                    actions?.onToggleSemantic ? () => actions.onToggleSemantic?.(next) : undefined,
                    () => setOverrides((prev) => ({ ...prev, semanticEnabled: next })),
                  );
                }}
              />
              <SettingsRow icon="info.circle" label="Local search model" value={formatSemanticStateLabel(baseSnapshot.semantic)} valuePosition="below" />
              <TabularStatRow label="Indexed sections" value={`${baseSnapshot.semantic.indexedSections} indexed sections`} />
              {baseSnapshot.semantic.state === "not_downloaded" || baseSnapshot.semantic.state === "error" ? (
                <SettingsActionRow
                  icon="arrow.down.circle"
                  label={baseSnapshot.semantic.state === "error" ? "Retry download" : "Download model"}
                  disabled={!actions?.onSemanticAction}
                  onPress={() => {
                    void runAction(
                      actions?.onSemanticAction ? () => actions.onSemanticAction?.("download") : undefined,
                      () => setNotice("Model download started."),
                    );
                  }}
                />
              ) : null}
              <SettingsActionRow
                icon="arrow.clockwise"
                label="Rebuild index"
                disabled={!actions?.onSemanticAction}
                onPress={() => {
                  void runAction(
                    actions?.onSemanticAction ? () => actions.onSemanticAction?.("rebuild") : undefined,
                    () => setNotice("Search index rebuild started."),
                  );
                }}
              />
            </SettingsSection>

            <SettingsSection
              title="Sync across devices (Pen 2)"
              footer="Copies shared memory to your trusted GOAT devices over Pen 2. Thread notes stay on each device."
            >
              <SettingsSwitchRow
                icon="point.3.connected.trianglepath.dotted"
                label="Sync across your devices"
                value={syncEnabled}
                disabled={!actions?.onToggleSync}
                onValueChange={(next) => {
                  void runAction(
                    actions?.onToggleSync ? () => actions.onToggleSync?.(next) : undefined,
                    () => setOverrides((prev) => ({ ...prev, syncEnabled: next })),
                  );
                }}
              />
              <TabularStatRow label="Pending removals" value={String(baseSnapshot.sync.pendingRemovals)} />
              {baseSnapshot.sync.peers.length > 0 ? (
                baseSnapshot.sync.peers.map((peer) => (
                  <SettingsRow
                    key={peer.deviceId}
                    icon="desktopcomputer"
                    label={peer.name}
                    value={`${peer.connected ? "Connected" : "Offline"} · ${formatMemoryDateLabel(peer.lastSyncAt)}`}
                    valuePosition="below"
                  />
                ))
              ) : (
                <View className="px-4 py-3">
                  <Text textRole="footnote" className="text-foreground-muted">No other devices are paired yet.</Text>
                </View>
              )}
              <SettingsActionRow
                icon="arrow.clockwise"
                label="Sync now"
                disabled={!actions?.onSyncNow}
                onPress={() => {
                  void runAction(
                    actions?.onSyncNow ? () => actions.onSyncNow?.() : undefined,
                    () => setNotice("Sync started."),
                  );
                }}
              />
            </SettingsSection>

            <SettingsSection title="Per-bot memory isolation" footer="Choose whether each bot can read and contribute to shared account memory.">
              {effectiveBots.length === 0 ? (
                <View className="px-4 py-3">
                  <Text textRole="footnote" className="text-foreground-muted">No bots configured yet.</Text>
                </View>
              ) : (
                effectiveBots.map((bot) => (
                  <View key={bot.botId} className="border-b border-border">
                    <SettingsSwitchRow
                      icon="person.2"
                      label={bot.name}
                      subtitle="Exclude shared account memory"
                      value={bot.excludeSharedMemory}
                      disabled={!actions?.onToggleBotExcludeShared}
                      onValueChange={(next) => {
                        void runAction(
                          actions?.onToggleBotExcludeShared
                            ? () => actions.onToggleBotExcludeShared?.(bot.botId, next)
                            : undefined,
                          () =>
                            setOverrides((prev) => ({
                              ...prev,
                              botIsolation: { ...prev.botIsolation, [bot.botId]: next },
                            })),
                        );
                      }}
                    />
                    <SettingsActionRow
                      icon="eye"
                      label={`Preview effective prompt · ${bot.name}`}
                      onPress={() => { setScope(`bot:${bot.botId}`); setActiveTab("overview"); }}
                    />
                  </View>
                ))
              )}
            </SettingsSection>

            <SettingsSection title="Storage health" footer="Space used by saved memory files, recent changes, search index, and sync queue.">
              <StorageMeterRow label="Memory files" bytes={baseSnapshot.storage.filesBytes} quotaBytes={baseSnapshot.storage.quotaBytes} />
              <StorageMeterRow label="Recent changes" bytes={baseSnapshot.storage.historyBytes} quotaBytes={baseSnapshot.storage.quotaBytes} />
              <StorageMeterRow label="Search index" bytes={baseSnapshot.storage.searchIndexBytes} quotaBytes={baseSnapshot.storage.quotaBytes} />
              <StorageMeterRow label="Sync queue" bytes={baseSnapshot.storage.syncQueueBytes} quotaBytes={baseSnapshot.storage.quotaBytes} />
              <SettingsActionRow
                icon="internaldrive"
                label="Compact"
                disabled={!actions?.onCompact}
                onPress={() => { void handleCompact(); }}
              />
            </SettingsSection>
          </View>
        ) : null}
      </View>

      {forgetTarget ? (
        <Modal visible transparent animationType="none" onRequestClose={() => setForgetTarget(null)}>
          <View className="flex-1 justify-center bg-screen p-6" accessibilityViewIsModal>
            <View className="gap-3 rounded-2xl border border-border bg-grouped-card p-5">
              <Text textRole="headline" className="font-goat-semibold text-foreground">Permanently forget this memory file?</Text>
              <Text textRole="footnote" className="text-foreground-muted">
                Removes the file, scrubs its history versions, clears it from search, and prevents it from returning.
              </Text>
              <Text textRole="footnote" tabular className="text-foreground">
                {`Purge scope: 1 files, ${forgetTarget.historyVersionCount} history versions, search index, and ${baseSnapshot.syncedDeviceCount}/${baseSnapshot.totalDeviceCount} synced devices.`}
              </Text>
              {baseSnapshot.hasGitDir ? (
                <Text textRole="footnote" className="text-danger-foreground">
                  A .git folder was detected inside your memory directory. Git commit history may still keep removed text until cleaned separately.
                </Text>
              ) : null}
              <Text textRole="footnote" className="text-foreground-muted">
                Permanent forget always works, even when memory storage is full.
              </Text>
              <SettingsActionRow icon="xmark" label="Cancel" onPress={() => setForgetTarget(null)} />
              <SettingsActionRow icon="exclamationmark.triangle" label="Permanent Forget" tone="danger" onPress={() => { void handlePermanentForget(forgetTarget); }} />
            </View>
          </View>
        </Modal>
      ) : null}
    </ScreenScrollView>
  );
}
