// @vitest-environment jsdom
// The HTML parser as an on-demand chunk (#7115): what a message shows while it is missing, once it is there and when it
// did not load, and that nothing drawn without it is kept or skips the sanitizer.
import rehypeRaw from "rehype-raw";
import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { loadMarkdownHtmlParser, markdownHtmlParserState, setMarkdownHtmlParserLoader } from "../lib/markdown/markdownHtmlParser.ts";
import { searchableMessageSegments } from "../lib/markdown/threadFindText.ts";
import { CHAT_MARKDOWN_REHYPE_PLUGINS, CHAT_MARKDOWN_REMARK_PLUGINS } from "../lib/markdownPipeline.ts";
import { renderMarkdownWithParser, useMarkdownHtmlParserState } from "./markdownHtmlParserState.tsx";
import ChatMarkdown from "../components/ChatMarkdown";
import { createMarkdownRenderer, isProvisionalMarkdown } from "../components/chat/markdownRenderer.ts";

(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

const HTML = "before **bold** <kbd>K</kbd>\n\n<details><summary>More</summary>hidden<script>alert(1)</script></details>\n\n<img src=x onerror=alert(1)>";
const newRenderer = () => createMarkdownRenderer({
  remarkPlugins: CHAT_MARKDOWN_REMARK_PLUGINS, rehypePlugins: CHAT_MARKDOWN_REHYPE_PLUGINS, components: {}, urlTransform: (url) => url,
});
type Parser = typeof rehypeRaw;
function deferredLoad() {
  let resolve!: (parser: Parser) => void;
  let reject!: (error: Error) => void;
  const load = vi.fn(() => new Promise<Parser>((ok, fail) => { resolve = ok; reject = fail; }));
  return { load, arrive: () => resolve(rehypeRaw), fail: () => reject(new Error("chunk missing")) };
}

let root: Root;
let host: HTMLElement;
let render: ReturnType<typeof newRenderer>;
function Message({ text }: { readonly text: string }) {
  return renderMarkdownWithParser(render, text, useMarkdownHtmlParserState());
}
const show = (text: string) => act(async () => { root.render(<Message text={text} />); });
const expectSafe = () => {
  expect(host.querySelector("script")).toBeNull();
  expect(host.querySelector('[onerror]')).toBeNull();
};

beforeEach(() => {
  host = document.createElement("div");
  root = createRoot(host);
  render = newRenderer();
});
afterEach(async () => {
  await act(async () => root.unmount());
  setMarkdownHtmlParserLoader(async () => rehypeRaw);
  await loadMarkdownHtmlParser();
});

describe("markdown that needs the HTML parser", () => {
  it("does not ask for the parser without HTML", async () => {
    const chunk = deferredLoad();
    setMarkdownHtmlParserLoader(chunk.load);
    await show("plain **text** and `<b>code</b>`");
    expect(chunk.load).not.toHaveBeenCalled();
    expect(isProvisionalMarkdown(render("plain **text** and `<b>code</b>`"))).toBe(false);
  });

  it("leaves the raw tags out while it loads, then draws them, and keeps only the second result", async () => {
    const chunk = deferredLoad();
    setMarkdownHtmlParserLoader(chunk.load);
    await show(HTML);
    expect(chunk.load).toHaveBeenCalledTimes(1);
    expect(host.querySelector("strong")?.textContent).toBe("bold");
    expect(host.textContent).toContain("K");
    expect(host.textContent).not.toContain("<");
    expect(host.querySelector("kbd, details")).toBeNull();
    expectSafe();
    const early = render(HTML);
    expect(isProvisionalMarkdown(early)).toBe(true);
    render.retain(HTML, early);

    await act(async () => { chunk.arrive(); });
    expect(markdownHtmlParserState()).toBe("ready");
    expect(host.querySelector("kbd")?.textContent).toBe("K");
    expect(host.querySelector("details summary")?.textContent).toBe("More");
    expectSafe();
    const final = render(HTML);
    expect(isProvisionalMarkdown(final)).toBe(false);
    render.retain(HTML, final)();
    expect(render(HTML)).toBe(final);
  });

  it("shows the source as text with a retry when it did not load, and recovers", async () => {
    const first = deferredLoad();
    const second = deferredLoad();
    const chunks = [first, second];
    const load = vi.fn(() => (chunks.shift() ?? second).load());
    setMarkdownHtmlParserLoader(load);
    await show(HTML);
    await act(async () => { first.fail(); });
    expect(markdownHtmlParserState()).toBe("failed");
    expect(host.querySelector("pre")?.textContent).toBe(HTML);
    expect(host.querySelector("[role=alert] button")).not.toBeNull();
    expectSafe();
    // Drawing again does not hammer a chunk that failed; only the person's retry (or the next load call) asks again.
    await show(HTML + " ");
    expect(load).toHaveBeenCalledTimes(1);

    await act(async () => { host.querySelector<HTMLButtonElement>("[role=alert] button")?.click(); });
    expect(load).toHaveBeenCalledTimes(2);
    await act(async () => { second.arrive(); });
    expect(host.querySelector("details")).not.toBeNull();
    expect(host.querySelector("[role=alert]")).toBeNull();
  });

  it("draws a finished chat message again after a retry, and does not keep the notice for the next time", async () => {
    const first = deferredLoad();
    const second = deferredLoad();
    const chunks = [first, second];
    setMarkdownHtmlParserLoader(() => (chunks.shift() ?? second).load());
    const text = "a <kbd>K</kbd> only this test shows";
    const message = () => act(async () => { root.render(<ChatMarkdown text={text} cwd={undefined} />); });
    await message();
    await act(async () => { first.fail(); });
    expect(host.querySelector("[role=alert] button")).not.toBeNull();
    await act(async () => { host.querySelector<HTMLButtonElement>("[role=alert] button")?.click(); });
    await act(async () => { second.arrive(); });
    expect(host.querySelector("[role=alert]")).toBeNull();
    expect(host.querySelector("kbd")?.textContent).toBe("K");
    await act(async () => { root.render(null); });
    await message();
    expect(host.querySelector("[role=alert]")).toBeNull();
    expect(host.querySelector("kbd")?.textContent).toBe("K");
  });

  it("counts text inside HTML for thread find once it is there", async () => {
    const chunk = deferredLoad();
    setMarkdownHtmlParserLoader(chunk.load);
    const segments = () => (searchableMessageSegments({ role: "assistant", text: "<div>needle</div>", streaming: false, context: undefined }) ?? []).join(" ");
    expect(segments()).not.toContain("<div>");
    await act(async () => { chunk.arrive(); });
    expect(segments()).toContain("needle");
  });
});
