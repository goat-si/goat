import type { PreviewFrameSurface } from "@goat/client-runtime/goat2/live-view";
import { createContext, useContext } from "react";

export interface ThreadLiveViewContextValue {
  readonly browserLiveEnabled: boolean;
  readonly desktopLiveEnabled: boolean;
  readonly onOpenLiveView?: (surface: PreviewFrameSurface) => void;
}

export const ThreadLiveViewContext = createContext<ThreadLiveViewContextValue>({
  browserLiveEnabled: false,
  desktopLiveEnabled: false,
});

export function useThreadLiveViewContext(): ThreadLiveViewContextValue {
  return useContext(ThreadLiveViewContext);
}
