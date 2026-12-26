import { describe, expect, it } from "vitest";
import { NEEDS_YOU_SUMMARY_MAX_CHARS, REQUEST_CONTEXT_MAX_CHARS } from "@goat2/contracts-rs";
import { item } from "../host/fakeHost.ts";
import { ASK_DETAIL, LONG_ASKS, newHostAsk, oldHostAsk } from "../test/hostAskShapes.ts";
import { askText, promptWasCut } from "./approvalText.ts";
import { dockRequests } from "./requests.ts";

const T = "2026-11-28T01:00:00.000Z";
const LONG = "x".repeat(NEEDS_YOU_SUMMARY_MAX_CHARS);
const decisions = (request: object, items = {}) =>
  dockRequests([{ requestId: "req", runId: "r1", itemId: null, kind: "approval", summary: "Run it?", at: T, ...request } as never], items).approvals.map((a) => [a.incomplete, a.options?.map((o) => o.decision)]);
const ALL = ["cancel", "decline", "acceptForSession", "accept"];

describe("askText", () => {
  it("takes a summary at the limit of the host, or one with its mark, for cut", () => {
    const cut = (summary: string) => askText(summary, null).cut;
    expect(cut(LONG.slice(1))).toBe(false);
    expect(cut(LONG)).toBe(true);
    expect(cut("🐐".repeat(NEEDS_YOU_SUMMARY_MAX_CHARS - 1))).toBe(false);
    expect(cut("🐐".repeat(NEEDS_YOU_SUMMARY_MAX_CHARS))).toBe(true);
    // The mark of the host comes after 160 to 199 characters. A person's or an agent's own is not taken for it.
    expect(cut("Continue…")).toBe(false);
    expect(cut("x".repeat(98) + "…")).toBe(false);
    expect(cut("x".repeat(99) + "…")).toBe(true);
    expect(cut("x".repeat(184) + "…")).toBe(true);
  });

  it.each(Object.entries(LONG_ASKS))("shows the whole text of a new host: %s", (_name, long) => {
    for (const detail of [undefined, ASK_DETAIL, "Why: " + long + " Is that all right?"]) {
      const { summary, context } = newHostAsk(long, detail);
      expect(summary.endsWith("…")).toBe(true);
      expect(askText(summary, context)).toEqual({ text: context, note: null, cut: false });
      expect(context).toContain(long);
    }
  });

  it.each(Object.entries(LONG_ASKS))("knows the whole text of an old host only when its detail has it: %s", (_name, long) => {
    for (const detail of [undefined, ASK_DETAIL]) {
      const { summary, context } = oldHostAsk(long, detail);
      expect(askText(summary, context)).toEqual({ text: summary, note: detail ?? null, cut: true });
    }
    const { summary, context } = oldHostAsk(long, long + " " + ASK_DETAIL);
    expect(askText(summary, context)).toEqual({ text: long + " " + ASK_DETAIL, note: null, cut: false });
  });

  // An older host can cut right after a space. Without that space the text is one character under the limit.
  it("reads the summary as the host sent it", () => {
    const long = "x".repeat(NEEDS_YOU_SUMMARY_MAX_CHARS - 1) + " && rm -rf /tmp/release";
    const { summary } = oldHostAsk(long);
    expect(summary.endsWith(" ")).toBe(true);
    expect(askText(summary, null).cut).toBe(true);
    expect(askText(summary, long).cut).toBe(false);
    // Other blanks or another form of the same letters are another text.
    expect(askText(summary, long.replace(" &&", "\t&&")).cut).toBe(true);
    const korean = LONG_ASKS["in decomposed Korean"];
    expect(askText(newHostAsk(korean).summary, korean.normalize("NFC")).cut).toBe(true);
  });

  it("does not take a context that is cut itself, or that ends where the summary ends, for the whole text", () => {
    const long = LONG_ASKS["cut at a space"];
    const { summary } = newHostAsk(long);
    const head = summary.slice(0, -1);
    expect(askText(summary, head).cut).toBe(true);
    expect(askText(summary, head + " \n").cut).toBe(true);
    expect(askText(summary, "Another text. " + ASK_DETAIL.repeat(9)).cut).toBe(true);
    const fill = (length: number) => long + " " + "y".repeat(length - long.length - 1);
    expect(askText(summary, fill(REQUEST_CONTEXT_MAX_CHARS - 1)).cut).toBe(false);
    expect(askText(summary, fill(REQUEST_CONTEXT_MAX_CHARS)).cut).toBe(true);
    // The host cuts a long detail at a space too, so its mark can come before the limit.
    expect(askText(summary, fill(REQUEST_CONTEXT_MAX_CHARS - 1) + "…").cut).toBe(true);
    expect(askText(summary, fill(3300) + "…").cut).toBe(true);
    // A short text that an agent ends that way is whole.
    expect(askText(summary, long + " and so on…").cut).toBe(false);
  });

  it("leaves a short ask and its detail apart", () => {
    expect(askText("Continue…", ASK_DETAIL)).toEqual({ text: "Continue…", note: ASK_DETAIL, cut: false });
  });
});

describe("an approval without all of its text", () => {
  it("without an item can be approved only when its summary is whole", () => {
    expect(decisions({})).toEqual([[undefined, ALL]]);
    expect(decisions({ summary: LONG })).toEqual([["cut", ["decline"]]]);
    expect(decisions({ summary: LONG, context: LONG + " and the end" })).toEqual([[undefined, ALL]]);
  });

  it.each(Object.entries(LONG_ASKS))("in the dock follows the host that cut it: %s", (_name, long) => {
    const shown = (request: object) => dockRequests([{ requestId: "req", runId: "r1", itemId: null, kind: "approval", at: T, ...request } as never], {}).approvals.map((a) => [a.detail, a.reason, a.incomplete]);
    for (const detail of [undefined, ASK_DETAIL]) {
      const made = newHostAsk(long, detail);
      expect(shown(made)).toEqual([[made.context, undefined, undefined]]);
      expect(decisions(made)).toEqual([[undefined, ALL]]);
      const old = oldHostAsk(long, detail);
      expect(shown(old)).toEqual([[old.summary, detail, "cut"]]);
      expect(decisions(old)).toEqual([["cut", ["decline"]]]);
    }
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
