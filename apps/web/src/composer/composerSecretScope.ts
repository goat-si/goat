// Which composer a waiting key belongs to. The scope is the draft's key. The text ends with its editor.
import { threadKeyParts } from "@goat2/client";
import type { MachineRef } from "@goat2/contracts-rs";

/**
 * A ComposerPromptEditor draftIdentity as a scope.
 * - "thread:<key>:draft" and "side:<key>:draft" give "draft:<key>", "bot:<id>:draft" gives "draft:bot:<id>"
 * - an identity that edits a message gives "edit:<draftIdentity>"
 * - without an identity every editor has a scope of its own
 */
export function normalizeComposerSecretScope(draftIdentity: string | null | undefined, instanceId: string): string {
  if (!draftIdentity) return "instance:" + instanceId;
  if (!draftIdentity.endsWith(":draft")) return "edit:" + draftIdentity;
  const key = draftIdentity.slice(0, -":draft".length);
  const prefix = ["thread:", "side:"].find((candidate) => key.startsWith(candidate)) ?? "";
  return "draft:" + key.slice(prefix.length);
}

export function secretScopeForRawDraftKey(rawDraftKey: string | null | undefined): string {
  return "draft:" + (rawDraftKey ?? "new");
}

/** Who gets the message: a thread by its store key, or the machine that a new thread starts on. */
export type SecretDestination = string | MachineRef | null | undefined;

/** The store key of the thread that gets the message, or null for a new thread. A queued message that is edited has one too. */
export function threadKeyOfMessage(scopeKey: string, destination: SecretDestination): string | null {
  if (typeof destination === "string") return destination;
  // The key of a remote thread ends with a bracket (threadKey), and the id of the message after it can hold colons.
  const edited = /^edit:(?:thread|side):(.+\]|[^:]+):/.exec(scopeKey);
  return edited ? (edited[1] ?? null) : threadKeyForSecretScope(scopeKey);
}

/** The other machine whose agent reads the message, or null for the connected host. A thread's own machine always counts first. */
export function machineOfMessage(threadKey: string | null, cardMachine: MachineRef | null, destination: SecretDestination): MachineRef | null {
  if (threadKey === null) return typeof destination === "object" ? destination : null;
  const nodeId = threadKeyParts(threadKey)?.nodeId;
  return cardMachine ?? (nodeId === undefined ? null : { nodeId, name: "" });
}

/** The thread key a draft scope belongs to, or null for a new thread, a bot or an edit. */
export function threadKeyForSecretScope(scopeKey: string): string | null {
  if (!scopeKey.startsWith("draft:")) return null;
  const key = scopeKey.slice("draft:".length);
  return key === "" || key === "new" || key === "__new_thread__" || key.startsWith("bot:") ? null : key;
}
