import { useAtomValue } from "@effect/atom-react";
import { deriveReportedModelSelection } from "@goat2/client-runtime/state/thread-execution";

import { appAtomRegistry } from "./atom-registry";
import type {
  EnvironmentProject,
  EnvironmentThreadShell,
  EnvironmentThreadStructure,
} from "@goat2/client-runtime/state/shell";
import {
  ComposerContextId,
  EnvironmentId,
  ThreadId,
  type ComposerContextRecord,
  type OrchestrationV2ProjectedTurnItem,
  type ProjectId,
  type ScopedProjectRef,
  type ScopedThreadRef,
  type ServerConfig,
} from "@goat2/contracts";
import { decodeRemoteMachineThreadId } from "@goat2/client";
import { scopeThreadRef } from "@goat2/client-runtime/environment";
import { hasThreadLinks, percentDecodedThreadLinkId, relabelThreadLinks } from "@goat2/shared/threadLinks";
import { formatComposerContextHref } from "@goat2/shared/composerContextReferences";
import * as Option from "effect/Option";
import * as Schema from "effect/Schema";
import { AsyncResult, Atom } from "effect/reactivity";
import { useMemo } from "react";

import { threadChipTargets } from "../lib/enrichedLinkPresentation";
import { boundedAtomFamily } from "../lib/boundedAtomFamily";
import { resolveMobileThreadLink } from "../lib/mobileThreadLinks";
import { resolveProjectChipIcon } from "../lib/projectIcon";
import { projectGlyphImageAtom, projectGlyphKey } from "../native/projectChipIconStore";
import { useAppChipIcons } from "./appChipIcons";
import { projectFaviconUrlAtom } from "./assets";
import { environmentProjects } from "./projects";
import { environmentServerConfigsAtom, serverEnvironment } from "./server";
import { useThreadLinkLookup } from "./threadLinkLookup";
import { useFrameAtomValue } from "./use-frame-atom-value";
import { useAtomValueWhileVisible } from "./use-visible-atom-value";
import {
  environmentThreadDetails,
  environmentThreadShells,
  steadyNavigationThreadShellsAtom,
} from "./threads";

const EMPTY_PROJECT_ATOM = Atom.make<EnvironmentProject | null>(null).pipe(
  Atom.withLabel("mobile-project:empty"),
);
const EMPTY_THREAD_SHELL_ATOM = Atom.make<EnvironmentThreadShell | null>(null).pipe(
  Atom.withLabel("mobile-thread-shell:empty"),
);
const EMPTY_SERVER_CONFIG_ATOM = Atom.make<ServerConfig | null>(null).pipe(
  Atom.withLabel("mobile-server-config:empty"),
);
const EMPTY_QUIET_THREAD_ATOM = Atom.make<EnvironmentThreadStructure | null>(null).pipe(
  Atom.withLabel("mobile-quiet-thread:empty"),
);
const EMPTY_ASSISTANT_MESSAGE_TEXT_ATOM = Atom.make<string | null>(null).pipe(
  Atom.withLabel("mobile-assistant-message-text:empty"),
);
const EMPTY_REASONING_TEXT_ATOM = Atom.make<string | null>(null).pipe(
  Atom.withLabel("mobile-reasoning-text:empty"),
);
const EMPTY_THREAD_TITLES: ReadonlyMap<ThreadId, string> = new Map();
const EMPTY_THREAD_TITLES_ATOM = Atom.make(EMPTY_THREAD_TITLES).pipe(
  Atom.withLabel("mobile-thread-titles:empty"),
);
const EMPTY_RAW_THREAD_ID_INDEX: ReadonlyMap<string, ReadonlyArray<ScopedThreadRef>> = new Map();
const EMPTY_RAW_THREAD_ID_INDEX_ATOM = Atom.make(EMPTY_RAW_THREAD_ID_INDEX).pipe(
  Atom.withLabel("mobile-raw-thread-id-index:empty"),
);

function buildRawThreadIdIndex(
  refs: ReadonlyArray<ScopedThreadRef>,
): ReadonlyMap<string, ReadonlyArray<ScopedThreadRef>> {
  if (refs.length === 0) return EMPTY_RAW_THREAD_ID_INDEX;
  const index = new Map<string, Array<ScopedThreadRef>>();
  for (const ref of refs) {
    const rawId = decodeRemoteMachineThreadId(ref.threadId)?.threadId ?? ref.threadId;
    let bucket = index.get(rawId);
    if (bucket === undefined) {
      bucket = [];
      index.set(rawId, bucket);
    }
    bucket.push(ref);
    if (rawId !== ref.threadId) {
      let exactBucket = index.get(ref.threadId);
      if (exactBucket === undefined) {
        exactBucket = [];
        index.set(ref.threadId, exactBucket);
      }
      exactBucket.push(ref);
    }
  }
  return index;
}

function collectCandidateRefs(
  index: ReadonlyMap<string, ReadonlyArray<ScopedThreadRef>>,
  threadId: string,
): ReadonlyArray<ScopedThreadRef> {
  const decoded = percentDecodedThreadLinkId(ThreadId.make(threadId));
  const lookupIds: string[] = [threadId];
  const rawPrimary = decodeRemoteMachineThreadId(threadId)?.threadId;
  if (rawPrimary !== undefined && rawPrimary !== threadId) lookupIds.push(rawPrimary);
  if (decoded !== null && decoded !== threadId) {
    lookupIds.push(decoded);
    const rawDecoded = decodeRemoteMachineThreadId(decoded)?.threadId;
    if (rawDecoded !== undefined && rawDecoded !== decoded) lookupIds.push(rawDecoded);
  }
  let firstBucket: ReadonlyArray<ScopedThreadRef> | undefined;
  let merged: Array<ScopedThreadRef> | null = null;
  let seen: Set<string> | null = null;
  for (const id of lookupIds) {
    const bucket = index.get(id);
    if (bucket === undefined || bucket.length === 0) continue;
    if (firstBucket === undefined) {
      firstBucket = bucket;
      continue;
    }
    if (merged === null) {
      merged = [...firstBucket];
      seen = new Set(firstBucket.map((r) => `${r.environmentId}\0${r.threadId}`));
    }
    for (const ref of bucket) {
      const k = `${ref.environmentId}\0${ref.threadId}`;
      if (!seen!.has(k)) {
        seen!.add(k);
        merged.push(ref);
      }
    }
  }
  return merged ?? firstBucket ?? [];
}

function readEnvironmentThreadRefs(
  get: Atom.AtomContext,
  environmentId: EnvironmentId,
): ReadonlyArray<ScopedThreadRef> {
  if (typeof environmentThreadShells.environmentThreadRefsAtom === "function") {
    return get(environmentThreadShells.environmentThreadRefsAtom(environmentId));
  }
  const refs = get(environmentThreadShells.threadRefsAtom).filter(
    (ref) => ref.environmentId === environmentId,
  );
  if (refs.length > 0) return refs;
  return get(environmentThreadShells.quietThreadShellsAtom)
    .filter((shell) => shell.environmentId === environmentId)
    .map((shell) => scopeThreadRef(shell.environmentId, shell.id));
}

/**
 * Memoized workspace-wide reverse index from raw/exact thread ID to matching held `ScopedThreadRef`s
 * across all environments (preserves cross-environment chip icon resolution in O(1)).
 */
const workspaceRawThreadIdIndexAtom = (() => {
  let previousRefs: ReadonlyArray<ScopedThreadRef> | null = null;
  let previousIndex: ReadonlyMap<string, ReadonlyArray<ScopedThreadRef>> = EMPTY_RAW_THREAD_ID_INDEX;
  return Atom.make((get): ReadonlyMap<string, ReadonlyArray<ScopedThreadRef>> => {
    const refs = get(environmentThreadShells.threadRefsAtom);
    if (refs === previousRefs) return previousIndex;
    previousRefs = refs;
    previousIndex = buildRawThreadIdIndex(refs);
    return previousIndex;
  }).pipe(Atom.withLabel("mobile-workspace-raw-thread-id-index"));
})();

/**
 * Memoized per-environment reverse index from raw (unscoped) thread ID to matching held
 * `ScopedThreadRef`s (both local and relayed remote-encoded refs). Turns per-link and
 * per-`<remote_reports>` O(N) scans across 9,639 threads into O(1) lookups.
 */
export const environmentRawThreadIdIndexAtom = Atom.family((environmentId: EnvironmentId) => {
  let previousRefs: ReadonlyArray<ScopedThreadRef> | null = null;
  let previousIndex: ReadonlyMap<string, ReadonlyArray<ScopedThreadRef>> = EMPTY_RAW_THREAD_ID_INDEX;
  return Atom.make((get): ReadonlyMap<string, ReadonlyArray<ScopedThreadRef>> => {
    const held = readEnvironmentThreadRefs(get, environmentId);
    if (held === previousRefs) return previousIndex;
    previousRefs = held;
    previousIndex = buildRawThreadIdIndex(held);
    return previousIndex;
  }).pipe(Atom.withLabel(`mobile-raw-thread-id-index:${environmentId}`));
});

const EMPTY_CANDIDATE_SHELLS: ReadonlyArray<EnvironmentThreadShell> = Object.freeze([]);
const REMOTE_REPORT_CANDIDATE_CACHE_SIZE = 128;

const remoteReportCandidateShellsAtom = boundedAtomFamily(
  REMOTE_REPORT_CANDIDATE_CACHE_SIZE,
  (key: string) => {
    const [envRaw, threadId] = JSON.parse(key) as readonly [string, string];
    const environmentId = EnvironmentId.make(envRaw);
    let previous: ReadonlyArray<EnvironmentThreadShell> = EMPTY_CANDIDATE_SHELLS;
    return Atom.make((get): ReadonlyArray<EnvironmentThreadShell> => {
      const rawIndex = get(environmentRawThreadIdIndexAtom(environmentId));
      const refs = collectCandidateRefs(rawIndex, threadId);
      if (refs.length === 0) {
        previous = EMPTY_CANDIDATE_SHELLS;
        return previous;
      }
      const next: Array<EnvironmentThreadShell> = [];
      for (const ref of refs) {
        const shell = get(environmentThreadShells.threadShellAtom(ref));
        if (shell !== null) next.push(shell);
      }
      if (
        next.length === previous.length &&
        next.every((shell, idx) => previous[idx] === shell)
      ) {
        return previous;
      }
      previous = next.length === 0 ? EMPTY_CANDIDATE_SHELLS : next;
      return previous;
    }).pipe(Atom.withLabel(`mobile-remote-report-candidates:${key}`));
  },
);

/**
 * Returns only the 0..2 held candidate thread shells matching a `<remote_reports>` threadId in
 * O(1), avoiding per-card subscriptions to all 9,639 workspace shells. Falls back to quiet shells
 * only when a legacy report carries no threadId.
 */
export function useRemoteReportCandidateShells(
  environmentId: EnvironmentId,
  threadId: string | null,
): ReadonlyArray<EnvironmentThreadShell> {
  return useAtomValue(
    threadId === null
      ? environmentThreadShells.quietThreadShellsAtom
      : remoteReportCandidateShellsAtom(JSON.stringify([String(environmentId), threadId])),
  );
}

const threadTitlesAtom = Atom.family((environmentId: EnvironmentId) => {
  let previous = EMPTY_THREAD_TITLES;
  return Atom.make((get) => {
    const shells = get(environmentThreadShells.quietThreadShellsAtom);
    let count = 0;
    let unchanged = true;
    for (const shell of shells) {
      if (shell.environmentId !== environmentId) continue;
      count += 1;
      if (previous.get(shell.id) !== shell.title) unchanged = false;
    }
    if (!unchanged || count !== previous.size) {
      const next = new Map<ThreadId, string>();
      for (const shell of shells) {
        if (shell.environmentId === environmentId) next.set(shell.id, shell.title);
      }
      previous = next;
    }
    return previous;
  }).pipe(Atom.withLabel(`mobile-thread-titles:${environmentId}`));
});

const decodeThreadKey = Schema.decodeUnknownSync(Schema.Tuple([EnvironmentId, ThreadId]));
const decodeThreadChipTargets = Schema.decodeUnknownSync(
  Schema.Array(
    Schema.Struct({
      href: Schema.String,
      environmentId: EnvironmentId,
      threadId: ThreadId,
      link: Schema.Boolean,
    }),
  ),
);

// Chip icon atoms are keyed by message content; bounded so a long session does not keep one per link set forever.
export const THREAD_CHIP_ICONS_CACHE_SIZE = 64;
const PROJECT_CHIP_ICON_CACHE_SIZE = 256;

const threadProjectChipIconAtom = boundedAtomFamily(PROJECT_CHIP_ICON_CACHE_SIZE, (key: string) => {
  const ref = scopeThreadRef(...decodeThreadKey(JSON.parse(key)));
  return Atom.make((get): string | null => {
    const shell = get(environmentThreadShells.threadShellAtom(ref));
    return shell
      ? get(projectChipIconAtom(JSON.stringify([ref.environmentId, shell.projectId])))
      : null;
  }).pipe(Atom.withLabel(`mobile-thread-project-chip-icon:${key}`));
});

const projectChipIconAtom = boundedAtomFamily(PROJECT_CHIP_ICON_CACHE_SIZE, (key: string) => {
  const [environmentId, projectId] = JSON.parse(key) as [EnvironmentId, ProjectId];
  return Atom.make((get): string | null => {
    const project = get(environmentProjects.projectAtom({ environmentId, projectId }));
    const icon = resolveProjectChipIcon(
      project,
      get(serverEnvironment.configValueAtom(environmentId))?.scratchWorkspaceRoot,
      () =>
        project
          ? get(
              projectFaviconUrlAtom({
                environmentId,
                cwd: project.workspaceRoot,
                faviconPath: project.faviconPath,
              }),
            )
          : null,
    );
    if (!icon) return null;
    if (icon.kind === "favicon") return icon.uri;
    return Option.getOrNull(AsyncResult.value(get(projectGlyphImageAtom(projectGlyphKey(icon)))));
  }).pipe(Atom.withLabel(`mobile-project-chip-icon:${key}`));
});

const NO_ICON_ATOM = Atom.make<string | null>(null).pipe(Atom.withLabel("mobile-chip-icon:none"));
const EMPTY_THREAD_CHIP_ICONS: ReadonlyMap<string, string> = new Map();
const EMPTY_THREAD_CHIP_ICONS_ATOM = Atom.make(EMPTY_THREAD_CHIP_ICONS).pipe(
  Atom.withLabel("mobile-thread-chip-icons:empty"),
);

export const threadChipIconsAtom = boundedAtomFamily(THREAD_CHIP_ICONS_CACHE_SIZE, (key: string) => {
  const { targets: encoded, lookedUp } = JSON.parse(key) as {
    targets: unknown;
    lookedUp: Record<string, ProjectId | null>;
  };
  const targets = decodeThreadChipTargets(encoded);
  let previous: ReadonlyMap<string, string> = EMPTY_THREAD_CHIP_ICONS;
  return Atom.make((get) => {
    const icons = new Map<string, string>();
    for (const target of targets) {
      const source = scopeThreadRef(target.environmentId, target.threadId);
      let ref = source;
      if (target.link) {
        const workspaceIndex = get(workspaceRawThreadIdIndexAtom);
        const candidates = collectCandidateRefs(workspaceIndex, target.threadId);
        const resolved = resolveMobileThreadLink({
          environmentId: target.environmentId,
          threadId: target.threadId,
          contextThreadId: null,
          refs: candidates,
        });
        if (resolved.kind === "thread" && resolved.held) ref = resolved.ref;
      }
      const lookedUpProjectId = lookedUp[target.threadId];
      const icon = get(
        lookedUpProjectId === undefined
          ? threadProjectChipIconAtom(JSON.stringify([ref.environmentId, ref.threadId]))
          : lookedUpProjectId === null
            ? NO_ICON_ATOM
            : projectChipIconAtom(JSON.stringify([target.environmentId, lookedUpProjectId])),
      );
      if (icon) icons.set(target.href, icon);
    }
    if (icons.size === previous.size) {
      let unchanged = true;
      for (const [href, uri] of icons) {
        if (previous.get(href) !== uri) {
          unchanged = false;
          break;
        }
      }
      if (unchanged) return previous;
    }
    previous = icons.size === 0 ? EMPTY_THREAD_CHIP_ICONS : icons;
    return previous;
  }).pipe(Atom.withLabel(`mobile-thread-chip-icons:${key}`));
});

export function waitForProject(
  ref: ScopedProjectRef,
  timeoutMs = 10_000,
): Promise<EnvironmentProject | null> {
  const atom = environmentProjects.projectAtom(ref);
  const current = appAtomRegistry.get(atom);
  if (current !== null) return Promise.resolve(current);
  return new Promise((resolve) => {
    let unsubscribe: (() => void) | null = null;
    const timeout = setTimeout(() => {
      unsubscribe?.();
      resolve(null);
    }, timeoutMs);
    const finish = (project: EnvironmentProject | null) => {
      if (project === null) return;
      clearTimeout(timeout);
      unsubscribe?.();
      resolve(project);
    };
    unsubscribe = appAtomRegistry.subscribe(atom, finish);
    finish(appAtomRegistry.get(atom));
  });
}

export function useProjects(visible = true): ReadonlyArray<EnvironmentProject> {
  return useAtomValueWhileVisible(environmentProjects.projectsAtom, visible);
}

export function useThreadShells(): ReadonlyArray<EnvironmentThreadShell> {
  return useAtomValue(environmentThreadShells.threadShellsAtom);
}

const EMPTY_QUIET_THREAD_SHELLS_ATOM = Atom.make<ReadonlyArray<EnvironmentThreadShell>>(
  Object.freeze([]),
).pipe(Atom.withLabel("mobile-quiet-thread-shells:empty"));

/** Thread shells that hold identity across streaming timestamps, counts, and latest message ticks. */
export function useQuietThreadShells(enabled = true): ReadonlyArray<EnvironmentThreadShell> {
  return useFrameAtomValue(
    enabled ? environmentThreadShells.quietThreadShellsAtom : EMPTY_QUIET_THREAD_SHELLS_ATOM,
  );
}

/** One assistant row's live text, or null when the thread does not hold that row. */
export function useAssistantMessageText(
  ref: ScopedThreadRef | null,
  row: OrchestrationV2ProjectedTurnItem | undefined,
): string | null {
  return useFrameAtomValue(
    ref === null || row === undefined
      ? EMPTY_ASSISTANT_MESSAGE_TEXT_ATOM
      : environmentThreadDetails.assistantMessageTextAtom(ref, row.sourceThreadId, row.item.id),
  );
}

/** One reasoning row's live text, or null when the thread does not hold that row. */
export function useReasoningText(
  ref: ScopedThreadRef | null,
  row: OrchestrationV2ProjectedTurnItem | undefined,
): string | null {
  return useFrameAtomValue(
    ref === null || row === undefined
      ? EMPTY_REASONING_TEXT_ATOM
      : environmentThreadDetails.reasoningTextAtom(ref, row.sourceThreadId, row.item.id),
  );
}

/** The threads lists arrange; rows wait while their environment synchronizes. */
export function useNavigationThreadShells(): ReadonlyArray<EnvironmentThreadShell> {
  return useAtomValue(steadyNavigationThreadShellsAtom);
}

export function useProject(ref: ScopedProjectRef | null): EnvironmentProject | null {
  return useAtomValue(ref === null ? EMPTY_PROJECT_ATOM : environmentProjects.projectAtom(ref));
}

/** A Bot row displays activity during a run and the final excerpt after it settles. */
export function useBotRowShell(ref: ScopedThreadRef | null, visible: boolean) {
  return useAtomValueWhileVisible(
    ref === null ? EMPTY_THREAD_SHELL_ATOM : environmentThreadShells.quietThreadShellAtom(ref),
    visible,
  );
}

export function useThreadShell(
  ref: ScopedThreadRef | null,
  visible = true,
): EnvironmentThreadShell | null {
  return useAtomValueWhileVisible(
    ref === null ? EMPTY_THREAD_SHELL_ATOM : environmentThreadShells.threadShellAtom(ref),
    visible,
  );
}

/** Streaming timestamps, item counts, and the latest message can be stale during a run. */
export function useQuietThreadShell(ref: ScopedThreadRef | null): EnvironmentThreadShell | null {
  return useFrameAtomValue(
    ref === null ? EMPTY_THREAD_SHELL_ATOM : environmentThreadShells.quietThreadShellAtom(ref),
  );
}

export function useChildThreadInputs(ref: ScopedThreadRef) {
  return useAtomValue(environmentThreadShells.childThreadInputsAtom(ref));
}

export function useLiveThreadLinkLabels(
  markdown: string,
  environmentId: EnvironmentId,
  options?: { readonly disabled?: boolean },
): string {
  const linked = hasThreadLinks(markdown);
  const titles = useAtomValue(
    linked ? threadTitlesAtom(environmentId) : EMPTY_THREAD_TITLES_ATOM,
  );
  const rawIndex = useAtomValue(
    linked ? environmentRawThreadIdIndexAtom(environmentId) : EMPTY_RAW_THREAD_ID_INDEX_ATOM,
  );
  const lookedUp = useThreadLinkLookup(environmentId, markdown, options).titles;
  return useMemo(() => {
    if (!linked || (titles.size === 0 && Object.keys(lookedUp).length === 0)) return markdown;
    // A thread another machine relays is held under its machine-scoped id, which the link's own id never equals.
    const relayedTitle = (threadId: ThreadId) => {
      const candidates = collectCandidateRefs(rawIndex, threadId);
      if (candidates.length === 0) return undefined;
      const resolved = resolveMobileThreadLink({
        environmentId,
        threadId,
        contextThreadId: null,
        refs: candidates,
      });
      return resolved.kind === "thread" && resolved.held ? titles.get(resolved.ref.threadId) : undefined;
    };
    return relabelThreadLinks(
      markdown,
      (threadId) => titles.get(threadId) ?? relayedTitle(threadId) ?? lookedUp[threadId],
    );
  }, [linked, markdown, titles, rawIndex, lookedUp, environmentId]);
}

/** The icon each chip in a message shows by its link: a thread's project, or an app's own. */
export function useContextChipIcons(
  environmentId: EnvironmentId,
  markdown: string,
  records?: ReadonlyArray<ComposerContextRecord>,
  options?: { readonly disabled?: boolean },
): ReadonlyMap<string, string> {
  const targets = threadChipTargets(environmentId, markdown, records);
  const lookedUp = useThreadLinkLookup(environmentId, markdown, options).projectIds;
  const threadIcons = useAtomValue(
    targets.length === 0 || options?.disabled
      ? EMPTY_THREAD_CHIP_ICONS_ATOM
      : threadChipIconsAtom(JSON.stringify({ targets, lookedUp })),
  );
  const appIcons = useAppChipIcons(environmentId, markdown);
  return useMemo(() => {
    if (appIcons.size === 0) return threadIcons;
    const icons = new Map(threadIcons);
    for (const [contextId, file] of appIcons)
      icons.set(formatComposerContextHref("capability", ComposerContextId.make(contextId)), file);
    return icons;
  }, [threadIcons, appIcons]);
}

export function useEnvironmentServerConfig(
  environmentId: EnvironmentId | null,
): ServerConfig | null {
  return useAtomValue(
    environmentId === null
      ? EMPTY_SERVER_CONFIG_ATOM
      : serverEnvironment.configValueAtom(environmentId),
  );
}

export function useServerConfigs(): ReadonlyMap<EnvironmentId, ServerConfig> {
  return useAtomValue(environmentServerConfigsAtom);
}

const selectReportedModelSelection = (thread: EnvironmentThreadStructure | null) =>
  thread === null ? null : deriveReportedModelSelection(thread.projection);

export function useThreadReportedModelSelection(ref: ScopedThreadRef | null) {
  return useAtomValue(
    ref === null ? EMPTY_QUIET_THREAD_ATOM : environmentThreadDetails.quietThreadAtom(ref),
    selectReportedModelSelection,
  );
}

export function readThreadContextUsage(ref: ScopedThreadRef | null) {
  if (ref === null) return null;
  const detail = appAtomRegistry.get(environmentThreadDetails.threadAtom(ref));
  const providerThreads = detail?.projection.providerThreads ?? [];
  for (let index = providerThreads.length - 1; index >= 0; index -= 1) {
    const candidate = providerThreads[index]?.contextUsage ?? null;
    if (candidate !== null) return candidate;
  }
  return null;
}
