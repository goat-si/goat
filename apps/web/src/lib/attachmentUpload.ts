// Seam (lane P3-F): replaces v1 packages/client-runtime/src/state/attachments.ts @916b5cc for the one helper the
// file viewers use, `formatAttachmentSize` (v1 :213-218, verbatim). Attachments themselves are Part 5 (P5-U).
// Listed in docs/PROVENANCE.md (v1 bridge table).
import type { AttachmentCreateUploadUrlInput, EnvironmentId } from "@goat2/contracts";
import type { Atom, AtomRegistry, AsyncResult } from "effect/reactivity";
import { executeAtomQuery, squashAtomCommandFailure } from "./atomCommands";
import { formatBytes } from "./formatBytes.ts";

export type PersistedAttachmentVerification = { status: "verified" } | { status: "missing" } | { status: "failed"; error: unknown };

export async function verifyPersistedAttachmentUpload<A, E>(input: {
  registry: AtomRegistry.AtomRegistry;
  createAssetUrl: (query: { environmentId: EnvironmentId; input: { resource: { _tag: "attachment"; attachmentId: string }; threadId?: string | null } }) => Atom.Atom<AsyncResult.AsyncResult<A, E>>;
  environmentId: EnvironmentId; attachmentId: string;
  /** Thread-owned uploads are verified against that thread; unbound draft uploads omit it. */
  threadId?: string;
}): Promise<PersistedAttachmentVerification> {
  const result = await executeAtomQuery(input.registry, input.createAssetUrl({ environmentId: input.environmentId, input: { resource: { _tag: "attachment", attachmentId: input.attachmentId }, ...(input.threadId !== undefined ? { threadId: input.threadId } : {}) } }), { reportFailure: false, reportDefect: false, refresh: true });
  if (result._tag === "Success") return { status: "verified" };
  const error = squashAtomCommandFailure(result);
  return typeof error === "object" && error !== null && "_tag" in error && error._tag === "AssetAttachmentNotFoundError" ? { status: "missing" } : { status: "failed", error };
}

export async function deletePendingAttachmentUpload(input: { registry: AtomRegistry.AtomRegistry; remove: () => Promise<void>; environmentId: EnvironmentId; attachmentId: string }) {
  try { await input.remove(); return { ok: true as const }; }
  catch (error) { return { ok: false as const, error }; }
}

// The draft target is the caller's type (the composer's ComposerThreadTarget), so this kit module needs no composer import.
export async function runAttachmentUploadCycle<Target>(input: {
  registry: AtomRegistry.AtomRegistry;
  createUploadUrl: (environmentId: EnvironmentId, target: Target | undefined, upload: AttachmentCreateUploadUrlInput) => Promise<{ attachmentId: string; relativeUrl: string }>;
  draftTarget: Target | undefined;
  remove: () => Promise<void>; environmentId: EnvironmentId; upload: AttachmentCreateUploadUrlInput;
  resolveUploadUrl: (url: string) => string | null;
  transport: (url: string) => { done: Promise<void>; abort: () => void };
  onMinted: (id: string) => "continue" | "cancel" | "abandon";
  onTransferStart: (abort: () => void) => void;
}): Promise<{ status: "uploaded"; attachmentId: string } | { status: "cancelled"; attachmentId: string | null; cleanupFailure?: { step: "cleanup"; error: unknown } } | { status: "failed"; step: "mint" | "resolve-url" | "transfer"; attachmentId: string | null; error: unknown }> {
  let minted: { attachmentId: string; relativeUrl: string };
  try { minted = await input.createUploadUrl(input.environmentId, input.draftTarget, input.upload); }
  catch (error) { return { status: "failed", step: "mint", attachmentId: null, error }; }
  const action = input.onMinted(minted.attachmentId);
  if (action !== "continue") {
    if (action === "cancel") {
      const result = await deletePendingAttachmentUpload({ ...input, attachmentId: minted.attachmentId });
      if (!result.ok) return { status: "cancelled", attachmentId: minted.attachmentId, cleanupFailure: { step: "cleanup", error: result.error } };
    }
    return { status: "cancelled", attachmentId: minted.attachmentId };
  }
  const url = input.resolveUploadUrl(minted.relativeUrl);
  if (!url) return { status: "failed", step: "resolve-url", attachmentId: minted.attachmentId, error: new Error("The environment is not connected.") };
  try {
    const transfer = input.transport(url);
    input.onTransferStart(transfer.abort);
    await transfer.done;
    return { status: "uploaded", attachmentId: minted.attachmentId };
  } catch (error) { return { status: "failed", step: "transfer", attachmentId: minted.attachmentId, error }; }
}

export function formatAttachmentSize(sizeBytes: number): string {
  if (sizeBytes === 0) return "0 bytes";
  const kilobytes = Math.max(1, Math.ceil(sizeBytes / 1024));
  // Pick the unit after rounding, so 1023.5 KB reads "1.0 MB", not "1024 KB".
  return formatBytes(kilobytes >= 1024 ? sizeBytes : kilobytes * 1024, {
    locale: "en",
    maxUnit: "MB",
    scaledDigits: (_scaled, unit) => (unit === "MB" ? 1 : 0),
  });
}
