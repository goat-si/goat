// @vitest-environment jsdom
// PRD Part 5-02 §2.6 (H2-#10): a finalized assistant message does no streaming-only work when it mounts again (a thread
// switch, a row scrolled back into view). A reply that streamed in this session reuses the blocks its stream already
// parsed instead of parsing its whole text again, and the incomplete-fence check runs once per parse, not per mount.
import { act, createElement } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, describe, expect, it, vi } from "vitest";

vi.mock("hast-util-to-jsx-runtime", async (importOriginal) => {
  const actual = await importOriginal<typeof import("hast-util-to-jsx-runtime")>();
  return { ...actual, toJsxRuntime: vi.fn(actual.toJsxRuntime) };
});
vi.mock("./MarkdownCodeBlock.logic", async (importOriginal) => {
  const actual = await importOriginal<typeof import("./MarkdownCodeBlock.logic")>();
  return { ...actual, isClosedCodeFence: vi.fn(actual.isClosedCodeFence) };
});

import { toJsxRuntime } from "hast-util-to-jsx-runtime";
import ChatMarkdown from "../ChatMarkdown";
import { isClosedCodeFence } from "./MarkdownCodeBlock.logic";

(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;

const cleanups: Array<() => Promise<void>> = [];
afterEach(async () => {
  for (const cleanup of cleanups.splice(0)) await cleanup();
});

function mount() {
  const container = document.createElement("div");
  document.body.appendChild(container);
  const root = createRoot(container);
  let mounted = true;
  const unmount = async () => {
    if (!mounted) return;
    mounted = false;
    await act(async () => root.unmount());
    container.remove();
  };
  cleanups.push(unmount);
  return {
    container,
    unmount,
    render: (props: { readonly text: string; readonly isStreaming: boolean; readonly streamingId: string }) =>
      act(async () =>
        root.render(
          createElement(ChatMarkdown, { ...props, cwd: undefined, revealStreamingTail: true, onRunShellCommand: () => undefined }),
        ),
      ),
  };
}

const parses = () => vi.mocked(toJsxRuntime).mock.calls.length;
const fenceChecks = () => vi.mocked(isClosedCodeFence).mock.calls.length;

describe("finalized assistant markdown on remount", () => {
  it("reuses the blocks a reply streamed this session instead of parsing its whole text again", async () => {
    const token = Math.random().toString(36).slice(2);
    const text = [
      "Streamed answer " + token + " with a **bold** word.",
      "- one\n- two",
      "\u0060\u0060\u0060ts\nconst streamed = 1;\n\u0060\u0060\u0060",
      "Closing line with \u0060code\u0060.",
    ].join("\n\n");
    const live = mount();
    for (const end of [20, 60, 90, text.length]) await live.render({ text: text.slice(0, end), isStreaming: true, streamingId: "reply-" + token });
    await live.render({ text, isStreaming: false, streamingId: "reply-" + token });
    const shown = live.container.textContent;
    await live.unmount();

    const before = parses();
    const again = mount();
    await again.render({ text, isStreaming: false, streamingId: "reply-" + token });
    expect(parses() - before).toBe(0);
    expect(again.container.textContent).toBe(shown);
  });

  it("checks each code fence once per parse, not on every remount", async () => {
    const token = Math.random().toString(36).slice(2);
    const text = [
      "History answer " + token + ".",
      "\u0060\u0060\u0060sh\necho one\n\u0060\u0060\u0060",
      "\u0060\u0060\u0060sh\necho two\n\u0060\u0060\u0060",
      "\u0060\u0060\u0060ts\nconst three = 3;\n\u0060\u0060\u0060",
    ].join("\n\n");
    const first = mount();
    await first.render({ text, isStreaming: false, streamingId: "history-" + token });
    expect(first.container.querySelectorAll("pre").length).toBeGreaterThanOrEqual(3);
    await first.unmount();

    const before = fenceChecks();
    const second = mount();
    await second.render({ text, isStreaming: false, streamingId: "history-" + token });
    expect(second.container.querySelectorAll("pre").length).toBeGreaterThanOrEqual(3);
    expect(fenceChecks() - before).toBe(0);
  });
});

