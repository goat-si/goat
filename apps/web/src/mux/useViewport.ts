// The window is narrower than SPACES_MIN_VIEWPORT (768pt): Spaces stay hidden and the stage single-pane.
import { useSyncExternalStore } from "react";
import { SPACES_MIN_VIEWPORT } from "./spaces.ts";

const QUERY = "(max-width: " + (SPACES_MIN_VIEWPORT - 1) + "px)";

function subscribe(listener: () => void): () => void {
  if (typeof window === "undefined" || typeof window.matchMedia !== "function") return () => {};
  const list = window.matchMedia(QUERY);
  list.addEventListener("change", listener);
  return () => list.removeEventListener("change", listener);
}

function narrow(): boolean {
  return typeof window !== "undefined" && typeof window.matchMedia === "function" && window.matchMedia(QUERY).matches;
}

export function useNarrowViewport(): boolean {
  return useSyncExternalStore(subscribe, narrow, () => false);
}

