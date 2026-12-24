import type { ScopedThreadRef, ThreadId } from "@goat2/contracts";

/** Base UI updates omit undefined; clear actions with defined actionProps and empty children, treated as
 * invisible. */
export function hasVisibleToastAction(actionProps: unknown): boolean {
  if (actionProps == null || typeof actionProps !== "object") {
    return false;
  }
  if (!("children" in actionProps)) {
    return false;
  }
  const children = actionProps.children;
  return children != null && children !== false && children !== "";
}

export function shouldHideCollapsedToastContent(
  visibleToastIndex: number,
  visibleToastCount: number,
): boolean {
  if (visibleToastCount <= 1) return false;
  return visibleToastIndex > 0;
}

type ToastWithHeight = {
  height?: number | null | undefined;
};

type ToastWithTransitionStatus = {
  transitionStatus?: "starting" | "ending" | undefined;
};

type ToastWithLimit = {
  limited?: boolean | undefined;
};

type ToastWithLayoutProps = ToastWithHeight & ToastWithTransitionStatus & ToastWithLimit;

type VisibleToastLayoutItem<TToast extends object> = {
  toast: TToast;
  visibleIndex: number;
  offsetY: number;
};

export function buildVisibleToastLayout<TToast extends object>(
  visibleToasts: readonly (TToast & ToastWithLayoutProps)[],
): {
  frontmostHeight: number;
  /** Heights of the toasts a person can see, newest first. Toasts over the limit are left out. */
  shownHeights: readonly number[];
  items: VisibleToastLayoutItem<TToast & ToastWithLayoutProps>[];
} {
  let fullIndex = 0;
  let fullOffsetY = 0;
  let liveIndex = 0;
  let liveOffsetY = 0;

  const items: VisibleToastLayoutItem<TToast & ToastWithLayoutProps>[] = visibleToasts.map(
    (toast) => {
      const height = normalizeToastHeight(toast.height);

      if (toast.transitionStatus === "ending") {
        const item = {
          toast,
          visibleIndex: fullIndex,
          offsetY: fullOffsetY,
        };
        fullOffsetY += height;
        fullIndex += 1;
        return item;
      }

      const item = {
        toast,
        visibleIndex: liveIndex,
        offsetY: liveOffsetY,
      };

      fullOffsetY += height;
      fullIndex += 1;
      liveOffsetY += height;
      liveIndex += 1;
      return item;
    },
  );

  const frontmostLiveToast = visibleToasts.find((toast) => toast.transitionStatus !== "ending");

  return {
    frontmostHeight: normalizeToastHeight(frontmostLiveToast?.height),
    shownHeights: visibleToasts
      .filter((toast) => toast.transitionStatus !== "ending" && toast.limited !== true)
      .map((toast) => normalizeToastHeight(toast.height)),
    items,
  };
}

/** --toast-gap and --toast-peek in toast.tsx. */
const TOAST_STEP = 12;

/**
 * Whether the stack is taller than the room it has: "always" when the closed stack already is, "expanded" when only
 * the open one is, null when it fits.
 */
export function resolveToastOverflow(
  { shownHeights }: { shownHeights: readonly number[] },
  room: number,
): "always" | "expanded" | null {
  const steps = Math.max(0, shownHeights.length - 1) * TOAST_STEP;
  if ((shownHeights[0] ?? 0) + steps > room) return "always";
  return shownHeights.reduce((sum, height) => sum + height, steps) > room ? "expanded" : null;
}

function normalizeToastHeight(height: number | null | undefined): number {
  return typeof height === "number" && Number.isFinite(height) && height > 0 ? height : 0;
}

export function shouldRenderThreadScopedToast(
  data:
    | {
        threadRef?: ScopedThreadRef | null;
        threadId?: ThreadId | null;
      }
    | undefined,
  activeThreadRef: ScopedThreadRef | null,
): boolean {
  if (data?.threadRef) {
    return (
      activeThreadRef !== null &&
      data.threadRef.environmentId === activeThreadRef.environmentId &&
      data.threadRef.threadId === activeThreadRef.threadId
    );
  }

  const toastThreadId = data?.threadId;
  if (!toastThreadId) {
    return true;
  }

  return activeThreadRef?.threadId === toastThreadId;
}

/** Where the stack stands (popup/toastPlacement.ts). */
export interface ToastPlacement {
  readonly left: number;
  readonly top: number;
  readonly width: number;
  /** Height the whole stack may use before it scrolls. */
  readonly room: number;
}
