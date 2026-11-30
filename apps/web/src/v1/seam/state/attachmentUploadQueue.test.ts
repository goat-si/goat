// @vitest-environment jsdom
import { afterEach, describe, expect, it, vi } from "vitest";
import { EnvironmentId, ThreadId } from "@goat/contracts";
import { scopeThreadRef } from "@goat/client-runtime/environment";
import { appAtomRegistry } from "../../rpc/atomRegistry";
import { timelineHostAtom } from "../goat2/timeline/hostItems";
import { GOAT2_ENVIRONMENT_ID } from "../goat2/environment";
import { readAttachmentUpload, releaseAttachmentUpload, startAttachmentUpload, getUploadedAttachments } from "../../lib/attachmentUploadQueue";
import { DraftId } from "../../composerDraftStore";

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
  afterEach(() => { appAtomRegistry.set(timelineHostAtom, null); vi.unstubAllGlobals(); });
  function setup(answer: unknown) {
    const createAttachmentUploadUrl = vi.fn().mockResolvedValue(answer);
    const client = { createAttachmentUploadUrl, uploadHttpBase: "http://localhost:1234", getSnapshot: () => ({ connection: "open" }), subscribe: () => () => {} };
    appAtomRegistry.set(timelineHostAtom, client as never);
    window.history.replaceState({}, "", "?host=ws%3A%2F%2Flocalhost%3A1234%2Fws");
    vi.stubGlobal("XMLHttpRequest", Xhr);
    return createAttachmentUploadUrl;
  }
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
});
