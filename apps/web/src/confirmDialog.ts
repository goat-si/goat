// Ported from GOAT v1 apps/web/src/confirmDialog.ts (goat 916b5ccc1b2, MIT; docs/PROVENANCE.md).
// Drives the app-root themed ConfirmDialogHost; returns undefined when no host is mounted so callers can fall back.
import type { ConfirmDialogOptions, ConfirmDialogVariant } from "@goat2/contracts";

type ConfirmPrompt = Pick<ConfirmDialogOptions, "initialFocus" | "labels"> & { readonly message: string; readonly variant: ConfirmDialogVariant };

export type ConfirmDialogState = { readonly status: "idle" } | ({ readonly status: "confirming" | "closing" } & ConfirmPrompt);

type PendingConfirmation = { readonly prompt: ConfirmPrompt; readonly resolve: (confirmed: boolean) => void };

const idleState: ConfirmDialogState = { status: "idle" };
let state: ConfirmDialogState = idleState;
let activeConfirmation: PendingConfirmation | null = null;
let queuedConfirmations: PendingConfirmation[] = [];
const listeners = new Set<() => void>();

function publish(next: ConfirmDialogState): void {
  state = next;
  for (const listener of listeners) {
    listener();
  }
}

function show(next: PendingConfirmation): void {
  activeConfirmation = next;
  publish({ status: "confirming", ...next.prompt });
}

function resolvePendingConfirmations(confirmed: boolean): void {
  activeConfirmation?.resolve(confirmed);
  for (const confirmation of queuedConfirmations) {
    confirmation.resolve(confirmed);
  }
  activeConfirmation = null;
  queuedConfirmations = [];
}

export function readConfirmDialogState(): ConfirmDialogState {
  return state;
}

/** Only mounted themed hosts subscribe, so the last unsubscribe cancels pending confirmations. */
export function subscribeConfirmDialogHost(listener: () => void): () => void {
  listeners.add(listener);
  return () => {
    if (!listeners.delete(listener) || listeners.size > 0) return;
    resolvePendingConfirmations(false);
    publish(idleState);
  };
}

/** Undefined means no themed host is available. */
export function requestConfirmDialog(
  message: string,
  options?: ConfirmDialogOptions,
): Promise<boolean> | undefined {
  if (listeners.size === 0) return undefined;

  return new Promise<boolean>((resolve) => {
    const pending: PendingConfirmation = { prompt: { variant: "default", ...options, message }, resolve };
    if (activeConfirmation || state.status === "closing") {
      queuedConfirmations.push(pending);
      return;
    }
    show(pending);
  });
}

export async function confirmWithDialogFallback(
  message: string,
  options?: ConfirmDialogOptions,
): Promise<boolean> {
  const themed = requestConfirmDialog(message, options);
  if (themed !== undefined) return themed;
  return typeof window !== "undefined" && typeof window.confirm === "function" ? window.confirm(message) : false;
}

export function isConfirmDialogActive(): boolean {
  return state.status !== "idle" || activeConfirmation !== null || queuedConfirmations.length > 0;
}

export function respondToConfirmDialog(confirmed: boolean): void {
  if (state.status !== "confirming" || !activeConfirmation) return;

  const confirmation = activeConfirmation;
  activeConfirmation = null;
  confirmation.resolve(confirmed);
  publish({ ...state, status: "closing" });
}

export function completeConfirmDialogClose(): void {
  if (state.status !== "closing") return;

  const next = queuedConfirmations.shift();
  if (next) show(next);
  else publish(idleState);
}

export function resetConfirmDialogForTests(): void {
  listeners.clear();
  resolvePendingConfirmations(false);
  publish(idleState);
}
