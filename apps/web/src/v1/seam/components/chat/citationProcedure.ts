// Seam (lane F, wp7 / message markdown): replaces v1 apps/web/src/components/chat/citationProcedure.ts @916b5cc. GOAT 2 has no assistant citations (no cited history to page in). The citation phase types and resolveCitationPhase are copied verbatim from v1 citationProcedure.ts:11-20, 87-105; v1's history loader is not carried.
// Listed in docs/PROVENANCE.md (v1 bridge table).
import type { TimelineEntry } from "../../../session-logic.ts";
import type { MessagesTimelineRow } from "../../../components/chat/MessagesTimeline.logic.ts";

/** Whether the cited response is in the loaded history, after paging toward it. */
export type CitedHistory =
  | { readonly _tag: "loading" }
  | { readonly _tag: "found" }
  | { readonly _tag: "failed" };

export type CitationPhase =
  | { readonly _tag: "loading" }
  | { readonly _tag: "expanding" }
  | { readonly _tag: "ready"; readonly rowId: string }
  | { readonly _tag: "failed" };

export function resolveCitationPhase(input: {
  readonly history: CitedHistory;
  readonly messageId: string;
  readonly entries: ReadonlyArray<TimelineEntry>;
  readonly rows: ReadonlyArray<MessagesTimelineRow>;
}): CitationPhase {
  if (input.history._tag === "failed") return { _tag: "failed" };
  const source = input.entries.find(
    (entry) => entry.kind === "message" && entry.message.id === input.messageId,
  );
  // The history store can hold the message a render before the entries do.
  if (!source) return { _tag: "loading" };
  if (source.kind !== "message" || source.message.role !== "assistant") return { _tag: "failed" };
  const row = input.rows.find(
    (candidate) => candidate.kind === "message" && candidate.message.id === input.messageId,
  );
  if (row) return { _tag: "ready", rowId: row.id };
  return { _tag: "expanding" };
}
