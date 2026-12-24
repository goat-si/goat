// GOAT View Multiplexer seam (Part 7 P1-26, MUX-2): the v1 terminal and thread-drag pieces the multiplexer
// (apps/web/src/mux) reaches through surfaces.ts. Terminals are thread-scoped on the host (terminal_open needs an
// existing thread, goat2-host-ports terminal/ws.rs), so a terminal pane is a thread's terminal drawn by v1's panel
// terminal view, and every PTY here is an embedded libghostty-vt surface: nothing spawns an external terminal.
import { useSyncExternalStore } from "react";
import type { HostClient } from "../host/client.ts";
import { useClient } from "../host/HostProvider.tsx";
import type { TerminalSummary } from "../host/wire.ts";
import {
  THREAD_CONTEXT_DROP_EVENT,
  threadContextDropTargetProps,
  useThreadContextDragGhost,
} from "../components/chat/threadContextDrag";
import { confirmTerminalClose, isTerminalCloseConfirmPending } from "../lib/terminalCloseConfirm";
import { focusTerminal } from "../lib/terminalFocus";
import { AppAtomRegistryProvider } from "../rpc/atomRegistry";
import { useTerminalUiStateStore } from "../terminalUiStateStore";
import { DeferredPersistentThreadTerminalPanel as PersistentThreadTerminalPanel } from "../terminal/deferredThreadTerminals";
import { activeTerminalThreads, subscribeActiveTerminalThreads } from "../state/terminal";
import { terminalLabelsOf, threadTerminals, type ThreadTerminalsState } from "../state/threadTerminals";
import { useResolvedKeybindings } from "../keybindingsStore";
import { threadRefOf as refOf } from "../terminal/projectScriptRun";
import { useTerminalContextInserter } from "../terminal/terminalContextInsert";
import { useThreadTerminalCwd } from "../terminal/projectScripts";
import { V1Boundary } from "../V1Boundary";
import { muxTerminalHoldSubscription } from "./muxHeldTerminals";
import { refreshTerminalWatch } from "../state/terminal";
import { terminalRuntime, type TerminalNeedsYouEvent, type TerminalRuntime } from "../terminal/terminalRuntime";
import {
  focusedTerminalSurface,
  setAdjacentTerminalResolver,
  subscribeTerminalSurfaces,
  terminalLastFocusedAt,
  terminalSurface,
  terminalSurfacesVersion,
  type TerminalSurfaceHandle,
} from "../terminal/terminalSurfaces";
import { setTerminalToggleOverride } from "../V1ThreadTerminal";

export { focusedTerminalSurface, refreshTerminalWatch, setAdjacentTerminalResolver, setTerminalToggleOverride, terminalLastFocusedAt, terminalSurface };
export type { TerminalNeedsYouEvent, TerminalRuntime, TerminalSurfaceHandle };

/** MUX-3: re-renders on any terminal's runtime change; read terminals with terminalRuntimeOf. */
export function useTerminalRuntimeRevision(): number {
  return useSyncExternalStore(terminalRuntime.subscribe, terminalRuntime.revision, terminalRuntime.revision);
}

export function terminalRuntimeOf(threadId: string, terminalId: string): TerminalRuntime {
  return terminalRuntime.get(threadId, terminalId);
}

/** One terminal's runtime facts (cwd, title, exit, Needs-you). */
export function useTerminalRuntime(threadId: string, terminalId: string): TerminalRuntime {
  const read = () => terminalRuntime.get(threadId, terminalId);
  return useSyncExternalStore(terminalRuntime.subscribe, read, read);
}

/** Re-renders when a terminal surface mounts or unmounts in this window. */
export function useTerminalSurfacesVersion(): number {
  return useSyncExternalStore(subscribeTerminalSurfaces, terminalSurfacesVersion, terminalSurfacesVersion);
}

export function setTerminalManualTitle(threadId: string, terminalId: string, title: string | null): void {
  terminalRuntime.setManualTitle(threadId, terminalId, title);
}

export function setTerminalMuted(threadId: string, terminalId: string, muted: boolean): void {
  terminalRuntime.setMuted(threadId, terminalId, muted);
}

export function clearTerminalNeedsYou(threadId: string, terminalId: string): void {
  terminalRuntime.clearNeedsYou(threadId, terminalId);
}

export function onTerminalNeedsYou(listener: (event: TerminalNeedsYouEvent) => void): () => void {
  return terminalRuntime.onNeedsYou(listener);
}

/** The terminal's raw output tail in this window (for "Attach last 50 lines"). */
export function terminalOutputTail(threadId: string, terminalId: string): string {
  return terminalRuntime.tail(threadId, terminalId);
}

const HELD = () => true;

export { THREAD_CONTEXT_DROP_EVENT as MUX_THREAD_DROP_EVENT };

/** The stage root's attributes for v1's pointer thread drag: a drop outside every composer lands on the stage. */
export function muxThreadDropTargetProps(): Readonly<Record<string, string>> {
  return threadContextDropTargetProps();
}

/** The pointer of a thread row drag in flight (sidebar or palette), or null. */
export function useThreadDragPoint(): { readonly x: number; readonly y: number; readonly title: string } | null {
  return useThreadContextDragGhost();
}

/** Threads whose terminal printed or took input in the last two minutes (the rest of the live ones are idle). */
export function useActiveTerminalThreadIds(): ReadonlySet<string> {
  return useSyncExternalStore(subscribeActiveTerminalThreads, activeTerminalThreads, activeTerminalThreads);
}

/** Threads whose drawer layout holds terminals in this window (persisted by v1's terminal UI store). */
export function useDrawerTerminalThreadIds(): ReadonlyArray<string> {
  const keys = useTerminalUiStateStore((state) => Object.entries(state.terminalUiStateByThreadKey)
    .filter(([, value]) => value.terminalIds.length > 0)
    .map(([key]) => key)
    .sort()
    .join("\n"));
  return keys === "" ? [] : keys.split("\n").map((key) => key.slice(key.indexOf(":") + 1));
}

export interface MuxTerminalRow {
  readonly threadId: string;
  readonly terminalId: string;
  readonly label: string;
  readonly cwd: string;
  readonly live: boolean;
  /** The program the terminal runs (argv[0]), and the host's title for it. */
  readonly shell: string | null;
  readonly hostTitle: string;
}

export interface MuxTerminalRows {
  readonly rows: ReadonlyArray<MuxTerminalRow>;
  /** Threads whose host terminal list has answered: a terminal missing from one of them is gone. */
  readonly listed: ReadonlySet<string>;
}

const NO_ROWS: MuxTerminalRows = { rows: [], listed: new Set() };

/** One snapshot of several threads' terminal registries. Subscribing acquires each registry (it lists the thread's
 * terminals and keeps their watches while held) and unsubscribing releases it, so no effect hook is needed. */
class TerminalRowsSource {
  private readonly client: HostClient;
  private readonly threadIds: ReadonlyArray<string>;
  private rows: MuxTerminalRows = NO_ROWS;
  private states = new Map<string, ThreadTerminalsState>();
  constructor(client: HostClient, threadIds: ReadonlyArray<string>) {
    this.client = client;
    this.threadIds = threadIds;
  }
  subscribe = (listener: () => void) => {
    const registries = this.threadIds.map((id) => threadTerminals(this.client, id));
    const releases = registries.map((registry) => registry.acquire());
    const stops = registries.map((registry) => registry.subscribe(() => { this.refresh(); listener(); }));
    return () => {
      for (const stop of stops) stop();
      for (const release of releases) release();
    };
  };
  getSnapshot = () => {
    this.refresh();
    return this.rows;
  };
  private refresh() {
    let changed = this.states.size !== this.threadIds.length;
    const next = new Map<string, ThreadTerminalsState>();
    for (const id of this.threadIds) {
      const state = threadTerminals(this.client, id).getState();
      if (this.states.get(id) !== state) changed = true;
      next.set(id, state);
    }
    if (!changed) return;
    this.states = next;
    const listed = new Set(this.threadIds.filter((threadId) => next.get(threadId)?.summaries != null));
    const rows = this.threadIds.flatMap((threadId) => {
      const summaries = next.get(threadId)?.summaries ?? null;
      const labels = terminalLabelsOf(summaries);
      return (summaries ?? []).map((summary: TerminalSummary) => ({
        threadId,
        terminalId: summary.terminalId,
        label: labels.get(summary.terminalId) ?? summary.title,
        cwd: summary.cwd,
        live: summary.live,
        shell: summary.argv[0] ?? null,
        hostTitle: summary.title,
      }));
    });
    this.rows = { rows, listed };
  }
}

const sources = new WeakMap<HostClient, Map<string, TerminalRowsSource>>();

/** The listed terminals of these threads, flat, in thread order (the host keeps no cross-thread terminal list). */
export function useMuxTerminalRows(threadIds: ReadonlyArray<string>): MuxTerminalRows {
  const client = useClient();
  const key = threadIds.join("\n");
  const byKey = sources.get(client) ?? new Map<string, TerminalRowsSource>();
  sources.set(client, byKey);
  const source = byKey.get(key) ?? new TerminalRowsSource(client, threadIds);
  byKey.set(key, source);
  return useSyncExternalStore(source.subscribe, source.getSnapshot, source.getSnapshot);
}

/** The folder a thread's terminals open in (its own, else its project's root), or null when it has none. */
export function useMuxTerminalFolder(threadId: string | null, cwd: string | null): string | null {
  return useThreadTerminalCwd(threadId, cwd);
}

/** Opens a new embedded terminal for the thread in folder; resolves with it, or null when the host refused or is busy. */
export async function launchMuxTerminal(client: HostClient, threadId: string, folder: string): Promise<{ readonly terminalId: string; readonly cwd: string } | null> {
  const opened = await threadTerminals(client, threadId).launch(folder, "panel", () => {}, undefined, { queue: true });
  return opened ? { terminalId: opened.terminalId, cwd: opened.cwd } : null;
}

export type MuxTerminalLaunch =
  | { readonly ok: true; readonly terminalId: string; readonly cwd: string }
  | { readonly ok: false; readonly error: string | null };

/** Like launchMuxTerminal, with the host's refusal (a missing folder starts the fallback chain). A null folder opens in
 * the thread's own folder. */
export async function launchMuxTerminalDetailed(client: HostClient, threadId: string, folder: string | null): Promise<MuxTerminalLaunch> {
  const registry = threadTerminals(client, threadId);
  const release = registry.acquire();
  try {
    const opened = await registry.launch(folder, "panel", () => {}, undefined, { queue: true });
    return opened ? { ok: true, terminalId: opened.terminalId, cwd: opened.cwd } : { ok: false, error: registry.getState().errors.panel };
  } finally {
    release();
  }
}

/** Use the same confirmation as the drawer before ending a running PTY. */
export async function confirmMuxTerminalClose(title: string): Promise<boolean> {
  return !isTerminalCloseConfirmPending() && confirmTerminalClose([title]);
}

/** Ends a terminal and drops its record (an exited terminal's [Close], a spawning one's [Cancel]); false when refused. */
export async function closeMuxTerminal(client: HostClient, threadId: string, terminalId: string): Promise<boolean> {
  const registry = threadTerminals(client, threadId);
  const release = registry.acquire();
  try {
    let closed = false;
    await registry.ready();
    await registry.close(terminalId, "panel", () => { closed = true; });
    if (closed) terminalRuntime.forget(threadId, terminalId);
    return closed;
  } finally {
    release();
  }
}

/** Shows a terminal in its thread's drawer (adopting it back if a pane had taken it) and focuses it. */
export function openTerminalInDrawer(threadId: string, terminalId: string): void {
  const threadRef = refOf(threadId);
  useTerminalUiStateStore.getState().ensureTerminal(threadRef, terminalId, { open: true, active: true });
  focusTerminal(threadRef, terminalId);
}

/** Focuses a terminal wherever it is drawn (a Space pane included), now or once its viewport mounts. A person's own
 * action asks for this; terminal output never does. */
export function focusMuxTerminal(threadId: string, terminalId: string): void {
  focusTerminal(refOf(threadId), terminalId);
}

/**
 * A standalone or Space terminal pane: v1's panel terminal view for one terminal. While mounted the pane holds the terminal, so
 * the drawer leaves it alone; once released the drawer adopts it on its next host list. Detaching the pane or dissolving its Space never closes the PTY.
 */
export function MuxTerminalPane({ threadId, terminalId, cwd, visible, standalone = false, onSplitPane, onNewTerminal }: {
  readonly standalone?: boolean;
  readonly threadId: string;
  readonly terminalId: string;
  readonly cwd: string;
  readonly visible: boolean;
  /** The pane toolbar's Split: the pane layout's own split of this pane. */
  readonly onSplitPane?: ((zone: "right" | "bottom") => void) | undefined;
  /** The pane toolbar's New terminal; without it the terminal is a right-panel tab of its thread. */
  readonly onNewTerminal?: (() => void) | undefined;
}) {
  const keybindings = useResolvedKeybindings();
  const threadRef = refOf(threadId);
  const onAddTerminalContext = useTerminalContextInserter(threadId);
  useSyncExternalStore(muxTerminalHoldSubscription(threadRef.threadId, terminalId), HELD, HELD);
  return (
    <V1Boundary data-mux-terminal-pane="" style={{ display: "flex", flex: 1, minHeight: 0, minWidth: 0 }}>
      <AppAtomRegistryProvider>
        <PersistentThreadTerminalPanel
          standalone={standalone}
          threadRef={threadRef}
          threadId={threadRef.threadId}
          surface={{ id: `terminal:mux:${terminalId}`, kind: "terminal", resourceId: terminalId, terminalIds: [terminalId], activeTerminalId: terminalId }}
          cwd={cwd}
          visible={visible}
          keybindings={keybindings}
          onAddTerminalContext={onAddTerminalContext}
          onSplitPane={onSplitPane}
          onNewTerminal={onNewTerminal}
        />
      </AppAtomRegistryProvider>
    </V1Boundary>
  );
}

