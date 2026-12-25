// Terminal workflows of the View Multiplexer on the thread screen (Part 7 MUX-3 §3-§4): Cmd+J's seven cases
// (@goat2/client resolveTerminalToggle), splits that inherit the verified OSC 7 folder, the folder fallback chain with
// its notice, waiting for (never replacing) an unreachable machine, terminal text to the chat beside it, and Needs-you
// toasts. The host model stays flat: a terminal is still one PTY of one thread.
import { useEffect, useRef, useState, type ReactNode } from "react";
import {
  adjacentPaneId,
  decideRemoteSpawn,
  isMissingFolderError,
  lastTerminalLines,
  resolveTerminalToggle,
  setPaneContent,
  spawnCwdChain,
  splitCwd,
  type MuxPaneDirection,
  type SpawnCwdStep,
  type TerminalHostReach,
  type TerminalToggleAction,
  type TerminalToggleContext,
} from "@goat2/client";
import {
  closeMuxTerminal,
  confirmMuxTerminalClose,
  focusedTerminalSurface,
  focusMuxTerminal,
  launchMuxTerminalDetailed,
  MuxTerminalPane,
  onTerminalNeedsYou,
  openTerminalInDrawer,
  refreshTerminalWatch,
  setAdjacentTerminalResolver,
  setTerminalManualTitle,
  setTerminalToggleOverride,
  shortcutActionToast,
  terminalLastFocusedAt,
  terminalOutputTail,
  terminalRuntimeOf,
  type MuxTerminalRow,
  type TerminalNeedsYouEvent,
} from "../surfaces.ts";
import { HintTooltip } from "../HintTooltip.tsx";
import type { HostClient } from "../host/client.ts";
import { threadKeyParts } from "../host/threadIdentity.ts";
import { useWebT } from "../i18n/index.ts";
import { useLatestRef } from "../lib/useLatest.ts";
import { focusInto } from "../split/focusInto.ts";
import { getMainComposer } from "../threads/mainComposer.ts";
import { stageMaxPanes } from "./dropGeometry.ts";
import type { FleetMachines } from "./fleetGuard.ts";
import { CloseGlyph } from "./muxIcons.tsx";
import { PaneTitle } from "./PaneTitle.tsx";
import { muxShortcutLabel } from "./muxShortcuts.ts";
import { newChatStarter, registerNewChatTerminalRunner, type NewChatStarter } from "./newChatTerminal.ts";
import { activeSpace, contentOf, entityOfContent, MUX_MAX_SPACES, paneForEntity, spacePanes, type MuxEntity, type MuxSpace, type SpacesState } from "./spaces.ts";
import type { SpacesStore } from "./spacesStore.ts";
import { terminalChatInsert } from "./terminalChatInsert.ts";
import { terminalHostReach } from "./terminalHostReach.ts";
import { TerminalHeaderExtras, TerminalPaneChrome, type TerminalFallbackNotice } from "./TerminalPaneChrome.tsx";

type TerminalEntity = Extract<MuxEntity, { kind: "terminal" }>;

interface SpawnRequest {
  readonly threadKey: string;
  /** The folder to open in; null lets the host use the thread's own folder. */
  readonly folder: string | null;
  readonly projectFolder: string | null;
  /** The Space pane to split; null: the thread's chat pane, else the focused pane, else the single view. */
  readonly besidePaneId: string | null;
  readonly zone: "single" | "right" | "bottom";
  /** Capture the actual split source before waiting for the host. */
  readonly fromTerminal?: TerminalEntity | undefined;
  readonly starter?: NewChatStarter;
  /** A split the person asked for, in this Space (null: the single view): its shell gets a pane there or is ended. */
  readonly split?: { readonly spaceId: string | null };
}

const chat = (threadKey: string): MuxEntity => ({ kind: "chat", threadKey });
const terminalKey = (threadKey: string, terminalId: string) => threadKey + "\n" + terminalId;
const isRemoteConfinementError = (error: string | null | undefined) => /does not belong|outside|not allowed/i.test(error ?? "");

function currentStageMaxPanes(): number {
  const stage = typeof document === "undefined" ? null : document.querySelector<HTMLElement>("[data-mux-stage]");
  if (!stage) return 1;
  const box = stage.getBoundingClientRect();
  return stageMaxPanes(box.width, box.height);
}

function paneOfEvent(event: KeyboardEvent): string | undefined {
  return event.target instanceof Element ? event.target.closest<HTMLElement>("[data-mux-pane-id]")?.dataset.muxPaneId : undefined;
}

function terminalOfPane(space: MuxSpace, paneId: string): TerminalEntity | null {
  const pane = spacePanes(space).find((p) => p.id === paneId);
  const entity = pane ? entityOfContent(pane.content) : null;
  return entity?.kind === "terminal" ? entity : null;
}

/** The pane of that Space still shows that terminal (an async close or restart re-checks before it touches the pane). */
export function paneStillHolds(spaces: SpacesState, spaceId: string, paneId: string, entity: TerminalEntity): boolean {
  const space = spaces.spaces.find((s) => s.id === spaceId);
  const shown = space ? terminalOfPane(space, paneId) : null;
  return shown !== null && shown.threadKey === entity.threadKey && shown.terminalId === entity.terminalId;
}

/** The Space's terminal pane for a chat: its own thread's (focused last) first, else any (focused last). */
export function adjacentTerminalPane(space: MuxSpace, threadKey: string, lastFocusedAt: (entity: TerminalEntity) => number): TerminalEntity | null {
  const terminals = spacePanes(space).map((p) => entityOfContent(p.content)).filter((e): e is TerminalEntity => e?.kind === "terminal");
  const pick = (list: TerminalEntity[]) => list.reduce<TerminalEntity | null>((best, e) => (best === null || lastFocusedAt(e) > lastFocusedAt(best) ? e : best), null);
  return pick(terminals.filter((e) => e.threadKey === threadKey)) ?? pick(terminals);
}

/** The chat a terminal's text goes to: the Space's chat of the same thread, else its first chat, else the open thread. */
export function chatTargetFor(space: MuxSpace | null, threadKey: string, selectedKey: string | null): string | null {
  if (space) {
    const chats = spacePanes(space).map((p) => entityOfContent(p.content)).filter((e) => e?.kind === "chat");
    const same = chats.find((e) => e?.threadKey === threadKey);
    if (same) return same.threadKey;
    if (chats[0]) return chats[0].threadKey;
  }
  return selectedKey;
}

export function useMuxTerminals(input: {
  readonly client: HostClient;
  readonly store: SpacesStore;
  readonly narrow: boolean;
  readonly platform: string;
  readonly selectedKey: string | null;
  readonly routeKey: string | null;
  readonly singleTerminal: TerminalEntity | null;
  /** The open thread's terminal folder (its own, else its project's), and its project's root. */
  readonly folder: string | null;
  readonly projectFolder: string | null;
  readonly connection: "connecting" | "open" | "closed";
  readonly fleet: FleetMachines;
  readonly rows: ReadonlyArray<MuxTerminalRow>;
  readonly machineName: (threadKey: string) => string;
  readonly terminalTitle: (threadKey: string, terminalId: string) => string;
  readonly onShowSingle: (entity: MuxEntity) => void;
}) {
  const t = useWebT();
  const { client, store } = input;
  const latest = useLatestRef(input);
  const [notices, setNotices] = useState<Readonly<Record<string, TerminalFallbackNotice>>>({});
  const mounted = useRef(false);
  const waiting = useRef(new Map<string, SpawnRequest>());
  /** Splits the host has not answered yet: each needs a pane too. */
  const splitting = useRef(0);

  const reachOf = (threadKey: string): TerminalHostReach => {
    const now = latest.current;
    return terminalHostReach({ connection: now.connection, nodeId: threadKeyParts(threadKey)?.nodeId ?? null, fleet: now.fleet });
  };

  const activeSpaceId = () => activeSpace(store.getSnapshot().spaces)?.id ?? null;

  /** Why the layout takes no further split now, or null. */
  const splitRefusal = (): string | null => {
    if (latest.current.narrow) return t("mux.drop.refused");
    const { spaces } = store.getSnapshot();
    const space = activeSpace(spaces);
    if (!space && spaces.spaces.length >= MUX_MAX_SPACES) return t("mux.spaces.cap");
    return (space ? spacePanes(space).length : 1) + splitting.current < currentStageMaxPanes() ? null : t("mux.pane.full");
  };

  /** Ends the shell a split just started when no pane can show it. A host that cannot end it leaves it in its thread's drawer. */
  const endUnplaced = (threadKey: string, terminalId: string, reason: string) => {
    if (mounted.current) shortcutActionToast("info", reason);
    void closeMuxTerminal(client, threadKey, terminalId).then((closed) => { if (!closed) openTerminalInDrawer(threadKey, terminalId); });
  };

  const place = (request: SpawnRequest, opened: { readonly terminalId: string; readonly cwd: string }, step: SpawnCwdStep) => {
    const { threadKey } = request;
    // The person left the view they split while the host was answering.
    if (request.split && (!mounted.current || latest.current.narrow || activeSpaceId() !== request.split.spaceId
      || (request.fromTerminal && latest.current.singleTerminal !== request.fromTerminal))) {
      endUnplaced(threadKey, opened.terminalId, t("mux.quickTerminal.failed"));
      return;
    }
    if (!mounted.current) return;
    const entity: TerminalEntity = { kind: "terminal", threadKey, terminalId: opened.terminalId, machineId: threadKeyParts(threadKey)?.nodeId ?? "local", cwd: opened.cwd || request.folder || "~" };
    if (step !== "requested" && request.folder !== null) {
      const missing = request.folder;
      setNotices((all) => ({ ...all, [terminalKey(threadKey, opened.terminalId)]: { step, missing } }));
    }
    if (request.zone === "single") {
      const now = latest.current;
      if (now.singleTerminal === null && (now.routeKey === threadKey || (now.routeKey === null && newChatStarter() === request.starter))) {
        now.onShowSingle(entity);
      }
      return;
    }
    if (latest.current.narrow) { openTerminalInDrawer(threadKey, opened.terminalId); return; }
    const current = activeSpace(store.getSnapshot().spaces);
    const target = request.besidePaneId ?? (current ? paneForEntity(current, chat(threadKey)) ?? current.layoutTree.focusedPaneId : null);
    const result = store.drop({ entity, sourcePaneId: null, zone: request.zone, targetPaneId: target, singleEntity: current ? null : request.fromTerminal ?? chat(threadKey), maxPanes: currentStageMaxPanes() });
    if (result.outcome !== "created_space" && result.outcome !== "split") {
      if (request.split) endUnplaced(threadKey, opened.terminalId, t(result.outcome === "max_panes" ? "mux.drop.refused" : "mux.quickTerminal.failed"));
      else openTerminalInDrawer(threadKey, opened.terminalId);
      return;
    }
    focusMuxTerminal(threadKey, opened.terminalId);
  };

  const spawn = async (request: SpawnRequest): Promise<void> => {
    const machine = latest.current.machineName(request.threadKey);
    const decision = decideRemoteSpawn(reachOf(request.threadKey));
    if (decision.action === "refuse") { shortcutActionToast("error", t("mux.terminal.hostOffline", { machine })); return; }
    if (decision.action === "wait") {
      waiting.current.set(request.threadKey, request);
      shortcutActionToast("info", t("mux.terminal.waitingHost", { machine }));
      return;
    }
    if (!request.split) { await launch(request); return; }
    const refusal = splitRefusal();
    if (refusal !== null) { shortcutActionToast("info", refusal); return; }
    splitting.current += 1;
    await launch(request).finally(() => { splitting.current -= 1; });
  };

  const launch = async (request: SpawnRequest): Promise<void> => {
    const fallbacks = spawnCwdChain({ requested: request.folder, projectCwd: request.projectFolder, home: null });
    const isRemote = threadKeyParts(request.threadKey) !== null;
    const chain: Array<{ readonly cwd: string | null; readonly step: SpawnCwdStep }> = request.folder === null
      ? [{ cwd: null, step: "requested" }, ...fallbacks]
      : isRemote
        ? [...fallbacks, { cwd: null, step: "project" }]
        : fallbacks;
    let lastError: string | null = null;
    for (const step of chain) {
      const opened = await launchMuxTerminalDetailed(client, request.threadKey, step.cwd);
      if (opened.ok) { place(request, opened, step.step); return; }
      lastError = opened.error;
      // Only a missing folder (or remote workspace confinement after `cd` outside the repo) moves down the chain.
      const remoteConfinement = isRemote && step.cwd !== null && isRemoteConfinementError(opened.error);
      if (!isMissingFolderError(opened.error) && !remoteConfinement) break;
    }
    shortcutActionToast("error", t("mux.quickTerminal.failed"), lastError ?? undefined);
  };

  const insertTerminalText = (threadKey: string, terminalId: string, raw: string): boolean => {
    const now = latest.current;
    const space = now.narrow ? null : activeSpace(store.getSnapshot().spaces);
    const target = chatTargetFor(space, threadKey, now.selectedKey);
    const composer = target === null ? null : getMainComposer(target);
    if (target === null || !composer) { shortcutActionToast("info", t("mux.terminal.noChat")); return false; }
    const runtime = terminalRuntimeOf(threadKey, terminalId);
    const row = now.rows.find((r) => r.threadId === threadKey && r.terminalId === terminalId);
    const insert = terminalChatInsert(raw, {
      source: { label: now.terminalTitle(threadKey, terminalId), machineName: now.machineName(threadKey), cwd: runtime.cwd.liveCwd ?? row?.cwd ?? null },
      targetMachineName: now.machineName(target),
      header: (source) => t("mux.terminal.contextHeader", { source }),
      omissionLine: (count) => t("mux.terminal.omitted", { count }),
    });
    if (insert === null) return false;
    composer.insert(insert.text);
    shortcutActionToast("info", t("mux.terminal.sentToChat"));
    return true;
  };

  // One frame later: the layout change has been drawn by then, so the pane is mounted in its place and no longer inert.
  const focusEntity = (entity: MuxEntity, paneId: string) => {
    requestAnimationFrame(() => {
      if (!mounted.current) return;
      focusInto(() => document.querySelector("[data-mux-pane-id=\"" + paneId + "\"]"), () => {
        if (entity.kind === "terminal") focusMuxTerminal(entity.threadKey, entity.terminalId);
        else getMainComposer(entity.threadKey)?.focusAtEnd?.();
      });
    });
  };

  const focusPaneOf = (space: MuxSpace, paneId: string, unzoom: boolean) => {
    if (unzoom && space.layoutTree.maximizedPaneId !== null) store.toggleZoom(space.id, space.layoutTree.maximizedPaneId);
    store.focusPane(space.id, paneId);
    const pane = spacePanes(space).find((p) => p.id === paneId);
    const entity = pane ? entityOfContent(pane.content) : null;
    if (entity) focusEntity(entity, paneId);
  };

  /** The keyboard focus goes back into a pane whose content mounted again (a swap). */
  const focusPaneContent = (paneId: string) => {
    const space = activeSpace(store.getSnapshot().spaces);
    const pane = space && spacePanes(space).find((p) => p.id === paneId);
    const entity = pane ? entityOfContent(pane.content) : null;
    if (entity) focusEntity(entity, paneId);
  };

  /** Cmd+Option+arrow and Cmd+Option+Shift+arrow, from the focused pane. False outside a Space leaves the key alone. */
  const movePaneFocus = (kind: "focus" | "swap", direction: MuxPaneDirection): boolean => {
    const space = latest.current.narrow ? null : activeSpace(store.getSnapshot().spaces);
    if (!space) return false;
    const from = space.layoutTree.focusedPaneId;
    const to = adjacentPaneId(space.layoutTree, from, direction);
    if (to === null) return true;
    if (kind === "focus") { focusPaneOf(space, to, false); return true; }
    store.swapPanes(space.id, from, to);
    focusPaneContent(from);
    return true;
  };

  /** Cmd+J: builds the context, resolves the case, runs it. False hands the key back to the drawer toggle. */
  const toggle = (): boolean => {
    const now = latest.current;
    if (now.singleTerminal) {
      now.onShowSingle(chat(now.singleTerminal.threadKey));
      return true;
    }
    if (now.narrow && now.routeKey !== null) return false;
    const space = now.narrow ? null : activeSpace(store.getSnapshot().spaces);
    let context: TerminalToggleContext;
    if (space) {
      const focusedPane = spacePanes(space).find((p) => p.id === space.layoutTree.focusedPaneId);
      const focused = focusedPane ? entityOfContent(focusedPane.content) : null;
      if (!focusedPane || !focused) return false;
      context = {
        view: "space",
        canOpenTerminal: reachOf(focused.threadKey) !== "offline" && (focused.threadKey !== now.selectedKey || now.folder !== null),
        zoomed: space.layoutTree.maximizedPaneId !== null,
        focused: { paneId: focusedPane.id, kind: focused.kind, threadKey: focused.threadKey },
        panes: spacePanes(space).flatMap((p) => {
          const e = entityOfContent(p.content);
          return e ? [{ paneId: p.id, kind: e.kind, threadKey: e.threadKey, lastFocusedAt: e.kind === "terminal" ? terminalLastFocusedAt(e.threadKey, e.terminalId) : 0 }] : [];
        }),
      };
    } else if (now.selectedKey === null) {
      context = { view: "new_chat", canOpenTerminal: newChatStarter() !== null };
    } else {
      const key = now.selectedKey;
      context = {
        view: "single", threadKey: key, canOpenTerminal: now.folder !== null && reachOf(key) !== "offline",
        terminals: now.rows.filter((r) => r.threadId === key).map((r) => ({ terminalId: r.terminalId, live: r.live, lastFocusedAt: terminalLastFocusedAt(key, r.terminalId) })),
      };
    }
    run(resolveTerminalToggle(context), space);
    return true;
  };

  const run = (action: TerminalToggleAction, space: MuxSpace | null) => {
    const now = latest.current;
    switch (action.case) {
      case "new_chat_spawn": {
        const start = newChatStarter();
        if (!start) return;
        void start().then((key) => { if (key !== null && mounted.current) void spawn({ threadKey: key, folder: null, projectFolder: null, besidePaneId: null, zone: "single", starter: start }); });
        return;
      }
      case "single_spawn":
        void spawn({ threadKey: action.threadKey, folder: now.folder, projectFolder: now.projectFolder, besidePaneId: null, zone: "right" });
        return;
      case "single_attach": {
        const row = now.rows.find((r) => r.threadId === action.threadKey && r.terminalId === action.terminalId);
        place({ threadKey: action.threadKey, folder: row?.cwd || now.folder, projectFolder: null, besidePaneId: null, zone: "right" }, { terminalId: action.terminalId, cwd: row?.cwd ?? "" }, "requested");
        return;
      }
      case "space_focus_terminal":
      case "space_focus_chat":
        if (space) focusPaneOf(space, action.paneId, action.unzoom);
        return;
      case "space_spawn":
        void spawn({
          threadKey: action.threadKey,
          folder: action.threadKey === now.selectedKey ? now.folder : null,
          projectFolder: action.threadKey === now.selectedKey ? now.projectFolder : null,
          besidePaneId: action.besidePaneId,
          zone: "right",
        });
        return;
      case "denied":
        shortcutActionToast("info", t("mux.terminal.denied"));
        return;
      case "none":
        return;
    }
  };

  const splitTerminal = (entity: TerminalEntity, paneId: string | null, zone: "right" | "bottom") => {
    const folder = splitCwd(terminalRuntimeOf(entity.threadKey, entity.terminalId).cwd, entity.cwd);
    void spawn({
      threadKey: entity.threadKey,
      folder: folder === "~" ? null : folder,
      projectFolder: entity.threadKey === latest.current.selectedKey ? latest.current.projectFolder : null,
      besidePaneId: paneId,
      fromTerminal: paneId === null ? entity : undefined,
      zone,
      split: { spaceId: activeSpaceId() },
    });
  };

  /** Cmd+D / Cmd+Shift+D in a terminal pane: a new pane right or below, in the pane's verified live folder. */
  const split = (event: KeyboardEvent, zone: "right" | "bottom"): boolean => {
    const space = latest.current.narrow ? null : activeSpace(store.getSnapshot().spaces);
    const paneId = paneOfEvent(event);
    const entity = space && paneId ? terminalOfPane(space, paneId) : latest.current.singleTerminal;
    if (!entity || !paneId) return false;
    splitTerminal(entity, space ? paneId : null, zone);
    return true;
  };

  /** The split buttons of a Space pane: a terminal pane as Cmd+D does, a chat pane with a terminal of its thread. */
  const splitPaneAt = (paneId: string, zone: "right" | "bottom") => {
    const now = latest.current;
    const space = now.narrow ? null : activeSpace(store.getSnapshot().spaces);
    const pane = space && spacePanes(space).find((p) => p.id === paneId);
    const entity = pane ? entityOfContent(pane.content) : null;
    if (entity === null) return;
    if (entity.kind === "terminal") { splitTerminal(entity, paneId, zone); return; }
    const open = entity.threadKey === now.selectedKey;
    if (open && now.folder === null) { shortcutActionToast("info", t("mux.terminal.denied")); return; }
    void spawn({ threadKey: entity.threadKey, folder: open ? now.folder : null, projectFolder: open ? now.projectFolder : null, besidePaneId: paneId, zone, split: { spaceId: activeSpaceId() } });
  };

  /** Cmd+Shift+L: the focused terminal's selection to the chat beside it. False (no selection) lets the key through. */
  const sendSelection = (): boolean => {
    const focused = focusedTerminalSurface();
    const selection = focused?.handle.getSelection() ?? "";
    if (!focused || selection.trim().length === 0) return false;
    insertTerminalText(focused.threadId, focused.terminalId, selection);
    return true;
  };

  const toggleRef = useLatestRef(toggle);
  const runRef = useLatestRef(run);
  // ratchet-allow react-effect-hooks -- installs the Cmd+J override the v1 drawer toggle asks first (a module slot)
  useEffect(() => {
    mounted.current = true;
    const releaseToggle = setTerminalToggleOverride(() => toggleRef.current());
    const releaseRunner = registerNewChatTerminalRunner(() => runRef.current({ case: "new_chat_spawn" }, null));
    return () => { mounted.current = false; releaseToggle(); releaseRunner(); };
  }, []);

  // ratchet-allow react-effect-hooks -- tells chat code blocks which Space terminal pane sits beside a chat (a module slot)
  useEffect(() => setAdjacentTerminalResolver((threadId) => {
    if (latest.current.narrow) return null;
    const space = activeSpace(store.getSnapshot().spaces);
    const pane = space ? adjacentTerminalPane(space, threadId, (e) => terminalLastFocusedAt(e.threadKey, e.terminalId)) : null;
    return pane ? { threadId: pane.threadKey, terminalId: pane.terminalId } : null;
  }), [store]);

  // ratchet-allow react-effect-hooks -- turns terminal Needs-you escalations (an external event stream) into toasts
  useEffect(() => onTerminalNeedsYou((event: TerminalNeedsYouEvent) => {
    const terminal = latest.current.terminalTitle(event.threadId, event.terminalId);
    const key = event.reason === "notify" ? "mux.needsYou.notify" : event.reason === "command_done" ? "mux.needsYou.commandDone" : event.reason === "command_failed" ? "mux.needsYou.commandFailed" : "mux.needsYou.waitingInput";
    shortcutActionToast("info", t(key, { terminal, text: event.text }));
  }), [t]);

  // A spawn that waited for its machine runs once the machine is reachable, and gives up once it is offline.
  const reachKey = input.connection + "|" + [...input.fleet.online].sort().join(",") + "|" + [...input.fleet.offline].sort().join(",") + "|" + String(input.fleet.known);
  // ratchet-allow react-effect-hooks -- retries spawns that waited for an unreachable machine when the host and fleet feeds change
  useEffect(() => {
    for (const [threadKey, request] of [...waiting.current]) {
      const reach = reachOf(threadKey);
      if (reach === "online") { waiting.current.delete(threadKey); void spawn(request); }
      else if (reach === "offline") {
        waiting.current.delete(threadKey);
        shortcutActionToast("error", t("mux.terminal.hostOffline", { machine: latest.current.machineName(threadKey) }));
      }
    }
  }, [reachKey]);

  const stillSingle = (entity: TerminalEntity) => mounted.current && latest.current.singleTerminal === entity;
  const confirmEnd = async (entity: TerminalEntity) => {
    const { threadKey, terminalId } = entity;
    // A disconnected PTY returns to "starting" while its process can still be live.
    const exited = terminalRuntimeOf(threadKey, terminalId).status === "exited";
    return (exited || await confirmMuxTerminalClose(input.terminalTitle(threadKey, terminalId))) && stillSingle(entity);
  };
  const closeSingle = async (entity: TerminalEntity) => {
    if (!(await confirmEnd(entity))) return;
    const closed = await closeMuxTerminal(client, entity.threadKey, entity.terminalId);
    if (closed && stillSingle(entity)) latest.current.onShowSingle(chat(entity.threadKey));
  };

  const renderTerminal = (entity: TerminalEntity, paneId: string, hidden: boolean): ReactNode => {
    const key = terminalKey(entity.threadKey, entity.terminalId);
    const single = input.singleTerminal === entity;
    // Taken when the person acts: the Space or the pane may change while the host answers.
    const actionSpace = () => activeSpace(store.getSnapshot().spaces)?.id ?? null;
    const holds = (spaceId: string) => paneStillHolds(store.getSnapshot().spaces, spaceId, paneId, entity);
    const close = () => {
      if (single) { void closeSingle(entity); return; }
      const spaceId = actionSpace();
      void closeMuxTerminal(client, entity.threadKey, entity.terminalId).then((closed) => {
        if (!closed || spaceId === null || !holds(spaceId)) return;
        const result = store.detach(spaceId, paneId);
        if (result.dissolvedTo) latest.current.onShowSingle(result.dissolvedTo);
      });
    };
    const restart = () => {
      const spaceId = actionSpace();
      const folder = splitCwd(terminalRuntimeOf(entity.threadKey, entity.terminalId).cwd, entity.cwd);
      const requested = folder === "~" ? null : folder;
      const isRemote = threadKeyParts(entity.threadKey) !== null;
      void (async () => {
        if (single && !(await confirmEnd(entity))) return;
        let opened = await launchMuxTerminalDetailed(client, entity.threadKey, requested);
        if (!opened.ok && isRemote && requested !== null && (isMissingFolderError(opened.error) || isRemoteConfinementError(opened.error))) {
          opened = await launchMuxTerminalDetailed(client, entity.threadKey, null);
        }
        if (!opened.ok) { shortcutActionToast("error", t("mux.quickTerminal.failed"), opened.error ?? undefined); return; }
        const next: TerminalEntity = { ...entity, terminalId: opened.terminalId, cwd: opened.cwd || folder };
        if (single) {
          if (!stillSingle(entity)) {
            // Navigation cancelled the replacement. Keep the original terminal and release only our unused PTY.
            void closeMuxTerminal(client, next.threadKey, next.terminalId);
            return;
          }
          latest.current.onShowSingle(next);
        } else {
          if (spaceId === null || !holds(spaceId)) { openTerminalInDrawer(entity.threadKey, opened.terminalId); return; }
          store.updateLayout(spaceId, (layout) => setPaneContent(layout, paneId, contentOf(next)).state);
          focusMuxTerminal(next.threadKey, next.terminalId);
        }
        void closeMuxTerminal(client, entity.threadKey, entity.terminalId);
      })();
    };
    const body = (
      <TerminalPaneChrome
        threadId={entity.threadKey}
        terminalId={entity.terminalId}
        reach={reachOf(entity.threadKey)}
        machineName={input.machineName(entity.threadKey)}
        closeShortcut={muxShortcutLabel("closePane", input.platform)}
        notice={notices[key] ?? null}
        actions={{
          onCancel: close,
          onClose: close,
          onRetry: () => refreshTerminalWatch(entity.threadKey, entity.terminalId),
          onAttachLastLines: single ? null : () => { insertTerminalText(entity.threadKey, entity.terminalId, lastTerminalLines(terminalOutputTail(entity.threadKey, entity.terminalId), 50)); },
          onDismissNotice: () => setNotices((all) => Object.fromEntries(Object.entries(all).filter(([k]) => k !== key))),
          onRestart: restart,
        }}
      >
        <MuxTerminalPane standalone={single} threadId={entity.threadKey} terminalId={entity.terminalId} cwd={entity.cwd} visible={!hidden}
          onSplitPane={single ? undefined : (zone) => splitPaneAt(paneId, zone)}
          // The right panel shows the open chat's terminals only: a pane of another chat's terminal opens a new one beside itself.
          onNewTerminal={single || input.routeKey === entity.threadKey ? undefined : () => splitPaneAt(paneId, "right")} />
      </TerminalPaneChrome>
    );
    if (!single) return body;
    const machine = input.machineName(entity.threadKey);
    const cwd = terminalRuntimeOf(entity.threadKey, entity.terminalId).cwd.liveCwd ?? entity.cwd;
    const title = input.terminalTitle(entity.threadKey, entity.terminalId);
    const closeLabel = t("mux.terminal.close", { shortcut: muxShortcutLabel("closePane", input.platform) });
    return (
      <section key={key} className="goat-mux-pane" aria-label={title} data-focused="true" data-single-terminal="">
        <header className="goat-mux-pane-header">
          <PaneTitle title={title} onRename={(value) => rename(entity, value)} />
          <HintTooltip label={machine + " · " + cwd} side="bottom">
            <span className="goat-mux-pane-title goat-mux-location">{machine} · {cwd}</span>
          </HintTooltip>
          {headerExtras(entity)}
          <button type="button" className="goat-mux-ghost" data-open-chat="" onClick={() => input.onShowSingle(chat(entity.threadKey))}>{t("chat.openChat")}</button>
          <button type="button" className="goat-mux-ghost" data-single-restart="" onClick={restart}>{t("mux.terminal.restart")}</button>
          <HintTooltip label={closeLabel} side="bottom">
            <button type="button" className="goat2-pane-btn" data-single-close="" aria-label={closeLabel} onClick={(event) => { if (event.detail <= 1) close(); }}><CloseGlyph /></button>
          </HintTooltip>
        </header>
        <div className="goat-mux-pane-body">{body}</div>
      </section>
    );
  };

  const headerExtras = (entity: TerminalEntity): ReactNode => <TerminalHeaderExtras threadId={entity.threadKey} terminalId={entity.terminalId} />;
  const rename = (entity: TerminalEntity, title: string | null) => setTerminalManualTitle(entity.threadKey, entity.terminalId, title);

  return { isMounted: () => mounted.current, split, splitPaneAt, movePaneFocus, focusPaneContent, closeSingle, sendSelection, renderTerminal, headerExtras, rename };
}
