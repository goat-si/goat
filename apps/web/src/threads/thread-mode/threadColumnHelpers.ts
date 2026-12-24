// Types and pure helpers shared by ThreadColumn and its hooks (split from ThreadMode.tsx).
import { previewAnnotations, reviewComments as lineComments, type V1ComposerEditorHandle } from "../../surfaces.ts";
import type { ComposerContextRecord } from "@goat2/contracts-rs";
import type { CommandResult, ThreadCard } from "../../host/wire.ts";
import type { MachineRef, ServerProviderEntry } from "@goat2/contracts-rs";
import type { HostClient } from "../../host/client.ts";
import "../../i18n/groups/threadView.ts";
import { webT } from "../../i18n/index.ts";

export { insertDroppedThreadContext } from "../../composer/insertDroppedThreadContext.ts";

/** How a thread column sends a command: the error shows in the column, a lost remote write keeps its key. */
export type ThreadColumnRun = (body: Parameters<HostClient["command"]>[0], clientRequestId?: string) => Promise<CommandResult>;
/** The thread's machine spread into each thread command, or nothing for a local thread. */
export type ThreadMachineArg = { machine: MachineRef } | Record<never, never>;
export type ThreadProviderEntries = ServerProviderEntry[] | null;
export type ThreadComposerInputRef = { readonly current: V1ComposerEditorHandle | null };
export type ThreadColumnFollowUp = (target: ThreadCard, text: string, options?: { readonly contextRecords?: ReadonlyArray<ComposerContextRecord> }) => Promise<boolean>;

/** A queued message's text with its line comments and annotations shown as counts. */
export function summarizeContext(raw: string): string {
  const rev = lineComments.split(raw);
  const ann = previewAnnotations.split(rev.text);
  const parts = [
    ann.text,
    ann.count > 0 ? webT(ann.count === 1 ? "threadView.annotationsOne" : "threadView.annotationsOther", { count: ann.count }) : "",
    rev.count > 0 ? webT(rev.count === 1 ? "changes.lineCommentOne" : "changes.lineCommentOther", { count: rev.count }) : "",
  ].filter(Boolean);
  return parts.join(" · ") || raw;
}
