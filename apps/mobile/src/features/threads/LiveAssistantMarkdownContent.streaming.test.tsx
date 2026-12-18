// @vitest-environment jsdom
import { act, type ReactNode } from "react";
import { EnvironmentId } from "@goat2/contracts";
import { createRoot } from "react-dom/client";
import { expect, it, vi } from "vite-plus/test";

const rendered = vi.hoisted(() => [] as Array<string>);
vi.mock("react-native", () => ({
  Platform: { OS: "ios" },
  View: ({ children }: { children?: ReactNode }) => <div>{children}</div>,
  Pressable: ({ children }: { children?: ReactNode }) => <div>{children}</div>,
}));
vi.mock("expo-haptics", () => ({}));
vi.mock("../../components/ui/AppSymbol", () => ({ SymbolView: () => null }));
vi.mock("../../components/ui/AppText", () => ({
  AppText: ({ children }: { children?: ReactNode }) => <span>{children}</span>,
}));
vi.mock("../../components/ui/Button", () => ({ Button: () => null }));
vi.mock("./thread-work-log", () => ({ ThreadDisclosureChevron: () => null }));
vi.mock("../../lib/useUniwindTheme", () => ({
  useUniwindTheme: () => ({ "--color-icon-subtle": "black" }),
}));
vi.mock("../../native/useEnrichedLinkVariants", () => ({
  withChipIcon: (value: unknown) => value,
}));
vi.mock("../../state/entities", () => {
  const icons = new Map<string, string>();
  return {
    useAssistantMessageText: () => null,
    useLiveThreadLinkLabels: (markdown: string) => markdown,
    useContextChipIcons: () => icons,
  };
});
vi.mock("../../native/SelectableMarkdownText", () => ({
  SelectableMarkdownText: ({ markdown }: { markdown: string }) => {
    rendered.push(markdown);
    return <span data-markdown>{markdown}</span>;
  },
}));

import { LiveAssistantMarkdownContent } from "./LiveAssistantMarkdownContent";
import { clearStreamingMarkdownChunksForTests } from "./streamingMarkdownChunks";

const paragraph = (index: number) =>
  `Paragraph ${index} ${"explains one more step of the change in plain words. ".repeat(8)}`.trim();

it("re-renders only the streaming tail of a long reply and retains settled chunks smoothly when streaming ends", () => {
  vi.stubGlobal("IS_REACT_ACT_ENVIRONMENT", true);
  clearStreamingMarkdownChunksForTests();
  rendered.length = 0;
  const blocks = Array.from({ length: 40 }, (_, index) =>
    index === 5 ? "See [the guide][guide]." : index === 30 ? "[guide]: https://example.com/guide" : paragraph(index),
  );
  const reply = `${blocks.join("\n\n")}\n`;
  const rootElement = document.createElement("div");
  const root = createRoot(rootElement);
  const props = {
    detailRef: null,
    projectedItem: undefined,
    environmentId: EnvironmentId.make("test"),
    markdownStyles: { nativeTextStyle: {} as never },
    linkHandlers: {
      onLinkPress: () => {},
      fileContextMenu: () => undefined,
      onFileContextMenuAction: () => {},
    },
    renderImage: () => null,
  };
  const ticks = 50;
  let wholeDocumentChars = 0;
  try {
    for (let tick = 1; tick <= ticks; tick += 1) {
      const text = reply.slice(0, Math.ceil((reply.length * tick) / ticks));
      wholeDocumentChars += text.length;
      act(() => root.render(<LiveAssistantMarkdownContent {...props} fallbackText={text} streaming />));
    }
    const streamedRenders = rendered.length;
    const streamedChars = rendered.reduce((sum, markdown) => sum + markdown.length, 0);
    // Each tick renders the tail, plus each chunk once when it settles (and once more when a later definition
    // arrives); before, each tick rendered the whole reply, 50 renders of a growing document.
    expect(streamedRenders).toBeLessThanOrEqual(ticks + 2 * 12);
    expect(streamedChars).toBeLessThan(wholeDocumentChars / 3);
    console.info(
      "live-markdown metrics",
      JSON.stringify({ ticks, wholeDocumentChars, streamedChars, streamedRenders }),
    );
    const streamingNodes = [...rootElement.querySelectorAll("[data-markdown]")];
    expect(streamingNodes.length).toBeGreaterThan(1);
    // A reference defined in a later chunk still resolves in an earlier one.
    const guide = streamingNodes.find((node) =>
      node.textContent?.includes("See [the guide][guide]"),
    );
    expect(guide?.textContent).toContain("[guide]: https://example.com/guide");

    const rendersBeforeEnd = rendered.length;
    act(() =>
      root.render(<LiveAssistantMarkdownContent {...props} fallbackText={reply} streaming={false} />),
    );
    const finished = [...rootElement.querySelectorAll("[data-markdown]")];
    // Settled chunks remain mounted on stream end instead of unmounting and re-parsing the whole document.
    expect(finished.length).toBe(streamingNodes.length);
    const endAddedRenders = rendered.slice(rendersBeforeEnd);
    const endAddedChars = endAddedRenders.reduce((sum, markdown) => sum + markdown.length, 0);
    expect(endAddedRenders.length).toBeLessThanOrEqual(1);
    expect(endAddedChars).toBeLessThan(reply.length / 2);
    const finishedGuide = finished.find((node) =>
      node.textContent?.includes("See [the guide][guide]"),
    );
    expect(finishedGuide?.textContent).toContain("[guide]: https://example.com/guide");
  } finally {
    act(() => root.unmount());
    vi.unstubAllGlobals();
  }
});

it("renders an already-settled reply as a single document when mounted without streaming", () => {
  vi.stubGlobal("IS_REACT_ACT_ENVIRONMENT", true);
  clearStreamingMarkdownChunksForTests();
  rendered.length = 0;
  const blocks = Array.from({ length: 40 }, (_, index) => paragraph(index));
  const reply = `${blocks.join("\n\n")}\n`;
  const rootElement = document.createElement("div");
  const root = createRoot(rootElement);
  const props = {
    detailRef: null,
    projectedItem: undefined,
    environmentId: EnvironmentId.make("test"),
    markdownStyles: { nativeTextStyle: {} as never },
    linkHandlers: {
      onLinkPress: () => {},
      fileContextMenu: () => undefined,
      onFileContextMenuAction: () => {},
    },
    renderImage: () => null,
  };
  try {
    act(() =>
      root.render(<LiveAssistantMarkdownContent {...props} fallbackText={reply} streaming={false} />),
    );
    const nodes = [...rootElement.querySelectorAll("[data-markdown]")];
    expect(nodes).toHaveLength(1);
    expect(nodes[0]?.textContent).toBe(reply);
  } finally {
    act(() => root.unmount());
    vi.unstubAllGlobals();
  }
});
