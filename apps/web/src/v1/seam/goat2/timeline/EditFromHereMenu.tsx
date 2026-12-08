// GOAT 2 seam: Anchored popover for "Edit from here" on a user message, offering
// primary "Fork & edit from here" and secondary "Restore files in this thread".
import { useEffect, useRef } from "react";
import { useLatestRef } from "../../../../lib/useLatest.ts";
import { GitForkIcon, RotateCcwIcon } from "../../../components/solar";
import { useWebT } from "../../../../i18n/index.ts";
import type { CheckpointRollbackDialogRequest } from "./CheckpointRollbackDialog.tsx";

export interface EditFromHereMenuState {
  readonly request: CheckpointRollbackDialogRequest;
  readonly anchor: { readonly x: number; readonly y: number };
  readonly canFork: boolean;
}

export interface EditFromHereMenuProps {
  readonly state: EditFromHereMenuState;
  readonly busy: boolean;
  readonly onForkAndEdit: () => void;
  readonly onRestoreFiles: () => void;
  readonly onCopyPrompt: () => void;
  readonly checkpointPending: "hidden" | "checking" | "error" | null;
  readonly onRetry: () => void;
  readonly onClose: () => void;
}

const MENU_WIDTH = 280;
const MENU_HEIGHT = 120;
const VIEWPORT_PADDING = 8;

const ENABLED_MENU_ITEM_SELECTOR =
  '[role="menuitem"]:not(:disabled):not([aria-disabled="true"])';

export function EditFromHereMenu({
  state,
  busy,
  onForkAndEdit,
  onRestoreFiles,
  onCopyPrompt,
  checkpointPending,
  onRetry,
  onClose,
}: EditFromHereMenuProps) {
  const tr = useWebT();
  const menuRef = useRef<HTMLDivElement | null>(null);
  const onCloseRef = useLatestRef(onClose);

  const canFork = state.canFork;

  // ratchet-allow react-effect-hooks -- manages menu initial focus, focus restoration, and Escape/Arrow/outside-click listeners
  useEffect(() => {
    const previousFocus =
      document.activeElement instanceof HTMLElement ? document.activeElement : null;
    const firstItem =
      menuRef.current?.querySelector<HTMLButtonElement>(ENABLED_MENU_ITEM_SELECTOR);
    firstItem?.focus();

    const restoreFocus = () => {
      if (previousFocus?.isConnected) {
        previousFocus.focus();
      }
    };

    const onKeyDown = (event: KeyboardEvent) => {
      if (event.key === "Escape") {
        event.preventDefault();
        event.stopPropagation();
        restoreFocus();
        onCloseRef.current();
        return;
      }
      if (event.key === "ArrowDown" || event.key === "ArrowUp") {
        const items = [
          ...(menuRef.current?.querySelectorAll<HTMLButtonElement>(ENABLED_MENU_ITEM_SELECTOR) ?? []),
        ];
        if (items.length === 0) return;
        event.preventDefault();
        const currentIndex = items.findIndex((el) => el === document.activeElement);
        const delta = event.key === "ArrowDown" ? 1 : -1;
        const nextIndex = currentIndex < 0 ? 0 : (currentIndex + delta + items.length) % items.length;
        items[nextIndex]?.focus();
      }
    };
    const onPointerDown = (event: PointerEvent) => {
      const target = event.target;
      if (target instanceof Node && menuRef.current?.contains(target)) return;
      onCloseRef.current();
    };
    window.addEventListener("keydown", onKeyDown, true);
    window.addEventListener("pointerdown", onPointerDown, true);
    return () => {
      window.removeEventListener("keydown", onKeyDown, true);
      window.removeEventListener("pointerdown", onPointerDown, true);
      if (menuRef.current?.contains(document.activeElement)) {
        restoreFocus();
      }
    };
  }, [state, canFork]);

  const viewportWidth = typeof window !== "undefined" ? window.innerWidth : 1024;
  const viewportHeight = typeof window !== "undefined" ? window.innerHeight : 768;
  const left = Math.max(
    VIEWPORT_PADDING,
    Math.min(state.anchor.x, viewportWidth - MENU_WIDTH - VIEWPORT_PADDING),
  );
  const top = Math.max(
    VIEWPORT_PADDING,
    Math.min(state.anchor.y + 6, viewportHeight - MENU_HEIGHT - VIEWPORT_PADDING),
  );

  const forkDisabled = busy || !canFork || checkpointPending !== null;

  return (
    <div
      ref={menuRef}
      role="menu"
      aria-label={tr("editFromHere.menuLabel")}
      data-edit-from-here-menu=""
      style={{ position: "fixed", left, top, width: MENU_WIDTH }}
      className="z-popover flex flex-col gap-0.5 rounded-lg border border-border bg-popover p-1 text-popover-foreground shadow-lg"
    >
      <button
        type="button"
        role="menuitem"
        data-edit-from-here-option="fork"
        aria-disabled={forkDisabled ? "true" : undefined}
        onClick={(event) => {
          if (forkDisabled) {
            event.preventDefault();
            return;
          }
          onForkAndEdit();
        }}
        className="flex w-full cursor-pointer items-start gap-2 rounded-md px-2.5 py-1.5 text-left text-xs text-popover-foreground transition-colors hover:bg-accent hover:text-accent-foreground focus-visible:bg-accent focus-visible:text-accent-foreground focus-visible:outline-none aria-disabled:cursor-not-allowed aria-disabled:opacity-50 aria-disabled:hover:bg-transparent aria-disabled:hover:text-popover-foreground"
      >
        <GitForkIcon className="mt-0.5 size-3.5 shrink-0 text-muted-foreground" />
        <span className="flex min-w-0 flex-1 flex-col">
          <span className="truncate font-medium">
            {busy ? tr("editFromHere.forking") : tr("editFromHere.forkAndEdit")}
          </span>
          {!canFork ? (
            <span className="text-xs text-muted-foreground">
              {tr("editFromHere.forkUnavailableFirstMessage")}
            </span>
          ) : null}
        </span>
      </button>
      <button
        type="button"
        role="menuitem"
        data-edit-from-here-option="restore"
        aria-disabled={busy || checkpointPending !== null || undefined}
        onClick={() => { if (!busy && checkpointPending === null) onRestoreFiles(); }}
        className="flex w-full cursor-pointer items-start gap-2 rounded-md px-2.5 py-1.5 text-left text-xs text-popover-foreground transition-colors hover:bg-accent hover:text-accent-foreground focus-visible:bg-accent focus-visible:text-accent-foreground focus-visible:outline-none aria-disabled:cursor-not-allowed aria-disabled:opacity-50 aria-disabled:hover:bg-transparent"
      >
        <RotateCcwIcon className="mt-0.5 size-3.5 shrink-0 text-muted-foreground" />
        <span className="flex min-w-0 flex-1 flex-col">
          <span className="truncate font-medium">{tr("editFromHere.restoreFiles")}</span>
          <span className="text-xs text-muted-foreground">
            {checkpointPending ? tr(checkpointPending === "error" ? "rollback.dialog.checkFailed" : "rollback.checkpoints.checking") : tr("editFromHere.restoreFilesSubtitle")}
          </span>
        </span>
      </button>
      {checkpointPending === "error" ? <button type="button" role="menuitem" className="px-2.5 text-left text-xs text-muted-foreground underline" onClick={onRetry}>{tr("rollback.dialog.retry")}</button> : null}
      <button type="button" role="menuitem" data-edit-from-here-option="copy" className="rounded-md px-2.5 py-1.5 text-left text-xs hover:bg-accent" onClick={onCopyPrompt}>{tr("rollback.checkpoints.copyPrompt")}</button>
    </div>
  );
}
