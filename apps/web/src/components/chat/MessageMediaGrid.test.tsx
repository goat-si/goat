// @vitest-environment jsdom
import { act, createElement } from "react";
import { createRoot, type Root } from "react-dom/client";
import * as DateTime from "effect/DateTime";
import { afterEach, beforeAll, beforeEach, describe, expect, it, vi } from "vitest";
import { ExpandedImageDialog } from "../../deferredExpandedImageDialog.ts";
import { EnvironmentId, MessageId, RunId, ThreadId, TurnItemId } from "@goat2/contracts";
import type { HostClient } from "../../host/client.ts";
import { HostProvider } from "../../host/HostProvider.tsx";
import { emptyState } from "../../host/store.ts";
import { AssistantTimelineRow } from "./TimelineAssistantRows.tsx";
import { deriveMessagesTimelineRows } from "./MessagesTimeline.logic.ts";
import {
  TimelineRowCtx,
  type TimelineRowSharedState,
} from "./timelineRowContext.ts";
import type { ChatFileAttachment, ChatImageAttachment, ChatMessage } from "../../types.ts";
import { clearAssetUrlCache } from "../../assets/assetUrls.ts";
import { ComposerAttachmentStrip } from "../../composer/ComposerAttachmentStrip.tsx";
import { TimelineThreadContext, TimelineWorkspaceContext } from "../../timeline/threadContext.ts";
import { ChatMarkdownAssetImage, ChatMarkdownDirectMedia } from "./ChatMarkdownMedia.tsx";
import { markdownImageGallery, markdownImageItems } from "./markdownImageGallery.ts";
import { ViewedImagesTimelineRow } from "./TimelineWorkEntryRow.tsx";
import type { ExpandedImagePreview } from "./ExpandedImagePreview.tsx";
import { MessageMediaGrid } from "./MessageMediaGrid.tsx";

(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;

const ENV_ID = EnvironmentId.make("goat2-local");
const THREAD_ID = ThreadId.make("thr_s2_test");
const NOW_ISO = "2026-12-06T02:00:00.000Z";
const NOW_UTC = DateTime.makeUnsafe(NOW_ISO);

let cleanup: (() => void) | null = null;

function mount(node: React.ReactElement): HTMLDivElement {
  cleanup?.();
  const container = document.createElement("div");
  document.body.appendChild(container);
  const root: Root = createRoot(container);
  act(() => {
    root.render(node);
  });
  cleanup = () => {
    act(() => {
      root.unmount();
    });
    container.remove();
    cleanup = null;
  };
  return container;
}

async function flushMicrotasks() {
  await act(async () => {
    await Promise.resolve();
    await Promise.resolve();
  });
}

function makeFakeHost(command: ReturnType<typeof vi.fn>): HostClient {
  const snapshot = {
    state: emptyState(),
    connection: "open" as const,
    everConnected: true,
    disconnectCount: 0,
    fromCache: false,
    outbox: [],
    demo: null,
  };
  return {
    command,
    workspaceAssetUrl: (cwd: string, relativePath: string) =>
      (command as unknown as (arg: unknown) => unknown)({ type: "workspace_asset_url", cwd, relativePath }),
    getSnapshot: () => snapshot,
    subscribe: () => () => {},
    setDocumentHidden: () => {},
  } as unknown as HostClient;
}

function makeImage(id: string, name: string, previewUrl?: string): ChatImageAttachment {
  return {
    type: "image",
    id,
    name,
    mimeType: "image/png",
    sizeBytes: 1200,
    ...(previewUrl ? { previewUrl } : {}),
  };
}

// The expanded image viewer is its own chunk (deferredExpandedImageDialog.ts); load it so a click opens it at once.
beforeAll(() => ExpandedImageDialog.preload());

describe("S2 Web inline media, video, collages, composer tiles & assistant/generated images", () => {
  beforeEach(() => {
    vi.restoreAllMocks();
    clearAssetUrlCache();
  });

  afterEach(() => {
    cleanup?.();
    clearAssetUrlCache();
  });

  it("renders a single standalone image at natural aspect ratio and opens a rich lightbox preview with asset actions", () => {
    const onImageExpand = vi.fn();
    const host = mount(
      createElement(MessageMediaGrid, {
        environmentId: ENV_ID,
        images: [makeImage("img-1", "hero.png", "https://example.com/hero.png")],
        videos: [],
        onImageExpand,
      }),
    );

    const grid = host.querySelector('[data-message-media-grid="single"]');
    expect(grid).not.toBeNull();
    expect(grid?.hasAttribute("data-turn-media-gallery")).toBe(true);
    const img = host.querySelector<HTMLImageElement>("img");
    expect(img?.className).toContain("object-contain");

    const btn = host.querySelector<HTMLButtonElement>("button");
    expect(btn).not.toBeNull();
    act(() => btn!.click());
    expect(onImageExpand).toHaveBeenCalledTimes(1);
    const preview = onImageExpand.mock.calls[0]?.[0] as ExpandedImagePreview;
    expect(preview.index).toBe(0);
    expect(preview.images[0]?.name).toBe("hero.png");
    expect(preview.images[0]?.actionsSource?.asset?.resource).toMatchObject({
      _tag: "attachment",
      attachmentId: "img-1",
    });
  });

  it("renders a 3-image collage layout and shows error+Retry when an attachment image fails to load", async () => {
    let mintCount = 0;
    const command = vi.fn(async (body: Record<string, unknown>) => {
      if (body.type === "create_asset_url") {
        mintCount += 1;
        return {
          ok: true,
          value: {
            assetUrl: {
              relativeUrl: `/api/assets/att-${mintCount}.png`,
              expiresAt: Date.now() + 120_000,
              imageDimensions: { width: 1200, height: 800 },
            },
          },
        };
      }
      return { ok: false };
    });
    const client = makeFakeHost(command);
    const onImageExpand = vi.fn();
    const host = mount(
      createElement(
        HostProvider as React.ComponentType<Omit<React.ComponentProps<typeof HostProvider>, "children"> & { children?: React.ReactNode }>,
        { value: { client, now: () => new Date(), desktop: false, build: null } },
        createElement(
          TimelineThreadContext.Provider,
          { value: THREAD_ID },
          createElement(MessageMediaGrid, {
            environmentId: ENV_ID,
            images: [
              makeImage("img-a", "a.png"),
              makeImage("img-b", "b.png"),
              makeImage("img-c", "c.png"),
            ],
            videos: [],
            onImageExpand,
          }),
        ),
      ),
    );

    // Loading state renders sized skeletons before mint resolves
    expect(host.querySelectorAll('[data-image-state="loading"]').length).toBe(3);

    await flushMicrotasks();
    expect(host.querySelector('[data-message-media-grid="collage-3"]')).not.toBeNull();
    const firstTile = host.querySelector('[data-message-image-tile="img-a"]');
    expect(firstTile?.className).toContain("row-span-2");

    // Simulate decode error on first image -> error card + Retry restores it
    const firstImg = firstTile?.querySelector("img");
    expect(firstImg).not.toBeNull();
    act(() => {
      firstImg!.dispatchEvent(new Event("error"));
    });
    expect(host.querySelector('[data-message-image-tile="img-a"]')?.getAttribute("data-image-state")).toBe(
      "unavailable",
    );
    const retryBtn = firstTile?.querySelector<HTMLButtonElement>("button");
    expect(retryBtn?.textContent).toContain("Retry");
    act(() => retryBtn!.click());
    await flushMicrotasks();
    expect(host.querySelector('[data-message-image-tile="img-a"] img')).not.toBeNull();
  });

  it("renders composer video attachments as video thumbnail tiles (not plain text rows) and opens lightbox on click", () => {
    const host = mount(
      createElement(ComposerAttachmentStrip, {
        items: [
          {
            id: "vid-1",
            type: "file",
            name: "recording.mp4",
            mimeType: "video/mp4",
            sizeBytes: 20480,
            previewUrl: "blob:https://example.com/recording",
            status: "ready",
          },
          {
            id: "doc-1",
            type: "file",
            name: "notes.txt",
            mimeType: "text/plain",
            sizeBytes: 120,
            status: "ready",
          },
        ],
        onRemove: vi.fn(),
      }),
    );

    const videoTile = host.querySelector('[data-composer-attachment="vid-1"]');
    expect(videoTile?.getAttribute("data-attachment-type")).toBe("video");
    expect(videoTile?.querySelector("video")?.getAttribute("src")).toBe("blob:https://example.com/recording");
    // Non-video doc stays in file list
    expect(host.querySelector('[data-composer-attachment-files] [data-composer-attachment="doc-1"]')).not.toBeNull();
    expect(host.querySelector('[data-composer-attachment-files] [data-composer-attachment="vid-1"]')).toBeNull();

    // Clicking play opens ExpandedImageDialog with video player
    const playBtn = videoTile?.querySelector<HTMLButtonElement>('button[aria-label="Play recording.mp4"]');
    expect(playBtn).not.toBeNull();
    act(() => playBtn!.click());
    expect(document.querySelector("[data-expanded-image-dialog] video")).not.toBeNull();
  });

  it("renders ChatMarkdownDirectMedia retry button on error and MediaVideoPlayer with expand for markdown videos", async () => {
    const onExpand = vi.fn();
    const host = mount(
      createElement(ChatMarkdownDirectMedia, {
        environmentId: ENV_ID,
        uri: "https://example.com/diagram.png",
        kind: "image",
        alt: "Diagram",
        copyMarkdown: "![Diagram](https://example.com/diagram.png)",
        standalone: true,
        onImageExpand: onExpand,
      }),
    );

    const img = host.querySelector("img");
    expect(img).not.toBeNull();
    act(() => {
      img!.dispatchEvent(new Event("error"));
    });
    const retryBtn = [...host.querySelectorAll<HTMLButtonElement>("button")].find((btn) =>
      btn.textContent?.includes("Retry"),
    );
    expect(retryBtn).toBeDefined();
    act(() => retryBtn!.click());
    await flushMicrotasks();
    // Retry bumps loadAttempt and remounts img
    expect(host.querySelector("img")).not.toBeNull();

    cleanup?.();
    const videoHost = mount(
      createElement(ChatMarkdownDirectMedia, {
        environmentId: ENV_ID,
        uri: "https://example.com/demo.mp4",
        kind: "video",
        alt: "Demo clip",
        copyMarkdown: "![Demo clip](https://example.com/demo.mp4)",
        standalone: true,
        onImageExpand: onExpand,
      }),
    );
    const video = videoHost.querySelector<HTMLVideoElement>("video");
    expect(video).not.toBeNull();
    expect(video?.playsInline).toBe(true);
    const expandBtn = videoHost.querySelector<HTMLButtonElement>("[data-video-expand-button]");
    expect(expandBtn).not.toBeNull();
    act(() => expandBtn!.click());
    expect(onExpand).toHaveBeenCalledTimes(1);
    expect(onExpand.mock.calls[0]?.[0]).toMatchObject({
      index: 0,
      images: [{ type: "video", name: "Demo clip", src: "https://example.com/demo.mp4" }],
    });
  });

  it("applies host-supplied imageDimensions on ChatMarkdownAssetImage to prevent layout shift", async () => {
    const command = vi.fn(async (body: Record<string, unknown>) => {
      if (body.type === "workspace_asset_url") {
        return {
          ok: true,
          value: {
            assetUrl: {
              relativeUrl: "/api/assets/chart.png",
              expiresAt: Date.now() + 120_000,
              imageDimensions: { width: 1600, height: 900 },
              fileRevision: "rev-1",
            },
          },
        };
      }
      return { ok: false };
    });
    const client = makeFakeHost(command);
    const host = mount(
      createElement(
        HostProvider as React.ComponentType<Omit<React.ComponentProps<typeof HostProvider>, "children"> & { children?: React.ReactNode }>,
        { value: { client, now: () => new Date(), desktop: false, build: null } },
        createElement(
          TimelineThreadContext.Provider,
          { value: THREAD_ID },
          createElement(
            TimelineWorkspaceContext.Provider,
            { value: "/repo" },
            createElement(ChatMarkdownAssetImage, {
              environmentId: ENV_ID,
              resource: { _tag: "workspace-file", threadId: THREAD_ID, path: "docs/chart.png" },
              alt: "Chart",
              standalone: true,
            }),
          ),
        ),
      ),
    );
    expect(host.querySelector('[data-markdown-media-state="loading"]')).not.toBeNull();
    await flushMicrotasks();
    const img = host.querySelector<HTMLImageElement>("img");
    expect(img).not.toBeNull();
    expect(img?.style.aspectRatio).toBe("1600 / 900");
  });

  it("renders assistant_message attachments in AssistantTimelineRow without showing (empty response)", () => {
    const onImageExpand = vi.fn();
    const videoFile: ChatFileAttachment = {
      type: "file",
      id: "vid-assist-1",
      name: "result.mp4",
      mimeType: "video/mp4",
      sizeBytes: 4096,
      previewUrl: "blob:https://example.com/result",
    };
    const message: ChatMessage = {
      id: MessageId.make("msg-a1"),
      role: "assistant",
      text: "",
      attachments: [makeImage("img-assist-1", "output.png", "https://example.com/output.png"), videoFile],
      createdAt: NOW_ISO,
      updatedAt: NOW_ISO,
      streaming: false,
    } as unknown as ChatMessage;
    const ctx = {
      activeThreadEnvironmentId: ENV_ID,
      threadRef: { environmentId: ENV_ID, threadId: THREAD_ID },
      markdownCwd: "/repo",
      resolvedTheme: "light",
      timestampFormat: "12-hour",
      skills: [],
      onImageExpand,
      onFileOpen: vi.fn(),
      onFileDownload: vi.fn(),
    } as unknown as TimelineRowSharedState;

    const host = mount(
      createElement(
        TimelineRowCtx.Provider,
        { value: ctx },
        createElement(AssistantTimelineRow, {
          row: {
            kind: "message",
            id: "row-a1",
            createdAt: NOW_ISO,
            message,
            isLastAssistantMessage: true,
            showAssistantMeta: false,
            showAssistantCopyButton: false,
            assistantCopyStreaming: false,
          } as never,
        }),
      ),
    );

    expect(host.textContent).not.toContain("(empty response)");
    expect(host.querySelector('[data-message-image-tile="img-assist-1"] img')).not.toBeNull();
    expect(host.querySelector('[data-user-video-attachment="vid-assist-1"] video')).not.toBeNull();
  });

  it("promotes completed image_gen.imagegen tool outputs into inline viewed-images timeline rows", async () => {
    const itemId = TurnItemId.make("item-img-gen-1");
    const runId = RunId.make("run-1");
    const rows = deriveMessagesTimelineRows({
      timelineEntries: [
        {
          id: "work-img-gen-1",
          kind: "work",
          createdAt: NOW_ISO,
          entry: {
            id: "work-img-gen-1",
            createdAt: NOW_ISO,
            label: "Generate image",
            tone: "tool",
            itemType: "dynamic_tool",
            toolLifecycleStatus: "completed",
            projectedItem: {
              sourceThreadId: THREAD_ID,
              sourceItemId: itemId,
              inherited: false,
              item: {
                id: itemId,
                threadId: THREAD_ID,
                runId,
                nodeId: null,
                providerThreadId: null,
                providerTurnId: null,
                nativeItemRef: null,
                parentItemId: null,
                ordinal: 1,
                status: "completed",
                title: "Generated skyline",
                startedAt: NOW_UTC,
                completedAt: NOW_UTC,
                updatedAt: NOW_UTC,
                type: "dynamic_tool",
                toolName: "image_gen.imagegen",
                input: null,
                output: [{ type: "image", mimeType: "image/png", attachmentId: "timg_abc", sizeBytes: 1234 }],
              },
            } as never,
          },
        },
      ],
      expandedRunIds: new Set(),
      expandedWorkGroupIds: new Set(),
      expandedAttemptIds: new Set(),
      isWorking: false,
      activeTurnStartedAt: null,
      turnDiffSummaries: [],
      supportsConversationRollback: false,
      toolCallVisibility: "showAll",
    });

    const viewedRow = rows.find((row) => row.kind === "viewed-images");
    expect(viewedRow).toBeDefined();
    expect(viewedRow?.kind === "viewed-images" ? viewedRow.toolImages : []).toEqual([
      {
        threadId: THREAD_ID,
        itemId,
        index: 0,
        label: "Generated skyline",
        mediaGen: {
          aspectRatio: undefined,
          attachmentId: undefined,
          blobPath: undefined,
          durationMs: undefined,
          errorMessage: undefined,
          hasAudio: undefined,
          height: undefined,
          jobId: undefined,
          keyframeCount: 0,
          kind: "image",
          mimeType: "image/png",
          model: undefined,
          operation: "generate_image",
          prompt: undefined,
          provider: undefined,
          referenceCount: 0,
          resolution: undefined,
          revisedPrompt: undefined,
          savedPath: undefined,
          sha256: undefined,
          status: "completed",
          transparentBackground: undefined,
          width: undefined,
        },
      },
    ]);

    const onImageExpand = vi.fn();
    const fakeClient = makeFakeHost(
      vi.fn(async (body: Record<string, unknown>) => {
        if (body.type === "get_turn_item") {
          return {
            ok: true,
            value: {
              turnItem: {
                id: itemId,
                threadId: THREAD_ID,
                runId,
                providerThreadId: null,
                providerTurnId: null,
                nativeItemRef: null,
                parentItemId: null,
                ordinal: 0,
                status: "completed",
                title: "Generated skyline",
                startedAt: NOW_ISO,
                completedAt: NOW_ISO,
                updatedAt: NOW_ISO,
                type: "dynamic_tool",
                toolName: "image_gen.imagegen",
                input: null,
                output: [{ type: "image", mimeType: "image/png", attachmentId: "timg_abc", sizeBytes: 1234 }],
              },
            } as never,
          };
        }
        return {
          ok: true,
          value: { assetUrl: { relativeUrl: "/api/assets/timg-generated", expiresAt: Date.now() + 120_000 } },
        };
      }),
    );
    const host = mount(
      createElement(
        HostProvider as React.ComponentType<Omit<React.ComponentProps<typeof HostProvider>, "children"> & { children?: React.ReactNode }>,
        { value: { client: fakeClient, now: () => new Date(), desktop: false, build: null } },
        createElement(
          TimelineThreadContext.Provider,
          { value: THREAD_ID },
          createElement(
            TimelineRowCtx.Provider,
            {
              value: {
                activeThreadEnvironmentId: ENV_ID,
                threadRef: { environmentId: ENV_ID, threadId: THREAD_ID },
                workspaceRoot: "/repo",
                onImageExpand,
              } as unknown as TimelineRowSharedState,
            },
            createElement(ViewedImagesTimelineRow, {
              row: viewedRow as Extract<typeof viewedRow, { kind: "viewed-images" }>,
            }),
          ),
        ),
      ),
    );
    await vi.waitFor(() => {
      const img = host.querySelector<HTMLImageElement>('img[alt="Generated skyline"]');
      expect(img).not.toBeNull();
      expect(img?.closest("[data-image-gallery]")).not.toBeNull();
    });
  });

  it("collects sibling tool output images into a lightbox gallery even without a data-image-gallery wrapper", () => {
    const parent = document.createElement("div");
    parent.className = "mt-1.5 space-y-1.5";
    const items = [
      { id: "first", name: "First shot", src: "https://example.com/1.png", type: "image" as const },
      { id: "second", name: "Second shot", src: "https://example.com/2.png", type: "image" as const },
    ];
    const imgs: HTMLImageElement[] = [];
    for (const item of items) {
      const btn = document.createElement("button");
      btn.setAttribute("data-markdown-image-expand", "");
      const img = document.createElement("img");
      img.src = item.src;
      markdownImageItems.set(img, item as unknown as Parameters<typeof markdownImageGallery>[1]);
      btn.appendChild(img);
      parent.appendChild(btn);
      imgs.push(img);
    }
    const gallery = markdownImageGallery(imgs[1]!, items[1]! as unknown as Parameters<typeof markdownImageGallery>[1]);
    expect(gallery.index).toBe(1);
    expect(gallery.images.map((item) => (item as unknown as { id: string }).id)).toEqual(["first", "second"]);
  });
});
