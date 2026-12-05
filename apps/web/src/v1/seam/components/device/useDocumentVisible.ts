import { useSyncExternalStore } from "react";

function subscribeDocumentVisibility(listener: () => void): () => void {
  if (typeof document === "undefined") return () => {};
  document.addEventListener("visibilitychange", listener);
  return () => document.removeEventListener("visibilitychange", listener);
}

function getDocumentVisible(): boolean {
  return typeof document === "undefined" || document.visibilityState !== "hidden";
}

/** Reactive boolean that becomes false when the window/tab is hidden so streams & WebGL reclaim resources. */
export function useDocumentVisible(): boolean {
  return useSyncExternalStore(subscribeDocumentVisibility, getDocumentVisible, () => true);
}
