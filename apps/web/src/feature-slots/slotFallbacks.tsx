import type { ReactNode } from "react";
import { DeferredLoadFailedNotice } from "../DeferredLoadFailed.tsx";
import type { FeatureSlotProps } from "./FeatureSlot.tsx";

export function SlotPending({ pending }: FeatureSlotProps): ReactNode {
  return pending ?? null;
}

export function slotLoadFailed(lastError: () => unknown) {
  return function SlotLoadFailed(props: FeatureSlotProps & { readonly retry: () => void }): ReactNode {
    if (props.failure === "throw") throw lastError() ?? new Error("feature slot chunk did not load");
    const notice = <DeferredLoadFailedNotice retry={props.retry} />;
    return props.frame ? props.frame(notice) : notice;
  };
}
