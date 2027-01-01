// P3-T: closing a right-panel terminal tab closes its host terminals, as v1 @916b5ccc1b2
// hooks/useRightPanelSurfaceClose.ts:44-63,105-142 does. Closing one or more terminal tabs with live PTYs asks first
// (confirmTerminalClose with each tab's active terminal first); already-exited terminals (live: false) close without
// prompting. Each closed tab's terminals leave the drawer layout
// (terminalUiStateStore.closeTerminal) and get terminal_close through the thread's registry, so none keeps running
// unseen. The tab leaves the store first and the active tab last (v1 finishClose :83-104). A terminal_close the host
// refuses gets v1's fallback, exit typed into the terminal (useThreadTerminalActions.ts:136-160), and, new in GOAT 2
// since v1 shows that failure nowhere, the terminal comes back in an open terminal tab whose place shows the error.
// Other surface kinds keep P3-W's store closes (V1ThreadRightPanel.tsx). When side chat tabs are among a multi-tab close
// they leave through their archive path and the rest close here with closeListed. Listed in docs/PROVENANCE.md (P3-T panel move).
// onClosed hears the tabs that actually left the panel this way (after the store close), so a Browser tab whose page
// lives in a host's browser is closed there too (browser/hostBrowserTabClose.ts). A cancelled terminal close and a store
// close that changed nothing (its anchor tab already gone) report nothing.
import type { ScopedThreadRef } from "@goat2/contracts";
import { confirmTerminalClose } from "../lib/terminalCloseConfirm";
import { focusPanelTerminalAfterClose } from "../lib/terminalFocus";
import { selectThreadRightPanelState, useRightPanelStore, type RightPanelSurface } from "../rightPanelStore";
import { useTerminalUiStateStore } from "../terminalUiStateStore";
import type { ThreadTerminals } from "../state/threadTerminals";
import { webT } from "../i18n/index.ts";
import { terminalDisplayLabel } from "./terminalLabels";
import { getTerminalLabel, resolveTerminalSessionLabel } from "@goat2/client/terminal-labels";

type TerminalSurface = Extract<RightPanelSurface, { kind: "terminal" }>;
type SideChatSurface = Extract<RightPanelSurface, { kind: "side-chat"; threadId: string }>;

const isSideChatTab = (surface: RightPanelSurface): surface is SideChatSurface =>
  surface.kind === "side-chat" && "threadId" in surface;

function labelOf(registry: ThreadTerminals, terminalId: string): string {
  const summary = registry.getState().summaries?.find((entry) => entry.terminalId === terminalId);
  const label = summary ? resolveTerminalSessionLabel(terminalId, { label: summary.title }) : getTerminalLabel(terminalId);
  return terminalDisplayLabel(label, webT);
}

function releaseTerminals(ref: ScopedThreadRef, registry: ThreadTerminals, surface: TerminalSurface) {
  for (const terminalId of surface.terminalIds) {
    useTerminalUiStateStore.getState().closeTerminal(ref, terminalId);
    void registry.close(terminalId, "panel", () => {}, () => {
      void registry.typeExit(terminalId).catch(() => undefined);
      useRightPanelStore.getState().openTerminal(ref, terminalId);
    });
  }
}

function liveTerminalLabels(
  registry: ThreadTerminals,
  surfaces: readonly RightPanelSurface[],
): string[] {
  const summaries = registry.getState().summaries;
  const seen = new Set<string>();
  const labels: string[] = [];
  for (const surface of surfaces) {
    if (surface.kind !== "terminal") continue;
    const orderedIds = [
      surface.activeTerminalId,
      ...surface.terminalIds.filter((terminalId) => terminalId !== surface.activeTerminalId),
    ];
    for (const terminalId of orderedIds) {
      if (seen.has(terminalId)) continue;
      seen.add(terminalId);
      const summary = summaries?.find((entry) => entry.terminalId === terminalId);
      // Skip confirmation only when the host explicitly reports the PTY already exited.
      if (summary && !summary.live) continue;
      labels.push(labelOf(registry, terminalId));
    }
  }
  return labels;
}

/** Closes surfaces with closeInStore (P3-W's store close for them), then the terminals of the terminal tabs among them. */
function finishClose(
  ref: ScopedThreadRef,
  registry: ThreadTerminals,
  closeInStore: () => readonly RightPanelSurface[],
) {
  const activeId = selectThreadRightPanelState(useRightPanelStore.getState().byThreadKey, ref).activeSurfaceId;
  const removed = closeInStore();
  if (removed.length === 0) return;
  const ordered = removed.toSorted((left, right) => Number(left.id === activeId) - Number(right.id === activeId));
  for (const surface of ordered) if (surface.kind === "terminal") releaseTerminals(ref, registry, surface);
  focusPanelTerminalAfterClose(ref, activeId);
}

/**
 * The right panel's four close actions over the store's own closes. registry null (no workspace folder, so no host
 * terminals: v1 without terminal access) or no terminal tab among the closed ones: the store close alone.
 */
export function terminalSurfaceCloses(
  ref: ScopedThreadRef,
  registry: ThreadTerminals | null,
  onClosed: (closed: readonly RightPanelSurface[]) => void = () => undefined,
) {
  const store = useRightPanelStore.getState;
  const surfaces = () => selectThreadRightPanelState(store().byThreadKey, ref).surfaces;
  // The store close, reporting the live surfaces it actually removed (so mid-dialog splits release too).
  const reporting = (closeInStore: () => void) => (): readonly RightPanelSurface[] => {
    const before = surfaces();
    closeInStore();
    const after = new Set(surfaces().map((surface) => surface.id));
    const removed = before.filter((surface) => !after.has(surface.id));
    if (removed.length > 0) onClosed(removed);
    return removed;
  };
  const closeMany = (
    toClose: readonly RightPanelSurface[],
    closeInStore: () => void,
    onConfirmed?: () => void,
  ) => {
    const close = reporting(closeInStore);
    if (registry === null || !toClose.some((surface) => surface.kind === "terminal")) {
      close();
      onConfirmed?.();
      return;
    }
    const labels = liveTerminalLabels(registry, toClose);
    const [first, ...rest] = labels;
    if (first === undefined) {
      finishClose(ref, registry, close);
      onConfirmed?.();
      return;
    }
    const confirmedIds = new Set(toClose.map((surface) => surface.id));
    void confirmTerminalClose([first, ...rest]).then((confirmed) => {
      if (!confirmed) return;
      // Close only confirmed snapshot IDs still open, reading live surfaces so splits added mid-dialog
      // release and neither newly opened nor reordered unconfirmed tabs are closed.
      const closeConfirmed = reporting(() => {
        for (const surface of surfaces()) {
          if (confirmedIds.has(surface.id)) store().closeSurface(ref, surface.id);
        }
      });
      finishClose(ref, registry, closeConfirmed);
      onConfirmed?.();
    });
  };
  return {
    /** One tab. A terminal tab asks first; cancel keeps the tab and its terminals. */
    closeSurface(surface: RightPanelSurface): void {
      const closeInStore = reporting(() => store().closeSurface(ref, surface.id));
      if (registry === null || surface.kind !== "terminal") {
        closeInStore();
        return;
      }
      const others = surface.terminalIds.filter((terminalId) => terminalId !== surface.activeTerminalId);
      void confirmTerminalClose([labelOf(registry, surface.activeTerminalId), ...others.map((id) => labelOf(registry, id))])
        .then((confirmed) => { if (confirmed) finishClose(ref, registry, closeInStore); });
    },
    closeOtherSurfaces(surface: RightPanelSurface): void {
      const all = surfaces();
      const targets = all.some((entry) => entry.id === surface.id)
        ? all.filter((entry) => entry.id !== surface.id)
        : [];
      closeMany(targets, () => store().closeOtherSurfaces(ref, surface.id));
    },
    closeSurfacesToRight(surface: RightPanelSurface): void {
      const all = surfaces();
      const index = all.findIndex((entry) => entry.id === surface.id);
      closeMany(index < 0 ? [] : all.slice(index + 1), () => store().closeSurfacesToRight(ref, surface.id));
    },
    closeAllSurfaces(): void {
      closeMany(surfaces(), () => store().closeAllSurfaces(ref));
    },
    /**
     * Multi-tab close for non-side-chat tabs when side chat tabs are archived separately
     * (P3-T side chat tabs, V1ThreadRightPanel.tsx); still confirms before killing live PTYs,
     * and invokes onConfirmed only once confirmation succeeds (synchronously when no prompt is needed).
     */
    closeListed(toClose: readonly RightPanelSurface[], onConfirmed?: () => void): void {
      closeMany(
        toClose,
        () => { for (const surface of toClose) store().closeSurface(ref, surface.id); },
        onConfirmed,
      );
    },
    /** Closes non-side-chat tabs (confirming live PTYs first), then archives side-chat tabs still open. */
    closeSideChatsAfter(
      closed: readonly RightPanelSurface[],
      onCloseSideChats: (threadIds: readonly string[]) => void,
    ): void {
      const sideChats = closed.filter(isSideChatTab);
      this.closeListed(
        closed.filter((surface) => !isSideChatTab(surface)),
        () => {
          const openIds = new Set(surfaces().map((surface) => surface.id));
          const stillOpen = sideChats.filter((surface) => openIds.has(surface.id)).map((surface) => surface.threadId);
          if (stillOpen.length > 0) onCloseSideChats(stillOpen);
        },
      );
    },
  };
}
