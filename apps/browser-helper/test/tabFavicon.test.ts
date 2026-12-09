import { afterEach, describe, expect, it, vi } from "vitest";
import {
  MAX_HELPER_FAVICON_DATA_URL_LEN,
  maybeEmitTabFavicon,
  setTabFaviconEmitter,
} from "../src/tabFavicon.ts";
import type { PageLike } from "../src/pageAdapter.ts";

const TINY_PNG =
  "data:image/png;base64,iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mNk+M9QDwADhgGAWjR9awAAAABJRU5ErkJggg==";

function mockPage(url: string, evalResult: { ok: boolean; value?: unknown }): PageLike {
  return {
    url: () => url,
    isClosed: () => false,
    evaluateExpression: vi.fn(async () => evalResult),
  } as unknown as PageLike;
}

describe("tabFavicon", () => {
  afterEach(() => {
    setTabFaviconEmitter(null);
  });

  it("emits deduplicated tabFavicon frames per (tabId, origin) and re-emits on origin change", async () => {
    const emitted: Array<{ t: string; tabId: string; origin: string; dataUrl: string }> = [];
    setTabFaviconEmitter((frame) => emitted.push(frame));

    const p1 = mockPage("https://github.com/goat-si/goat", { ok: true, value: TINY_PNG });
    await maybeEmitTabFavicon("tab-1", p1);
    await maybeEmitTabFavicon("tab-1", p1);
    expect(emitted).toEqual([
      { t: "tabFavicon", tabId: "tab-1", origin: "https://github.com", dataUrl: TINY_PNG },
    ]);

    const p2 = mockPage("https://gist.github.com/item", { ok: true, value: TINY_PNG });
    await maybeEmitTabFavicon("tab-1", p2);
    expect(emitted).toHaveLength(2);
    expect(emitted[1]?.origin).toBe("https://gist.github.com");
  });

  it("ignores non-http pages, non-PNG responses, and oversized payloads", async () => {
    const emitted: unknown[] = [];
    setTabFaviconEmitter((frame) => emitted.push(frame));

    await maybeEmitTabFavicon("tab-2", mockPage("about:blank", { ok: true, value: TINY_PNG }));
    await maybeEmitTabFavicon(
      "tab-3",
      mockPage("https://example.com", { ok: true, value: "data:image/svg+xml;base64,PHN2Zy8+" }),
    );
    await maybeEmitTabFavicon(
      "tab-4",
      mockPage("https://example.org", {
        ok: true,
        value: `data:image/png;base64,${"A".repeat(MAX_HELPER_FAVICON_DATA_URL_LEN)}`,
      }),
    );

    expect(emitted).toEqual([]);
  });
});
