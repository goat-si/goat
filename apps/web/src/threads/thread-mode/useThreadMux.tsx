// GOAT View Multiplexer on the thread screen (Part 7 P1-26, MUX-2): binds the Spaces store (apps/web/src/mux) to the open
// thread, the host's cards and terminals. The host model stays flat; this only arranges what it has.
import { useEffect, useState, useSyncExternalStore, type ReactNode } from "react";
import type { MachineRef } from "@goat2/contracts-rs";
import { terminalTitle as resolveTerminalTitle, fleetMachineOnline } from "@goat2/client";
import {
  launchMuxTerminal,
  focusMuxTerminal,
  shortcutActionToast,
  terminalRuntimeOf,
  useActiveTerminalThreadIds,
  useDrawerTerminalThreadIds,
  useMuxTerminalFolder,
  useMuxTerminalRows,
  useTerminalRuntimeRevision,
  type MuxTerminalRow,
} from "../../surfaces.ts";
import type { HostClient } from "../../host/client.ts";
import { useClient, useHostSelector } from "../../host/HostProvider.tsx";
import { remoteActionDetail } from "../../host/remoteAction.ts";
import { machineForNode, threadKeyParts } from "../../host/threadIdentity.ts";
import type { ThreadCard } from "../../host/wire.ts";
import { useWebT } from "../../i18n/index.ts";
import { useLatestRef } from "../../lib/useLatest.ts";
import { MuxStage, platformOf } from "../../mux/MuxStage.tsx";
import { muxShortcutLabel, paneShortcutHandlers } from "../../mux/muxShortcuts.ts";
import { newChatTerminalReady, resolveQuickTerminal, runNewChatTerminal, subscribeNewChatTerminalRunner } from "../../mux/newChatTerminal.ts";
import { QuickTerminalButton } from "../../mux/QuickTerminal.tsx";
import { SidebarTerminals, type TerminalMachine } from "../../mux/SidebarTerminals.tsx";
import { SpacesSection } from "../../mux/SpacesSection.tsx";
import { activeSpace, focusedEntity, spaceEntities, type MuxEntity } from "../../mux/spaces.ts";
import { spacesStore, useSpaces } from "../../mux/spacesStore.ts";
import { useMuxShortcuts } from "../../mux/useMuxShortcuts.ts";
import { useNarrowViewport } from "../../mux/useViewport.ts";
import { useLeaveSpaceOnOutsideOpen } from "../../mux/useLeaveSpace.ts";
import { paneProtectedFromPrune, UNKNOWN_FLEET, type FleetMachines } from "../../mux/fleetGuard.ts";
import { useMuxTerminals } from "../../mux/useMuxTerminals.tsx";
import { getMainComposer } from "../mainComposer.ts";
import type { UiState } from "../../ui-state/uiState.ts";

const chat = (threadKey: string): MuxEntity => ({ kind: "chat", threadKey });

function sortedUnique(keys: ReadonlyArray<string | null>): string[] {
  return [...new Set(keys.filter((key): key is string => key !== null && key !== ""))].sort();
}

function pickCards(cards: Readonly<Record<string, ThreadCard>>, keys: ReadonlyArray<string>): Readonly<Record<string, ThreadCard>> {
  const out: Record<string, ThreadCard> = {};
  for (const key of keys) {
    const card = cards[key];
    if (card) out[key] = card;
  }
  return out;
}

function sameCards(a: Readonly<Record<string, ThreadCard>>, b: Readonly<Record<string, ThreadCard>>): boolean {
  const keys = Object.keys(a);
  return keys.length === Object.keys(b).length && keys.every((key) => a[key] === b[key]);
}

/** The fleet's online and offline node ids, as one string ("" until the feed answers; unchanged sets re-render nothing). */
function useFleetKey(client: HostClient): string {
  const [key, setKey] = useState("");
  // ratchet-allow react-effect-hooks -- follows the host's fleet summary feed for which machines are online
  useEffect(() => {
    const watch = typeof client.watchFleetSummary === "function" ? client.watchFleetSummary.bind(client) : client.watchFleet.bind(client);
    return watch((feed) => {
      if (!feed.snapshot) return;
      const machines = feed.snapshot.machines;
      const ids = (online: boolean) => machines.filter((m) => fleetMachineOnline(m.status) === online).map((m) => m.status.machine.nodeId).sort().join(",");
      setKey("known|" + ids(true) + "|" + ids(false));
    });
  }, [client]);
  return key;
}

function fleetOf(key: string): FleetMachines {
  if (key === "") return UNKNOWN_FLEET;
  const [, online = "", offline = ""] = key.split("|");
  const set = (list: string) => new Set(list === "" ? [] : list.split(","));
  return { known: true, online: set(online), offline: set(offline) };
}

function basename(path: string): string {
  return path.replace(/[\\/]+$/, "").split(/[\\/]/).pop() ?? path;
}

/** A terminal row's title (MUX-3 §3.4): sticky rename > foreground program > OSC title > shell + live folder. The host
 * names no foreground program yet, so that step is empty; its own title stands in for an OSC title not seen in this
 * window (a reload) unless it only repeats the shell's name. */
export function muxTerminalTitle(row: MuxTerminalRow): string {
  const runtime = terminalRuntimeOf(row.threadId, row.terminalId);
  const shell = row.shell === null ? null : basename(row.shell);
  const hostTitle = row.hostTitle.trim();
  return resolveTerminalTitle({
    manualTitle: runtime.manualTitle,
    processName: null,
    oscTitle: runtime.oscTitle ?? (hostTitle !== "" && hostTitle !== shell && hostTitle !== row.shell ? hostTitle : null),
    shellName: row.shell,
    liveCwd: runtime.cwd.liveCwd ?? (row.cwd || null),
  }) || row.label;
}

export function useThreadMux({ ui, setUi, selectedKey, writableCwd, cardsSettled, renderChat, onShowTerminal }: {
  readonly ui: UiState;
  readonly setUi: (patch: Partial<UiState>) => void;
  readonly selectedKey: string | null;
  readonly writableCwd: string | null;
  readonly onShowTerminal?: (() => void) | undefined;
  readonly cardsSettled: boolean;
  /** A chat pane: the thread's column in split-pane mode (card null while it is still opening). */
  readonly renderChat: (threadKey: string, card: ThreadCard | null, pendingMachine: MachineRef | null, cards: Readonly<Record<string, ThreadCard>>, hidden: boolean) => ReactNode;
}) {
  const t = useWebT();
  const client = useClient();
  const store = spacesStore();
  const { spaces } = useSpaces(store);
  const narrow = useNarrowViewport();
  const platform = platformOf();
  const space = narrow ? null : activeSpace(spaces);
  // A single terminal belongs to this visit only. A same-thread sidebar click also clears it below.
  const [terminal, setTerminal] = useState<Extract<MuxEntity, { kind: "terminal" }> | null>(null);
  // Keep visited PTYs discoverable after the activity window expires, until the host lists no terminals.
  const [visited, setVisited] = useState<readonly string[]>([]);
  const spaceKeys = sortedUnique(spaces.spaces.flatMap((s) => spaceEntities(s).map((e) => e.threadKey)));
  const spaceCards = useHostSelector((s) => pickCards(s.state.cards, spaceKeys), sameCards);
  const activeTerminalThreads = useActiveTerminalThreadIds();
  const drawerThreads = useDrawerTerminalThreadIds();
  const terminalThreads = sortedUnique([...spaceKeys, ...visited, selectedKey, ...activeTerminalThreads, ...drawerThreads]);
  const terminals = useMuxTerminalRows(terminalThreads);
  const retained = visited.filter((key) => !terminals.listed.has(key) || terminals.rows.some((row) => row.threadId === key));
  if (retained.length !== visited.length) setVisited(retained);
  // An authoritative list can also lose this PTY from a close in another window.
  const gone = terminal && terminals.listed.has(terminal.threadKey) &&
    !terminals.rows.some((row) => row.threadId === terminal.threadKey && row.terminalId === terminal.terminalId);
  if (terminal && (space || ui.threadId !== terminal.threadKey || ui.nativeAgent || gone)) setTerminal(null);
  const fleetKey = useFleetKey(client);
  const fleet = fleetOf(fleetKey);
  const connection = useHostSelector((s) => s.connection, Object.is);
  // Titles and the idle fold read each terminal's runtime facts (OSC title, live folder, activity).
  useTerminalRuntimeRevision();
  const cardOf = (key: string): ThreadCard | null => spaceCards[key] ?? client.getSnapshot().state.cards[key] ?? null;
  const machineOf = (key: string): TerminalMachine => {
    const nodeId = threadKeyParts(key)?.nodeId ?? null;
    if (nodeId === null) return { id: "local", name: t("mux.terminals.thisMachine"), offline: false };
    return { id: nodeId, name: cardOf(key)?.machine?.name ?? nodeId, offline: fleet.offline.has(nodeId) };
  };
  const threadTitle = (key: string) => cardOf(key)?.title ?? t("mux.pane.missing");
  const titleOf = (entity: MuxEntity): string => {
    if (entity.kind === "chat") return threadTitle(entity.threadKey);
    const row = terminals.rows.find((r) => r.threadId === entity.threadKey && r.terminalId === entity.terminalId);
    return row ? muxTerminalTitle(row) : t("mux.pane.terminal");
  };
  const uiRef = useLatestRef(ui);
  const titleRef = useLatestRef(titleOf);

  // Auto-naming reads the titles as they are when its 500ms debounce fires; a title change restarts it.
  const titleKey = spaces.spaces.map((s) => spaceEntities(s).map(titleOf).join("\u0000")).join("\u0001");
  // ratchet-allow react-effect-hooks -- hands the Spaces store its title source when a shown title changes (debounced there)
  useEffect(() => { store.setTitleSource((entity) => titleRef.current(entity)); }, [store, titleKey]);

  // Restart reconcile: panes of deleted threads and expired terminals go; offline machines' panes always stay.
  const listedKey = [...terminals.listed].join("\n");
  const rowsKey = terminals.rows.map((r) => r.threadId + "/" + r.terminalId).join("\n");
  // ratchet-allow react-effect-hooks -- prunes Spaces against the host's cards and terminal lists as they arrive
  useEffect(() => {
    const listed = new Set(listedKey === "" ? [] : listedKey.split("\n"));
    const present = new Set(rowsKey === "" ? [] : rowsKey.split("\n"));
    // A partial answer says nothing about the existence of another pane.
    const partial = client.projectPages?.partial;
    if (cardsSettled && partial) {
      const missing = spaceKeys.filter(key => !spaceCards[key]);
      if (missing.length) void client.lookupProjectCards(missing).then(ok => {
        if (!ok) return;
        // The host looked and has no such thread. Another machine may just not have sent it yet, so its panes stay.
        const cards = client.getSnapshot().state.cards;
        const deleted = new Set(missing.filter(key => !cards[key] && !threadKeyParts(key)));
        if (deleted.size) store.reconcile({
          threadExists: key => deleted.has(key) ? false : null, terminalExists: () => null, machineOffline: () => false,
        });
      });
    }
    store.reconcile({
      threadExists: (key) => (spaceCards[key] ? true : cardsSettled && !partial ? false : null),
      terminalExists: (threadKey, terminalId) => (listed.has(threadKey) ? present.has(threadKey + "/" + terminalId) : null),
      // A remote pane is judged only once the fleet lists its machine online (never on an unknown or offline one).
      machineOffline: (entity) => paneProtectedFromPrune(threadKeyParts(entity.threadKey)?.nodeId ?? null, fleetOf(fleetKey)),
    });
  }, [store, client, spaceKeys, spaceCards, cardsSettled, listedKey, rowsKey, fleetKey]);

  // An open thread outside the active Space (palette, notification, history, New chat) shows the single view.
  useLeaveSpaceOnOutsideOpen(store, ui.threadId, narrow);

  const showThread = (threadKey: string) => {
    if (uiRef.current.threadId !== threadKey) setUi({ threadId: threadKey, nativeAgent: null });
  };
  const showSingle = (entity: MuxEntity) => {
    store.showSingle();
    if (uiRef.current.threadId !== entity.threadKey || uiRef.current.nativeAgent) setUi({ threadId: entity.threadKey, nativeAgent: null });
    setTerminal(entity.kind === "terminal" ? entity : null);
    if (entity.kind === "terminal") {
      setVisited((keys) => keys.includes(entity.threadKey) ? keys : [...keys, entity.threadKey]);
      onShowTerminal?.();
      focusMuxTerminal(entity.threadKey, entity.terminalId);
    }
  };

  const folder = useMuxTerminalFolder(selectedKey, writableCwd);
  const projectFolder = useMuxTerminalFolder(selectedKey, null);
  const muxTerminals = useMuxTerminals({
    client, store, narrow, platform, selectedKey, folder, projectFolder, connection, fleet,
    rows: terminals.rows, singleTerminal: terminal, routeKey: ui.threadId,
    machineName: (key) => machineOf(key).name,
    terminalTitle: (threadKey, terminalId) => titleOf({ kind: "terminal", threadKey, terminalId, machineId: "", cwd: "" }),
    onShowSingle: (entity) => showSingle(entity),
  });
  // The sidebar's [>_] beside + New chat: a terminal in the open chat's folder, or on the New chat screen the chat
  // started as the PTY owner. Both routes replace the stage without changing any saved Space.
  const newChatReady = useSyncExternalStore(subscribeNewChatTerminalRunner, newChatTerminalReady, newChatTerminalReady);
  const quickTarget = resolveQuickTerminal({
    threadReady: selectedKey !== null && folder !== null,
    newChatReady: selectedKey === null && newChatReady,
  });
  const quickReason = quickTarget === "unavailable" ? t("mux.quickTerminal.unavailable") : null;
  const quickShortcut = muxShortcutLabel("quickTerminal", platform);
  const quickTerminal = () => {
    if (quickTarget === "new_chat") {
      runNewChatTerminal();
      return;
    }
    if (selectedKey === null || folder === null) return;
    const key = selectedKey;
    void launchMuxTerminal(client, key, folder).then((opened) => {
      if (!muxTerminals.isMounted()) return;
      if (!opened) {
        shortcutActionToast("error", t("mux.quickTerminal.failed"));
        return;
      }
      if (uiRef.current.threadId !== key || uiRef.current.nativeAgent?.key !== ui.nativeAgent?.key || store.getSnapshot().spaces.activeSpaceId !== spaces.activeSpaceId) return;
      showSingle({ kind: "terminal", threadKey: key, terminalId: opened.terminalId, machineId: threadKeyParts(key)?.nodeId ?? "local", cwd: opened.cwd || folder });
    });
  };

  const renameChat = (threadKey: string, title: string) => {
    const machine = cardOf(threadKey)?.machine;
    if (machine && client.remoteThreadCommands?.() !== true) {
      shortcutActionToast("error", remoteActionDetail(t("thread.rename.title"), machine, client.remoteThreadCommands?.()));
      return;
    }
    void client.command({ type: "rename_thread", threadId: threadKey, title }).then((result) => {
      if (!result.ok) shortcutActionToast("error", t("mux.pane.renameFailed"), result.error?.message);
    });
  };

  useMuxShortcuts({
    ...paneShortcutHandlers((kind, direction) => muxTerminals.movePaneFocus(kind, direction)),
    quickTerminal: () => { if (quickReason !== null) return false; quickTerminal(); return true; },
    zoom: () => { if (space === null) return false; store.toggleZoom(space.id); return true; },
    closePane: (event) => {
      const paneId = event.target instanceof Element ? event.target.closest<HTMLElement>("[data-mux-pane-id]")?.dataset.muxPaneId : undefined;
      if (terminal && paneId) { void muxTerminals.closeSingle(terminal); return true; }
      if (space === null || paneId === undefined) return false;
      const result = store.detach(space.id, paneId);
      if (result.dissolvedTo) showSingle(result.dissolvedTo);
      return true;
    },
    dissolveSpace: () => {
      if (space === null) return false;
      const result = store.dissolve(space.id);
      if (result.singleEntity) showSingle(result.singleEntity);
      return true;
    },
    dissolveAllSpaces: () => {
      if (spaces.spaces.length === 0) return false;
      const result = store.dissolveAll();
      if (result.singleEntity) showSingle(result.singleEntity);
      return true;
    },
    equalize: () => { if (space === null) return false; store.equalize(space.id); return true; },
    splitTerminal: (event) => muxTerminals.split(event, "right"),
    splitTerminalDown: (event) => muxTerminals.split(event, "bottom"),
    sendToChat: () => muxTerminals.sendSelection(),
  }, platform);

  const stage = (single: ReactNode) => (
    <MuxStage
      single={single}
      singleEntity={terminal ?? (selectedKey !== null ? chat(selectedKey) : null)}
      narrow={narrow}
      platform={platform}
      store={store}
      renderChat={(key, _paneId, hidden) => {
        const parts = threadKeyParts(key);
        return renderChat(key, spaceCards[key] ?? null, parts ? machineForNode(spaceCards, parts.nodeId) : null, spaceCards, hidden);
      }}
      renderTerminal={(entity, paneId, hidden) => muxTerminals.renderTerminal(entity, paneId, hidden)}
      terminalHeaderExtras={(entity) => muxTerminals.headerExtras(entity)}
      onRenameTerminal={(entity, title) => muxTerminals.rename(entity, title)}
      onRenameChat={renameChat}
      onSplitPane={muxTerminals.splitPaneAt}
      onPaneMoved={muxTerminals.focusPaneContent}
      titleOf={titleOf}
      machineOffline={(entity) => machineOf(entity.threadKey).offline}
      machineName={(entity) => machineOf(entity.threadKey).name}
      onFocusThread={showThread}
      onShowSingle={showSingle}
      insertIntoComposer={(key, text) => {
        const composer = getMainComposer(key);
        if (!composer) return false;
        composer.insert(text);
        return true;
      }}
    />
  );

  return {
    /** A sidebar click on a thread: inside the active Space it focuses its pane, otherwise the single view shows it. */
    openThread: (threadKey: string) => { setTerminal(null); store.open(chat(threadKey)); },
    standalone: terminal !== null,
    stage,
    spacesSection: (
      <SpacesSection narrow={narrow} store={store} onShowSpace={(entity) => {
        const shown = activeSpace(store.getSnapshot().spaces);
        if (!shown && entity) { showSingle(entity); return; }
        const target = entity?.kind === "chat" ? entity : shown ? spaceEntities(shown).find((e) => e.kind === "chat") ?? entity : entity;
        if (target) showThread(target.threadKey);
      }} />
    ),
    terminalsDock: (
      <SidebarTerminals
        rows={terminals.rows}
        openInActiveSpace={new Set(space ? spaceEntities(space).flatMap((e) => (e.kind === "terminal" ? [e.threadKey + "\n" + e.terminalId] : [])) : [])}
        machineOf={machineOf}
        threadTitle={threadTitle}
        terminalTitle={muxTerminalTitle}
        quickTerminalShortcut={quickShortcut}
        onOpenTerminal={(entity) => {
          if (!narrow && store.open(entity) === "focused_in_space") {
            focusMuxTerminal(entity.threadKey, entity.terminalId);
            return;
          }
          showSingle(entity);
        }}
      />
    ),
    quickTerminalButton: (
      <QuickTerminalButton
        shortcut={quickShortcut}
        disabledReason={quickReason}
        {...(quickTarget === "new_chat" ? { hint: t("mux.quickTerminal.newChat") } : {})}
        onOpen={quickTerminal}
      />
    ),
    focusedEntity: space ? focusedEntity(space) : null,
  };
}

