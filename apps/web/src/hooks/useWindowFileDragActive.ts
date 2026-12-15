import { useSyncExternalStore } from "react";

// Shared window file-drag tracker: disables iframe pointer-events while a file
// is dragged across the window so dropping attachments onto the chat composer is never intercepted.
let fileDragDepth = 0;
let fileDragActive = false;
let fileDragBound = false;
const fileDragListeners = new Set<() => void>();

function setFileDragActive(next: boolean): void {
  if (fileDragActive === next) return;
  fileDragActive = next;
  for (const listener of fileDragListeners) listener();
}

function onWindowDragEnter(): void {
  fileDragDepth += 1;
  setFileDragActive(true);
}

function onWindowDragLeave(): void {
  fileDragDepth = Math.max(0, fileDragDepth - 1);
  if (fileDragDepth === 0) setFileDragActive(false);
}

function onWindowDragEndOrDrop(): void {
  fileDragDepth = 0;
  setFileDragActive(false);
}

function subscribeFileDrag(listener: () => void): () => void {
  fileDragListeners.add(listener);
  if (!fileDragBound && typeof window !== "undefined") {
    window.addEventListener("dragenter", onWindowDragEnter, true);
    window.addEventListener("dragleave", onWindowDragLeave, true);
    window.addEventListener("drop", onWindowDragEndOrDrop, true);
    window.addEventListener("dragend", onWindowDragEndOrDrop, true);
    fileDragBound = true;
  }
  return () => {
    fileDragListeners.delete(listener);
    if (fileDragListeners.size === 0 && fileDragBound && typeof window !== "undefined") {
      window.removeEventListener("dragenter", onWindowDragEnter, true);
      window.removeEventListener("dragleave", onWindowDragLeave, true);
      window.removeEventListener("drop", onWindowDragEndOrDrop, true);
      window.removeEventListener("dragend", onWindowDragEndOrDrop, true);
      fileDragBound = false;
      fileDragDepth = 0;
      fileDragActive = false;
    }
  };
}

export function useWindowFileDragActive(): boolean {
  return useSyncExternalStore(
    subscribeFileDrag,
    () => fileDragActive,
    () => false,
  );
}
