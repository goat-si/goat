// v1 ChatTerminalDrawers' per-thread mount. GOAT 2 opens terminals explicitly
// and places the IDs returned by the host in v1's persisted drawer layout.
import type { ScopedThreadRef, ThreadId, ResolvedKeybindingsConfig } from "@goat/contracts";
import { resolveTerminalSessionLabel } from "@goat/shared/terminalLabels";
import { useEffect, useEffectEvent, useLayoutEffect, useRef, useState } from "react";
import { useClient, useHostSelector } from "../../../host/HostProvider.tsx";
import type { TerminalSummary } from "../../../host/wire.ts";
import ThreadTerminalDrawer from "../../components/ThreadTerminalDrawer";
import {
  isTerminalCloseShortcut, isTerminalNewShortcut, isTerminalSplitShortcut, isTerminalSplitVerticalShortcut,
} from "../../keybindings";
import { confirmTerminalClose } from "../../lib/terminalCloseConfirm";
import { focusActiveDrawerTerminal, focusTerminal, isTerminalFocused } from "../../lib/terminalFocus";
import { type TerminalContextSelection } from "../../lib/terminalContext";
import { selectThreadTerminalUiState, useTerminalUiStateStore } from "../../terminalUiStateStore";
import { MAX_TERMINALS_PER_GROUP } from "../../types";
import {
  initialTerminalGrid, setTerminalMetadata, setTerminalVisible, terminalCommandValue,
} from "../state/terminal";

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

export function PersistentThreadTerminalDrawer({
  threadRef, threadId, active, composerHeight, launchContext, keybindings,
  splitShortcutLabel, splitVerticalShortcutLabel, newShortcutLabel, closeShortcutLabel,
}: Props) {
  const client = useClient();
  const connection = useHostSelector((snapshot) => snapshot.connection);
  const threadCwd = useHostSelector((snapshot) => snapshot.state.cards[threadId]?.engine.cwd);
  const cwd = launchContext?.cwd ?? threadCwd;
  const layout = useTerminalUiStateStore((state) => selectThreadTerminalUiState(state.terminalUiStateByThreadKey, threadRef));
  const visible = active && layout.terminalOpen;
  const [summaries, setSummaries] = useState<ReadonlyArray<TerminalSummary> | null>(null);
  const latest = useRef<ReadonlyArray<TerminalSummary> | null>(null);
  const revision = useRef(0);
  const [error, setError] = useState<string | null>(null);
  const [opening, setOpening] = useState(false);
  const openingRef = useRef(false);
  const listing = useRef(false);
  const closing = useRef(new Set<string>());
  const mounted = useRef(false);
  const visibleRef = useRef(false);
  const autoOpen = useRef(true);

  useLayoutEffect(() => {
    mounted.current = true;
    return () => {
      mounted.current = false;
      setTerminalMetadata(client, threadId, null);
    };
  }, [client, threadId]);
  useLayoutEffect(() => {
    visibleRef.current = visible;
    setTerminalVisible(threadId, visible);
    return () => {
      visibleRef.current = false;
      setTerminalVisible(threadId, false);
    };
  }, [threadId, visible]);

  const replaceSummaries = (next: ReadonlyArray<TerminalSummary>) => {
    latest.current = next;
    revision.current++;
    if (!mounted.current) return;
    setTerminalMetadata(client, threadId, next);
    setSummaries(next);
  };
  const report = (failure: unknown) => {
    if (mounted.current) setError(failure instanceof Error ? failure.message : String(failure));
  };

  const launch = async (direction?: "horizontal" | "vertical") => {
    if (!cwd || !latest.current || listing.current || openingRef.current || client.getSnapshot().connection !== "open") return;
    const start = currentLayout(threadRef);
    const group = start.terminalGroups.find(({ id }) => id === start.activeTerminalGroupId);
    if (direction && group && group.terminalIds.length >= MAX_TERMINALS_PER_GROUP) return;
    openingRef.current = true;
    setOpening(true);
    setError(null);
    try {
      const terminal = terminalCommandValue(await client.terminalOpen({ threadId, cwd, ...initialTerminalGrid }))?.terminal;
      if (!terminal) throw new Error("The host returned no terminal.");
      const store = useTerminalUiStateStore.getState();
      const wasOpen = currentLayout(threadRef).terminalOpen;
      const next = [...(latest.current ?? []), terminal];
      replaceSummaries(next);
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
    } catch (failure) {
      report(failure);
    } finally {
      openingRef.current = false;
      if (mounted.current) setOpening(false);
    }
  };

  const adoptList = useEffectEvent((next: ReadonlyArray<TerminalSummary>) => {
    const first = autoOpen.current;
    autoOpen.current = false;
    // The server owns the IDs. Keep v1's order and split layout for the IDs it still serves.
    const existing = currentLayout(threadRef).terminalIds;
    const existingIds = new Set(existing);
    const serverIds = new Set(next.map(({ terminalId }) => terminalId));
    const ids = [...existing.filter((id) => serverIds.has(id)), ...next
      .map(({ terminalId }) => terminalId).filter((id) => !existingIds.has(id))];
    useTerminalUiStateStore.getState().reconcileTerminalIds(threadRef, ids);
    replaceSummaries(next);
    setError(null);
    if (visible && first && ids.length === 0) void launch();
    else if (visible && first) focusActiveDrawerTerminal(threadRef);
  });
  const failList = useEffectEvent(report);
  useEffect(() => {
    if (connection !== "open") return;
    let subscribed = true;
    listing.current = true;
    const listedAtRevision = revision.current;
    void client.terminalList(threadId).then((result) => {
      if (!subscribed) return;
      listing.current = false;
      const terminals = terminalCommandValue(result)?.terminals;
      if (!terminals) throw new Error("The host returned no terminal list.");
      if (revision.current === listedAtRevision) adoptList(terminals);
    }).catch((failure: unknown) => {
      if (subscribed) failList(failure);
    });
    return () => {
      subscribed = false;
      listing.current = false;
    };
  }, [client, connection, threadId]);

  const close = async (terminalId: string) => {
    // The lifted viewport also reports its exit on a deferred callback. The
    // command may already have finished and removed that pane by then.
    if (closing.current.has(terminalId) || !latest.current?.some((entry) => entry.terminalId === terminalId)) return;
    closing.current.add(terminalId);
    setError(null);
    try {
      terminalCommandValue(await client.terminalClose(terminalId));
      replaceSummaries(latest.current?.filter((entry) => entry.terminalId !== terminalId) ?? []);
      useTerminalUiStateStore.getState().closeTerminal(threadRef, terminalId);
      if (visibleRef.current) focusActiveDrawerTerminal(threadRef);
    } catch (failure) {
      report(failure);
    } finally {
      closing.current.delete(terminalId);
    }
  };

  const labels = new Map(summaries?.map((summary) => [
    summary.terminalId, resolveTerminalSessionLabel(summary.terminalId, { label: summary.title }),
  ]));
  const handleTerminalKey = useEffectEvent((event: KeyboardEvent) => {
    if (event.repeat || event.isComposing || !isTerminalFocused()) return;
    const options = { context: { terminalOpen: true, terminalFocus: true } };
    if (isTerminalSplitShortcut(event, keybindings, options)) void launch("horizontal");
    else if (isTerminalSplitVerticalShortcut(event, keybindings, options)) void launch("vertical");
    else if (isTerminalNewShortcut(event, keybindings, options)) void launch();
    else if (isTerminalCloseShortcut(event, keybindings, options)) {
      const id = layout.activeTerminalId;
      if (id && labels.has(id)) {
        void confirmTerminalClose([labels.get(id)!]).then((confirmed) => {
          if (confirmed) void close(id);
        });
      }
    } else return;
    event.preventDefault();
  });
  useEffect(() => {
    if (!visible) return;
    const onKey = (event: KeyboardEvent) => handleTerminalKey(event);
    window.addEventListener("keydown", onKey, true);
    return () => window.removeEventListener("keydown", onKey, true);
  }, [visible]);

  if (!cwd) return null;
  const launchLocations = new Map(summaries?.map((summary) => [summary.terminalId, { cwd: summary.cwd }]));
  return (
    <div hidden={!visible}>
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
        terminalIds={layout.terminalIds.filter((id) => labels.has(id))}
        activeTerminalId={layout.activeTerminalId}
        terminalGroups={layout.terminalGroups}
        activeTerminalGroupId={layout.activeTerminalGroupId}
        onSplitTerminal={() => void launch("horizontal")}
        onSplitTerminalVertical={() => void launch("vertical")}
        onNewTerminal={() => void launch()}
        splitShortcutLabel={splitShortcutLabel}
        splitVerticalShortcutLabel={splitVerticalShortcutLabel}
        newShortcutLabel={newShortcutLabel}
        closeShortcutLabel={closeShortcutLabel}
        keybindings={keybindings}
        onActiveTerminalChange={(id) => {
          useTerminalUiStateStore.getState().setActiveTerminal(threadRef, id);
          if (visible) focusTerminal(threadRef, id);
        }}
        onCloseTerminal={(id) => void close(id)}
        onHeightChange={(height) => useTerminalUiStateStore.getState().setTerminalHeight(threadRef, height)}
        terminalLabelsById={labels}
        terminalLaunchLocationsById={launchLocations}
      />
    </div>
  );
}
