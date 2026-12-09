import { describe, expect, it } from "vite-plus/test";

import {
  botFindEntries,
  findConversationMatches,
  findExcerpt,
  plainFindText,
  stepFindIndex,
  threadFindEntries,
} from "./conversationFindMatches";

describe("conversation find matches", () => {
  it("counts every occurrence in conversation order, folding case and curly apostrophes", () => {
    const entries = [
      { id: "a", text: "Find the bar. find it again" },
      { id: "b", text: "nothing here" },
      { id: "c", text: "FIND’s last" },
    ];
    expect(findConversationMatches(entries, "find").map((m) => [m.entryId, m.occurrence])).toEqual([
      ["a", 0],
      ["a", 1],
      ["c", 0],
    ]);
    expect(findConversationMatches(entries, "find's")).toHaveLength(1);
    expect(findConversationMatches(entries, "   ")).toEqual([]);
  });

  it("matches what the reader sees, not markdown syntax", () => {
    expect(plainFindText("See [the docs](https://example.com/find) and **bold** text")).toBe(
      "See the docs and bold text",
    );
    expect(plainFindText("```ts\nconst find = 1;\n```")).toBe("const find = 1;\n");
    expect(plainFindText("## Heading\n> quoted `code`")).toBe("Heading\nquoted code");
    expect(findConversationMatches([{ id: "a", text: "[label](https://find.example)" }], "find")).toEqual([]);
    expect(findConversationMatches([{ id: "a", text: "a **find** b" }], "a find b")).toHaveLength(1);
  });

  it("steps with wrap-around", () => {
    expect(stepFindIndex(0, 3, 1)).toBe(1);
    expect(stepFindIndex(2, 3, 1)).toBe(0);
    expect(stepFindIndex(0, 3, -1)).toBe(2);
    expect(stepFindIndex(0, 0, 1)).toBe(0);
  });

  it("cuts an excerpt around the active match", () => {
    const text = "x".repeat(80) + "needle" + "y".repeat(80);
    const [match] = findConversationMatches([{ id: "a", text }], "needle");
    expect(findExcerpt(match!)).toEqual({ before: "…" + "x".repeat(32), match: "needle", after: "y".repeat(32) + "…" });
  });

  it("takes messages from a thread feed and text rows from a bot chat", () => {
    const feed = [
      { type: "message", id: "m1", createdAt: "", message: { text: "hello" } },
      { type: "activity-group", id: "g1", createdAt: "" },
      { type: "message", id: "m2", createdAt: "", message: { text: "" } },
    ] as never;
    expect(threadFindEntries(feed)).toEqual([{ id: "m1", text: "hello" }]);
    const rows = [
      { kind: "day", id: "d" },
      { kind: "user", id: "u", text: "hi" },
      { kind: "bot", id: "b", text: "reply" },
      { kind: "unread", id: "n" },
    ] as never;
    expect(botFindEntries(rows)).toEqual([
      { id: "u", text: "hi" },
      { id: "b", text: "reply" },
    ]);
  });
});
