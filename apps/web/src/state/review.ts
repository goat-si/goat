// Seam (lane P3-D): replaces v1 apps/web/src/state/review.ts @916b5ccc1b2 (reviewEnvironment from
// packages/client-runtime/src/state/review.ts:39-166). The Changes tab's lists and patches come from the GOAT 2
// host's vcs_diff / vcs_patch frames (crates/goat2-host/src/checkpoint): a list is one review source with
// patchesDeferred (v1's metadataOnly preview, list first), and each file's patch is read when it is shown or opened
// (v1 diffFilePatch, read through the lifted useReviewFilePatches). Listed in docs/PROVENANCE.md (v1 bridge table).
import type {
  ReviewDiffFileContentsResult,
  ReviewDiffPreviewInput,
  ReviewDiffPreviewResult,
  ReviewDiffPreviewSource,
} from "@goat2/contracts";
import type { AtomCommand, AtomCommandResult } from "~/lib/atomCommands.ts";
import * as Cause from "effect/Cause";
import * as DateTime from "effect/DateTime";
import { AsyncResult, Atom } from "effect/reactivity";
import { useState, useSyncExternalStore } from "react";
import { create } from "zustand";
import { createJSONStorage, persist } from "zustand/middleware";
import type { HostClient } from "../host/client.ts";
import type { VcsListRefsResult } from "@goat2/contracts-rs";
import type { DiffList, DiffScope } from "../host/wire.ts";
import type { Goat2GitDiffFileContentsInput } from "../lib/diffFileContents.ts";
import { trimOldest } from "../lib/boundedMap.ts";
import { useTimelineThreadId } from "../timeline/threadContext.ts";
import { webT } from "../i18n/index.ts";

/** What GOAT 2 adds to a v1 preview input: which thread and which Changes scope (PRD part3/diff.md section 3). */
export interface Goat2ReviewScope {
  readonly threadId: string;
  readonly scope: DiffScope;
  /** The turn to show (scope "turn"); absent = the thread's latest turn. */
  readonly runId?: string;
  /** The selected commit (scope "commit"). */
  readonly commitSha?: string;
  /** The base to compare with (scope "branch"); absent = the host picks it as v1 does. */
  readonly baseRef?: string;
}
export type Goat2ReviewPreviewInput = ReviewDiffPreviewInput & { readonly goat2: Goat2ReviewScope };

type Target<I> = { readonly environmentId: string; readonly input: I };
type PatchInput = {
  request: ReviewDiffPreviewInput & { file: NonNullable<ReviewDiffPreviewInput["file"]> };
  cacheKey: string;
  preview?: ReviewDiffPreviewInput;
};

let host: HostClient | null = null;
const hostListeners = new Set<() => void>();
let hostGeneration = 0;
/** Reads that failed (no connection, or it dropped before the answer): retried when the connection opens again. */
const failedReads = new Set<() => void>();

/** Runs each time the installed host's connection opens again: every failed list or patch read is read again
 * (v1's environment queries re-ran on reconnect; review r1 P2). */
export function retryFailedReviewReads() {
  const reruns = [...failedReads];
  failedReads.clear();
  for (const rerun of reruns) rerun();
}

/** The Changes tab installs the app's host client while it is shown (as the terminal seam does). While installed, a
 * connection that opens again retries the reads that failed while it was down, after the client's notification. */
export function installReviewHost(client: HostClient) {
  host = client;
  hostGeneration += 1;
  for (const cb of hostListeners) cb();
  let wasOpen = client.getSnapshot().connection === "open";
  const subscribeConn = typeof client.subscribeConnection === "function" ? client.subscribeConnection : client.subscribe;
  const stopWatching = subscribeConn(() => {
    const open = client.getSnapshot().connection === "open";
    // Retried only while this client is still the installed host (an uninstall before the microtask runs skips it).
    if (open && !wasOpen) queueMicrotask(() => { if (host === client) retryFailedReviewReads(); });
    wasOpen = open;
  });
  return () => {
    stopWatching();
    if (host === client) host = null;
  };
}

/** One key order for a GOAT 2 list read (v1 gitDiffPreviewInput: the cache keys on the serialized input). */
export function goat2DiffPreviewInput(input: {
  readonly cwd: string;
  readonly threadId: string;
  readonly scope: DiffScope;
  readonly runId?: string | undefined;
  readonly commitSha?: string | undefined;
  readonly baseRef?: string | null | undefined;
  readonly ignoreWhitespace: boolean;
}): Goat2ReviewPreviewInput {
  return {
    cwd: input.cwd,
    scope: "working-tree",
    ignoreWhitespace: input.ignoreWhitespace,
    metadataOnly: true,
    goat2: {
      threadId: input.threadId,
      scope: input.scope,
      ...(input.runId ? { runId: input.runId } : {}),
      ...(input.scope === "commit" && input.commitSha ? { commitSha: input.commitSha } : {}),
      ...(input.scope === "branch" && input.baseRef ? { baseRef: input.baseRef } : {}),
    },
  };
}

// The host's last answer per list input (its state, turns and commit range), for the tab's own states.
const lists = new Map<string, DiffList>();
const listListeners = new Set<() => void>();
const listKey = (input: ReviewDiffPreviewInput) => JSON.stringify(input);
/** Lists kept after nothing shows them, so going back to a recent one is instant; each names every changed file. */
export const MAX_KEPT_DIFF_LISTS = 32;
const listReaders = new Map<string, number>();

function listenToList(key: string | null, listener: () => void): () => void {
  listListeners.add(listener);
  if (key !== null) listReaders.set(key, (listReaders.get(key) ?? 0) + 1);
  return () => {
    listListeners.delete(listener);
    if (key === null) return;
    const left = (listReaders.get(key) ?? 1) - 1;
    if (left > 0) listReaders.set(key, left);
    else listReaders.delete(key);
  };
}

function keepList(key: string, list: DiffList): void {
  lists.delete(key);
  lists.set(key, list);
  trimOldest(lists, { max: MAX_KEPT_DIFF_LISTS, inUse: (held) => listReaders.has(held) });
  for (const cb of [...listListeners]) cb();
}

export function useGoat2DiffList(input: ReviewDiffPreviewInput | undefined): DiffList | null {
  return useSyncExternalStore(
    (cb) => listenToList(input ? listKey(input) : null, cb),
    () => (input ? (lists.get(listKey(input)) ?? null) : null),
  );
}

const rangeScope = (scope: DiffScope) => scope === "branch" || scope === "pr";

function source(list: DiffList): ReviewDiffPreviewSource {
  return {
    id: list.turn === undefined ? list.scope : list.scope + ":" + list.turn,
    // The branch and pr scopes name their base and head as v1's branch-range source does (the header's comparison).
    kind: rangeScope(list.scope) ? "branch-range" : list.scope === "staged" ? "staged" : list.scope === "unstaged" ? "unstaged" : "working-tree",
    title: list.scope,
    baseRef: rangeScope(list.scope) ? (list.baseRef ?? null) : null,
    headRef: rangeScope(list.scope) ? (list.headRef ?? null) : null,
    diff: "",
    diffHash: (list.from ?? "") + ".." + (list.to ?? ""),
    truncated: false,
    patchesDeferred: true,
    files: list.files.map((file) => ({
      path: file.path,
      previousPath: file.previousPath,
      ...(file.changeType ? { changeType: file.changeType } : {}),
      additions: file.additions,
      deletions: file.deletions,
    })),
  } as ReviewDiffPreviewSource;
}

function failure<A>(error: unknown): AsyncResult.AsyncResult<A, Error> {
  return AsyncResult.failure(Cause.fail(error instanceof Error ? error : new Error(String(error))));
}

/** v1 createEnvironmentRpcQueryAtomFamily: one host read per target, refreshable, keeping the last value while it waits.
 * 'refreshOn' is v1's refreshTrigger (client-runtime review.ts, previewRevision): it calls 'rerun' when the read is stale. */
function query<I, A>(
  label: string,
  read: (input: I) => Promise<A>,
  refreshOn?: (input: I, rerun: () => void) => () => void,
) {
  const family = Atom.family((key: string) =>
    Atom.make((get): AsyncResult.AsyncResult<A, Error> => {
      const target = JSON.parse(key) as Target<I>;
      let live = true;
      get.addFinalizer(() => {
        live = false;
      });
      const retry = () => {
        if (!live) return;
        get.setSelf(AsyncResult.waitingFrom(get.self<AsyncResult.AsyncResult<A, Error>>()));
        run();
      };
      get.addFinalizer(() => failedReads.delete(retry));
      const run = () => {
        void read(target.input).then(
          (value) => live && get.setSelf(AsyncResult.success(value)),
          (error) => {
            if (!live) return;
            failedReads.add(retry);
            get.setSelf(failure<A>(error));
          },
        );
      };
      if (refreshOn) {
        const stop = refreshOn(target.input, () => {
          if (!live) return;
          get.setSelf(AsyncResult.waitingFrom(get.self<AsyncResult.AsyncResult<A, Error>>()));
          run();
        });
        get.addFinalizer(stop);
      }
      if (host) run();
      else {
        const once = () => {
          hostListeners.delete(once);
          if (live) run();
        };
        hostListeners.add(once);
        get.addFinalizer(() => hostListeners.delete(once));
      }
      return AsyncResult.waitingFrom(get.self<AsyncResult.AsyncResult<A, Error>>());
    }).pipe(Atom.withLabel(label)),
  );
  return (target: Target<I>) => family(JSON.stringify(target));
}

async function readPreview(input: Goat2ReviewPreviewInput): Promise<ReviewDiffPreviewResult> {
  const client = host;
  if (!client) throw new Error(webT("context.offline"));
  const list = await client.vcsDiff({
    threadId: input.goat2.threadId,
    scope: input.goat2.scope,
    ...(input.goat2.runId ? { runId: input.goat2.runId } : {}),
    ...(input.goat2.commitSha ? { commitSha: input.goat2.commitSha } : {}),
    ...(input.goat2.baseRef ? { baseRef: input.goat2.baseRef } : {}),
    ignoreWhitespace: input.ignoreWhitespace ?? true,
  });
  keepList(listKey(input), list);
  return {
    cwd: input.cwd,
    generatedAt: DateTime.nowUnsafe(),
    sources: list.state === "ready" ? [source(list)] : [],
  } as ReviewDiffPreviewResult;
}

async function readPatch(input: PatchInput): Promise<ReviewDiffPreviewSource> {
  const client = host;
  if (!client) throw new Error(webT("context.offline"));
  const list = input.preview ? lists.get(listKey(input.preview)) : undefined;
  const threadId = (input.preview as Goat2ReviewPreviewInput | undefined)?.goat2.threadId;
  if (!list?.from || !list.to || !threadId) throw new Error(webT("appError.diffGone"));
  const file = input.request.file;
  const stat = list.files.find((candidate) => candidate.path === file.path);
  const paths = file.previousPath ? [file.previousPath, file.path] : [file.path];
  const patch = await client.vcsPatch({
    threadId,
    from: list.from,
    to: list.to,
    paths,
    ignoreWhitespace: input.request.ignoreWhitespace ?? true,
  });
  return {
    ...source({ ...list, files: stat ? [stat] : [] }),
    diff: patch.patch,
    truncated: patch.truncated,
    patchesDeferred: false,
  } as ReviewDiffPreviewSource;
}

/** A loaded patch reads again when its list moves to another commit range or its file stat changes
 * (a refreshed This turn, Thread or Uncommitted list): v1 refreshes loaded patches on a new preview revision (review r1 P1). */
function refreshPatchOnNewRange(input: PatchInput, rerun: () => void) {
  if (!input.preview) return () => {};
  const key = listKey(input.preview);
  const filePath = input.request.file.path;
  const signatureOf = () => {
    const list = lists.get(key);
    if (!list) return null;
    const stat = list.files.find((candidate) => candidate.path === filePath);
    const statSig = stat ? `:${stat.changeType ?? ""}:${stat.additions}:${stat.deletions}` : ":missing";
    return (list.from ?? "") + ".." + (list.to ?? "") + statSig;
  };
  let signature = signatureOf();
  const onList = () => {
    const next = signatureOf();
    if (next === signature) return;
    signature = next;
    rerun();
  };
  return listenToList(key, onList);
}

async function readDiffFileContents(
  input: Goat2GitDiffFileContentsInput,
): Promise<ReviewDiffFileContentsResult> {
  const client = host;
  if (!client) throw new Error(webT("context.offline"));
  if (!input.goat2) throw new Error(webT("appError.diffContentsUnavailable"));
  const contents = await client.vcsDiffFileContents({
    threadId: input.goat2.threadId,
    from: input.goat2.from,
    to: input.goat2.to,
    oldPath: input.oldPath,
    newPath: input.newPath,
    changeType: input.changeType,
  });
  return {
    oldContents: contents.oldContents,
    newContents: contents.newContents,
  };
}

export const reviewEnvironment = {
  diffPreview: query<Goat2ReviewPreviewInput, ReviewDiffPreviewResult>("goat2:review:diff-preview", readPreview) as unknown as (
    target: Target<ReviewDiffPreviewInput>,
  ) => Atom.Atom<AsyncResult.AsyncResult<ReviewDiffPreviewResult, Error>>,
  diffFilePatch: query<PatchInput, ReviewDiffPreviewSource>("goat2:review:diff-file-patch", readPatch, refreshPatchOnNewRange) as (
    target: Target<PatchInput>,
  ) => Atom.Atom<AsyncResult.AsyncResult<ReviewDiffPreviewSource, Error>>,
  diffFileContents: {
    label: "goat2:review:diff-file-contents",
    run: async (
      _registry,
      target: Target<Goat2GitDiffFileContentsInput>,
    ): Promise<AtomCommandResult<ReviewDiffFileContentsResult, Error>> => {
      try {
        return AsyncResult.success(await readDiffFileContents(target.input));
      } catch (error) {
        return AsyncResult.failure(
          Cause.fail(error instanceof Error ? error : new Error(String(error))),
        );
      }
    },
  } satisfies AtomCommand<Target<Goat2GitDiffFileContentsInput>, ReviewDiffFileContentsResult, Error>,
};

// GOAT 2: the Changes tab's Thread scope (PRD part3/diff.md section 3 and decision 2: first turn to now, new in GOAT 2).
// v1's selection store (diffPanelStore.ts, lifted verbatim) has no such kind, so the choice lives here, per thread on
// this device, and wins over the v1 selection while set.

interface ChangesScopeState {
  readonly threadScope: Record<string, true>;
  setThreadScope: (threadKey: string, on: boolean) => void;
}

export const useChangesScopeStore = create<ChangesScopeState>()(
  persist(
    (set) => ({
      threadScope: {},
      setThreadScope: (threadKey, on) =>
        set((state) => {
          if (on === (state.threadScope[threadKey] === true)) return state;
          const { [threadKey]: _gone, ...rest } = state.threadScope;
          return { threadScope: on ? { ...rest, [threadKey]: true } : rest };
        }),
    }),
    { name: "goat2:changes-scope:v1", storage: createJSONStorage(() => localStorage) },
  ),
);

interface BranchRefsInput { readonly cwd: string; readonly refKind: "local" | "remote"; readonly query: string; readonly threadId?: string | null }

/** One read of a folder's branches from the installed host, made when something shows it. */
function branchRefsSource(key: string | null, hostEpoch: number, input: BranchRefsInput | null, threadId: string | undefined, last: VcsListRefsResult | null) {
  let data = last;
  return {
    key,
    hostEpoch,
    read: () => data,
    subscribe: (changed: () => void) => {
      let live = true;
      const answer = (next: VcsListRefsResult | null) => {
        if (!live || next === data) return;
        data = next;
        changed();
      };
      if (!input || !host) {
        answer(null);
        return () => {};
      }
      void host
        .listRefs({
          cwd: input.cwd,
          includeMatchingRemoteRefs: true,
          refKind: input.refKind,
          ...(input.query.trim().length > 0 ? { query: input.query.trim() } : {}),
          ...(threadId ? { threadId } : {}),
          limit: 100,
        })
        .then((result) => answer(result.ok ? result.value : null), () => answer(null));
      return () => {
        live = false;
      };
    },
  };
}

/** v1 vcsEnvironment.listRefs for the branch base picker (DiffPanel.tsx): the folder's local or remote branches
 * through the host's list_refs (lane R-REF), read again when the folder, kind or query changes. */
export function useGoat2BranchRefs(
  input: BranchRefsInput | null,
): { readonly data: VcsListRefsResult | null } {
  const contextThreadId = useTimelineThreadId();
  const effectiveThreadId = input?.threadId ?? contextThreadId ?? undefined;
  const key = input ? JSON.stringify({ ...input, threadId: effectiveThreadId ?? null }) : null;
  // A host installed after the panel mounted reads the refs then (the list atoms wait for it the same way; review r1).
  const hostEpoch = useSyncExternalStore(
    (onHost) => {
      hostListeners.add(onHost);
      return () => {
        hostListeners.delete(onHost);
      };
    },
    () => hostGeneration,
    () => hostGeneration,
  );
  const [kept, setKept] = useState(() => branchRefsSource(key, hostEpoch, input, effectiveThreadId, null));
  let source = kept;
  if (source.key !== key || source.hostEpoch !== hostEpoch) {
    // The last answer stays until the next one is in.
    source = branchRefsSource(key, hostEpoch, input, effectiveThreadId, kept.read());
    setKept(source);
  }
  return { data: useSyncExternalStore(source.subscribe, source.read, source.read) };
}
