import { useSyncExternalStore } from "react";
import type { MediaOperation } from "@goat2/contracts-rs";
import { ensureMediaCapabilitiesLoaded } from "./capabilitiesStore.ts";

export interface MediaGenStudioRequest {
  readonly nonce: number;
  readonly threadId: string;
  readonly operation: MediaOperation;
  readonly prompt?: string | undefined;
  readonly model?: string | undefined;
  readonly aspectRatio?: string | undefined;
  readonly resolution?: string | undefined;
  readonly referenceImage?: string | undefined;
  readonly outputPath?: string | undefined;
}

type StudioListener = () => void;

const listeners = new Set<StudioListener>();
let activeRequest: MediaGenStudioRequest | null = null;
let nextNonce = 1;

function emit(): void {
  for (const listener of listeners) {
    listener();
  }
}

export function requestOpenMediaGenStudio(
  prefill: Omit<MediaGenStudioRequest, "nonce">,
): void {
  activeRequest = { ...prefill, nonce: nextNonce };
  nextNonce += 1;
  ensureMediaCapabilitiesLoaded();
  emit();
}

export function closeMediaGenStudio(threadId?: string): void {
  if (!activeRequest) return;
  if (threadId && activeRequest.threadId !== threadId) return;
  activeRequest = null;
  emit();
}

function subscribe(listener: StudioListener): () => void {
  listeners.add(listener);
  return () => {
    listeners.delete(listener);
  };
}

function getSnapshot(): MediaGenStudioRequest | null {
  return activeRequest;
}

export function useMediaGenStudioRequest(threadId: string | null): MediaGenStudioRequest | null {
  const current = useSyncExternalStore(subscribe, getSnapshot, getSnapshot);
  if (!current || !threadId || current.threadId !== threadId) return null;
  return current;
}
