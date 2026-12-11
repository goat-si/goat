import {
  GOAT2_MEMORY_METHODS,
  type MemoryFileEntry,
  type MemoryFileDocument,
  type MemoryHistoryRun,
  type MemoryStatusSnapshot,
} from "@goat2/client/memory";
import type { Goat2MemoryClient } from "../../connection/goat2RuntimeBridge";
import * as Effect from "effect/Effect";
import * as Stream from "effect/Stream";

import type {
  MemoryV2DreamStage,
  MemoryV2FileGroup,
  MemoryV2FileItem,
  MemoryV2HistoryRun,
  MemoryV2Snapshot,
} from "./MemoryV2Screen";

export async function removeGoat2MemoryWithUndo(client: Goat2MemoryClient, path: string) {
  const document = await Effect.runPromise(client[GOAT2_MEMORY_METHODS.readFile]({ path }));
  await Effect.runPromise(client[GOAT2_MEMORY_METHODS.removeFile]({ path, baseRevision: document.revision }));
  return { content: document.content };
}

export function undoGoat2MemoryRemove(client: Goat2MemoryClient, path: string, content: string) {
  return Effect.runPromise(client[GOAT2_MEMORY_METHODS.writeFile]({ path, content, baseRevision: "" }).pipe(
    Effect.catch((error) => error._tag === "Goat2CommandError" && error.reason === "memory_conflict"
      ? Effect.succeed("conflict" as const)
      : Effect.fail(error)),
    Effect.map((result) => result === "conflict" ? result : "restored" as const),
  ));
}

function groupForFile(entry: MemoryFileEntry): MemoryV2FileGroup {
  if (entry.hasConflict || entry.kind === "conflict") return "conflicts";
  if (entry.path.startsWith("bots/")) return "bots";
  switch (entry.kind) {
    case "l1": return "core";
    case "project": case "work": return "projects";
    case "machine": return "machines";
    case "company": case "people": case "entity": return "people";
    case "concept": return "concepts";
    case "site": return "sites";
    case "agent": case "playbook": return "agent";
    case "task": return "tasks";
    case "external": return "external";
    case "bot": return "bots";
    case "episodic": return "episodic";
    case "thread": return "threads";
    default: return "other";
  }
}

function contentLines(content: string): readonly string[] {
  return content.split("\n").map((line) => line.trimEnd()).filter((line) => line.trim().length > 0);
}

export function toGoat2MemoryFileItem(
  entry: MemoryFileEntry,
  document?: MemoryFileDocument,
  includeHistory = false,
): MemoryV2FileItem {
  const pathParts = entry.path.split("/");
  const botId = pathParts[0] === "bots" ? pathParts[1] : null;
  return {
    id: entry.path,
    path: entry.path,
    title: pathParts.at(-1) ?? entry.path,
    group: groupForFile(entry),
    ...(botId ? { botId } : {}),
    ...(entry.entityKind ? { entityKind: entry.entityKind } : entry.kind === "people" ? { entityKind: "person" } : entry.kind === "company" ? { entityKind: "org" } : {}),
    bytes: document?.bytes ?? entry.bytes,
    updatedAt: document?.updatedAt ?? entry.updatedAt,
    synced: document?.synced ?? entry.synced,
    hasConflict: entry.hasConflict || (document?.conflicts.length ?? 0) > 0,
    filingOnly: entry.path === "TAXONOMY.md",
    currentFacts: document ? contentLines(document.content) : [],
    historyEntries: includeHistory && document ? (document.history ?? []).flatMap((item) => contentLines(item.content)) : [],
    historyVersionCount: includeHistory && document ? (document.history?.length ?? 0) : 0,
    contentLoaded: document !== undefined,
  };
}

export function withGoat2MemoryHistory(
  file: MemoryV2FileItem,
  document: MemoryFileDocument,
): MemoryV2FileItem {
  return {
    ...file,
    currentFacts: contentLines(document.content),
    historyEntries: (document.history ?? []).flatMap((item) => contentLines(item.content)),
    historyVersionCount: document.history?.length ?? 0,
    contentLoaded: true,
  };
}

function toHistoryRun(run: MemoryHistoryRun): MemoryV2HistoryRun {
  return {
    runId: run.runId,
    kind: run.kind,
    at: run.at,
    deviceLabel: run.actor || run.deviceId,
    summary: run.summary,
    // Phone History is read-only even though desktop can revert these runs.
    revertible: false,
    revertedBy: run.revertedBy ?? null,
    files: run.files.map((file) => ({
      path: file.path,
      unifiedDiff: file.unifiedDiff,
      factsAdded: file.factsAdded,
      factsMovedToHistory: file.factsMovedToHistory,
      factsRemoved: file.factsRemoved,
    })),
  };
}

function dreamStage(value: string | undefined): MemoryV2DreamStage | null {
  return value === "collect" || value === "consolidate" || value === "gate" || value === "commit"
    ? value
    : null;
}

export function loadGoat2MemorySnapshot(
  client: Goat2MemoryClient,
  deviceLabel: string,
  status: MemoryStatusSnapshot,
): Effect.Effect<MemoryV2Snapshot, unknown> {
  return Effect.gen(function* () {
    const { files, historyRuns, prompt } = yield* Effect.all({
      files: client[GOAT2_MEMORY_METHODS.listFiles]({ includeConflicts: true }),
      historyRuns: client[GOAT2_MEMORY_METHODS.listHistoryRuns]({ limit: 100 }),
      prompt: client[GOAT2_MEMORY_METHODS.effectivePrompt](),
    }, { concurrency: 3 });
    const externalSources = yield* client["goat2.memory.externalSources"]().pipe(
      Effect.map((result) => ({ state: "ready" as const, sources: result.sources })),
      Effect.catch(() => Effect.succeed({ state: "error" as const, sources: [] })),
    );
    const semantic = status.semantic;
    const peers = status.sync.peers.map((peer) => ({
      deviceId: peer.deviceId,
      name: peer.name ?? peer.deviceId,
      connected: peer.state === "idle" || peer.state === "syncing" || peer.state === "caught_up",
      lastSyncAt: peer.lastSyncedAt ?? null,
    }));
    const connectedPeers = peers.filter((peer) => peer.connected).length;
    return {
      deviceId: status.deviceId,
      deviceLabel,
      memoryEnabled: status.enabled,
      hasGitDir: status.hasGitDir ?? false,
      syncedDeviceCount: status.syncEnabled ? connectedPeers + 1 : 0,
      totalDeviceCount: peers.length + 1,
      episodicRetention: status.episodicRetention ?? "90d",
      dreamEnabled: status.dreamEnabled ?? false,
      dreamRequireL1Approval: status.dreamRequireL1Approval ?? false,
      dreamLeaderDevice: status.dreamLeaderDevice ?? "",
      isDreamLeader: status.dreamLeaderDevice === status.deviceId,
      dreamLastRunAt: status.dreamLastRunAt ?? null,
      dreamPendingSessions: status.dreamPendingSessions ?? 0,
      dreamStage: dreamStage(status.dreamStage),
      semantic: {
        enabled: semantic?.enabled ?? false,
        state: semantic?.state ?? "disabled",
        modelLabel: "",
        downloadPercent: semantic?.downloadPercent ?? null,
        indexedSections: semantic?.indexedChunks ?? 0,
        ramBytes: semantic?.ramBytes ?? 0,
        error: semantic?.error ?? status.indexError ?? null,
      },
      sync: {
        enabled: status.syncEnabled,
        pendingRemovals: status.tombstoneCount,
        peers,
      },
      storage: {
        filesBytes: status.budget.filesBytes,
        historyBytes: status.budget.historyBytes,
        searchIndexBytes: status.budget.indexBytes,
        syncQueueBytes: status.budget.syncJournalBytes + status.budget.inboxBytes,
        quotaBytes: Math.max(
          status.budget.filesHardBytes,
          status.budget.syncJournalHardBytes,
          16 * 1024 * 1024,
        ),
      },
      externalSources,
      files: files.map((entry) => toGoat2MemoryFileItem(entry)),
      historyRuns: historyRuns.map(toHistoryRun),
      bots: [],
      botConfigurationAvailable: false,
      effectivePromptSlots: prompt.slots.map((slot) => ({
        slot: slot.slot,
        path: slot.path ?? null,
        charsUsed: slot.charsUsed,
        charsBudget: slot.charsBudget,
        truncatedChars: slot.truncatedChars,
        included: slot.included,
        reason: slot.reason ?? null,
      })),
    };
  });
}

export function watchGoat2MemorySnapshots(
  client: Goat2MemoryClient,
  deviceLabel: string,
): Stream.Stream<MemoryV2Snapshot, unknown> {
  return client[GOAT2_MEMORY_METHODS.status]().pipe(
    Stream.mapEffect((status) => loadGoat2MemorySnapshot(client, deviceLabel, status)),
  );
}
