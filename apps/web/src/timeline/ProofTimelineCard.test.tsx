// @vitest-environment jsdom
import { act } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { setWebLocaleForTest } from "../i18n/index.ts";
import { ProofTimelineCard } from "./ProofTimelineCard.tsx";
import type { ProofTimelineRecord } from "./proofTimelineStore.ts";

(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;

let cleanup: (() => void) | null = null;

function mount(node: React.ReactElement) {
  const container = document.createElement("div");
  document.body.appendChild(container);
  const root = createRoot(container);
  act(() => root.render(node));
  cleanup = () => {
    act(() => root.unmount());
    container.remove();
  };
  return container;
}

beforeEach(() => {
  setWebLocaleForTest("en");
  document.body.innerHTML = "";
});

afterEach(() => {
  cleanup?.();
  cleanup = null;
  setWebLocaleForTest(null);
  vi.restoreAllMocks();
});

const SAMPLE_RECORD: ProofTimelineRecord = {
  proofId: "proof_cell_1",
  threadId: "thr_1",
  cellId: "cell_1",
  title: "Verify checkout",
  status: "completed",
  createdAtMs: 1_700_000_000_000,
  totalDurationMs: 240,
  surfaces: ["browser", "desktop", "phone"],
  chapters: [
    {
      chapterId: "cell_1:ch0",
      index: 0,
      surface: "browser",
      method: "tab.click",
      verb: "click",
      targetLabel: "example.com",
      outcome: "confirmed",
      durationMs: 80,
      frameRef: "a".repeat(64),
    },
    {
      chapterId: "cell_1:ch1",
      index: 1,
      surface: "desktop",
      method: "press_key",
      verb: "press key",
      targetLabel: "Notes",
      outcome: "confirmed",
      durationMs: 60,
    },
    {
      chapterId: "cell_1:ch2",
      index: 2,
      surface: "phone",
      method: "phone_tap",
      verb: "tap",
      targetLabel: "iPhone 17e",
      outcome: "refused",
      errorCode: "screen_paused",
      durationMs: 100,
    },
  ],
};

describe("ProofTimelineCard", () => {
  it("renders 3-use chapters, scrubs between chapters, fetches authenticated frames, and revokes blob URLs on unmount", async () => {
    const fetchFn = vi.fn(async () => new Response(new Blob([new Uint8Array([1, 2, 3])]), { status: 200 })) as unknown as typeof fetch;
    const createObjectUrl = vi.fn(() => "blob:proof-frame-1");
    const revokeObjectUrl = vi.fn();

    const container = mount(
      <ProofTimelineCard
        threadId="thr_1"
        cellId="cell_1"
        initialRecord={SAMPLE_RECORD}
        fetchDeps={{
          httpBase: "http://127.0.0.1:4123",
          token: "tok_test",
          fetchFn,
          createObjectUrl,
          revokeObjectUrl,
        }}
      />,
    );

    expect(container.querySelector("[data-proof-chapter-counter]")?.textContent).toContain("1 / 3");
    expect(container.textContent).toContain("example.com");

    await act(async () => {
      await vi.waitFor(() => {
        expect(container.querySelector<HTMLImageElement>("[data-proof-frame-img]")?.src).toBe("blob:proof-frame-1");
      });
    });
    expect(fetchFn).toHaveBeenCalledTimes(1);

    // Step to chapter 2 (Desktop, metadata-only) and chapter 3 (Phone, refused).
    act(() => {
      container.querySelector<HTMLButtonElement>("[data-proof-next]")?.click();
    });
    expect(container.querySelector("[data-proof-chapter-counter]")?.textContent).toContain("2 / 3");
    expect(container.textContent).toContain("Notes");
    expect(container.querySelector("[data-proof-no-frame]")).not.toBeNull();

    act(() => {
      container.querySelector<HTMLButtonElement>('[data-proof-chapter-tab="2"]')?.click();
    });
    expect(container.querySelector("[data-proof-chapter-counter]")?.textContent).toContain("3 / 3");
    expect(container.textContent).toContain("iPhone 17e");
    expect(container.textContent).toContain("screen_paused");

    // Unmount cleans up all created object URLs.
    cleanup?.();
    cleanup = null;
    expect(revokeObjectUrl).toHaveBeenCalledWith("blob:proof-frame-1");
  });

  it("hides itself for remote threads and shows honest session-scoped empty state when no proof exists", async () => {
    const remoteContainer = mount(
      <ProofTimelineCard threadId="thr_remote" cellId="cell_r" isRemoteThread />,
    );
    expect(remoteContainer.querySelector("[data-proof-timeline-card]")).toBeNull();
    cleanup?.();
    cleanup = null;

    const emptyFetch = vi.fn(
      async () =>
        new Response(JSON.stringify({ threadId: "thr_empty", sessionScoped: true, proofs: [] }), {
          status: 200,
          headers: { "content-type": "application/json" },
        }),
    ) as unknown as typeof fetch;

    const emptyContainer = mount(
      <ProofTimelineCard
        threadId="thr_empty"
        cellId="cell_none"
        fetchDeps={{ httpBase: "http://127.0.0.1:4123", token: "tok", fetchFn: emptyFetch }}
      />,
    );

    await act(async () => {
      await vi.waitFor(() => {
        expect(
          emptyContainer
            .querySelector("[data-proof-timeline-card]")
            ?.getAttribute("data-proof-timeline-state"),
        ).toBe("empty");
      });
    });
    expect(emptyContainer.textContent).toContain("host session");
  });
});
