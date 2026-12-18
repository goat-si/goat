import type {
  EnvironmentId,
  OrchestrationV2ShellSnapshot,
  OrchestrationV2ThreadShell,
  ProjectId,
  ScopedProjectRef,
  ScopedThreadRef,
  ThreadId,
} from "@goat2/contracts";
import {
  isGoatBotConversationThreadId,
  isPendingApprovalRequest,
  isProviderNativeSubagentThread,
  isSideChatThread,
} from "@goat2/contracts";
import { Atom } from "effect/reactivity";

import { sameObjectIgnoringKeys } from "./sameData.ts";

import type { EnvironmentThreadShell, PendingSubagentRequest } from "./models.ts";
import { presentThreadShell, threadRuntimeIsActive } from "./models.ts";
import { type EnvironmentCatalogState, enabledEnvironmentIds } from "./connections.ts";
import { goatBotObservationThreadKeys, type GoatBotWorkRef } from "../goatBot/visibility.ts";
import {
  homeWorkGoverns,
  type HomeCurrentOpenableLink,
} from "../goatBot/homeCurrentOpenableWork.ts";
import {
  arrayElementsEqual,
  parseProjectRefCollectionKey,
  parseThreadKey,
  projectRefCollectionKey,
  threadKey,
  threadRefsEqual,
} from "./entities.ts";

export * from "../goatBot/visibility.ts";

const EMPTY_THREADS: ReadonlyArray<OrchestrationV2ThreadShell> = Object.freeze([]);
const EMPTY_SCOPED_THREAD_REFS: ReadonlyArray<ScopedThreadRef> = Object.freeze([]);
const EMPTY_THREAD_INDEX: ReadonlyMap<ThreadId, OrchestrationV2ThreadShell> = new Map();
const EMPTY_SUBAGENT_REQUESTS: ReadonlyMap<ThreadId, PendingSubagentRequest> = new Map();
const EMPTY_THREAD_REFS_BY_PROJECT: ReadonlyMap<
  ProjectId,
  ReadonlyArray<ScopedThreadRef>
> = new Map();

// An async question outlives the subagent's run, but once that run ends the
// parent is no longer waiting on the answer, so it stops counting as input.
// The activity run stays set when a follow-up is queued behind a blocked run;
// older servers omit it, so fall back to the latest run's status.
const isChildRunLive = (
  thread: Pick<OrchestrationV2ThreadShell, "activityRunStatus" | "status">,
) =>
  thread.activityRunStatus !== undefined
    ? thread.activityRunStatus !== null
    : thread.status === "preparing" ||
      thread.status === "starting" ||
      thread.status === "running" ||
      thread.status === "waiting";

/** Provider-native
    subagents ask on their parent, so they are skipped. */
export function subagentRequest(thread: OrchestrationV2ThreadShell): PendingSubagentRequest | null {
  const request = thread.pendingRuntimeRequest;
  if (
    request === null ||
    request.kind === "auth_refresh" ||
    thread.lineage.relationshipToParent !== "subagent" ||
    isProviderNativeSubagentThread(thread) ||
    (request.userOnly !== true && !isChildRunLive(thread))
  ) {
    return null;
  }
  return isPendingApprovalRequest(request) ? "approval" : "user_input";
}

export function pendingSubagentRequestsByThread(
  threads: ReadonlyArray<OrchestrationV2ThreadShell>,
): ReadonlyMap<ThreadId, PendingSubagentRequest> {
  const requests = new Map<ThreadId, PendingSubagentRequest>();
  let byId: ReadonlyMap<ThreadId, OrchestrationV2ThreadShell> | undefined;
  for (const child of threads) {
    const request = subagentRequest(child);
    // The coordinator answers child questions; approvals and user-only cards need the user.
    if (
      request === null ||
      (request === "user_input" && child.pendingRuntimeRequest?.userOnly !== true)
    )
      continue;
    byId ??= new Map(threads.map((thread) => [thread.id, thread] as const));
    const seen = new Set<ThreadId>([child.id]);
    let current: OrchestrationV2ThreadShell | undefined = child;
    while (current?.lineage.relationshipToParent === "subagent") {
      const parentId: ThreadId | null = current.lineage.parentThreadId;
      if (parentId === null || seen.has(parentId)) break;
      seen.add(parentId);
      if (requests.get(parentId) !== "approval") requests.set(parentId, request);
      current = byId.get(parentId);
    }
  }
  return requests.size === 0 ? EMPTY_SUBAGENT_REQUESTS : requests;
}

export function childThreadInputsTitle(
  children: ReadonlyArray<Pick<EnvironmentThreadShell, "hasPendingApprovals">>,
): string {
  const approvals = children.filter((child) => child.hasPendingApprovals).length;
  const need = approvals === 0 ? "input" : approvals === children.length ? "approval" : "you";
  return children.length === 1
    ? `Subagent needs ${need}`
    : `${children.length} subagents need ${need}`;
}

const STREAMING_SHELL_IGNORED_KEYS: ReadonlySet<string> = new Set([
  "updatedAt",
  "lastVisitedAt",
  "latestAnswerExcerpt",
  "itemCount",
  "visibleItemCount",
  "latestVisibleMessage",
  // A GOAT 2 card that is unread carries its own updatedAt here (goat2/shellProjection.ts), so it ticks with the run.
  "markedUnreadCompletionAt",
]);

// While a run streams, the server bumps the shell's timestamps, item counts and
// latest message several times a second. Only the zero crossing of the counts
// says anything (whether the thread has started), and of the unread mark only
// whether it is set (marked unread or read during the run). Once the run stops every
// field counts again, so snooze wakes and failure times read the current value.
function sameApartFromStreaming(
  previous: EnvironmentThreadShell,
  next: EnvironmentThreadShell,
): boolean {
  if (
    previous.environmentId !== next.environmentId ||
    previous.pendingSubagentRequest !== next.pendingSubagentRequest ||
    !threadRuntimeIsActive(next.runtime)
  ) {
    return false;
  }
  const before = previous.source;
  const after = next.source;
  return (
    before.itemCount > 0 === after.itemCount > 0 &&
    before.visibleItemCount > 0 === after.visibleItemCount > 0 &&
    (before.markedUnreadCompletionAt == null) === (after.markedUnreadCompletionAt == null) &&
    sameObjectIgnoringKeys(before, after, STREAMING_SHELL_IGNORED_KEYS)
  );
}

export function createEnvironmentThreadShellAtoms(input: {
  readonly catalogValueAtom: Atom.Atom<EnvironmentCatalogState>;
  readonly snapshotAtom: (
    environmentId: EnvironmentId,
  ) => Atom.Atom<OrchestrationV2ShellSnapshot | null>;
  /**
   * The work GOAT Bot's rows list, read again for an environment when its signal changes:
   * a bot launch or worker appeared, or a bot conversation recorded something.
   */
  readonly goatBotHomeWork?: (environmentId: EnvironmentId) => Atom.Atom<{
    readonly rosterKnown: boolean;
    readonly byBot: ReadonlyArray<{ readonly eligible: boolean }>;
    readonly links: ReadonlyArray<HomeCurrentOpenableLink>;
  }>;
  /**
   * The computer whose bot Home this client opens. When given, only its Home links govern
   * Threads; every other computer keeps the listed-work rule and reads no Home work at all.
   */
  readonly goatBotHomeEnvironmentId?: Atom.Atom<EnvironmentId | null>;
  readonly goatBotListedWork?: (source: {
    readonly environmentIdsAtom: Atom.Atom<ReadonlyArray<EnvironmentId>>;
    readonly signal: (environmentId: EnvironmentId) => Atom.Atom<string>;
  }) => Atom.Atom<ReadonlyArray<GoatBotWorkRef>>;
}) {
  // Point reads and aggregate lists share values without keeping an atom alive
  // for every listed thread. Replaced source objects can be collected.
  const scopedThreads = new WeakMap<
    OrchestrationV2ThreadShell,
    Map<string, EnvironmentThreadShell>
  >();
  const scopedThread = (
    environmentId: EnvironmentId,
    thread: OrchestrationV2ThreadShell,
    subagentRequests: ReadonlyMap<ThreadId, PendingSubagentRequest>,
  ) => {
    let byEnvironment = scopedThreads.get(thread);
    if (byEnvironment === undefined) {
      byEnvironment = new Map();
      scopedThreads.set(thread, byEnvironment);
    }
    const request = subagentRequests.get(thread.id) ?? null;
    const key = request === null ? environmentId : `${environmentId}:${request}`;
    let value = byEnvironment.get(key);
    if (value === undefined) {
      value = presentThreadShell(environmentId, thread, request);
      byEnvironment.set(key, value);
    }
    return value;
  };

  const environmentThreadsAtom = Atom.family((environmentId: EnvironmentId) =>
    Atom.make(
      (get): ReadonlyArray<OrchestrationV2ThreadShell> =>
        get(input.snapshotAtom(environmentId))?.threads ?? EMPTY_THREADS,
    ).pipe(Atom.withLabel(`environment-threads:${environmentId}`)),
  );

  const environmentThreadIndexAtom = Atom.family((environmentId: EnvironmentId) => {
    let previous: ReadonlyMap<ThreadId, OrchestrationV2ThreadShell> = EMPTY_THREAD_INDEX;
    return Atom.make((get): ReadonlyMap<ThreadId, OrchestrationV2ThreadShell> => {
      const threads = get(environmentThreadsAtom(environmentId));
      if (threads.length === 0) {
        previous = EMPTY_THREAD_INDEX;
        return previous;
      }
      if (
        previous.size === threads.length &&
        threads.every((thread) => previous.get(thread.id) === thread)
      ) {
        return previous;
      }
      previous = new Map(threads.map((thread) => [thread.id, thread] as const));
      return previous;
    }).pipe(Atom.withLabel(`environment-thread-index:${environmentId}`));
  });

  const pendingSubagentRequestsAtom = Atom.family((environmentId: EnvironmentId) => {
    let previous = EMPTY_SUBAGENT_REQUESTS;
    return Atom.make((get) => {
      const next = pendingSubagentRequestsByThread(get(environmentThreadsAtom(environmentId)));
      if (
        next.size === previous.size &&
        [...next].every(([threadId, request]) => previous.get(threadId) === request)
      ) {
        return previous;
      }
      previous = next;
      return next;
    }).pipe(Atom.withLabel(`environment-pending-subagent-requests:${environmentId}`));
  });

  const environmentThreadRefsAtom = Atom.family((environmentId: EnvironmentId) => {
    let previous: ReadonlyArray<ScopedThreadRef> = [];
    return Atom.make((get) => {
      const threads = get(environmentThreadsAtom(environmentId));
      // The same ids in the same order (every streaming tick): answered before a ref per thread is made.
      if (
        previous.length === threads.length &&
        threads.every((thread, index) => previous[index]?.threadId === thread.id)
      ) {
        return previous;
      }
      previous = threads.map((thread) => ({ environmentId, threadId: thread.id }));
      return previous;
    }).pipe(Atom.withLabel(`environment-thread-refs:${environmentId}`));
  });

  const environmentThreadRefsByProjectAtom = Atom.family((environmentId: EnvironmentId) => {
    let previous: ReadonlyMap<
      ProjectId,
      ReadonlyArray<ScopedThreadRef>
    > = EMPTY_THREAD_REFS_BY_PROJECT;
    return Atom.make((get) => {
      const grouped = new Map<ProjectId, ScopedThreadRef[]>();
      for (const thread of get(environmentThreadsAtom(environmentId))) {
        const refs = grouped.get(thread.projectId);
        const ref = { environmentId, threadId: thread.id };
        if (refs === undefined) {
          grouped.set(thread.projectId, [ref]);
        } else {
          refs.push(ref);
        }
      }
      if (grouped.size === 0) {
        previous = EMPTY_THREAD_REFS_BY_PROJECT;
        return previous;
      }
      const next = new Map<ProjectId, ReadonlyArray<ScopedThreadRef>>();
      for (const [projectId, refs] of grouped) {
        const previousRefs = previous.get(projectId);
        next.set(
          projectId,
          previousRefs !== undefined && threadRefsEqual(previousRefs, refs) ? previousRefs : refs,
        );
      }
      const previousProjectIds = [...previous.keys()];
      if (
        next.size === previous.size &&
        [...next].every(
          ([projectId, refs], index) =>
            previousProjectIds[index] === projectId && previous.get(projectId) === refs,
        )
      ) {
        return previous;
      }
      previous = next;
      return previous;
    }).pipe(Atom.withLabel(`environment-thread-refs-by-project:${environmentId}`));
  });

  const threadShellAtomFamily = Atom.family((key: string) => {
    const ref = parseThreadKey(key);
    return Atom.make((get) => {
      const source = get(environmentThreadIndexAtom(ref.environmentId)).get(ref.threadId) ?? null;
      return source === null
        ? null
        : scopedThread(
            ref.environmentId,
            source,
            get(pendingSubagentRequestsAtom(ref.environmentId)),
          );
    }).pipe(Atom.withLabel(`environment-thread-shell:${key}`));
  });

  // Keeps the previous shell while only streaming ticks changed. During a run,
  // its timestamps, item counts and latest message are as of the last kept
  // change; anything that needs them current reads threadShellAtom.
  const quietThreadShellAtomFamily = Atom.family((key: string) => {
    let previous: EnvironmentThreadShell | null = null;
    return Atom.make((get) => {
      const next = get(threadShellAtomFamily(key));
      if (previous !== null && next !== null && sameApartFromStreaming(previous, next)) {
        return previous;
      }
      previous = next;
      return next;
    }).pipe(Atom.withLabel(`environment-quiet-thread-shell:${key}`));
  });

  const hasChildInputsAtom = Atom.family((environmentId: EnvironmentId) =>
    Atom.make((get) =>
      get(environmentThreadsAtom(environmentId)).some((thread) => subagentRequest(thread) !== null),
    ),
  );

  // The subagent children of every parent, built once per environment and snapshot: each mounted row reads it,
  // where each row used to walk every thread to build its own. Read only while some child asks (hasChildInputsAtom).
  const subagentChildrenByParentAtom = Atom.family((environmentId: EnvironmentId) =>
    Atom.make((get): ReadonlyMap<ThreadId, ReadonlyArray<OrchestrationV2ThreadShell>> => {
      const children = new Map<ThreadId, OrchestrationV2ThreadShell[]>();
      for (const thread of get(environmentThreadsAtom(environmentId))) {
        const parent = thread.lineage.parentThreadId;
        if (parent === null || thread.lineage.relationshipToParent !== "subagent") continue;
        const siblings = children.get(parent);
        if (siblings) siblings.push(thread);
        else children.set(parent, [thread]);
      }
      return children;
    }).pipe(Atom.withLabel(`environment-subagent-children:${environmentId}`)),
  );

  // Child approvals and questions are hidden with their sidebar rows. Read their
  // shell summaries, without subscribing to every child transcript.
  const childThreadInputsAtomFamily = Atom.family((key: string) => {
    const ref = parseThreadKey(key);
    let previous: ReadonlyArray<EnvironmentThreadShell> = [];
    return Atom.make((get) => {
      if (!get(hasChildInputsAtom(ref.environmentId))) {
        if (previous.length !== 0) previous = [];
        return previous;
      }
      const children = get(subagentChildrenByParentAtom(ref.environmentId));
      const subagentRequests = get(pendingSubagentRequestsAtom(ref.environmentId));
      const seen = new Set<ThreadId>([ref.threadId]);
      const pending = [ref.threadId];
      const next: EnvironmentThreadShell[] = [];
      for (const parent of pending) {
        for (const child of children.get(parent) ?? []) {
          if (seen.has(child.id)) continue;
          seen.add(child.id);
          pending.push(child.id);
          if (subagentRequest(child) !== null) {
            next.push(scopedThread(ref.environmentId, child, subagentRequests));
          }
        }
      }
      // Indicators read only ids, titles and the request kind, so other shell
      // updates keep the old array.
      if (
        previous.length === next.length &&
        previous.every(
          (thread, index) =>
            thread.id === next[index]?.id &&
            thread.title === next[index]?.title &&
            thread.hasPendingApprovals === next[index]?.hasPendingApprovals,
        )
      ) {
        return previous;
      }
      previous = next;
      return next;
    }).pipe(Atom.withLabel(`environment-child-thread-inputs:${key}`));
  });

  const threadShellsForProjectRefsAtomFamily = Atom.family((key: string) => {
    const projectRefs = parseProjectRefCollectionKey(key);
    let previous: ReadonlyArray<EnvironmentThreadShell> = [];
    return Atom.make((get) => {
      const next: EnvironmentThreadShell[] = [];
      const seen = new Set<string>();
      for (const projectRef of projectRefs) {
        const refs =
          get(environmentThreadRefsByProjectAtom(projectRef.environmentId)).get(
            projectRef.projectId,
          ) ?? EMPTY_SCOPED_THREAD_REFS;
        if (refs.length === 0) continue;
        const threads = get(environmentThreadIndexAtom(projectRef.environmentId));
        const subagentRequests = get(pendingSubagentRequestsAtom(projectRef.environmentId));
        for (const ref of refs) {
          const key = threadKey(ref);
          if (seen.has(key)) {
            continue;
          }
          seen.add(key);
          const thread = threads.get(ref.threadId);
          if (thread !== undefined) {
            next.push(scopedThread(ref.environmentId, thread, subagentRequests));
          }
        }
      }
      if (arrayElementsEqual(previous, next)) {
        return previous;
      }
      previous = next;
      return previous;
    }).pipe(Atom.withLabel(`environment-thread-shells-for-projects:${key}`));
  });

  let previousThreadRefs: ReadonlyArray<ScopedThreadRef> = [];
  const threadRefsAtom = Atom.make((get) => {
    const refs: ScopedThreadRef[] = [];
    for (const environmentId of enabledEnvironmentIds(get(input.catalogValueAtom))) {
      refs.push(...get(environmentThreadRefsAtom(environmentId)));
    }
    if (threadRefsEqual(previousThreadRefs, refs)) {
      return previousThreadRefs;
    }
    previousThreadRefs = refs;
    return refs;
  }).pipe(Atom.withLabel("environment-thread-refs"));

  let previousThreadEnvironmentIds: ReadonlySet<EnvironmentId> = new Set();
  const threadEnvironmentIdsAtom = Atom.make((get) => {
    const next = new Set(get(threadRefsAtom).map((ref) => ref.environmentId));
    if (
      next.size === previousThreadEnvironmentIds.size &&
      [...next].every((id) => previousThreadEnvironmentIds.has(id))
    )
      return previousThreadEnvironmentIds;
    previousThreadEnvironmentIds = next;
    return next;
  }).pipe(Atom.withLabel("environment-thread-environment-ids"));

  let previousThreadShells: ReadonlyArray<EnvironmentThreadShell> = [];
  const liveSlices = new Map<EnvironmentId, {
    listed: ReadonlyArray<OrchestrationV2ThreadShell>;
    requests: ReadonlyMap<ThreadId, PendingSubagentRequest>;
    shells: ReadonlyArray<EnvironmentThreadShell>;
  }>();
  const threadShellsAtom = Atom.make((get) => {
    const next: EnvironmentThreadShell[] = [];
    const active = new Set<EnvironmentId>();
    for (const environmentId of enabledEnvironmentIds(get(input.catalogValueAtom))) {
      active.add(environmentId);
      const subagentRequests = get(pendingSubagentRequestsAtom(environmentId));
      const listed = get(environmentThreadsAtom(environmentId));
      let slice = liveSlices.get(environmentId);
      if (slice?.listed !== listed || slice.requests !== subagentRequests) {
        const prior = slice;
        let moved: Map<ThreadId, number> | undefined;
        slice = {
          listed,
          requests: subagentRequests,
          shells: listed.map((thread, position) => {
            let oldPosition = position;
            if (prior && prior.listed[position]?.id !== thread.id) {
              moved ??= new Map(prior.listed.map((row, i) => [row.id, i]));
              oldPosition = moved.get(thread.id) ?? -1;
            }
            const previousShell = prior?.shells[oldPosition];
            return prior && previousShell !== undefined && prior.listed[oldPosition] === thread &&
              prior.requests.get(thread.id) === subagentRequests.get(thread.id)
              ? previousShell
              : scopedThread(environmentId, thread, subagentRequests);
          }),
        };
        liveSlices.set(environmentId, slice);
      }
      for (const shell of slice.shells) next.push(shell);
    }
    for (const id of liveSlices.keys()) if (!active.has(id)) liveSlices.delete(id);
    if (arrayElementsEqual(previousThreadShells, next)) {
      return previousThreadShells;
    }
    previousThreadShells = next;
    return previousThreadShells;
  }).pipe(Atom.withLabel("environment-thread-shell-list"));

  // Lists that arrange threads read this, so a running thread's streaming
  // ticks reach only what reads its live shell.
  // GOAT 2 (PERF fleet): the list reads each environment's thread array once instead of one quiet atom per thread.
  // Those atoms all hang off the environment's index, so one snapshot rebuilt every one of them, and each changed
  // row rebuilt and announced the whole list again (6 notifications per snapshot set in the split-view harness; a
  // GOAT 2 phone holds every machine's threads in its home host's one environment). A row whose source row is the
  // same is reused as it is; a changed row keeps its previous shell while only streaming ticks changed, as
  // quietThreadShellAtom does.
  interface QuietRow {
    readonly source: OrchestrationV2ThreadShell;
    readonly request: PendingSubagentRequest | undefined;
    readonly shell: EnvironmentThreadShell;
  }
  let previousQuietThreadShells: ReadonlyArray<EnvironmentThreadShell> = [];
  const quietSlices = new Map<EnvironmentId, {
    listed: ReadonlyArray<OrchestrationV2ThreadShell>;
    unique: boolean;
    requests: ReadonlyMap<ThreadId, PendingSubagentRequest>;
    rows: ReadonlyArray<QuietRow>;
    shells: ReadonlyArray<EnvironmentThreadShell>;
  }>();
  const quietThreadShellsAtom = Atom.make((get) => {
    const next: EnvironmentThreadShell[] = [];
    const active = new Set<EnvironmentId>();
    for (const environmentId of enabledEnvironmentIds(get(input.catalogValueAtom))) {
      active.add(environmentId);
      const subagentRequests = get(pendingSubagentRequestsAtom(environmentId));
      const listedThreads = get(environmentThreadsAtom(environmentId));
      const slice = quietSlices.get(environmentId);
      if (slice?.listed === listedThreads && slice.requests === subagentRequests) {
        for (const shell of slice.shells) next.push(shell);
        continue;
      }
      const samePositions = slice?.unique === true && slice.listed.length === listedThreads.length &&
        listedThreads.every((thread, position) => thread.id === slice.listed[position]?.id);
      // A repeated id resolves to its last row, just as it does in the index. Build any
      // duplicate lookup directly from `listedThreads` instead of reading `environmentThreadIndexAtom`
      // so `quietThreadShellsAtom` never hits a diamond glitch against a stale index atom.
      let lastById: Map<ThreadId, OrchestrationV2ThreadShell> | null = null;
      if (!samePositions && listedThreads.length > 1) {
        const seen = new Set<ThreadId>();
        for (const listed of listedThreads) {
          if (seen.has(listed.id)) {
            lastById = new Map(listedThreads.map((row) => [row.id, row] as const));
            break;
          }
          seen.add(listed.id);
        }
      }
      const rows: QuietRow[] = [];
      const shells: EnvironmentThreadShell[] = [];
      let moved: Map<ThreadId, QuietRow> | undefined;
      for (const [position, listed] of listedThreads.entries()) {
        const thread = lastById?.get(listed.id) ?? listed;
        const request = subagentRequests.get(thread.id);
        let previous = slice?.listed[position]?.id === listed.id ? slice.rows[position] : undefined;
        if (slice && slice.listed[position]?.id !== listed.id) {
          moved ??= new Map(slice.rows.map((row) => [row.source.id, row]));
          previous = moved.get(thread.id);
        }
        let shell: EnvironmentThreadShell;
        if (previous !== undefined && previous.source === thread && previous.request === request) {
          shell = previous.shell;
        } else {
          const live = scopedThread(environmentId, thread, subagentRequests);
          shell =
            previous !== undefined && sameApartFromStreaming(previous.shell, live) ? previous.shell : live;
        }
        rows.push({ source: thread, request, shell });
        shells.push(shell);
        next.push(shell);
      }
      quietSlices.set(environmentId, { listed: listedThreads, unique: lastById === null, requests: subagentRequests, rows, shells });
    }
    for (const id of quietSlices.keys()) if (!active.has(id)) quietSlices.delete(id);
    if (arrayElementsEqual(previousQuietThreadShells, next)) return previousQuietThreadShells;
    previousQuietThreadShells = next;
    return next;
  }).pipe(Atom.withLabel("environment-quiet-thread-shell-list"));

  let previousGoatBotWorkSignals: ReadonlyMap<EnvironmentId, string> = new Map();
  const goatBotWorkSignalsByEnvironmentAtom = Atom.make((get) => {
    const partsByEnv = new Map<EnvironmentId, string[]>();
    const pushPart = (envId: EnvironmentId, part: string) => {
      let list = partsByEnv.get(envId);
      if (list === undefined) {
        list = [];
        partsByEnv.set(envId, list);
      }
      list.push(part);
    };
    for (const thread of get(quietThreadShellsAtom)) {
      let part: string | null = null;
      if (isGoatBotConversationThreadId(thread.id)) {
        part = thread.id + "@" + thread.updatedAt;
      } else if (
        thread.source.launchedBy?.workKind !== undefined ||
        thread.id.startsWith("channel-worker:")
      ) {
        part = thread.id + ":" + (thread.runtime?.status ?? "idle");
      }
      if (part === null) continue;
      // Work the bot launched on another machine changes this environment's rows too.
      pushPart(thread.environmentId, part);
      const launcherEnvId = thread.source.launchedBy?.environmentId;
      if (launcherEnvId != null && launcherEnvId !== thread.environmentId) {
        pushPart(launcherEnvId, part);
      }
    }
    const next = new Map<EnvironmentId, string>();
    for (const [envId, parts] of partsByEnv) {
      next.set(envId, parts.sort().join("|"));
    }
    if (
      next.size === previousGoatBotWorkSignals.size &&
      [...next].every(([envId, value]) => previousGoatBotWorkSignals.get(envId) === value)
    ) {
      return previousGoatBotWorkSignals;
    }
    previousGoatBotWorkSignals = next;
    return next;
  }).pipe(Atom.withLabel("environment-goat-bot-work-signals"));

  const goatBotWorkSignalAtom = Atom.family((environmentId: EnvironmentId) =>
    Atom.make((get) => get(goatBotWorkSignalsByEnvironmentAtom).get(environmentId) ?? "").pipe(
      Atom.withLabel(`environment-goat-bot-work-signal:${environmentId}`),
    ),
  );
  const goatBotEnvironmentIdsAtom = Atom.make((get) => [
    ...enabledEnvironmentIds(get(input.catalogValueAtom)),
  ]).pipe(Atom.withLabel("environment-goat-bot-environment-ids"));
  const governedHomeLinks = (get: Atom.AtomContext, id: EnvironmentId) => {
    if (input.goatBotHomeWork === undefined) return null;
    if (input.goatBotHomeEnvironmentId !== undefined && get(input.goatBotHomeEnvironmentId) !== id)
      return null;
    const work = get(input.goatBotHomeWork(id));
    return homeWorkGoverns(work) ? work.links : null;
  };
  const legacyBotEnvironmentIdsAtom = Atom.make((get) =>
    get(goatBotEnvironmentIdsAtom).filter((id) => governedHomeLinks(get, id) === null),
  );
  const goatBotListedWorkAtom = input.goatBotListedWork?.({
    environmentIdsAtom: legacyBotEnvironmentIdsAtom,
    signal: goatBotWorkSignalAtom,
  });

  // Lists leave GOAT Bot's threads out. Reuse the set while its members stay the same.
  let previousObservationKeys: ReadonlySet<string> = new Set();
  const goatBotObservationThreadKeysAtom = Atom.make((get) => {
    const next = goatBotObservationThreadKeys({
      threads: get(quietThreadShellsAtom),
      homeWork: get(goatBotEnvironmentIdsAtom).flatMap((id) => governedHomeLinks(get, id) ?? []),
      ...(goatBotListedWorkAtom === undefined ? {} : { listedWork: get(goatBotListedWorkAtom) }),
    });
    if (
      next.size === previousObservationKeys.size &&
      [...next].every((key) => previousObservationKeys.has(key))
    )
      return previousObservationKeys;
    previousObservationKeys = next;
    return next;
  }).pipe(Atom.withLabel("environment-goat-bot-observation-thread-keys"));

  let previousNavigationShells: ReadonlyArray<EnvironmentThreadShell> = [];
  const navigationThreadShellsAtom = Atom.make((get) => {
    const next: EnvironmentThreadShell[] = [];
    for (const thread of get(quietThreadShellsAtom)) {
      if (
        thread.archivedAt !== null ||
        thread.lineage.relationshipToParent === "subagent" ||
        isSideChatThread(thread)
      )
        continue;
      next.push(thread);
    }
    if (arrayElementsEqual(previousNavigationShells, next)) return previousNavigationShells;
    previousNavigationShells = next;
    return next;
  }).pipe(Atom.withLabel("environment-navigation-thread-shells"));

  return {
    environmentThreadsAtom,
    environmentThreadIndexAtom,
    environmentThreadRefsAtom,
    environmentThreadRefsByProjectAtom,
    threadRefsAtom,
    threadEnvironmentIdsAtom,
    threadShellsAtom,
    quietThreadShellsAtom,
    navigationThreadShellsAtom,
    goatBotObservationThreadKeysAtom,
    threadShellsForProjectRefsAtom: (refs: ReadonlyArray<ScopedProjectRef>) =>
      threadShellsForProjectRefsAtomFamily(projectRefCollectionKey(refs)),
    threadShellAtom: (ref: ScopedThreadRef) => threadShellAtomFamily(threadKey(ref)),
    quietThreadShellAtom: (ref: ScopedThreadRef) => quietThreadShellAtomFamily(threadKey(ref)),
    childThreadInputsAtom: (ref: ScopedThreadRef) => childThreadInputsAtomFamily(threadKey(ref)),
  };
}
