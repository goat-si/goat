// GOAT View Multiplexer on the thread screen (Part 7 P1-26, MUX-2): binds the Spaces store (apps/web/src/mux) to the open
// thread, the host's cards and terminals. The host model stays flat; this only arranges what it has.
import { useEffect, useState, type ReactNode } from "react";
import type { MachineRef } from "@goat2/contracts-rs";
import {
  launchMuxTerminal,
  MuxTerminalPane,
  openTerminalInDrawer,
  shortcutActionToast,
  useActiveTerminalThreadIds,
  useDrawerTerminalThreadIds,
  useMuxTerminalFolder,
  useMuxTerminalRows,
} from "@v1/surfaces";
import { machineOnline } from "../../fleet/machineState.ts";
import type { HostClient } from "../../host/client.ts";
import { useClient, useHostSelector } from "../../host/HostProvider.tsx";
import { machineForNode, threadKeyParts } from "../../host/threadIdentity.ts";
import type { ThreadCard } from "../../host/wire.ts";
import { useWebT } from "../../i18n/index.ts";
import { useLatestRef } from "../../lib/useLatest.ts";
import { stageMaxPanes } from "../../mux/dropGeometry.ts";
import { MuxStage, platformOf } from "../../mux/MuxStage.tsx";
import { muxShortcutLabel } from "../../mux/muxShortcuts.ts";
import { QuickTerminalButton } from "../../mux/QuickTerminal.tsx";
import { SidebarTerminals, type TerminalMachine } from "../../mux/SidebarTerminals.tsx";
import { SpacesSection } from "../../mux/SpacesSection.tsx";
import { activeSpace, focusedEntity, paneForEntity, spaceEntities, type MuxEntity } from "../../mux/spaces.ts";
import { spacesStore, useSpaces } from "../../mux/spacesStore.ts";
import { useMuxShortcuts } from "../../mux/useMuxShortcuts.ts";
import { useNarrowViewport } from "../../mux/useViewport.ts";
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

/** Node ids the fleet lists as not online, joined (a string, so an unchanged set re-renders nothing). */
function useOfflineMachineIds(client: HostClient): string {
  const [ids, setIds] = useState("");
  // ratchet-allow react-effect-hooks -- follows the host's fleet feed for which machines are offline
  useEffect(() => client.watchFleet((feed) => {
    setIds((feed.snapshot?.machines ?? []).filter((m) => !machineOnline(m.status)).map((m) => m.status.machine.nodeId).sort().join("\n"));
  }), [client]);
  return ids;
}

function currentStageMaxPanes(): number {
  const stage = typeof document === "undefined" ? null : document.querySelector<HTMLElement>("[data-mux-stage]");
  if (!stage) return 1;
  const box = stage.getBoundingClientRect();
  return stageMaxPanes(box.width, box.height);
}

export function useThreadMux({ ui, setUi, selectedKey, writableCwd, cardsSettled, renderChat }: {
  readonly ui: UiState;
  readonly setUi: (patch: Partial<UiState>) => void;
  readonly selectedKey: string | null;
  readonly writableCwd: string | null;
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
  const spaceKeys = sortedUnique(spaces.spaces.flatMap((s) => spaceEntities(s).map((e) => e.threadKey)));
  const spaceCards = useHostSelector((s) => pickCards(s.state.cards, spaceKeys), sameCards);
  const activeTerminalThreads = useActiveTerminalThreadIds();
  const drawerThreads = useDrawerTerminalThreadIds();
  const terminalThreads = sortedUnique([...spaceKeys, selectedKey, ...activeTerminalThreads, ...drawerThreads]);
  const terminals = useMuxTerminalRows(terminalThreads);
  const offlineIds = useOfflineMachineIds(client);
  const offline = new Set(offlineIds === "" ? [] : offlineIds.split("\n"));
  const cardOf = (key: string): ThreadCard | null => spaceCards[key] ?? client.getSnapshot().state.cards[key] ?? null;
  const machineOf = (key: string): TerminalMachine => {
    const nodeId = threadKeyParts(key)?.nodeId ?? null;
    if (nodeId === null) return { id: "local", name: t("mux.terminals.thisMachine"), offline: false };
    return { id: nodeId, name: cardOf(key)?.machine?.name ?? nodeId, offline: offline.has(nodeId) };
  };
  const threadTitle = (key: string) => cardOf(key)?.title ?? t("mux.pane.missing");
  const titleOf = (entity: MuxEntity): string => {
    if (entity.kind === "chat") return threadTitle(entity.threadKey);
    return terminals.rows.find((r) => r.threadId === entity.threadKey && r.terminalId === entity.terminalId)?.label ?? t("mux.pane.terminal");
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
    store.reconcile({
      threadExists: (key) => (spaceCards[key] ? true : cardsSettled ? false : null),
      terminalExists: (threadKey, terminalId) => (listed.has(threadKey) ? present.has(threadKey + "/" + terminalId) : null),
      machineOffline: (entity) => {
        const nodeId = threadKeyParts(entity.threadKey)?.nodeId;
        return nodeId !== undefined && (offlineIds === "" ? false : offlineIds.split("\n").includes(nodeId));
      },
    });
  }, [store, spaceCards, cardsSettled, listedKey, rowsKey, offlineIds]);

  // An open thread outside the active Space (palette, notification, history, New chat) shows the single view.
  // ratchet-allow react-effect-hooks -- leaves the Space when the app opens a thread the Space does not show
  useEffect(() => {
    if (space === null) return;
    const threadId = ui.threadId;
    if (threadId === null || !spaceEntities(space).some((e) => e.threadKey === threadId)) store.showSingle();
  }, [store, space?.id, space?.layoutTree, ui.threadId]);

  const showThread = (threadKey: string) => {
    if (uiRef.current.threadId !== threadKey) setUi({ threadId: threadKey, nativeAgent: null });
  };
  const showSingle = (entity: MuxEntity) => {
    store.showSingle();
    setUi({ threadId: entity.threadKey, nativeAgent: null });
    if (entity.kind === "terminal") openTerminalInDrawer(entity.threadKey, entity.terminalId);
  };

  const folder = useMuxTerminalFolder(selectedKey, writableCwd);
  const quickReason = selectedKey === null || folder === null ? t("mux.quickTerminal.unavailable") : null;
  const quickShortcut = muxShortcutLabel("quickTerminal", platform);
  const quickTerminal = () => {
    if (selectedKey === null || folder === null) return;
    const key = selectedKey;
    void launchMuxTerminal(client, key, folder).then((opened) => {
      if (!opened) {
        shortcutActionToast("error", t("mux.quickTerminal.failed"));
        return;
      }
      const entity: MuxEntity = { kind: "terminal", threadKey: key, terminalId: opened.terminalId, machineId: threadKeyParts(key)?.nodeId ?? "local", cwd: opened.cwd || folder };
      if (narrow) { openTerminalInDrawer(key, opened.terminalId); return; }
      const current = activeSpace(store.getSnapshot().spaces);
      const target = current ? (paneForEntity(current, chat(key)) ?? current.layoutTree.focusedPaneId) : null;
      const result = store.drop({ entity, sourcePaneId: null, zone: "right", targetPaneId: target, singleEntity: chat(key), maxPanes: currentStageMaxPanes() });
      if (result.outcome !== "created_space" && result.outcome !== "split") openTerminalInDrawer(key, opened.terminalId);
    });
  };

  useMuxShortcuts({
    quickTerminal: () => { if (quickReason !== null) return false; quickTerminal(); return true; },
    zoom: () => { if (space === null) return false; store.toggleZoom(space.id); return true; },
    closePane: (event) => {
      const paneId = event.target instanceof Element ? event.target.closest<HTMLElement>("[data-mux-pane-id]")?.dataset.muxPaneId : undefined;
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
  }, platform);

  const stage = (single: ReactNode) => (
    <MuxStage
      single={single}
      singleEntity={selectedKey !== null ? chat(selectedKey) : null}
      narrow={narrow}
      platform={platform}
      store={store}
      renderChat={(key, _paneId, hidden) => {
        const parts = threadKeyParts(key);
        return renderChat(key, spaceCards[key] ?? null, parts ? machineForNode(spaceCards, parts.nodeId) : null, spaceCards, hidden);
      }}
      renderTerminal={(entity, _paneId, hidden) => <MuxTerminalPane threadId={entity.threadKey} terminalId={entity.terminalId} cwd={entity.cwd} visible={!hidden} />}
      titleOf={titleOf}
      machineOffline={(entity) => machineOf(entity.threadKey).offline}
      machineName={(entity) => machineOf(entity.threadKey).name}
      onFocusThread={showThread}
      onShowSingle={showSingle}
      insertIntoComposer={(key, text) => {
        const composer = getMainComposer(threadKeyParts(key)?.threadId ?? key);
        if (!composer) return false;
        composer.insert(text);
        return true;
      }}
    />
  );

  return {
    /** A sidebar click on a thread: inside the active Space it focuses its pane, otherwise the single view shows it. */
    openThread: (threadKey: string) => { store.open(chat(threadKey)); },
    stage,
    spacesSection: (
      <SpacesSection narrow={narrow} store={store} onShowSpace={(entity) => {
        const shown = activeSpace(store.getSnapshot().spaces);
        const target = entity?.kind === "chat" ? entity : shown ? spaceEntities(shown).find((e) => e.kind === "chat") ?? entity : entity;
        if (target) showThread(target.threadKey);
      }} />
    ),
    terminalsDock: (
      <SidebarTerminals
        rows={terminals.rows}
        machineOf={machineOf}
        threadTitle={threadTitle}
        quickTerminalShortcut={quickShortcut}
        onOpenTerminal={(entity) => {
          if (store.open(entity) === "focused_in_space") return;
          showSingle(entity);
        }}
      />
    ),
    quickTerminalButton: <QuickTerminalButton shortcut={quickShortcut} disabledReason={quickReason} onOpen={quickTerminal} />,
    focusedEntity: space ? focusedEntity(space) : null,
  };
}

