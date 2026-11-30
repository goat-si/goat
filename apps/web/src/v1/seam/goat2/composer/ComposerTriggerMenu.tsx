// Floating composer trigger popover (@ / # / $ / /, W5-S2).
// Portaled into the [data-v1][data-v1-portal] root (matching v1-lift.py portal convention) and anchored
// cleanly above [data-chat-composer-form="true"].
// Adapted from GOAT v1 apps/web/src/components/chat/ComposerCommandMenu.tsx (@916b5ccc1b2, MIT; docs/PROVENANCE.md).
import { memo, useEffect, useLayoutEffect, useMemo, useRef, useState, type CSSProperties } from "react";
import { createPortal } from "react-dom";
import {
  BoxIcon,
  CpuIcon,
  FileIcon,
  FolderIcon,
  GitForkIcon,
  GitPullRequestArrowIcon,
  GlobeIcon,
  LoaderCircleIcon,
  MessagesSquareIcon,
  SparklesIcon,
  TerminalIcon,
} from "../../../components/solar";
import { cn } from "../../../lib/utils";
import { v1PortalRoot } from "../../base-ui/portalRoot.ts";
import type { ComposerTriggerKind } from "./composerTriggerEngine.ts";
import type { ComposerTriggerItem } from "./useComposerTriggerSources.ts";

export interface ComposerTriggerMenuProps {
  readonly open: boolean;
  readonly triggerKind: ComposerTriggerKind | null;
  readonly items: ReadonlyArray<ComposerTriggerItem>;
  readonly highlightedIndex: number;
  readonly isLoading: boolean;
  readonly emptyMessage: string;
  readonly onHighlightIndex: (index: number) => void;
  readonly onSelect: (item: ComposerTriggerItem) => void;
  readonly onDismiss: () => void;
  /** Optional explicit anchor element; defaults to closest `[data-chat-composer-form="true"]`. */
  readonly anchorElement?: HTMLElement | null;
}

function menuAriaLabel(kind: ComposerTriggerKind | null): string {
  switch (kind) {
    case "path":
      return "Mention files, tabs, threads, or models";
    case "skill":
      return "Insert skill";
    case "slash-command":
      return "Slash commands";
    case "pull-request":
      return "Mention pull request";
    default:
      return "Composer suggestions";
  }
}

function ItemIcon({ item }: { readonly item: ComposerTriggerItem }) {
  const iconClass = "size-3.5 shrink-0 text-muted-foreground";
  switch (item.kind) {
    case "path":
      return item.pathKind === "directory" ? (
        <FolderIcon className={iconClass} aria-hidden="true" />
      ) : (
        <FileIcon className={iconClass} aria-hidden="true" />
      );
    case "tab":
      return <GlobeIcon className={iconClass} aria-hidden="true" />;
    case "thread":
      return <MessagesSquareIcon className={iconClass} aria-hidden="true" />;
    case "model":
      return <CpuIcon className={iconClass} aria-hidden="true" />;
    case "skill":
      return item.sourceKind === "builtin" ? (
        <SparklesIcon className={iconClass} aria-hidden="true" />
      ) : (
        <BoxIcon className={iconClass} aria-hidden="true" />
      );
    case "slash-command":
      if (item.command === "side") {
        return <MessagesSquareIcon className={iconClass} aria-hidden="true" />;
      }
      if (item.command === "fork") {
        return <GitForkIcon className={iconClass} aria-hidden="true" />;
      }
      return <TerminalIcon className={iconClass} aria-hidden="true" />;
    case "pull-request":
      return <GitPullRequestArrowIcon className={iconClass} aria-hidden="true" />;
  }
}

interface ItemGroup {
  readonly category: string;
  readonly entries: ReadonlyArray<{ readonly item: ComposerTriggerItem; readonly flatIndex: number }>;
}

function groupTriggerItems(items: ReadonlyArray<ComposerTriggerItem>): ReadonlyArray<ItemGroup> {
  const groups: Array<{
    category: string;
    entries: Array<{ item: ComposerTriggerItem; flatIndex: number }>;
  }> = [];
  for (let i = 0; i < items.length; i += 1) {
    const item = items[i]!;
    const last = groups.at(-1);
    if (last && last.category === item.category) {
      last.entries.push({ item, flatIndex: i });
    } else {
      groups.push({ category: item.category, entries: [{ item, flatIndex: i }] });
    }
  }
  return groups;
}

interface AnchorRect {
  readonly left: number;
  readonly width: number;
  readonly bottom: number;
}

function computeAnchorRect(anchor: HTMLElement | null): AnchorRect | null {
  if (!anchor || typeof window === "undefined") return null;
  const rect = anchor.getBoundingClientRect();
  if (rect.width <= 0 && rect.height <= 0) {
    return null;
  }
  return {
    left: Math.max(8, rect.left),
    width: Math.min(rect.width, Math.max(240, window.innerWidth - 16)),
    bottom: Math.max(8, window.innerHeight - rect.top + 6),
  };
}

export const ComposerTriggerMenu = memo(function ComposerTriggerMenu(
  props: ComposerTriggerMenuProps,
) {
  const {
    open,
    triggerKind,
    items,
    highlightedIndex,
    isLoading,
    emptyMessage,
    onHighlightIndex,
    onSelect,
    onDismiss,
    anchorElement,
  } = props;

  const sentinelRef = useRef<HTMLSpanElement | null>(null);
  const popupRef = useRef<HTMLDivElement | null>(null);
  const [anchorRect, setAnchorRect] = useState<AnchorRect | null>(null);

  const groups = useMemo(() => groupTriggerItems(items), [items]);

  // Measure [data-chat-composer-form="true"] anchor whenever menu opens or viewport changes.
  useLayoutEffect(() => {
    if (!open) return;
    const resolveAnchor = (): HTMLElement | null =>
      anchorElement ??
      sentinelRef.current?.closest<HTMLElement>('[data-chat-composer-form="true"]') ??
      sentinelRef.current?.parentElement ??
      null;

    const update = () => {
      setAnchorRect(computeAnchorRect(resolveAnchor()));
    };
    update();
    window.addEventListener("resize", update);
    window.addEventListener("scroll", update, true);
    return () => {
      window.removeEventListener("resize", update);
      window.removeEventListener("scroll", update, true);
    };
  }, [open, anchorElement, items.length]);

  // Scroll active highlighted option cleanly into view.
  useLayoutEffect(() => {
    if (!open || highlightedIndex < 0 || !popupRef.current) return;
    const el = popupRef.current.querySelector<HTMLElement>(
      `[data-trigger-option-index="${highlightedIndex}"]`,
    );
    if (el && typeof el.scrollIntoView === "function") {
      el.scrollIntoView({ block: "nearest" });
    }
  }, [open, highlightedIndex, items]);

  // Dismiss cleanly when clicking outside the trigger popup & composer form.
  useEffect(() => {
    if (!open) return;
    const onPointerDown = (event: PointerEvent) => {
      const popup = popupRef.current;
      const path = typeof event.composedPath === "function" ? event.composedPath() : [];
      if (popup && (path.includes(popup) || (event.target instanceof Node && popup.contains(event.target)))) {
        return;
      }
      if (
        event.target instanceof Element &&
        event.target.closest('[data-chat-composer-form="true"], [data-goat2-composer-editor="true"]')
      ) {
        return;
      }
      onDismiss();
    };
    window.addEventListener("pointerdown", onPointerDown, true);
    return () => window.removeEventListener("pointerdown", onPointerDown, true);
  }, [open, onDismiss]);

  if (!open || typeof document === "undefined") {
    return <span ref={sentinelRef} aria-hidden="true" className="hidden" />;
  }

  const portalStyle: CSSProperties = anchorRect
    ? {
        position: "fixed",
        left: anchorRect.left,
        width: anchorRect.width,
        bottom: anchorRect.bottom,
        zIndex: 60,
      }
    : {
        position: "fixed",
        left: 16,
        right: 16,
        bottom: 84,
        maxWidth: 672,
        marginInline: "auto",
        zIndex: 60,
      };

  const menuBody = (
    <div
      ref={popupRef}
      style={portalStyle}
      data-composer-trigger-menu="true"
      data-composer-trigger-kind={triggerKind ?? ""}
      className="pointer-events-auto overflow-hidden rounded-xl border border-border bg-popover text-popover-foreground shadow-lg"
    >
      <div
        role="listbox"
        aria-label={menuAriaLabel(triggerKind)}
        className="max-h-64 overflow-y-auto p-1.5"
      >
        {items.length === 0 ? (
          <div
            role="status"
            data-composer-trigger-empty="true"
            className="flex items-center gap-2 px-3 py-2.5 text-xs text-muted-foreground"
          >
            {isLoading ? (
              <>
                <LoaderCircleIcon className="size-3.5 animate-spin shrink-0" aria-hidden="true" />
                <span>Searching…</span>
              </>
            ) : (
              <span>{emptyMessage}</span>
            )}
          </div>
        ) : (
          <>
            {groups.map((group) => (
              <div key={group.category} role="group" aria-label={group.category} className="mb-1 last:mb-0">
                <div
                  data-composer-trigger-group={group.category}
                  className="px-2.5 pt-1.5 pb-1 text-[11px] font-medium tracking-wide text-muted-foreground uppercase"
                >
                  {group.category}
                </div>
                {group.entries.map(({ item, flatIndex }) => {
                  const isHighlighted = flatIndex === highlightedIndex;
                  return (
                    <button
                      key={item.id}
                      type="button"
                      role="option"
                      aria-selected={isHighlighted}
                      data-composer-item-id={item.id}
                      data-composer-item-kind={item.kind}
                      data-trigger-option-index={flatIndex}
                      data-highlighted={isHighlighted ? "true" : undefined}
                      className={cn(
                        "flex w-full cursor-pointer items-center gap-2.5 rounded-lg px-2.5 py-1.5 text-left text-xs transition-colors outline-none",
                        isHighlighted
                          ? "bg-accent text-accent-foreground"
                          : "text-foreground hover:bg-accent/60",
                      )}
                      onPointerDown={(event) => {
                        // Keep focus inside the TipTap editor so insertion works smoothly.
                        event.preventDefault();
                      }}
                      onMouseDown={(event) => {
                        // Retain editor focus on click in WebKit/Safari as well.
                        event.preventDefault();
                      }}
                      onMouseMove={() => {
                        if (highlightedIndex !== flatIndex) {
                          onHighlightIndex(flatIndex);
                        }
                      }}
                      onClick={() => onSelect(item)}
                    >
                      <ItemIcon item={item} />
                      <span className="min-w-0 flex-1 truncate font-medium">{item.label}</span>
                      {item.description && item.description !== item.label ? (
                        <span className="min-w-0 max-w-[55%] truncate text-[11px] text-muted-foreground">
                          {item.description}
                        </span>
                      ) : null}
                    </button>
                  );
                })}
              </div>
            ))}
            {isLoading ? (
              <div
                role="status"
                className="flex items-center gap-1.5 border-t border-border/60 px-2.5 pt-1.5 pb-1 text-[11px] text-muted-foreground"
              >
                <LoaderCircleIcon className="size-3 animate-spin shrink-0" aria-hidden="true" />
                <span>Loading more…</span>
              </div>
            ) : null}
          </>
        )}
      </div>
    </div>
  );

  return (
    <>
      <span ref={sentinelRef} aria-hidden="true" className="hidden" />
      {createPortal(menuBody, v1PortalRoot())}
    </>
  );
});
