// Seam (lane F, G20 CommandPalette) for v1 apps/web/src/hooks/useProjectGroupUpdate.ts @916b5ccc1b2:
// GOAT 2 has no client project pin command yet, so canPinProjectGroup is false.
import type { SidebarProjectSnapshot } from "../../sidebarProjectGrouping";
import { stackedThreadToast, toastManager } from "../../components/ui/toast";

export function useProjectPin() {
  return {
    canPinProjectGroup: (_group: SidebarProjectSnapshot): boolean => false,
    toggleProjectGroupPin: (_group: SidebarProjectSnapshot): void => {},
  };
}

export function reportProjectFailure(title: string, result: { readonly _tag?: string; readonly error?: unknown } | unknown): void {
  if (result && typeof result === "object" && "_tag" in result && (result as { _tag?: string })._tag === "Failure") {
    toastManager.add(
      stackedThreadToast({
        type: "error",
        title,
        description: "Try again.",
      }),
    );
  }
}
