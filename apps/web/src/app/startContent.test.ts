import { describe, expect, it, vi } from "vitest";
import type { LogLine } from "../host/wire.ts";
import { preloadStartContent, startContentOf } from "./startContent.ts";

const line = (item: object) => ({ v: 1, seq: 1, at: "2026-12-25T00:00:00Z", type: "item.completed", item }) as unknown as LogLine;
const thread = (...items: object[]) => ({ lines: items.map(line) });
const answer = (text: string) => ({ type: "assistant_message", text });

describe("startContentOf", () => {
  it("reads the open thread only on a threads start", () => {
    const threads = { open: thread(answer("plain")), other: thread(answer("<b>x</b>"), { type: "dynamic_tool", toolName: "html_render" }) };
    expect(startContentOf(threads, { mode: "threads", threadId: "open" })).toEqual({ html: false, visuals: false });
    expect(startContentOf(threads, { mode: "threads", threadId: "other" })).toEqual({ html: true, visuals: true });
    expect(startContentOf(threads, { mode: "threads", threadId: null })).toEqual({ html: false, visuals: false });
    expect(startContentOf(threads, { mode: "bots", threadId: null })).toEqual({ html: true, visuals: true });
    expect(startContentOf(threads, { mode: "settings", threadId: "other" })).toEqual({ html: false, visuals: false });
  });

  it("counts a saved visual, generated media and a handoff, not a command", () => {
    const visuals = (item: object) => startContentOf({ t: thread(item) }, { mode: "threads", threadId: "t" }).visuals;
    expect(visuals({ type: "human_handoff", handoff: {} })).toBe(true);
    expect(visuals({ type: "command_execution", command: "ls" })).toBe(false);
  });

  it("finds HTML in messages and plans, not comparisons or arrows", () => {
    const html = (text: string) => startContentOf({ t: thread(answer(text)) }, { mode: "threads", threadId: "t" }).html;
    for (const text of ["<details>", "a <br/> b", "</p>", "<!-- note -->", '<img src="x">']) expect(html(text), text).toBe(true);
    for (const text of ["a < b and c > d", "x <- y", "1 <2>", ""]) expect(html(text), text).toBe(false);
    expect(startContentOf({ t: thread({ type: "proposed_plan", markdown: "<kbd>K</kbd>" }) }, { mode: "threads", threadId: "t" }).html).toBe(true);
    // A command's output is never markdown.
    expect(startContentOf({ t: thread({ type: "command_execution", output: "<html>" }) }, { mode: "threads", threadId: "t" }).html).toBe(false);
  });

  it("waits for nothing when the start thread needs nothing", () => {
    const client = { getSnapshot: () => ({ state: { threads: { t: thread(answer("plain")) } } }) } as unknown as Parameters<typeof preloadStartContent>[0];
    expect(preloadStartContent(client, { mode: "threads", threadId: "t" })).toBeNull();
  });

  it("loads the parser before the first render when a cached message has HTML", async () => {
    const parser = await import("../lib/markdown/markdownHtmlParser.ts");
    parser.setMarkdownHtmlParserLoader(() => import("rehype-raw").then((module) => module.default));
    const client = { getSnapshot: () => ({ state: { threads: { t: thread(answer("<b>x</b>")) } } }) } as unknown as Parameters<typeof preloadStartContent>[0];
    const load = preloadStartContent(client, { mode: "threads", threadId: "t" });
    expect(load).not.toBeNull();
    await load;
    expect(parser.markdownHtmlParserState()).toBe("ready");
    vi.restoreAllMocks();
  });
});
