// P3-T panel move (PRD part3/sidebar.md "새로: 터미널을 서랍 ↔ 탭으로 옮기기, 같은 세션, 한 곳에만 그림"; R6 "서랍 → 탭 옮기기").
// New in GOAT 2: v1 @916b5ccc1b2 shows a terminal either in the drawer or in a right-panel terminal tab but has no move.
// The move uses v1's own ownership rule (PersistentThreadTerminals.tsx:123-129, ChatView.tsx:983-987): a terminal id
// held by a panel terminal surface is not the drawer's, so moving is two client store updates in one batch and never a
// terminal_open; the host watch stays mounted by the thread's registry (seam/state/threadTerminals.ts).
// TerminalMoveAction adds the move button to the lifted drawer's own action group (the floating group, or the terminal
// sidebar's header once there are two or more terminals) with that group's markup, without editing the lifted file.
// Listed in docs/PROVENANCE.md (P3-T panel move).
import type { ScopedThreadRef } from "@goat/contracts";
import { useEffect, useLayoutEffect, useState, type ReactNode } from "react";
import { createPortal } from "react-dom";
import { useShallow } from "zustand/react/shallow";
import type { TerminalSummary } from "../../../../host/wire.ts";
import { PanelBottomIcon, PanelRightIcon } from "../../../components/solar";
import { Popover, PopoverPopup, PopoverTrigger } from "../../../components/ui/popover";
import { focusTerminal } from "../../../lib/terminalFocus";
import { selectThreadRightPanelState, useRightPanelStore } from "../../../rightPanelStore";
import { selectThreadTerminalUiState, useTerminalUiStateStore } from "../../../terminalUiStateStore";

const NO_IDS: readonly string[] = [];

/** The thread's terminal ids that right-panel terminal tabs hold (v1 panelTerminalIds). */
export function usePanelTerminalIds(threadRef: ScopedThreadRef | null): readonly string[] {
  return useRightPanelStore(useShallow((state) => threadRef === null ? NO_IDS
    : selectThreadRightPanelState(state.byThreadKey, threadRef).surfaces
      .flatMap((surface) => (surface.kind === "terminal" ? surface.terminalIds : []))));
}

/** Terminal tabs hold only terminals the host lists (as the drawer's adoptList does for its layout): an id the thread's
 * terminal list lacks leaves its tab, and a tab left with none closes (rightPanelStore closeTerminal). summaries also
 * carries this client's own opens, so a tab's new terminal is listed before the tab gets it. */
export function useReconcilePanelTerminals(threadRef: ScopedThreadRef, summaries: ReadonlyArray<TerminalSummary> | null): void {
  useEffect(() => {
    if (summaries === null) return;
    const listed = new Set(summaries.map(({ terminalId }) => terminalId));
    const store = useRightPanelStore.getState();
    for (const surface of selectThreadRightPanelState(store.byThreadKey, threadRef).surfaces) {
      if (surface.kind !== "terminal") continue;
      for (const terminalId of surface.terminalIds) {
        if (!listed.has(terminalId)) store.closeTerminal(threadRef, surface.id, terminalId);
      }
    }
  }, [threadRef, summaries]);
}

/** Drawer -> right-panel tab: the drawer lets the terminal go (suppressed, so a host list does not adopt it back) and
 * v1's openTerminal opens a terminal tab for the same id and shows the panel. v1's closeTerminal resets the drawer's
 * layout when its last terminal goes (terminalUiStateStore.ts:411-412), height included; a move keeps the height. */
export function moveDrawerTerminalToPanel(threadRef: ScopedThreadRef, terminalId: string): void {
  const drawer = useTerminalUiStateStore.getState();
  const { terminalHeight } = selectThreadTerminalUiState(drawer.terminalUiStateByThreadKey, threadRef);
  drawer.closeTerminal(threadRef, terminalId);
  drawer.setTerminalHeight(threadRef, terminalHeight);
  useRightPanelStore.getState().openTerminal(threadRef, terminalId);
  focusTerminal(threadRef, terminalId);
}

/** Right-panel tab -> drawer: the tab lets the terminal go (the tab closes with its last terminal) and the drawer takes
 * it as a new group, opening the drawer (v1 newTerminal). */
export function movePanelTerminalToDrawer(threadRef: ScopedThreadRef, surfaceId: string, terminalId: string): void {
  useRightPanelStore.getState().closeTerminal(threadRef, surfaceId, terminalId);
  useTerminalUiStateStore.getState().newTerminal(threadRef, terminalId);
  focusTerminal(threadRef, terminalId);
}

export const MOVE_TO_PANEL_LABEL = "Move terminal to right panel";
export const MOVE_TO_DRAWER_LABEL = "Move terminal to drawer";

/** v1 ThreadTerminalDrawer.tsx:1077-1120 TerminalActionButton (hover tooltip with the label). */
function ActionButton({ label, className, onClick, children }: { label: string; className: string; onClick: () => void; children: ReactNode }) {
  return (
    <Popover>
      <PopoverTrigger openOnHover render={<button type="button" className={className} onClick={onClick} aria-label={label} />}>
        {children}
      </PopoverTrigger>
      <PopoverPopup tooltipStyle side="bottom" sideOffset={6} align="center" className="pointer-events-none select-none">
        {label}
      </PopoverPopup>
    </Popover>
  );
}

/**
 * The move button, appended to the lifted drawer's action group inside root. sidebar: the drawer shows its terminal
 * sidebar (two or more terminals, ThreadTerminalDrawer.tsx:1473), whose header group uses bordered full-height buttons
 * (:1745-1790); otherwise the floating group's dividers and padded buttons (:1667-1715).
 */
export function TerminalMoveAction({ root, sidebar, to, onMove }: { root: HTMLElement | null; sidebar: boolean; to: "panel" | "drawer"; onMove: () => void }) {
  const [group, setGroup] = useState<HTMLElement | null>(null);
  useLayoutEffect(() => {
    const split = root?.querySelector<HTMLElement>('button[aria-label^="Split Terminal Horizontally"]');
    const next = split?.parentElement ?? null;
    if (next !== group) setGroup(next);
  });
  if (!group) return null;
  const label = to === "panel" ? MOVE_TO_PANEL_LABEL : MOVE_TO_DRAWER_LABEL;
  const icon = to === "panel" ? <PanelRightIcon className="size-3.25" /> : <PanelBottomIcon className="size-3.25" />;
  return createPortal(sidebar ? (
    <ActionButton label={label} onClick={onMove}
      className="inline-flex h-full items-center border-l border-border/70 px-1 text-foreground/90 transition-colors hover:bg-accent/70">
      {icon}
    </ActionButton>
  ) : (
    <>
      <div className="h-4 w-px bg-border/80" />
      <ActionButton label={label} onClick={onMove} className="p-1 text-foreground/90 transition-colors hover:bg-accent">{icon}</ActionButton>
    </>
  ), group);
}
