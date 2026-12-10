// @vitest-environment jsdom
import { act, createElement } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, describe, expect, it, vi } from "vite-plus/test";

const lexer = vi.hoisted(() => ({ calls: [] as number[] }));
vi.mock("expo", async () => {
  const { createWasmHighlightsModule } = await import("../../lib/highlights.testing");
  const highlights = createWasmHighlightsModule();
  return {
    requireOptionalNativeModule: () => ({
      tokenize(source: string, language: number) {
        lexer.calls.push(source.length);
        return highlights.tokenize(source, language);
      },
    }),
  };
});
vi.mock("react-native", () => ({
  Text: (props: { children?: unknown }) => createElement("span", null, props.children as never),
}));
vi.mock("../../components/ui/AppText", () => ({
  AppText: (props: { children?: unknown }) => createElement("p", null, props.children as never),
}));

import { MAX_CHAT_HIGHLIGHT_CHARACTERS } from "../../native/codeBlockMarkdown";
import { useMarkdownCodeHighlight } from "./markdownCodeHighlightState";
import { commandCodeText, ReplCodeText } from "./ReplCodeText";

const codeOf = (characters: number) => {
  const line = "const value = compute(1, 2);\n";
  return line.repeat(Math.ceil(characters / line.length)).slice(0, characters);
};

let cleanup: (() => Promise<void>) | null = null;
afterEach(async () => {
  await cleanup?.();
  cleanup = null;
  vi.unstubAllGlobals();
});

async function render(element: ReturnType<typeof createElement>) {
  vi.stubGlobal("IS_REACT_ACT_ENVIRONMENT", true);
  const container = document.createElement("div");
  document.body.append(container);
  const root = createRoot(container);
  await act(() => root.render(element));
  cleanup = async () => {
    await act(() => root.unmount());
    container.remove();
  };
  return container;
}

function HookProbe(props: { readonly code: string; readonly onLines: (lines: unknown) => void }) {
  props.onLines(
    useMarkdownCodeHighlight({ code: props.code, enabled: true, language: "typescript", theme: "dark" }),
  );
  return null;
}

// Every token becomes a nested Text in the feed, lexed and expanded on the JS thread, so code
// past the chat limit stays plain wherever it is shown (REPL cells, workflow scripts, comments).
describe("work-log and markdown highlighting stays within the chat limit", () => {
  it("colours code within the limit", async () => {
    lexer.calls.length = 0;
    let lines: unknown = undefined;
    await render(createElement(HookProbe, { code: codeOf(1_000), onLines: (value) => (lines = value) }));
    expect(Array.isArray(lines)).toBe(true);
    expect(lexer.calls).toEqual([1_000]);
  });

  it("leaves code over the limit plain without lexing it", async () => {
    lexer.calls.length = 0;
    let lines: unknown = undefined;
    const code = codeOf(MAX_CHAT_HIGHLIGHT_CHARACTERS + 1);
    await render(createElement(HookProbe, { code, onLines: (value) => (lines = value) }));
    expect(lines).toBeNull();
    expect(lexer.calls).toEqual([]);
  });

  it("shows a large REPL cell as plain text", async () => {
    lexer.calls.length = 0;
    const code = codeOf(MAX_CHAT_HIGHLIGHT_CHARACTERS * 4);
    const container = await render(createElement(ReplCodeText, { code, theme: "dark" }));
    expect(lexer.calls).toEqual([]);
    expect(container.querySelectorAll("span")).toHaveLength(0);
    expect(container.textContent).toBe(code);
  });

  it("shows a large tool command as plain text", async () => {
    lexer.calls.length = 0;
    const command = `cat > big.ts <<'EOF'\n${codeOf(MAX_CHAT_HIGHLIGHT_CHARACTERS * 4)}EOF`;
    const container = await render(commandCodeText(command, "dark")!);
    expect(lexer.calls).toEqual([]);
    expect(container.querySelectorAll("span")).toHaveLength(0);
    expect(container.textContent).toBe(command.trim());
  });

  it("still colours a small tool command", async () => {
    lexer.calls.length = 0;
    const container = await render(commandCodeText("git status --short", "dark")!);
    expect(lexer.calls.length).toBeGreaterThan(0);
    expect(container.querySelectorAll("span").length).toBeGreaterThan(0);
  });
});
