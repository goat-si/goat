// Seam for v1 apps/web/src/state/entities.ts (goat 916b5ccc1b2), shared by lanes F and P2-M. The provider screens read
// projects (ACP custom-model editor) and thread shells (which threads a provider change would stop). GOAT 2 has no
// v1 projects of its own (lane F lists the host projects and the no-project folder), and P2-M does not wire thread shells.
// Lane F: useThreadShell answers a GOAT 2 card's shell (G6), except inside the thread sidebar.
import { type EnvironmentId, OrchestrationProjectShell, type ProjectId, type ProviderInstanceId, type RepositoryIdentity, type ScopedProjectRef, type ScopedThreadRef, type ServerConfig, ThreadId } from "@goat2/contracts";
import * as Schema from "effect/Schema";
import { findThreadCard, resolveLauncherOwnerKey, threadKey } from "../host/threadIdentity.ts";
import { effectiveThreadCwd } from "../host/threadCwd.ts";
import { readLocalNodeId, useLocalNodeId } from "./fleetSnapshot.ts";
import type { EnvironmentProject, EnvironmentThread, EnvironmentThreadShell, EnvironmentThreadStructure } from "@goat2/client-runtime/state/models";
import { GOAT2_SCRATCH_ROOT, draftProjects, listedProjects, readNewThreadDraft, subscribeNewThreadDraft, useListedProjects } from "../newThreadDraft";
import { InNewThreadHero } from "../inNewThreadHero";
import { scopeThreadRef } from "@goat2/client/scoped-refs";
import { parseScopedThreadKey } from "../scopedThreadKey.ts";
import { useContext, useRef, useSyncExternalStore } from "react";
import type { HostClient } from "../host/client.ts";
import { getActiveHostClient, useHostSelector, useOptionalHostClient } from "../host/HostProvider.tsx";
import { cardProjectLabel, type ThreadCard } from "@goat2/contracts-rs";
import { GOAT2_ENVIRONMENT_ID } from "../environment";
import { cardEnvironmentId, cardShell, projectFolderOf } from "../sidebar/cardShell";
import { InThreadSidebar } from "../sidebar/inThreadSidebar";
import { currentPalettePort, usePalettePort } from "../palette/palettePort";
import { InCommandPalette } from "../palette/inCommandPalette.ts";
import { useForgeCapability } from "../forge/forgePort.ts";
import { readThreadOpensVersion, subscribeThreadOpens } from "./threadOpens";
export { useTurnThreadCardPlace } from "./turnThreadCardPlace.ts";

const EMPTY_KEYS: ReadonlyArray<string> = [];
const EMPTY_SHELLS: ReadonlyArray<EnvironmentThreadShell> = [];

function stringArrayEqual(a: ReadonlyArray<string>, b: ReadonlyArray<string>): boolean {
  if (a === b) return true;
  if (a.length !== b.length) return false;
  for (let i = 0; i < a.length; i++) if (a[i] !== b[i]) return false;
  return true;
}

/** The card a scoped ref names: a remote environment's card sits under its machine-scoped key (L1 S2); this
 * environment's ref may name a local card or (through its bare id) a remote one. */
function cardForRef(cards: Readonly<Record<string, ThreadCard>>, ref: Pick<ScopedThreadRef, "environmentId" | "threadId">): ThreadCard | undefined {
  if (ref.environmentId === GOAT2_ENVIRONMENT_ID) return findThreadCard(cards, ref.threadId) ?? undefined;
  return cards[threadKey(ref.threadId, { nodeId: ref.environmentId })] ?? undefined;
}

function matchesRefEnvironment(ref: ScopedThreadRef, card: ThreadCard): boolean {
  return ref.environmentId === GOAT2_ENVIRONMENT_ID || cardEnvironmentId(card) === ref.environmentId;
}

/** Checks only the given scoped thread keys against HostState.cards (`O(candidateKeys.length)` instead of scanning
 * all 500-1,000 cards on every card_changed). Returns a stable empty array when no candidates exist. */
export function useExistingServerThreadKeys(candidateKeys: ReadonlyArray<string>): ReadonlyArray<string> {
  return useHostSelector((snapshot) => {
    if (candidateKeys.length === 0) return EMPTY_KEYS;
    const cards = snapshot.state.cards;
    const existing: string[] = [];
    for (const key of candidateKeys) {
      const ref = parseScopedThreadKey(key);
      const card = ref ? cardForRef(cards, ref) : undefined;
      if (ref && card !== undefined && matchesRefEnvironment(ref, card)) {
        existing.push(key);
      }
    }
    return existing.length === 0 ? EMPTY_KEYS : existing;
  }, stringArrayEqual);
}

export interface Goat2ProjectShell {
  readonly id: ProjectId;
  readonly environmentId: EnvironmentId;
  readonly title: string;
  readonly workspaceRoot: string;
  /** P3-W (lifted RightPanelTab.tsx: a pull request tab's forge host). GOAT 2 projects carry none yet. */
  readonly repositoryIdentity?: RepositoryIdentity | null;
}

export interface Goat2ThreadShell {
  readonly id: ThreadId;
  readonly environmentId: EnvironmentId;
  readonly providerInstanceId: ProviderInstanceId;
  readonly runtime: { readonly activeRunId: string | null } | null;
  /** P3-W (lifted RightPanelTab.tsx resolves a pull request tab's link from thread shells). */
  readonly pullRequests: EnvironmentThreadShell["pullRequests"];
}

const decodePaletteProject = Schema.decodeUnknownSync(Schema.toCodecJson(OrchestrationProjectShell));
const SYNTHETIC_REMOTE_PROJECT_EPOCH = "1970-01-01T00:00:00.000Z";

/** Lane F (owner new-thread brief part 1): the host's projects (subscribe_projects, published by thread mode) and the
 * no-project folder, as v1 EnvironmentProjects (seam goat2/newThreadDraft.ts), for the draft hero's project picker.
 * Inside CommandPalette, also synthesizes archived project entries for remote thread cards so ThreadCommandSubtitle
 * shows `<folder> · <Machine>` without polluting pickable local new-thread project groups. */
export function useProjects(): ReadonlyArray<EnvironmentProject> {
  const localProjects = useListedProjects();
  const inNewThreadHero = useContext(InNewThreadHero);
  const activeDraftProjects = useSyncExternalStore(
    inNewThreadHero ? subscribeNewThreadDraft : NO_SUBSCRIBE,
    inNewThreadHero ? draftProjects : listedProjects,
    listedProjects,
  );
  const inPalette = useContext(InCommandPalette);
  const client = useOptionalHostClient();
  const palettePort = usePalettePort();
  const hostCards = useSyncExternalStore(
    inPalette && client ? client.subscribe : NO_SUBSCRIBE,
    inPalette && client ? () => client.getSnapshot().state.cards : READ_EMPTY_CARDS,
    READ_EMPTY_CARDS,
  );
  if (inNewThreadHero) return activeDraftProjects;
  if (!inPalette) return localProjects;
  const cards = client ? hostCards : (palettePort?.cards() ?? EMPTY_CARDS);
  const seen = new Set(localProjects.map((project) => `${project.environmentId}:${project.id}`));
  const extra: EnvironmentProject[] = [];
  for (const card of Object.values(cards)) {
    if (!card.machine?.nodeId.trim() || card.kind === "bot" || card.kind === "worker") continue;
    const environmentId = cardEnvironmentId(card);
    const folder = projectFolderOf(card);
    const id = folder || "goat2";
    const key = `${environmentId}:${id}`;
    if (seen.has(key)) continue;
    seen.add(key);
    extra.push({
      ...decodePaletteProject({
        id,
        title: cardProjectLabel(card) || "Thread",
        workspaceRoot: card.workspace?.root || effectiveThreadCwd(card) || "/",
        defaultModelSelection: null,
        scripts: [],
        createdAt: SYNTHETIC_REMOTE_PROJECT_EPOCH,
        updatedAt: SYNTHETIC_REMOTE_PROJECT_EPOCH,
        archivedAt: SYNTHETIC_REMOTE_PROJECT_EPOCH,
      }),
      environmentId,
    });
  }
  return extra.length > 0 ? [...localProjects, ...extra] : localProjects;
}

const EMPTY_CARDS: Readonly<Record<string, ThreadCard>> = {};
const NO_SUBSCRIBE = () => () => {};
const READ_EMPTY_CARDS = () => EMPTY_CARDS;

/** G20: All non-bot thread shells from HostState.cards (or installed PaletteHostPort in standalone tests),
 * mapped through cardShell so lifted CommandPaletteThreadItems & CommandPaletteLookups search all local threads.
 * Pass `enabled = false` to skip subscribing to cards when a caller does not need thread shells. */
export function useThreadShells(enabled = true): ReadonlyArray<EnvironmentThreadShell> {
  const client = useOptionalHostClient();
  const palettePort = usePalettePort();
  const hostCards = useSyncExternalStore(
    enabled && client ? client.subscribe : NO_SUBSCRIBE,
    enabled && client ? () => client.getSnapshot().state.cards : READ_EMPTY_CARDS,
    READ_EMPTY_CARDS,
  );
  const opensVersion = useSyncExternalStore(
    enabled ? subscribeThreadOpens : NO_SUBSCRIBE,
    readThreadOpensVersion,
    readThreadOpensVersion,
  );
  const cards = enabled ? (client ? hostCards : (palettePort?.cards() ?? EMPTY_CARDS)) : EMPTY_CARDS;
  if (!enabled) return EMPTY_SHELLS;
  // React Compiler caches the list on its arguments; opensVersion is among them so a recorded open rebuilds it.
  return threadShellsOf(cards, opensVersion);
}

function threadShellsOf(cards: Readonly<Record<string, ThreadCard>>, opensVersion: number): ReadonlyArray<EnvironmentThreadShell> {
  void opensVersion;
  const out: EnvironmentThreadShell[] = [];
  for (const card of Object.values(cards)) {
    if (card.kind === "bot" || card.kind === "worker") continue;
    const shell = cardShell(card, cards);
    if (shell !== null) out.push(shell);
  }
  return out;
}

export async function waitForProject(
  ref: ScopedProjectRef,
  _timeoutMs?: number,
): Promise<EnvironmentProject | null> {
  if (ref.environmentId !== GOAT2_ENVIRONMENT_ID) return null;
  return listedProjects().find((project) => project.id === ref.projectId) ?? null;
}

export interface Goat2EnvironmentServerConfig {
  readonly environment: {
    readonly capabilities: {
      readonly pullRequests?: boolean;
      readonly threadPullRequests?: boolean;
      readonly threadPullRequestLinking?: boolean;
      readonly commandOutputStreaming?: boolean;
    };
  };
  // Lane F (details card, ThreadDetailsPanel.tsx:96-100, :257): v1 ServerConfig fields it reads; with no config the
  // card offers no git rows and no usage limits.
  readonly scratchWorkspaceRoot?: string;
  readonly usageLimitSources?: ServerConfig["usageLimitSources"];
}

/** P3-W (lifted RightPanelTab.tsx reads an environment's pull request capabilities). GOAT 2's one config (below) reports
 * no pull request capabilities (only commandOutputStreaming, P3-R), so no environment reports pull requests and a pull request tab asks for no detail (until P3-G). */
export function useServerConfigs(): ReadonlyMap<EnvironmentId, Goat2EnvironmentServerConfig> {
  // The host links and unlinks a thread's pull requests (link_thread_pull_request) when it has a forge, so the lifted
  // CommandPalette offers "Link pull request to thread" (v1 CommandPalette.tsx:1367-1381 reads threadPullRequestLinking).
  // Subscribe only to the boolean forge capability so PR updates and git actions never re-render config readers.
  const forgeEnabled = useForgeCapability(useOptionalHostClient());
  return forgeEnabled ? GOAT2_SERVER_CONFIGS_WITH_PR_LINKING : GOAT2_SERVER_CONFIGS;
}

/** Scoped single-environment server config selector: skips subscribing to forge capability for non-local environments or when linking capability is not needed. */
export function useServerConfig(
  environmentId: EnvironmentId | null,
  options?: { readonly trackForgeLinking?: boolean },
): Goat2EnvironmentServerConfig | undefined {
  const client = useOptionalHostClient();
  const trackForge =
    options?.trackForgeLinking !== false && environmentId === GOAT2_ENVIRONMENT_ID;
  const forgeEnabled = useForgeCapability(client, trackForge);
  if (environmentId === null) return undefined;
  return (trackForge && forgeEnabled ? GOAT2_SERVER_CONFIGS_WITH_PR_LINKING : GOAT2_SERVER_CONFIGS).get(
    environmentId,
  );
}
// Lane F (details card): this machine's config with only what GOAT 2 knows: no pull request capabilities (P3-W reads
// them), and the no-project folder as v1's scratch root, so a No project draft gets no git rows (ThreadDetailsPanel.tsx:96-100).
// P3-R: command rows stream their output (seam state/orchestration.ts over the host's live command output and get_turn_item).
const GOAT2_SERVER_CONFIGS = new Map([[GOAT2_ENVIRONMENT_ID, { environment: { capabilities: { commandOutputStreaming: true } }, scratchWorkspaceRoot: GOAT2_SCRATCH_ROOT }]]);
const GOAT2_SERVER_CONFIGS_WITH_PR_LINKING = new Map([[GOAT2_ENVIRONMENT_ID, { environment: { capabilities: { commandOutputStreaming: true, threadPullRequestLinking: true } }, scratchWorkspaceRoot: GOAT2_SCRATCH_ROOT }]]);

function launcherIdOf(card: ThreadCard): string | null {
  if (card.parent !== null) return null;
  const launcher = card.launchedBy;
  if (launcher == null) return null;
  return typeof launcher.threadId === "string" && launcher.threadId.trim().length > 0 ? launcher.threadId : null;
}

function launcherCardOf(card: ThreadCard, cards: Readonly<Record<string, ThreadCard>>, id: string, localNodeId: string | null): ThreadCard | undefined {
  const environmentId = card.launchedBy?.environmentId;
  // A named machine: where this map holds the launcher (resolveLauncherOwnerKey; also a Pen 2 node id from an older
  // host), this machine when it is this machine's own node id; never a same-id local card for another machine. The
  // child's own machine otherwise (P2 "Launchers fall back to a colliding local card").
  if (environmentId?.trim()) return cards[resolveLauncherOwnerKey(card, { threadId: id, environmentId }, cards, localNodeId)];
  return cards[threadKey(id, card.machine)];
}

function rootIdOf(card: ThreadCard, cards: Readonly<Record<string, ThreadCard>>): string {
  let at = card;
  const seen = new Set<string>();
  while (at.parent && !seen.has(at.id)) {
    const next = cards[threadKey(at.parent.threadId, at.machine)];
    if (!next) break;
    seen.add(at.id);
    at = next;
  }
  return at.id;
}

function lookupCardsFor(card: ThreadCard, cards: Readonly<Record<string, ThreadCard>>, localNodeId: string | null): Record<string, ThreadCard> {
  const out: Record<string, ThreadCard> = { [threadKey(card.id, card.machine)]: card };
  let at: ThreadCard = card;
  const seen = new Set<string>();
  while (at.parent && !seen.has(at.id)) {
    seen.add(at.id);
    const next = cards[threadKey(at.parent.threadId, at.machine)];
    if (!next) break;
    out[threadKey(next.id, next.machine)] = next;
    at = next;
  }
  const launcherId = launcherIdOf(card);
  if (launcherId !== null) {
    const launcher = launcherCardOf(card, cards, launcherId, localNodeId);
    if (launcher) out[threadKey(launcher.id, launcher.machine)] = launcher;
  }
  return out;
}

interface QuietCardKey {
  readonly id: string;
  readonly kind: string;
  readonly title: string;
  readonly machineNodeId: string | undefined;
  readonly machineName: string | undefined;
  readonly botId: string | null;
  readonly projectId: string | null;
  readonly status: string;
  readonly archivedAt: string | null;
  readonly latestAnswerExcerpt: string;
  readonly sideChatOf: string | undefined;
  readonly pinnedAt: string | undefined;
  readonly pinOrderKey: string | undefined;
  readonly settledOverride: string | null | undefined;
  readonly settledAt: string | null | undefined;
  readonly unsettledAt: string | null | undefined;
  readonly snoozedUntil: string | null | undefined;
  readonly snoozedAt: string | null | undefined;
  readonly autoSettleDisabledAt: string | null | undefined;
  readonly activeRunId: string | undefined;
  readonly activeRunStartedAt: string | null | undefined;
  readonly unread: boolean | undefined;
  readonly fencedAt: string | undefined;
  readonly needsYouKind: string | undefined;
  readonly needsYouSummary: string | undefined;
  readonly workspacePreparation: string | null | undefined;
  readonly workspaceBranch: string | null | undefined;
  readonly parentThreadId: string | null;
  readonly launcherKind: string | undefined;
  readonly launcherThreadId: string | undefined;
  readonly launcherEnvironmentId: string | null | undefined;
  readonly launcherEnvironmentLabel: string | null | undefined;
  readonly launcherThreadTitle: string | null | undefined;
  readonly launcherVia: string | null | undefined;
  readonly launcherWorkKind: string | null | undefined;
  readonly launcherRunId: string | null | undefined;
  readonly launcherCardTitle: string | undefined;
  readonly launcherCardMachineNodeId: string | null | undefined;
  readonly root: string;
  readonly engineProviderInstanceId: string;
  readonly engineModelInstanceId: string;
  readonly engineModel: string;
  readonly engineRuntimeMode: string;
  readonly engineCwd: string;
  readonly effectiveCwd: string | undefined;
  /** Whether the host counts running children: an idle thread with any is held (cardShell pendingBackgroundTasks). Only
   * the hold is quiet; the count itself stays noisy. */
  readonly childrenHold: boolean;
}

function quietCardKeyOf(card: ThreadCard, cards: Readonly<Record<string, ThreadCard>>, localNodeId: string | null): QuietCardKey {
  const launcher = card.parent === null ? card.launchedBy : undefined;
  const launcherId = launcherIdOf(card);
  const launcherCard = launcherId !== null ? launcherCardOf(card, cards, launcherId, localNodeId) : undefined;
  return {
    id: card.id,
    kind: card.kind,
    title: card.title,
    machineNodeId: card.machine?.nodeId,
    machineName: card.machine?.name,
    botId: card.botId,
    projectId: card.projectId,
    status: card.status,
    archivedAt: card.archivedAt,
    latestAnswerExcerpt: card.latestAnswerExcerpt,
    sideChatOf: card.sideChatOf,
    pinnedAt: card.pinnedAt,
    pinOrderKey: card.pinOrderKey,
    settledOverride: card.settledOverride,
    settledAt: card.settledAt,
    unsettledAt: card.unsettledAt,
    snoozedUntil: card.snoozedUntil,
    snoozedAt: card.snoozedAt,
    autoSettleDisabledAt: card.autoSettleDisabledAt,
    activeRunId: card.activeRunId,
    activeRunStartedAt: card.activeRunStartedAt,
    unread: card.unread,
    fencedAt: card.fenced?.at,
    needsYouKind: card.needsYou?.kind,
    needsYouSummary: card.needsYou?.summary,
    workspacePreparation: card.workspace?.preparation,
    workspaceBranch: card.workspace?.branch,
    parentThreadId: card.parent?.threadId ?? null,
    launcherKind: launcher?.kind,
    launcherThreadId: launcher?.threadId,
    launcherEnvironmentId: launcher?.environmentId,
    launcherEnvironmentLabel: launcher?.environmentLabel,
    launcherThreadTitle: launcher?.threadTitle,
    launcherVia: launcher?.via,
    launcherWorkKind: launcher?.workKind,
    launcherRunId: launcher?.runId,
    launcherCardTitle: launcherCard?.title,
    launcherCardMachineNodeId: launcherCard ? (launcherCard.machine?.nodeId ?? null) : undefined,
    root: rootIdOf(card, cards),
    engineProviderInstanceId: card.engine.providerInstanceId,
    engineModelInstanceId: card.engine.modelSelection.instanceId,
    engineModel: card.engine.modelSelection.model,
    engineRuntimeMode: card.engine.runtimeMode,
    engineCwd: card.engine.cwd,
    effectiveCwd: card.effectiveCwd,
    childrenHold: (card.children?.running ?? 0) > 0,
  };
}

function quietKeyEqual(a: QuietCardKey, b: QuietCardKey): boolean {
  return (
    a.id === b.id &&
    a.kind === b.kind &&
    a.title === b.title &&
    a.machineNodeId === b.machineNodeId &&
    a.machineName === b.machineName &&
    a.botId === b.botId &&
    a.projectId === b.projectId &&
    a.status === b.status &&
    a.archivedAt === b.archivedAt &&
    // Keep the current preview while streaming. Status and run changes still publish the new shell.
    (a.status === "running" || a.latestAnswerExcerpt === b.latestAnswerExcerpt) &&
    a.sideChatOf === b.sideChatOf &&
    a.pinnedAt === b.pinnedAt &&
    a.pinOrderKey === b.pinOrderKey &&
    a.settledOverride === b.settledOverride &&
    a.settledAt === b.settledAt &&
    a.unsettledAt === b.unsettledAt &&
    a.snoozedUntil === b.snoozedUntil &&
    a.snoozedAt === b.snoozedAt &&
    a.autoSettleDisabledAt === b.autoSettleDisabledAt &&
    a.activeRunId === b.activeRunId &&
    a.activeRunStartedAt === b.activeRunStartedAt &&
    a.unread === b.unread &&
    a.fencedAt === b.fencedAt &&
    a.needsYouKind === b.needsYouKind &&
    a.needsYouSummary === b.needsYouSummary &&
    a.workspacePreparation === b.workspacePreparation &&
    a.workspaceBranch === b.workspaceBranch &&
    a.parentThreadId === b.parentThreadId &&
    a.launcherKind === b.launcherKind &&
    a.launcherThreadId === b.launcherThreadId &&
    a.launcherEnvironmentId === b.launcherEnvironmentId &&
    a.launcherEnvironmentLabel === b.launcherEnvironmentLabel &&
    a.launcherThreadTitle === b.launcherThreadTitle &&
    a.launcherVia === b.launcherVia &&
    a.launcherWorkKind === b.launcherWorkKind &&
    a.launcherRunId === b.launcherRunId &&
    a.launcherCardTitle === b.launcherCardTitle &&
    a.launcherCardMachineNodeId === b.launcherCardMachineNodeId &&
    a.root === b.root &&
    a.engineProviderInstanceId === b.engineProviderInstanceId &&
    a.engineModelInstanceId === b.engineModelInstanceId &&
    a.engineModel === b.engineModel &&
    a.engineRuntimeMode === b.engineRuntimeMode &&
    a.engineCwd === b.engineCwd &&
    a.effectiveCwd === b.effectiveCwd &&
    a.childrenHold === b.childrenHold
  );
}

// Lane F, gap G6: a thread's shell from its GOAT 2 card (seam goat2/sidebar/cardShell.ts), so the inbox and the timeline's
// thread links show the thread's title. Inside the thread sidebar rows read none (seam goat2/sidebar/inThreadSidebar.ts).
export function useThreadShell(ref: ScopedThreadRef | null): EnvironmentThreadShell | null {
  const inSidebar = useContext(InThreadSidebar);
  const activeRef = inSidebar ? null : ref;
  const localNodeId = useLocalNodeId(activeRef !== null);
  // Only this thread's card, its parent chain, and its launcher card (for root / launcher env + title):
  // other cards' frames do not re-render the caller.
  const lookup = useHostSelector((snapshot) => {
    if (activeRef === null) return null;
    const card = cardForRef(snapshot.state.cards, activeRef);
    if (!card || !matchesRefEnvironment(activeRef, card)) return null;
    return lookupCardsFor(card, snapshot.state.cards, localNodeId);
  });
  if (!lookup || activeRef === null) return null;
  const card = cardForRef(lookup, activeRef);
  return card ? cardShell(card, lookup, localNodeId) : null;
}

const READ_NULL_SHELL = () => null;

// Quiet thread shell selector for TurnThreadCards and other timeline/details consumers:
// compares only quiet card fields (plus launcher card title/machine & lineage root) so noisy streaming/timestamp/cursor
// updates (updatedAt, appliedSeq, cardSeq, contextUsage, children, openAsks, openResends) do not re-render callers.
export function useQuietThreadShell(ref: ScopedThreadRef | null): EnvironmentThreadShell | null {
  const client = useOptionalHostClient();
  const activeRef = client !== null ? ref : null;
  const localNodeId = useLocalNodeId(activeRef !== null);
  const cacheRef = useRef<{
    readonly client: HostClient | null;
    readonly environmentId: EnvironmentId | null;
    readonly threadId: string | null;
    readonly key: QuietCardKey | null;
    readonly shell: EnvironmentThreadShell | null;
  } | null>(null);

  const subscribe = client !== null && activeRef !== null ? client.subscribe : NO_SUBSCRIBE;

  const getSnapshot = (): EnvironmentThreadShell | null => {
    if (client === null || activeRef === null) {
      if (
        cacheRef.current !== null &&
        cacheRef.current.client === client &&
        cacheRef.current.environmentId === null &&
        cacheRef.current.threadId === null &&
        cacheRef.current.shell === null
      ) {
        return null;
      }
      cacheRef.current = { client, environmentId: null, threadId: null, key: null, shell: null };
      return null;
    }
    const { environmentId, threadId } = activeRef;
    const cards = client.getSnapshot().state.cards;
    const card = cardForRef(cards, activeRef);
    if (!card || !matchesRefEnvironment(activeRef, card)) {
      if (
        cacheRef.current !== null &&
        cacheRef.current.client === client &&
        cacheRef.current.environmentId === environmentId &&
        cacheRef.current.threadId === threadId &&
        cacheRef.current.key === null
      ) {
        return cacheRef.current.shell;
      }
      cacheRef.current = { client, environmentId, threadId, key: null, shell: null };
      return null;
    }
    const key = quietCardKeyOf(card, cards, localNodeId);
    const prev = cacheRef.current;
    if (
      prev !== null &&
      prev.client === client &&
      prev.environmentId === environmentId &&
      prev.threadId === threadId &&
      prev.key !== null &&
      quietKeyEqual(prev.key, key)
    ) {
      return prev.shell;
    }
    const decoded = cardShell(card, lookupCardsFor(card, cards, localNodeId), localNodeId);
    // The sidebar shell cache ignores host-only fields. Publish a new snapshot when the
    // effective cwd changes even if the decoded v1 shell itself is otherwise identical.
    const shell = decoded !== null && prev?.shell === decoded && prev.key?.effectiveCwd !== key.effectiveCwd
      ? { ...decoded } : decoded;
    cacheRef.current = { client, environmentId, threadId, key, shell };
    return shell;
  };

  return useSyncExternalStore(subscribe, getSnapshot, READ_NULL_SHELL);
}

export function readThreadShell(ref: ScopedThreadRef): EnvironmentThreadShell | null {
  const client = getActiveHostClient();
  const cards = client?.getSnapshot().state.cards ?? currentPalettePort()?.cards();
  if (!cards) return null;
  const card = cardForRef(cards, ref);
  if (!card || !matchesRefEnvironment(ref, card)) return null;
  // As useThreadShell: this machine's node id from the host's fleet (null until known: a launcher another machine names
  // never resolves to a same-id local thread); a palette port without a host keeps the older inference.
  return cardShell(card, cards, client ? readLocalNodeId(client) : undefined);
}

const READ_NULL_DRAFT = () => null;
const READ_NULL_PROJECT = () => null;

/** Lane F (new-thread brief, BranchToolbar): v1 useProject over GOAT 2's listed projects (and remote draft projects when
 * targeting another machine, lane N7), so the toolbar and branch picker see the draft's project. */
export function useProject(ref: ScopedProjectRef | null): EnvironmentProject | null {
  const isLocal = ref !== null && ref.environmentId === GOAT2_ENVIRONMENT_ID;
  const isRemote = ref !== null && !isLocal;
  const localProjectId = isLocal ? ref.projectId : null;
  const localProject = useSyncExternalStore(
    isLocal ? subscribeNewThreadDraft : NO_SUBSCRIBE,
    isLocal
      ? () => listedProjects().find((p) => p.id === localProjectId) ?? null
      : READ_NULL_PROJECT,
    READ_NULL_PROJECT,
  );
  const draft = useSyncExternalStore(
    isRemote ? subscribeNewThreadDraft : NO_SUBSCRIBE,
    isRemote ? readNewThreadDraft : READ_NULL_DRAFT,
    READ_NULL_DRAFT,
  );
  if (ref === null) return null;
  if (isLocal) {
    return localProject;
  }
  if (draft?.machine && draft.machine.nodeId === ref.environmentId) {
    return draftProjects(draft).find((p) => p.id === ref.projectId) ?? null;
  }
  return null;
}
/** Lane F (BranchToolbar): v1 useThreadProjection; GOAT 2 has no v1 thread projections (threads come from the host log). */
export function useThreadProjection(_ref: ScopedThreadRef | null): EnvironmentThread | null {
  return null;
}
/** Quiet metadata thread projection without streaming text deltas (matches v1 useQuietThreadProjection). */
export function useQuietThreadProjection(_ref: ScopedThreadRef | null): EnvironmentThreadStructure | null {
  return null;
}

export function useAssistantMessageText(
  _ref: ScopedThreadRef | null,
  row: { readonly item: { readonly type: string; readonly text?: string } } | undefined,
): string | null {
  return row?.item.type === "assistant_message" ? (row.item.text ?? null) : null;
}

// P3-D (lifted diffs/DiffPanelTurn.tsx): a tool call's own patch opens from its timeline row (P3-R). Until the Changes
// tab is opened that way, it reads no turn items, so a tool-call selection finds no row and keeps its revision.
export function useQuietThreadVisibleTurnItems(
  _ref: ScopedThreadRef | null,
): ReadonlyArray<import("@goat2/client-runtime/state/models").ThreadStructureVisibleTurnItem> {
  return [];
}
