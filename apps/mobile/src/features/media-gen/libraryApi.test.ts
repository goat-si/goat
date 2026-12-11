import { describe, expect, it, vi } from "vite-plus/test";
import type { Goat2PenConnectionTarget } from "@goat2/client-runtime/connection";
import { deleteMobileMediaItem, fetchMobileMediaLibrary, generateMobileImage, updateMobileMediaItem, uploadMobileMediaInput } from "./api";

const target = { id: "env-1", kind: "goat2-pen" } as unknown as Goat2PenConnectionTarget;

describe("media library requests", () => {
  it("encodes filters and opaque cursors", async () => {
    const fetchFn = vi.fn(async (_url: string, _init?: RequestInit) => new Response(JSON.stringify({ items: [], total: 0 }), { status: 200 }));
    await fetchMobileMediaLibrary(target, { kind: "image", saved: true, cursor: "a+/=?", limit: 60 }, fetchFn as never);
    const url = new URL(String(fetchFn.mock.calls[0]?.[0]));
    expect(url.pathname).toBe("/api/media-gen/library");
    expect(url.searchParams.get("kind")).toBe("image");
    expect(url.searchParams.get("saved")).toBe("true");
    expect(url.searchParams.get("cursor")).toBe("a+/=?");
    expect(url.searchParams.get("limit")).toBe("60");
  });

  it("patches saved and uses the tunnel-compatible delete endpoint", async () => {
    const fetchFn = vi.fn(async (_url: string, init?: RequestInit) => init?.method === "PATCH"
      ? new Response(JSON.stringify({ id: "item/1", saved: true }), { status: 200 })
      : new Response(null, { status: 204 }));
    await updateMobileMediaItem(target, "item/1", { saved: true }, fetchFn as never);
    await deleteMobileMediaItem(target, "item/1", fetchFn as never);
    expect(String(fetchFn.mock.calls[0]?.[0])).toContain("/library/item%2F1");
    expect(fetchFn.mock.calls[0]?.[1]?.method).toBe("PATCH");
    expect(fetchFn.mock.calls[0]?.[1]?.body).toBe('{"saved":true}');
    expect(String(fetchFn.mock.calls[1]?.[0])).toContain("/library/item%2F1/delete");
    expect(fetchFn.mock.calls[1]?.[1]?.method).toBe("POST");
  });

  it("sends image bytes unchanged and forwards the abort signal", async () => {
    const fetchFn = vi.fn(async (_url: string, _init?: RequestInit) => new Response(JSON.stringify({ path: "inputs/a", mimeType: "image/png", sizeBytes: 3 }), { status: 200 }));
    const bytes = new Uint8Array([1, 2, 3]);
    const controller = new AbortController();
    await uploadMobileMediaInput(target, bytes, "image/png", fetchFn as never, controller.signal);
    const init = fetchFn.mock.calls[0]?.[1] as RequestInit;
    expect(init.body).toBe(bytes);
    expect(init.headers).toMatchObject({ "Content-Type": "image/png" });
    expect(init.signal).toBe(controller.signal);
  });

  it("surfaces nested and fallback HTTP errors", async () => {
    const nested = vi.fn(async () => new Response(JSON.stringify({ error: { message: "Unavailable" } }), { status: 503 }));
    await expect(fetchMobileMediaLibrary(target, {}, nested as never)).rejects.toThrow("Unavailable");
    const empty = vi.fn(async () => new Response(null, { status: 404 }));
    await expect(deleteMobileMediaItem(target, "missing", empty as never)).rejects.toThrow("Request failed (404)");
  });

  it("omits the thread id for studio generation", async () => {
    const fetchFn = vi.fn(async (_url: string, _init?: RequestInit) => new Response(JSON.stringify({ jobId: "job" }), { status: 200 }));
    await generateMobileImage(target, undefined, { prompt: "A quiet lake" }, fetchFn as never);
    expect(JSON.parse(String(fetchFn.mock.calls[0]?.[1]?.body))).toEqual({ prompt: "A quiet lake" });
  });
});
