// @vitest-environment jsdom
// Media Studio gallery, generations in flight and failed (comparison ledger rows 12 and 13): a running card carries one
// quiet line of what was asked for, two or more running jobs show a count, and a failed card says its cause in one
// plain sentence first with the provider's own (redacted) words behind Details.
import { act, createElement } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { MediaPendingJob } from "@goat2/client";
import { MediaGallery, type MediaGalleryActions } from "./MediaGallery.tsx";

(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;

const noop = () => undefined;
const actions: MediaGalleryActions = {
  onOpen: noop, onToggleSaved: noop, onEdit: noop, onReference: noop, onDelete: noop, onCancel: noop, onRetry: noop, onDismiss: noop,
};

function job(id: string, extra: Partial<MediaPendingJob> = {}): MediaPendingJob {
  return {
    id, kind: "image", prompt: "Glass atrium at dusk", aspectRatio: "16:9", startedAtMs: Date.now(), status: "running", error: null,
    request: { operation: "generate_image", args: { provider: "openai", model: "gpt-image-2", prompt: "Glass atrium at dusk", aspectRatio: "16:9", resolution: "2K", quality: "high" } },
    ...extra,
  } as MediaPendingJob;
}

class NoopObserver {
  observe() {}
  unobserve() {}
  disconnect() {}
}

let root: Root | null = null;
let container: HTMLDivElement | null = null;

beforeEach(() => {
  (globalThis as Record<string, unknown>).IntersectionObserver = NoopObserver;
  (globalThis as Record<string, unknown>).ResizeObserver = NoopObserver;
  container = document.createElement("div");
  document.body.append(container);
  root = createRoot(container);
});

afterEach(async () => {
  await act(async () => root?.unmount());
  container?.remove();
});

async function render(pending: MediaPendingJob[]) {
  await act(async () => {
    root?.render(createElement(MediaGallery, { items: [], pending, actions, picking: false, newestId: null, onReachEnd: noop }));
  });
  // The running and failed cards load apart from the gallery (MediaPendingTile.tsx).
  await act(async () => {
    await vi.dynamicImportSettled();
  });
}

describe("Media Studio gallery, generations in flight", () => {
  it("shows the model and chosen options under the prompt of a running card", async () => {
    await render([job("a")]);
    expect(container?.querySelector("[data-media-pending-options]")?.textContent).toBe("gpt-image-2 · 16:9 · 2K · High");
    expect(container?.querySelector("[data-media-running-count]")).toBeNull();
  });

  it("writes a recorded pixel size as W × H on a running card", async () => {
    await render([job("a", { aspectRatio: "1:1", request: { operation: "generate_image", args: { provider: "openai", model: "gpt-image-2", prompt: "p", aspectRatio: "1:1", resolution: "1024x1024", quality: "high" } } } as Partial<MediaPendingJob>)]);
    expect(container?.querySelector("[data-media-pending-options]")?.textContent).toBe("gpt-image-2 · 1:1 · 1024 × 1024 · High");
  });

  it("counts running jobs only when two or more run", async () => {
    await render([job("a"), job("b"), job("c", { status: "failed", error: "boom" })]);
    expect(container?.querySelector("[data-media-running-count]")?.getAttribute("data-media-running-count")).toBe("2");
    expect(container?.querySelector("[data-media-running-count]")?.textContent).toContain("2");
  });

  it("says a known failure in one plain sentence first, with the redacted provider text behind Details", async () => {
    await render([job("a", { status: "failed", error: "Upstream image service returned 502. Try again in a moment. key=sk-abcdefghijklmnopqrstuvwxyz0123456789" })]);
    const text = container?.querySelector(".ms-failed-text");
    expect(text?.getAttribute("data-media-failed-kind")).toBe("upstream");
    expect(text?.textContent).toBe("The provider had a problem. Try again in a moment.");
    const detail = container?.querySelector("[data-media-failed-detail]");
    expect(detail?.querySelector("summary")?.textContent).toBe("Details");
    // Closed, it holds no provider text at all; opened, the redacted text shows once the redaction rules load.
    expect(detail?.textContent).toBe("Details");
    await act(async () => {
      (detail as HTMLDetailsElement).open = true;
      detail?.dispatchEvent(new Event("toggle"));
    });
    await vi.waitFor(() => expect(detail?.textContent).toContain("returned 502"));
    expect(detail?.textContent).not.toContain("sk-abcdefghijklmnopqrstuvwxyz0123456789");
  });

  it("uses the kind the store recorded, and keeps one line for an unknown failure without a duplicate detail", async () => {
    await render([job("a", { status: "failed", error: "No OPENAI_API_KEY", errorKind: "missing_key" })]);
    expect(container?.querySelector(".ms-failed-text")?.textContent).toContain("This model needs an API key");
    await render([job("b", { status: "failed", error: "Something odd happened" })]);
    expect(container?.querySelector(".ms-failed-text")?.textContent).toBe("Something odd happened");
    expect(container?.querySelector("[data-media-failed-detail]")).toBeNull();
  });
});
