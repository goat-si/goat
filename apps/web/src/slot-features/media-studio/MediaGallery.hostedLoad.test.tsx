// @vitest-environment jsdom
// Lane G (PR4) traffic measurement: a 60-item Media Studio page (45 images, 15 videos, one video over the 64 MiB
// hosted limit) rendered over a counting hosted (Pen) fetch. It counts requests and the body bytes actually read at
// first paint, after a relist that re-mints every capability link, and after scrolling the whole page into view.
// The harness uses only MediaGallery's props and the public hosted-source functions, so the same file ran on goat2
// 0d6a765007 for the baseline recorded in docs/design/devlog/2026-12-23-media-gallery-loading.md:
//   baseline: first paint 60 requests / 90,292,224 bytes (45 thumbnails and 14 whole videos; the 80 MiB one returns
//   nothing); relist +60 / +90,292,224; whole page 120 / 180,584,448 in total.
//   now: first paint 9 / 442,368; relist 0 / 0; whole page 45 / 2,211,840.
import { act, createElement } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { MediaLibraryItem } from "@goat2/client";
import { clearHostedAssetBlobs, notifyHostedHttpReady, setHostedHttpSource } from "../../hosted/hostedHttp.ts";
import { MediaGallery, type MediaGalleryActions } from "./MediaGallery.tsx";

(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;

const KIB = 1024;
const MIB = 1024 * KIB;
const THUMB_BYTES = 48 * KIB;
const IMAGE_BYTES = 1.5 * MIB;
const VIDEO_BYTES = 6 * MIB;
const HUGE_VIDEO_BYTES = 80 * MIB;
const VISIBLE_AT_FIRST_PAINT = 12;

function pageItems(round: number): MediaLibraryItem[] {
  return Array.from({ length: 60 }, (_, i) => {
    const id = "ml_" + String(i).padStart(4, "0");
    const video = i % 4 === 3;
    const huge = i === 59;
    return {
      id, kind: video ? "video" : "image", operation: video ? "generate_video" : "generate_image", origin: "studio",
      provider: "openai", model: "img-1", prompt: "prompt " + id, aspectRatio: video ? "16:9" : "1:1",
      width: video ? 1280 : 1024, height: video ? 720 : 1024, ...(video ? { durationMs: 6000 } : {}),
      mimeType: video ? "video/mp4" : "image/png", sizeBytes: huge ? HUGE_VIDEO_BYTES : video ? VIDEO_BYTES : IMAGE_BYTES,
      sha256: "sha-" + id, createdAtMs: 1_700_000_000_000 - i, saved: false, inputPath: "/data/" + id,
      fileName: id + (video ? ".mp4" : ".png"),
      // Every listing mints new capability tokens (crates/goat2-host-media-gen/src/file_tokens.rs).
      url: "/api/media-gen/file/full-" + id + "-r" + round,
      ...(video ? {} : { thumbUrl: "/api/media-gen/file/thumb-" + id + "-r" + round }),
      urlsExpireAtMs: Date.now() + 3_600_000,
    } satisfies MediaLibraryItem;
  });
}

interface Meter { requests: string[]; bytes: number }

function countingFetch(meter: Meter): typeof fetch {
  return (async (input: RequestInfo | URL) => {
    const url = String(input);
    meter.requests.push(url);
    const match = /\/(thumb|full)-(ml_\d+)-r\d+$/.exec(url);
    const index = match ? Number(match[2]?.slice(3)) : -1;
    const video = index % 4 === 3;
    const size = match?.[1] === "thumb" ? THUMB_BYTES : index === 59 ? HUGE_VIDEO_BYTES : video ? VIDEO_BYTES : IMAGE_BYTES;
    const type = match?.[1] === "thumb" ? "image/webp" : video ? "video/mp4" : "image/png";
    let sent = 0;
    const chunk = new Uint8Array(256 * KIB);
    const body = new ReadableStream<Uint8Array>({
      pull(controller) {
        if (sent >= size) {
          controller.close();
          return;
        }
        const piece = chunk.subarray(0, Math.min(chunk.byteLength, size - sent));
        sent += piece.byteLength;
        meter.bytes += piece.byteLength;
        controller.enqueue(piece);
      },
    }, { highWaterMark: 0 });
    return new Response(body, { status: 200, headers: { "content-type": type, "content-length": String(size) } });
  }) as typeof fetch;
}

/** IntersectionObserver that reports a tile near the viewport when its index is in the visible set. */
const observers = new Set<StubObserver>();
let visibleCount = VISIBLE_AT_FIRST_PAINT;
class StubObserver {
  readonly targets = new Set<Element>();
  private readonly callback: IntersectionObserverCallback;
  constructor(callback: IntersectionObserverCallback) {
    this.callback = callback;
    observers.add(this);
  }
  observe(el: Element) {
    this.targets.add(el);
    queueMicrotask(() => this.report([el]));
  }
  unobserve(el: Element) {
    this.targets.delete(el);
  }
  disconnect() {
    this.targets.clear();
    observers.delete(this);
  }
  takeRecords() {
    return [];
  }
  report(els: Element[]) {
    const entries = els.filter((el) => this.targets.has(el)).map((el) => {
      const tile = el.closest("[data-media-tile]") ?? el.querySelector("[data-media-tile]");
      const id = tile?.getAttribute("data-media-tile") ?? "";
      const near = id !== "" && Number(id.slice(3)) < visibleCount;
      return { target: el, isIntersecting: near, intersectionRatio: near ? 1 : 0 } as unknown as IntersectionObserverEntry;
    });
    if (entries.length > 0) this.callback(entries, this as unknown as IntersectionObserver);
  }
}

const noop = () => undefined;
const actions: MediaGalleryActions = {
  onOpen: noop, onToggleSaved: noop, onEdit: noop, onReference: noop, onDelete: noop, onCancel: noop, onRetry: noop, onDismiss: noop,
};

async function flush(): Promise<void> {
  for (let i = 0; i < 40; i += 1) {
    await act(async () => {
      // discipline-allow: test-fixed-sleep 0 ms: flushes queued macrotasks, no child process or deadline
      await new Promise((resolve) => setTimeout(resolve, 0));
    });
  }
}

let root: Root | null = null;
let container: HTMLDivElement | null = null;
let created = 0;

function render(items: MediaLibraryItem[]): void {
  root?.render(createElement(MediaGallery, { items, pending: [], actions, picking: false, newestId: null, onReachEnd: noop }));
}

beforeEach(() => {
  observers.clear();
  visibleCount = VISIBLE_AT_FIRST_PAINT;
  created = 0;
  (globalThis as Record<string, unknown>).IntersectionObserver = StubObserver;
  (globalThis as Record<string, unknown>).ResizeObserver = class { observe() {} unobserve() {} disconnect() {} };
  URL.createObjectURL = vi.fn(() => "blob:test/" + String((created += 1)));
  URL.revokeObjectURL = vi.fn();
  container = document.createElement("div");
  container.className = "ms-canvas";
  document.body.append(container);
  root = createRoot(container);
});

afterEach(async () => {
  await act(async () => root?.unmount());
  container?.remove();
  setHostedHttpSource(null);
  clearHostedAssetBlobs();
});

describe("Media Studio gallery traffic on the hosted web (60-item page)", () => {
  it("fetches only thumbnails near the viewport, never a video, and nothing again after a relist", async () => {
    const meter: Meter = { requests: [], bytes: 0 };
    const fetcher = countingFetch(meter);
    setHostedHttpSource(() => fetcher);

    await act(async () => render(pageItems(1)));
    await flush();
    const firstPaint = { requests: meter.requests.length, bytes: meter.bytes };

    await act(async () => render(pageItems(2)));
    await flush();
    const relist = { requests: meter.requests.length - firstPaint.requests, bytes: meter.bytes - firstPaint.bytes };

    visibleCount = 60;
    for (const observer of observers) observer.report([...observer.targets]);
    await flush();
    const wholePage = { requests: meter.requests.length, bytes: meter.bytes };
    // Printed for the devlog and PR; the baseline run on 0d6a765007 printed the numbers in the header.
    process.stdout.write("[lane-g traffic] " + JSON.stringify({ firstPaint, relist, wholePage }) + "\n");

    const images = (n: number) => Math.ceil((n * 3) / 4);
    expect(firstPaint).toEqual({ requests: images(VISIBLE_AT_FIRST_PAINT), bytes: images(VISIBLE_AT_FIRST_PAINT) * THUMB_BYTES });
    expect(relist).toEqual({ requests: 0, bytes: 0 });
    expect(wholePage).toEqual({ requests: 45, bytes: 45 * THUMB_BYTES });
    expect(meter.requests.every((url) => url.includes("/thumb-"))).toBe(true);
  });

  it("skips queued thumbnails of tiles that leave before their turn", async () => {
    const meter: Meter = { requests: [], bytes: 0 };
    const gates: Array<() => void> = [];
    const inner = countingFetch(meter);
    // Four fetches hold the four hosted slots until released, so the rest wait in the queue.
    const gated = ((input: RequestInfo | URL) =>
      new Promise<Response>((resolve) => gates.push(() => void inner(input).then(resolve)))) as typeof fetch;
    setHostedHttpSource(() => gated);

    await act(async () => render(pageItems(1)));
    await flush();
    expect(gates).toHaveLength(4);

    visibleCount = 0;
    for (const observer of observers) observer.report([...observer.targets]);
    await flush();
    for (const release of gates.splice(0)) release();
    await flush();
    // The four that had started finish into the cache; the five queued ones were never sent.
    expect(gates).toHaveLength(0);
    expect(meter.requests).toHaveLength(4);
    expect(meter.bytes).toBe(4 * THUMB_BYTES);
  });

  it("loads visible tiles again after a host change once the new session is ready, and not before", async () => {
    const meter: Meter = { requests: [], bytes: 0 };
    const fetcher = countingFetch(meter);
    setHostedHttpSource(() => fetcher);
    await act(async () => render(pageItems(1)));
    await flush();
    expect(meter.requests).toHaveLength(9);

    await act(async () => clearHostedAssetBlobs());
    await flush();
    expect(meter.requests).toHaveLength(9);
    expect(document.querySelectorAll('[data-media-file="ready"]')).toHaveLength(0);

    await act(async () => notifyHostedHttpReady());
    await flush();
    expect(meter.requests).toHaveLength(18);
    expect(document.querySelectorAll('[data-media-file="ready"]')).toHaveLength(9);
  });

  it("shows a failed tile with Retry, and Retry loads it again", async () => {
    const meter: Meter = { requests: [], bytes: 0 };
    let fail = true;
    const inner = countingFetch(meter);
    const flaky = (async (input: RequestInfo | URL) => (fail ? new Response("", { status: 500 }) : inner(input))) as typeof fetch;
    setHostedHttpSource(() => flaky);
    await act(async () => render(pageItems(1).slice(0, 1)));
    await flush();
    const tile = document.querySelector('[data-media-tile="ml_0000"]');
    expect(tile?.getAttribute("data-media-file")).toBe("failed");
    expect(tile?.querySelector('[data-media-tile-state="failed"]')?.textContent).toContain("Retry");
    fail = false;
    await act(async () => (tile?.querySelector('[data-media-action="retry-preview"]') as HTMLElement).click());
    await flush();
    expect(tile?.getAttribute("data-media-file")).toBe("ready");
    expect(meter.requests).toHaveLength(1);
  });

  it("never reads a video file for a grid tile and states the size of one over the hosted limit", async () => {
    const meter: Meter = { requests: [], bytes: 0 };
    setHostedHttpSource(() => countingFetch(meter));
    visibleCount = 60;
    await act(async () => render(pageItems(1)));
    await flush();
    expect(meter.requests.some((url) => url.includes("/full-"))).toBe(false);
    const huge = document.querySelector('[data-media-tile="ml_0059"]');
    expect(huge?.querySelector("[data-media-still]")).not.toBeNull();
    expect(huge?.querySelector("[data-media-video-badge]")?.textContent).toContain("80");
    expect(huge?.querySelector('[data-media-action="download"]')).toBeNull();
    const small = document.querySelector('[data-media-tile="ml_0003"]');
    expect(small?.querySelector("[data-media-video-badge]")?.textContent).toBe("6s");
  });

  it("loads a tile that failed with an expired link again when a relist brings a new one", async () => {
    const meter: Meter = { requests: [], bytes: 0 };
    const inner = countingFetch(meter);
    // Links from the first listing have expired on the host; the relist mints working ones.
    const expiring = (async (input: RequestInfo | URL) =>
      String(input).endsWith("-r1") ? new Response("", { status: 404 }) : inner(input)) as typeof fetch;
    setHostedHttpSource(() => expiring);
    await act(async () => render(pageItems(1).slice(0, 4)));
    await flush();
    expect(document.querySelector('[data-media-tile="ml_0000"]')?.getAttribute("data-media-file")).toBe("failed");

    await act(async () => render(pageItems(2).slice(0, 4)));
    await flush();
    expect(document.querySelector('[data-media-tile="ml_0000"]')?.getAttribute("data-media-file")).toBe("ready");
    expect(meter.requests.every((url) => url.endsWith("-r2"))).toBe(true);
  });
});
