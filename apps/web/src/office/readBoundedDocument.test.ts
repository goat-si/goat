import { afterEach, describe, expect, it, vi } from "vitest";
import { OFFICE_PREVIEW_MAX_BYTES, previewMaxBytes } from "./officePreviewProtocol";
import { readBoundedDocument } from "./readBoundedDocument";

afterEach(() => void vi.unstubAllGlobals());
const serve = (body: ReadableStream<Uint8Array<ArrayBuffer>>) =>
  vi.stubGlobal("fetch", async () => new Response(body, { status: 200 }));

describe("readBoundedDocument", () => {
  it("keeps a limit for Hangul files when a person loads a large one anyway", () => {
    expect(previewMaxBytes("hwp", false)).toBe(OFFICE_PREVIEW_MAX_BYTES);
    expect(previewMaxBytes("hwpx", true)).toBe(256 * 1024 * 1024);
  });

  it("stops an endless answer at the limit", async () => {
    let sent = 0;
    serve(
      new ReadableStream({
        pull: (controller) => {
          sent += 1024;
          controller.enqueue(new Uint8Array(1024));
        },
      }),
    );
    await expect(
      readBoundedDocument("/file", new AbortController().signal, 10_000, { stallMs: 1_000 }),
    ).rejects.toMatchObject({ code: "document-too-large" });
    expect(sent).toBeLessThan(20_000);
  });

  it("ends a download that goes quiet", async () => {
    serve(new ReadableStream({ start: (controller) => controller.enqueue(new Uint8Array(10)) }));
    await expect(
      readBoundedDocument("/file", new AbortController().signal, 10_000, { stallMs: 20 }),
    ).rejects.toMatchObject({ code: "document-unavailable" });
  });

  it("ends a download that never gets an answer", async () => {
    vi.stubGlobal("fetch", () => new Promise(() => undefined));
    await expect(
      readBoundedDocument("/file", new AbortController().signal, 10_000, { stallMs: 20 }),
    ).rejects.toMatchObject({ code: "document-unavailable" });
  }, 2_000);

  it("lets a slow download finish as long as data keeps arriving, also without a size limit", async () => {
    vi.useFakeTimers();
    try {
      let body: ReadableStreamDefaultController<Uint8Array<ArrayBuffer>> | undefined;
      serve(new ReadableStream({ start: (controller) => void (body = controller) }));
      const result = readBoundedDocument("/file", new AbortController().signal, Infinity, { stallMs: 30_000 });
      for (let part = 0; part < 5; part++) {
        await vi.advanceTimersByTimeAsync(29_000);
        body?.enqueue(new Uint8Array(10));
      }
      await vi.advanceTimersByTimeAsync(29_000);
      body?.close();
      expect((await result).byteLength).toBe(50);
    } finally {
      vi.useRealTimers();
    }
  });

  it("ends a quiet download without a size limit", async () => {
    serve(new ReadableStream({ start: (controller) => controller.enqueue(new Uint8Array(10)) }));
    await expect(
      readBoundedDocument("/file", new AbortController().signal, Infinity, { stallMs: 20 }),
    ).rejects.toMatchObject({ code: "document-unavailable" });
  }, 2_000);

  it("does not wait for a stalled stream to confirm that it was cancelled", async () => {
    serve(new ReadableStream({ cancel: () => new Promise(() => undefined) }));
    await expect(
      readBoundedDocument("/file", new AbortController().signal, 10_000, { stallMs: 20 }),
    ).rejects.toMatchObject({ code: "document-unavailable" });
  }, 2_000);
});
