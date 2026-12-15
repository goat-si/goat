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
import { scopeThreadRef } from "@goat2/client-runtime/environment";
import { hasThreadLinks, relabelThreadLinks } from "@goat2/shared/threadLinks";
import { formatComposerContextHref } from "@goat2/shared/composerContextReferences";
import * as Option from "effect/Option";
import * as Schema from "effect/Schema";
import { AsyncResult, Atom } from "effect/reactivity";
import { useMemo } from "react";

import { threadChipTargets } from "../lib/enrichedLinkPresentation";
import { boundedAtomFamily } from "../lib/boundedAtomFamily";
import { resolveMobileThreadLink } from "../lib/mobileThreadLinks";
import { resolveProjectChipIcon } from "../lib/projectIcon";
import { projectGlyphImageAtom, projectGlyphKey } from "../native/ProjectChipIconImages";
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
  return Atom.make((get) => {
    const icons = new Map<string, string>();
    for (const target of targets) {
      const source = scopeThreadRef(target.environmentId, target.threadId);
      const resolved = target.link
        ? resolveMobileThreadLink({
            environmentId: target.environmentId,
            threadId: target.threadId,
            contextThreadId: null,
            refs: get(environmentThreadShells.threadRefsAtom),
          })
        : null;
      const ref = resolved?.kind === "thread" && resolved.held ? resolved.ref : source;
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
    return icons;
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

export function useLiveThreadLinkLabels(markdown: string, environmentId: EnvironmentId): string {
  const titles = useAtomValue(
    hasThreadLinks(markdown) ? threadTitlesAtom(environmentId) : EMPTY_THREAD_TITLES_ATOM,
  );
  const lookedUp = useThreadLinkLookup(environmentId, markdown).titles;
  return useMemo(() => {
    if (titles.size === 0 && Object.keys(lookedUp).length === 0) return markdown;
    // A thread another machine relays is held under its machine-scoped id, which the link's own id never equals.
    let refs: ReadonlyArray<ScopedThreadRef> | null = null;
    const relayedTitle = (threadId: ThreadId) => {
      if (refs === null) refs = Array.from(titles.keys(), (id) => scopeThreadRef(environmentId, id));
      const resolved = resolveMobileThreadLink({ environmentId, threadId, contextThreadId: null, refs });
      return resolved.kind === "thread" && resolved.held ? titles.get(resolved.ref.threadId) : undefined;
    };
    return relabelThreadLinks(
      markdown,
      (threadId) => titles.get(threadId) ?? relayedTitle(threadId) ?? lookedUp[threadId],
    );
  }, [markdown, titles, lookedUp, environmentId]);
}

/** The icon each chip in a message shows by its link: a thread's project, or an app's own. */
export function useContextChipIcons(
  environmentId: EnvironmentId,
  markdown: string,
  records?: ReadonlyArray<ComposerContextRecord>,
): ReadonlyMap<string, string> {
  const targets = threadChipTargets(environmentId, markdown, records);
  const lookedUp = useThreadLinkLookup(environmentId, markdown).projectIds;
  const threadIcons = useAtomValue(
    targets.length === 0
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
