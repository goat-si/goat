import { EnvironmentId } from "@goat2/contracts";
import { act, type ReactNode } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, beforeEach, expect, it, vi } from "vite-plus/test";

const mocks = vi.hoisted(() => ({
  onLinkPress: null as null | ((href: string) => void),
  navigate: vi.fn(),
  openExternal: vi.fn(async () => true),
}));

vi.mock("react-native", () => ({
  Platform: { OS: "ios" },
  View: (props: { readonly children?: ReactNode }) => <div>{props.children}</div>,
}));
vi.mock("../../components/ui/AppSymbol", () => ({ SymbolView: () => null }));
vi.mock("../../components/markdown/markdownMediaRenderer", () => ({
  createMarkdownMediaRenderer: () => () => null,
}));
vi.mock("../../lib/environmentMediaUri", () => ({ readMobileMediaConnection: () => undefined }));
vi.mock("../../native/useMarkdownImageSource", () => ({
  useMarkdownImageSource: () => async () => null,
}));
vi.mock("../../lib/markdownLinkIcons", () => ({ markdownLinkIcon: () => null }));
vi.mock("../../lib/openExternalUrl", () => ({ tryOpenExternalUrl: mocks.openExternal }));
vi.mock("../../lib/useUniwindTheme", () => ({
  useUniwindTheme: () => ({ "--color-danger-foreground": "red", "--color-foreground": "ink" }),
}));
vi.mock("../../lib/rootNavigation", () => ({
  rootNavigationRef: { isReady: () => true, navigate: mocks.navigate },
}));
vi.mock("../../native/SelectableMarkdownText", () => ({
  SelectableMarkdownText: (props: { readonly markdown: string; readonly onLinkPress: (href: string) => void }) => {
    mocks.onLinkPress = props.onLinkPress;
    return <span>{props.markdown}</span>;
  },
}));
vi.mock("../../state/atom-registry", () => ({ appAtomRegistry: { get: () => [] } }));
vi.mock("../../state/threads", () => ({ environmentThreadShells: { threadRefsAtom: "refs" } }));
vi.mock("../files/FileMarkdownPreview", () => ({
  useMarkdownPreviewStyles: () => ({ nativeTextStyle: { linkColor: "link" } }),
}));
vi.mock("../settings/appearance/useScaledTextRole", () => ({
  useScaledTextRole: () => ({ fontSize: 16, lineHeight: 22 }),
}));
vi.mock("../threads/liveVisualBlocks", () => ({
  splitLiveVisualBlocks: (markdown: string) => [{ kind: "markdown", markdown, sourceOffset: 0 }],
}));
vi.mock("./goatBotLinkActions", () => ({ showGoatBotLinkActions: () => undefined }));
vi.mock("./goatBotChangeRequestText", () => ({
  goatBotChangeRequestLinks: (markdown: string) => ({ markdown, labels: new Map() }),
}));

import { GoatBotMarkdown } from "./GoatBotMarkdown";

const home = EnvironmentId.make("bot-home");
let root: ReturnType<typeof createRoot> | null = null;

beforeEach(() => {
  vi.stubGlobal("IS_REACT_ACT_ENVIRONMENT", true);
  mocks.onLinkPress = null;
  mocks.navigate.mockReset();
  mocks.openExternal.mockClear();
});

afterEach(() => {
  act(() => root?.unmount());
  root = null;
  vi.unstubAllGlobals();
});

async function tap(href: string, threadId: string | null) {
  root = createRoot(document.createElement("div"));
  act(() =>
    root!.render(
      <GoatBotMarkdown
        text={`See [the link](${href})`}
        environmentId={home}
        threadId={threadId}
        onSelectThread={() => undefined}
      />,
    ),
  );
  expect(mocks.onLinkPress).not.toBeNull();
  await act(async () => {
    mocks.onLinkPress?.(href);
    await Promise.resolve();
  });
}

it("opens a file link with its line in the conversation's file viewer", async () => {
  await tap("file:///repo/src/app.ts#L10-L20", "bot-chat");
  await vi.waitFor(() => expect(mocks.navigate).toHaveBeenCalledOnce());
  expect(mocks.navigate).toHaveBeenCalledWith("ThreadFile", {
    environmentId: "bot-home",
    threadId: "bot-chat",
    path: ["", "repo", "src", "app.ts"],
    line: "10",
  });
  expect(mocks.openExternal).not.toHaveBeenCalled();
});

it("opens a workspace-relative document link in the conversation's file viewer", async () => {
  await tap("docs/plan.md", "bot-chat");
  await vi.waitFor(() => expect(mocks.navigate).toHaveBeenCalledOnce());
  expect(mocks.navigate).toHaveBeenCalledWith("ThreadFile", {
    environmentId: "bot-home",
    threadId: "bot-chat",
    path: ["docs", "plan.md"],
  });
});

it.each(["javascript:alert(1)", "data:text/html,<b>x</b>", "custom-app://open"])(
  "opens nothing for %j",
  async (href) => {
    await tap(href, "bot-chat");
    // A file tap opens through this module; settling it first means a wrongly opened link would show.
    await act(async () => {
      await import("../../lib/rootNavigation");
    });
    expect(mocks.navigate).not.toHaveBeenCalled();
    expect(mocks.openExternal).not.toHaveBeenCalled();
  },
);
