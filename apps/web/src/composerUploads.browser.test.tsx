import { flushSync } from "react-dom";
import { createRoot } from "react-dom/client";
import { afterEach, expect, it } from "vitest";
import { ATTACHMENT_FILE_MAX_BYTES, ATTACHMENT_IMAGE_MAX_BYTES } from "@goat2/contracts-rs";
import { HostClient } from "./host/client.ts";
import { FakeHost } from "./host/fakeHost.ts";
import { demoWorld } from "./host/demoWorld.ts";
import { HostProvider } from "./host/HostProvider.tsx";
import { memoryStorage } from "./host/outbox.ts";
import { useComposerAttachmentUploads, type ComposerUploads } from "./useComposerAttachmentUploads.ts";
import { __releaseComposerAttachmentDraftsForTests, composerAttachmentDraftKey, readComposerAttachmentDraft, writeComposerAttachmentDraft } from "./composerAttachmentDrafts.ts";
import { readAttachmentUpload, useAttachmentUploadStore } from "./lib/attachmentUploadQueue";
import { GOAT2_ENVIRONMENT_ID } from "./environment";
import { V1ThreadComposer } from "./composer/V1ThreadComposer.tsx";

const cleanup: Array<() => void> = [];
// Staged files outlive their composer (#4259); release them so one test's uploads never reach the next test's host.
afterEach(async () => {
  for (const close of cleanup.splice(0)) close();
  await __releaseComposerAttachmentDraftsForTests();
  history.replaceState({}, "", location.pathname);
});
function mount(enabled: boolean, threadId: string | null, storageScope: string | null = null) {
  history.replaceState({}, "", "?fake=composer-attachments");
  const host = new FakeHost(demoWorld(), { now: () => new Date().toISOString() });
  // Disabled: a host page that serves HTTP but answers not_available (a host without C5-36).
  if (enabled) host.enableComposerAttachments(); else host.uploadHttpBase = location.origin;
  const client = new HostClient(host, { outbox: memoryStorage(), cache: null, demo: "composer-attachments", storageScope });
  const div = document.createElement("div"); document.body.append(div);
  const root = createRoot(div);
  let current: ComposerUploads | undefined;
  function Harness({ target }: { target: string | null }) { current = useComposerAttachmentUploads({ threadId: target }); return <span>{current.items.map((item) => item.status).join(",")}</span>; }
  const render = (target: string | null) => root.render(<HostProvider value={{ client, now: () => new Date(), desktop: false, build: null }}><Harness target={target} /></HostProvider>);
  /** Another screen: the composer unmounts while the host stays connected. */
  const leave = () => flushSync(() => root.render(<HostProvider value={{ client, now: () => new Date(), desktop: false, build: null }}><span /></HostProvider>));
  render(threadId);
  cleanup.push(() => { root.unmount(); div.remove(); client.close(); });
  return { host, client, render, leave, get: () => current! };
}

function openAttachmentDraftDatabase(): Promise<IDBDatabase> {
  return new Promise((resolve, reject) => {
    const request = indexedDB.open("goat2-composer-attachment-drafts", 1);
    request.onupgradeneeded = () => {
      if (!request.result.objectStoreNames.contains("drafts")) request.result.createObjectStore("drafts");
    };
    request.onsuccess = () => resolve(request.result);
    request.onerror = () => reject(request.error);
  });
}

async function persistedDraftEntries(key: string): Promise<ReadonlyArray<{ attachment?: { name?: unknown; uploadedAttachmentId?: unknown } }> | undefined> {
  const db = await openAttachmentDraftDatabase();
  try {
    const value = await new Promise<unknown>((resolve) => {
      const request = db.transaction("drafts", "readonly").objectStore("drafts").get(JSON.stringify([GOAT2_ENVIRONMENT_ID, key]));
      request.onsuccess = () => resolve(request.result);
      request.onerror = () => resolve(undefined);
    });
    if (typeof value !== "object" || value === null) return undefined;
    return (value as { entries?: ReadonlyArray<{ attachment?: { name?: unknown; uploadedAttachmentId?: unknown } }> }).entries;
  } finally {
    db.close();
  }
}

async function persistedAttachmentNames(key: string): Promise<string[] | undefined> {
  const entries = await persistedDraftEntries(key);
  return entries?.map((entry) => String(entry.attachment?.name ?? ""));
}

async function putPersistedAttachmentDraft(key: string, files: ReadonlyArray<{ readonly id: string; readonly file: File }>, updatedAt: number): Promise<void> {
  const db = await openAttachmentDraftDatabase();
  try {
    await new Promise<void>((resolve, reject) => {
      const tx = db.transaction("drafts", "readwrite");
      tx.objectStore("drafts").put({
        version: 1,
        updatedAt,
        entries: files.map(({ id, file }) => ({
          attachment: { type: "file", id, name: file.name, mimeType: file.type, sizeBytes: file.size, file, lastModified: file.lastModified },
        })),
      }, JSON.stringify([GOAT2_ENVIRONMENT_ID, key]));
      tx.oncomplete = () => resolve();
      tx.onerror = () => reject(tx.error);
      tx.onabort = () => reject(tx.error);
    });
  } finally {
    db.close();
  }
}

it("uploads image and file, sends them, and resolves the image asset", async () => {
  const { host, client, get } = mount(true, "t-copy");
  await expect.poll(() => get()?.available).toBe(true);
  get().add([new File([new Uint8Array([137, 80, 78, 71])], "image.png", { type: "image/png" }), new File(["hello"], "readme.txt", { type: "text/plain" })]);
  await expect.poll(() => get().attachments.length).toBe(2);
  expect(get().pending).toBe(false);
  expect(get().items[0]?.previewUrl).toMatch(/^blob:/);
  const attachments = get().attachments;
  const result = await client.command({ type: "send_input", threadId: "t-copy", text: "hello", mode: "followup", attachments });
  expect(result.ok).toBe(true);
  expect(host.world.threads["t-copy"]!.lines).toContainEqual(expect.objectContaining({ type: "input.accepted", attachments }));
  const image = attachments.find((item) => item.type === "image")!;
  const asset = await client.command({ type: "create_asset_url", threadId: "t-copy", attachmentId: image.id });
  expect(asset.value?.assetUrl?.relativeUrl).toBe("data:image/png;base64,iVBORw==");
});

it("sends a file from a chat that can address other threads to whichever thread takes the message", async () => {
  const { host, client } = mount(true, "t-copy");
  let staged: ComposerUploads | undefined;
  function Shared() { staged = useComposerAttachmentUploads({ threadId: "t-copy", draftKey: "bot:shared", anyThread: true }); return <span />; }
  const div = document.createElement("div"); document.body.append(div);
  const root = createRoot(div);
  cleanup.push(() => { root.unmount(); div.remove(); });
  root.render(<HostProvider value={{ client, now: () => new Date(), desktop: false, build: null }}><Shared /></HostProvider>);
  await expect.poll(() => staged?.available).toBe(true);
  staged!.add([new File(["boot ok"], "deploy.log", { type: "text/plain" })]);
  await expect.poll(() => staged!.attachments.length).toBe(1);
  const attachments = staged!.attachments;
  const sent = await client.command({ type: "send_input", threadId: "t-attachments", text: "See the log", mode: "followup", attachments });
  expect(sent.ok).toBe(true);
  expect(host.world.threads["t-attachments"]!.lines).toContainEqual(expect.objectContaining({ type: "input.accepted", attachments }));
});

it("does not expose the previous thread's uploads after switching threads, and keeps them for its return (#4259)", async () => {
  const { get, render } = mount(true, "t-copy");
  await expect.poll(() => get()?.available).toBe(true);
  get().add([new File(["x"], "a.txt", { type: "text/plain" })]);
  await expect.poll(() => get().attachments.length).toBe(1);
  const staged = get().attachments;
  render("t-attachments");
  await expect.poll(() => get().items.length).toBe(0);
  expect(get().attachments).toEqual([]);
  render("t-copy");
  await expect.poll(() => get().attachments).toEqual(staged);
  expect(get().items.map((item) => [item.name, item.status])).toEqual([["a.txt", "ready"]]);
});


it("restores a ready file attachment with its draft after a renderer restart, and deletes it after send (#5686)", async () => {
  history.replaceState({}, "", "?fake=composer-attachments");
  const world = demoWorld();
  const open = () => {
    const host = new FakeHost(world, { now: () => new Date().toISOString() });
    host.enableComposerAttachments();
    const client = new HostClient(host, { outbox: memoryStorage(), cache: null, demo: "composer-attachments" });
    const div = document.createElement("div");
    document.body.append(div);
    const root = createRoot(div);
    let current: ComposerUploads | undefined;
    function Harness() { current = useComposerAttachmentUploads({ threadId: "t-copy" }); return <span />; }
    root.render(<HostProvider value={{ client, now: () => new Date(), desktop: false, build: null }}><Harness /></HostProvider>);
    return {
      host,
      client,
      get: () => current!,
      close: () => { root.unmount(); div.remove(); client.close(); },
    };
  };

  let page = open();
  cleanup.push(() => page.close());
  await expect.poll(() => page.get()?.available).toBe(true);
  page.get().add([new File(["hello through restart"], "hello.txt", { type: "text/plain" })]);
  await expect.poll(() => page.get().attachments.length).toBe(1);

  // Process teardown: renderer module state is gone, while the host/workspace and browser-profile storage remain.
  page.close();
  cleanup.pop();
  await __releaseComposerAttachmentDraftsForTests({ releaseUploads: false, clearPersistence: false });
  useAttachmentUploadStore.setState({ uploadsByImageId: {} });

  page = open();
  cleanup.push(() => page.close());
  await expect.poll(() => page.get()?.available).toBe(true);
  await expect.poll(() => page.get().items.map((item) => [item.name, item.status])).toEqual([["hello.txt", "ready"]]);
  expect(page.get().items[0]?.sizeBytes).toBe("hello through restart".length);
  const restored = page.get().attachments;
  expect(restored).toHaveLength(1);
  const sent = await page.client.command({ type: "send_input", threadId: "t-copy", text: "draft back", mode: "followup", attachments: restored });
  expect(sent.ok).toBe(true);
  page.get().clearSent(restored.map((attachment) => attachment.id));
  await expect.poll(() => page.get().items.length).toBe(0);

  page.close();
  cleanup.pop();
  await __releaseComposerAttachmentDraftsForTests({ releaseUploads: false, clearPersistence: false });
  useAttachmentUploadStore.setState({ uploadsByImageId: {} });
  page = open();
  cleanup.push(() => page.close());
  await expect.poll(() => page.get().items.length).toBe(0);
});

it("merges an attachment added while restart restoration is still reading", async () => {
  history.replaceState({}, "", "?fake=composer-attachments");
  const world = demoWorld();
  const open = () => {
    const host = new FakeHost(world, { now: () => new Date().toISOString() });
    host.enableComposerAttachments();
    const client = new HostClient(host, { outbox: memoryStorage(), cache: null, demo: "composer-attachments" });
    const div = document.createElement("div");
    document.body.append(div);
    const root = createRoot(div);
    let current: ComposerUploads | undefined;
    function Harness() { current = useComposerAttachmentUploads({ threadId: "t-copy" }); return <span />; }
    root.render(<HostProvider value={{ client, now: () => new Date(), desktop: false, build: null }}><Harness /></HostProvider>);
    return {
      client,
      get: () => current!,
      close: () => { root.unmount(); div.remove(); client.close(); },
    };
  };

  let page = open();
  cleanup.push(() => page.close());
  await expect.poll(() => page.get()?.available).toBe(true);
  page.get().add([new File(["restored through restart"], "restored.txt", { type: "text/plain" })]);
  await expect.poll(() => page.get().attachments.length).toBe(1);

  page.close();
  cleanup.pop();
  await __releaseComposerAttachmentDraftsForTests({ releaseUploads: false, clearPersistence: false });
  useAttachmentUploadStore.setState({ uploadsByImageId: {} });

  page = open();
  cleanup.push(() => page.close());
  const key = composerAttachmentDraftKey(null, "t-copy");
  readComposerAttachmentDraft(page.client, key);
  const earlyFile = new File(["added during restore"], "early.txt", { type: "text/plain" });
  writeComposerAttachmentDraft(page.client, key, [{
    attachment: { type: "file", id: "early-attachment", name: "early.txt", mimeType: "text/plain", sizeBytes: earlyFile.size, file: earlyFile },
  }]);

  await expect.poll(() => page.get().items.map((item) => item.name).sort()).toEqual(["early.txt", "restored.txt"]);
  await expect.poll(() => page.get().items.map((item) => item.status)).toEqual(["ready", "ready"]);
});

it("adopts an attachment written in a popout before the docked window's next write", async () => {
  const { client, get } = mount(true, "t-copy");
  await expect.poll(() => get()?.available).toBe(true);
  get().add([new File(["main before popout"], "main.txt", { type: "text/plain" })]);
  await expect.poll(() => get().attachments.length).toBe(1);
  const key = composerAttachmentDraftKey(null, "t-copy");
  await expect.poll(() => persistedAttachmentNames(key)).toEqual(["main.txt"]);

  const mainEntry = readComposerAttachmentDraft(client, key)[0]!;
  const popoutFile = new File(["added in popout"], "popout.txt", { type: "text/plain" });
  useAttachmentUploadStore.setState((state) => ({
    uploadsByImageId: {
      ...state.uploadsByImageId,
      "popout-attachment": { status: "ready", environmentId: GOAT2_ENVIRONMENT_ID, attachmentId: "server-popout" },
    },
  }));
  const updatedAt = Date.now() + 1_000;
  await putPersistedAttachmentDraft(key, [
    { id: mainEntry.attachment.id, file: mainEntry.attachment.file! },
    { id: "popout-attachment", file: popoutFile },
  ], updatedAt);
  const otherWindow = new BroadcastChannel("goat2-composer-attachment-drafts");
  cleanup.push(() => otherWindow.close());
  otherWindow.postMessage({ type: "write", environmentId: GOAT2_ENVIRONMENT_ID, key, updatedAt, writer: "other-window" });

  await expect.poll(() => readComposerAttachmentDraft(client, key).map((entry) => entry.attachment.name)).toEqual(["main.txt", "popout.txt"]);
  writeComposerAttachmentDraft(client, key, readComposerAttachmentDraft(client, key));
  await expect.poll(() => persistedAttachmentNames(key)).toEqual(["main.txt", "popout.txt"]);
  await expect.poll(async () => {
    const entries = await persistedDraftEntries(key);
    return entries?.find((entry) => entry.attachment?.name === "popout.txt")?.attachment?.uploadedAttachmentId;
  }).toBe("server-popout");
});

it("finishes an image's upload while the composer is away and shows it ready on return (#4259)", async () => {
  const { client, get, leave, render } = mount(true, "t-copy");
  await expect.poll(() => get()?.available).toBe(true);
  const canvas = new OffscreenCanvas(640, 400);
  canvas.getContext("2d")!.fillRect(0, 0, 640, 400);
  const image = new File([await canvas.convertToBlob({ type: "image/png" })], "away.png", { type: "image/png" });
  get().add([image]);
  // Left in the same task: the image is still being prepared (async), its upload not yet started.
  leave();
  // Away from the composer, the image is prepared and its upload finishes.
  const staged = () => readComposerAttachmentDraft(client, composerAttachmentDraftKey(null, "t-copy"));
  expect(staged()).toHaveLength(1);
  await expect.poll(() => staged()[0]?.preparing === undefined && readAttachmentUpload(staged()[0]!.attachment.id)?.status, { timeout: 10_000 }).toBe("ready");
  render("t-copy");
  await expect.poll(() => get().items.map((item) => [item.name, item.status])).toEqual([["away.png", "ready"]]);
  expect(get().attachments).toHaveLength(1);
});

it("rejects an oversized file with v1's message", async () => {
  const { get } = mount(true, "t-copy");
  await expect.poll(() => get()?.available).toBe(true);
  get().add([new File([new Uint8Array(ATTACHMENT_FILE_MAX_BYTES + 1)], "large.txt", { type: "text/plain" })]);
  await expect.poll(() => get().items[0]?.reason).toBe("'large.txt' exceeds the 50 MB attachment limit.");
});

it("rejects image MIME types outside the upload contract", async () => {
  const { get } = mount(true, "t-copy");
  await expect.poll(() => get()?.available).toBe(true);
  get().add([new File(["x"], "photo.avif", { type: "image/avif" })]);
  await expect.poll(() => get().items[0]?.reason).toBe("'photo.avif' is not a supported image type. Attach GIF, HEIC, HEIF, JPEG, PNG, or WebP images.");
  expect(get().attachments).toEqual([]);
});

it("stages SVG MIME types as files", async () => {
  const { get } = mount(true, "t-copy");
  await expect.poll(() => get()?.available).toBe(true);
  get().add([new File(["<svg/>"], "drawing", { type: "image/svg+xml" })]);
  await expect.poll(() => get().attachments.length).toBe(1);
  expect(get().attachments[0]).toMatchObject({ type: "file", name: "drawing", mimeType: "image/svg+xml" });
});

it("disables attachment uploads after the host refuses them", async () => {
  const { get } = mount(false, "t-copy");
  await expect.poll(() => get()?.available).toBe(true);
  get().add([new File(["x"], "a.txt", { type: "text/plain" })]);
  await expect.poll(() => get().available).toBe(false);
  await expect.poll(() => get().items[0]?.status).toBe("failed");
});

it("uploads in a new-thread draft and start_thread binds the upload to the new thread (C5-36)", async () => {
  const { host, client, get } = mount(true, null);
  await expect.poll(() => get()?.available).toBe(true);
  get().add([new File(["draft"], "draft.txt", { type: "text/plain" })]);
  await expect.poll(() => get().attachments.length).toBe(1);
  const attachments = get().attachments;
  const modelSelection = host.world.threads["t-copy"]!.card.engine.modelSelection;
  const started = await client.command({ type: "start_thread", kind: "user", text: "with a file", modelSelection, attachments });
  expect(started.ok).toBe(true);
  const threadId = (started as { value?: { threadId?: string } }).value!.threadId!;
  expect(host.world.threads[threadId]!.lines).toContainEqual(expect.objectContaining({ type: "input.accepted", attachments }));
  // Bound now: another thread naming the same upload is refused.
  const other = await client.command({ type: "send_input", threadId: "t-copy", text: "steal", mode: "followup", attachments });
  expect(other).toMatchObject({ ok: false, error: { reason: "invalid_request" } });
});

it("enforces the attachment count across repeated add calls", async () => {
  const { get } = mount(false, "t-copy");
  await expect.poll(() => get()?.available).toBe(true);
  get().add(Array.from({ length: 100 }, (_, i) => new File(["x"], `${i}.txt`, { type: "text/plain" })));
  get().add([new File(["x"], "excess.txt", { type: "text/plain" })]);
  await expect.poll(() => get().items.find((item) => item.name === "excess.txt")?.reason).toBe("You can attach up to 100 files per message.");
});

it("enforces the combined image-byte limit across a batch", async () => {
  const { get } = mount(false, "t-copy");
  await expect.poll(() => get()?.available).toBe(true);
  const files = Array.from({ length: 9 }, (_, i) => {
    const file = new File(["x"], `${i}.png`, { type: "image/png" });
    Object.defineProperty(file, "size", { value: 10 * 1024 * 1024 });
    return file;
  });
  get().add(files);
  await expect.poll(() => get().items.find((item) => item.name === "8.png")?.reason).toBe("Images can total at most 80 MB per message.");
});

it("wires V1ThreadComposer picker, previews, removal, sendMessage outbox attachments, and clearSent", async () => {
  history.replaceState({}, "", "?fake=composer-attachments");
  const host = new FakeHost(demoWorld(), { now: () => new Date().toISOString() });
  host.enableComposerAttachments();
  const client = new HostClient(host, { outbox: memoryStorage(), cache: null, demo: "composer-attachments" });
  const div = document.createElement("div");
  document.body.append(div);
  const root = createRoot(div);
  let latest: ComposerUploads | undefined;

  function ComposerHarness() {
    const uploads = useComposerAttachmentUploads({ threadId: "t-copy" });
    latest = uploads;
    return (
      <V1ThreadComposer
        variant="thread"
        attachments={uploads}
        input={<div data-testid="composer-editor" tabIndex={0} />}
        picker={<span>Model</span>}
        send={
          <button
            type="button"
            data-test-send="true"
            disabled={uploads.pending || uploads.hasFailed || uploads.attachments.length === 0}
            onClick={() => {
              if (uploads.pending || uploads.hasFailed) return;
              const sent = uploads.attachments;
              client.sendMessage({ threadId: "t-copy" }, "with upload", "followup", sent);
              uploads.clearSent(sent.map((a) => a.id));
            }}
          >
            Send
          </button>
        }
      />
    );
  }

  root.render(
    <HostProvider value={{ client, now: () => new Date(), desktop: false, build: null }}>
      <ComposerHarness />
    </HostProvider>,
  );
  cleanup.push(() => { root.unmount(); div.remove(); client.close(); });

  await expect.poll(() => latest?.available).toBe(true);
  expect(div.querySelector('[data-planned="attachments"]')).toBeNull();
  const fileInput = div.querySelector<HTMLInputElement>('[data-composer-attach="true"] input[type="file"]')!;
  expect(fileInput).not.toBeNull();

  const dt = new DataTransfer();
  dt.items.add(new File([new Uint8Array([137, 80, 78, 71])], "pic.png", { type: "image/png" }));
  dt.items.add(new File(["drop me"], "drop.txt", { type: "text/plain" }));
  fileInput.files = dt.files;
  fileInput.dispatchEvent(new Event("change", { bubbles: true }));

  await expect.poll(() => latest?.attachments.length).toBe(2);
  expect(div.querySelector('[data-attachment-type="image"] img')?.getAttribute("src")).toMatch(/^blob:/);
  expect(div.querySelector('[data-attachment-type="file"]')?.textContent).toContain("drop.txt");

  // Remove the text file before sending
  div.querySelector<HTMLButtonElement>('button[aria-label="Remove drop.txt"]')!.click();
  await expect.poll(() => latest?.attachments.length).toBe(1);
  expect(div.querySelector('[data-attachment-type="file"]')).toBeNull();

  const expectedAttachments = latest!.attachments;
  div.querySelector<HTMLButtonElement>('[data-test-send="true"]')!.click();
  await expect.poll(() => latest?.items.length).toBe(0);
  await expect.poll(() =>
    host.world.threads["t-copy"]!.lines.some(
      (line) => line.type === "input.accepted" && line.text === "with upload" && line.attachments?.length === 1 && line.attachments[0]?.id === expectedAttachments[0]?.id,
    ),
  ).toBe(true);
});

it("blocks sending while a failed attachment is staged until removed", async () => {
  const { get } = mount(true, "t-copy");
  await expect.poll(() => get()?.available).toBe(true);
  get().add([
    new File(["good"], "good.txt", { type: "text/plain" }),
    new File(["bad"], "bad.avif", { type: "image/avif" }),
  ]);
  await expect.poll(() => get().attachments.length).toBe(1);
  expect(get().pending).toBe(false);
  expect(get().hasFailed).toBe(true);
  const failedItem = get().items.find((item) => item.status === "failed")!;
  expect(failedItem.name).toBe("bad.avif");

  // Removing the failed item clears hasFailed so sending is unblocked with the ready attachment intact.
  get().remove(failedItem.id);
  await expect.poll(() => get().hasFailed).toBe(false);
  expect(get().attachments.length).toBe(1);
});

/** A full-screen Retina screenshot: 3024 x 1964 opaque pixels that PNG cannot shrink, well over the 10 MB image limit. */
async function retinaScreenshot(): Promise<File> {
  const width = 3024;
  const height = 1964;
  const canvas = new OffscreenCanvas(width, height);
  const context = canvas.getContext("2d")!;
  const pixels = context.createImageData(width, height);
  for (let offset = 0; offset < pixels.data.length; offset += 65_536) {
    crypto.getRandomValues(pixels.data.subarray(offset, Math.min(offset + 65_536, pixels.data.length)));
  }
  for (let alpha = 3; alpha < pixels.data.length; alpha += 4) pixels.data[alpha] = 255;
  context.putImageData(pixels, 0, 0);
  const blob = await canvas.convertToBlob({ type: "image/png" });
  return new File([blob], "Screenshot 2026-12-05 at 10.00.00.png", { type: "image/png" });
}

it("attaches a large Retina screenshot fitted to 2000 px and under the image limit, as GOAT 1 does", async () => {
  const { get } = mount(true, "t-copy");
  await expect.poll(() => get()?.available).toBe(true);
  const screenshot = await retinaScreenshot();
  expect(screenshot.size).toBeGreaterThan(ATTACHMENT_IMAGE_MAX_BYTES);
  get().add([screenshot]);
  await expect.poll(() => get().attachments.length, { timeout: 60_000 }).toBe(1);
  const item = get().items[0]!;
  expect(item.reason).toBeUndefined();
  expect(item.status).toBe("ready");
  expect(item.sizeBytes).toBeLessThanOrEqual(ATTACHMENT_IMAGE_MAX_BYTES);
  const bitmap = await createImageBitmap(await (await fetch(item.previewUrl!)).blob());
  expect(Math.max(bitmap.width, bitmap.height)).toBe(2000);
}, 120_000);

it("keeps a small screenshot as it is", async () => {
  const { get } = mount(true, "t-copy");
  await expect.poll(() => get()?.available).toBe(true);
  const canvas = new OffscreenCanvas(640, 400);
  canvas.getContext("2d")!.fillRect(0, 0, 640, 400);
  const small = new File([await canvas.convertToBlob({ type: "image/png" })], "small.png", { type: "image/png" });
  get().add([small]);
  await expect.poll(() => get().attachments.length, { timeout: 30_000 }).toBe(1);
  expect(get().items[0]).toMatchObject({ name: "small.png", mimeType: "image/png", sizeBytes: small.size, status: "ready" });
});

it("fits a dropped PNG whose file type the system left empty, as GOAT 1 normalizes it first", async () => {
  const { get } = mount(true, "t-copy");
  await expect.poll(() => get()?.available).toBe(true);
  const canvas = new OffscreenCanvas(3024, 1964);
  canvas.getContext("2d")!.fillRect(0, 0, 3024, 1964);
  const typeless = new File([await canvas.convertToBlob({ type: "image/png" })], "Screenshot.png", { type: "" });
  get().add([typeless]);
  await expect.poll(() => get().attachments.length, { timeout: 30_000 }).toBe(1);
  const bitmap = await createImageBitmap(await (await fetch(get().items[0]!.previewUrl!)).blob());
  expect(Math.max(bitmap.width, bitmap.height)).toBe(2000);
});

it("separates IndexedDB attachment bytes for two owners of the same new-chat key", async () => {
  const first = mount(true, null, "owner-a");
  await expect.poll(() => first.get()?.available).toBe(true);
  first.get().add([new File(["private A"], "owner-a.txt", { type: "text/plain" })]);
  await expect.poll(() => first.get().attachments.length).toBe(1);
  const { flushDraftPersistence } = await import("./composerDraftIdb.ts");
  await flushDraftPersistence();
  const second = mount(true, null, "owner-b");
  await expect.poll(() => second.get()?.available).toBe(true);
  second.get().add([new File(["private B"], "owner-b.txt", { type: "text/plain" })]);
  await expect.poll(() => second.get().items.some(i => i.status === "ready" && i.name === "owner-b.txt")).toBe(true);
  await flushDraftPersistence();
  expect(second.get().items.map(i => i.name)).toEqual(["owner-b.txt"]);
  expect(first.get().items.map(i => i.name)).toEqual(["owner-a.txt"]);
});
