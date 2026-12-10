// GOAT View Multiplexer seam (Part 7 P1-26, MUX-2): the v1 terminal and thread-drag pieces the multiplexer
// (apps/web/src/mux) reaches through @v1/surfaces. Terminals are thread-scoped on the host (terminal_open needs an
// existing thread, goat2-host-ports terminal/ws.rs), so a terminal pane is a thread's terminal drawn by v1's panel
// terminal view, and every PTY here is an embedded libghostty-vt surface: nothing spawns an external terminal.
import { useLayoutEffect, useSyncExternalStore } from "react";
import { ThreadId } from "@goat/contracts";
import { scopeThreadRef } from "@goat/client-runtime/environment";
import type { HostClient } from "../../../../host/client.ts";
import { useClient } from "../../../../host/HostProvider.tsx";
import type { TerminalSummary } from "../../../../host/wire.ts";
import {
  THREAD_CONTEXT_DROP_EVENT,
  threadContextDropTargetProps,
  useThreadContextDragGhost,
} from "../../../components/chat/threadContextDrag";
import { focusTerminal } from "../../../lib/terminalFocus";
import { AppAtomRegistryProvider } from "../../../rpc/atomRegistry";
import { selectThreadTerminalUiState, useTerminalUiStateStore } from "../../../terminalUiStateStore";
import { PersistentThreadTerminalPanel } from "../../components/PersistentThreadTerminals";
import { activeTerminalThreads, subscribeActiveTerminalThreads } from "../../state/terminal";
import { terminalLabelsOf, threadTerminals, type ThreadTerminalsState } from "../../state/threadTerminals";
import { GOAT2_ENVIRONMENT_ID } from "../environment";
import { useResolvedKeybindings } from "../keybindingsStore";
import { useTerminalContextInserter } from "../terminal/terminalContextInsert";
import { useThreadTerminalCwd } from "../terminal/projectScripts";
import { V1Boundary } from "../../V1Boundary";

const refOf = (threadId: string) => scopeThreadRef(GOAT2_ENVIRONMENT_ID, ThreadId.make(threadId));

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
}

export interface MuxTerminalRows {
  readonly rows: ReadonlyArray<MuxTerminalRow>;
  /** Threads whose host terminal list has answered: a terminal missing from one of them is gone. */
  readonly listed: ReadonlySet<string>;
}

const NO_ROWS: MuxTerminalRows = { rows: [], listed: new Set() };

/** One snapshot of several threads' terminal registries (each acquired while mounted; host lists answered). */
class TerminalRowsSource {
  private rows: MuxTerminalRows = NO_ROWS;
  private states = new Map<string, ThreadTerminalsState>();
  constructor(private readonly client: HostClient, private readonly threadIds: ReadonlyArray<string>) {}
  subscribe = (listener: () => void) => {
    const stops = this.threadIds.map((id) => threadTerminals(this.client, id).subscribe(() => { this.refresh(); listener(); }));
    return () => { for (const stop of stops) stop(); };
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
  useLayoutEffect(() => {
    const releases = (key === "" ? [] : key.split("\n")).map((id) => threadTerminals(client, id).acquire());
    return () => { for (const release of releases) release(); };
  }, [client, key]);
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

/** Shows a terminal in its thread's drawer (adopting it back if a pane had taken it) and focuses it. */
export function openTerminalInDrawer(threadId: string, terminalId: string): void {
  const threadRef = refOf(threadId);
  useTerminalUiStateStore.getState().ensureTerminal(threadRef, terminalId, { open: true, active: true });
  focusTerminal(threadRef, terminalId);
}

/**
 * A terminal pane of a Space: v1's panel terminal view for one terminal. While mounted the thread's drawer lets the
 * terminal go (one surface per PTY, so the grid is never resized by two views); unmounting gives it back to the drawer.
 * Detaching the pane or dissolving its Space never closes the PTY.
 */
export function MuxTerminalPane({ threadId, terminalId, cwd, visible }: {
  readonly threadId: string;
  readonly terminalId: string;
  readonly cwd: string;
  readonly visible: boolean;
}) {
  const keybindings = useResolvedKeybindings();
  const threadRef = refOf(threadId);
  const onAddTerminalContext = useTerminalContextInserter(threadId);
  useLayoutEffect(() => {
    const store = useTerminalUiStateStore.getState();
    const ref = refOf(threadId);
    const { terminalIds, terminalHeight } = selectThreadTerminalUiState(store.terminalUiStateByThreadKey, ref);
    if (terminalIds.includes(terminalId)) {
      store.closeTerminal(ref, terminalId);
      store.setTerminalHeight(ref, terminalHeight);
    }
    return () => {
      const after = useTerminalUiStateStore.getState();
      after.ensureTerminal(ref, terminalId, { active: false });
    };
  }, [threadId, terminalId]);
  return (
    <V1Boundary data-mux-terminal-pane="" style={{ display: "flex", flex: 1, minHeight: 0, minWidth: 0 }}>
      <AppAtomRegistryProvider>
        <PersistentThreadTerminalPanel
          threadRef={threadRef}
          threadId={threadRef.threadId}
          surface={{ id: `terminal:mux:${terminalId}`, kind: "terminal", resourceId: terminalId, terminalIds: [terminalId], activeTerminalId: terminalId }}
          cwd={cwd}
          visible={visible}
          keybindings={keybindings}
          onAddTerminalContext={onAddTerminalContext}
        />
      </AppAtomRegistryProvider>
    </V1Boundary>
  );
}

