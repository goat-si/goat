// @vitest-environment jsdom
import { act, createElement } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, beforeAll, describe, expect, it, vi } from "vitest";
import { ExpandedImageDialog } from "../components/chat/deferredExpandedImageDialog.ts";
// P3-S thumbnails + MCP-5 UX-STATE-01: each completed screen cell's images land on the goat_screen_run row
// that ran it (v1 ComputerUseCallApps present + screenRow @916b5ccc1b2), never on another row, never for a
// failed cell; and ScreenCellThumbnails renders geometry-matched skeletons, inline error/retry tiles, and
// an accessible lightbox preview dialog with keyboard navigation.
import type { ScreenCellImageRef } from "@goat2/contracts-rs";
import { line, item } from "../host/fakeHost.ts";
import type { LogLine } from "../host/wire.ts";
import { extractComputerUseHistory } from "../components/chat/ComputerUseHistorySection.tsx";

const mockUrls: { current: ReadonlyArray<string | null | undefined> } = { current: [] };

vi.mock("../assets/assetUrls.ts", async (importOriginal) => {
  const actual = await importOriginal<typeof import("../assets/assetUrls.ts")>();
  return {
    ...actual,
    useAssetUrls: () => mockUrls.current,
  };
});

import {
  ScreenCellImagesContext,
  ScreenCellThumbnails,
  screenCellImagesByToolItem,
  screenCellAssociations,
  latestCompletedItems,
  latestComputerUseItems,
} from "./screenCellThumbnails.tsx";

(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;

const cleanups: Array<() => void> = [];

afterEach(() => {
  for (const cleanup of cleanups.splice(0)) cleanup();
  document.body.innerHTML = "";
  mockUrls.current = [];
  vi.restoreAllMocks();
});

const at = (s: number) => new Date(Date.parse("2026-12-01T01:00:00.000Z") + s * 1000).toISOString();
const done = (seq: number, runId: string, body: Record<string, unknown> & { type: string }, start: number, end: number): Extract<LogLine, { type: "item.completed" }> => {
  const base = item("t", runId, body.type + seq, at(end), body as never) as Record<string, unknown>;
  return line(seq, at(end), { type: "item.completed", runId, engineLocator: null, item: { ...base, startedAt: at(start), completedAt: at(end), updatedAt: at(end) } as never }) as Extract<LogLine, { type: "item.completed" }>;
};
const image = (id: string): ScreenCellImageRef => ({ attachmentId: id, mimeType: "image/png", width: 320, height: 240, byteLen: 10 });
const call = (seq: number, runId: string, start: number, end: number, toolName = "goat_screen_run") =>
  done(seq, runId, { type: "dynamic_tool", toolName, server: null, arguments: null, output: null, success: true }, start, end);
const cell = (seq: number, runId: string, start: number, end: number, images: unknown[], cellStatus = "completed") =>
  done(seq, runId, { type: "screen_cell", cellStatus, action: "observe", durationMs: 5, images }, start, end);

function mountThumbnails(itemId: string, images: ReadonlyArray<ScreenCellImageRef>, cellStatus = "completed") {
  const container = document.createElement("div");
  document.body.appendChild(container);
  const root = createRoot(container);
  const map = new Map([[itemId, { images, cellStatus }]]);
  act(() => {
    root.render(
      createElement(
        ScreenCellImagesContext.Provider,
        { value: map },
        createElement(ScreenCellThumbnails, { itemId }),
      ),
    );
  });
  cleanups.push(() => {
    act(() => root.unmount());
    container.remove();
  });
  return { container };
}

describe("screenCellImagesByToolItem", () => {
  it("puts each completed cell's images on the screen-run call that contains it", () => {
    const lines = [
      cell(2, "r1", 11, 12, [image("c1.0"), image("c1.1")]),
      call(3, "r1", 10, 13, "mcp__goat__goat_screen_run"),
      cell(5, "r1", 21, 22, [image("c2.0")]),
      call(6, "r1", 20, 23),
      call(7, "r1", 30, 33, "goat_html_render"),
      cell(8, "r1", 31, 32, [image("x.0")]),
    ];
    const map = screenCellImagesByToolItem(lines);
    expect([...map.keys()]).toEqual(["dynamic_tool3", "dynamic_tool6"]);
    expect(map.get("dynamic_tool3")?.images.map((i) => i.attachmentId)).toEqual(["c1.0", "c1.1"]);
    expect(map.get("dynamic_tool6")?.images.map((i) => i.attachmentId)).toEqual(["c2.0"]);
  });

  it("shows a failed cell but not another run or a call that does not contain the cell", () => {
    const lines = [
      cell(2, "r1", 11, 12, [image("f.0")], "failed"),
      call(3, "r1", 10, 13),
      cell(4, "r2", 21, 22, [image("o.0")]),
      call(5, "r1", 20, 23),
      cell(6, "r1", 41, 42, [image("late.0")]),
      call(7, "r1", 30, 33),
    ];
    expect([...screenCellImagesByToolItem(lines).keys()]).toEqual(["dynamic_tool3"]);
  });

  it("keeps at most four images", () => {
    const lines = [cell(2, "r1", 11, 12, ["a", "b", "c", "d", "e"].map(image)), call(3, "r1", 10, 13)];
    expect(screenCellImagesByToolItem(lines).get("dynamic_tool3")?.images).toHaveLength(4);
  });
});

describe("one-to-one association regressions", () => {
  it("matches inline result and error cell IDs without trusting a nested value", () => {
    const c = cell(2, "r1", 11, 12, [image("one")]);
    const tool = call(3, "r1", 30, 33);
    const inline = { ...tool, item: { ...tool.item, output: { structuredContent: { status: "ok", value: { cellId: "screen_cell2", value: { cellId: "wrong" } } } } } } as LogLine;
    expect(screenCellImagesByToolItem([c, inline]).get("dynamic_tool3")?.images[0]?.attachmentId).toBe("one");
    const error = { ...tool, item: { ...tool.item, output: { structuredContent: { status: "error", error: { cellId: "screen_cell2" } } } } } as LogLine;
    expect(screenCellImagesByToolItem([c, error]).size).toBe(1);
    const nestedOnly = { ...tool, item: { ...tool.item, output: { structuredContent: { status: "ok", value: { value: { cellId: "screen_cell2" } } } } } } as LogLine;
    expect(screenCellImagesByToolItem([c, nestedOnly]).size).toBe(0);
  });
  it("uses omitted output fallback including Claude null start, and rejects ambiguity", () => {
    const c = cell(2, "r1", 11, 12, [image("one")]);
    const tool = call(3, "r1", 10, 13);
    const omitted = { ...tool, item: { ...tool.item, startedAt: null, outputOmitted: true } } as LogLine;
    expect(screenCellImagesByToolItem([c, omitted]).size).toBe(1);
    expect(screenCellImagesByToolItem([c, cell(4, "r1", 11, 12, [image("two")]), tool]).size).toBe(0);
    expect(screenCellImagesByToolItem([c, tool, call(5, "r1", 10, 13)]).size).toBe(0);
    const noEnd = { ...c, item: { ...c.item, completedAt: null } } as LogLine;
    expect(screenCellImagesByToolItem([noEnd, tool]).size).toBe(0);
    const noRun = (line: Extract<LogLine, { type: "item.completed" }>) => ({ ...line, runId: null, item: { ...line.item, runId: null } }) as unknown as LogLine;
    expect(screenCellImagesByToolItem([noRun(c), noRun(tool)]).size).toBe(0);
  });
  it("matches sequential Claude calls with null starts to their own cells", () => {
    const c1 = cell(2, "r1", 11, 12, [image("one")]);
    const first = { ...call(3, "r1", 10, 13), item: { ...call(3, "r1", 10, 13).item, startedAt: null, outputOmitted: true } } as LogLine;
    const c2 = cell(4, "r1", 21, 22, [image("two")]);
    const second = { ...call(5, "r1", 20, 23), item: { ...call(5, "r1", 20, 23).item, startedAt: null, outputOmitted: true } } as LogLine;
    const map = screenCellImagesByToolItem([c1, first, c2, second]);
    expect([...map.keys()]).toEqual(["dynamic_tool3", "dynamic_tool5"]);
    expect(map.get("dynamic_tool3")?.images[0]?.attachmentId).toBe("one");
    expect(map.get("dynamic_tool5")?.images[0]?.attachmentId).toBe("two");
  });
  it.each(["completed", "failed", "deadline", "stopped", "resource_exhausted"])("carries %s status", (status) => {
    expect(screenCellImagesByToolItem([cell(2, "r1", 11, 12, [image("one")], status), call(3, "r1", 10, 13)]).get("dynamic_tool3")?.cellStatus).toBe(status);
  });
  it("uses the latest occurrence of each item identity", () => {
    const first = cell(2, "r1", 11, 12, [image("old")]);
    const latest = { ...first, seq: 4, item: { ...first.item, images: [image("new")] } } as LogLine;
    expect(screenCellImagesByToolItem([first, call(3, "r1", 10, 13), latest]).get("dynamic_tool3")?.images[0]?.attachmentId).toBe("new");
  });
});

// The expanded image viewer is its own chunk (deferredExpandedImageDialog.ts); load it so a click opens it at once.
beforeAll(() => ExpandedImageDialog.preload());

describe("ScreenCellThumbnails UI states", () => {
  it.each(["failed", "deadline", "stopped", "resource_exhausted"])("labels %s thumbnails accessibly", (status) => {
    mockUrls.current = ["https://example.com/screen.png"];
    const { container } = mountThumbnails("tool", [image("img")], status);
    const region = container.querySelector("[data-screen-cell-thumbnails]");
    expect(region?.getAttribute("data-cell-status")).toBe(status);
    expect(region?.querySelector('[role="status"]')?.textContent).toBe(status === "stopped" ? "Stopped" : "Failed");
    expect(region?.querySelector('[data-screen-cell-thumb]')).not.toBeNull();
  });
  it("renders geometry-matched skeletons while asset URLs are resolving", () => {
    mockUrls.current = [undefined, null];
    const { container } = mountThumbnails("tool-1", [image("img-1"), image("img-2")]);

    const skeletons = container.querySelectorAll('[role="status"][aria-label="Loading screenshot"]');
    expect(skeletons).toHaveLength(2);
    expect((skeletons[0] as HTMLElement).style.aspectRatio).toBe("320 / 240");
  });

  it("shows inline error tile with Retry when an image fails to load and recovers on Retry", () => {
    mockUrls.current = ["https://example.com/screen-1.png"];
    const { container } = mountThumbnails("tool-2", [image("img-err")]);

    const img = container.querySelector("img") as HTMLImageElement;
    expect(img).not.toBeNull();

    act(() => {
      img.dispatchEvent(new Event("error"));
    });

    const alert = container.querySelector('[role="alert"]');
    expect(alert?.textContent).toContain("Screenshot unavailable");
    const retryBtn = alert?.querySelector("button") as HTMLButtonElement;
    expect(retryBtn.type).toBe("button");
    expect(retryBtn.textContent).toContain("Retry");

    act(() => {
      retryBtn.click();
    });

    expect(container.querySelector('[role="alert"]')).toBeNull();
    expect(container.querySelector("img")).not.toBeNull();
  });

  it("opens an accessible lightbox with counter, Previous/Next navigation, Close, and Escape support", () => {
    mockUrls.current = ["https://example.com/screen-1.png", "https://example.com/screen-2.png"];
    const { container } = mountThumbnails("tool-3", [image("img-a"), image("img-b")]);

    const thumbs = container.querySelectorAll<HTMLButtonElement>("[data-screen-cell-thumb]");
    expect(thumbs).toHaveLength(2);

    act(() => {
      thumbs[0]?.click();
    });

    const dialog = document.querySelector('[role="dialog"][aria-modal="true"]');
    expect(dialog).not.toBeNull();
    expect(dialog?.querySelector("[data-screen-cell-counter]")?.textContent?.trim()).toBe("1 / 2");

    const nextBtn = dialog?.querySelector<HTMLButtonElement>('button[aria-label="Next screenshot"]');
    const prevBtn = dialog?.querySelector<HTMLButtonElement>('button[aria-label="Previous screenshot"]');
    expect(nextBtn).not.toBeNull();
    expect(prevBtn).not.toBeNull();

    act(() => {
      nextBtn?.click();
    });
    expect(document.querySelector("[data-screen-cell-counter]")?.textContent?.trim()).toBe("2 / 2");

    act(() => {
      prevBtn?.click();
    });
    expect(document.querySelector("[data-screen-cell-counter]")?.textContent?.trim()).toBe("1 / 2");

    act(() => {
      window.dispatchEvent(new KeyboardEvent("keydown", { key: "Escape", bubbles: true }));
    });
    expect(document.querySelector('[role="dialog"]')).toBeNull();

    // Reopen and close with the explicit Close button
    act(() => {
      thumbs[1]?.click();
    });
    expect(document.querySelector("[data-screen-cell-counter]")?.textContent?.trim()).toBe("2 / 2");
    act(() => {
      document.querySelector<HTMLButtonElement>('button[aria-label="Close preview"]')?.click();
    });
    expect(document.querySelector('[role="dialog"]')).toBeNull();
  });
});


describe("computer-use history selection", () => {
  it("matches the full generic collapse through replacements, pages and arbitrary snapshots", () => {
    let seed = 14731;
    const next = () => { seed = (Math.imul(seed, 1664525) + 1013904223) >>> 0; return seed; };
    let lines: LogLine[] = [];
    const known = ["screen_cell", "dynamic_tool", "assistant_message", "command_execution"] as const;
    for (let step = 0; step < 250; step++) {
      const type = known[next() % known.length]!;
      const seq = next() % 12;
      const run = `r${next() % 3}`;
      const original = type === "screen_cell" ? cell(seq, run, 2, 3, [image(`frame${step}`)]) :
        type === "dynamic_tool" ? call(seq, run, 1, 4, next() % 2 ? "goat_screen_run" : "other_tool") :
        done(seq, run, { type, text: "noise" }, 1, 4);
      // Reuse ids across types and runs, including later corrections and later frames.
      const entry = { ...original, item: { ...(original as Extract<LogLine, { type: "item.completed" }>).item, id: `id${seq}` } } as LogLine;
      if (step % 31 === 0) lines = [entry, ...lines];
      else if (step % 37 === 0) lines = [entry];
      else if (step % 41 === 0) lines = [...lines.slice(0, Math.floor(lines.length / 2)), entry];
      else lines = [...lines, entry];
      const full = latestCompletedItems(lines);
      const relevant = full.filter((line) => line.item.type === "screen_cell" || line.item.type === "dynamic_tool");
      expect(latestComputerUseItems(lines)).toEqual(relevant);
      expect(extractComputerUseHistory(lines)).toEqual(extractComputerUseHistory(relevant));
      expect([...screenCellAssociations(lines)]).toEqual([...screenCellAssociations(relevant)]);
      expect([...screenCellImagesByToolItem(lines)]).toEqual([...screenCellImagesByToolItem(relevant)]);
      expect(Object.isFrozen(latestComputerUseItems(lines))).toBe(true);
    }
  });

  it("removes a screen call when a later completion changes its tool name", () => {
    const screen = call(1, "r", 1, 4);
    const correction = call(1, "r", 1, 4, "unrelated_tool");
    const lines = [screen, cell(2, "r", 2, 3, [image("one")]), correction];
    expect(screenCellImagesByToolItem(lines).size).toBe(0);
    expect(extractComputerUseHistory(lines).map((entry) => entry.id)).toEqual(["screen_cell2"]);
  });
});
