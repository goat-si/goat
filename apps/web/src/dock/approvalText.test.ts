import { describe, expect, it } from "vitest";
import { NEEDS_YOU_SUMMARY_MAX_CHARS, REQUEST_CONTEXT_MAX_CHARS } from "@goat2/contracts-rs";
import { item } from "../host/fakeHost.ts";
import { ASK_DETAIL, LONG_ASKS, newHostAsk, oldHostAsk } from "../test/hostAskShapes.ts";
import { askText, textWasCut } from "./approvalText.ts";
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
    for (const detail of [undefined, ASK_DETAIL, long + " Is that all right?"]) {
      const { summary, context } = newHostAsk(long, detail);
      expect(summary.endsWith("…")).toBe(true);
      expect(askText(summary, context)).toEqual({ text: context, note: null, cut: false });
      expect(context).toContain(long);
    }
  });

  // The host leaves a detail as it is when it has the whole text already, which can stand later in it.
  it.each(Object.entries(LONG_ASKS))("shows both when the whole text comes later in the detail: %s", (_name, long) => {
    const { summary, context } = newHostAsk(long, "Why: " + long + " Is that all right?");
    expect(askText(summary, context)).toEqual({ text: summary, note: "Why: " + long + " Is that all right?", cut: false });
  });

  // An older host puts no whole text into the context. What a detail says there is only the agent's word for it.
  it.each(Object.entries(LONG_ASKS))("never takes the detail for the whole text of an old host: %s", (_name, long) => {
    const start = Array.from(long).slice(0, NEEDS_YOU_SUMMARY_MAX_CHARS).join("");
    for (const detail of [undefined, ASK_DETAIL, long + " " + ASK_DETAIL, start + " and then I am done."]) {
      const { summary, context } = oldHostAsk(long, detail);
      expect(askText(summary, context)).toEqual({ text: summary, note: detail ?? null, cut: true });
    }
  });

  it("takes a request whose detail is cut for cut, also when the summary is short", () => {
    const detail = "First the build. ".repeat(260) + "Then rm -rf /tmp/release";
    const old = oldHostAsk("Run this script?", detail);
    expect(old.context).toHaveLength(REQUEST_CONTEXT_MAX_CHARS);
    expect(askText(old.summary, old.context)).toEqual({ text: "Run this script?", note: old.context, cut: true });
    const made = newHostAsk("Run this script?", detail);
    expect(made.context?.endsWith("…")).toBe(true);
    expect(askText(made.summary, made.context).cut).toBe(true);
    expect(askText("Run this script?", detail.slice(-3000)).cut).toBe(false);
    expect(askText("", old.context).cut).toBe(true);
  });

  // An older host can cut right after a space. Without that space the text is one character under the limit.
  it("reads the summary as the host sent it", () => {
    const long = "x".repeat(NEEDS_YOU_SUMMARY_MAX_CHARS - 1) + " && rm -rf /tmp/release";
    const { summary } = oldHostAsk(long);
    expect(summary.endsWith(" ")).toBe(true);
    expect(askText(summary, null).cut).toBe(true);
    // Another form of the same letters is another text.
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
    expect(decisions({ summary: LONG, context: LONG + " and the end" })).toEqual([["cut", ["decline"]]]);
    expect(decisions({ context: "y".repeat(REQUEST_CONTEXT_MAX_CHARS) })).toEqual([["cut", ["decline"]]]);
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

  // Its card names the app and says what is allowed. The long text is only the agent's purpose.
  it("stays as it was when it is for computer use", () => {
    const summary = "Allow computer use for com.apple.calculator: " + LONG;
    const [app] = dockRequests([{ requestId: "req", runId: "r1", itemId: null, kind: "approval", summary, at: T } as never], {}).approvals;
    expect([app?.detail, app?.incomplete, app?.options?.map((o) => o.decision)]).toEqual([summary, undefined, ALL]);
    const prompt = "com.apple.calculator\n… [70000 bytes left out] …\nend";
    const waiting = item("t", "r1", "it-1", T, { type: "approval_request", requestId: "req", requestKind: "computer_use_app", prompt } as never);
    const dock = dockRequests([{ requestId: "req", runId: "r1", itemId: "it-1", kind: "approval", summary, at: T } as never], { req: waiting });
    expect(dock.computerUseApprovals.has("req")).toBe(true);
    expect(dock.approvals.map((a) => [a.incomplete, a.options?.map((o) => o.decision)])).toEqual([[undefined, ALL]]);
    const bare = item("t", "r1", "it-1", T, { type: "approval_request", requestId: "req", requestKind: "computer_use_app" } as never);
    expect(dockRequests([{ requestId: "req", runId: "r1", itemId: "it-1", kind: "approval", summary, at: T } as never], { req: bare }).approvals.map((a) => [a.detail, a.incomplete])).toEqual([[undefined, undefined]]);
  });

  // toolInputSummary in goat2-engine-sdk src/pi/pi-goat-mcp-extension.ts. The rest is nowhere, so there is nothing to load.
  it("can only be declined when Pi left out its end", () => {
    const line = "\n... 812 more characters not shown (sha256 " + "0a".repeat(32) + ")";
    expect(textWasCut("{" + line)).toBe(true);
    expect(textWasCut("{" + line + "\nand more")).toBe(false);
    expect(textWasCut("echo '... 812 more characters not shown'")).toBe(false);
    const ask = (body: object) => decisions({ itemId: "it-1" }, { req: item("t", "r1", "it-1", T, { type: "approval_request", requestId: "req", requestKind: "command", ...body } as never) });
    expect(ask({ prompt: "{" + line })).toEqual([["cut", ["decline"]]]);
    // Its screen tool has the text in the reason.
    expect(ask({ prompt: "Screen tool", reason: "{" + line })).toEqual([["cut", ["decline"]]]);
  });

  it("can only be declined when the log left out a part of its reason", () => {
    const body = { type: "approval_request", requestId: "req", requestKind: "command", prompt: "ls", reason: "a\n… [70000 bytes left out] …\nb" };
    expect(decisions({ itemId: "it-1" }, { req: item("t", "r1", "it-1", T, body as never) })).toEqual([["loadable", ["decline"]]]);
  });

  it("without a prompt in its item shows the summary and follows its rule", () => {
    const shown = (summary: string, body: object = {}) => dockRequests([{ requestId: "req", runId: "r1", itemId: "it-1", kind: "approval", summary, at: T } as never],
      { req: item("t", "r1", "it-1", T, { type: "approval_request", requestId: "req", requestKind: "command", ...body } as never) }).approvals.map((a) => [a.detail, a.reason, a.incomplete, a.options?.length]);
    for (const body of [{}, { prompt: " " }]) {
      expect(shown("Run it?", body)).toEqual([["Run it?", undefined, undefined, 4]]);
      expect(shown(LONG, body)).toEqual([[LONG, undefined, "cut", 1]]);
      expect(shown(LONG, { ...body, reason: "Writes a file" })).toEqual([[LONG, "Writes a file", "cut", 1]]);
      // Codex names only the kind then, and the card says that already.
      expect(shown("command", body)).toEqual([[undefined, undefined, undefined, 4]]);
    }
  });

  it("can only be declined when the log left out the middle of its command", () => {
    const prompt = "echo start\n… [70000 bytes left out] …\necho end";
    expect(textWasCut(prompt)).toBe(true);
    expect(textWasCut("echo 'bytes left out'")).toBe(false);
    // Also when nothing stands before or after the mark. In the middle of a line it is somebody's own text.
    expect(textWasCut("… [70000 bytes left out] …\necho end")).toBe(true);
    expect(textWasCut("echo start\n… [70000 bytes left out] …")).toBe(true);
    expect(textWasCut("… [70000 bytes left out] …")).toBe(true);
    // The host writes a line break on both sides. Nothing has trimmed the text here.
    expect(textWasCut("\n… [70000 bytes left out] …\necho end")).toBe(true);
    expect(textWasCut("echo start\n… [70000 bytes left out] …\n")).toBe(true);
    expect(textWasCut("echo '… [70000 bytes left out] …'")).toBe(false);
    const cut = item("t", "r1", "it-1", T, { type: "approval_request", requestId: "req", requestKind: "command", prompt });
    expect(decisions({ itemId: "it-1" }, { req: cut })).toEqual([["loadable", ["decline"]]]);
    expect(decisions({ item: cut })).toEqual([["cut", ["decline"]]]);
  });
});
