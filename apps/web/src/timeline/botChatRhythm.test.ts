import { describe, expect, it } from "vitest";
import { withBotChatRhythm } from "./botChatRhythm.ts";
import type { MessagesTimelineRow } from "./messages-timeline/types.ts";

const msg = (id: string, role: "user" | "assistant") => ({ kind: "message", id, createdAt: "", message: { id, role } }) as unknown as MessagesTimelineRow;
const meta = (id: string) => ({ kind: "assistant-meta", id: "meta:" + id, createdAt: "", message: { id, role: "assistant" } }) as unknown as MessagesTimelineRow;
const html = (id: string) => ({ kind: "html-render", id, createdAt: "", htmlRender: { attachmentId: id, title: "", height: 24 } }) as unknown as MessagesTimelineRow;
const NONE: ReadonlySet<string> = new Set();

describe("withBotChatRhythm", () => {
  it("marks speaker gaps, bubble groups and the meta rows inside a group, as the rows read in order", () => {
    const rows = [msg("u1", "user"), msg("u2", "user"), msg("a1", "assistant"), meta("a1"), msg("a2", "assistant"), meta("a2"), html("status"), msg("u3", "user")];
    const out = withBotChatRhythm(rows, NONE);
    expect(out.map((r) => r.botRhythm ?? null)).toEqual([
      { gap: "speaker" }, { gap: "tight" },
      { gap: "speaker", group: "first" }, { metaHidden: true }, { gap: "tight", group: "last" }, null,
      null, { gap: "speaker" },
    ]);
  });

  it("starts a new group at the unread divider's answer", () => {
    const rows = [msg("a1", "assistant"), msg("a2", "assistant"), msg("a3", "assistant")];
    expect(withBotChatRhythm(rows, new Set(["a2"])).map((r) => r.botRhythm?.group)).toEqual(["single", "first", "last"]);
  });

  it("keeps row objects and the array when nothing changes, and redraws only the rows that do", () => {
    const first = withBotChatRhythm([msg("a1", "assistant"), msg("a2", "assistant")], NONE);
    expect(withBotChatRhythm(first, NONE)).toBe(first);
    const grown = withBotChatRhythm([...first, msg("a3", "assistant")], NONE);
    expect(grown[0]).toBe(first[0]);
    expect(grown[1]).not.toBe(first[1]);
    expect(grown.map((r) => r.botRhythm?.group)).toEqual(["first", "middle", "last"]);
  });
});
