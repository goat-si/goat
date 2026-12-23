// Per-group last-used target memory, smart `+` New Thread target resolution, and reversible
// per-checkout grouping override patches for unified repository project groups (Phase 3A).
import type { ScopedProjectRef } from "@goat2/contracts";
import type { SidebarProjectGroupingMode } from "@goat2/contracts/settings";
import { trimFolder, type MachineRef } from "@goat2/contracts-rs";
import type { EnvironmentThreadShell } from "@goat2/client/runtime/state/models";
import { GOAT2_ENVIRONMENT_ID } from "../environment.ts";
import { effectiveThreadCwd } from "../host/threadCwd.ts";
import { deriveProjectGroupingOverrideKey } from "../logicalProject.ts";
import type { SidebarProjectSnapshot } from "../sidebarProjectGrouping.ts";
import type { Goat2SidebarCard } from "./cardShell.ts";
import type { ProjectFolderBucket } from "./projectFolderBuckets.ts";

const GROUP_TARGET_MEMORY_STORAGE_KEY = "goat:group-target-memory:v1";
const MAX_GROUP_TARGETS = 64;

const AUXILIARY_CHECKOUT_RE = /(?:^|[_-])(review|shard|devbuild|bare)$|--[0-9a-f]{12}(?:\.git)?$/i;

/** True when a checkout folder leaf is an auxiliary cache/review/shard checkout rather than a main working tree. */
export function isAuxiliaryCheckoutRoot(root: string): boolean {
  const leaf = root.split(/[\\/]+/).filter(Boolean).at(-1) ?? "";
  return leaf.length > 0 && AUXILIARY_CHECKOUT_RE.test(leaf);
}

export interface GroupTargetMemoryEntry {
  readonly machineNodeId: string | null;
  readonly machineName: string | null;
  readonly projectId: string | null;
  readonly workspaceRoot: string | null;
  readonly updatedAt: number;
}

export type ResolvedGroupNewThreadTarget =
  | {
      readonly kind: "local";
      readonly projectRef: ScopedProjectRef;
      readonly projectId: string;
      readonly workspaceRoot: string | null;
      readonly remembered: boolean;
    }
  | {
      readonly kind: "remote";
      readonly machine: MachineRef;
      readonly repositoryKey: string | null;
      readonly folder: string | null;
      readonly preferredProjectId: string | null;
      readonly preferredWorkspaceRoot: string | null;
      readonly remembered: boolean;
    };

let memoryCache: { readonly raw: string | null; readonly entries: Record<string, GroupTargetMemoryEntry> } | null = null;
let fallbackEntries: Record<string, GroupTargetMemoryEntry> = {};

function readAllTargets(): Record<string, GroupTargetMemoryEntry> {
  if (typeof window === "undefined") return fallbackEntries;
  try {
    const raw = window.localStorage.getItem(GROUP_TARGET_MEMORY_STORAGE_KEY);
    if (memoryCache !== null && memoryCache.raw === raw) return memoryCache.entries;
    if (!raw) {
      memoryCache = { raw: null, entries: {} };
      return memoryCache.entries;
    }
    const parsed = JSON.parse(raw) as unknown;
    if (!parsed || typeof parsed !== "object" || Array.isArray(parsed)) {
      memoryCache = { raw, entries: {} };
      return memoryCache.entries;
    }
    const out: Record<string, GroupTargetMemoryEntry> = {};
    for (const [key, value] of Object.entries(parsed as Record<string, unknown>)) {
      if (!value || typeof value !== "object" || Array.isArray(value)) continue;
      const entry = value as Record<string, unknown>;
      out[key] = {
        machineNodeId: typeof entry.machineNodeId === "string" && entry.machineNodeId.trim() ? entry.machineNodeId.trim() : null,
        machineName: typeof entry.machineName === "string" && entry.machineName.trim() ? entry.machineName.trim() : null,
        projectId: typeof entry.projectId === "string" && entry.projectId.trim() ? entry.projectId.trim() : null,
        workspaceRoot: typeof entry.workspaceRoot === "string" && entry.workspaceRoot.trim() ? entry.workspaceRoot.trim() : null,
        updatedAt: typeof entry.updatedAt === "number" && Number.isFinite(entry.updatedAt) ? entry.updatedAt : 0,
      };
    }
    memoryCache = { raw, entries: out };
    return memoryCache.entries;
  } catch {
    return fallbackEntries;
  }
}

function writeAllTargets(next: Record<string, GroupTargetMemoryEntry>): void {
  const entries = Object.entries(next);
  let trimmed = next;
  if (entries.length > MAX_GROUP_TARGETS) {
    entries.sort(([, a], [, b]) => b.updatedAt - a.updatedAt);
    trimmed = Object.fromEntries(entries.slice(0, MAX_GROUP_TARGETS));
  }
  fallbackEntries = trimmed;
  if (typeof window !== "undefined") {
    try {
      const serialized = JSON.stringify(trimmed);
      window.localStorage.setItem(GROUP_TARGET_MEMORY_STORAGE_KEY, serialized);
      memoryCache = { raw: serialized, entries: trimmed };
    } catch {
      memoryCache = null;
    }
  }
}

export function readGroupTarget(groupKey: string | null | undefined): GroupTargetMemoryEntry | null {
  const key = groupKey?.trim();
  if (!key) return null;
  return readAllTargets()[key] ?? null;
}

export function recordGroupTarget(
  groupKey: string | null | undefined,
  target: Omit<GroupTargetMemoryEntry, "updatedAt">,
): void {
  const key = groupKey?.trim();
  if (!key) return;
  const current = readAllTargets();
  writeAllTargets({
    ...current,
    [key]: { ...target, updatedAt: Date.now() },
  });
}

function localMembersOf(group: SidebarProjectSnapshot | undefined) {
  if (!group) return [];
  const seen = new Set<string>();
  const out: Array<{
    readonly ref: ScopedProjectRef;
    readonly id: string;
    readonly workspaceRoot: string;
    readonly rootPath: string | null;
    readonly slug: string;
  }> = [];
  for (const member of [group, ...group.memberProjects]) {
    if (member.environmentId !== GOAT2_ENVIRONMENT_ID) continue;
    const id = String(member.id);
    if (seen.has(id)) continue;
    seen.add(id);
    const ref = group.memberProjectRefs.find(
      (r) => r.environmentId === GOAT2_ENVIRONMENT_ID && String(r.projectId) === id,
    ) ?? { environmentId: member.environmentId, projectId: member.id };
    const canonical = member.repositoryIdentity?.origin?.canonicalKey ?? member.repositoryIdentity?.canonicalKey ?? "";
    const slug = canonical.split("/").filter(Boolean).at(-1)?.toLowerCase() ?? "";
    out.push({
      ref,
      id,
      workspaceRoot: member.workspaceRoot,
      rootPath: member.repositoryIdentity?.rootPath?.trim() || null,
      slug,
    });
  }
  return out;
}

function parseTimestampMs(value: string | null | undefined): number {
  if (!value) return Number.NEGATIVE_INFINITY;
  const parsed = Date.parse(value);
  return Number.isNaN(parsed) ? Number.NEGATIVE_INFINITY : parsed;
}

function cardRootOf(card: Goat2SidebarCard | undefined): string | null {
  if (!card) return null;
  const raw =
    card.checkout?.mainRoot?.trim() ||
    card.workspace?.root?.trim() ||
    card.effectiveCwd?.trim() ||
    (card.engine ? effectiveThreadCwd(card) : null) ||
    "";
  return raw ? trimFolder(raw) : null;
}

function folderLeaf(path: string | null | undefined): string | null {
  if (!path) return null;
  const trimmed = trimFolder(path);
  if (!trimmed) return null;
  return trimmed.split(/[\\/]+/).filter(Boolean).at(-1) ?? null;
}

function bucketRepositoryKeyOf(
  bucket: ProjectFolderBucket,
  projectGroup: SidebarProjectSnapshot | undefined,
  card: Goat2SidebarCard | undefined,
): string | null {
  const fromGroup =
    projectGroup?.repositoryIdentity?.origin?.canonicalKey ??
    projectGroup?.repositoryIdentity?.canonicalKey;
  if (fromGroup?.trim()) return fromGroup.trim();
  if (bucket.key.startsWith("folder:repo:")) {
    const raw = bucket.key.slice("folder:repo:".length).split("::")[0]?.trim();
    if (raw) return raw;
  }
  const fromCard = card?.repositoryKey?.trim();
  return fromCard || null;
}

function latestRemoteCardInBucket(
  bucket: ProjectFolderBucket,
  cardByKey: ReadonlyMap<string, Goat2SidebarCard>,
  keyOf: (thread: EnvironmentThreadShell) => string,
  preferredNodeId?: string | null,
  availableRemoteMachines?: ReadonlyMap<string, MachineRef>,
): { readonly machine: MachineRef; readonly card: Goat2SidebarCard } | null {
  let best: {
    readonly machine: MachineRef;
    readonly card: Goat2SidebarCard;
    readonly ms: number;
    readonly raw: string;
    readonly online: boolean;
  } | null = null;
  for (const thread of bucket.threads) {
    const card = cardByKey.get(keyOf(thread));
    const machine = card?.machine;
    if (!card || !machine?.nodeId.trim()) continue;
    if (preferredNodeId && machine.nodeId !== preferredNodeId) continue;
    const online = availableRemoteMachines ? availableRemoteMachines.has(machine.nodeId) : true;
    if (preferredNodeId && availableRemoteMachines && !online) continue;
    const raw = card.updatedAt || thread.updatedAt || "";
    const ms = parseTimestampMs(raw);
    const newer =
      !best ||
      (online !== best.online && online) ||
      (online === best.online &&
        (ms > best.ms ||
          (ms === best.ms && ms === Number.NEGATIVE_INFINITY && raw > best.raw)));
    if (newer) {
      const liveMachine = availableRemoteMachines?.get(machine.nodeId);
      best = {
        machine: liveMachine ?? { nodeId: machine.nodeId, name: machine.name || machine.nodeId },
        card,
        ms,
        raw,
        online,
      };
    }
  }
  return best ? { machine: best.machine, card: best.card } : null;
}

/**
 * Resolves the default New Thread target when clicking `+` on a unified project/folder group:
 * 1. Remembered last-used `(machine, checkout)` for `bucket.key` if still available (live/present).
 * 2. Local main checkout (preferring non-auxiliary repo-root checkout matching repo slug).
 * 3. Most recently active remote machine in the bucket.
 */
export function resolveGroupNewThreadTarget(
  bucket: ProjectFolderBucket,
  projectGroup: SidebarProjectSnapshot | undefined,
  cardByKey: ReadonlyMap<string, Goat2SidebarCard>,
  keyOf: (thread: EnvironmentThreadShell) => string,
  availableRemoteMachines?: ReadonlyMap<string, MachineRef>,
): ResolvedGroupNewThreadTarget | null {
  if (bucket.key === "folder:none") return null;
  const localMembers = localMembersOf(projectGroup);
  const remembered = readGroupTarget(bucket.key);

  if (remembered) {
    if (remembered.machineNodeId === null) {
      const matched = localMembers.find(
        (m) =>
          (remembered.projectId !== null && m.id === remembered.projectId) ||
          (remembered.workspaceRoot !== null && m.workspaceRoot === remembered.workspaceRoot),
      );
      if (matched) {
        return {
          kind: "local",
          projectRef: matched.ref,
          projectId: matched.id,
          workspaceRoot: matched.workspaceRoot,
          remembered: true,
        };
      }
    } else {
      const remoteInBucket = latestRemoteCardInBucket(
        bucket,
        cardByKey,
        keyOf,
        remembered.machineNodeId,
        availableRemoteMachines,
      );
      const liveRemote = availableRemoteMachines?.get(remembered.machineNodeId) ?? null;
      // Never fabricate a stale/deleted/offline remote peer from localStorage alone: require either
      // a live online peer in `availableRemoteMachines` (when provided) or an active card in `bucket`.
      const machine: MachineRef | null = availableRemoteMachines
        ? (liveRemote && (remoteInBucket !== null || remembered.projectId !== null || remembered.workspaceRoot !== null)
            ? liveRemote
            : null)
        : (remoteInBucket?.machine ?? null);
      if (machine) {
        const card = remoteInBucket?.card;
        const cardRoot = cardRootOf(card);
        return {
          kind: "remote",
          machine,
          repositoryKey: bucketRepositoryKeyOf(bucket, projectGroup, card),
          folder:
            folderLeaf(remembered.workspaceRoot) ??
            folderLeaf(cardRoot) ??
            folderLeaf(bucket.workspaceRoot) ??
            (bucket.displayName.trim() || null),
          preferredProjectId: remembered.projectId,
          preferredWorkspaceRoot: remembered.workspaceRoot,
          remembered: true,
        };
      }
    }
  }

  if (localMembers.length > 0) {
    const [preferred] = localMembers.toSorted((a, b) => {
      const aClean = !isAuxiliaryCheckoutRoot(a.workspaceRoot);
      const bClean = !isAuxiliaryCheckoutRoot(b.workspaceRoot);
      const aRoot = a.rootPath !== null && a.workspaceRoot === a.rootPath;
      const bRoot = b.rootPath !== null && b.workspaceRoot === b.rootPath;
      const aLeaf = a.workspaceRoot.split(/[\\/]+/).filter(Boolean).at(-1)?.toLowerCase() ?? "";
      const bLeaf = b.workspaceRoot.split(/[\\/]+/).filter(Boolean).at(-1)?.toLowerCase() ?? "";
      const aSlug = a.slug.length > 0 && aLeaf === a.slug;
      const bSlug = b.slug.length > 0 && bLeaf === b.slug;
      return (
        Number(bClean) - Number(aClean) ||
        Number(bRoot) - Number(aRoot) ||
        Number(bSlug) - Number(aSlug) ||
        a.workspaceRoot.length - b.workspaceRoot.length ||
        a.workspaceRoot.localeCompare(b.workspaceRoot)
      );
    });
    if (preferred) {
      return {
        kind: "local",
        projectRef: preferred.ref,
        projectId: preferred.id,
        workspaceRoot: preferred.workspaceRoot,
        remembered: false,
      };
    }
  }

  if (bucket.primaryProjectRef !== null && bucket.primaryProjectId !== null) {
    return {
      kind: "local",
      projectRef: bucket.primaryProjectRef,
      projectId: bucket.primaryProjectId,
      workspaceRoot: bucket.workspaceRoot,
      remembered: false,
    };
  }

  const recentRemote = latestRemoteCardInBucket(bucket, cardByKey, keyOf, undefined, availableRemoteMachines);
  if (!recentRemote) return null;
  const cardRoot = cardRootOf(recentRemote.card);
  return {
    kind: "remote",
    machine: recentRemote.machine,
    repositoryKey: bucketRepositoryKeyOf(bucket, projectGroup, recentRemote.card),
    folder:
      folderLeaf(cardRoot) ??
      folderLeaf(bucket.workspaceRoot) ??
      (bucket.displayName.trim() || null),
    preferredProjectId: recentRemote.card.projectId ?? null,
    preferredWorkspaceRoot: cardRoot,
    remembered: false,
  };
}

export type BucketGroupingAction = "separate" | "repository" | "reset";

/** Derives physical override keys for a registered project group or fallback folder bucket. */
export function bucketPhysicalOverrideKeys(
  bucket: ProjectFolderBucket,
  projectGroup: SidebarProjectSnapshot | undefined,
): string[] {
  const keys = new Set<string>();
  if (projectGroup) {
    for (const member of [projectGroup, ...projectGroup.memberProjects]) {
      if (member.workspaceRoot.trim().length > 0) {
        keys.add(deriveProjectGroupingOverrideKey(member));
      }
    }
  }
  for (const key of bucket.overrideKeys ?? []) {
    if (key.trim().length > 0) keys.add(key);
  }
  return [...keys];
}

/** Builds a clean updated `sidebarProjectGroupingOverrides` map for reversible group/ungroup/reset actions. */
export function buildGroupingOverridePatch(
  physicalKeys: readonly string[],
  globalMode: SidebarProjectGroupingMode,
  currentOverrides: Readonly<Record<string, SidebarProjectGroupingMode>>,
  action: BucketGroupingAction,
): Record<string, SidebarProjectGroupingMode> {
  const next: Record<string, SidebarProjectGroupingMode> = { ...currentOverrides };
  for (const key of physicalKeys) {
    if (action === "reset" || action === globalMode) {
      delete next[key];
    } else {
      next[key] = action;
    }
  }
  return next;
}
