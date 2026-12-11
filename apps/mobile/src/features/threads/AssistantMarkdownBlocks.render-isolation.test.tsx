// @vitest-environment jsdom
import { act, type ReactNode } from "react";
import { EnvironmentId } from "@goat2/contracts";
import { createRoot } from "react-dom/client";
import { expect, it, vi } from "vite-plus/test";

const renders = vi.hoisted(() => new Map<string, number>());
vi.mock("react-native", () => ({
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
    useLiveThreadLinkLabels: (markdown: string) => markdown,
    useContextChipIcons: () => icons,
  };
});
vi.mock("../../native/SelectableMarkdownText", () => ({
  SelectableMarkdownText: ({ markdown }: { markdown: string }) => {
    const key = markdown.includes("Prefix") ? "prefix" : "tail";
    renders.set(key, (renders.get(key) ?? 0) + 1);
    return <span data-part={key}>{markdown}</span>;
  },
}));

import { AssistantMarkdownBlocks } from "./AssistantMarkdownBlocks";
import { AssistantMarkdownContent } from "./AssistantMarkdownContent";

it("keeps an unchanged completed fold quiet while the following text streams and updates references", async () => {
  vi.stubGlobal("IS_REACT_ACT_ENVIRONMENT", true);
  renders.clear();
  const rootElement = document.createElement("div");
  const root = createRoot(rootElement);
  const markdownStyles = { nativeTextStyle: {} as never };
  const linkHandlers = {
    onLinkPress: () => {},
    fileContextMenu: () => undefined,
    onFileContextMenuAction: () => {},
  };
  const renderImage = () => null;
  const render = (tail: string) =>
    act(() =>
      root.render(
        <AssistantMarkdownBlocks
          markdown={`<details open>\n<summary>More</summary>\n\nPrefix [link][id]\n\n</details>\n\n${tail}`}
          streaming
          iconSubtleColor="black"
          markdownStyles={markdownStyles}
          linkHandlers={linkHandlers}
          renderImage={renderImage}
        />,
      ),
    );
  try {
    render("Tail 1");
    render("Tail 2");
    render("Tail 3");
    expect(renders.get("prefix")).toBe(1);
    expect(renders.get("tail")).toBe(3);
    render("Tail 3\n\n[id]: https://example.com");
    expect(renders.get("prefix")).toBe(2);
    expect(rootElement.querySelector('[data-part="prefix"]')?.textContent).toContain(
      "[id]: https://example.com",
    );
  } finally {
    act(() => root.unmount());
    vi.unstubAllGlobals();
  }
});

it("isolates the fold through the live markdown content parent", () => {
  vi.stubGlobal("IS_REACT_ACT_ENVIRONMENT", true);
  renders.clear();
  const root = createRoot(document.createElement("div"));
  const markdownStyles = { nativeTextStyle: {} as never };
  const linkHandlers = {
    onLinkPress: () => {},
    fileContextMenu: () => undefined,
    onFileContextMenuAction: () => {},
  };
  const renderImage = () => null;
  const render = (tail: string) =>
    act(() =>
      root.render(
        <AssistantMarkdownContent
          markdown={`<details open>\n<summary>More</summary>\n\nPrefix\n\n</details>\n\n${tail}`}
          streaming
          environmentId={EnvironmentId.make("test")}
          markdownStyles={markdownStyles}
          linkHandlers={linkHandlers}
          renderImage={renderImage}
        />,
      ),
    );
  try {
    render("Tail 1");
    render("Tail 2");
    render("Tail 3");
    expect(renders.get("prefix")).toBe(1);
    expect(renders.get("tail")).toBe(3);
  } finally {
    act(() => root.unmount());
    vi.unstubAllGlobals();
  }
});
