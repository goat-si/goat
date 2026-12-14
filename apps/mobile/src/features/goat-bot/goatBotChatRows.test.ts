import { describe, expect, it } from "vite-plus/test";
import type { GoatBotRow } from "@goat2/client-runtime/goatBot";

import { createBotMessageSelector, goatBotChatRows, goatBotRenderKey, goatBotVisualScope } from "./goatBotChatRows";

it("keeps the list key and visual scope through reply completion", () => {
  const streaming = { kind: "bot", id: "stream", renderKey: "run-reply:1" };
  const finished = { kind: "bot", id: "user-notified:2", renderKey: "run-reply:1" };
  expect(goatBotRenderKey(streaming)).toBe(goatBotRenderKey(finished));
  expect(goatBotVisualScope(streaming)).toBe(goatBotVisualScope(finished));
});

const at = "2026-11-11T02:00:00Z";
const bot = (id: string, first: boolean, groupPosition: "single" | "first" | "middle" | "last") =>
  ({
    kind: "bot",
    id,
    text: id,
    createdAt: at,
    tone: "reply",
    proactive: false,
    replyTo: null,
    options: [],
    firstInGroup: first,
    groupPosition,
  }) as GoatBotRow;
const task = (id: string, first: boolean, groupPosition: "single" | "first" | "middle" | "last") =>
  ({
    kind: "task",
    id,
    createdAt: at,
    firstInGroup: first,
    groupPosition,
  }) as unknown as GoatBotRow;
const day = (id: string) => ({ kind: "day", id, at }) as GoatBotRow;
const hideTasks = (row: Exclude<GoatBotRow, { kind: "day" }>) => row.kind === "task";
const shape = (rows: GoatBotRow[]) =>
  rows.map((row) => (row.kind === "day" ? row.id : `${row.id}:${row.groupPosition}`));

describe("goatBotChatRows", () => {
  it("makes the next reply first when the hidden card opened its group", () => {
    const rows = [task("t", true, "first"), bot("a", false, "middle"), bot("b", false, "last")];
    expect(shape(goatBotChatRows(rows, hideTasks))).toEqual(["a:first", "b:last"]);
  });

  it("makes the previous reply last when the hidden card closed its group", () => {
    const rows = [bot("a", true, "first"), task("t", false, "last")];
    expect(shape(goatBotChatRows(rows, hideTasks))).toEqual(["a:single"]);
  });

  it("keeps group boundaries the full timeline drew", () => {
    const rows = [bot("a", true, "single"), task("t", true, "first"), bot("b", false, "last")];
    expect(shape(goatBotChatRows(rows, hideTasks))).toEqual(["a:single", "b:single"]);
  });

  it("drops a day stamp that headed only hidden rows", () => {
    const rows = [day("d1"), bot("a", true, "single"), day("d2"), task("t", true, "single")];
    expect(shape(goatBotChatRows(rows, hideTasks))).toEqual(["d1", "a:single"]);
  });

  it("leaves the timeline as it was when nothing is hidden", () => {
    const rows = [day("d1"), bot("a", true, "first"), bot("b", false, "last")];
    expect(goatBotChatRows(rows, () => false)).toEqual(rows);
  });
});

it("reuses rebuilt messages without hiding a new choice, delivery change or grouping", () => {
  const select = createBotMessageSelector();
  const ask = { ...bot("a", true, "single"), options: ["Yes"] } as GoatBotRow;
  const sent = {
    kind: "user", id: "u", text: "Hello", createdAt: at, firstInGroup: true, groupPosition: "single",
    sendKey: null, requestKey: null, delivery: { state: "sent" }, showReceipt: true,
  } as const;
  const initial = select([ask, sent]);
  const projected = select([{ ...ask, options: ["Yes"] } as GoatBotRow, { ...sent, delivery: { state: "sent" } }]);
  expect(projected).toBe(initial);
  const changed = select([{ ...ask, options: ["No"] } as GoatBotRow, { ...sent, delivery: { state: "read", readAt: at } }]);
  expect(changed[0]).toMatchObject({ options: ["No"] });
  expect(changed[1]).toMatchObject({ delivery: { state: "read" } });
  expect(select([{ ...changed[0]!, groupPosition: "first" } as GoatBotRow])[0]).toMatchObject({ groupPosition: "first" });
});
