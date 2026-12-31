// Why the host kept a chat that holds Google Workspace data from an AI account. The host's words are in
// crates/goat2-host-ports/src/core/google_ai_transfer.rs (TransferRefusal::message and details); both sides test them.
import { useSyncExternalStore } from "react";

export interface WorkspaceRefusal {
  /** Consent still requires an identifiable account and the affected connectors. */
  readonly kind: "blocked" | "consent";
  /** Connector ids, for example "google-drive". */
  readonly connectors: readonly string[];
  /** The AI account as the host names it. */
  readonly receiver: string;
  /** Null: the host's sentence does not say it, and it is the chat's own account. */
  readonly instanceId: string | null;
}

/** Product names, the same in every language. */
export const WORKSPACE_APPS: Readonly<Record<string, string>> = {
  "gmail": "Gmail",
  "google-calendar": "Google Calendar",
  "google-drive": "Google Drive",
  "google-docs": "Google Docs",
  "google-sheets": "Google Sheets",
  "google-slides": "Google Slides",
};

export const workspaceAppNames = (connectors: readonly string[]): string =>
  connectors.map((id) => (Object.hasOwn(WORKSPACE_APPS, id) ? WORKSPACE_APPS[id] : id)).join(", ");

const CHAT = "This chat holds Google Workspace data (";
const ENDINGS = [
  { kind: "blocked", end: " cannot receive it. Choose another AI account for this chat." },
  { kind: "consent", end: " needs your permission to receive it. Allow it, then try again." },
] as const;

/** Reads the host's sentence back. Null for any other text. */
export function workspaceRefusalOfText(raw: string | null | undefined): WorkspaceRefusal | null {
  const text = raw?.trim() ?? "";
  // Older resend holds have neither connector ids nor a named receiver.
  if (text === "This AI account cannot receive Google Workspace data. Choose another provider for this chat.")
    return { kind: "blocked", connectors: [], receiver: "", instanceId: null };
  if (text === "Allow Google Workspace data for this AI account in Settings > Connectors, then try again.")
    return { kind: "consent", connectors: [], receiver: "", instanceId: null };
  if (!text.startsWith(CHAT)) return null;
  const ending = ENDINGS.find(({ end }) => text.endsWith(end));
  if (!ending) return null;
  const [apps, receiver, ...more] = text.slice(CHAT.length, -ending.end.length).split("), and ");
  if (!apps || !receiver || more.length > 0) return null;
  const connectors = apps.split(", ").map((name) => Object.keys(WORKSPACE_APPS).find((id) => WORKSPACE_APPS[id] === name) ?? name);
  return { kind: ending.kind, connectors, receiver, instanceId: null };
}

/** Reads a refused command. Null when it was refused for another reason. */
export function workspaceRefusalOfError(error: { readonly message?: string; readonly details?: unknown } | null | undefined): WorkspaceRefusal | null {
  const details = error?.details;
  if (details === null || typeof details !== "object") return workspaceRefusalOfText(error?.message);
  const { googleAiTransfer, connectors, receiver, providerInstanceId } = details as Record<string, unknown>;
  const kind = googleAiTransfer === "google_ai_transfer_blocked" ? "blocked" : googleAiTransfer === "google_ai_transfer_consent_required" ? "consent" : null;
  if (kind === null || !Array.isArray(connectors) || typeof receiver !== "string") return workspaceRefusalOfText(error?.message);
  return {
    kind,
    connectors: connectors.filter((id): id is string => typeof id === "string"),
    receiver,
    instanceId: typeof providerInstanceId === "string" ? providerInstanceId : null,
  };
}

export interface RefusedSwitch {
  readonly refusal: WorkspaceRefusal;
  readonly again: () => void;
}

const switches = new Map<string, RefusedSwitch>();
const listeners = new Set<() => void>();

/** Kept by the chat, because the picker that asked sits deep inside the composer. */
export function setRefusedSwitch(threadId: string, refused: RefusedSwitch | null): void {
  if (refused === null && !switches.has(threadId)) return;
  if (refused === null) switches.delete(threadId);
  else switches.set(threadId, refused);
  for (const listener of listeners) listener();
}

export const refusedSwitch = (threadId: string): RefusedSwitch | null => switches.get(threadId) ?? null;

const subscribe = (listener: () => void) => {
  listeners.add(listener);
  return () => listeners.delete(listener);
};

export function useRefusedSwitch(threadId: string): RefusedSwitch | null {
  const read = () => refusedSwitch(threadId);
  return useSyncExternalStore(subscribe, read, read);
}
