// Imperative navigation helpers for GOAT Apps UI slots (Right Dock App Surface & Full-Tab Hub).
import { useRightPanelStore } from "../rightPanelStore.ts";
import { rightPanelThreadRef } from "../rightPanel/rightPanelControls.ts";

export interface OpenGoatAppTarget {
  readonly appId: string;
  readonly title: string;
  readonly slot?: "right_dock" | "tab" | undefined;
}

const openHubListeners = new Set<(appId?: string) => void>();

export function openGoatAppInRightPanel(threadId: string | null, target: OpenGoatAppTarget): void {
  useRightPanelStore.getState().openGoatApp(rightPanelThreadRef(threadId), {
    appId: target.appId,
    title: target.title,
    slot: target.slot ?? "right_dock",
  });
}

export function openGoatAppsHub(appId?: string): boolean {
  for (const listener of openHubListeners) listener(appId);
  return openHubListeners.size > 0;
}

export function onOpenGoatAppsHub(listener: (appId?: string) => void): () => void {
  openHubListeners.add(listener);
  return () => {
    openHubListeners.delete(listener);
  };
}
