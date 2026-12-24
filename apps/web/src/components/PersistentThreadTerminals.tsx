import { HostErrorText } from "../i18n/HostErrorText";
import { useMuxHeldTerminalKey } from "../mux/muxHeldTerminals";
import { useWebT } from "../i18n/index.ts";
import { findThreadCard } from "../host/threadIdentity.ts";
import { effectiveWritableThreadCwd } from "../host/threadCwd.ts";
// v1 ChatTerminalDrawers' per-thread mount. GOAT 2 opens terminals explicitly
// and places the IDs returned by the host in v1's persisted drawer layout.
// P3-T panel move: the thread's terminal list, opens and closes live in the thread's registry
// (seam/state/threadTerminals.ts), shared with the right-panel terminal tabs (PersistentThreadTerminalPanel below,
// v1 PersistentThreadTerminals.tsx:261-412). The drawer shows only the terminals no panel tab holds (v1 :123-129) and
// offers "Move terminal to right panel" for its active terminal; a panel tab offers "Move terminal to drawer".
// Each place shows its own open and close failures (and both the list failure); terminal tabs drop terminals the host
// no longer lists (useReconcilePanelTerminals).
import type { ScopedThreadRef, ThreadId, ResolvedKeybindingsConfig } from "@goat2/contracts";
import { useEffect, useEffectEvent, useId, useLayoutEffect, useRef, useState } from "react";
import { useCardsSelector, useClient, useHostSelector } from "../host/HostProvider.tsx";
import { useWindowListener } from "../hooks/useGlobalListener.ts";
import type { TerminalSummary } from "../host/wire.ts";
import { isImeComposingEvent } from "../ui-state/ime.ts";
import ThreadTerminalDrawer from "./ThreadTerminalDrawer";
import {
  isTerminalCloseShortcut, isTerminalNewShortcut, isTerminalSplitShortcut, isTerminalSplitVerticalShortcut,
} from "../keybindings";
import { confirmTerminalClose } from "../lib/terminalCloseConfirm";
import {
  focusActiveDrawerTerminal, focusActivePanelTerminal, focusTerminal, getTerminalFocusOwner, type TerminalFocusOwner,
} from "../lib/terminalFocus";
import { type TerminalContextSelection } from "../lib/terminalContext";
import { useRightPanelStore, type RightPanelSurface } from "../rightPanelStore";
import { selectThreadTerminalUiState, useTerminalUiStateStore } from "../terminalUiStateStore";
import { MAX_TERMINALS_PER_GROUP } from "../types";
import { setTerminalsVisible } from "../state/terminal";
import { adoptDrawerTerminalIds, terminalLabelsOf as labelsOf, useThreadTerminals } from "../state/threadTerminals";
import "../terminal/terminalPanel.css";
import {
  TerminalMoveAction, moveDrawerTerminalToPanel, movePanelTerminalToDrawer, usePanelTerminalIds, useReconcilePanelTerminals,
} from "../terminal/terminalMove";
import { TuiHandoffAction } from "../terminal/tuiHandoff";
import { splitCwd } from "@goat2/client";
import { terminalRuntime } from "../terminal/terminalRuntime";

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

/** `owner` keeps the host watch of `terminalIds` while mounted; the same ids in a new array keep it without a new watch. */
function useKeptTerminals(registry: ReturnType<typeof useThreadTerminals>["registry"], owner: string, terminalIds: ReadonlyArray<string>) {
  const keptKey = terminalIds.join("\0");
  useLayoutEffect(() => registry?.keep(owner, keptKey === "" ? [] : keptKey.split("\0")), [registry, owner, keptKey]);
}

const currentLayout = (threadRef: ScopedThreadRef) =>
  selectThreadTerminalUiState(useTerminalUiStateStore.getState().terminalUiStateByThreadKey, threadRef);

/** v1's split / new / close chords for the focused terminal's owner (v1 useChatTerminalActions.ts:347-372). */
function useTerminalChords(owner: TerminalFocusOwner, enabled: boolean, keybindings: ResolvedKeybindingsConfig, actions: {
  split: (direction: "horizontal" | "vertical") => void; create: () => void; close: () => void;
}) {
  useWindowListener("keydown", (event) => {
    if (event.repeat || isImeComposingEvent(event) || getTerminalFocusOwner() !== owner) return;
    // A Space terminal pane (MUX-3): the multiplexer splits it into a new pane and Cmd+W detaches the pane. A chat
    // pane's own drawer keeps v1's chords.
    if (document.activeElement?.closest("[data-mux-pane-kind]")?.getAttribute("data-mux-pane-kind") === "terminal") return;
    const options = { context: { terminalOpen: true, terminalFocus: true } };
    if (isTerminalSplitShortcut(event, keybindings, options)) actions.split("horizontal");
    else if (isTerminalSplitVerticalShortcut(event, keybindings, options)) actions.split("vertical");
    else if (isTerminalNewShortcut(event, keybindings, options)) actions.create();
    else if (isTerminalCloseShortcut(event, keybindings, options)) actions.close();
    else return;
    event.preventDefault();
  }, { capture: true, enabled });
}

export function PersistentThreadTerminalDrawer({
  threadRef, threadId, active, composerHeight, launchContext, keybindings,
  splitShortcutLabel, splitVerticalShortcutLabel, newShortcutLabel, closeShortcutLabel,
  onAddTerminalContext,
}: Props) {
  const t = useWebT();
  const client = useClient();
  const connection = useHostSelector((snapshot) => snapshot.connection);
  const threadCwd = useCardsSelector((snapshot) => effectiveWritableThreadCwd(findThreadCard(snapshot.state.cards, threadId)).cwd);
  const cwd = launchContext?.cwd ?? threadCwd;
  const layout = useTerminalUiStateStore((state) => selectThreadTerminalUiState(state.terminalUiStateByThreadKey, threadRef));
  const visible = active && layout.terminalOpen;
  const { registry, state: terminals } = useThreadTerminals(client, threadId);
  const { summaries, listRevision, opening } = terminals;
  const error = terminals.listError ?? terminals.errors.drawer;
  useReconcilePanelTerminals(threadRef, summaries);
  // MUX-2: a Space pane holds its terminal like a panel tab: the drawer neither draws nor adopts it.
  const muxHeldKey = useMuxHeldTerminalKey(threadId);
  const panelIds = new Set([...usePanelTerminalIds(threadRef), ...(muxHeldKey === "" ? [] : muxHeldKey.split("\0"))]);
  const labels = labelsOf(summaries);
  const drawerIds = layout.terminalIds.filter((id) => labels.has(id) && !panelIds.has(id));
  const [root, setRoot] = useState<HTMLDivElement | null>(null);
  const visibleRef = useRef(false);
  const autoOpen = useRef(true);

  const owner = `drawer:${useId()}`;
  const shownKey = visible ? drawerIds.join("\0") : "";
  useLayoutEffect(() => {
    visibleRef.current = visible;
    setTerminalsVisible(threadId, owner, shownKey === "" ? [] : shownKey.split("\0"));
    return () => {
      visibleRef.current = false;
      setTerminalsVisible(threadId, owner, []);
    };
  }, [threadId, owner, visible, shownKey]);

  const launch = (direction?: "horizontal" | "vertical") => {
    if (!cwd || !registry) return;
    const start = currentLayout(threadRef);
    const group = start.terminalGroups.find(({ id }) => id === start.activeTerminalGroupId);
    if (direction && group && group.terminalIds.length >= MAX_TERMINALS_PER_GROUP) return;
    // MUX-3: a split opens in the active terminal's verified OSC 7 folder (a nested ssh shell never moves it).
    const launchCwd = direction ? splitCwd(terminalRuntime.get(threadId, start.activeTerminalId).cwd, cwd) : cwd;
    void registry.launch(launchCwd, "drawer", (terminal) => {
      const store = useTerminalUiStateStore.getState();
      const wasOpen = currentLayout(threadRef).terminalOpen;
      if (direction && group) {
        // A click in a different group while the command was pending leaves the original split intact.
        const latestLayout = currentLayout(threadRef);
        const target = latestLayout.terminalGroups.find(({ id }) => id === group.id);
        if (target && target.terminalIds.length < MAX_TERMINALS_PER_GROUP) {
          const firstPane = target.terminalIds[0];
          if (firstPane !== undefined && latestLayout.activeTerminalGroupId !== target.id) store.setActiveTerminal(threadRef, firstPane);
          if (direction === "vertical") store.splitTerminalVertical(threadRef, terminal.terminalId);
          else store.splitTerminal(threadRef, terminal.terminalId);
        } else store.newTerminal(threadRef, terminal.terminalId);
      } else store.newTerminal(threadRef, terminal.terminalId);
      if (!wasOpen) store.setTerminalOpen(threadRef, false);
      if (visibleRef.current && currentLayout(threadRef).terminalOpen) focusTerminal(threadRef, terminal.terminalId);
    });
  };

  // The saved layout's terminals keep their host watch while the drawer is mounted, finished ones included.
  useKeptTerminals(registry, owner, layout.terminalIds);

  // The server owns the IDs. Keep v1's order and split layout for the IDs it still serves, minus the ones a panel tab
  // holds, and adopt only live terminals (adoptDrawerTerminalIds). Runs for each host list, also one the registry made
  // before this drawer mounted.
  const adoptList = useEffectEvent((next: ReadonlyArray<TerminalSummary>) => {
    const first = autoOpen.current;
    autoOpen.current = false;
    const ids = adoptDrawerTerminalIds(currentLayout(threadRef).terminalIds, next, panelIds);
    useTerminalUiStateStore.getState().reconcileTerminalIds(threadRef, ids);
    if (visible && first && ids.length === 0) launch();
    else if (visible && first) focusActiveDrawerTerminal(threadRef);
  });
  // summaries also changes with this client's own opens and closes; only a host list is adopted.
  const adoptLatest = useEffectEvent(() => { if (summaries) adoptList(summaries); });
  useEffect(() => { if (listRevision > 0) adoptLatest(); }, [listRevision]);

  const close = (terminalId: string) => {
    void registry?.close(terminalId, "drawer", () => {
      useTerminalUiStateStore.getState().closeTerminal(threadRef, terminalId);
      if (visibleRef.current) focusActiveDrawerTerminal(threadRef);
    });
  };

  useTerminalChords("drawer", visible, keybindings, {
    split: (direction) => launch(direction),
    create: () => launch(),
    close: () => {
      const id = layout.activeTerminalId;
      const label = id === null ? undefined : labels.get(id);
      if (id && label !== undefined) {
        void confirmTerminalClose([label]).then((confirmed) => {
          if (confirmed) close(id);
        });
      }
    },
  });

  if (!cwd) return null;
  const launchLocations = new Map(summaries?.map((summary) => [summary.terminalId, { cwd: summary.cwd }]));
  const moveId = drawerIds.includes(layout.activeTerminalId) ? layout.activeTerminalId : null;
  return (
    <div hidden={!visible} ref={setRoot}>
      {visible && error && <div role="alert" className="px-3 py-1 text-xs text-destructive-foreground"><HostErrorText message={error} /></div>}
      {visible && !error && (opening || !summaries) && (
        <div role="status" className="px-3 py-1 text-xs text-muted-foreground">
          {t(opening ? "terminal.opening" : connection === "open" ? "terminal.loading" : "terminal.waitingHost")}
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
  /** The standalone mux header owns the actions. This surface has no right-panel tab. */
  readonly standalone?: boolean;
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
  /** A Space pane is no right-panel tab: its split and new terminals go where the pane layout shows them. */
  readonly onSplitPane?: ((zone: "right" | "bottom") => void) | undefined;
  readonly onNewTerminal?: (() => void) | undefined;
}

/** A right-panel terminal tab (v1 PersistentThreadTerminalPanel + usePanelTerminalActions.ts): the lifted drawer in
 * panel mode over the tab's terminal ids, which the thread's registry keeps listed and watched. */
export function PersistentThreadTerminalPanel({
  threadRef, threadId, surface, cwd, visible, keybindings, standalone = false,
  splitShortcutLabel, splitVerticalShortcutLabel, newShortcutLabel, closeShortcutLabel,
  onAddTerminalContext, onSplitPane, onNewTerminal,
}: PersistentThreadTerminalPanelProps) {
  const client = useClient();
  const { registry, state: terminals } = useThreadTerminals(client, threadId);
  useReconcilePanelTerminals(threadRef, terminals.summaries);
  const error = terminals.listError ?? terminals.errors.panel;
  const labels = labelsOf(terminals.summaries);
  // Until the host's list answers, the tab draws nothing rather than a terminal the host may no longer have.
  const terminalIds = surface.terminalIds.filter((id) => labels.has(id));
  const activeTerminalId = terminalIds.includes(surface.activeTerminalId) ? surface.activeTerminalId : (terminalIds[0] ?? "");
  const [root, setRoot] = useState<HTMLDivElement | null>(null);
  const owner = `panel:${surface.id}:${useId()}`;
  // The tab's terminals keep their host watch while it is mounted, finished ones included (a tab never adopts).
  useKeptTerminals(registry, owner, surface.terminalIds);
  const shownKey = visible ? terminalIds.join("\0") : "";
  useLayoutEffect(() => {
    setTerminalsVisible(threadId, owner, shownKey === "" ? [] : shownKey.split("\0"));
    return () => setTerminalsVisible(threadId, owner, []);
  }, [threadId, owner, shownKey]);

  const place = (direction?: "horizontal" | "vertical") => {
    if (direction && onSplitPane) { onSplitPane(direction === "vertical" ? "bottom" : "right"); return; }
    if (!direction && onNewTerminal) { onNewTerminal(); return; }
    if (direction && terminalIds.length >= MAX_TERMINALS_PER_GROUP) return;
    const active = surface.activeTerminalId;
    const launchCwd = direction && active ? splitCwd(terminalRuntime.get(threadId, active).cwd, cwd) : cwd;
    void registry?.launch(launchCwd, "panel", ({ terminalId }) => {
      const store = useRightPanelStore.getState();
      if (direction) store.splitTerminal(threadRef, surface.id, terminalId, direction);
      else store.openTerminal(threadRef, terminalId);
      focusTerminal(threadRef, terminalId);
    });
  };
  const close = (terminalId: string) => {
    // MUX-3: a Space pane never closes an exited terminal by itself (v1 closes on exit); its bar offers Restart and Close.
    const status = terminalRuntime.get(threadId, terminalId).status;
    if (surface.id.startsWith("terminal:mux:") && (status === "exited" || status === "error")) return;
    void registry?.close(terminalId, "panel", () => {
      useTerminalUiStateStore.getState().closeTerminal(threadRef, terminalId);
      useRightPanelStore.getState().closeTerminal(threadRef, surface.id, terminalId);
      focusActivePanelTerminal(threadRef);
    });
  };
  useTerminalChords("right-panel", visible, keybindings, {
    split: (direction) => place(direction),
    create: () => place(),
    close: () => {
      const label = labels.get(activeTerminalId);
      if (label) void confirmTerminalClose([label]).then((confirmed) => { if (confirmed) close(activeTerminalId); });
    },
  });

  const launchLocations = new Map(terminals.summaries?.map((summary) => [summary.terminalId, { cwd: summary.cwd }]));
  return (
    <div ref={setRoot} data-panel-terminal={surface.id} className="flex min-h-0 flex-1 flex-col">
      {visible && error && <div role="alert" className="px-3 py-1 text-xs text-destructive-foreground"><HostErrorText message={error} /></div>}
      {terminals.summaries && (
        <ThreadTerminalDrawer
          mode="panel"
          standalone={standalone}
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
      {!standalone && visible && activeTerminalId !== "" && (
        <TerminalMoveAction root={root} sidebar={terminalIds.length > 1} to="drawer"
          onMove={() => movePanelTerminalToDrawer(threadRef, surface.id, activeTerminalId)} />
      )}
    </div>
  );
}
