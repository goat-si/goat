// Lazy-loaded standalone File, Diff, and Terminal surface views for /popout/thread/<id>?surface=...
// Keeps all heavy surface viewers (FilePreviewPanel, V1ChangesSurface, TerminalViewport) strictly inside
// the popout async chunk, and uses zero useEffect/useLayoutEffect hooks (React 19 ref cleanup callbacks +
// synchronous idempotent adapters matching V1FilesSurface).
import { isMacPlatform } from "@goat2/client/runtime/shared/keybindings";
import { scopeThreadRef, scopedThreadKey } from "@goat2/client/scoped-refs";
import { type RunId, ThreadId } from "@goat2/contracts";
import { lazy, Suspense, useId, useRef, useState } from "react";
import { V1Boundary } from "../V1Boundary.tsx";
import { ChatMarkdownVisualScopeContext } from "../components/chat/chatMarkdownVisualScope.ts";
import { ThreadComposerHandleProvider } from "../composerHandleContext.ts";
import { useDiffPanelStore } from "../diffPanelStore.ts";
import { isImeComposingEvent } from "../ui-state/ime.ts";
import { GOAT2_ENVIRONMENT_ID } from "../environment.ts";
import { registerFilesThread, setGoat2FilesClient, useWorkspaceMutationRevision } from "../files/hostFiles.ts";
import { useClient, useHostSelector, useMachineInterest } from "../host/HostProvider.tsx";
import type { HostClient } from "../host/client.ts";
import { effectiveWritableThreadCwd } from "../host/threadCwd.ts";
import { keyMachine, threadKey } from "../host/threadIdentity.ts";
import { useHostProjects } from "../host/useHostProjects.ts";
import type { ThreadCard } from "../host/wire.ts";
import { useWebT } from "../i18n/index.ts";
import { useResolvedKeybindings } from "../keybindingsStore.ts";
import { AppAtomRegistryProvider } from "../rpc/atomRegistry.ts";
import { useChangesScopeStore } from "../state/review.ts";
import { useDesktopAvailableEditors } from "../state/shell.ts";
import { installTerminalHost, setTerminalsVisible } from "../state/terminal.ts";
import { terminalLabelsOf, useThreadTerminals } from "../state/threadTerminals.ts";
import { threadProjectLabel } from "../threads/threadProject.ts";
import { usePendingProjectCard } from "../threads/usePendingProjectCard.ts";
import { installTimelineHost, installTimelineThreadScope } from "../timeline/hostItems.ts";
import { TimelineThreadContext } from "../timeline/threadContext.ts";
import {
  PopoutWindowFrame,
  ReturnToMainButton,
  SurfacePopoutBreadcrumb,
  SurfacePopoutState,
  SurfacePopoutStatusPill,
} from "./SurfacePopoutChrome.tsx";
import { PopoutSurfaceContext, returnPopoutToMain } from "./surfacePopout.ts";
import type { DesktopSurfacePopoutRef, PopoutDiffScope } from "./threadPopoutLocation.ts";

const FilePreviewPanel = lazy(() => import("../components/files/FilePreviewPanel"));
const V1ChangesSurface = lazy(() =>
  import("../changes/V1ChangesSurface.tsx").then((m) => ({ default: m.V1ChangesSurface })),
);
const TerminalViewport = lazy(() =>
  import("../components/ThreadTerminalDrawer.tsx").then((m) => ({ default: m.TerminalViewport })),
);

function basenameOf(path: string): string {
  const normalized = path.replaceAll("\\", "/").replace(/\/+$/u, "");
  const slash = normalized.lastIndexOf("/");
  return slash >= 0 ? normalized.slice(slash + 1) : normalized;
}

function surfaceKindLabelKey(surface: DesktopSurfacePopoutRef["surface"]) {
  if (surface === "file") return "popout.surface.kind.file" as const;
  if (surface === "diff") return "popout.surface.kind.diff" as const;
  return "popout.surface.kind.terminal" as const;
}

function buildContextLabel(project: string | null, threadTitle: string | null): string | null {
  if (project && threadTitle && project !== threadTitle) return `${project} / ${threadTitle}`;
  return project ?? threadTitle ?? null;
}

export interface PopoutCloseKeyEventLike {
  readonly key: string;
  readonly code?: string;
  readonly metaKey: boolean;
  readonly ctrlKey: boolean;
  readonly altKey: boolean;
  readonly shiftKey: boolean;
  readonly repeat?: boolean;
  readonly isComposing?: boolean;
  readonly keyCode?: number;
}

/** Whether a keydown should close a standalone popout window: Cmd+W on macOS (all surfaces) or Ctrl+W off macOS
 * (preserving Ctrl+W for readline backward-kill-word inside non-macOS terminal popouts). */
export function isPopoutCloseShortcut(
  event: PopoutCloseKeyEventLike,
  options?: { readonly platform?: string | undefined; readonly surface?: "file" | "diff" | "terminal" | undefined },
): boolean {
  if (event.repeat || event.altKey || event.shiftKey) return false;
  if (isImeComposingEvent(event) || event.key === "Process") return false;
  const lower = event.key.toLowerCase();
  const isW = lower === "w" || (event.code === "KeyW" && !/^[a-z]$/.test(lower));
  if (!isW) return false;
  const platform =
    options?.platform ??
    (typeof window !== "undefined" ? window.goat2Desktop?.platform : undefined) ??
    (typeof navigator !== "undefined" ? navigator.platform : "");
  const mac = platform === "darwin" || isMacPlatform(platform);
  if (mac) return event.metaKey && !event.ctrlKey;
  if (options?.surface === "terminal") return false;
  return event.ctrlKey && !event.metaKey;
}

/** Encodes a standalone File, Diff, or Terminal popout into a serialized RightPanelSurface for main-window dock handoff. */
export function encodeSurfacePopoutPanelTab(
  popout: DesktopSurfacePopoutRef,
  activeFilePath?: string | null,
): string | undefined {
  if (popout.surface === "file") {
    const relativePath = activeFilePath !== undefined && activeFilePath !== null ? activeFilePath : (popout.targetPath ?? "");
    if (relativePath === "") return JSON.stringify({ id: "files", kind: "files" });
    const revealLine = relativePath === popout.targetPath ? (popout.line ?? null) : null;
    return JSON.stringify({
      id: `file:${relativePath}`,
      kind: "file",
      relativePath,
      revealLine,
      revealRequestId: 1,
    });
  }
  if (popout.surface === "diff") {
    return JSON.stringify({ id: "diff", kind: "diff" });
  }
  const terminalId = popout.terminalId?.trim();
  if (!terminalId) return undefined;
  return JSON.stringify({
    id: `terminal:${terminalId}`,
    kind: "terminal",
    resourceId: terminalId,
    terminalIds: [terminalId],
    activeTerminalId: terminalId,
  });
}

function MissingSurfaceCard({ client, cardKey, popout, onRetry }: {
  readonly client: HostClient;
  readonly cardKey: string;
  readonly popout: DesktopSurfacePopoutRef;
  readonly onRetry: () => void;
}) {
  const t = useWebT();
  // Mounted only after catch-up. A successful empty lookup confirms absence.
  const lookup = usePendingProjectCard(client, cardKey, true);
  if (lookup === "pending") return <SurfacePopoutState kind="loading" surface={popout.surface} />;
  return (
    <SurfacePopoutState
      surface={popout.surface}
      onReturnToMain={() => void returnPopoutToMain(popout, { panelTab: encodeSurfacePopoutPanelTab(popout) })}
      onClose={() => window.close()}
      {...(lookup === "failed"
        ? { kind: "error", message: t("popout.surface.failed.description"), onRetry }
        : { kind: "not-found" })}
    />
  );
}

export function SurfacePopoutViews({ popout }: { readonly popout: DesktopSurfacePopoutRef }) {
  const t = useWebT();
  const client = useClient();
  const cardKey = threadKey(popout.threadId, popout.machineId === null ? null : { nodeId: popout.machineId });
  const cards = useHostSelector((s) => s.state.cards, Object.is);
  const caughtUp = useHostSelector((s) => s.state.cardsCaughtUp, Object.is);
  const refused = useHostSelector((s) => Boolean(s.accessRefused), Object.is);
  const connection = useHostSelector((s) => s.connection, Object.is);
  const card: ThreadCard | undefined = cards[cardKey];
  const remoteMachine = card?.machine ?? keyMachine(cards, cardKey);
  useMachineInterest(remoteMachine, "focus", { open: true });

  const { projects } = useHostProjects(card?.machine);
  const [timelineReadyFor, setTimelineReadyFor] = useState<HostClient | null>(null);
  const [activeFilePath, setActiveFilePath] = useState<string | null>(popout.targetPath ?? null);
  const [terminalLabelOverride, setTerminalLabelOverride] = useState<string | null>(null);
  const [lookupAttempt, setLookupAttempt] = useState(0);

  const project = card ? threadProjectLabel(card, projects) : null;
  const threadTitle = card?.title?.trim() || null;
  const machineLabel = card?.machine?.name ?? popout.machineId;
  const contextLabel = buildContextLabel(project, threadTitle);
  const resolvedCwd =
    effectiveWritableThreadCwd(card).cwd ?? (popout.surface === "terminal" ? (popout.cwd ?? null) : null);

  const currentFilePath = activeFilePath !== null ? activeFilePath : (popout.targetPath ?? "");
  const fileTargetLabel =
    currentFilePath === ""
      ? (project ?? (resolvedCwd ? basenameOf(resolvedCwd) : t("popout.surface.kind.file")))
      : basenameOf(currentFilePath);

  const targetLabel =
    popout.surface === "file"
      ? fileTargetLabel
      : popout.surface === "terminal"
        ? (terminalLabelOverride ?? popout.terminalId ?? t("popout.surface.kind.terminal"))
        : popout.targetPath
          ? `${t("popout.surface.kind.diff")} · ${basenameOf(popout.targetPath)}`
          : t("popout.surface.kind.diff");

  const fullTooltip = [
    machineLabel,
    contextLabel,
    popout.surface === "file"
      ? currentFilePath === ""
        ? (resolvedCwd ?? fileTargetLabel)
        : currentFilePath
      : popout.surface === "terminal"
        ? (terminalLabelOverride ?? popout.terminalId)
        : (popout.targetPath ?? t(surfaceKindLabelKey(popout.surface))),
  ]
    .filter((part): part is string => Boolean(part))
    .join(" · ");

  const documentTitle = contextLabel ? `${targetLabel} — ${contextLabel}` : targetLabel;
  const panelTab = encodeSurfacePopoutPanelTab(popout, activeFilePath);
  const onReturn = () => void returnPopoutToMain(popout, { panelTab });
  const onClose = () => window.close();
  const onRetry = () => window.location.reload();

  const attachPopoutCloseShortcut = (node: HTMLSpanElement | null) => {
    if (!node || typeof window === "undefined") return;
    const onKeyDown = (event: KeyboardEvent) => {
      if (event.defaultPrevented) return;
      if (!isPopoutCloseShortcut(event, { surface: popout.surface })) return;
      event.preventDefault();
      event.stopPropagation();
      window.close();
    };
    window.addEventListener("keydown", onKeyDown);
    return () => window.removeEventListener("keydown", onKeyDown);
  };

  const unavailable = card === undefined || Boolean(card.archivedAt);

  // Earlier-sibling client-only sentinel installs timelineHostAtom BEFORE File/Diff/Terminal atoms mount so
  // assetEnvironment.createUrl (Images/PDF/Office/Audio/Video) and VCS/PR atoms resolve against the live host.
  const attachTimelineHost = (node: HTMLSpanElement | null) => {
    if (!node) return;
    const stop = installTimelineHost(client);
    setTimelineReadyFor(client);
    return () => {
      stop();
      setTimelineReadyFor((prev) => (prev === client ? null : prev));
    };
  };

  const attachTimelineScope = (node: HTMLSpanElement | null) => {
    if (!node) return;
    return installTimelineThreadScope(cardKey, resolvedCwd);
  };

  let body;
  if (refused) {
    body = <SurfacePopoutState kind="refused" surface={popout.surface} onClose={onClose} />;
  } else if (unavailable) {
    if (connection === "closed" && !caughtUp) {
      body = (
        <SurfacePopoutState
          kind="disconnected"
          surface={popout.surface}
          onRetry={onRetry}
          onReturnToMain={onReturn}
          onClose={onClose}
        />
      );
    } else if (!caughtUp) {
      body = <SurfacePopoutState kind="loading" surface={popout.surface} />;
    } else if (!card) {
      body = (
        <MissingSurfaceCard
          key={lookupAttempt}
          client={client}
          cardKey={cardKey}
          popout={popout}
          onRetry={() => setLookupAttempt((n) => n + 1)}
        />
      );
    } else {
      body = (
        <SurfacePopoutState
          kind="not-found"
          surface={popout.surface}
          onReturnToMain={onReturn}
          onClose={onClose}
        />
      );
    }
  } else if (resolvedCwd === null) {
    body = (
      <SurfacePopoutState
        kind="not-found"
        surface={popout.surface}
        onReturnToMain={onReturn}
        onClose={onClose}
      />
    );
  } else if (timelineReadyFor !== client) {
    body = <SurfacePopoutState kind="loading" surface={popout.surface} />;
  } else if (popout.surface === "file") {
    body = (
      <FilePopoutSurface
        client={client}
        cardKey={cardKey}
        cwd={resolvedCwd}
        projectName={project ?? basenameOf(resolvedCwd)}
        isRemote={remoteMachine !== null}
        activePath={currentFilePath}
        line={activeFilePath === popout.targetPath ? popout.line : undefined}
        onSelectPath={setActiveFilePath}
      />
    );
  } else if (popout.surface === "diff") {
    body = (
      <DiffPopoutSurface
        cardKey={cardKey}
        cwd={resolvedCwd}
        diffScope={popout.diffScope}
        baseRef={popout.baseRef}
        turnId={popout.turnId}
        targetPath={popout.targetPath}
      />
    );
  } else {
    body = (
      <TerminalPopoutSurface
        client={client}
        cardKey={cardKey}
        cwd={resolvedCwd}
        terminalId={popout.terminalId ?? ""}
        onLabelResolved={setTerminalLabelOverride}
        onReturnToMain={onReturn}
        onClose={onClose}
      />
    );
  }

  const headerPill =
    connection === "closed" && !unavailable ? (
      <SurfacePopoutStatusPill state="disconnected" label={t("popout.surface.disconnected.title")} />
    ) : null;

  return (
    <PopoutWindowFrame
      surface={popout.surface}
      header={
        <>
          <title>{documentTitle}</title>
          <SurfacePopoutBreadcrumb
            surface={popout.surface}
            machineLabel={machineLabel}
            contextLabel={contextLabel}
            targetLabel={targetLabel}
            fullTooltip={fullTooltip}
          />
          {headerPill}
          <ReturnToMainButton onReturn={onReturn} />
        </>
      }
    >
      <PopoutSurfaceContext.Provider value={true}>
        <V1Boundary style={{ display: "flex", flex: 1, flexDirection: "column", minHeight: 0, minWidth: 0 }}>
          <AppAtomRegistryProvider>
            <TimelineThreadContext.Provider value={cardKey}>
              <span key={popout.surface} ref={attachPopoutCloseShortcut} hidden />
              <span ref={attachTimelineHost} hidden />
              <span key={`${cardKey}\0${resolvedCwd ?? ""}`} ref={attachTimelineScope} hidden />
              {body}
            </TimelineThreadContext.Provider>
          </AppAtomRegistryProvider>
        </V1Boundary>
      </PopoutSurfaceContext.Provider>
    </PopoutWindowFrame>
  );
}

function FilePopoutSurface({
  client,
  cardKey,
  cwd,
  projectName,
  isRemote,
  activePath,
  line,
  onSelectPath,
}: {
  readonly client: HostClient;
  readonly cardKey: string;
  readonly cwd: string;
  readonly projectName: string;
  readonly isRemote: boolean;
  readonly activePath: string;
  readonly line: number | undefined;
  readonly onSelectPath: (nextPath: string) => void;
}) {
  const keybindings = useResolvedKeybindings();
  const { editors: desktopEditors } = useDesktopAvailableEditors();
  const availableEditors = isRemote ? [] : desktopEditors;
  const mutationRevision = useWorkspaceMutationRevision(client, cwd, cardKey);
  const envId = GOAT2_ENVIRONMENT_ID;
  const threadRef = scopeThreadRef(envId, ThreadId.make(cardKey));
  const [folderTrail, setFolderTrail] = useState<string | undefined>(undefined);
  const [pending, setPending] = useState<ReadonlySet<string>>(() => new Set());
  const [revealId, setRevealId] = useState(1);

  // Synchronous idempotent host client + thread folder setup before FilePreviewPanel starts render-time atoms
  // (exact pattern of V1FilesSurface.tsx:224-225); cleanup runs via the React 19 ref callback below.
  setGoat2FilesClient(client);
  registerFilesThread(cardKey, cwd);

  const attachFilesBridge = (node: HTMLDivElement | null) => {
    if (!node) return;
    setGoat2FilesClient(client);
    const unregister = registerFilesThread(cardKey, cwd);
    return () => {
      unregister();
    };
  };

  const handlePendingChange = (path: string, isPending: boolean) => {
    setPending((prev) => {
      const has = prev.has(path);
      if (has === isPending) return prev;
      const next = new Set(prev);
      if (isPending) next.add(path);
      else next.delete(path);
      return next;
    });
  };

  return (
    <div
      key={`${cardKey}\0${cwd}`}
      ref={attachFilesBridge}
      data-surface-popout-body="file"
      style={{ display: "flex", flex: 1, flexDirection: "column", minHeight: 0, minWidth: 0 }}
    >
      <ThreadComposerHandleProvider threadId={cardKey}>
        <ChatMarkdownVisualScopeContext value={`popout-file:${cardKey}:${activePath}`}>
          <Suspense fallback={<SurfacePopoutState kind="loading" surface="file" />}>
            <FilePreviewPanel
              environmentId={envId}
              cwd={cwd}
              projectName={projectName}
              relativePath={activePath}
              threadRef={threadRef}
              composerDraftTarget={threadRef}
              keybindings={keybindings}
              availableEditors={availableEditors}
              openInShortcutEnabled={availableEditors.length > 0}
              revealLine={line ?? null}
              revealRequestId={revealId}
              onOpenFile={(nextPath) => {
                setFolderTrail(undefined);
                setRevealId((n) => n + 1);
                onSelectPath(nextPath);
              }}
              onNavigateFolder={(nextFolder, nextTrail) => {
                setFolderTrail(nextTrail);
                onSelectPath(nextFolder);
              }}
              folderTrail={folderTrail}
              onPendingChange={handlePendingChange}
              selectedFilePending={pending.has(activePath)}
              workspaceMutationId={mutationRevision > 0 ? String(mutationRevision) : null}
              hideExplorerBesideFile
            />
          </Suspense>
        </ChatMarkdownVisualScopeContext>
      </ThreadComposerHandleProvider>
    </div>
  );
}

function applyInitialDiffSelection(
  cardKey: string,
  options: {
    readonly diffScope: PopoutDiffScope | undefined;
    readonly baseRef: string | undefined;
    readonly turnId: string | undefined;
    readonly targetPath: string | undefined;
  },
): void {
  if (!options.diffScope && !options.turnId && !options.baseRef) return;
  const threadRef = scopeThreadRef(GOAT2_ENVIRONMENT_ID, ThreadId.make(cardKey));
  const key = scopedThreadKey(threadRef);
  const diffStore = useDiffPanelStore.getState();
  const scopeStore = useChangesScopeStore.getState();
  const existing = diffStore.byThreadKey[key];

  if (options.diffScope === "thread") {
    if (!scopeStore.threadScope[key]) scopeStore.setThreadScope(key, true);
    return;
  }
  if (scopeStore.threadScope[key]) scopeStore.setThreadScope(key, false);

  if (options.diffScope === "turn" || options.turnId) {
    const turnId = (options.turnId ?? "goat2:latest-turn") as RunId;
    if (existing?.kind !== "turn" || existing.turnId !== turnId || existing.filePath !== (options.targetPath ?? null)) {
      diffStore.selectTurn(threadRef, turnId, options.targetPath);
    }
    return;
  }
  if (options.diffScope === "branch") {
    const desiredBase = options.baseRef ?? null;
    if (existing?.kind !== "branch" || existing.baseRef !== desiredBase) {
      diffStore.selectBranchBaseRef(threadRef, desiredBase);
    }
    return;
  }
  if (
    options.diffScope === "uncommitted" ||
    options.diffScope === "staged" ||
    options.diffScope === "unstaged" ||
    options.diffScope === "pr"
  ) {
    if (existing?.kind !== options.diffScope) {
      diffStore.selectGitScope(threadRef, options.diffScope);
    }
  }
}

function DiffPopoutSurface({
  cardKey,
  cwd,
  diffScope,
  baseRef,
  turnId,
  targetPath,
}: {
  readonly cardKey: string;
  readonly cwd: string;
  readonly diffScope: PopoutDiffScope | undefined;
  readonly baseRef: string | undefined;
  readonly turnId: string | undefined;
  readonly targetPath: string | undefined;
}) {
  const [syncedKey, setSyncedKey] = useState<string | null>(null);
  const appliedTokenRef = useRef<string | null>(null);
  const syncToken = `${cardKey}:${diffScope ?? ""}:${baseRef ?? ""}:${turnId ?? ""}:${targetPath ?? ""}`;

  const syncSelectionRef = (node: HTMLSpanElement | null) => {
    if (!node || appliedTokenRef.current === syncToken) return;
    appliedTokenRef.current = syncToken;
    applyInitialDiffSelection(cardKey, { diffScope, baseRef, turnId, targetPath });
    setSyncedKey(syncToken);
  };

  return (
    <div
      data-surface-popout-body="diff"
      style={{ display: "flex", flex: 1, flexDirection: "column", minHeight: 0, minWidth: 0 }}
    >
      <span key={syncToken} ref={syncSelectionRef} hidden />
      {syncedKey === syncToken ? (
        <Suspense fallback={<SurfacePopoutState kind="loading" surface="diff" />}>
          <V1ChangesSurface threadId={cardKey} cwd={cwd} visible />
        </Suspense>
      ) : (
        <SurfacePopoutState kind="loading" surface="diff" />
      )}
    </div>
  );
}

function TerminalPopoutSurface({
  client,
  cardKey,
  cwd,
  terminalId,
  onLabelResolved,
  onReturnToMain,
  onClose,
}: {
  readonly client: HostClient;
  readonly cardKey: string;
  readonly cwd: string;
  readonly terminalId: string;
  readonly onLabelResolved: (label: string) => void;
  readonly onReturnToMain: () => void;
  readonly onClose: () => void;
}) {
  const [hostReadyFor, setHostReadyFor] = useState<HostClient | null>(null);
  const [retrying, setRetrying] = useState(false);
  const [retryNonce, setRetryNonce] = useState(0);

  // Earlier-sibling client-only sentinel guarantees installTerminalHost(client) runs strictly BEFORE
  // TerminalPopoutSession mounts useThreadTerminals / TerminalViewport, and never tears down on terminalId changes.
  const attachTerminalHost = (node: HTMLSpanElement | null) => {
    if (!node) return;
    const stop = installTerminalHost(client);
    setHostReadyFor(client);
    return () => {
      stop();
      setHostReadyFor((prev) => (prev === client ? null : prev));
    };
  };

  // Unmount TerminalPopoutSession across a macrotask so ThreadTerminals.acquire()'s microtask stop() completes
  // and clears listError before remounting a fresh terminal_list request.
  const handleRetry = () => {
    setRetrying(true);
    window.setTimeout(() => {
      setRetryNonce((n) => n + 1);
      setRetrying(false);
    }, 0);
  };

  return (
    <div
      data-surface-popout-body="terminal"
      style={{ display: "flex", flex: 1, flexDirection: "column", minHeight: 0, minWidth: 0 }}
    >
      <span ref={attachTerminalHost} hidden />
      {hostReadyFor === client && !retrying ? (
        <TerminalPopoutSession
          key={retryNonce}
          client={client}
          cardKey={cardKey}
          cwd={cwd}
          terminalId={terminalId}
          onLabelResolved={onLabelResolved}
          onRetry={handleRetry}
          onReturnToMain={onReturnToMain}
          onClose={onClose}
        />
      ) : (
        <SurfacePopoutState kind="loading" surface="terminal" />
      )}
    </div>
  );
}

function TerminalPopoutSession({
  client,
  cardKey,
  cwd,
  terminalId,
  onLabelResolved,
  onRetry,
  onReturnToMain,
  onClose,
}: {
  readonly client: HostClient;
  readonly cardKey: string;
  readonly cwd: string;
  readonly terminalId: string;
  readonly onLabelResolved: (label: string) => void;
  readonly onRetry: () => void;
  readonly onReturnToMain: () => void;
  readonly onClose: () => void;
}) {
  const t = useWebT();
  const keybindings = useResolvedKeybindings();
  const owner = `popout:${useId()}`;
  const { registry, state: terminals } = useThreadTerminals(client, cardKey);
  const labels = terminalLabelsOf(terminals.summaries);
  const summary = terminals.summaries?.find((item) => item.terminalId === terminalId);
  const label = labels.get(terminalId) ?? terminalId;
  const [exited, setExited] = useState(false);

  // Scoped strictly to [registry, cardKey, owner, terminalId] so terminal summary updates never detach/reattach watches.
  const attachKeepVisible = (node: HTMLDivElement | null) => {
    if (!node || !terminalId) return;
    const releaseKeep = registry?.keep(owner, [terminalId]);
    setTerminalsVisible(cardKey, owner, [terminalId]);
    return () => {
      setTerminalsVisible(cardKey, owner, []);
      releaseKeep?.();
    };
  };

  const syncLabelRef = (node: HTMLSpanElement | null) => {
    if (!node || !summary) return;
    onLabelResolved(label);
  };

  if (terminals.listError !== null) {
    return (
      <SurfacePopoutState
        kind="error"
        surface="terminal"
        message={t("popout.surface.terminalError")}
        onRetry={onRetry}
        onReturnToMain={onReturnToMain}
        onClose={onClose}
      />
    );
  }

  if (terminals.summaries === null) {
    return <SurfacePopoutState kind="loading" surface="terminal" />;
  }

  if (!summary) {
    return (
      <SurfacePopoutState
        kind="not-found"
        surface="terminal"
        onReturnToMain={onReturnToMain}
        onClose={onClose}
      />
    );
  }

  const envId = GOAT2_ENVIRONMENT_ID;
  const threadRef = scopeThreadRef(envId, ThreadId.make(cardKey));

  return (
    <div
      ref={attachKeepVisible}
      data-thread-terminal-drawer=""
      data-terminal-owner="popout"
      style={{
        backgroundColor: "var(--terminal-background, var(--surface-well))",
        display: "flex",
        flex: 1,
        flexDirection: "column",
        minHeight: 0,
        minWidth: 0,
      }}
    >
      <span key={label} ref={syncLabelRef} hidden />
      {exited || !summary.live ? (
        <div
          role="status"
          data-surface-popout-terminal-exited=""
          style={{
            alignItems: "center",
            backgroundColor: "var(--surface-shell)",
            borderBottom: "1px solid var(--border-subtle)",
            color: "var(--fg-secondary)",
            display: "flex",
            flexShrink: 0,
            flexWrap: "wrap",
            fontSize: 12,
            gap: 8,
            justifyContent: "space-between",
            padding: "6px 12px",
          }}
        >
          <span style={{ minWidth: 0 }}>{t("popout.surface.terminalExited")}</span>
          <div style={{ display: "flex", flexWrap: "wrap", gap: 6 }}>
            <button type="button" className="goat2-btn goat2-btn--sm" onClick={onReturnToMain}>
              {t("popout.dock")}
            </button>
            <button type="button" className="goat2-btn goat2-btn--sm" onClick={onClose}>
              {t("popout.closeWindow")}
            </button>
          </div>
        </div>
      ) : null}
      <div style={{ display: "flex", flex: 1, minHeight: 0, minWidth: 0, padding: "6px 10px" }}>
        <Suspense fallback={<SurfacePopoutState kind="loading" surface="terminal" />}>
          <TerminalViewport
            advancedTypography={false}
            threadRef={threadRef}
            threadId={ThreadId.make(cardKey)}
            terminalId={terminalId}
            terminalLabel={label}
            cwd={summary.cwd || cwd}
            onSessionExited={() => setExited(true)}
            autoFocus
            visible
            keybindings={keybindings}
          />
        </Suspense>
      </div>
    </div>
  );
}
