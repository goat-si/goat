import type { RefObject } from "react";
import { anchoredToastManager } from "./toast";
import { uiText } from "~/lib/uiText";

export const ANCHORED_COPY_TOAST_TIMEOUT_MS = 1000;

export function showAnchoredCopyErrorToast(ref: RefObject<HTMLButtonElement | null>, error: Error) {
  if (!ref.current) return;
  anchoredToastManager.add({
    type: "error",
    positionerProps: {
      anchor: ref.current,
    },
    title: uiText("app.toast.copyFailed"),
    description: error.message,
  });
}
