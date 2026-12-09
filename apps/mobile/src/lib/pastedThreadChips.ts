// Pasted thread links become thread chips in the phone's composer (owner 2026-12-10), as on the web: a link copied with
// "Copy thread" elsewhere (or an agent's goat-thread:// link) is replaced by the composer's thread reference plus its
// context record, so the chip shows the thread's title and the agent gets the thread to read when the message is sent.
// Only text that arrived in one change (a paste, a keyboard suggestion) converts; typing a link by hand stays text.
import { scopeThreadRef } from "@goat/client-runtime/environment";
import { shortThreadIdLabel } from "@goat/client-runtime/remote-reports";
import { findPastedThreadLinks } from "@goat/client-runtime/thread-link-paste";
import { ThreadId, type EnvironmentId, type ThreadContextRecord } from "@goat/contracts";
import {
  formatComposerContextReference,
  sanitizeComposerContextLabel,
  toKindScopedComposerContextId,
} from "@goat/shared/composerContextReferences";

import { encodeRemoteMachineThreadId } from "../../../../packages/v1/client-runtime/src/goat2/remoteThreadIdentity";
import { resolveMobileThreadLink } from "./mobileThreadLinks";

export interface PastedThreadShell {
  readonly environmentId: EnvironmentId;
  readonly id: ThreadId;
  readonly title: string;
}

/** The span of `next` that a single edit of `previous` inserted. */
export function insertedRange(previous: string, next: string): { readonly start: number; readonly end: number } {
  let start = 0;
  const limit = Math.min(previous.length, next.length);
  while (start < limit && previous.charCodeAt(start) === next.charCodeAt(start)) start += 1;
  let suffix = 0;
  while (
    suffix < limit - start &&
    previous.charCodeAt(previous.length - 1 - suffix) === next.charCodeAt(next.length - 1 - suffix)
  )
    suffix += 1;
  return { start, end: next.length - suffix };
}

export function chipPastedThreadLinks(input: {
  readonly previousText: string;
  readonly text: string;
  readonly environmentId: EnvironmentId;
  readonly contextThreadId: string | null;
  readonly shells: ReadonlyArray<PastedThreadShell>;
}): { readonly text: string; readonly records: ReadonlyArray<ThreadContextRecord>; readonly caret: number } | null {
  const inserted = insertedRange(input.previousText, input.text);
  if (inserted.end - inserted.start < 2) return null;
  const links = findPastedThreadLinks(input.text).filter(
    (link) => link.start >= inserted.start && link.end <= inserted.end,
  );
  if (links.length === 0) return null;
  const held = input.shells.filter((shell) => shell.environmentId === input.environmentId);
  const refs = held.map((shell) => scopeThreadRef(shell.environmentId, shell.id));
  const records = new Map<string, ThreadContextRecord>();
  let text = "";
  let cursor = 0;
  let shift = 0;
  for (const link of links) {
    const resolved = resolveMobileThreadLink({
      environmentId: input.environmentId,
      threadId: ThreadId.make(link.host === null ? link.threadId : encodeRemoteMachineThreadId(link.host, link.threadId)),
      contextThreadId: input.contextThreadId,
      refs,
    });
    // Two machines hold the id, or none can be placed: the link stays text rather than naming the wrong thread.
    if (resolved.kind !== "thread") continue;
    const shell = held.find((candidate) => candidate.id === resolved.ref.threadId);
    const label = sanitizeComposerContextLabel(
      shell?.title.trim() || link.title || shortThreadIdLabel(link.threadId),
      "thread",
    );
    const record: ThreadContextRecord = {
      version: 1,
      kind: "thread",
      contextId: toKindScopedComposerContextId("thread", resolved.ref.threadId),
      label,
      title: label,
      environmentId: resolved.ref.environmentId,
      threadId: resolved.ref.threadId,
    };
    records.set(record.contextId, record);
    const reference = formatComposerContextReference(record);
    text += input.text.slice(cursor, link.start) + reference;
    shift += reference.length - (link.end - link.start);
    cursor = link.end;
  }
  if (records.size === 0) return null;
  text += input.text.slice(cursor);
  return { text, records: [...records.values()], caret: inserted.end + shift };
}
