// @vitest-environment jsdom
import { act, type ReactNode } from "react";
import { createRoot } from "react-dom/client";
import { describe, expect, it, vi } from "vite-plus/test";

const captures = vi.hoisted(() => [] as Array<Record<string, unknown>>);

vi.mock("react-native", () => ({
  Platform: { OS: "ios" },
  Share: { share: vi.fn() },
  View: ({ children }: { children?: ReactNode }) => <div>{children}</div>,
}));

vi.mock("react-native-enriched-markdown", () => ({
  EnrichedMarkdownText: (props: Record<string, unknown>) => {
    captures.push(props);
    return <span data-markdown>{String(props.markdown ?? "")}</span>;
  },
}));

vi.mock("../i18n/I18nProvider", () => {
  const gt = (text: string) => text;
  return { useGT: () => gt };
});

vi.mock("../features/settings/appearance/AppearancePreferencesProvider", () => ({
  useAppearancePreferences: () => ({
    themeAppearance: "dark",
    mathRenderingEnabled: true,
  }),
}));

vi.mock("../components/ui/Menu", () => ({
  Menu: ({ children }: { children?: ReactNode }) => <div>{children}</div>,
}));

vi.mock("./useEnrichedLinkVariants", () => {
  const stable = { linkVariants: undefined, linkPillContent: undefined };
  return { useEnrichedLinkVariants: () => stable };
});

vi.mock("./enrichedMarkdownStyle", () => {
  const style = { paragraph: { fontSize: 15 } };
  return { enrichedStyle: () => style };
});

vi.mock("../lib/copyTextWithHaptic", () => ({
  copyTextWithHaptic: vi.fn(),
}));

vi.mock("./HighlightedCodeBlock", () => ({
  HighlightedCodeBlock: () => null,
  OpenFenceCodeContext: ({ children }: { children?: ReactNode }) => <>{children}</>,
}));

vi.mock("./MermaidCodeBlock", () => ({
  MermaidCodeBlock: () => null,
}));

import { MobileEnrichedMarkdownText } from "./EnrichedMarkdownText";

describe("MobileEnrichedMarkdownText Fabric prop stability", () => {
  it("keeps md4cFlags, containerStyle, and event callbacks referentially stable across streaming deltas", () => {
    vi.stubGlobal("IS_REACT_ACT_ENVIRONMENT", true);
    captures.length = 0;
    const host = document.createElement("div");
    const root = createRoot(host);
    const textStyle = {
      color: "#ffffff",
      fontSize: 15,
      lineHeight: 22,
      selectionColor: "#333333",
      selectionHandleColor: "#444444",
    } as never;
    const onLinkPress = vi.fn();
    const onImagePress = vi.fn();

    try {
      act(() => {
        root.render(
          <MobileEnrichedMarkdownText
            markdown="Streaming delta 1"
            streaming
            textStyle={textStyle}
            onLinkPress={onLinkPress}
            onImagePress={onImagePress}
          />,
        );
      });
      act(() => {
        root.render(
          <MobileEnrichedMarkdownText
            markdown="Streaming delta 1 + delta 2"
            streaming
            textStyle={textStyle}
            onLinkPress={onLinkPress}
            onImagePress={onImagePress}
          />,
        );
      });
      expect(captures).toHaveLength(2);
      const [first, second] = captures;
      expect(second!.md4cFlags).toBe(first!.md4cFlags);
      expect(second!.containerStyle).toBe(first!.containerStyle);
      expect(second!.onLinkPress).toBe(first!.onLinkPress);
      expect(second!.onImagePress).toBe(first!.onImagePress);
      expect(second!.onLinksChange).toBe(first!.onLinksChange);
      expect(second!.linkRecognition).toBe(first!.linkRecognition);
      expect(second!.selectionMenuConfig).toBe(first!.selectionMenuConfig);
      expect(second!.renderers).toBe(first!.renderers);
    } finally {
      act(() => root.unmount());
      vi.unstubAllGlobals();
    }
  });
});
