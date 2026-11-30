// @vitest-environment jsdom
import { afterEach, describe, expect, it, vi } from "vitest";
import { ATTACHMENT_IMAGE_MAX_BYTES, ATTACHMENT_UPLOAD_URL_TTL_MS } from "@goat2/contracts-rs";
import { HostClient } from "./client.ts";
import { demoWorld } from "./demoWorld.ts";
import { FakeHost } from "./fakeHost.ts";
import { memoryStorage } from "./outbox.ts";

const attachment = { type: "file" as const, name: "a.txt", mimeType: "text/plain", sizeBytes: 3 };
const hosts: FakeHost[] = [];
afterEach(() => { for (const host of hosts.splice(0)) host.close(); });
async function setup(scene = true) {
  let now = Date.parse("2026-11-30T12:00:00Z");
  const fake = new FakeHost(demoWorld(), { now: () => new Date(now).toISOString() });
  hosts.push(fake);
  if (scene) fake.enableComposerAttachments();
  const client = new HostClient(fake, { outbox: memoryStorage(), cache: null, demo: "test" });
  await new Promise((resolve) => setTimeout(resolve, 5));
  return { fake, client, advance: (ms: number) => { now += ms; } };
}
function put(url: string, bytes: Blob, method = "PUT"): Promise<{ status: number; body: string }> {
  return new Promise((resolve, reject) => {
    const xhr = new XMLHttpRequest();
    xhr.open(method, url);
    xhr.setRequestHeader("Content-Type", "application/octet-stream");
    xhr.onload = () => resolve({ status: xhr.status, body: xhr.responseText });
    xhr.onerror = () => reject(new Error("XHR error"));
    xhr.send(bytes);
  });
}

describe("composer attachment fake scene", () => {
  it("replays mint, validates bytes, serves assets and admits only finished uploads for the thread", async () => {
    const { fake, client, advance } = await setup();
    const input = { threadId: "t-copy", attachment, clientRequestId: "mint-1" };
    const first = await client.createAttachmentUploadUrl(input);
    expect(first.ok).toBe(true);
    if (!first.ok) throw new Error("mint failed");
    const { attachmentId, relativeUrl, expiresAt } = first.value;
    const ref = { ...attachment, id: attachmentId };
    const premature = await client.command({ type: "send_input", threadId: "t-copy", text: "test", mode: "followup", attachments: [ref] });
    expect(premature).toMatchObject({ ok: false, error: { code: "not_found", reason: "attachment_not_uploaded" } });
    expect((await put(relativeUrl, new Blob(["ab"]))).status).toBe(400);
    const uploaded = await put(relativeUrl, new Blob(["abc"]), "POST");
    expect(uploaded.status).toBe(200);
    expect(JSON.parse(uploaded.body)).toEqual(ref);
    expect(await put(relativeUrl, new Blob(["abc"]))).toEqual(uploaded);
    expect((await put(relativeUrl, new Blob(["xyz"]))).status).toBe(409);
    const asset = await client.command({ type: "create_asset_url", threadId: "t-copy", attachmentId });
    expect(asset.value?.assetUrl?.relativeUrl).toBe("data:text/plain;base64,YWJj");
    const foreign = await client.command({ type: "send_input", threadId: "t-attachments", text: "test", mode: "followup", attachments: [ref] });
    expect(foreign).toMatchObject({ ok: false, error: { reason: "attachment_not_uploaded" } });
    const sent = await client.command({ type: "send_input", threadId: "t-copy", text: "test", mode: "followup", attachments: [ref] });
    expect(sent.ok).toBe(true);
    expect(fake.world.threads["t-copy"]!.lines).toContainEqual(expect.objectContaining({ type: "input.accepted", attachments: [ref] }));
    advance(ATTACHMENT_UPLOAD_URL_TTL_MS);
    expect((await put(relativeUrl, new Blob(["abc"]))).status).toBe(404);
    const replay = await client.createAttachmentUploadUrl(input);
    expect(replay).toMatchObject({ ok: true, value: { attachmentId, relativeUrl, expiresAt } });
    expect((await put("/api/attachments/upload/unknown", new Blob(["abc"]))).status).toBe(404);
    client.close();
  });
  it("returns 413 above the image limit and restores native XHR on close", async () => {
    const original = window.XMLHttpRequest;
    const { fake, client } = await setup();
    const minted = await client.createAttachmentUploadUrl({ threadId: "t-copy", attachment: { type: "image", name: "a.png", mimeType: "image/png", sizeBytes: 1 } });
    if (!minted.ok) throw new Error("mint failed");
    expect((await put(minted.value.relativeUrl, new Blob([new Uint8Array(ATTACHMENT_IMAGE_MAX_BYTES + 1)]))).status).toBe(413);
    fake.close();
    expect(window.XMLHttpRequest).toBe(original);
    client.close();
  });
  it("keeps other scenes unavailable and leaves XHR untouched", async () => {
    const original = window.XMLHttpRequest;
    const { client } = await setup(false);
    expect(await client.createAttachmentUploadUrl({ threadId: "t-copy", attachment })).toMatchObject({ ok: false, kind: "unavailable" });
    expect(window.XMLHttpRequest).toBe(original);
    client.close();
  });
  it("passes other URLs to native XHR even when an instance is reused", async () => {
    const send = vi.spyOn(window.XMLHttpRequest.prototype, "send").mockImplementation(() => {});
    try {
      const { client } = await setup();
      const minted = await client.createAttachmentUploadUrl({ threadId: "t-copy", attachment });
      if (!minted.ok) throw new Error("mint failed");
      const xhr = new XMLHttpRequest();
      xhr.open("POST", minted.value.relativeUrl);
      const done = new Promise<void>((resolve) => { xhr.onload = () => resolve(); });
      xhr.send(new Blob(["abc"]));
      await done;
      expect(send).not.toHaveBeenCalled();
      xhr.open("GET", "/other");
      xhr.send();
      expect(send).toHaveBeenCalledOnce();
      client.close();
    } finally { send.mockRestore(); }
  });
});
