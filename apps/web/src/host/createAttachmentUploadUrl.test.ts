// @vitest-environment jsdom
import { afterEach, describe, expect, it, vi } from "vitest";
import { HostClient } from "./client.ts";
import { FakeHost } from "./fakeHost.ts";
import { demoWorld } from "./demoWorld.ts";
import { memoryStorage } from "./outbox.ts";

const attachment = { type: "file" as const, name: "a.txt", mimeType: "text/plain", sizeBytes: 3 };

describe("createAttachmentUploadUrl", () => {
  it("sends the contract frame and reports the fake host's unavailable refusal", async () => {
    const fake = new FakeHost(demoWorld(), { connect: "open" });
    const client = new HostClient(fake, { outbox: memoryStorage(), cache: null, demo: "test" });
    await new Promise((resolve) => setTimeout(resolve, 5));
    const result = await client.createAttachmentUploadUrl({ threadId: "thread-1", attachment, clientRequestId: "key-1" });
    expect(fake.received.filter((f) => f.type === "create_attachment_upload_url")).toEqual([
      { type: "create_attachment_upload_url", threadId: "thread-1", attachment, clientRequestId: "key-1", reqId: expect.any(String) },
    ]);
    expect(result).toMatchObject({ ok: false, kind: "unavailable" });
    client.close();
  });
  it("returns a minted URL and preserves other errors", async () => {
    const client = new HostClient(new FakeHost(demoWorld(), { connect: "never" }), { outbox: memoryStorage(), cache: null, demo: "test" });
    const command = vi.spyOn(client, "command");
    const value = { attachmentId: "a", relativeUrl: "/api/attachments/upload/token", expiresAt: 123 };
    command.mockResolvedValueOnce({ type: "command_result", reqId: "r", ok: true, value: { attachmentUpload: value } });
    expect(await client.createAttachmentUploadUrl({ threadId: "t", attachment })).toEqual({ ok: true, value });
    command.mockResolvedValueOnce({ type: "command_result", reqId: "r", ok: false, error: { code: "not_found", reason: "thread_not_found", message: "missing", retryable: false } });
    expect(await client.createAttachmentUploadUrl({ threadId: "t", attachment })).toMatchObject({ ok: false, kind: "failed", error: { reason: "thread_not_found" } });
    client.close();
  });
  it("omits the threadId for an unbound mint", async () => {
    const client = new HostClient(new FakeHost(demoWorld(), { connect: "never" }), { outbox: memoryStorage(), cache: null, demo: "test" });
    const command = vi.spyOn(client, "command").mockResolvedValue({ type: "command_result", reqId: "r", ok: false });
    await client.createAttachmentUploadUrl({ attachment, clientRequestId: "key" });
    expect(command).toHaveBeenCalledWith({ type: "create_attachment_upload_url", attachment }, "key");
    client.close();
  });
});

class MockXHR {
  static current: MockXHR;
  upload: { onprogress?: (event: Partial<ProgressEvent>) => void } = {};
  status = 0;
  responseText = "";
  onload?: () => void;
  onerror?: () => void;
  onabort?: () => void;
  ontimeout?: () => void;
  open = vi.fn();
  send = vi.fn();
  abort = vi.fn(() => this.onabort?.());
  constructor() { MockXHR.current = this; }
  respond(status: number, body = "") { this.status = status; this.responseText = body; this.onload?.(); }
}
