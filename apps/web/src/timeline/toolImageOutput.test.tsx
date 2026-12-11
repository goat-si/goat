// @vitest-environment jsdom
import { act, createElement } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

vi.mock("@legendapp/list/react", () => ({
  LegendList: (props: {
    readonly data: ReadonlyArray<unknown>;
    readonly renderItem: (info: { readonly item: unknown; readonly index: number }) => unknown;
    readonly keyExtractor?: (item: unknown, index: number) => string;
    readonly ListFooterComponent?: unknown;
  }) => {
    const { createElement: h, Fragment } = require("react");
    return h(
      "div",
      { "data-mock-legend-list": "" },
      props.data.map((item, index) =>
        h(
          Fragment,
          { key: props.keyExtractor ? props.keyExtractor(item, index) : String(index) },
          props.renderItem({ item, index }),
        ),
      ),
      typeof props.ListFooterComponent === "function"
        ? h(props.ListFooterComponent)
        : props.ListFooterComponent ?? null,
    );
  },
}));

import type { ThreadCard, TurnItem } from "@goat2/contracts-rs";
import { HostClient } from "../host/client.ts";
import { demoWorld } from "../host/demoWorld.ts";
import { FakeHost, item as makeItem, line as makeLine } from "../host/fakeHost.ts";
import { HostProvider } from "../host/HostProvider.tsx";
import { memoryStorage } from "../host/outbox.ts";
import { clearAssetUrlCache } from "../assets/assetUrls.ts";
import { OUTPUT_NOT_KEPT } from "../components/chat/OutputLoadError.tsx";
import { V1I18n } from "../i18n.tsx";
import { V1ThreadTimeline } from "./V1ThreadTimeline.tsx";

(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;
if (typeof globalThis.ResizeObserver === "undefined") {
  globalThis.ResizeObserver = class ResizeObserver {
    observe() {}
    unobserve() {}
    disconnect() {}
  };
}
if (typeof window.matchMedia !== "function") {
  window.matchMedia = () =>
    ({
      matches: false,
      media: "",
      onchange: null,
      addListener() {},
      removeListener() {},
      addEventListener() {},
      removeEventListener() {},
      dispatchEvent: () => false,
    }) as MediaQueryList;
}

const AT = "2026-12-03T08:48:16.516Z";
const PNG_1X1_B64 = "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mNkYAAAAAYAAjCB0C8AAAAASUVORK5CYII=";

function makeCard(id: string): ThreadCard {
  const base = Object.values(demoWorld().threads)[0]!.card;
  return {
    ...base,
    id,
    title: "tool image output",
    status: "idle",
    appliedSeq: 3,
    updatedAt: AT,
    createdAt: AT,
    cwd: "/Users/jun/Developer/goat2",
  } as unknown as ThreadCard;
}

function makeViewImageItem(threadId: string, output: unknown | null): TurnItem {
  return makeItem(threadId, "r-1", "exec-view-image-1", AT, {
    type: "dynamic_tool",
    toolName: "view_image",
    input: null,
    toolSummary: "/Users/jun/.cache/goat2/scratch/agents_panel_unify/after-list.png",
    ...(output === null ? { outputOmitted: true } : { output }),
  });
}

describe("tool image output in timeline", () => {
  let container: HTMLDivElement;
  let root: Root;

  beforeEach(() => {
    clearAssetUrlCache();
    container = document.createElement("div");
    document.body.appendChild(container);
    root = createRoot(container);
  });

  afterEach(async () => {
    await act(async () => {
      root.unmount();
    });
    container.remove();
    clearAssetUrlCache();
  });

  it("renders the persisted image when expanding a view_image row instead of 'This run's output wasn't kept.'", async () => {
    const world = demoWorld();
    const threadId = "thr_tool_image_ui";
    const card = makeCard(threadId);
    const lines = [
      makeLine(1, AT, { type: "run.started", runId: "r-1", inputIds: [], generation: 1, engineRef: null }),
      makeLine(2, AT, { type: "item.completed", runId: "r-1", engineLocator: null, item: makeViewImageItem(threadId, null) }),
      makeLine(3, AT, { type: "run.finished", runId: "r-1", outcome: "completed" }),
    ];
    world.threads[threadId] = {
      card,
      lines,
      details: {
        "exec-view-image-1": makeViewImageItem(threadId, [
          { type: "image", mimeType: "image/png", attachmentId: "timg_afterlist", sizeBytes: 68 },
        ]),
      },
      assets: {
        timg_afterlist: { mime: "image/png", body: PNG_1X1_B64 },
      },
    };
    const fake = new FakeHost(world, { connect: "open" });
    const client = new HostClient(fake, { outbox: memoryStorage(), cache: null, demo: null });
    await vi.waitFor(() => expect(client.getSnapshot().connection).toBe("open"));
    const stop = client.watchThread(threadId);
    await vi.waitFor(() => expect(client.getSnapshot().state.threads[threadId]?.caughtUp).toBe(true));

    await act(async () => {
      root.render(
        createElement(HostProvider, {
          value: { client, now: () => new Date(), desktop: false, build: null },
          children: createElement(V1I18n, {
            children: createElement(V1ThreadTimeline, {
              threadId,
              lines,
              streaming: {},
              onOpenThread: vi.fn(),
            }),
          }),
        } as Parameters<typeof HostProvider>[0]),
      );
    });

    await act(async () => {
      for (const button of container.querySelectorAll<HTMLButtonElement>('button[aria-expanded="false"]')) {
        button.click();
      }
    });

    const row = await vi.waitFor(() => {
      const el = container.querySelector<HTMLElement>('[data-v2-item-type="dynamic_tool"]');
      expect(el).toBeTruthy();
      return el!;
    });
    await act(async () => {
      row.click();
    });

    await vi.waitFor(() => {
      expect(fake.received).toContainEqual(
        expect.objectContaining({
          type: "create_asset_url",
          threadId,
          attachmentId: "timg_afterlist",
        }),
      );
      const img = container.querySelector<HTMLImageElement>("img");
      expect(img).toBeTruthy();
      expect(img?.getAttribute("src")).toContain("data:image/png");
    });
    expect(container.textContent).not.toContain(OUTPUT_NOT_KEPT);
    stop();
  });
  it("renders an Antigravity offloaded screenshot in its tool row beside the result text", async () => {
    const world = demoWorld();
    const threadId = "thr_agy_tool_image_ui";
    const card = makeCard(threadId);
    const offloaded =
      "[Resource offloaded to file:///Users/jun/.goat2/providers/antigravity/abc/antigravity-acp/brain/6bd56ad6-8454-440f-8cd8-e7a90e0bc654/.system_generated/steps/3/media_0.png]";
    const agyItem = (output: unknown | null): TurnItem =>
      ({
        ...makeItem(threadId, "r-1", "agy-shot-1", AT, {
          type: "dynamic_tool",
          toolName: "Running capture_browser_screenshot",
          input: { PageId: "p1" },
          ...(output === null ? { outputOmitted: true } : { output }),
        }),
        title: "Running capture_browser_screenshot",
        providerThreadId: "6bd56ad6-8454-440f-8cd8-e7a90e0bc654",
        nativeItemRef: { driver: "antigravity", nativeId: "shot", strength: "weak" },
      }) as TurnItem;
    const lines = [
      makeLine(1, AT, { type: "run.started", runId: "r-1", inputIds: [], generation: 1, engineRef: null }),
      makeLine(2, AT, { type: "item.completed", runId: "r-1", engineLocator: null, item: agyItem(null) }),
      makeLine(3, AT, { type: "run.finished", runId: "r-1", outcome: "completed" }),
    ];
    world.threads[threadId] = {
      card,
      lines,
      details: {
        "agy-shot-1": agyItem([
          { type: "text", text: offloaded },
          { type: "image", mimeType: "image/png", attachmentId: "timg_agyshot", sizeBytes: 68 },
        ]),
      },
      assets: {
        timg_agyshot: { mime: "image/png", body: `data:image/png;base64,${PNG_1X1_B64}` },
      },
    };
    const fake = new FakeHost(world, { connect: "open" });
    const client = new HostClient(fake, { outbox: memoryStorage(), cache: null, demo: null });
    await vi.waitFor(() => expect(client.getSnapshot().connection).toBe("open"));
    const stop = client.watchThread(threadId);
    await vi.waitFor(() => expect(client.getSnapshot().state.threads[threadId]?.caughtUp).toBe(true));

    await act(async () => {
      root.render(
        createElement(HostProvider, {
          value: { client, now: () => new Date(), desktop: false, build: null },
          children: createElement(V1I18n, {
            children: createElement(V1ThreadTimeline, {
              threadId,
              lines,
              streaming: {},
              onOpenThread: vi.fn(),
            }),
          }),
        } as Parameters<typeof HostProvider>[0]),
      );
    });

    await act(async () => {
      for (const button of container.querySelectorAll<HTMLButtonElement>('button[aria-expanded="false"]')) {
        button.click();
      }
    });
    const row = await vi.waitFor(() => {
      const el = container.querySelector<HTMLElement>('[data-v2-item-type="dynamic_tool"]');
      expect(el).toBeTruthy();
      return el!;
    });
    await act(async () => {
      row.click();
    });

    await vi.waitFor(() => {
      expect(fake.received).toContainEqual(
        expect.objectContaining({ type: "create_asset_url", threadId, attachmentId: "timg_agyshot" }),
      );
      const img = row.querySelector<HTMLImageElement>("img") ?? container.querySelector<HTMLImageElement>("img");
      expect(img?.getAttribute("src")).toContain(`data:image/png;base64,${PNG_1X1_B64}`);
      expect(container.textContent).toContain("media_0.png");
    });
    expect(container.textContent).not.toContain(OUTPUT_NOT_KEPT);
    stop();
  });

  // Lane ENG-MEDIA: the output shapes the other engines now give a tool row, as the host stores them
  // (image blocks with an attachment id). Each row shows its image beside the text it kept.
  const engineRows: ReadonlyArray<{
    readonly engine: string;
    readonly toolName: string;
    readonly input: unknown;
    readonly output: (image: Record<string, unknown>) => unknown;
    readonly text: string;
  }> = [
    {
      // Claude Code Read of an image: the structured result without its bytes, the image beside it.
      engine: "claude",
      toolName: "Read",
      input: { file_path: "/Users/jun/Developer/goat2/docs/shots/sidebar.png" },
      output: (image) => ({
        content: [image],
        structuredContent: { type: "image", file: { type: "image/png", originalSize: 68, dimensions: { originalWidth: 1 } } },
      }),
      text: "originalSize",
    },
    {
      // Copilot (ACP) read of a workspace image: its text answer, then the image read from the workspace.
      engine: "acpRegistry",
      toolName: "Viewing .../shots/blue.png",
      input: { path: "/Users/jun/Developer/goat2/shots/blue.png" },
      output: (image) => [{ type: "text", text: "Viewed image file successfully." }, image],
      text: "Viewed image file successfully.",
    },
    {
      // OpenCode 1 read of an image: "Image read successfully" and its attached data URL.
      engine: "opencode",
      toolName: "read",
      input: null,
      output: (image) => [{ type: "text", text: "Image read successfully" }, image],
      text: "Image read successfully",
    },
    {
      // Cursor generateImage: the saved path and the generated image.
      engine: "cursor",
      toolName: "generateImage",
      input: { description: "a blue square", filePath: "art/blue.png" },
      output: (image) => [{ type: "text", text: "art/blue.png" }, image],
      text: "art/blue.png",
    },
  ];
  for (const row of engineRows) {
    it(`renders a ${row.engine} ${row.toolName} tool image in its row beside the result text`, async () => {
      const world = demoWorld();
      const threadId = `thr_${row.engine}_tool_image_ui`;
      const card = makeCard(threadId);
      const attachmentId = `timg_${row.engine}`;
      const image = { type: "image", mimeType: "image/png", attachmentId, sizeBytes: 68 };
      const engineItem = (output: unknown | null): TurnItem =>
        ({
          ...makeItem(threadId, "r-1", "engine-image-1", AT, {
            type: "dynamic_tool",
            toolName: row.toolName,
            input: row.input as never,
            ...(output === null ? { outputOmitted: true } : { output }),
          }),
          title: row.toolName,
          nativeItemRef: { driver: row.engine, nativeId: "tool-1", strength: "strong" },
        }) as TurnItem;
      const lines = [
        makeLine(1, AT, { type: "run.started", runId: "r-1", inputIds: [], generation: 1, engineRef: null }),
        makeLine(2, AT, { type: "item.completed", runId: "r-1", engineLocator: null, item: engineItem(null) }),
        makeLine(3, AT, { type: "run.finished", runId: "r-1", outcome: "completed" }),
      ];
      world.threads[threadId] = {
        card,
        lines,
        details: { "engine-image-1": engineItem(row.output(image)) },
        assets: { [attachmentId]: { mime: "image/png", body: `data:image/png;base64,${PNG_1X1_B64}` } },
      };
      const fake = new FakeHost(world, { connect: "open" });
      const client = new HostClient(fake, { outbox: memoryStorage(), cache: null, demo: null });
      await vi.waitFor(() => expect(client.getSnapshot().connection).toBe("open"));
      const stop = client.watchThread(threadId);
      await vi.waitFor(() => expect(client.getSnapshot().state.threads[threadId]?.caughtUp).toBe(true));

      await act(async () => {
        root.render(
          createElement(HostProvider, {
            value: { client, now: () => new Date(), desktop: false, build: null },
            children: createElement(V1I18n, {
              children: createElement(V1ThreadTimeline, { threadId, lines, streaming: {}, onOpenThread: vi.fn() }),
            }),
          } as Parameters<typeof HostProvider>[0]),
        );
      });
      await act(async () => {
        for (const button of container.querySelectorAll<HTMLButtonElement>('button[aria-expanded="false"]')) {
          button.click();
        }
      });
      const rowEl = await vi.waitFor(() => {
        const el = container.querySelector<HTMLElement>('[data-v2-item-type="dynamic_tool"]');
        expect(el).toBeTruthy();
        return el!;
      });
      await act(async () => {
        rowEl.click();
      });
      await vi.waitFor(() => {
        expect(fake.received).toContainEqual(
          expect.objectContaining({ type: "create_asset_url", threadId, attachmentId }),
        );
        const img = container.querySelector<HTMLImageElement>("img");
        expect(img?.getAttribute("src")).toContain(`data:image/png;base64,${PNG_1X1_B64}`);
        expect(container.textContent).toContain(row.text);
      });
      expect(container.textContent).not.toContain(OUTPUT_NOT_KEPT);
      stop();
    });
  }
});
