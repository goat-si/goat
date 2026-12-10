import { useSyncExternalStore } from "react";
import type { EnvironmentId } from "@goat/contracts";
import type { MediaOperation } from "@goat2/client";

export interface MobileMediaGenStudioRequest {
  readonly nonce: number;
  readonly environmentId: EnvironmentId;
  readonly threadId: string;
  readonly operation: MediaOperation;
  readonly prompt?: string | undefined;
  readonly model?: string | undefined;
  readonly aspectRatio?: string | undefined;
  readonly resolution?: string | undefined;
  readonly referenceImage?: string | undefined;
}

const listeners = new Set<() => void>();
let activeRequest: MobileMediaGenStudioRequest | null = null;
let nextNonce = 1;

function emit(): void {
  for (const listener of listeners) listener();
}

export function openMobileMediaGenStudio(
  prefill: Omit<MobileMediaGenStudioRequest, "nonce">,
): void {
  activeRequest = { ...prefill, nonce: nextNonce };
  nextNonce += 1;
  emit();
}

export function closeMobileMediaGenStudio(): void {
  if (!activeRequest) return;
  activeRequest = null;
  emit();
}

function subscribe(listener: () => void): () => void {
  listeners.add(listener);
  return () => {
    listeners.delete(listener);
  };
}

function getSnapshot(): MobileMediaGenStudioRequest | null {
  return activeRequest;
}

export function useMobileMediaGenStudioRequest(): MobileMediaGenStudioRequest | null {
  return useSyncExternalStore(subscribe, getSnapshot, getSnapshot);
}
