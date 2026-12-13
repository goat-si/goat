// Seam wrapper that adds live Hover Preview (ThreadHoverPreviewCard) to a sidebar thread row
// whenever that thread has an active browser tab or live agent cursor space.
// Supports pure Fragment attachment via threadKey (preserving strict <ul> > <li> markup),
// keyboard focus/blur support, mutual exclusion across nested launch-group rows, real per-thread
// environmentId resolution, and coordinate-free cursor subscriptions. While its card is pending or open the row owns
// the sidebar's one hover surface (components/sidebar/sidebarHoverSurface.ts): the row's details tooltip stays closed,
// a control in the row with its own tooltip takes over (the card closes), and back on the row body the card returns.
import { scopeThreadRef, scopedThreadKey } from "@goat2/client/scoped-refs";
import { EnvironmentId, ThreadId } from "@goat2/contracts";
import {
  cloneElement,
  isValidElement,
  useLayoutEffect,
  useRef,
  useState,
  type FocusEvent as ReactFocusEvent,
  type PointerEvent as ReactPointerEvent,
  type ReactElement,
  type ReactNode,
  type Ref,
} from "react";
import { useLatestRef, useStableCallback } from "../lib/useLatest.ts";
import { createHoverIntent } from "../lib/hoverPrefetch.ts";
import { isPrewarmFocusVisible, PERCEIVED_PERF_HOOK_DELAY_MS } from "../lib/perceivedPerfPrewarm.ts";
import { useRenderPhase } from "../lib/renderPhase.ts";
import { useShallow } from "zustand/react/shallow";
import { useRightPanelStore, type RightPanelSurface } from "../rightPanelStore";
import {
  claimSidebarHoverPreview,
  isSidebarRowControlTarget,
  releaseSidebarHoverPreview,
} from "../components/sidebar/sidebarHoverSurface";
import { useGoat2BrowserTabsStore } from "../previewStateStore";
import { useThreadAgentCursorSummary } from "../browser/agentCursorStore";
import { GOAT2_ENVIRONMENT_ID } from "../environment";
import {
  buildThreadSpacePreviewFromSlice,
  useSpaceThumbnailStore,
  type SpacePreviewCard,
  type SpaceThumbnailEntry,
  type ThreadSpacePreview,
} from "./spacePreviewModel";
import { ThreadHoverPreviewCard, type HoverAnchorRect } from "./ThreadHoverPreviewCard";
import { useHoverPreviewIntent } from "./useHoverPreviewIntent";

export interface SidebarThreadHoverPreviewProps {
  readonly threadId: string;
  /** Thread's actual environment/machine ID; falls back to local environment when absent. */
  readonly environmentId?: EnvironmentId | string | null | undefined;
  /** Scoped thread key matching [data-sidebar-row] / [data-thread-item] for fragment attachment without extra DOM wrappers. */
  readonly threadKey?: string | undefined;
  readonly threadTitle: string;
  readonly card: SpacePreviewCard | undefined;
  readonly isActive: boolean;
  readonly dragging: boolean;
  readonly onOpenThread: (threadId: string) => void;
  /** Optional speculative sidebar-thread prewarm fired after hover/focus dwell on inactive rows. */
  readonly onPrewarm?: (() => void) | undefined;
  readonly children: ReactNode;
}

const EMPTY_SURFACES: ReadonlyArray<RightPanelSurface> = [];

function escapeAttr(value: string): string {
  if (typeof CSS !== "undefined" && typeof CSS.escape === "function") return CSS.escape(value);
  return value.replaceAll("\\", "\\\\").replaceAll('"', '\\"');
}

function isNestedPreviewTarget(target: EventTarget | null, host: HTMLElement | null): boolean {
  if (!host || !(target instanceof Element)) return false;
  const closest = target.closest("[data-sidebar-hover-preview-trigger]");
  return closest !== null && closest !== host;
}

function assignRef<T>(ref: Ref<T> | undefined, value: T): void {
  if (typeof ref === "function") {
    ref(value);
  } else if (ref && typeof ref === "object" && "current" in ref) {
    (ref as { current: T }).current = value;
  }
}

export function SidebarThreadHoverPreview(props: SidebarThreadHoverPreviewProps) {
  const {
    threadId,
    environmentId,
    threadKey: explicitThreadKey,
    threadTitle,
    card,
    isActive,
    dragging,
    onOpenThread,
    onPrewarm,
    children,
  } = props;
  const triggerRef = useRef<HTMLElement | null>(null);
  const cardRef = useRef<HTMLDivElement | null>(null);
  const pointerDownInsideRef = useRef(false);
  const [anchorRect, setAnchorRect] = useState<HoverAnchorRect | null>(null);
  const runPrewarm = useStableCallback(() => {
    onPrewarm?.();
  });
  const [prewarmIntent] = useState(() =>
    createHoverIntent(runPrewarm, { delayMs: PERCEIVED_PERF_HOOK_DELAY_MS["sidebar-thread"] }),
  );
  const prewarmEnabled = !isActive && !dragging && onPrewarm !== undefined;

  const resolvedEnvId =
    environmentId && environmentId.length > 0
      ? EnvironmentId.make(environmentId)
      : GOAT2_ENVIRONMENT_ID;
  const threadRef = scopeThreadRef(resolvedEnvId, ThreadId.make(threadId));
  const resolvedThreadKey = explicitThreadKey ?? scopedThreadKey(threadRef);

  const browserState = useGoat2BrowserTabsStore((state) => state.byThreadKey[resolvedThreadKey]);
  const panelState = useRightPanelStore((state) => state.byThreadKey[resolvedThreadKey]);
  const cursor = useThreadAgentCursorSummary(threadId);
  const threadThumbPrefix = `${threadId}\u0000`;
  const thumbnailsByKey = useSpaceThumbnailStore(
    useShallow((state) => {
      const matched: Record<string, SpaceThumbnailEntry> = {};
      for (const [key, entry] of Object.entries(state.byKey)) {
        if (key.startsWith(threadThumbPrefix)) matched[key] = entry;
      }
      return matched;
    }),
  );
  const privateByKey = useSpaceThumbnailStore(
    useShallow((state) => {
      const matched: Record<string, true> = {};
      for (const [key, flag] of Object.entries(state.privateByKey)) {
        if (key.startsWith(threadThumbPrefix)) matched[key] = flag;
      }
      return matched;
    }),
  );

  const space = buildThreadSpacePreviewFromSlice({
    environmentId: resolvedEnvId,
    threadId,
    isActiveThread: isActive,
    browserState,
    surfaces: panelState?.surfaces ?? EMPTY_SURFACES,
    activeSurfaceId: panelState?.activeSurfaceId ?? null,
    cursor,
    thumbnailsByKey,
    privateByKey,
    card,
    fallbackTitle: threadTitle,
  });

  const enabled = space !== null && !dragging;
  const hover = useHoverPreviewIntent({
    enabled,
    dismissKey: `${isActive}:${dragging}`,
    group: "sidebar",
    onActivate: (close) =>
      claimSidebarHoverPreview({
        rowKey: resolvedThreadKey,
        row: () => triggerRef.current,
        card: () => cardRef.current,
        close,
      }),
    onDeactivate: () => releaseSidebarHoverPreview(resolvedThreadKey),
  });

  const measureAnchor = (element?: HTMLElement | null) => {
    const node = element ?? triggerRef.current;
    if (!node) return;
    // display: contents generates no layout box, so measure the rendered row element inside it.
    const box =
      node.classList.contains("contents") && node.firstElementChild instanceof HTMLElement
        ? node.firstElementChild
        : node;
    const rect = box.getBoundingClientRect();
    setAnchorRect({
      left: rect.left,
      top: rect.top,
      right: rect.right,
      bottom: rect.bottom,
      width: rect.width,
      height: rect.height,
    });
  };

  const latestHandlersRef = useLatestRef({
    enabled,
    prewarmEnabled,
    open: hover.open,
    isActive: hover.isActive,
    onTriggerEnter: hover.onTriggerEnter,
    onTriggerLeave: hover.onTriggerLeave,
    closeImmediately: hover.closeImmediately,
    measureAnchor,
  });

  const hasSpace = space !== null;
  const useFragmentDomAttachment = explicitThreadKey !== undefined;

  // ratchet-allow react-effect-hooks -- attaches hover/focus preview listeners directly onto the rendered [data-sidebar-row] element so <ul> keeps strictly <li> direct children
  useLayoutEffect(() => {
    if (!useFragmentDomAttachment || typeof document === "undefined") return;
    const escaped = escapeAttr(explicitThreadKey);
    const targetEl =
      document.querySelector<HTMLElement>(`[data-sidebar-row="${escaped}"]`) ??
      document.querySelector<HTMLElement>(`[data-thread-item="${escaped}"]`);
    triggerRef.current = targetEl;
    if (!targetEl) return;

    if (hasSpace) {
      targetEl.setAttribute("data-sidebar-hover-preview-trigger", threadId);
    } else {
      targetEl.removeAttribute("data-sidebar-hover-preview-trigger");
    }

    // Also on pointerover: coming back from a row control to the row body brings the card back.
    const onPointerOver = (event: PointerEvent) => {
      const h = latestHandlersRef.current;
      if (isNestedPreviewTarget(event.target, targetEl)) return;
      if (h.prewarmEnabled && event.pointerType !== "touch") prewarmIntent.start();
      if (!h.enabled) return;
      if (isSidebarRowControlTarget(event.target, targetEl)) return;
      // An open or pending card keeps its place; entering again only cancels a pending close.
      if (!h.isActive()) h.measureAnchor(targetEl);
      h.onTriggerEnter();
    };
    const onPointerLeave = (event: PointerEvent) => {
      const h = latestHandlersRef.current;
      if (isNestedPreviewTarget(event.target, targetEl)) return;
      prewarmIntent.cancel();
      if (!h.enabled) return;
      h.onTriggerLeave();
    };
    const onPointerDown = (event: PointerEvent) => {
      if (isNestedPreviewTarget(event.target, targetEl)) return;
      prewarmIntent.cancel();
      pointerDownInsideRef.current = true;
      queueMicrotask(() => {
        pointerDownInsideRef.current = false;
      });
      const h = latestHandlersRef.current;
      if (h.open) h.closeImmediately();
    };
    const onFocusIn = (event: FocusEvent) => {
      const h = latestHandlersRef.current;
      if (pointerDownInsideRef.current || isNestedPreviewTarget(event.target, targetEl)) return;
      if (h.prewarmEnabled && event.target instanceof Element && isPrewarmFocusVisible(event.target)) {
        prewarmIntent.start();
      }
      if (!h.enabled) return;
      if (isSidebarRowControlTarget(event.target, targetEl)) {
        // A focused row control names itself with its own tooltip.
        if (h.isActive()) h.closeImmediately();
        return;
      }
      event.stopPropagation();
      h.measureAnchor(targetEl);
      h.onTriggerEnter();
    };
    const onFocusOut = (event: FocusEvent) => {
      const next = event.relatedTarget;
      if (next instanceof Node && (targetEl.contains(next) || cardRef.current?.contains(next))) {
        return;
      }
      prewarmIntent.cancel();
      latestHandlersRef.current.closeImmediately();
    };

    targetEl.addEventListener("pointerenter", onPointerOver);
    targetEl.addEventListener("pointerover", onPointerOver);
    targetEl.addEventListener("pointerleave", onPointerLeave);
    targetEl.addEventListener("pointerdown", onPointerDown);
    targetEl.addEventListener("focusin", onFocusIn);
    targetEl.addEventListener("focusout", onFocusOut);
    return () => {
      prewarmIntent.cancel();
      targetEl.removeEventListener("pointerenter", onPointerOver);
      targetEl.removeEventListener("pointerover", onPointerOver);
      targetEl.removeEventListener("pointerleave", onPointerLeave);
      targetEl.removeEventListener("pointerdown", onPointerDown);
      targetEl.removeEventListener("focusin", onFocusIn);
      targetEl.removeEventListener("focusout", onFocusOut);
      if (targetEl.getAttribute("data-sidebar-hover-preview-trigger") === threadId) {
        targetEl.removeAttribute("data-sidebar-hover-preview-trigger");
      }
      if (triggerRef.current === targetEl) triggerRef.current = null;
    };
  }, [useFragmentDomAttachment, explicitThreadKey, hasSpace, threadId]);

  const handleJump = (target: ThreadSpacePreview) => {
    hover.closeImmediately();
    onOpenThread(target.threadId);
    if (target.tabId !== null) {
      useRightPanelStore
        .getState()
        .openBrowser(
          scopeThreadRef(target.environmentId, ThreadId.make(target.threadId)),
          target.tabId,
        );
    }
  };

  const handleCardBlur = (event: ReactFocusEvent<HTMLDivElement>) => {
    const next = event.relatedTarget;
    if (
      next instanceof Node &&
      (cardRef.current?.contains(next) || triggerRef.current?.contains(next))
    ) {
      return;
    }
    hover.closeImmediately();
  };

  const handleReactPointerEnter = (event: ReactPointerEvent<HTMLElement>) => {
    if (!enabled || isNestedPreviewTarget(event.target, triggerRef.current)) return;
    event.stopPropagation();
    measureAnchor();
    hover.onTriggerEnter();
  };

  const handleReactPointerLeave = (event: ReactPointerEvent<HTMLElement>) => {
    if (!enabled || isNestedPreviewTarget(event.target, triggerRef.current)) return;
    hover.onTriggerLeave();
  };

  const handleReactPointerDown = (event: ReactPointerEvent<HTMLElement>) => {
    if (isNestedPreviewTarget(event.target, triggerRef.current)) return;
    if (event.target instanceof Node && triggerRef.current?.contains(event.target)) {
      pointerDownInsideRef.current = true;
      queueMicrotask(() => {
        pointerDownInsideRef.current = false;
      });
      if (hover.open) hover.closeImmediately();
    }
  };

  const handleReactFocus = (event: ReactFocusEvent<HTMLElement>) => {
    if (!enabled || pointerDownInsideRef.current || isNestedPreviewTarget(event.target, triggerRef.current)) {
      return;
    }
    if (!(event.target instanceof Node) || !triggerRef.current?.contains(event.target)) return;
    event.stopPropagation();
    measureAnchor();
    hover.onTriggerEnter();
  };

  const handleReactBlur = (event: ReactFocusEvent<HTMLElement>) => {
    const next = event.relatedTarget;
    if (
      next instanceof Node &&
      (triggerRef.current?.contains(next) || cardRef.current?.contains(next))
    ) {
      return;
    }
    hover.closeImmediately();
  };

  const previewCard =
    hover.open && space !== null ? (
      <ThreadHoverPreviewCard
        spaces={[space]}
        anchorRect={anchorRect}
        side="right"
        cardRef={cardRef}
        onPointerEnter={hover.onCardEnter}
        onPointerLeave={hover.onCardLeave}
        onBlur={handleCardBlur}
        onJump={handleJump}
      />
    ) : null;

  // Standalone direct <li> child (e.g. inside a <ul> without explicit threadKey): clone without adding a <div> wrapper.
  // The clone is built in useRenderPhase, on every render as before: React Compiler refuses ref-reading handlers passed
  // to cloneElement during render.
  const liClone = useRenderPhase(() => {
    if (useFragmentDomAttachment || !isValidElement(children) || children.type !== "li") return null;
    const liElement = children as ReactElement<
      Record<string, unknown> & { readonly ref?: Ref<HTMLLIElement> }
    >;
    const existingRef = liElement.props.ref;
    const origEnter = liElement.props.onPointerEnter as ((e: ReactPointerEvent<HTMLLIElement>) => void) | undefined;
    const origLeave = liElement.props.onPointerLeave as ((e: ReactPointerEvent<HTMLLIElement>) => void) | undefined;
    const origDown = liElement.props.onPointerDown as ((e: ReactPointerEvent<HTMLLIElement>) => void) | undefined;
    const origFocus = liElement.props.onFocus as ((e: ReactFocusEvent<HTMLLIElement>) => void) | undefined;
    const origBlur = liElement.props.onBlur as ((e: ReactFocusEvent<HTMLLIElement>) => void) | undefined;

    return cloneElement(liElement, {
      ref: (node: HTMLLIElement | null) => {
        triggerRef.current = node;
        assignRef(existingRef, node);
      },
      "data-sidebar-hover-preview-trigger": hasSpace ? threadId : undefined,
      onPointerEnter: (event: ReactPointerEvent<HTMLLIElement>) => {
        origEnter?.(event);
        handleReactPointerEnter(event);
      },
      onPointerLeave: (event: ReactPointerEvent<HTMLLIElement>) => {
        origLeave?.(event);
        handleReactPointerLeave(event);
      },
      onPointerDown: (event: ReactPointerEvent<HTMLLIElement>) => {
        origDown?.(event);
        handleReactPointerDown(event);
      },
      onFocus: (event: ReactFocusEvent<HTMLLIElement>) => {
        origFocus?.(event);
        handleReactFocus(event);
      },
      onBlur: (event: ReactFocusEvent<HTMLLIElement>) => {
        origBlur?.(event);
        handleReactBlur(event);
      },
    });
  });

  if (useFragmentDomAttachment) {
    return (
      <>
        {children}
        {previewCard}
      </>
    );
  }

  if (liClone !== null) {
    return (
      <>
        {liClone}
        {previewCard}
      </>
    );
  }

  return (
    <div
      ref={(node) => {
        triggerRef.current = node;
      }}
      data-sidebar-hover-preview-trigger={hasSpace ? threadId : undefined}
      className="contents"
      onPointerEnter={handleReactPointerEnter}
      onPointerLeave={handleReactPointerLeave}
      onPointerDown={handleReactPointerDown}
      onFocus={handleReactFocus}
      onBlur={handleReactBlur}
    >
      {children}
      {previewCard}
    </div>
  );
}
