import { claimMemoryUndo, clearQueuedMemoryUndo, enterMemoryUndoScreen, failQueuedMemoryUndo, forgetQueuedMemoryUndo, queueMemoryUndo, readQueuedMemoryUndo, releaseMemoryUndo, subscribeMemoryUndo } from "./memoryUndoQueue";
import { useAtomValue } from "@effect/atom-react";
import type { EnvironmentId } from "@goat2/contracts";
import { useEffect, useRef, useState, type ComponentProps, type ReactNode } from "react";
import { AccessibilityInfo, Platform, Pressable, View } from "react-native";
import { AdaptiveOverlayFrame, AdaptiveSheetContainer } from "../../components/ui/AdaptiveSheetContainer";
import { useSafeAreaInsets } from "react-native-safe-area-context";

import { AppText as Text, AppTextInput } from "../../components/ui/AppText";
import { ListRowLayout } from "../../components/ui/ListRowLayout";
import { ScreenScrollView } from "../../components/ui/ScreenScrollView";
import { SegmentedControl } from "../../components/ui/SegmentedControl";
import { serverEnvironment } from "../../state/server";
import { useSavedRemoteConnections } from "../../state/use-remote-environment-registry";
import { SettingsActionRow } from "./components/SettingsActionRow";
import { SettingsRow } from "./components/SettingsRow";
import { SettingsSection } from "./components/SettingsSection";
import { SettingsSwitchRow } from "./components/SettingsSwitchRow";
import { useFormattingLocale, useGT } from "../../i18n/I18nProvider";
import { confirmResetMobileBotMemory } from "../../lib/goat2SessionActions";

export type MemoryV2Tab = "overview" | "history" | "configure";
export type MemoryV2Scope = "all" | "shared" | `bot:${string}`;
export type MemoryV2EpisodicRetention = "never" | "30d" | "90d";
export type MemoryV2SemanticState =
  | "disabled" | "not_downloaded" | "downloading" | "ready_warm" | "ready_unloaded" | "fallback_fts_only" | "error";
export type MemoryV2FileGroup =
  | "core" | "conflicts" | "projects" | "machines" | "companies" | "people"
  | "concepts" | "sites" | "agent" | "bots" | "episodic" | "threads" | "other" | "tasks" | "external";
export type MemoryV2HistoryRunKind = "dreaming" | "extraction" | "edit" | "remove" | "revert";
export type MemoryV2DreamStage = "collect" | "consolidate" | "gate" | "commit";

export interface MemoryV2FileItem {
  readonly id: string;
  readonly path: string;
  readonly title: string;
  readonly group: MemoryV2FileGroup;
  readonly botId?: string | null;
  readonly entityKind?: string;
  readonly bytes: number;
  readonly updatedAt: string;
  readonly synced: boolean;
  readonly hasConflict?: boolean;
  readonly filingOnly?: boolean;
  readonly currentFacts: readonly string[];
  readonly historyEntries: readonly string[];
  readonly historyVersionCount: number;
  readonly contentLoaded?: boolean;
}

export interface MemoryV2SearchHit {
  readonly path: string;
  readonly line?: number;
  readonly endLine?: number;
  readonly excerpt: string;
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
  readonly deviceId?: string;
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
  readonly externalSources?: { readonly state: "ready" | "error"; readonly sources: readonly { readonly id: string; readonly label: string; readonly state: string; readonly fileCount: number; readonly lastIndexedAt?: string }[] };
  readonly files: readonly MemoryV2FileItem[];
  readonly historyRuns: readonly MemoryV2HistoryRun[];
  readonly bots: readonly MemoryV2BotConfig[];
  /** False when the host has no phone-safe bot-configuration projection. */
  readonly botConfigurationAvailable?: boolean;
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
  readonly onResetBotMemory?: (botId: string) => Promise<void> | void;
  readonly onCompact?: () => Promise<number> | number;
  readonly onRemoveFile?: (path: string) => Promise<{ readonly content: string }>;
  readonly onUndoRemove?: (path: string, content: string) => Promise<"restored" | "conflict">;
  readonly onPermanentForgetFile?: (path: string) => Promise<void> | void;
  readonly onLoadFileHistory?: (path: string) => Promise<MemoryV2FileItem>;
  readonly onSearch?: (query: string) => Promise<{ readonly hits: readonly MemoryV2SearchHit[]; readonly incomplete: boolean }>;
  readonly onRevertRun?: (runId: string) => Promise<MemoryV2RevertFeedback> | MemoryV2RevertFeedback;
}

/** A provider row of Dreaming consent: whether it may receive sanitized memory for Dreaming. */
export interface MemoryV2DreamProvider {
  readonly instanceId: string;
  readonly name: string;
  /** Signed in and ready; a provider that is not can still be revoked while it holds a grant. */
  readonly canAuthorize: boolean;
}

export interface MemoryV2DreamConsent {
  /** Null while the host's providers are loading or could not be read; saved grants still show by id. */
  readonly providers: readonly MemoryV2DreamProvider[] | null;
  readonly authorized: readonly string[];
  /** Absent when this connection cannot change consent; the rows are then read-only. */
  readonly onSetConsent?: (instanceId: string, allowed: boolean) => Promise<void>;
}

/** How the Configure settings can be changed on this connection. */
export interface MemoryV2SettingsAccess {
  /** A save is in flight; every settings control waits for it. */
  readonly busy: boolean;
  /** Why the settings are read-only here (offline, older host, no permission), or null when they can change. */
  readonly unavailableReason: string | null;
}

export interface MemoryV2ScreenProps {
  readonly environmentId: EnvironmentId;
  readonly initialTab?: MemoryV2Tab;
  readonly snapshot?: MemoryV2Snapshot | null;
  readonly actions?: MemoryV2Actions | null;
  readonly online?: boolean;
  readonly dreamConsent?: MemoryV2DreamConsent | null;
  readonly settingsAccess?: MemoryV2SettingsAccess | null;
  readonly topBanner?: ReactNode;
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

export const FORBIDDEN_MEMORY_JARGON_PATTERN = /\b(?:vector|vectors|hlc|lww)\b/i;

const FILE_GROUP_ORDER: readonly MemoryV2FileGroup[] = [
  "core", "people", "projects", "agent", "tasks", "episodic", "external",
  "concepts", "sites", "machines", "bots", "threads", "conflicts", "companies", "other",
];
const FILE_GROUP_LABELS: Readonly<Record<MemoryV2FileGroup, string>> = {
  core: "Core", conflicts: "Conflicts", projects: "Projects", machines: "Machines",
  companies: "Companies", people: "People", concepts: "Concepts", sites: "Sites",
  tasks: "Tasks", external: "External Sources", agent: "Playbooks", bots: "Bots", episodic: "Recent notes", threads: "Threads", other: "Other",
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

export function formatMemoryDateLabel(
  value: string | null,
  neverLabel = "Never",
  locale = "en-US",
): string {
  if (!value) return neverLabel;
  const parsed = new Date(value);
  return Number.isNaN(parsed.getTime())
    ? value
    : parsed.toLocaleString(locale, { month: "short", day: "numeric", hour: "numeric", minute: "2-digit" });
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
  locale = "en-US",
): readonly { readonly dayLabel: string; readonly runs: readonly MemoryV2HistoryRun[] }[] {
  const buckets = new Map<string, MemoryV2HistoryRun[]>();
  for (const run of filter === "all" ? runs : runs.filter((entry) => entry.kind === filter)) {
    const parsed = new Date(run.at);
    const dayLabel = Number.isNaN(parsed.getTime())
      ? run.at
      : parsed.toLocaleDateString(locale, { month: "short", day: "numeric", year: "numeric" });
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
      modelLabel: "",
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
      className={selected ? "min-h-11 min-w-11 items-center justify-center rounded-full border border-foreground bg-foreground px-3 py-1.5" : "min-h-11 min-w-11 items-center justify-center rounded-full border border-border bg-grouped-card px-3 py-1.5"}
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
function compactNotice(freed: number, freedNotice: string, alreadyCompactNotice: string): string {
  return freed > 0 ? freedNotice : alreadyCompactNotice;
}

export function MemoryV2Screen({ environmentId, initialTab = "overview", snapshot: providedSnapshot, actions, online = true, dreamConsent, settingsAccess, topBanner }: MemoryV2ScreenProps) {
  const gt = useGT();
  const config = useAtomValue(serverEnvironment.configValueAtom(environmentId));
  const { savedConnectionsById } = useSavedRemoteConnections();
  const deviceLabel =
    providedSnapshot?.deviceLabel ??
    savedConnectionsById[environmentId]?.environmentLabel ??
    config?.environment.label ??
    gt("This device");

  if (!providedSnapshot) {
    return (
      <ScreenScrollView contentInsetAdjustmentBehavior="automatic">
        {topBanner}
        <View className="gap-4 px-4 py-4">
          <View className="gap-1">
            <Text textRole="title" className="font-goat-semibold text-foreground">{gt("Memory · {device}", { device: deviceLabel })}</Text>
            <Text textRole="footnote" className="text-foreground-muted">
              {gt("Plain Markdown files that GOAT remembers across conversations.")}
            </Text>
          </View>
          <SettingsSection title={gt("Memory is unavailable")}>
            <View className="gap-2 px-4 py-3">
              <Text textRole="body" className="text-foreground">
                {gt("This device did not provide a memory snapshot.")}
              </Text>
              <Text textRole="footnote" className="text-foreground-muted">
                {gt("Reconnect the device and try again.")}
              </Text>
            </View>
          </SettingsSection>
        </View>
      </ScreenScrollView>
    );
  }

  return (
    <MemoryV2ConnectedScreen
      environmentId={environmentId}
      initialTab={initialTab}
      baseSnapshot={providedSnapshot}
      deviceLabel={deviceLabel}
      actions={actions ?? null}
      online={online}
      dreamConsent={dreamConsent ?? null}
      settingsAccess={settingsAccess ?? null}
      topBanner={topBanner}
    />
  );
}

/** A setting shown as a value only: no drill-in chevron and no tap target, since nothing opens. */
function ReadOnlySettingRow({ icon, label, value }: { readonly icon: ComponentProps<typeof ListRowLayout>["icon"]; readonly label: string; readonly value: string }) {
  return (
    <View accessible accessibilityLabel={label + ", " + value} className="bg-grouped-card">
      <ListRowLayout icon={icon} label={label} detail={value} />
    </View>
  );
}

function MemoryV2ConnectedScreen({
  environmentId,
  initialTab,
  baseSnapshot,
  deviceLabel,
  actions,
  online,
  dreamConsent,
  settingsAccess,
  topBanner,
}: {
  readonly environmentId: EnvironmentId;
  readonly initialTab: MemoryV2Tab;
  readonly baseSnapshot: MemoryV2Snapshot;
  readonly deviceLabel: string;
  readonly actions: MemoryV2Actions | null;
  readonly online: boolean;
  readonly dreamConsent: MemoryV2DreamConsent | null;
  readonly settingsAccess: MemoryV2SettingsAccess | null;
  readonly topBanner?: ReactNode;
}) {
  const gt = useGT();
  const formattingLocale = useFormattingLocale();
  const [activeTab, setActiveTab] = useState<MemoryV2Tab>(initialTab);
  const [scope, setScope] = useState<MemoryV2Scope>("all");
  const [searchDraft, setSearchDraft] = useState("");
  const [submittedQuery, setSubmittedQuery] = useState("");
  const [searchVersion, setSearchVersion] = useState(0);
  const [searchState, setSearchState] = useState<{ loading: boolean; error: boolean; hits: readonly MemoryV2SearchHit[]; incomplete: boolean }>({ loading: false, error: false, hits: [], incomplete: false });
  const onSearch = actions?.onSearch;
  // oxlint-disable-next-line goat/react-effect-budget -- Ignore results from superseded searches, connections, and unmounted screens.
  useEffect(() => {
    if (!submittedQuery) return;
    let active = true;
    setSearchState({ loading: true, error: false, hits: [], incomplete: false });
    if (!onSearch) {
      setSearchState({ loading: false, error: true, hits: [], incomplete: false });
    } else {
      void onSearch(submittedQuery).then((result) => {
        if (active) setSearchState({ loading: false, error: false, hits: result.hits, incomplete: result.incomplete });
      }).catch(() => {
        if (active) setSearchState({ loading: false, error: true, hits: [], incomplete: false });
      });
    }
    return () => { active = false; };
  }, [onSearch, submittedQuery, searchVersion]);
  const submitSearch = () => {
    setSubmittedQuery(searchDraft.trim());
    setSearchVersion((version) => version + 1);
  };
  const [selectedPath, setSelectedPath] = useState<string | null>(baseSnapshot.files[0]?.path ?? null);
  const [removedPaths, setRemovedPaths] = useState<readonly string[]>([]);
  const [confirmRemovePath, setConfirmRemovePath] = useState<string | null>(null);
  const [removing, setRemoving] = useState(false);
  const removalBusy = useRef(false);
  const [undo, setUndo] = useState<{ path: string; content: string; failed: boolean; queued?: boolean } | null>(() => {
    const queued = readQueuedMemoryUndo();
    return queued && queued.environmentId === environmentId && queued.deviceId === baseSnapshot.deviceId ? { ...queued, failed: queued.failed ?? false, queued: true } : null;
  });
  // oxlint-disable-next-line goat/react-effect-budget -- Keep a background worker from racing the visible screen.
  useEffect(() => enterMemoryUndoScreen(environmentId), [environmentId]);
  // oxlint-disable-next-line goat/react-effect-budget -- Reflect a background completion if the screen reopens during a write.
  useEffect(() => subscribeMemoryUndo(() => {
    const queued = readQueuedMemoryUndo();
    setUndo((current) => current?.queued ? !queued ? null : queued.failed ? { ...current, failed: true } : current : current);
  }), []);
  const [undoBusy, setUndoBusy] = useState(false);
  const undoBusyRef = useRef(false);
  const [touchingUndo, setTouchingUndo] = useState(false);
  const [screenReader, setScreenReader] = useState(true);
  const undoRemaining = useRef(10_000);
  const undoGeneration = useRef(0);
  // oxlint-disable-next-line goat/react-effect-budget -- Track VoiceOver/TalkBack so the undo remains available while spoken.
  useEffect(() => {
    let active = true;
    void AccessibilityInfo.isScreenReaderEnabled().then((enabled) => { if (active) setScreenReader(enabled); }).catch(() => { /* Keep the undo pinned if accessibility state is unavailable. */ });
    const subscription = AccessibilityInfo.addEventListener("screenReaderChanged", setScreenReader);
    return () => { active = false; subscription.remove(); };
  }, []);
  // oxlint-disable-next-line goat/react-effect-budget -- The countdown pauses while touched, spoken, or a retry is needed.
  useEffect(() => {
    if (!undo || undo.failed || undo.queued || touchingUndo || screenReader || undoBusy || removing || !online) return;
    const start = Date.now();
    const generation = undoGeneration.current;
    const timer = setTimeout(() => setUndo(null), undoRemaining.current);
    return () => { clearTimeout(timer); if (undoGeneration.current === generation) undoRemaining.current = Math.max(0, undoRemaining.current - (Date.now() - start)); };
  }, [undo, touchingUndo, screenReader, undoBusy, removing, online]);
  const [forgetTarget, setForgetTarget] = useState<MemoryV2FileItem | null>(null);
  const [notice, setNotice] = useState<string | null>(null);
  const [entityFilter, setEntityFilter] = useState("all");
  const [historyFilter, setHistoryFilter] = useState<"all" | MemoryV2HistoryRunKind>("all");
  const [expandedRunIds, setExpandedRunIds] = useState<readonly string[]>([]);
  const [showDiffMeta, setShowDiffMeta] = useState(false);
  const [confirmRevertRunId, setConfirmRevertRunId] = useState<string | null>(null);
  const [revertedRunIds, setRevertedRunIds] = useState<readonly string[]>([]);
  const [overrides, setOverrides] = useState<ConfigOverrides>({});
  // A new host value (saved here or on another device) replaces what this screen last set for it.
  const hostConfig = [baseSnapshot.memoryEnabled, baseSnapshot.episodicRetention, baseSnapshot.dreamRequireL1Approval, baseSnapshot.dreamEnabled].join("|");
  const [seenHostConfig, setSeenHostConfig] = useState(hostConfig);
  if (seenHostConfig !== hostConfig) {
    setSeenHostConfig(hostConfig);
    setOverrides(({ memoryEnabled: _memoryEnabled, retention: _retention, requireL1Approval: _requireL1Approval, dreamEnabled: _dreamEnabled, ...rest }) => rest);
  }

  const dateLabel = (value: string | null) => formatMemoryDateLabel(value, gt("Never"), formattingLocale);
  const enabledLabel = (value: boolean) => value ? gt("On") : gt("Off");
  const tabOptions: readonly { readonly value: MemoryV2Tab; readonly label: string }[] = [
    { value: "overview", label: gt("Overview") },
    { value: "history", label: gt("History") },
    { value: "configure", label: gt("Configure") },
  ];
  const retentionOptions: readonly { readonly value: MemoryV2EpisodicRetention; readonly label: string }[] = [
    { value: "never", label: gt("Never") },
    { value: "30d", label: gt("30 days") },
    { value: "90d", label: gt("90 days") },
  ];
  const entityLabels: Readonly<Record<string, string>> = { person: gt("Person"), org: gt("Organization"), school: gt("School"), course: gt("Course"), service: gt("Service"), place: gt("Place"), other: gt("Other") };
  const sourceStateLabels: Readonly<Record<string, string>> = { ready: gt("Ready"), indexing: gt("Indexing"), error: gt("Error"), missing: gt("Missing") };
  const groupLabels: Readonly<Record<MemoryV2FileGroup, string>> = {
    tasks: gt("Tasks"), external: gt("External Sources"), core: gt("Me"), conflicts: gt("Conflicts"), projects: gt("Work & Projects"), machines: gt("Machines"),
    companies: gt("Companies"), people: gt("People & Orgs"), concepts: gt("Concepts"), sites: gt("Sites"),
    agent: gt("Playbooks"), bots: gt("Bots"), episodic: gt("Journal"), threads: gt("Threads"), other: gt("Other"),
  };
  const historyFilters: readonly { readonly id: "all" | MemoryV2HistoryRunKind; readonly label: string }[] = [
    { id: "all", label: gt("All") },
    { id: "dreaming", label: gt("Dreaming") },
    { id: "extraction", label: gt("Extraction") },
    { id: "edit", label: gt("Edits") },
    { id: "revert", label: gt("Reverts") },
  ];
  const historyKindLabels: Readonly<Record<MemoryV2HistoryRunKind, string>> = {
    dreaming: gt("Dreaming"), extraction: gt("Extraction"), edit: gt("Edit"), remove: gt("Remove"), revert: gt("Revert"),
  };
  const dreamStages: Readonly<Record<MemoryV2DreamStage, string>> = {
    collect: gt("Collect"), consolidate: gt("Consolidate"), gate: gt("Gate"), commit: gt("Commit"),
  };
  const semanticStatusLabel = (() => {
    const semantic = baseSnapshot.semantic;
    switch (semantic.state) {
      case "disabled": return gt("Disabled (keyword search active)");
      case "not_downloaded": return gt("Not downloaded (keyword fallback)");
      case "downloading": return semantic.downloadPercent !== null
        ? gt("Downloading {percent}%", { percent: semantic.downloadPercent })
        : gt("Downloading model...");
      case "ready_warm": return gt("Ready (Warm, {size})", { size: formatMemoryBytes(semantic.ramBytes) });
      case "ready_unloaded": return gt("Ready (Idle, loads on demand)");
      case "fallback_fts_only": return gt("Keyword fallback active");
      case "error": return semantic.error ? gt("Error: {message}", { message: semantic.error }) : gt("Download error");
    }
  })();
  const promptReason = (reason: string) => {
    if (reason === "missing") return gt("Not loaded");
    if (reason === "empty") return gt("Empty");
    if (reason === "unverified") return gt("Not verified");
    if (reason === "read_error") return gt("Could not read this file");
    if (reason === "excluded_shared_memory") return gt("Shared account memory is excluded for this bot.");
    if (reason === "Shared account memory excluded for this bot.") return gt("Shared account memory excluded for this bot.");
    if (reason === "Loaded only on bot threads for the active bot.") return gt("Loaded only on bot threads for the active bot.");
    if (reason === "Filing guide only; never injected on normal turns.") return gt("Filing guide only; never injected on normal turns.");
    return reason;
  };

  const memoryEnabled = overrides.memoryEnabled ?? baseSnapshot.memoryEnabled;
  const retention = overrides.retention ?? baseSnapshot.episodicRetention;
  const requireL1Approval = overrides.requireL1Approval ?? baseSnapshot.dreamRequireL1Approval;
  const dreamEnabled = overrides.dreamEnabled ?? baseSnapshot.dreamEnabled;
  const dreamStage = overrides.dreamStage !== undefined ? overrides.dreamStage : baseSnapshot.dreamStage;
  const semanticEnabled = overrides.semanticEnabled ?? baseSnapshot.semantic.enabled;
  const syncEnabled = overrides.syncEnabled ?? baseSnapshot.sync.enabled;

  const visibleFiles = baseSnapshot.files.filter((file) => !removedPaths.includes(file.path));
  const entityKinds = [...new Set(visibleFiles.flatMap((file) => fileMatchesScope(file, scope) && file.group === "people" && file.entityKind ? [file.entityKind] : []))].sort();
  const activeEntityFilter = entityKinds.includes(entityFilter) ? entityFilter : "all";
  const fileSections = groupMemoryV2Files(visibleFiles.filter((file) => file.group !== "external" && (file.group !== "people" || activeEntityFilter === "all" || file.entityKind === activeEntityFilter)), scope);
  const insertExternalAt = fileSections.findIndex((section) => FILE_GROUP_ORDER.indexOf(section.group) > FILE_GROUP_ORDER.indexOf("external"));
  const groupedSections = [...fileSections];
  groupedSections.splice(insertExternalAt < 0 ? groupedSections.length : insertExternalAt, 0, { group: "external", label: "External Sources", files: [] });
  const searchHits = searchState.hits.filter((hit) => {
    if (removedPaths.includes(hit.path)) return false;
    if (scope === "all") return true;
    const file = visibleFiles.find((entry) => entry.path === hit.path);
    return file ? fileMatchesScope(file, scope) : false;
  });
  const query = submittedQuery.toLowerCase();
  if (query) {
    for (const file of visibleFiles) {
      if (fileMatchesScope(file, scope) &&
          (file.path.toLowerCase().includes(query) || file.title.toLowerCase().includes(query)) &&
          !searchState.hits.some((hit) => hit.path === file.path)) {
        searchHits.push({ path: file.path, excerpt: "" });
      }
    }
  }
  const selectedFileBase = visibleFiles.find((file) => file.path === selectedPath) ?? visibleFiles[0] ?? null;
  const [historyFile, setHistoryFile] = useState<MemoryV2FileItem | null>(null);
  const [historyError, setHistoryError] = useState<string | null>(null);
  const [historyRetry, setHistoryRetry] = useState(0);
  const selectedFileKey = selectedFileBase ? `${selectedFileBase.path}:${selectedFileBase.updatedAt}` : null;
  // oxlint-disable-next-line goat/react-effect-budget -- Load history only for the selected file and ignore stale replies after selection or connection changes.
  useEffect(() => {
    setHistoryFile(null);
    setHistoryError(null);
    if (!selectedFileKey || !selectedFileBase || !actions?.onLoadFileHistory) return;
    const path = selectedFileBase.path;
    let active = true;
    void actions.onLoadFileHistory(path).then((file) => {
      if (active) {
        setHistoryFile(file);
        setHistoryError(null);
      }
    }).catch((error: unknown) => {
      if (!active) return;
      const message = error instanceof Error && error.message.trim() ? error.message : gt("The host could not complete this request.");
      setHistoryError(message);
    });
    return () => { active = false; };
  }, [actions, historyRetry, selectedFileKey]);
  // plain values first: the React Compiler cannot lower optional chaining inside a ternary test
  const historyPath = historyFile ? historyFile.path : undefined;
  const selectedBasePath = selectedFileBase ? selectedFileBase.path : undefined;
  const selectedFile = historyPath === selectedBasePath ? historyFile : selectedFileBase;
  const effectiveBots = baseSnapshot.bots.map((bot) => ({
    ...bot,
    excludeSharedMemory: overrides.botIsolation?.[bot.botId] ?? bot.excludeSharedMemory,
  }));
  const effectiveSlots = resolveEffectivePromptSlots({ ...baseSnapshot, bots: effectiveBots }, scope);
  const historyDayGroups = groupHistoryRunsByDay(baseSnapshot.historyRuns, historyFilter, formattingLocale);

  const runAction = async (
    handler: (() => Promise<void> | void) | undefined,
    onSuccess: () => void,
  ) => {
    if (!handler) {
      setNotice(gt("This action is not available for this connection."));
      return;
    }
    try {
      await handler();
      onSuccess();
    } catch (error) {
      const message = error instanceof Error && error.message.trim().length > 0
        ? error.message.trim()
        : gt("The host could not complete this request.");
      setNotice(message);
    }
  };

  const settingsBusy = settingsAccess?.busy === true;
  const settingsUnavailableReason = settingsAccess?.unavailableReason ?? null;
  // Settings switches hand ListToggleRow a promise that rejects on failure, so the switch springs back.
  const runSettingsAction = async (handler: () => Promise<void> | void, onSuccess: () => void) => {
    setNotice(null);
    try {
      await handler();
      onSuccess();
    } catch (error) {
      const message = error instanceof Error && error.message.trim().length > 0
        ? error.message.trim()
        : gt("The host could not complete this request.");
      setNotice(message);
      throw error;
    }
  };
  const authorizedProviders = new Set(dreamConsent?.authorized ?? []);
  const consentProviders = dreamConsent?.providers ?? [];
  const consentRows = dreamConsent
    ? [
        ...consentProviders.filter((provider) => provider.canAuthorize || authorizedProviders.has(provider.instanceId)),
        // A disconnected or removed provider can still hold a grant the person needs to revoke.
        ...dreamConsent.authorized
          .filter((id) => !consentProviders.some((provider) => provider.instanceId === id))
          .map((id): MemoryV2DreamProvider => ({ instanceId: id, name: id, canAuthorize: false })),
      ]
    : [];

  const handleRemoveFile = async (path: string) => {
    if (!online || undo?.queued || !actions?.onRemoveFile || !actions.onUndoRemove || removalBusy.current || undoBusyRef.current) return;
    removalBusy.current = true;
    setRemoving(true);
    setNotice(null);
    try {
      const result = await actions.onRemoveFile(path);
      setRemovedPaths((prev) => (prev.includes(path) ? prev : [...prev, path]));
      setConfirmRemovePath(null);
      undoGeneration.current += 1;
      undoRemaining.current = 10_000;
      setUndo({ path, content: result.content, failed: false });
    } catch {
      setNotice(gt("Could not remove this file. Please try again."));
    }
    removalBusy.current = false;
    setRemoving(false);
  };

  const handleUndoRemove = async () => {
    if (!undo || undoBusyRef.current || removalBusy.current) return;
    if (!online) {
      if (!baseSnapshot.deviceId) { setNotice(gt("Could not queue the restore without a device ID.")); return; }
      undoBusyRef.current = true;
      setUndoBusy(true);
      try {
        await queueMemoryUndo({ environmentId, path: undo.path, content: undo.content, deviceId: baseSnapshot.deviceId, machine: deviceLabel });
        setUndo({ ...undo, failed: false, queued: true });
      } catch { setUndo({ ...undo, failed: true }); setNotice(gt("Could not queue the restore. Please try again.")); }
      undoBusyRef.current = false;
      setUndoBusy(false);
      return;
    }
    if (!actions?.onUndoRemove || (undo.queued && !claimMemoryUndo())) return;
    const undoName = undo.path.split("/").at(-1) ?? undo.path;
    undoBusyRef.current = true;
    setUndoBusy(true);
    try {
      // GOAT writers are serialized; an external process can still create the path between
      // the host's revision check and atomic rename, which can overwrite that external file.
      const result = await actions.onUndoRemove(undo.path, undo.content);
      if (undo.queued) {
        try { await clearQueuedMemoryUndo(); }
        catch {
          forgetQueuedMemoryUndo();
          setUndo(null);
          setNotice(gt("The restore finished, but its saved notice could not be cleared. Restarting GOAT may show an outdated notice."));
          undoBusyRef.current = false;
          setUndoBusy(false);
          if (undo.queued) releaseMemoryUndo();
          return;
        }
      }
      setRemovedPaths((previous) => previous.filter((path) => path !== undo.path));
      if (result === "conflict") {
        setNotice(gt("A file with that name exists again; nothing was overwritten."));
      } else {
        setNotice(gt("Restored {name}", { name: undoName }));
      }
      setUndo(null);
    } catch {
      if (undo.queued) failQueuedMemoryUndo();
      setUndo({ ...undo, failed: true });
    }
    undoBusyRef.current = false;
    setUndoBusy(false);
    if (undo.queued) releaseMemoryUndo();
  };

  const cancelQueuedUndo = async () => {
    if (!claimMemoryUndo()) return;
    undoBusyRef.current = true;
    setUndoBusy(true);
    try { await clearQueuedMemoryUndo(); setUndo(null); }
    catch { setNotice(gt("Could not cancel the restore. Please try again.")); }
    undoBusyRef.current = false;
    setUndoBusy(false);
    releaseMemoryUndo();
  };

  // oxlint-disable-next-line goat/react-effect-budget -- A queued restore runs once when its fenced host reconnects.
  useEffect(() => {
    const queued = readQueuedMemoryUndo();
    if (queued && queued.environmentId === environmentId && queued.deviceId !== baseSnapshot.deviceId) {
      if (claimMemoryUndo()) void clearQueuedMemoryUndo().catch(() => setNotice(gt("Could not cancel the restore. Please try again."))).then(releaseMemoryUndo);
      return;
    }
    if (online && undo?.queued && !undo.failed && actions?.onUndoRemove && !undoBusyRef.current) void handleUndoRemove();
  }, [online, undo, actions, baseSnapshot.deviceId, environmentId]);

  const handlePermanentForget = async (file: MemoryV2FileItem) => {
    await runAction(
      actions?.onPermanentForgetFile ? () => actions.onPermanentForgetFile?.(file.path) : undefined,
      () => {
        setRemovedPaths((prev) => (prev.includes(file.path) ? prev : [...prev, file.path]));
        setForgetTarget(null);
        setNotice(gt("Permanently forgot {path}.", { path: file.path }));
      },
    );
  };

  const handleConfirmRevert = async (run: MemoryV2HistoryRun) => {
    const handler = actions?.onRevertRun;
    if (!handler) {
      setNotice(gt("Revert is not available for this connection."));
      return;
    }
    try {
      const feedback = await handler(run.runId);
      setRevertedRunIds((prev) => (prev.includes(run.runId) ? prev : [...prev, run.runId]));
      setConfirmRevertRunId(null);
      const parts = [gt("Reverted {count} file(s).", { count: feedback.restoredCount })];
      if (feedback.skippedTombstoned > 0) parts.push(gt("{count} permanently forgotten item(s) stayed removed.", { count: feedback.skippedTombstoned }));
      if (feedback.mergedPaths.length > 0) parts.push(gt("Preserved later edits in: {paths}", { paths: feedback.mergedPaths.join(", ") }));
      setNotice(parts.join(" "));
    } catch (error) {
      const message = error instanceof Error && error.message.trim().length > 0
        ? error.message.trim()
        : gt("Could not revert this run.");
      setNotice(message);
    }
  };

  const handleCompact = async () => {
    const handler = actions?.onCompact;
    if (!handler) {
      setNotice(gt("Compact is not available for this connection."));
      return;
    }
    try {
      const freed = await handler();
      setNotice(compactNotice(
        freed,
        gt("Compacted memory, freed {size}", { size: formatMemoryBytes(freed) }),
        gt("Compacted memory, already compact"),
      ));
    } catch (error) {
      const message = error instanceof Error && error.message.trim().length > 0
        ? error.message.trim()
        : gt("Could not compact memory.");
      setNotice(message);
    }
  };

  const undoToast = undo ? (
          <View className="gap-1 rounded-2xl border border-border bg-grouped-card px-4 py-3" accessibilityLiveRegion="polite" onTouchStart={() => setTouchingUndo(true)} onTouchEnd={() => setTouchingUndo(false)} onTouchCancel={() => setTouchingUndo(false)}>
            <View className="flex-row items-center justify-between gap-2">
              <Text textRole="footnote" className="flex-1 text-foreground">{undo.queued && !undo.failed ? gt("Will restore {name} when reconnected", { name: undo.path.split("/").at(-1) ?? undo.path }) : gt("Removed {name}", { name: undo.path.split("/").at(-1) ?? undo.path })}</Text>
              <Pressable accessibilityRole="button" disabled={undoBusy || removing} onPress={() => { if (undo.queued && !undo.failed) void cancelQueuedUndo(); else void handleUndoRemove(); }} className="min-h-11 justify-center">
                <Text textRole="footnote" className="font-goat-medium text-foreground">{undo.failed ? gt("Try again") : undo.queued ? gt("Cancel") : gt("Undo")}</Text>
              </Pressable>
              {undo.queued && undo.failed ? <Pressable accessibilityRole="button" disabled={undoBusy || removing} onPress={() => { void cancelQueuedUndo(); }} className="min-h-11 justify-center">
                <Text textRole="footnote" className="font-goat-medium text-foreground">{gt("Cancel")}</Text>
              </Pressable> : null}
            </View>
            {undo.failed ? <Text textRole="footnote" className="text-foreground">{gt("Could not restore this file. Please try again.")}</Text> : null}
            {!undo.queued ? <Text textRole="footnote" className="text-foreground-muted">{gt("To restore it later, open GOAT on {Machine}.", { Machine: deviceLabel || gt("your computer") })}</Text> : null}
          </View>
        ) : null;
  const insets = useSafeAreaInsets();
  const scrollBottomPadding = Platform.OS === "android" ? insets.bottom + 24 : undefined;
  if (!online) {
    return (
      <ScreenScrollView
        contentInsetAdjustmentBehavior="automatic"
        bottomPadding={scrollBottomPadding}
      >
        {topBanner}
        <View className="gap-3 px-4 py-4">
          {notice ? <Text textRole="footnote" className="text-foreground">{notice}</Text> : null}
          {undoToast}
        </View>
      </ScreenScrollView>
    );
  }
  return (
    <View className="relative flex-1">
    <ScreenScrollView
      contentInsetAdjustmentBehavior="automatic"
      bottomPadding={scrollBottomPadding}
    >
      {topBanner}
      <View className="gap-4 px-4 py-4">
        <View className="gap-1">
          <Text textRole="title" className="font-goat-semibold text-foreground">{gt("Memory · {device}", { device: deviceLabel })}</Text>
          <Text textRole="footnote" className="text-foreground-muted">
            {gt("Plain Markdown files that GOAT remembers across conversations.")}
          </Text>
        </View>

        <SegmentedControl role="tab" options={tabOptions} selected={activeTab} onSelect={setActiveTab} />

        {notice ? (
          <View className="flex-row items-center justify-between gap-2 rounded-2xl border border-border bg-grouped-card px-4 py-3">
            <Text textRole="footnote" className="flex-1 text-foreground">{notice}</Text>
            <Pressable accessibilityRole="button" accessibilityLabel={gt("Dismiss notice")} onPress={() => setNotice(null)} className="min-h-11 min-w-11 items-center justify-center">
              <Text textRole="footnote" className="font-goat-medium text-foreground-muted">{gt("Dismiss")}</Text>
            </Pressable>
          </View>
        ) : null}

        {activeTab === "overview" ? (
          <View className="gap-4">
            <View className="flex-row flex-wrap gap-2">
              <FilterChip label={gt("All")} selected={scope === "all"} onPress={() => setScope("all")} />
              <FilterChip label={gt("Shared")} selected={scope === "shared"} onPress={() => setScope("shared")} />
              {effectiveBots.map((bot) => {
                const value: MemoryV2Scope = `bot:${bot.botId}`;
                return <FilterChip key={bot.botId} label={gt("Bot: {name}", { name: bot.name })} selected={scope === value} onPress={() => setScope(value)} />;
              })}
            </View>

            <SettingsSection title={gt("Search memory")}>
              <View className="gap-2 p-3">
                <AppTextInput
                  accessibilityLabel={gt("Search memory")}
                  placeholder={gt("Search memory...")}
                  value={searchDraft}
                  onChangeText={setSearchDraft}
                  onSubmitEditing={submitSearch}
                  returnKeyType="search"
                />
                <View className="flex-row gap-2">
                  <FilterChip label={gt("Search")} selected={false} onPress={submitSearch} />
                  {submittedQuery.trim().length > 0 ? (
                    <FilterChip label={gt("Clear")} selected={false} onPress={() => { setSearchDraft(""); setSubmittedQuery(""); }} />
                  ) : null}
                </View>
              </View>
              {submittedQuery.trim().length > 0 ? (
                searchState.loading ? (
                  <View className="px-4 py-3"><Text textRole="footnote" className="text-foreground-muted">{gt("Searching memory...")}</Text></View>
                ) : searchState.error ? (
                  <View className="gap-2 px-4 py-3">
                    <Text textRole="footnote" className="text-foreground-muted">{gt("Could not search memory. Please try again.")}</Text>
                    <FilterChip label={gt("Try again")} selected={false} onPress={() => setSearchVersion((version) => version + 1)} />
                  </View>
                ) : (
                  <>
                  {searchState.incomplete ? <View className="px-4 py-3"><Text textRole="footnote" className="text-foreground-muted">{gt("Search is incomplete. Some matches may be missing.")}</Text></View> : null}
                  {searchHits.length > 0 ? searchHits.map((hit, index) => (
                    <SettingsRow
                      key={`${hit.path}:${hit.line}:${hit.endLine}:${index}`}
                      icon="magnifyingglass"
                      label={hit.line === undefined ? hit.path : `${hit.path}:${hit.line}${hit.endLine !== undefined && hit.endLine !== hit.line ? `-${hit.endLine}` : ""}`}
                      value={hit.excerpt}
                      valuePosition="below"
                      onPress={() => setSelectedPath(hit.path)}
                    />
                  )) : (
                  <View className="px-4 py-3">
                    <Text textRole="footnote" className="text-foreground-muted">
                      {gt("No matches found. That does not prove it was never saved.")}
                    </Text>
                  </View>
                  )}
                  </>
                )
              ) : null}
            </SettingsSection>

            {fileSections.length === 0 ? (
              <SettingsSection title={gt("Memory files")}>
                <View className="gap-1 px-4 py-4">
                  <Text textRole="body" className="font-goat-medium text-foreground">{gt("No memory files yet")}</Text>
                  <Text textRole="footnote" className="text-foreground-muted">
                    {gt("Create USER.md or start a conversation to build memory.")}
                  </Text>
                </View>
              </SettingsSection>
            ) : null}
            {groupedSections.map((section) => section.group === "external" ? (
                <SettingsSection key="external" title={gt("External Sources")} footer={gt("Add or remove folders in Settings > Memory on a desktop.")}>
              {!baseSnapshot.externalSources || baseSnapshot.externalSources.state === "error" ? (
                <View className="px-4 py-3"><Text textRole="footnote" className="text-foreground-muted">{gt("External sources could not be loaded.")}</Text></View>
              ) : baseSnapshot.externalSources.sources.length === 0 ? (
                <View className="px-4 py-3"><Text textRole="footnote" className="text-foreground-muted">{gt("No external sources yet.")}</Text></View>
              ) : baseSnapshot.externalSources.sources.map((source) => (
                <SettingsRow key={source.id} icon="folder" label={source.label} value={gt("{state} · {count} files · Last indexed {date}", { state: sourceStateLabels[source.state] ?? source.state, count: source.fileCount, date: dateLabel(source.lastIndexedAt ?? null) })} valuePosition="below" />
              ))}
            </SettingsSection>
              ) : (
                <SettingsSection key={section.group} title={groupLabels[section.group]}>
                  {section.group === "people" && entityKinds.length > 0 ? <View className="flex-row flex-wrap gap-2 px-4 py-3">{["all", ...entityKinds].map((kind) => (
                    <Pressable key={kind} accessibilityRole="button" accessibilityState={{ selected: activeEntityFilter === kind }} onPress={() => setEntityFilter(kind)} className="min-h-11 min-w-11 justify-center px-2"><Text textRole="footnote" className={activeEntityFilter === kind ? "font-goat-semibold text-foreground" : "text-foreground-muted"}>{kind === "all" ? gt("All") : (entityLabels[kind] ?? kind)}</Text></Pressable>
                  ))}</View> : null}
                  {section.files.map((file) => (
                    <SettingsRow
                      key={file.path}
                      icon={file.group === "core" ? "doc.text" : "folder"}
                      label={file.filingOnly ? gt("{path} (filing)", { path: file.path }) : file.path}
                      value={`${formatMemoryBytes(file.bytes)} · ${file.synced ? gt("Synced") : gt("Local only")}`}
                      onPress={() => { setSelectedPath(file.path); setConfirmRemovePath(null); }}
                    />
                  ))}
                </SettingsSection>
              ))}

            {selectedFile ? (
              <SettingsSection
                title={gt("Selected file · {path}", { path: selectedFile.path })}
                footer={`${gt("Updated {date}", { date: dateLabel(selectedFile.updatedAt) })} · ${formatMemoryBytes(selectedFile.bytes)}`}
              >
                <View className="gap-3 px-4 py-3">
                  <View className="gap-1">
                    <Text textRole="footnote" className="font-goat-semibold text-foreground-muted">{gt("Current facts")}</Text>
                    {historyError ? (
                      <View className="gap-2">
                        <Text textRole="footnote" className="text-foreground-muted">{historyError}</Text>
                        <Pressable accessibilityRole="button" accessibilityLabel={gt("Try again")} className="min-h-11 min-w-11 items-center justify-center rounded-xl border border-border px-3" onPress={() => setHistoryRetry((value) => value + 1)}>
                          <Text textRole="footnote" className="font-goat-medium text-foreground">{gt("Try again")}</Text>
                        </Pressable>
                      </View>
                    ) : selectedFile.currentFacts.length > 0 ? (
                      selectedFile.currentFacts.map((fact, idx) => (
                        <Text key={`current-${idx}`} textRole="footnote" className="text-foreground">{`- ${fact}`}</Text>
                      ))
                    ) : selectedFile.contentLoaded === false ? (
                      <View className="gap-2 py-1" accessibilityState={{ busy: true }}>
                        <View className="h-3 w-3/4 rounded-full bg-subtle" />
                        <View className="h-3 w-1/2 rounded-full bg-subtle" />
                        <Text textRole="footnote" className="text-foreground-muted">{gt("Loading file…")}</Text>
                      </View>
                    ) : (
                      <Text textRole="footnote" className="text-foreground-muted">{gt("No current facts recorded in this file.")}</Text>
                    )}
                  </View>
                  {selectedFile.historyEntries.length > 0 ? (
                    <View className="gap-1">
                      <Text textRole="footnote" className="font-goat-semibold text-foreground-muted">{gt("History entries")}</Text>
                      {selectedFile.historyEntries.map((entry, idx) => (
                        <Text key={`history-${idx}`} textRole="footnote" className="text-foreground-muted">{`- ${entry}`}</Text>
                      ))}
                    </View>
                  ) : null}
                </View>

                {confirmRemovePath === selectedFile.path ? (
                  <View className="gap-2 border-t border-border px-4 py-3">
                    <Text textRole="footnote" className="text-foreground">
                      {gt("Remove this file from memory?")}
                    </Text>
                    <SettingsActionRow icon="trash" disabled={removing || undoBusy || Boolean(undo?.queued) || !online} label={removing ? gt("Removing…") : gt("Confirm remove")} onPress={() => { void handleRemoveFile(selectedFile.path); }} />
                    <SettingsActionRow icon="xmark" disabled={removing} label={gt("Cancel")} onPress={() => setConfirmRemovePath(null)} />
                  </View>
                ) : (
                  <SettingsActionRow icon="trash" label={gt("Remove")} onPress={() => setConfirmRemovePath(selectedFile.path)} />
                )}
                <SettingsActionRow icon="exclamationmark.triangle" label={gt("Permanent Forget...")} tone="danger" onPress={() => setForgetTarget(selectedFile)} />
                {selectedFile.botId && actions?.onResetBotMemory ? (
                  <SettingsActionRow
                    icon="trash"
                    label={gt("Reset bot memory")}
                    tone="danger"
                    onPress={() => {
                      const targetBotId = selectedFile.botId;
                      if (!targetBotId) return;
                      confirmResetMobileBotMemory(gt, {
                        botName: targetBotId,
                        onConfirm: () => {
                          void runAction(() => actions.onResetBotMemory?.(targetBotId), () => {});
                        },
                      });
                    }}
                  />
                ) : null}
              </SettingsSection>
            ) : null}

            <SettingsSection title={gt("Effective Prompt")} footer={gt("Exact memory slots loaded at session start and their independent character budgets.")}>
              {effectiveSlots.map((slot) => (
                <View key={slot.slot} className="gap-1 border-b border-border px-4 py-3">
                  <View className="flex-row items-center justify-between gap-2">
                    <Text textRole="body" className="font-goat-medium text-foreground">{slot.path ?? slot.slot}</Text>
                    <Text textRole="footnote" tabular className="text-foreground-muted">
                      {slot.included ? gt("{used} / {budget} chars", { used: slot.charsUsed.toLocaleString(formattingLocale), budget: slot.charsBudget.toLocaleString(formattingLocale) }) : gt("Excluded")}
                    </Text>
                  </View>
                  {slot.reason ? <Text textRole="footnote" className="text-foreground-muted">{promptReason(slot.reason)}</Text> : null}
                  {slot.truncatedChars > 0 ? (
                    <Text textRole="footnote" tabular className="text-foreground-muted">
                      {gt("This preview omits {count} characters.", { count: slot.truncatedChars })}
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
              {historyFilters.map((item) => (
                <FilterChip key={item.id} label={item.label} selected={historyFilter === item.id} onPress={() => setHistoryFilter(item.id)} />
              ))}
            </View>
            {historyDayGroups.length === 0 ? (
              <SettingsSection title={gt("Recent changes")}>
                <View className="px-4 py-4">
                  <Text textRole="footnote" className="text-foreground-muted">{gt("No history runs recorded yet.")}</Text>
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
                          {isReverted ? <Text textRole="footnote" className="text-foreground-muted">{gt("Reverted")}</Text> : null}
                        </View>
                        <Text textRole="footnote" tabular className="text-foreground-muted">
                          {`${historyKindLabels[run.kind]} · ${dateLabel(run.at)} · ${run.deviceLabel} · ${run.files.length === 1 ? gt("1 file") : gt("{count} files", { count: run.files.length })}`}
                        </Text>
                        <View className="flex-row flex-wrap gap-2 pt-1">
                          <FilterChip
                            label={isExpanded ? gt("Hide diff") : gt("View diff")}
                            selected={isExpanded}
                            onPress={() => setExpandedRunIds((prev) => (prev.includes(run.runId) ? prev.filter((id) => id !== run.runId) : [...prev, run.runId]))}
                          />
                          {actions?.onRevertRun && run.revertible && !isReverted ? (
                            confirmRevertRunId === run.runId ? (
                              <>
                                <FilterChip label={gt("Confirm revert")} selected onPress={() => { void handleConfirmRevert(run); }} />
                                <FilterChip label={gt("Cancel")} selected={false} onPress={() => setConfirmRevertRunId(null)} />
                              </>
                            ) : (
                              <FilterChip label={gt("Revert")} selected={false} onPress={() => setConfirmRevertRunId(run.runId)} />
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
                                    <Pressable accessibilityRole="button" className="min-h-11 min-w-11 justify-center" onPress={() => setShowDiffMeta((prev) => !prev)}>
                                      <Text textRole="footnote" tabular className="text-foreground-muted">
                                        {showDiffMeta ? gt("Hide metadata") : gt("Hiding {count} timestamp metadata lines · Show metadata", { count: parsed.hiddenMetaCount })}
                                      </Text>
                                    </Pressable>
                                  ) : null}
                                  {parsed.lines.map((line, index) => (
                                    <Text
                                      key={`${fileDiff.path}-${index}`}
                                      accessibilityLabel={line.kind === "add" ? gt("Added line: {text}", { text: line.text }) : line.kind === "remove" ? gt("Removed line: {text}", { text: line.text }) : line.text}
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
            <SettingsSection title={gt("Memory & retention")} footer={gt("Memory use and how long daily notes are kept on this device.")}>
              {settingsUnavailableReason ? (
                <View className="px-4 py-3" accessibilityLiveRegion="polite">
                  <Text textRole="footnote" className="text-foreground-muted">{settingsUnavailableReason}</Text>
                </View>
              ) : null}
              {actions?.onToggleMemory ? <SettingsSwitchRow
                icon="book"
                label={gt("Use GOAT memory in conversations")}
                value={memoryEnabled}
                disabled={settingsBusy}
                onValueChange={(next) => runSettingsAction(
                  () => actions.onToggleMemory?.(next),
                  () => setOverrides((prev) => ({ ...prev, memoryEnabled: next })),
                )}
              /> : <ReadOnlySettingRow icon="book" label={gt("Use GOAT memory in conversations")} value={enabledLabel(memoryEnabled)} />}
              <View className="gap-2 px-4 py-3">
                <Text textRole="footnote" className="text-foreground-muted">{gt("Keep daily notes")}</Text>
                {actions?.onChangeRetention ? <SegmentedControl
                  size="compact"
                  options={retentionOptions}
                  selected={retention}
                  onSelect={(next) => {
                    if (settingsBusy || next === retention || !actions?.onChangeRetention) return;
                    const change = actions.onChangeRetention;
                    void runSettingsAction(
                      () => change(next),
                      () => setOverrides((prev) => ({ ...prev, retention: next })),
                    ).catch(() => {
                      // runSettingsAction already showed the error; the selection stays on the host value.
                    });
                  }}
                /> : <Text textRole="body" className="text-foreground">{retentionOptions.find((option) => option.value === retention)?.label}</Text>}
              </View>
              {actions?.onToggleL1Approval ? <SettingsSwitchRow
                icon="checkmark.circle"
                label={gt("Require approval before Dreaming edits MEMORY.md")}
                subtitle={gt("Holds global rule updates for 1-click review instead of applying automatically.")}
                value={requireL1Approval}
                disabled={settingsBusy}
                onValueChange={(next) => runSettingsAction(
                  () => actions.onToggleL1Approval?.(next),
                  () => setOverrides((prev) => ({ ...prev, requireL1Approval: next })),
                )}
              /> : <ReadOnlySettingRow icon="checkmark.circle" label={gt("Require approval before Dreaming edits MEMORY.md")} value={enabledLabel(requireL1Approval)} />}
            </SettingsSection>

            <SettingsSection
              title={gt("Consolidation (Dreaming)")}
              footer={
                baseSnapshot.isDreamLeader
                  ? gt("Organizes daily notes into topic pages every 24 hours after 5 or more conversations.")
                  : gt("Managed by Home device ({device}). Manual runs queue on Home.", { device: baseSnapshot.dreamLeaderDevice || gt("Not assigned") })
              }
            >
              {actions?.onToggleDreamEnabled ? <SettingsSwitchRow
                icon="clock"
                label={gt("Automatic dreaming")}
                value={dreamEnabled}
                disabled={settingsBusy}
                onValueChange={(next) => runSettingsAction(
                  () => actions.onToggleDreamEnabled?.(next),
                  () => setOverrides((prev) => ({ ...prev, dreamEnabled: next })),
                )}
              /> : <ReadOnlySettingRow icon="clock" label={gt("Automatic dreaming")} value={enabledLabel(dreamEnabled)} />}
              <ReadOnlySettingRow icon="house" label={gt("Home leader")} value={baseSnapshot.dreamLeaderDevice || gt("Not assigned")} />
              <ReadOnlySettingRow icon="clock" label={gt("Last run")} value={dateLabel(baseSnapshot.dreamLastRunAt)} />
              <TabularStatRow label={gt("Pending sessions")} value={gt("{count} sessions pending", { count: baseSnapshot.dreamPendingSessions })} />
              {dreamStage ? (
                <View className="gap-2 border-t border-border px-4 py-3">
                  <View className="flex-row flex-wrap gap-2">
                    {DREAM_STAGE_ORDER.map((stage) => (
                      <Text key={stage.id} textRole="footnote" className={stage.id === dreamStage ? "font-goat-semibold text-foreground" : "text-foreground-muted"}>
                        {dreamStages[stage.id]}
                      </Text>
                    ))}
                  </View>
                  {actions?.onCancelDream ? <SettingsActionRow
                    icon="xmark"
                    label={gt("Cancel")}
                    onPress={() => {
                      void runAction(
                        actions?.onCancelDream ? () => actions.onCancelDream?.() : undefined,
                        () => {
                          setOverrides((prev) => ({ ...prev, dreamStage: null }));
                          setNotice(gt("Consolidation cancelled."));
                        },
                      );
                    }}
                  /> : null}
                </View>
              ) : actions?.onDreamNow ? (
                <SettingsActionRow
                  icon="play"
                  label={gt("Dream now")}
                  onPress={() => {
                    void runAction(
                      actions?.onDreamNow ? () => actions.onDreamNow?.() : undefined,
                      () => {
                        setOverrides((prev) => ({ ...prev, dreamStage: "collect" }));
                        setNotice(gt("Consolidation started on Home leader."));
                      },
                    );
                  }}
                />
              ) : null}
            </SettingsSection>

            {dreamConsent ? (
              <SettingsSection
                title={gt("Provider access")}
                footer={gt("Dreaming can send sanitized memory from this machine to the providers you allow. Turning a provider off stops future Dreaming runs from using it.")}
              >
                {consentRows.length === 0 && dreamConsent.providers !== null ? (
                  <View className="px-4 py-3">
                    <Text textRole="footnote" className="text-foreground-muted">{gt("Sign in to a ready provider to authorize it.")}</Text>
                  </View>
                ) : consentRows.map((provider) => {
                  const allowed = authorizedProviders.has(provider.instanceId);
                  const onSetConsent = dreamConsent.onSetConsent;
                  return onSetConsent ? (
                    <SettingsSwitchRow
                      key={provider.instanceId}
                      icon="lock.shield"
                      label={provider.name}
                      subtitle={gt("Allow {provider} to receive sanitized memory", { provider: provider.name })}
                      value={allowed}
                      disabled={settingsBusy || (!allowed && !provider.canAuthorize)}
                      onValueChange={(next) => runSettingsAction(() => onSetConsent(provider.instanceId, next), () => undefined)}
                    />
                  ) : (
                    <ReadOnlySettingRow
                      key={provider.instanceId}
                      icon="lock.shield"
                      label={provider.name}
                      value={allowed ? gt("Allowed") : gt("Not allowed")}
                    />
                  );
                })}
              </SettingsSection>
            ) : null}

            <SettingsSection
              title={gt("Local semantic search")}
              footer={gt("Finds relevant pages by meaning on this device. Keyword search remains available.")}
            >
              {actions?.onToggleSemantic ? <SettingsSwitchRow
                icon="magnifyingglass"
                label={gt("Semantic recall")}
                value={semanticEnabled}
                onValueChange={(next) => {
                  void runAction(
                    actions?.onToggleSemantic ? () => actions.onToggleSemantic?.(next) : undefined,
                    () => setOverrides((prev) => ({ ...prev, semanticEnabled: next })),
                  );
                }}
              /> : <ReadOnlySettingRow icon="magnifyingglass" label={gt("Semantic recall")} value={enabledLabel(semanticEnabled)} />}
              <SettingsRow icon="info.circle" label={gt("Local search model")} value={semanticStatusLabel} valuePosition="below" />
              <TabularStatRow label={gt("Indexed sections")} value={gt("{count} indexed sections", { count: baseSnapshot.semantic.indexedSections })} />
              {actions?.onSemanticAction && (baseSnapshot.semantic.state === "not_downloaded" || baseSnapshot.semantic.state === "error") ? (
                <SettingsActionRow
                  icon="arrow.down.circle"
                  label={baseSnapshot.semantic.state === "error" ? gt("Retry download") : gt("Download model")}
                  onPress={() => {
                    void runAction(
                      actions?.onSemanticAction ? () => actions.onSemanticAction?.("download") : undefined,
                      () => setNotice(gt("Model download started.")),
                    );
                  }}
                />
              ) : null}
              {actions?.onSemanticAction ? <SettingsActionRow
                icon="arrow.clockwise"
                label={gt("Rebuild index")}
                onPress={() => {
                  void runAction(
                    actions?.onSemanticAction ? () => actions.onSemanticAction?.("rebuild") : undefined,
                    () => setNotice(gt("Search index rebuild started.")),
                  );
                }}
              /> : null}
            </SettingsSection>

            <SettingsSection
              title={gt("Sync across devices")}
              footer={gt("Copies shared memory to your trusted devices. Thread notes stay on each device.")}
            >
              {actions?.onToggleSync ? <SettingsSwitchRow
                icon="point.3.connected.trianglepath.dotted"
                label={gt("Sync across your devices")}
                value={syncEnabled}
                onValueChange={(next) => {
                  void runAction(
                    actions?.onToggleSync ? () => actions.onToggleSync?.(next) : undefined,
                    () => setOverrides((prev) => ({ ...prev, syncEnabled: next })),
                  );
                }}
              /> : <ReadOnlySettingRow icon="point.3.connected.trianglepath.dotted" label={gt("Sync across your devices")} value={enabledLabel(syncEnabled)} />}
              <TabularStatRow label={gt("Pending removals")} value={String(baseSnapshot.sync.pendingRemovals)} />
              {baseSnapshot.sync.peers.length > 0 ? (
                baseSnapshot.sync.peers.map((peer) => (
                  <SettingsRow
                    key={peer.deviceId}
                    icon="desktopcomputer"
                    label={peer.name}
                    value={`${peer.connected ? gt("Connected") : gt("Offline")} · ${dateLabel(peer.lastSyncAt)}`}
                    valuePosition="below"
                  />
                ))
              ) : (
                <View className="px-4 py-3">
                  <Text textRole="footnote" className="text-foreground-muted">{gt("No other devices are paired yet.")}</Text>
                </View>
              )}
              {actions?.onSyncNow ? <SettingsActionRow
                icon="arrow.clockwise"
                label={gt("Sync now")}
                onPress={() => {
                  void runAction(
                    actions?.onSyncNow ? () => actions.onSyncNow?.() : undefined,
                    () => setNotice(gt("Sync started.")),
                  );
                }}
              /> : null}
            </SettingsSection>

            {baseSnapshot.botConfigurationAvailable !== false ? <SettingsSection title={gt("Per-bot memory isolation")} footer={gt("Choose whether each bot can read and contribute to shared account memory.")}>
              {effectiveBots.length === 0 ? (
                <View className="px-4 py-3">
                  <Text textRole="footnote" className="text-foreground-muted">{gt("No bots configured yet.")}</Text>
                </View>
              ) : (
                effectiveBots.map((bot) => (
                  <View key={bot.botId} className="border-b border-border">
                    {actions?.onToggleBotExcludeShared ? <SettingsSwitchRow
                      icon="person.2"
                      label={bot.name}
                      subtitle={gt("Exclude shared account memory")}
                      value={bot.excludeSharedMemory}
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
                    /> : <ReadOnlySettingRow icon="person.2" label={bot.name} value={enabledLabel(bot.excludeSharedMemory)} />}
                    <SettingsActionRow
                      icon="eye"
                      label={gt("Preview effective prompt · {name}", { name: bot.name })}
                      onPress={() => { setScope(`bot:${bot.botId}`); setActiveTab("overview"); }}
                    />
                    {actions?.onResetBotMemory ? (
                      <SettingsActionRow
                        icon="trash"
                        label={gt("Reset bot memory · {name}", { name: bot.name })}
                        onPress={() => {
                          confirmResetMobileBotMemory(gt, {
                            botName: bot.name,
                            onConfirm: () => {
                              void runAction(() => actions.onResetBotMemory?.(bot.botId), () => {});
                            },
                          });
                        }}
                      />
                    ) : null}
                  </View>
                ))
              )}
            </SettingsSection> : null}

            <SettingsSection title={gt("Storage health")} footer={gt("Space used by saved memory files, recent changes, search index, and sync queue.")}>
              <StorageMeterRow label={gt("Memory files")} bytes={baseSnapshot.storage.filesBytes} quotaBytes={baseSnapshot.storage.quotaBytes} />
              <StorageMeterRow label={gt("Recent changes")} bytes={baseSnapshot.storage.historyBytes} quotaBytes={baseSnapshot.storage.quotaBytes} />
              <StorageMeterRow label={gt("Search index")} bytes={baseSnapshot.storage.searchIndexBytes} quotaBytes={baseSnapshot.storage.quotaBytes} />
              <StorageMeterRow label={gt("Sync queue")} bytes={baseSnapshot.storage.syncQueueBytes} quotaBytes={baseSnapshot.storage.quotaBytes} />
              {actions?.onCompact ? <SettingsActionRow
                icon="internaldrive"
                label={gt("Compact")}
                onPress={() => { void handleCompact(); }}
              /> : null}
            </SettingsSection>
          </View>
        ) : null}
      </View>

      {forgetTarget ? (
        <AdaptiveSheetContainer
          layout="window"
          visible
          transparent
          navigationBarTranslucent={Platform.OS !== "ios"}
          animationType="none"
          onRequestClose={() => setForgetTarget(null)}
        >
          <View className="flex-1 bg-backdrop" accessibilityViewIsModal>
            <Pressable
              accessibilityRole="button"
              accessibilityLabel={gt("Cancel")}
              onPress={() => setForgetTarget(null)}
              className="absolute inset-0"
            />
            <AdaptiveOverlayFrame className="justify-center p-6">
            <View className="w-full max-w-[560px] gap-3 self-center rounded-2xl border border-border bg-grouped-card p-5">
              <Text textRole="headline" className="font-goat-semibold text-foreground">{gt("Permanently forget this memory file?")}</Text>
              <Text textRole="footnote" className="text-foreground-muted">
                {gt("Removes the file, scrubs its history versions, clears it from search, and prevents it from returning.")}
              </Text>
              <Text textRole="footnote" tabular className="text-foreground">
                {gt("Purge scope: 1 file, {versions} history versions, search index, and {synced}/{total} synced devices.", { versions: forgetTarget.historyVersionCount, synced: baseSnapshot.syncedDeviceCount, total: baseSnapshot.totalDeviceCount })}
              </Text>
              {baseSnapshot.hasGitDir ? (
                <Text textRole="footnote" className="text-danger-foreground">
                  {gt("A .git folder was detected inside your memory directory. Git commit history may still keep removed text until cleaned separately.")}
                </Text>
              ) : null}
              <Text textRole="footnote" className="text-foreground-muted">
                {gt("Permanent forget always works, even when memory storage is full.")}
              </Text>
              <SettingsActionRow icon="xmark" label={gt("Cancel")} onPress={() => setForgetTarget(null)} />
              <SettingsActionRow icon="exclamationmark.triangle" label={gt("Permanent Forget")} tone="danger" onPress={() => { void handlePermanentForget(forgetTarget); }} />
            </View>
            </AdaptiveOverlayFrame>
          </View>
        </AdaptiveSheetContainer>
      ) : null}
    </ScreenScrollView>
    {undoToast ? (
      <View
        pointerEvents="box-none"
        className="absolute left-4 right-4"
        style={{ bottom: insets.bottom + 16 }}
      >
        {undoToast}
      </View>
    ) : null}
    </View>
  );
}
