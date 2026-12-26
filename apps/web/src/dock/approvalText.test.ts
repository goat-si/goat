import { describe, expect, it } from "vitest";
import { NEEDS_YOU_SUMMARY_MAX_CHARS } from "@goat2/contracts-rs";
import { item } from "../host/fakeHost.ts";
import { promptWasCut, summaryMayBeCut } from "./approvalText.ts";
import { dockRequests } from "./requests.ts";

const T = "2026-11-28T01:00:00.000Z";
const LONG = "x".repeat(NEEDS_YOU_SUMMARY_MAX_CHARS);
const decisions = (request: object, items = {}) =>
  dockRequests([{ requestId: "req", runId: "r1", itemId: null, kind: "approval", summary: "Run it?", at: T, ...request } as never], items).approvals.map((a) => [a.incomplete, a.options?.map((o) => o.decision)]);
const ALL = ["cancel", "decline", "acceptForSession", "accept"];

describe("summaryMayBeCut", () => {
  it("counts characters as the host does", () => {
    expect(summaryMayBeCut(LONG.slice(1))).toBe(false);
    expect(summaryMayBeCut(LONG)).toBe(true);
    expect(summaryMayBeCut("🐐".repeat(NEEDS_YOU_SUMMARY_MAX_CHARS - 1))).toBe(false);
    expect(summaryMayBeCut("🐐".repeat(NEEDS_YOU_SUMMARY_MAX_CHARS))).toBe(true);
  });

  it("trusts a note only when it repeats the summary, goes on and is whole itself", () => {
    expect(summaryMayBeCut(LONG, LONG + " and the end")).toBe(false);
    expect(summaryMayBeCut(LONG, LONG)).toBe(true);
    expect(summaryMayBeCut(LONG, "another text that is longer " + "y".repeat(300))).toBe(true);
    expect(summaryMayBeCut(LONG, LONG + "z".repeat(4000 - LONG.length))).toBe(true);
  });
});

describe("an approval without all of its text", () => {
  it("without an item can be approved only when its summary is whole", () => {
    expect(decisions({})).toEqual([[undefined, ALL]]);
    expect(decisions({ summary: LONG })).toEqual([["cut", ["decline"]]]);
    expect(decisions({ summary: LONG, context: LONG + " and the end" })).toEqual([[undefined, ALL]]);
  });

  it("can only be declined when the log left out the middle of its command", () => {
    const prompt = "echo start\n… [70000 bytes left out] …\necho end";
    expect(promptWasCut(prompt)).toBe(true);
    expect(promptWasCut("echo 'bytes left out'")).toBe(false);
    const cut = item("t", "r1", "it-1", T, { type: "approval_request", requestId: "req", requestKind: "command", prompt });
    expect(decisions({ itemId: "it-1" }, { req: cut })).toEqual([["loadable", ["decline"]]]);
    expect(decisions({ item: cut })).toEqual([["cut", ["decline"]]]);
  });
});
