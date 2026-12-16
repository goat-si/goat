// GOAT 2 seam (Wave B-2): Anchored popover menu for "Fork from this response" when the thread can
// fork into either the current workspace/worktree or a new git worktree.
import { useEffect, useRef } from "react";
import { GitBranchIcon, GitForkIcon } from "../components/solar";
import { useWebT } from "../i18n/index.ts";
import { useLatestRef } from "../lib/useLatest.ts";

export interface TurnForkMenuState {
  readonly sourceThreadId: string;
  readonly runId: string;
  readonly anchor: { readonly x: number; readonly y: number };
  readonly inWorktree: boolean;
  /** Draft placed in the new thread's composer (Fork on a user message forks before it with its prompt). */
  readonly initialDraft?: string | undefined;
}

export interface TurnForkMenuProps {
  readonly state: TurnForkMenuState;
  readonly busy: boolean;
  readonly onForkCurrent: () => void;
  readonly onForkNewWorktree: () => void;
  readonly onClose: () => void;
}

const MENU_WIDTH = 248;
const MENU_HEIGHT = 92;
const VIEWPORT_PADDING = 8;

export function TurnForkMenu({
  state,
  busy,
  onForkCurrent,
  onForkNewWorktree,
  onClose,
}: TurnForkMenuProps) {
  const menuRef = useRef<HTMLDivElement | null>(null);
  const t = useWebT();
  // Read through a ref: the parent passes `onClose` inline, and keying the effect on it re-ran the initial focus on
  // every parent render, pulling keyboard focus back to the first item while a reply streamed.
  const onCloseRef = useLatestRef(onClose);

  // ratchet-allow react-effect-hooks -- manages menu initial focus and window Escape/outside-click dismissal listeners
  useEffect(() => {
    const firstItem = menuRef.current?.querySelector<HTMLButtonElement>('[role="menuitem"]');
    firstItem?.focus();
    const onKeyDown = (event: KeyboardEvent) => {
      if (event.key === "Escape") {
        event.preventDefault();
        event.stopPropagation();
        onCloseRef.current();
        return;
      }
      if (event.key === "ArrowDown" || event.key === "ArrowUp") {
        const items = [...(menuRef.current?.querySelectorAll<HTMLButtonElement>('[role="menuitem"]') ?? [])];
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
    };
  }, [onCloseRef, state]);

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

  return (
    <div
      ref={menuRef}
      role="menu"
      aria-label={t("timeline.fork.menuAria")}
      data-turn-fork-menu=""
      style={{ position: "fixed", left, top, width: MENU_WIDTH }}
      className="z-popover flex flex-col gap-0.5 rounded-lg border border-border bg-popover p-1 text-popover-foreground shadow-lg"
    >
      <button
        type="button"
        role="menuitem"
        data-turn-fork-option="same"
        disabled={busy}
        onClick={onForkCurrent}
        className="flex w-full cursor-pointer items-center gap-2 rounded-md px-2.5 py-1.5 text-left text-xs text-popover-foreground transition-colors hover:bg-accent hover:text-accent-foreground focus-visible:bg-accent focus-visible:text-accent-foreground focus-visible:outline-none disabled:cursor-not-allowed disabled:opacity-50"
      >
        <GitForkIcon className="size-3.5 shrink-0 text-muted-foreground" />
        <span className="min-w-0 flex-1 truncate">
          {busy ? t("editFromHere.forking") : state.inWorktree ? t("timeline.fork.sameWorktree") : t("timeline.fork.here")}
        </span>
      </button>
      <button
        type="button"
        role="menuitem"
        data-turn-fork-option="worktree"
        disabled={busy}
        onClick={onForkNewWorktree}
        className="flex w-full cursor-pointer items-center gap-2 rounded-md px-2.5 py-1.5 text-left text-xs text-popover-foreground transition-colors hover:bg-accent hover:text-accent-foreground focus-visible:bg-accent focus-visible:text-accent-foreground focus-visible:outline-none disabled:cursor-not-allowed disabled:opacity-50"
      >
        <GitBranchIcon className="size-3.5 shrink-0 text-muted-foreground" />
        <span className="min-w-0 flex-1 truncate">
          {busy ? t("editFromHere.forking") : t("timeline.fork.newWorktree")}
        </span>
      </button>
    </div>
  );
}
