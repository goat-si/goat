// v1 ChatTerminalDrawers' per-thread mount. GOAT 2 opens terminals explicitly
// and places the IDs returned by the host in v1's persisted drawer layout.
// P3-T panel move: the thread's terminal list, opens and closes live in the thread's registry
// (seam/state/threadTerminals.ts), shared with the right-panel terminal tabs (PersistentThreadTerminalPanel below,
// v1 PersistentThreadTerminals.tsx:261-412). The drawer shows only the terminals no panel tab holds (v1 :123-129) and
// offers "Move terminal to right panel" for its active terminal; a panel tab offers "Move terminal to drawer".
// Each place shows its own open and close failures (and both the list failure); terminal tabs drop terminals the host
// no longer lists (useReconcilePanelTerminals).
import type { ScopedThreadRef, ThreadId, ResolvedKeybindingsConfig } from "@goat/contracts";
import { useEffect, useEffectEvent, useId, useLayoutEffect, useRef, useState } from "react";
import { useClient, useHostSelector } from "../../../host/HostProvider.tsx";
import type { TerminalSummary } from "../../../host/wire.ts";
import { useWebT } from "../../../i18n/index.ts";
import { isImeComposingEvent } from "../../../ui-state/ime.ts";
import ThreadTerminalDrawer from "../../components/ThreadTerminalDrawer";
import {
  isTerminalCloseShortcut, isTerminalNewShortcut, isTerminalSplitShortcut, isTerminalSplitVerticalShortcut,
} from "../../keybindings";
import { confirmTerminalClose } from "../../lib/terminalCloseConfirm";
import {
  focusActiveDrawerTerminal, focusActivePanelTerminal, focusTerminal, getTerminalFocusOwner, type TerminalFocusOwner,
} from "../../lib/terminalFocus";
import { type TerminalContextSelection } from "../../lib/terminalContext";
import { useRightPanelStore, type RightPanelSurface } from "../../rightPanelStore";
import { selectThreadTerminalUiState, useTerminalUiStateStore } from "../../terminalUiStateStore";
import { MAX_TERMINALS_PER_GROUP } from "../../types";
import { setTerminalsVisible } from "../state/terminal";
import { adoptDrawerTerminalIds, terminalLabelsOf as labelsOf, useThreadTerminals } from "../state/threadTerminals";
import "../goat2/terminal/terminalPanel.css";
import {
  TerminalMoveAction, moveDrawerTerminalToPanel, movePanelTerminalToDrawer, usePanelTerminalIds, useReconcilePanelTerminals,
} from "../goat2/terminal/terminalMove";
import { TuiHandoffAction } from "../goat2/terminal/tuiHandoff";

export type PersistentTerminalLaunchContext = { cwd: string };

interface Props {
  threadRef: ScopedThreadRef;
  threadId: ThreadId;
  active: boolean;
  composerHeight: number;
  launchContext: PersistentTerminalLaunchContext | null;
  splitShortcutLabel: string | undefined;
  splitVerticalShortcutLabel: string | undefined;
  newShortcutLabel: string | undefined;
  closeShortcutLabel: string | undefined;
  keybindings: ResolvedKeybindingsConfig;
  onAddTerminalContext: (selection: TerminalContextSelection) => void;
}

const currentLayout = (threadRef: ScopedThreadRef) =>
  selectThreadTerminalUiState(useTerminalUiStateStore.getState().terminalUiStateByThreadKey, threadRef);

/** v1's split / new / close chords for the focused terminal's owner (v1 useChatTerminalActions.ts:347-372). */
function useTerminalChords(owner: TerminalFocusOwner, enabled: boolean, keybindings: ResolvedKeybindingsConfig, actions: {
  split: (direction: "horizontal" | "vertical") => void; create: () => void; close: () => void;
}) {
  const handle = useEffectEvent((event: KeyboardEvent) => {
    if (event.repeat || isImeComposingEvent(event) || getTerminalFocusOwner() !== owner) return;
    const options = { context: { terminalOpen: true, terminalFocus: true } };
    if (isTerminalSplitShortcut(event, keybindings, options)) actions.split("horizontal");
    else if (isTerminalSplitVerticalShortcut(event, keybindings, options)) actions.split("vertical");
    else if (isTerminalNewShortcut(event, keybindings, options)) actions.create();
    else if (isTerminalCloseShortcut(event, keybindings, options)) actions.close();
    else return;
    event.preventDefault();
  });
  useEffect(() => {
    if (!enabled) return;
    const onKey = (event: KeyboardEvent) => handle(event);
    window.addEventListener("keydown", onKey, true);
    return () => window.removeEventListener("keydown", onKey, true);
  }, [enabled]);
}

export function PersistentThreadTerminalDrawer({
  threadRef, threadId, active, composerHeight, launchContext, keybindings,
  splitShortcutLabel, splitVerticalShortcutLabel, newShortcutLabel, closeShortcutLabel,
  onAddTerminalContext,
}: Props) {
  const client = useClient();
  const webT = useWebT();
  const connection = useHostSelector((snapshot) => snapshot.connection);
  const remoteMachine = useHostSelector((snapshot) => snapshot.state.cards[threadId]?.machine ?? null);
  const isRemote = remoteMachine !== null;
  const threadCwd = useHostSelector((snapshot) => snapshot.state.cards[threadId]?.engine.cwd);
  const cwd = launchContext?.cwd ?? threadCwd;
  const layout = useTerminalUiStateStore((state) => selectThreadTerminalUiState(state.terminalUiStateByThreadKey, threadRef));
  const visible = active && layout.terminalOpen;
  // Never acquire, list, open, or keep alive local PTYs for a remote thread.
  const { registry, state: terminals } = useThreadTerminals(client, isRemote ? null : threadId);
  const { summaries, listRevision, opening } = terminals;
  const error = terminals.listError ?? terminals.errors.drawer;
  useReconcilePanelTerminals(threadRef, summaries);
  const panelIds = new Set(usePanelTerminalIds(threadRef));
  const labels = labelsOf(summaries);
  const drawerIds = layout.terminalIds.filter((id) => labels.has(id) && !panelIds.has(id));
  const [root, setRoot] = useState<HTMLDivElement | null>(null);
  const visibleRef = useRef(false);
  const autoOpen = useRef(true);

  const owner = `drawer:${useId()}`;
  const shownKey = visible && !isRemote ? drawerIds.join("\0") : "";
  useLayoutEffect(() => {
    visibleRef.current = visible && !isRemote;
    setTerminalsVisible(threadId, owner, shownKey === "" ? [] : shownKey.split("\0"));
    return () => {
      visibleRef.current = false;
      setTerminalsVisible(threadId, owner, []);
    };
  }, [threadId, owner, visible, isRemote, shownKey]);

  const launch = (direction?: "horizontal" | "vertical") => {
    if (isRemote || !cwd || !registry) return;
    const start = currentLayout(threadRef);
    const group = start.terminalGroups.find(({ id }) => id === start.activeTerminalGroupId);
    if (direction && group && group.terminalIds.length >= MAX_TERMINALS_PER_GROUP) return;
    void registry.launch(cwd, "drawer", (terminal) => {
      const store = useTerminalUiStateStore.getState();
      const wasOpen = currentLayout(threadRef).terminalOpen;
      if (direction && group) {
        // A click in a different group while the command was pending leaves the original split intact.
        const latestLayout = currentLayout(threadRef);
        const target = latestLayout.terminalGroups.find(({ id }) => id === group.id);
        if (target && target.terminalIds.length < MAX_TERMINALS_PER_GROUP) {
          if (latestLayout.activeTerminalGroupId !== target.id) store.setActiveTerminal(threadRef, target.terminalIds[0]!);
          if (direction === "vertical") store.splitTerminalVertical(threadRef, terminal.terminalId);
          else store.splitTerminal(threadRef, terminal.terminalId);
        } else store.newTerminal(threadRef, terminal.terminalId);
      } else store.newTerminal(threadRef, terminal.terminalId);
      if (!wasOpen) store.setTerminalOpen(threadRef, false);
      if (visibleRef.current && currentLayout(threadRef).terminalOpen) focusTerminal(threadRef, terminal.terminalId);
    });
  };

  // The saved layout's terminals keep their host watch while the drawer is mounted, finished ones included.
  const keptKey = isRemote ? "" : layout.terminalIds.join("\0");
  useLayoutEffect(() => registry?.keep(owner, keptKey === "" ? [] : keptKey.split("\0")), [registry, owner, keptKey]);

  // The server owns the IDs. Keep v1's order and split layout for the IDs it still serves, minus the ones a panel tab
  // holds, and adopt only live terminals (adoptDrawerTerminalIds). Runs for each host list, also one the registry made
  // before this drawer mounted.
  const adoptList = useEffectEvent((next: ReadonlyArray<TerminalSummary>) => {
    if (isRemote) return;
    const first = autoOpen.current;
    autoOpen.current = false;
    const ids = adoptDrawerTerminalIds(currentLayout(threadRef).terminalIds, next, panelIds);
    useTerminalUiStateStore.getState().reconcileTerminalIds(threadRef, ids);
    if (visible && first && ids.length === 0) launch();
    else if (visible && first) focusActiveDrawerTerminal(threadRef);
  });
  // summaries also changes with this client's own opens and closes; only a host list is adopted.
  const adoptLatest = useEffectEvent(() => { if (!isRemote && summaries) adoptList(summaries); });
  useEffect(() => { if (!isRemote && listRevision > 0) adoptLatest(); }, [isRemote, listRevision]);

  const close = (terminalId: string) => {
    if (isRemote) return;
    void registry?.close(terminalId, "drawer", () => {
      useTerminalUiStateStore.getState().closeTerminal(threadRef, terminalId);
      if (visibleRef.current) focusActiveDrawerTerminal(threadRef);
    });
  };

  useTerminalChords("drawer", visible && !isRemote, keybindings, {
    split: (direction) => launch(direction),
    create: () => launch(),
    close: () => {
      const id = layout.activeTerminalId;
      if (id && labels.has(id)) {
        void confirmTerminalClose([labels.get(id)!]).then((confirmed) => {
          if (confirmed) close(id);
        });
      }
    },
  });

  if (isRemote) {
    if (!visible) return null;
    const machine = remoteMachine.name.trim() || remoteMachine.nodeId.trim() || webT("remote.fallbackMachine");
    return (
      <div
        role="status"
        data-remote-terminal-unavailable=""
        className="flex items-start justify-between gap-3 border-t border-border bg-card px-4 py-3 text-xs"
      >
        <div className="flex min-w-0 flex-col gap-0.5">
          <span className="font-medium text-foreground">{webT("remote.terminal.title", { machine })}</span>
          <span className="text-muted-foreground">{webT("remote.terminal.detail", { machine })}</span>
        </div>
        <button
          type="button"
          className="shrink-0 rounded-md border border-border px-2 py-1 text-xs font-medium text-foreground hover:bg-accent"
          onClick={() => useTerminalUiStateStore.getState().setTerminalOpen(threadRef, false)}
        >
          {webT("remote.terminal.close")}
        </button>
      </div>
    );
  }

  if (!cwd) return null;
  const launchLocations = new Map(summaries?.map((summary) => [summary.terminalId, { cwd: summary.cwd }]));
  const moveId = drawerIds.includes(layout.activeTerminalId) ? layout.activeTerminalId : null;
  return (
    <div hidden={!visible} ref={setRoot}>
      {visible && error && <div role="alert" className="px-3 py-1 text-xs text-destructive">{error}</div>}
      {visible && !error && (opening || !summaries) && (
        <div role="status" className="px-3 py-1 text-xs text-muted-foreground">
          {opening ? "Opening terminal…" : connection === "open" ? "Loading terminals…" : "Waiting for the host…"}
        </div>
      )}
      <ThreadTerminalDrawer
        threadRef={threadRef}
        threadId={threadId}
        cwd={cwd}
        visible={visible}
        height={layout.terminalHeight}
        composerHeight={composerHeight}
        terminalIds={drawerIds}
        activeTerminalId={layout.activeTerminalId}
        terminalGroups={layout.terminalGroups}
        activeTerminalGroupId={layout.activeTerminalGroupId}
        onSplitTerminal={() => launch("horizontal")}
        onSplitTerminalVertical={() => launch("vertical")}
        onNewTerminal={() => launch()}
        splitShortcutLabel={splitShortcutLabel}
        splitVerticalShortcutLabel={splitVerticalShortcutLabel}
        newShortcutLabel={newShortcutLabel}
        closeShortcutLabel={closeShortcutLabel}
        keybindings={keybindings}
        onActiveTerminalChange={(id) => {
          useTerminalUiStateStore.getState().setActiveTerminal(threadRef, id);
          if (visible) focusTerminal(threadRef, id);
        }}
        onCloseTerminal={(id) => close(id)}
        onHeightChange={(height) => useTerminalUiStateStore.getState().setTerminalHeight(threadRef, height)}
        onAddTerminalContext={onAddTerminalContext}
        terminalLabelsById={labels}
        terminalLaunchLocationsById={launchLocations}
      />
      {visible && moveId !== null && (
        <TerminalMoveAction root={root} sidebar={drawerIds.length > 1} to="panel" onMove={() => moveDrawerTerminalToPanel(threadRef, moveId)} />
      )}
      {/* P3-T TUI hand-off: opens the thread's session in its CLI as a new drawer terminal (goat2/terminal/tuiHandoff.tsx). */}
      {visible && <TuiHandoffAction root={root} sidebar={drawerIds.length > 1} threadId={threadId} />}
    </div>
  );
}

export interface PersistentThreadTerminalPanelProps {
  readonly threadRef: ScopedThreadRef;
  readonly threadId: ThreadId;
  readonly surface: Extract<RightPanelSurface, { kind: "terminal" }>;
  /** The thread's workspace folder: where the tab's new terminals start. */
  readonly cwd: string;
  /** The panel is open and this tab is its active surface (hidden: no painting, v1 :399). */
  readonly visible: boolean;
  readonly keybindings: ResolvedKeybindingsConfig;
  readonly splitShortcutLabel?: string | undefined;
  readonly splitVerticalShortcutLabel?: string | undefined;
  readonly newShortcutLabel?: string | undefined;
  readonly closeShortcutLabel?: string | undefined;
  readonly onAddTerminalContext?: ((selection: TerminalContextSelection) => void) | undefined;
}

/** A right-panel terminal tab (v1 PersistentThreadTerminalPanel + usePanelTerminalActions.ts): the lifted drawer in
 * panel mode over the tab's terminal ids, which the thread's registry keeps listed and watched. */
export function PersistentThreadTerminalPanel({
  threadRef, threadId, surface, cwd, visible, keybindings,
  splitShortcutLabel, splitVerticalShortcutLabel, newShortcutLabel, closeShortcutLabel,
  onAddTerminalContext,
}: PersistentThreadTerminalPanelProps) {
  const client = useClient();
  const webT = useWebT();
  const remoteMachine = useHostSelector((snapshot) => snapshot.state.cards[threadId]?.machine ?? null);
  const isRemote = remoteMachine !== null;
  // Never acquire, list, open, or keep alive local PTYs for a remote thread.
  const { registry, state: terminals } = useThreadTerminals(client, isRemote ? null : threadId);
  useReconcilePanelTerminals(threadRef, terminals.summaries);
  const error = terminals.listError ?? terminals.errors.panel;
  const labels = labelsOf(terminals.summaries);
  // Until the host's list answers, the tab draws nothing rather than a terminal the host may no longer have.
  const terminalIds = surface.terminalIds.filter((id) => labels.has(id));
  const activeTerminalId = terminalIds.includes(surface.activeTerminalId) ? surface.activeTerminalId : (terminalIds[0] ?? "");
  const [root, setRoot] = useState<HTMLDivElement | null>(null);
  const owner = `panel:${surface.id}:${useId()}`;
  // The tab's terminals keep their host watch while it is mounted, finished ones included (a tab never adopts).
  const keptKey = isRemote ? "" : surface.terminalIds.join("\0");
  useLayoutEffect(() => registry?.keep(owner, keptKey === "" ? [] : keptKey.split("\0")), [registry, owner, keptKey]);
  const shownKey = visible && !isRemote ? terminalIds.join("\0") : "";
  useLayoutEffect(() => {
    setTerminalsVisible(threadId, owner, shownKey === "" ? [] : shownKey.split("\0"));
    return () => setTerminalsVisible(threadId, owner, []);
  }, [threadId, owner, shownKey]);

  const place = (direction?: "horizontal" | "vertical") => {
    if (isRemote) return;
    if (direction && terminalIds.length >= MAX_TERMINALS_PER_GROUP) return;
    void registry?.launch(cwd, "panel", ({ terminalId }) => {
      const store = useRightPanelStore.getState();
      if (direction) store.splitTerminal(threadRef, surface.id, terminalId, direction);
      else store.openTerminal(threadRef, terminalId);
      focusTerminal(threadRef, terminalId);
    });
  };
  const close = (terminalId: string) => {
    if (isRemote) return;
    void registry?.close(terminalId, "panel", () => {
      useTerminalUiStateStore.getState().closeTerminal(threadRef, terminalId);
      useRightPanelStore.getState().closeTerminal(threadRef, surface.id, terminalId);
      focusActivePanelTerminal(threadRef);
    });
  };
  useTerminalChords("right-panel", visible && !isRemote, keybindings, {
    split: (direction) => place(direction),
    create: () => place(),
    close: () => {
      const label = labels.get(activeTerminalId);
      if (label) void confirmTerminalClose([label]).then((confirmed) => { if (confirmed) close(activeTerminalId); });
    },
  });

  if (isRemote) {
    const machine = remoteMachine.name.trim() || remoteMachine.nodeId.trim() || webT("remote.fallbackMachine");
    return (
      <div data-panel-terminal={surface.id} className="flex min-h-0 flex-1 flex-col items-center justify-center p-6 text-center">
        {visible && (
          <div role="status" data-remote-terminal-unavailable="" className="flex max-w-sm flex-col gap-1.5">
            <div className="text-sm font-medium text-foreground">{webT("remote.terminal.title", { machine })}</div>
            <div className="text-xs text-muted-foreground">{webT("remote.terminal.detail", { machine })}</div>
          </div>
        )}
      </div>
    );
  }

  const launchLocations = new Map(terminals.summaries?.map((summary) => [summary.terminalId, { cwd: summary.cwd }]));
  return (
    <div ref={setRoot} data-panel-terminal={surface.id} className="flex min-h-0 flex-1 flex-col">
      {visible && error && <div role="alert" className="px-3 py-1 text-xs text-destructive">{error}</div>}
      {terminals.summaries && (
        <ThreadTerminalDrawer
          mode="panel"
          visible={visible}
          threadRef={threadRef}
          threadId={threadId}
          cwd={cwd}
          height={0}
          terminalIds={terminalIds}
          activeTerminalId={activeTerminalId}
          terminalGroups={[{
            id: surface.id,
            terminalIds,
            ...(surface.splitDirection === "vertical" ? { splitDirection: "vertical" as const } : {}),
          }]}
          activeTerminalGroupId={surface.id}
          onSplitTerminal={() => place("horizontal")}
          onSplitTerminalVertical={() => place("vertical")}
          onNewTerminal={() => place()}
          splitShortcutLabel={splitShortcutLabel}
          splitVerticalShortcutLabel={splitVerticalShortcutLabel}
          newShortcutLabel={newShortcutLabel}
          closeShortcutLabel={closeShortcutLabel}
          onActiveTerminalChange={(terminalId) => {
            useRightPanelStore.getState().activateTerminal(threadRef, surface.id, terminalId);
            focusTerminal(threadRef, terminalId);
          }}
          onCloseTerminal={(terminalId) => close(terminalId)}
          onHeightChange={() => undefined}
          onAddTerminalContext={onAddTerminalContext}
          terminalLabelsById={labels}
          terminalLaunchLocationsById={launchLocations}
          keybindings={keybindings}
        />
      )}
      {visible && activeTerminalId !== "" && (
        <TerminalMoveAction root={root} sidebar={terminalIds.length > 1} to="drawer"
          onMove={() => movePanelTerminalToDrawer(threadRef, surface.id, activeTerminalId)} />
      )}
    </div>
  );
}
