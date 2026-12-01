// Seam for v1 apps/web/src/state/entities.ts (goat 916b5ccc1b2), shared by lanes F and P2-M. The provider screens read
// projects (ACP custom-model editor) and thread shells (which threads a provider change would stop). GOAT 2 has no
// v1 projects of its own (lane F lists the host projects and the no-project folder), and P2-M does not wire thread shells.
// Lane F: useThreadShell answers a GOAT 2 card's shell (G6), except inside the thread sidebar.
import { type EnvironmentId, type ProjectId, type ProviderInstanceId, type RepositoryIdentity, type ScopedProjectRef, type ScopedThreadRef, type ServerConfig, ThreadId } from "@goat/contracts";
import type { EnvironmentProject, EnvironmentThread, EnvironmentThreadShell } from "@goat/client-runtime/state/models";
import { GOAT2_SCRATCH_ROOT, listedProjects, useListedProjects } from "../goat2/newThreadDraft";
import { parseScopedThreadKey, scopeThreadRef } from "@goat/client-runtime/environment";
import { useContext, useMemo, useSyncExternalStore } from "react";
import { useHostSelector, useOptionalHostClient } from "../../../host/HostProvider.tsx";
import type { ThreadCard } from "@goat2/contracts-rs";
import { GOAT2_ENVIRONMENT_ID } from "../goat2/environment";
import { cardShell } from "../goat2/sidebar/cardShell";
import { InThreadSidebar } from "../goat2/sidebar/inThreadSidebar";
import { usePalettePort } from "../goat2/palette/palettePort";
import { readThreadOpensVersion, subscribeThreadOpens } from "./threadOpens";

const EMPTY_KEYS: ReadonlyArray<string> = [];
const EMPTY_SHELLS: ReadonlyArray<EnvironmentThreadShell> = [];

function stringArrayEqual(a: ReadonlyArray<string>, b: ReadonlyArray<string>): boolean {
  if (a === b) return true;
  if (a.length !== b.length) return false;
  for (let i = 0; i < a.length; i++) if (a[i] !== b[i]) return false;
  return true;
}

export function useThreadRefs(): ReadonlyArray<ScopedThreadRef> {
  const cards = useHostSelector((snapshot) => snapshot.state.cards, Object.is);
  return useMemo(() => Object.keys(cards).map((id) => scopeThreadRef(GOAT2_ENVIRONMENT_ID, ThreadId.make(id))), [cards]);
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
      if (ref && ref.environmentId === GOAT2_ENVIRONMENT_ID && cards[ref.threadId] !== undefined) {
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

/** Lane F (owner new-thread brief part 1): the host's projects (subscribe_projects, published by thread mode) and the
 * no-project folder, as v1 EnvironmentProjects (seam goat2/newThreadDraft.ts), for the draft hero's project picker. */
export function useProjects(): ReadonlyArray<EnvironmentProject> {
  return useListedProjects();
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
  return useMemo(() => {
    if (!enabled) return EMPTY_SHELLS;
    void opensVersion;
    const out: EnvironmentThreadShell[] = [];
    for (const card of Object.values(cards)) {
      if (card.kind === "bot") continue;
      const shell = cardShell(card, cards);
      if (shell !== null) out.push(shell);
    }
    return out;
  }, [enabled, cards, opensVersion]);
}

export async function waitForProject(
  ref: ScopedProjectRef,
  _timeoutMs?: number,
): Promise<EnvironmentProject | null> {
  if (ref.environmentId !== GOAT2_ENVIRONMENT_ID) return null;
  return listedProjects().find((project) => project.id === ref.projectId) ?? null;
}

/** P3-W (lifted RightPanelTab.tsx reads an environment's pull request capabilities). GOAT 2's one config (below) reports
 * no pull request capabilities (only commandOutputStreaming, P3-R), so no environment reports pull requests and a pull request tab asks for no detail (until P3-G). */
export function useServerConfigs(): ReadonlyMap<
  EnvironmentId,
  {
    readonly environment: { readonly capabilities: { readonly pullRequests?: boolean; readonly threadPullRequests?: boolean; readonly commandOutputStreaming?: boolean } };
    // Lane F (details card, ThreadDetailsPanel.tsx:96-100, :257): v1 ServerConfig fields it reads; with no config the
    // card offers no git rows and no usage limits.
    readonly scratchWorkspaceRoot?: string;
    readonly usageLimitSources?: ServerConfig["usageLimitSources"];
  }
> {
  return GOAT2_SERVER_CONFIGS;
}
// Lane F (details card): this machine's config with only what GOAT 2 knows: no pull request capabilities (P3-W reads
// them), and the no-project folder as v1's scratch root, so a No project draft gets no git rows (ThreadDetailsPanel.tsx:96-100).
// P3-R: command rows stream their output (seam state/orchestration.ts over the host's live command output and get_turn_item).
const GOAT2_SERVER_CONFIGS = new Map([[GOAT2_ENVIRONMENT_ID, { environment: { capabilities: { commandOutputStreaming: true } }, scratchWorkspaceRoot: GOAT2_SCRATCH_ROOT }]]);

// Lane F, gap G6: a thread's shell from its GOAT 2 card (seam goat2/sidebar/cardShell.ts), so the inbox and the timeline's
// thread links show the thread's title. Inside the thread sidebar rows read none (seam goat2/sidebar/inThreadSidebar.ts).
export function useThreadShell(ref: ScopedThreadRef | null): EnvironmentThreadShell | null {
  const inSidebar = useContext(InThreadSidebar);
  const threadId = inSidebar || ref === null || ref.environmentId !== GOAT2_ENVIRONMENT_ID ? null : ref.threadId;
  // Only this thread's card and its launcher's (for the parent title): other cards' frames do not re-render the caller.
  const pair = useHostSelector((snapshot) => {
    const card = threadId ? snapshot.state.cards[threadId] : undefined;
    return { card, parent: card?.parent ? snapshot.state.cards[card.parent.threadId] : undefined };
  });
  if (!pair.card) return null;
  const cards = pair.parent ? { [pair.card.id]: pair.card, [pair.parent.id]: pair.parent } : { [pair.card.id]: pair.card };
  return cardShell(pair.card, cards);
}

// wp7 (MessagesTimeline): the shells the lifted rows read. GOAT 2 has no v1 thread/project shells, so they are null;
// the assistant text comes from the row itself (v1 reads the same text from its atoms).
export function useQuietThreadShell(_ref: ScopedThreadRef | null): EnvironmentThreadShell | null {
  return null;
}

export function readThreadShell(_ref: ScopedThreadRef): EnvironmentThreadShell | null {
  return null;
}

/** Lane F (new-thread brief, BranchToolbar): v1 useProject over GOAT 2's listed projects (the host's projects and the
 * no-project folder, seam goat2/newThreadDraft.ts), so the toolbar and the details card see the draft's project. */
export function useProject(ref: ScopedProjectRef | null): EnvironmentProject | null {
  const projects = useListedProjects();
  if (ref === null || ref.environmentId !== GOAT2_ENVIRONMENT_ID) return null;
  return projects.find((p) => p.id === ref.projectId) ?? null;
}
/** Lane F (BranchToolbar): v1 useThreadProjection; GOAT 2 has no v1 thread projections (threads come from the host log). */
export function useThreadProjection(_ref: ScopedThreadRef | null): EnvironmentThread | null {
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
): ReadonlyArray<import("@goat/client-runtime/state/shell").ThreadStructureVisibleTurnItem> {
  return [];
}
