// @vitest-environment jsdom
// Two Markdown previews open at once in the same thread (a file preview beside a plan card, or two files) used to share
// one live-html visual id (`live-html:<threadId>:0:0`), so the shared WidgetViewportLru gave both frames one height slot.
// The id must differ between documents and stay the same when the same document remounts (virtualized scroll-away).
import { act, createElement } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, describe, expect, it } from "vitest";
import { EnvironmentId, type ScopedThreadRef } from "@goat/contracts";
import ChatMarkdown from "../../ChatMarkdown.tsx";
import { __resetWidgetViewportLruForTests } from "../../../seam/goat2/timeline/widgetViewportLru.ts";

(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;

const THREAD = { environmentId: EnvironmentId.make("goat2-local"), threadId: "thr-visual-ids" } as unknown as ScopedThreadRef;
const roots: Array<{ root: Root; host: HTMLElement }> = [];

afterEach(() => {
  for (const { root, host } of roots.splice(0)) {
    act(() => root.unmount());
    host.remove();
  }
  __resetWidgetViewportLruForTests();
});

function doc(heading: string, html: string): string {
  return ["# " + heading, "", "```live-html", html, "```"].join("\n");
}

async function mount(text: string, streamingId?: string): Promise<{ root: Root; host: HTMLElement }> {
  const host = document.createElement("div");
  document.body.append(host);
  const root = createRoot(host);
  const entry = { root, host };
  roots.push(entry);
  await act(async () => {
    root.render(
      createElement(ChatMarkdown, {
        text,
        cwd: undefined,
        threadRef: THREAD,
        isStreaming: false,
        ...(streamingId ? { streamingId } : {}),
      }),
    );
  });
  return entry;
}

function visualIds(host: HTMLElement): string[] {
  return [...host.querySelectorAll<HTMLElement>("[data-visual-id]")].map((node) => node.dataset.visualId ?? "");
}

describe("live-html visual ids", () => {
  it("gives two previews of different documents in one thread different ids", async () => {
    // Same layout (fence at the same offset, block 0) and different content: only the documents differ.
    const a = await mount(doc("Plan", "<div class='card'>alpha</div>"));
    const b = await mount(doc("Note", "<div class='card'>bravo</div>"));
    const [idA] = visualIds(a.host);
    const [idB] = visualIds(b.host);
    expect(idA).toBeTruthy();
    expect(idB).toBeTruthy();
    expect(idA).not.toBe(idB);
  });

  it("keeps the same id when the same document unmounts and mounts again", async () => {
    const text = doc("Plan", "<div class='card'>alpha</div>");
    const first = await mount(text);
    const [before] = visualIds(first.host);
    act(() => first.root.unmount());
    roots.splice(roots.indexOf(first), 1);
    first.host.remove();
    const second = await mount(text);
    expect(visualIds(second.host)).toEqual([before]);
  });

  it("keeps a timeline row's streaming id unchanged", async () => {
    const { host } = await mount(doc("Reply", "<div>row</div>"), "turn-7:assistant");
    expect(visualIds(host)[0]).toMatch(/^live-html:turn-7:assistant:0:\d+$/);
  });
});

