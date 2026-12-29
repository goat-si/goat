import { describe, expect, it } from "vitest";
import type { MessagesTimelineRow } from "../components/chat/MessagesTimeline.logic.ts";
import { withReplyCaptionRows } from "./replyCaptionRows.tsx";

describe("withReplyCaptionRows stability", () => {
  it("memoizes the wrapped filter function by (filter, captions) identity", () => {
    const baseFilter = (rows: MessagesTimelineRow[]) => rows;
    const captions = new Map([["m1", "caption"]]);
    const a = withReplyCaptionRows(baseFilter, captions);
    const b = withReplyCaptionRows(baseFilter, captions);
    expect(a).toBe(b);
    expect(withReplyCaptionRows(undefined, captions)).toBe(withReplyCaptionRows(undefined, captions));
    expect(withReplyCaptionRows(baseFilter, new Map([["m1", "caption"]]))).not.toBe(a);
  });
});
