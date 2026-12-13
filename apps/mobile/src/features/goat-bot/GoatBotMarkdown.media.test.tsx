// @vitest-environment jsdom
// Inline images and videos in GOAT Bot chat (#5859): bot markdown resolves host-local,
// home-relative, workspace-relative, direct, HTML <img>/<video>, mixed-paragraph, and list-item
// media through the shared renderer and image resolver, shows the unavailable state instead of an
// empty block, gives media replies a full-width bubble, and falls back from the native feed.
import { EnvironmentId, ThreadId } from "@goat2/contracts";
import { act, type ReactNode } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vite-plus/test";

import type { FilePreviewSource } from "../../components/FilePreviewModal.types";
import type {
  MarkdownImageRenderer,
  MarkdownImageSourceResolver,
} from "../../native/SelectableMarkdownText.types";

const mocks = vi.hoisted(() => ({
  selectableProps: null as null | {
    readonly markdown: string;
    readonly renderImage?: MarkdownImageRenderer;
    readonly resolveImageSource?: MarkdownImageSourceResolver;
    readonly fileEmbedLabel?: (href: string, standalone: boolean) => string | null;
    readonly onImagePress?: (href: string) => void;
    readonly onLinkPress?: (href: string) => void;
  },
  imageSourceCalls: [] as Array<unknown>,
  resolverFn: vi.fn(async () => ({ uri: "file:///cache/resolved.png" })),
  navigate: vi.fn(),
  openExternal: vi.fn(async () => true),
}));

vi.mock("react-native", () => ({
  Platform: { OS: "ios" },
  View: (props: { readonly children?: ReactNode; readonly className?: string; readonly style?: unknown; readonly testID?: string }) => (
    <div data-testid={props.testID} data-class={props.className} data-style={JSON.stringify(props.style ?? null)}>
      {props.children}
    </div>
  ),
  Text: (props: { readonly children?: ReactNode; readonly onPress?: () => void; readonly accessibilityLabel?: string }) => (
    <span aria-label={props.accessibilityLabel} onClick={props.onPress}>
      {props.children}
    </span>
  ),
  Pressable: (props: { readonly children?: ReactNode; readonly onPress?: () => void; readonly accessibilityLabel?: string }) => (
    <button type="button" aria-label={props.accessibilityLabel} onClick={props.onPress}>
      {props.children}
    </button>
  ),
}));
vi.mock("../../components/ui/AppSymbol", () => ({ SymbolView: () => null }));
vi.mock("../../components/ui/AppText", () => ({
  AppText: (props: { readonly children?: ReactNode; readonly onPress?: () => void; readonly accessibilityLabel?: string }) => (
    <span data-app-text="" aria-label={props.accessibilityLabel} onClick={props.onPress}>
      {props.children}
    </span>
  ),
}));
vi.mock("../../lib/markdownLinkIcons", () => ({ markdownLinkIcon: () => null }));
vi.mock("../../lib/openExternalUrl", () => ({ tryOpenExternalUrl: mocks.openExternal }));
vi.mock("../../lib/useUniwindTheme", () => ({
  useUniwindTheme: () => ({ "--color-danger-foreground": "red", "--color-foreground": "ink" }),
}));
vi.mock("../../lib/rootNavigation", () => ({
  rootNavigationRef: { isReady: () => true, navigate: mocks.navigate },
}));
vi.mock("../../lib/environmentMediaUri", () => ({
  readMobileMediaConnection: () => undefined,
}));
vi.mock("../../native/useMarkdownImageSource", () => ({
  useMarkdownImageSource: (input: unknown) => {
    mocks.imageSourceCalls.push(input);
    return mocks.resolverFn;
  },
}));
vi.mock("../../native/SelectableMarkdownText", () => ({
  SelectableMarkdownText: (props: NonNullable<typeof mocks.selectableProps>) => {
    mocks.selectableProps = props;
    return <div data-selectable-markdown="">{props.markdown}</div>;
  },
}));
vi.mock("../../components/markdown/MarkdownImage", () => ({
  ThreadMarkdownImage: (props: {
    readonly environmentId: EnvironmentId;
    readonly resource: unknown;
    readonly alt: string | null;
    readonly onPressPreview: (source: FilePreviewSource) => void;
  }) => (
    <button
      type="button"
      data-thread-image=""
      data-env={String(props.environmentId)}
      data-resource={JSON.stringify(props.resource)}
      data-alt={props.alt ?? ""}
      onClick={() =>
        props.onPressPreview({
          kind: "image",
          environmentId: props.environmentId,
          resource: props.resource as never,
          name: props.alt ?? "Image",
        })
      }
    >
      image
    </button>
  ),
  ThreadMarkdownDirectImage: (props: {
    readonly environmentId: EnvironmentId;
    readonly uri: string;
    readonly alt: string | null;
    readonly onPressPreview: (source: FilePreviewSource) => void;
  }) => (
    <button
      type="button"
      data-direct-image=""
      data-env={String(props.environmentId)}
      data-uri={props.uri}
      data-alt={props.alt ?? ""}
      onClick={() => props.onPressPreview({ kind: "image", uri: props.uri, name: props.alt ?? "Image" })}
    >
      direct-image
    </button>
  ),
  ThreadMarkdownImageUnavailable: (props: { readonly alt: string | null }) => (
    <div data-image-unavailable="" data-alt={props.alt ?? ""}>
      Image unavailable
    </div>
  ),
}));
vi.mock("../../components/markdown/MarkdownVideo", () => ({
  ThreadMarkdownVideo: (props: {
    readonly source: unknown;
    readonly environmentId?: EnvironmentId;
  }) => (
    <div
      data-thread-video=""
      data-env={props.environmentId ? String(props.environmentId) : ""}
      data-source={JSON.stringify(props.source)}
    >
      video
    </div>
  ),
}));
vi.mock("../threads/ThreadInlineFilePreview", () => ({
  ThreadInlineFilePreview: (props: { readonly source: unknown }) => (
    <div data-inline-audio="" data-source={JSON.stringify(props.source)}>
      audio
    </div>
  ),
}));
vi.mock("../../state/atom-registry", () => ({ appAtomRegistry: { get: () => [] } }));
vi.mock("../../state/threads", () => ({ environmentThreadShells: { threadRefsAtom: "refs" } }));
vi.mock("../files/FileMarkdownPreview", () => ({
  useMarkdownPreviewStyles: () => ({ nativeTextStyle: { linkColor: "#0a84ff", fontSize: 16, lineHeight: 22 } }),
}));
vi.mock("../settings/appearance/useScaledTextRole", () => ({
  useScaledTextRole: () => ({ fontSize: 16, lineHeight: 22 }),
}));
vi.mock("../../components/GoatWordmark", () => ({ GoatWordmark: () => null }));
vi.mock("./GoatBotFace", () => ({ GoatBotProgressFace: () => null }));
vi.mock("./GoatBotShimmerText", () => ({ GoatBotShimmerText: () => null }));
vi.mock("./GoatBotTableCard", () => ({ GoatBotTableCard: (props: { children?: ReactNode }) => props.children }));
vi.mock("./GoatBotMessageActions", () => ({
  GoatBotMessageActions: (props: { children?: ReactNode }) => props.children,
}));
vi.mock("./goatBotLinkActions", () => ({ showGoatBotLinkActions: () => undefined }));
vi.mock("./goatBotChangeRequestText", () => ({
  goatBotChangeRequestContext: () => null,
  goatBotChangeRequestLinks: (markdown: string) => ({ markdown, labels: new Map() }),
}));

import type { GoatBotRow } from "@goat2/client-runtime/goatBot";
import { shouldCollapseGoatBotBubble } from "./GoatBotCollapsibleBubble";
import { GoatBotMarkdown } from "./GoatBotMarkdown";
import { goatBotNativeFeedFallback } from "./goatBotNativeRowMapper";
import { GoatBotReplyCards } from "./GoatBotReplyCards";

const envId = EnvironmentId.make("bot-home");
const threadId = ThreadId.make("bot-chat-1");

let unmount: (() => Promise<void>) | null = null;

beforeEach(() => {
  vi.stubGlobal("IS_REACT_ACT_ENVIRONMENT", true);
  mocks.selectableProps = null;
  mocks.imageSourceCalls = [];
  mocks.resolverFn.mockClear();
  mocks.navigate.mockReset();
  mocks.openExternal.mockClear();
});

afterEach(async () => {
  await unmount?.();
  unmount = null;
  vi.unstubAllGlobals();
});

async function draw(element: ReactNode) {
  const container = document.createElement("div");
  const root = createRoot(container);
  await act(async () => root.render(element));
  unmount = () => act(async () => root.unmount());
  return container;
}

describe("GoatBotMarkdown inline media rendering (#5859)", () => {
  it("renders host-local absolute, ~/ and workspace-relative images directly and opens preview on tap", async () => {
    const previews: FilePreviewSource[] = [];
    const view = await draw(
      <GoatBotMarkdown
        text={[
          "Here are the generated images:",
          "![Generated goat](/Users/jun/goat-image-test/goat_codex.png)",
          "![Home shot](~/goat-image-test/goat_codex.png)",
          "![Chart](images/chart.png)",
        ].join("\n")}
        environmentId={envId}
        threadId={threadId}
        workspaceRoot="/Users/jun/repo"
        onSelectThread={() => undefined}
        onPressMediaPreview={(source) => previews.push(source)}
      />,
    );

    expect(mocks.imageSourceCalls).toContainEqual({
      environmentId: envId,
      threadId,
      workspaceRoot: "/Users/jun/repo",
    });

    const images = [...view.querySelectorAll<HTMLButtonElement>("[data-thread-image]")];
    expect(images).toHaveLength(3);
    expect(images.map((node) => JSON.parse(node.dataset.resource ?? "null"))).toEqual([
      { _tag: "media-file", threadId: "bot-chat-1", path: "/Users/jun/goat-image-test/goat_codex.png" },
      { _tag: "media-file", threadId: "bot-chat-1", path: "/Users/jun/goat-image-test/goat_codex.png" },
      { _tag: "media-file", threadId: "bot-chat-1", path: "/Users/jun/repo/images/chart.png" },
    ]);
    await act(async () => images[0]?.click());
    expect(previews).toHaveLength(1);
    expect(view.querySelector("[data-selectable-markdown]")?.textContent).toBe(
      "Here are the generated images:",
    );
  });

  it("renders mixed-paragraph, list-item, HTML <video>, and direct HTTPS media directly through the media renderer", async () => {
    const view = await draw(
      <GoatBotMarkdown
        text={[
          "Check out ![Demo clip](/Users/jun/goat-image-test/demo.mp4) and ![Remote](https://cdn.example.com/goat.png) now.",
          "",
          "- ![List shot](/Users/jun/goat-image-test/list.png)",
          '- <video src="/Users/jun/goat-image-test/html-clip.mp4" title="HTML clip"></video>',
        ].join("\n")}
        environmentId={envId}
        threadId={threadId}
        workspaceRoot="/Users/jun/repo"
        onSelectThread={() => undefined}
      />,
    );

    const videos = [...view.querySelectorAll<HTMLElement>("[data-thread-video]")];
    expect(videos).toHaveLength(2);
    expect(videos.map((node) => JSON.parse(node.dataset.source ?? "null"))).toMatchObject([
      {
        type: "media",
        name: "Demo clip",
        environmentId: "bot-home",
        resource: { _tag: "media-file", threadId: "bot-chat-1", path: "/Users/jun/goat-image-test/demo.mp4" },
      },
      {
        type: "media",
        name: "HTML clip",
        environmentId: "bot-home",
        resource: { _tag: "media-file", threadId: "bot-chat-1", path: "/Users/jun/goat-image-test/html-clip.mp4" },
      },
    ]);

    const direct = view.querySelector<HTMLElement>("[data-direct-image]");
    expect(direct?.dataset.uri).toBe("https://cdn.example.com/goat.png");

    const listImage = view.querySelector<HTMLElement>("[data-thread-image]");
    expect(JSON.parse(listImage?.dataset.resource ?? "null")).toEqual({
      _tag: "media-file",
      threadId: "bot-chat-1",
      path: "/Users/jun/goat-image-test/list.png",
    });
  });

  it("renders the unavailable state (never a blank inline placeholder) for blocked paths or missing environment in mixed paragraphs and lists", async () => {
    const blockedView = await draw(
      <GoatBotMarkdown
        text={"See ![Broken](javascript:alert(1)) here\n- ![Also broken](javascript:void(0))"}
        environmentId={envId}
        threadId={threadId}
        workspaceRoot={null}
        onSelectThread={() => undefined}
      />,
    );
    expect(blockedView.querySelectorAll("[data-image-unavailable]")).toHaveLength(2);

    await unmount?.();
    const noEnvView = await draw(
      <GoatBotMarkdown
        text={"Here:\n![Local](/Users/jun/goat.png)"}
        environmentId={null}
        threadId={null}
        workspaceRoot={null}
        onSelectThread={() => undefined}
      />,
    );
    expect(noEnvView.querySelectorAll("[data-image-unavailable]")).toHaveLength(1);
  });

  it("extracts linked, table-cell, emphasis-wrapped, and mid-line blockquote media without breaking Markdown syntax or leaking native placeholders", async () => {
    const linkedView = await draw(
      <GoatBotMarkdown
        text={"[![chart](/missing.png)](https://example.com) and [![](/missing2.png)](https://example.org)"}
        environmentId={null}
        threadId={null}
        workspaceRoot={null}
        onSelectThread={() => undefined}
      />,
    );
    expect(linkedView.querySelectorAll("[data-image-unavailable]")).toHaveLength(2);
    expect(linkedView.querySelector("[data-selectable-markdown]")?.textContent).toBe(
      "[chart](https://example.com) and [https://example.org](https://example.org)",
    );

    await unmount?.();
    const tableAndEmphasisView = await draw(
      <GoatBotMarkdown
        text={[
          "| Name | Shot |",
          "| --- | --- |",
          "| Hero | ![hero](/Users/jun/hero.png) |",
          "",
          "**before ![alt](/Users/jun/a.png) after**",
          "",
          "**![only](/Users/jun/only.png)**",
          "",
          "> Quote start ![quote](/Users/jun/q.png) quote end",
        ].join("\n")}
        environmentId={envId}
        threadId={threadId}
        workspaceRoot="/Users/jun/repo"
        onSelectThread={() => undefined}
      />,
    );
    const renderedImages = [...tableAndEmphasisView.querySelectorAll<HTMLElement>("[data-thread-image]")];
    expect(renderedImages.map((node) => JSON.parse(node.dataset.resource ?? "null").path)).toEqual([
      "/Users/jun/hero.png",
      "/Users/jun/a.png",
      "/Users/jun/only.png",
      "/Users/jun/q.png",
    ]);
    const proseText = tableAndEmphasisView.querySelector("[data-selectable-markdown]")?.textContent ?? "";
    expect(proseText).toContain("| Hero | hero |");
    expect(proseText).toContain("**before  after**");
    expect(proseText).not.toContain("****");
    expect(proseText).toContain("> Quote start  quote end");
    expect(proseText).not.toContain("![");
  });

  it("keeps non-media document embeds and code-fenced media inside SelectableMarkdownText", async () => {
    const view = await draw(
      <GoatBotMarkdown
        text={"Read ![Spec](/Users/jun/docs/spec.pdf) first.\n\n```md\n![Code](/Users/jun/goat.png)\n```"}
        environmentId={envId}
        threadId={threadId}
        workspaceRoot="/Users/jun/repo"
        onSelectThread={() => undefined}
      />,
    );
    expect(view.querySelector("[data-thread-image]")).toBeNull();
    expect(view.querySelector("[data-image-unavailable]")).toBeNull();
    expect(mocks.selectableProps?.resolveImageSource).toBe(mocks.resolverFn);
    expect(mocks.selectableProps?.fileEmbedLabel?.("/Users/jun/docs/spec.pdf", false)).toBe("spec.pdf");
  });

  it("gives markdown and HTML <video> media replies a full-width non-folding bubble and keeps code-fenced syntax narrow", async () => {
    const notes = Array.from({ length: 14 }, (_, index) => `Line ${index + 1}.`).join("\n");
    const mediaReply = `![Generated](/Users/jun/goat.png)\n\n${notes}`;
    const htmlVideoReply = `<video src="/Users/jun/demo.mp4"></video>\n\n${notes}`;
    const fencedReply = `\`\`\`md\n![Not real](/Users/jun/goat.png)\n<video src="/Users/jun/demo.mp4"></video>\n\`\`\`\n\n${notes}`;

    expect(shouldCollapseGoatBotBubble({ text: mediaReply })).toBe(false);
    expect(shouldCollapseGoatBotBubble({ text: htmlVideoReply })).toBe(false);
    expect(shouldCollapseGoatBotBubble({ text: fencedReply })).toBe(true);

    const wide = await draw(
      <GoatBotReplyCards text={mediaReply} renderText={(text) => <span>{text}</span>} collapsible />,
    );
    expect(wide.querySelector('[data-testid="goat-bot-card-wide"]')).not.toBeNull();
    expect(wide.querySelector('[data-testid="goat-bot-collapsible-clip"]')).toBeNull();

    await unmount?.();
    const wideVideo = await draw(
      <GoatBotReplyCards text={htmlVideoReply} renderText={(text) => <span>{text}</span>} collapsible />,
    );
    expect(wideVideo.querySelector('[data-testid="goat-bot-card-wide"]')).not.toBeNull();
    expect(wideVideo.querySelector('[data-testid="goat-bot-collapsible-clip"]')).toBeNull();

    await unmount?.();
    const narrow = await draw(
      <GoatBotReplyCards text={fencedReply} renderText={(text) => <span>{text}</span>} collapsible />,
    );
    expect(narrow.querySelector('[data-testid="goat-bot-card-wide"]')).toBeNull();
    expect(narrow.querySelector('[data-testid="goat-bot-collapsible-clip"]')).not.toBeNull();
  });

  it("falls back from the native feed to RN for markdown image, markdown video, and HTML <video> replies", () => {
    const bot = (id: string, text: string): GoatBotRow => ({
      kind: "bot",
      id,
      text,
      createdAt: "2026-12-13T05:00:00.000Z",
      tone: "reply",
      proactive: false,
      replyTo: null,
      options: [],
      firstInGroup: true,
      groupPosition: "single",
    });

    expect(goatBotNativeFeedFallback([bot("b1", "![Goat](/Users/jun/goat.png)")])).toBe("markdown-media");
    expect(goatBotNativeFeedFallback([bot("b2", "![Clip](/Users/jun/demo.mp4)")])).toBe("markdown-media");
    expect(goatBotNativeFeedFallback([bot("b3", '<video src="/Users/jun/demo.mp4"></video>')])).toBe(
      "markdown-media",
    );
    expect(
      goatBotNativeFeedFallback([bot("b4", "")], new Map([["b4", "Streaming ![Goat](/Users/jun/goat.png)"]])),
    ).toBe("markdown-media");
    expect(
      goatBotNativeFeedFallback([bot("b5", '```md\n![Code](/Users/jun/goat.png)\n<video src="/a.mp4"></video>\n```')]),
    ).toBeNull();
    expect(goatBotNativeFeedFallback([bot("b6", "See [goat.png](/Users/jun/goat.png)")])).toBeNull();
  });
});
