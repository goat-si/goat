// Opens a cloud session in the main pane from anywhere: a thread's timeline, a start, the handoff dialog. The workspace holds the place.
import type { CloudSessionRef, UiState } from "../ui-state/uiState.ts";

/** The place of an open session. It is no thread of a host, so no thread is open then. */
export const cloudSessionPlace = (cloudSessionRef: CloudSessionRef): Partial<UiState> => ({ mode: "threads", threadId: null, cloudSessionRef, nativeAgent: null });

const openers = new Set<(ref: CloudSessionRef) => void>();

export function onOpenCloudSession(opener: (ref: CloudSessionRef) => void): () => void {
  openers.add(opener);
  return () => { openers.delete(opener); };
}

export function openCloudSession(ref: CloudSessionRef): void {
  for (const opener of [...openers]) opener(ref);
}
