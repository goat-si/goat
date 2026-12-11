// @vitest-environment jsdom
import { afterEach, describe, expect, it, vi } from "vitest";
import { EnvironmentId, ThreadId } from "@goat2/contracts";
import { scopeThreadRef } from "@goat2/client-runtime/environment";
import { appAtomRegistry } from "../../rpc/atomRegistry";
import { timelineHostAtom } from "../goat2/timeline/hostItems";
import { GOAT2_ENVIRONMENT_ID } from "../goat2/environment";
import { HOSTED_HTTP_ORIGIN, setHostedHttpSource } from "../../../hosted/hostedHttp.ts";
import { readAttachmentUpload, releaseAttachmentUpload, startAttachmentUpload, getUploadedAttachments } from "../../lib/attachmentUploadQueue";
import { DraftId } from "../../composerDraftStore";
import { makePenFetch } from "@goat2/pen-protocol/client/pen-fetch";
import { attachmentEnvironment } from "./attachments.ts";

class Xhr {
  static current: Xhr;
  listeners = new Map<string, () => void>();
  upload = { addEventListener: vi.fn() };
  open = vi.fn(); setRequestHeader = vi.fn(); send = vi.fn();
  timeout = 0; status = 200;
  constructor() { Xhr.current = this; }
  addEventListener(name: string, callback: () => void) { this.listeners.set(name, callback); }
  abort() { this.listeners.get("abort")?.(); }
  complete() { this.listeners.get("load")?.(); }
}

const flush = async (predicate: () => boolean) => {
  for (let i = 0; i < 100; i++) { if (predicate()) return; await new Promise((r) => setTimeout(r, 5)); }
  throw new Error("Upload did not reach expected state");
};
const image = (id: string) => ({ type: "file" as const, id, name: "x.txt", mimeType: "text/plain", sizeBytes: 3, file: new File(["abc"], "x.txt", { type: "text/plain" }) });
const target = scopeThreadRef(GOAT2_ENVIRONMENT_ID, ThreadId.make("thread-1"));

describe("v1 attachment queue through GOAT 2 seams", () => {
  afterEach(() => { setHostedHttpSource(null); appAtomRegistry.set(timelineHostAtom, null); vi.unstubAllGlobals(); });
  function setup(answer: unknown, uploadHttpBase = "http://localhost:1234") {
    const createAttachmentUploadUrl = vi.fn().mockResolvedValue(answer);
    const client = { createAttachmentUploadUrl, uploadHttpBase, getSnapshot: () => ({ connection: "open" }), subscribe: () => () => {} };
    appAtomRegistry.set(timelineHostAtom, client as never);
    window.history.replaceState({}, "", uploadHttpBase === HOSTED_HTTP_ORIGIN ? "/" : "?host=ws%3A%2F%2Flocalhost%3A1234%2Fws");
    vi.stubGlobal("XMLHttpRequest", Xhr);
    return createAttachmentUploadUrl;
  }
  it("sends a 9 MiB hosted upload through the real Pen fetcher", async () => {
    const size = 9 * 1024 * 1024;
    let head = "";
    let bytes = 0;
    let respond: ((chunk: Uint8Array) => void) | undefined;
    const response = new Promise<Uint8Array>((resolve) => { respond = resolve; });
    const stream = {
      write: async (chunk: Uint8Array) => {
        if (!head) head = new TextDecoder().decode(chunk);
        else {
          bytes += chunk.length;
          if (bytes === size) setTimeout(() => respond?.(new TextEncoder().encode("HTTP/1.1 204 No Content\r\nConnection: close\r\n\r\n")), 0); // discipline-allow: test-fixed-sleep Schedule the fake response after the request write completes; no child process.
        }
      },
      read: () => response,
      close: () => {},
    };
    const clock = { now: () => Date.now(), setTimer: (ms: number, fn: () => void) => { const timer = setTimeout(fn, ms); return { cancel: () => clearTimeout(timer) }; } }; // discipline-allow: test-fixed-sleep Pen fetch deadlines, not a readiness sleep or child process.
    const options = { origin: HOSTED_HTTP_ORIGIN, openStream: async () => stream as never, clock };
    await expect(makePenFetch(options)(`${HOSTED_HTTP_ORIGIN}/ordinary`, { method: "POST", body: new Uint8Array(size) })).rejects.toMatchObject({ code: "http1/body-too-large" });
    expect(head).toBe("");
    setHostedHttpSource(() => makePenFetch(options), () => makePenFetch({ ...options, bodyCap: 50 * 1024 * 1024 }));
    const file = { arrayBuffer: async () => new ArrayBuffer(size) } as File;
    const upload = attachmentEnvironment.uploadBytes({ url: `${HOSTED_HTTP_ORIGIN}/api/attachments/upload/token`, file, mimeType: "application/octet-stream", onProgress: () => {} });
    await expect(upload?.done).resolves.toBeUndefined();
    expect(head).toContain("POST /api/attachments/upload/token HTTP/1.1");
    expect(bytes).toBe(size);
  });
  it("mints for the thread and POSTs before exposing the uploaded attachment", async () => {
    const mint = setup({ ok: true, value: { attachmentId: "uploaded", relativeUrl: "/api/attachments/upload/token", expiresAt: 100 } });
    const file = image("success"); startAttachmentUpload({ environmentId: GOAT2_ENVIRONMENT_ID, image: file, draftTarget: target });
    await flush(() => !!Xhr.current);
    expect(mint).toHaveBeenCalledWith({ threadId: "thread-1", attachment: { type: "file", name: "x.txt", mimeType: "text/plain", sizeBytes: 3 } });
    expect(Xhr.current.open).toHaveBeenCalledWith("POST", "http://localhost:1234/api/attachments/upload/token", true);
    Xhr.current.complete();
    await flush(() => readAttachmentUpload(file.id)?.status === "ready");
    expect(getUploadedAttachments({ environmentId: GOAT2_ENVIRONMENT_ID, images: [file] })).toEqual([{ type: "file", id: "uploaded", name: "x.txt", mimeType: "text/plain", sizeBytes: 3 }]);
    releaseAttachmentUpload(file.id);
  });
  it("reports an unavailable host as failure", async () => {
    setup({ ok: false, kind: "unavailable" });
    const file = image("unavailable"); startAttachmentUpload({ environmentId: GOAT2_ENVIRONMENT_ID, image: file, draftTarget: target });
    await flush(() => readAttachmentUpload(file.id)?.status === "failed");
    expect(readAttachmentUpload(file.id)).toMatchObject({ status: "failed", reason: "Upload could not start" });
    releaseAttachmentUpload(file.id);
  });
  it("cancels the in-flight POST on release", async () => {
    Xhr.current = undefined as never;
    setup({ ok: true, value: { attachmentId: "cancelled", relativeUrl: "/api/attachments/upload/token", expiresAt: 100 } });
    const file = image("cancel"); startAttachmentUpload({ environmentId: GOAT2_ENVIRONMENT_ID, image: file, draftTarget: target });
    await flush(() => !!Xhr.current);
    const xhr = Xhr.current; const abort = vi.spyOn(xhr, "abort"); releaseAttachmentUpload(file.id);
    await flush(() => abort.mock.calls.length > 0);
    expect(readAttachmentUpload(file.id)).toBeUndefined();
  });
  it("mints a new-thread draft without a threadId (C5-36 unbound upload) and uploads it", async () => {
    const mint = setup({ ok: true, value: { attachmentId: "draft-upload", relativeUrl: "/api/attachments/upload/token", expiresAt: 100 } });
    Xhr.current = undefined as unknown as Xhr; // the previous test's request must not satisfy the wait below
    const file = image("draft"); startAttachmentUpload({ environmentId: GOAT2_ENVIRONMENT_ID, image: file, draftTarget: DraftId.make("new-draft") });
    await flush(() => !!Xhr.current);
    expect(mint).toHaveBeenCalledWith({ attachment: { type: "file", name: "x.txt", mimeType: "text/plain", sizeBytes: 3 } });
    Xhr.current.complete();
    await flush(() => readAttachmentUpload(file.id)?.status === "ready");
    releaseAttachmentUpload(file.id);
  });
  it("uploads bytes over hostedHttp() as Uint8Array on hosted web without XMLHttpRequest", async () => {
    Xhr.current = undefined as unknown as Xhr;
    const penFetch = vi.fn<typeof fetch>().mockResolvedValue(new Response(null, { status: 204 }));
    setHostedHttpSource(() => penFetch);
    const mint = setup({ ok: true, value: { attachmentId: "hosted-1", relativeUrl: "/api/attachments/upload/hosted-tok", expiresAt: 100 } }, HOSTED_HTTP_ORIGIN);
    const file = image("hosted-success");
    startAttachmentUpload({ environmentId: GOAT2_ENVIRONMENT_ID, image: file, draftTarget: target });
    await flush(() => readAttachmentUpload(file.id)?.status === "ready");
    expect(mint).toHaveBeenCalledWith({ threadId: "thread-1", attachment: { type: "file", name: "x.txt", mimeType: "text/plain", sizeBytes: 3 } });
    expect(Xhr.current).toBeUndefined();
    expect(penFetch).toHaveBeenCalledTimes(1);
    const [url, init] = penFetch.mock.calls[0] ?? [];
    expect(url).toBe(`${HOSTED_HTTP_ORIGIN}/api/attachments/upload/hosted-tok`);
    expect(init?.method).toBe("POST");
    expect(init?.headers).toEqual({ "Content-Type": "text/plain" });
    expect(init?.body).toBeInstanceOf(Uint8Array);
    expect(Array.from(init?.body as Uint8Array)).toEqual([97, 98, 99]);
    expect(getUploadedAttachments({ environmentId: GOAT2_ENVIRONMENT_ID, images: [file] })).toEqual([
      { type: "file", id: "hosted-1", name: "x.txt", mimeType: "text/plain", sizeBytes: 3 },
    ]);
    releaseAttachmentUpload(file.id);
  });
  it("maps hostedHttp() non-2xx rejection and abort cleanly", async () => {
    Xhr.current = undefined as unknown as Xhr;
    const penFetch = vi.fn<typeof fetch>().mockResolvedValue(new Response("too large", { status: 413 }));
    setHostedHttpSource(() => penFetch);
    setup({ ok: true, value: { attachmentId: "hosted-413", relativeUrl: "/api/attachments/upload/hosted-413", expiresAt: 100 } }, HOSTED_HTTP_ORIGIN);
    const file = image("hosted-reject");
    startAttachmentUpload({ environmentId: GOAT2_ENVIRONMENT_ID, image: file, draftTarget: target });
    await flush(() => readAttachmentUpload(file.id)?.status === "failed");
    expect(readAttachmentUpload(file.id)).toMatchObject({ status: "failed", reason: "Upload rejected (413)" });
    releaseAttachmentUpload(file.id);
  });
  it("aborts an in-flight hostedHttp() upload cleanly on release", async () => {
    Xhr.current = undefined as unknown as Xhr;
    let capturedSignal: AbortSignal | undefined;
    const penFetch = vi.fn<typeof fetch>((_input, init) => {
      capturedSignal = init?.signal ?? undefined;
      return new Promise<Response>((_resolve, reject) => {
        init?.signal?.addEventListener("abort", () => reject(Object.assign(new Error("aborted"), { name: "AbortError" })));
      });
    });
    setHostedHttpSource(() => penFetch);
    setup({ ok: true, value: { attachmentId: "hosted-cancel", relativeUrl: "/api/attachments/upload/hosted-cancel", expiresAt: 100 } }, HOSTED_HTTP_ORIGIN);
    const file = image("hosted-cancel");
    startAttachmentUpload({ environmentId: GOAT2_ENVIRONMENT_ID, image: file, draftTarget: target });
    await flush(() => capturedSignal !== undefined);
    releaseAttachmentUpload(file.id);
    await flush(() => capturedSignal?.aborted === true);
    expect(readAttachmentUpload(file.id)).toBeUndefined();
  });
});
