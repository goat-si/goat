// @vitest-environment jsdom
// A live-html visual's id keys its height slot in the shared WidgetViewportLru and, through RenderErrorBoundary and
// LiveVisualFrame, the life of its iframe. Timeline rows key it by their message (streamingId). A preview without one
// (a file preview, a PR description, a plan card) is keyed by the document's visual scope: the same text open in two
// panes gets two ids, an edit to the prose or to the visual keeps the id and the mounted frame, and a remount after
// virtualized scroll-away gets the same id back.
import { act, createElement, type ReactNode } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeAll, describe, expect, it } from "vitest";
import { EnvironmentId, type ScopedThreadRef } from "@goat2/contracts";
import ChatMarkdown from "../../ChatMarkdown.tsx";
import { ChatMarkdownVisualScopeContext } from "../chatMarkdownVisualScope.ts";
import {
  __resetWidgetViewportLruForTests,
  getSharedWidgetViewportLru,
} from "../../../timeline/widgetViewportLru.ts";

(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;

beforeAll(() => ChatMarkdown.preloadVisuals(), 30_000);

const THREAD = { environmentId: EnvironmentId.make("goat2-local"), threadId: "thr-visual-ids" } as unknown as ScopedThreadRef;
const mounted: Array<{ root: Root; host: HTMLElement }> = [];

afterEach(() => {
  for (const { root, host } of mounted.splice(0)) {
    act(() => root.unmount());
    host.remove();
  }
  __resetWidgetViewportLruForTests();
});

function doc(before: string, html: string, after = ""): string {
  return [before, "", "```live-html", html, "```", "", after].join("\n");
}

interface Options {
  readonly scope?: string;
  readonly visualScopeKey?: string;
  readonly streamingId?: string;
  readonly isStreaming?: boolean;
}

function element(text: string, options: Options): ReactNode {
  const markdown = createElement(ChatMarkdown, {
    text,
    cwd: undefined,
    threadRef: THREAD,
    isStreaming: options.isStreaming ?? false,
    ...(options.streamingId ? { streamingId: options.streamingId } : {}),
    ...(options.visualScopeKey ? { visualScopeKey: options.visualScopeKey } : {}),
  });
  return options.scope === undefined
    ? markdown
    : createElement(ChatMarkdownVisualScopeContext, { value: options.scope }, markdown);
}

async function mount(text: string, options: Options = {}) {
  const host = document.createElement("div");
  document.body.append(host);
  const root = createRoot(host);
  const entry = { root, host };
  mounted.push(entry);
  await act(async () => root.render(element(text, options)));
  return {
    host,
    rerender: (next: string, nextOptions: Options = options) =>
      act(async () => root.render(element(next, nextOptions))),
    unmount: () => {
      act(() => root.unmount());
      mounted.splice(mounted.indexOf(entry), 1);
      host.remove();
    },
  };
}

function frames(host: HTMLElement): HTMLElement[] {
  return [...host.querySelectorAll<HTMLElement>("[data-visual-id]")];
}

function ids(host: HTMLElement): string[] {
  return frames(host).map((node) => node.dataset.visualId ?? "");
}

const PLAN = doc("# Plan", "<div class='card'>alpha</div>", "Closing words.");

describe("live-html visual ids", () => {
  it("gives the same document open in two panes of one thread two ids and two height slots", async () => {
    const left = await mount(PLAN, { scope: "files:thr-visual-ids:tab-1:docs/plan.md" });
    const right = await mount(PLAN, { scope: "files:thr-visual-ids:tab-2:docs/plan.md" });
    const [leftId] = ids(left.host);
    const [rightId] = ids(right.host);
    expect(leftId).toBe("live-html:files:thr-visual-ids:tab-1:docs/plan.md:0:f0");
    expect(rightId).toBe("live-html:files:thr-visual-ids:tab-2:docs/plan.md:0:f0");
    const lru = getSharedWidgetViewportLru();
    lru.setCachedHeight(leftId!, 320);
    expect(lru.getCachedHeight(rightId!)).toBeUndefined();
    lru.setCachedHeight(rightId!, 140);
    expect(lru.getCachedHeight(leftId!)).toBe(320);
  });

  it("keeps the id, mounted frame, and iframe through edits to prose, fake fence text, and visual html", async () => {
    const preview = await mount(PLAN, { scope: "files:thr-visual-ids:tab-1:docs/plan.md" });
    const [frame] = frames(preview.host);
    const iframeBefore = preview.host.querySelector("iframe");
    expect(iframeBefore).not.toBeNull();
    const [id] = ids(preview.host);
    const sameStructureEdits = [
      doc("# Plan — Intro: the literal ```live-html is mentioned here.", "<div class='card'>alpha</div>", "Closing words."),
      doc("# Plan — Intro: the literal ```live-html is mentioned here.", "<div class='card'>alpha</div>", "Different closing words."),
      doc("# Plan — Intro: the literal ```live-html is mentioned here.", "<div class='card'>alpha, edited</div><p>```live-html</p>", "Different closing words."),
    ];
    for (const next of sameStructureEdits) {
      await preview.rerender(next);
      expect(ids(preview.host)).toEqual([id]);
      expect(frames(preview.host)[0]).toBe(frame);
      expect(preview.host.querySelector("iframe")).toBe(iframeBefore);
    }
    // Inserting a preceding markdown code fence containing literal ```live-html also keeps the exact same visualId (f0)
    const withPrecedingMarkdownFence = doc(
      "# Plan\n\nIntro: the literal ```live-html is mentioned here.\n\n````markdown\n```live-html\n<div>example only</div>\n```\n````",
      "<div class='card'>alpha</div>",
      "Closing words.",
    );
    await preview.rerender(withPrecedingMarkdownFence);
    expect(ids(preview.host)).toEqual([id]);
  });

  it("ignores literal live-html text inside an earlier visual when numbering subsequent visuals", async () => {
    const text = [
      doc("# Two visuals", "<pre>```live-html\n<div>literal</div></pre>"),
      "",
      "```live-html",
      "<div>second</div>",
      "```",
    ].join("\n");
    const { host } = await mount(text, { scope: "files:thr-visual-ids:tab-1:docs/two.md" });
    expect(ids(host)).toEqual([
      "live-html:files:thr-visual-ids:tab-1:docs/two.md:0:f0",
      "live-html:files:thr-visual-ids:tab-1:docs/two.md:0:f1",
    ]);
  });

  it("gets the same id back when the same preview unmounts and mounts again", async () => {
    const first = await mount(PLAN, { scope: "plan:row-7" });
    const before = ids(first.host);
    first.unmount();
    const second = await mount(PLAN, { scope: "plan:row-7" });
    expect(ids(second.host)).toEqual(before);
  });

  it("numbers each fence in a scoped document, and the visualScopeKey prop names the document", async () => {
    const text = [PLAN, "", "```live-html", "<div>second</div>", "```"].join("\n");
    const { host } = await mount(text, { visualScopeKey: "pr:github.com/acme/app#4" });
    expect(ids(host)).toEqual(["live-html:pr:github.com/acme/app#4:0:f0", "live-html:pr:github.com/acme/app#4:0:f1"]);
  });

  it("keeps a timeline row's streaming id format", async () => {
    const { host } = await mount(PLAN, { streamingId: "turn-7:assistant", scope: "ignored-for-timeline-rows" });
    expect(ids(host)[0]).toBe(`live-html:turn-7:assistant:0:${PLAN.indexOf("```live-html")}`);
  });

  it("keeps the thread-and-offset id for a document with no scope", async () => {
    const { host } = await mount(PLAN);
    expect(ids(host)[0]).toBe(`live-html:thr-visual-ids:0:${PLAN.indexOf("```live-html")}`);
  });

  it("gives a visual in a later block the same id in whole finalized, streaming split, and post-stream renders", async () => {
    const multiBlock = [
      "First paragraph before the visual.",
      "",
      "Second paragraph so the visual sits in block 2.",
      "",
      "```live-html",
      "<div class='card'>later block</div>",
      "```",
      "",
      "Closing paragraph.",
    ].join("\n");
    const expected = `live-html:turn-9:assistant:0:${multiBlock.indexOf("```live-html")}`;

    // Whole finalized render (never streamed this session).
    const whole = await mount(multiBlock, { streamingId: "turn-9:assistant", isStreaming: false });
    expect(ids(whole.host)).toEqual([expected]);
    whole.unmount();

    // Streaming split render, then finalized (still split via streamedThisSession).
    const streamed = await mount(multiBlock, { streamingId: "turn-9:assistant", isStreaming: true });
    expect(ids(streamed.host)).toEqual([expected]);
    await streamed.rerender(multiBlock, { streamingId: "turn-9:assistant", isStreaming: false });
    expect(ids(streamed.host)).toEqual([expected]);
  });
});
