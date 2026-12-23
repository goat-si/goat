// The Terminals workspace (lane T2): a rail destination of its own, separate from Threads. Its sidebar lists every
// terminal this window knows (status first, grouped by machine) and opens shells on this machine or any machine the
// host reaches; its main well is a tabbed split-pane stage of terminals and nothing else. Terminals stay thread-scoped
// on the host (terminal_open needs a thread), so a new shell opens inside the newest thread working in the chosen
// folder, and the same PTY is still reachable from that thread's drawer and the Threads sidebar's TERMINALS dock.
import "../i18n/groups/terminals.ts";
import { useState, type ReactNode } from "react";
import { decideRemoteSpawn, effectiveWritableThreadCwd, isMissingFolderError, splitCwd, type MuxPaneDirection, type TerminalHostReach } from "@goat2/client";
import {
  closeMuxTerminal,
  confirmMuxTerminalClose,
  focusMuxTerminal,
  launchMuxTerminalDetailed,
  refreshTerminalWatch,
  setTerminalManualTitle,
  shortcutActionToast,
  terminalRuntimeOf,
  useActiveTerminalThreadIds,
  useDrawerTerminalThreadIds,
  useMuxTerminalRows,
  useTerminalRuntimeRevision,
} from "../surfaces.ts";
import * as P from "../paper/parts.tsx";
import type { HostClient } from "../host/client.ts";
import type { UiState } from "../ui-state/uiState.ts";
import { installTerminalHost } from "../state/terminal.ts";
import { machineOnline } from "../fleet/machineState.ts";
import { useFleetFeed } from "../fleet/useFleetFeed.ts";
import { useClient, useHostSelector } from "../host/HostProvider.tsx";
import { threadKeyParts } from "../host/threadIdentity.ts";
import { useWebT } from "../i18n/index.ts";
import { useLatestRef, useStableCallback } from "../lib/useLatest.ts";
import { focusInto } from "../split/focusInto.ts";
import { matchPaneChord } from "../split/paneChords.ts";
import { matchTerminalsChord, terminalsChordLabel } from "./terminalsKeys.ts";
import { TerminalGlyph } from "../mux/muxIcons.tsx";
import { buildTerminalItem, terminalItemKey, type TerminalItem, type TerminalMachine } from "./terminalItems.ts";
import type { TerminalLocation } from "./terminalLocations.ts";
import { terminalProtocolOf } from "./terminalProtocol.ts";
import { TerminalLauncher } from "./TerminalLauncher.tsx";
import { TerminalsSidebar } from "./TerminalsSidebar.tsx";
import { TerminalsStage, type StageActions } from "./TerminalsStage.tsx";
import { terminalsStore, useTerminalsWorkspace } from "./terminalsStore.ts";
import {
  activateTab,
  activeTab,
  canOpenTerminal,
  canSplit,
  closeTab,
  equalizeTab,
  focusPaneIn,
  locateTerminal,
  movePaneFocusIn,
  newLauncherTab,
  openTerminal,
  paneOf,
  panesOf,
  pruneWorkspace,
  refOfContent,
  removePane,
  renameTab,
  replaceTerminal,
  resizeSplit,
  shownTerminals,
  splitWith,
  TERMINALS_MAX_TABS,
  toggleZoom,
  type OpenOutcome,
  type TerminalRef,
  type TerminalsWorkspaceState,
} from "./terminalsWorkspace.ts";

export interface TerminalsModeProps {
  readonly top: ReactNode;
  readonly rail: ReactNode;
  /** The workspace's sidebar frame (resizable, or an overlay on narrow windows); null while the sidebar is closed. */
  readonly wrapSidebar: ((content: ReactNode) => ReactNode) | null;
  /** The workspace's ui-state setter: a pane's Open chat goes to its owner thread in Threads. */
  readonly setUi: (patch: Partial<UiState>) => void;
}

function sortedUnique(keys: ReadonlyArray<string>): string[] {
  return [...new Set(keys.filter((key) => key !== ""))].sort();
}

function platformOf(): string {
  return typeof navigator === "undefined" ? "" : navigator.platform;
}

interface FleetMachines {
  readonly known: boolean;
  readonly online: ReadonlySet<string>;
  readonly offline: ReadonlySet<string>;
}

const UNKNOWN_FLEET: FleetMachines = { known: false, online: new Set(), offline: new Set() };

/** How reachable a terminal's machine is: this window's host connection, then for another machine the fleet's word
 * (the Threads multiplexer's rule, mux/terminalHostReach.ts): an offline machine refuses, nothing falls back here. */
function hostReach(connection: "connecting" | "open" | "closed", nodeId: string | null, fleet: FleetMachines): TerminalHostReach {
  if (connection !== "open") return "reconnecting";
  if (nodeId === null) return "online";
  if (!fleet.known) return "waking";
  return fleet.online.has(nodeId) ? "online" : "offline";
}

const isRemoteConfinementError = (error: string | null | undefined) => /does not belong|outside|not allowed/i.test(error ?? "");

type MovePane = (tabId: string, paneId: string, kind: "focus" | "swap", direction: MuxPaneDirection) => void;

/** The workspace chords: Cmd/Ctrl+D and +Shift+D split, +Shift+Enter zooms, +W closes, +Option+T opens a tab. */
function handleWorkspaceKey(event: KeyboardEvent, platform: string, state: TerminalsWorkspaceState, run: StageActions, movePane: MovePane): void {
  if (event.defaultPrevented) return;
  const target = event.target instanceof Element ? event.target : null;
  // The pane chords act on the tab's focused pane from the store, so they still work when a swap left the page's focus
  // on the body for a moment.
  const chord = matchPaneChord(event, platform);
  if (chord !== null) {
    const shown = activeTab(state);
    // One pane has no neighbour and nothing to even out: its shell keeps the keys.
    if (!shown || panesOf(shown.layout.root).length < 2 || (target !== document.body && target?.closest("[data-terminals-workspace]") == null)) return;
    if (chord.kind === "equalize") run.equalize(shown.id);
    else movePane(shown.id, shown.layout.focusedPaneId, chord.kind, chord.direction);
    event.preventDefault();
    event.stopImmediatePropagation();
    return;
  }
  const shortcut = matchTerminalsChord(event, platform);
  if (shortcut === null) return;
  const inWorkspace = target?.closest("[data-terminals-workspace]") != null || target === document.body;
  if (!inWorkspace) return;
  const current = activeTab(state);
  const inStage = target?.closest("[data-terminals-stage]") != null;
  let handled = false;
  if (shortcut === "newTerminal") { run.newTab(); handled = true; }
  else if (current && inStage) {
    const paneId = target?.closest<HTMLElement>("[data-terminals-pane]")?.dataset.terminalsPane ?? current.layout.focusedPaneId;
    if (shortcut === "splitRight" || shortcut === "splitDown") {
      const pane = paneOf(current.layout, paneId);
      if (pane && refOfContent(pane.content)) { run.split(current.id, paneId, shortcut === "splitRight" ? "right" : "down"); handled = true; }
    } else if (shortcut === "zoom") { run.toggleZoom(current.id, paneId); handled = true; }
    else if (shortcut === "closePane") { run.closePane(current.id, paneId); handled = true; }
  }
  if (!handled) return;
  event.preventDefault();
  event.stopImmediatePropagation();
}

export function TerminalsMode(props: TerminalsModeProps) {
  const t = useWebT();
  const client = useClient();
  const store = terminalsStore();
  const stored = useTerminalsWorkspace(store);
  const platform = platformOf();
  // Terminal surfaces attach through the host this window talks to; Threads installs it with its drawer
  // (V1ThreadTerminal), and this workspace has no drawer, so it installs it itself before any pane mounts.
  const [hostReady, setHostReady] = useState<HostClient | null>(null);
  const connection = useHostSelector((s) => s.connection, Object.is);
  const fleetFeed = useFleetFeed();
  const fleet: FleetMachines = fleetFeed.snapshot
    ? {
        known: true,
        online: new Set(fleetFeed.snapshot.machines.filter((m) => machineOnline(m.status)).map((m) => m.status.machine.nodeId)),
        offline: new Set(fleetFeed.snapshot.machines.filter((m) => !machineOnline(m.status)).map((m) => m.status.machine.nodeId)),
      }
    : UNKNOWN_FLEET;
  const activeThreads = useActiveTerminalThreadIds();
  const drawerThreads = useDrawerTerminalThreadIds();
  const storedShown = shownTerminals(stored);
  const threadIds = sortedUnique([...stored.owners, ...storedShown.map((entry) => entry.ref.threadKey), ...activeThreads, ...drawerThreads]);
  const terminals = useMuxTerminalRows(threadIds);
  useTerminalRuntimeRevision();
  const localName = t("mux.terminals.thisMachine");

  const cardOf = (threadKey: string) => client.getSnapshot().state.cards[threadKey] ?? null;
  const machineOf = (threadKey: string): TerminalMachine => {
    const nodeId = threadKeyParts(threadKey)?.nodeId ?? null;
    if (nodeId === null) return { id: "local", name: localName, offline: false };
    return { id: nodeId, name: cardOf(threadKey)?.machine?.name || nodeId, offline: fleet.offline.has(nodeId) };
  };
  const reachOf = (threadKey: string): TerminalHostReach => hostReach(connection, threadKeyParts(threadKey)?.nodeId ?? null, fleet);

  // Restart reconcile: a pane whose terminal its thread's host list no longer has goes (a remote one only once its
  // machine is known online), and owner threads with no terminal left stop being watched. The pruned layout is what
  // renders now; the store takes it right after this render (no effect hook, idempotent).
  const present = new Set(terminals.rows.map((row) => terminalItemKey(row.threadId, row.terminalId)));
  const prune = (state: typeof stored) => pruneWorkspace(
    state,
    (ref) => {
      if (!terminals.listed.has(ref.threadKey)) return null;
      const nodeId = threadKeyParts(ref.threadKey)?.nodeId ?? null;
      if (nodeId !== null && !(fleet.known && fleet.online.has(nodeId))) return null;
      return present.has(terminalItemKey(ref.threadKey, ref.terminalId));
    },
    (key) => (terminals.listed.has(key) ? terminals.rows.some((row) => row.threadId === key) : null),
  );
  const workspace = prune(stored);
  if (workspace !== stored) queueMicrotask(() => store.update(prune));
  const shown = workspace === stored ? storedShown : shownTerminals(workspace);

  const items: TerminalItem[] = terminals.rows.map((row) => buildTerminalItem({
    row,
    runtime: terminalRuntimeOf(row.threadId, row.terminalId),
    protocol: terminalProtocolOf(row.threadId, row.terminalId),
    machine: machineOf(row.threadId),
    ownerTitle: cardOf(row.threadId)?.title ?? "",
  }));
  const byKey = new Map(items.map((item) => [item.key, item]));
  const itemOf = (ref: Pick<TerminalRef, "threadKey" | "terminalId">) => byKey.get(terminalItemKey(ref.threadKey, ref.terminalId)) ?? null;
  const tab = activeTab(workspace);
  const focusedPane = tab ? paneOf(tab.layout, tab.layout.focusedPaneId) : null;
  const focusedRef = focusedPane ? refOfContent(focusedPane.content) : null;
  const shownKeys = new Set(shown.map((entry) => terminalItemKey(entry.ref.threadKey, entry.ref.terminalId)));

  /** Opens a PTY in the owner thread, in folder when it still exists (else the thread's own folder). */
  const spawn = async (ownerKey: string, folder: string | null): Promise<TerminalRef | null> => {
    const machine = machineOf(ownerKey);
    const decision = decideRemoteSpawn(reachOf(ownerKey));
    if (decision.action === "refuse") { shortcutActionToast("error", t("mux.terminal.hostOffline", { machine: machine.name })); return null; }
    if (decision.action === "wait") { shortcutActionToast("info", t("terminals.spawn.unreachable", { machine: machine.name })); return null; }
    // The owner's folder as the drawer sees it now: a worktree that is preparing, failed or legacy opens nothing.
    const writable = effectiveWritableThreadCwd(cardOf(ownerKey));
    if (writable.disabledReason !== null || writable.cwd === null) {
      shortcutActionToast("error", t("mux.quickTerminal.failed"), writable.disabledReason ?? undefined);
      return null;
    }
    let opened = await launchMuxTerminalDetailed(client, ownerKey, folder ?? writable.cwd);
    if (!opened.ok && folder !== null && folder !== writable.cwd && (isMissingFolderError(opened.error) || isRemoteConfinementError(opened.error))) {
      opened = await launchMuxTerminalDetailed(client, ownerKey, writable.cwd);
    }
    if (!opened.ok) { shortcutActionToast("error", t("mux.quickTerminal.failed"), opened.error ?? undefined); return null; }
    return { threadKey: ownerKey, terminalId: opened.terminalId, machineId: machine.id, cwd: opened.cwd || folder || writable.cwd };
  };

  const show = (ref: TerminalRef) => {
    const box: { outcome: OpenOutcome } = { outcome: "focused" };
    store.update((state) => {
      const result = openTerminal(state, ref);
      box.outcome = result.outcome;
      return result.state;
    });
    // At the tab cap the terminal stays listed in the sidebar (its owner stays watched) and opens from there later.
    if (box.outcome === "tab_cap") { shortcutActionToast("info", t("terminals.tabs.full")); return; }
    focusMuxTerminal(ref.threadKey, ref.terminalId);
  };

  const openLocation = async (location: TerminalLocation) => {
    if (!canOpenTerminal(latest.current.workspace)) { shortcutActionToast("info", t("terminals.tabs.full")); return; }
    const ref = await spawn(location.ownerKey, location.cwd);
    if (ref) show(ref);
  };

  const confirmEnd = async (ref: TerminalRef): Promise<boolean> => {
    const runtime = terminalRuntimeOf(ref.threadKey, ref.terminalId);
    const item = itemOf(ref);
    // A disconnected PTY returns to "starting" while its process can still be live, so only an exit skips the question.
    return runtime.status === "exited" || item?.live === false || await confirmMuxTerminalClose(item?.title ?? t("mux.pane.terminal"));
  };

  /** Ends a terminal and removes every pane that shows it. */
  const endTerminal = async (ref: TerminalRef) => {
    if (!(await confirmEnd(ref))) return;
    const closed = await closeMuxTerminal(client, ref.threadKey, ref.terminalId);
    if (!closed) { shortcutActionToast("error", t("mux.quickTerminal.failed")); return; }
    store.update((state) => {
      const at = locateTerminal(state, ref);
      return at ? removePane(state, at.tabId, at.paneId) : state;
    });
  };

  const latest = useLatestRef({ workspace, itemOf });
  const actions: StageActions = {
    activateTab: (tabId) => store.update((state) => activateTab(state, tabId)),
    newTab: () => {
      if (workspace.tabs.length >= TERMINALS_MAX_TABS) { shortcutActionToast("info", t("terminals.tabs.full")); return; }
      store.update(newLauncherTab);
    },
    closeTab: (tabId) => store.update((state) => closeTab(state, tabId)),
    renameTab: (tabId, title) => store.update((state) => renameTab(state, tabId, title)),
    focusPane: (tabId, paneId) => store.update((state) => focusPaneIn(state, tabId, paneId)),
    toggleZoom: (tabId, paneId) => store.update((state) => toggleZoom(state, tabId, paneId)),
    equalize: (tabId) => store.update((state) => equalizeTab(state, tabId)),
    resize: (tabId, splitId, weights) => store.update((state) => resizeSplit(state, tabId, splitId, weights)),
    split: (tabId, paneId, direction) => {
      const target = latest.current.workspace.tabs.find((candidate) => candidate.id === tabId);
      const pane = target ? paneOf(target.layout, paneId) : null;
      const ref = pane ? refOfContent(pane.content) : null;
      if (!target || !ref) return;
      if (!canSplit(target)) { shortcutActionToast("info", t("terminals.split.full")); return; }
      const folder = splitCwd(terminalRuntimeOf(ref.threadKey, ref.terminalId).cwd, ref.cwd);
      void spawn(ref.threadKey, folder === "~" ? null : folder).then((next) => {
        if (!next) return;
        const box = { ok: false };
        store.update((state) => {
          const result = splitWith(state, tabId, paneId, direction, next);
          box.ok = result.ok;
          return result.state;
        });
        // The pane went away while the shell started: show the new shell in its own tab instead of losing it.
        if (!box.ok) show(next);
        else focusMuxTerminal(next.threadKey, next.terminalId);
      });
    },
    closePane: (tabId, paneId) => {
      const target = latest.current.workspace.tabs.find((candidate) => candidate.id === tabId);
      const pane = target ? paneOf(target.layout, paneId) : null;
      const ref = pane ? refOfContent(pane.content) : null;
      if (!ref) { store.update((state) => removePane(state, tabId, paneId)); return; }
      void endTerminal(ref);
    },
    restart: (ref) => {
      void (async () => {
        // A PTY that has not exited (an attach error or a reconnect can hide a live process) ends only when confirmed.
        if (!(await confirmEnd(ref))) return;
        const folder = splitCwd(terminalRuntimeOf(ref.threadKey, ref.terminalId).cwd, ref.cwd);
        const next = await spawn(ref.threadKey, folder === "~" ? null : folder);
        if (!next) return;
        // The pane may have closed while the shell started: the new shell then gets its own tab instead of vanishing.
        if (locateTerminal(latest.current.workspace, ref)) {
          store.update((state) => replaceTerminal(state, ref, next));
          focusMuxTerminal(next.threadKey, next.terminalId);
        } else show(next);
        void closeMuxTerminal(client, ref.threadKey, ref.terminalId);
      })();
    },
    retry: (ref) => refreshTerminalWatch(ref.threadKey, ref.terminalId),
    renameTerminal: (ref, title) => setTerminalManualTitle(ref.threadKey, ref.terminalId, title),
    openChat: (ref) => props.setUi({ mode: "threads", threadId: ref.threadKey }),
  };
  const actionsRef = useLatestRef(actions);

  // One subscription for the workspace's life, from its root's ref (no effect hook): the terminal host, and the window
  // keydown listener (capture phase, so a terminal never sees a chord the workspace handles).
  // The host client is fixed for a mounted workspace (HostProvider remounts the app for another host).
  const movePane = useStableCallback((...[tabId, paneId, kind, direction]: Parameters<MovePane>): void => {
    store.update((state) => movePaneFocusIn(state, tabId, paneId, kind, direction));
    // One frame later the layout is drawn: a swapped pane has mounted again in its new place and can take the keyboard.
    requestAnimationFrame(() => {
      const shown = activeTab(latest.current.workspace);
      const pane = shown ? paneOf(shown.layout, shown.layout.focusedPaneId) : null;
      const ref = pane ? refOfContent(pane.content) : null;
      if (pane) focusInto(() => document.querySelector("[data-terminals-pane=\"" + pane.id + "\"]"), () => { if (ref) focusMuxTerminal(ref.threadKey, ref.terminalId); });
    });
  });
  const attachWorkspace = useStableCallback((node: HTMLDivElement | null) => {
    if (!node) return;
    const stop = installTerminalHost(client);
    setHostReady(client);
    const onKey = (event: KeyboardEvent) => handleWorkspaceKey(event, platformOf(), latest.current.workspace, actionsRef.current, movePane);
    window.addEventListener("keydown", onKey, true);
    return () => {
      window.removeEventListener("keydown", onKey, true);
      stop();
      setHostReady(null);
    };
  });

  const newShortcut = terminalsChordLabel("newTerminal", platform);
  const running = items.filter((item) => item.live && !shownKeys.has(item.key));
  const launcher = (titled = true) => (
    <TerminalLauncher variant="pane" titled={titled} running={running} localName={localName} onOpenTerminal={(item) => show(item.ref)} onOpenLocation={(location) => { void openLocation(location); }} />
  );
  const empty = (
    <div className="goat-terminals-empty" data-terminals-empty="">
      <div className="goat-terminals-empty-head">
        <span className="goat-terminals-empty-icon"><TerminalGlyph size={20} /></span>
        <p className="goat-terminals-empty-title">{t("terminals.empty.title")}</p>
        <p className="goat-terminals-empty-body">{t("terminals.empty.body")}</p>
      </div>
      {launcher(false)}
    </div>
  );
  const sidebarContent = (
    <TerminalsSidebar
      items={items}
      selectedKey={focusedRef ? terminalItemKey(focusedRef.threadKey, focusedRef.terminalId) : null}
      newShortcut={newShortcut}
      localName={localName}
      onOpen={(item) => show(item.ref)}
      onRename={(item, title) => setTerminalManualTitle(item.ref.threadKey, item.ref.terminalId, title)}
      onClose={(item) => { void endTerminal(item.ref); }}
      onOpenLocation={(location) => { void openLocation(location); }}
    />
  );
  const main = (
    <div className="goat-terminals-workspace" data-terminals-workspace="" data-workspace-row="" ref={attachWorkspace}>
      {hostReady === client ? <TerminalsStage
        workspace={workspace}
        platform={platform}
        itemOf={itemOf}
        reachOf={(ref) => reachOf(ref.threadKey)}
        machineNameOf={(ref) => machineOf(ref.threadKey).name}
        actions={actions}
        launcher={() => launcher()}
        empty={empty}
      /> : null}
    </div>
  );
  return <P.Frame top={props.top} rail={props.rail} sidebar={props.wrapSidebar ? props.wrapSidebar(sidebarContent) : null} main={main} />;
}
