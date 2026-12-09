// P3-T panel move (PRD part3/sidebar.md "새로: 터미널을 서랍 ↔ 탭으로 옮기기, 같은 세션, 한 곳에만 그림"; R6 "서랍 → 탭 옮기기").
// New in GOAT 2: v1 @916b5ccc1b2 shows a terminal either in the drawer or in a right-panel terminal tab but has no move.
// The move uses v1's own ownership rule (PersistentThreadTerminals.tsx:123-129, ChatView.tsx:983-987): a terminal id
// held by a panel terminal surface is not the drawer's, so moving is two client store updates in one batch and never a
// terminal_open; the host watch stays mounted by the thread's registry (seam/state/threadTerminals.ts).
// TerminalMoveAction adds the move button to the lifted drawer's own action group (the floating group, or the terminal
// sidebar's header once there are two or more terminals) with that group's markup, without editing the lifted file.
// Listed in docs/PROVENANCE.md (P3-T panel move).
import type { ScopedThreadRef } from "@goat/contracts";
import { scopedThreadKey } from "@goat/client-runtime/environment";
import { useEffect, useLayoutEffect, useState, type ReactNode } from "react";
import { createPortal } from "react-dom";
import { useShallow } from "zustand/react/shallow";
import type { TerminalSummary } from "../../../../host/wire.ts";
import { PanelBottomIcon, PanelRightIcon } from "../../../components/solar";
import { Popover, PopoverPopup, PopoverTrigger } from "../../../components/ui/popover";
import { focusTerminal } from "../../../lib/terminalFocus";
import { selectThreadRightPanelState, useRightPanelStore } from "../../../rightPanelStore";
import { selectThreadTerminalUiState, useTerminalUiStateStore } from "../../../terminalUiStateStore";
import { MAX_TERMINALS_PER_GROUP } from "../../../types";

const NO_IDS: readonly string[] = [];

/** The drawer split a terminal left for a panel tab: its group and the pane before it (null: it was first). */
type DrawerOrigin = { readonly groupId: string; readonly after: string | null };
const drawerOrigins = new Map<string, DrawerOrigin>();
const originKey = (threadRef: ScopedThreadRef, terminalId: string) => `${scopedThreadKey(threadRef)}\0${terminalId}`;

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
  const { terminalHeight, terminalGroups } = selectThreadTerminalUiState(drawer.terminalUiStateByThreadKey, threadRef);
  // A pane of a split remembers its split, so moving it back rejoins it (S13 follow-up 4).
  const group = terminalGroups.find(({ terminalIds }) => terminalIds.includes(terminalId));
  if (group && group.terminalIds.length > 1) {
    const index = group.terminalIds.indexOf(terminalId);
    drawerOrigins.set(originKey(threadRef, terminalId), { groupId: group.id, after: group.terminalIds[index - 1] ?? null });
  } else drawerOrigins.delete(originKey(threadRef, terminalId));
  drawer.closeTerminal(threadRef, terminalId);
  drawer.setTerminalHeight(threadRef, terminalHeight);
  useRightPanelStore.getState().openTerminal(threadRef, terminalId);
  focusTerminal(threadRef, terminalId);
}

/** Right-panel tab -> drawer: the tab lets the terminal go (the tab closes with its last terminal) and the drawer takes
 * it back into the split it came from when that group is still there with room (after the pane it followed, else at the
 * end, in the group's direction), otherwise as a new group (v1 newTerminal); either way the drawer opens. */
export function movePanelTerminalToDrawer(threadRef: ScopedThreadRef, surfaceId: string, terminalId: string): void {
  useRightPanelStore.getState().closeTerminal(threadRef, surfaceId, terminalId);
  const key = originKey(threadRef, terminalId);
  const origin = drawerOrigins.get(key);
  drawerOrigins.delete(key);
  const drawer = useTerminalUiStateStore.getState();
  const { terminalGroups } = selectThreadTerminalUiState(drawer.terminalUiStateByThreadKey, threadRef);
  const group = origin && terminalGroups.find(({ id }) => id === origin.groupId);
  const lastPane = group?.terminalIds.at(-1);
  if (group && lastPane !== undefined && group.terminalIds.length < MAX_TERMINALS_PER_GROUP) {
    // v1's split inserts after the active pane of the active group and sets the group's direction.
    const anchor = origin.after !== null && group.terminalIds.includes(origin.after) ? origin.after : lastPane;
    drawer.setActiveTerminal(threadRef, anchor);
    if (group.splitDirection === "vertical") drawer.splitTerminalVertical(threadRef, terminalId);
    else drawer.splitTerminal(threadRef, terminalId);
  } else drawer.newTerminal(threadRef, terminalId);
  focusTerminal(threadRef, terminalId);
}

export const MOVE_TO_PANEL_LABEL = "Move terminal to right panel";
export const MOVE_TO_DRAWER_LABEL = "Move terminal to drawer";

/** v1 ThreadTerminalDrawer.tsx:1077-1120 TerminalActionButton (hover tooltip with the label). A disabled button (P3-T TUI
 * hand-off) stays focusable and hoverable so its tooltip and accessible description can say why. */
export function ActionButton({ label, className, onClick, children, disabledReason = null, data }: {
  label: string; className: string; onClick: () => void; children: ReactNode;
  disabledReason?: string | null; data?: Record<`data-${string}`, string>;
}) {
  const disabled = disabledReason !== null;
  return (
    <Popover>
      <PopoverTrigger openOnHover delay={100} render={<button type="button" className={disabled ? `${className} opacity-50` : className}
        onClick={disabled ? undefined : onClick} aria-label={label} aria-disabled={disabled || undefined}
        {...(disabled ? { "aria-description": disabledReason } : {})} {...data} />}>
        {children}
      </PopoverTrigger>
      <PopoverPopup tooltipStyle side="bottom" sideOffset={6} align="center" className="pointer-events-none select-none">
        {disabled ? disabledReason : label}
      </PopoverPopup>
    </Popover>
  );
}

/** The lifted drawer's action group inside root (the parent of its Split button), re-read after every render. */
export function useDrawerActionGroup(root: HTMLElement | null): HTMLElement | null {
  const [group, setGroup] = useState<HTMLElement | null>(null);
  useLayoutEffect(() => {
    const split = root?.querySelector<HTMLElement>('button[aria-label^="Split Terminal Horizontally"]');
    const next = split?.parentElement ?? null;
    if (next !== group) setGroup(next);
  });
  return group;
}

/** The button markup of the drawer's action group: the terminal sidebar header's bordered full-height buttons, or the
 * floating group's divider and padded button. */
export function drawerActionButton(sidebar: boolean, props: Omit<Parameters<typeof ActionButton>[0], "className">): ReactNode {
  return sidebar ? (
    <ActionButton {...props} className="inline-flex h-full w-6 items-center justify-center border-l border-border/70 text-foreground/90 transition-colors hover:bg-accent/70" />
  ) : (
    <>
      <div className="h-4 w-px bg-border/80" />
      <ActionButton {...props} className="inline-flex size-6 items-center justify-center text-foreground/90 transition-colors hover:bg-accent" />
    </>
  );
}

/**
 * The move button, appended to the lifted drawer's action group inside root. sidebar: the drawer shows its terminal
 * sidebar (two or more terminals, ThreadTerminalDrawer.tsx:1473), whose header group uses bordered full-height buttons
 * (:1745-1790); otherwise the floating group's dividers and padded buttons (:1667-1715).
 */
export function TerminalMoveAction({ root, sidebar, to, onMove }: { root: HTMLElement | null; sidebar: boolean; to: "panel" | "drawer"; onMove: () => void }) {
  const group = useDrawerActionGroup(root);
  if (!group) return null;
  const label = to === "panel" ? MOVE_TO_PANEL_LABEL : MOVE_TO_DRAWER_LABEL;
  const icon = to === "panel" ? <PanelRightIcon className="size-3.25" /> : <PanelBottomIcon className="size-3.25" />;
  return createPortal(drawerActionButton(sidebar, { label, onClick: onMove, children: icon }), group);
}
