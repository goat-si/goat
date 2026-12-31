import type { ComposerContextRecord } from "@goat2/contracts-rs";
import { extractContextRecordsFromMarkdown, mergeContextRecords, pruneStaleTabContextRecords } from "./composerContextRecords.ts";

/** The records a message carries: the editor's own, then those its text still names among the draft's saved ones. */
export function contextRecordsForSend(
  text: string,
  live: ReadonlyArray<ComposerContextRecord>,
  saved: ReadonlyArray<ComposerContextRecord>,
) {
  return mergeContextRecords(live, extractContextRecordsFromMarkdown(text, pruneStaleTabContextRecords(text, saved)));
}
