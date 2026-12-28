// The on-demand pack in a real browser: private storage, the pack worker and the engine workers together.
import JSZip from "jszip";
import { act } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, describe, expect, it, vi } from "vitest";
import "../app.css";
import "../index.css";
import { OfficeFilePreview } from "../components/files/OfficeFilePreview.tsx";
import { V1I18n } from "../i18n.tsx";
import { officePackFile, officePackFiles } from "./officePacks.ts";
import { createOfficePackSession, officePackSession } from "./officePackSession.ts";
import { verifiedPackBytes } from "./officePackStore.ts";

(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;

let cleanup: (() => void) | null = null;
afterEach(() => {
  cleanup?.();
  cleanup = null;
});

async function wordFile(text: string): Promise<string> {
  const zip = new JSZip();
  const head = '<?xml version="1.0" encoding="UTF-8"?>';
  zip.file(
    "[Content_Types].xml",
    head +
      '<Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types"><Default Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml"/><Override PartName="/word/document.xml" ContentType="application/vnd.openxmlformats-officedocument.wordprocessingml.document.main+xml"/></Types>',
  );
  zip.file(
    "_rels/.rels",
    head +
      '<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/officeDocument" Target="word/document.xml"/></Relationships>',
  );
  zip.file(
    "word/document.xml",
    head +
      `<w:document xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main"><w:body><w:p><w:r><w:t>${text}</w:t></w:r></w:p><w:sectPr><w:pgSz w:w="12240" w:h="15840"/></w:sectPr></w:body></w:document>`,
  );
  return URL.createObjectURL(await zip.generateAsync({ type: "blob" }));
}

function open(src: string, name = "note.docx"): HTMLElement {
  cleanup?.();
  const container = document.createElement("div");
  container.style.cssText = "display:flex;flex-direction:column;width:800px;height:600px";
  document.body.append(container);
  const root = createRoot(container);
  act(() =>
    root.render(
      <V1I18n>
        <OfficeFilePreview src={src} name={name} kind="docx" />
      </V1I18n>,
    ),
  );
  cleanup = () => {
    act(() => root.unmount());
    container.remove();
  };
  return container;
}

const realWorker = () => new Worker(new URL("./officePack.worker.ts", import.meta.url), { type: "module" });

/** The real worker, with a fault put in before it starts. */
function faultyWorker(fault: string): () => Worker {
  const script = (source: string) => URL.createObjectURL(new Blob([source], { type: "text/javascript" }));
  // Not written as new URL("...", import.meta.url): Vite would turn that into a file address instead of the script.
  const worker = import.meta.url.replace(/[^/]*$/, "officePack.worker.ts?worker_file&type=module");
  // A script from a blob has no address of its own that a path could be resolved against.
  const paths = `const { fetch } = self; self.fetch = (path, init) => fetch(new URL(path, "${location.origin}"), init);`;
  const source = script(`import "${script(paths + fault)}"; import "${worker}";`);
  return () => new Worker(source, { type: "module" });
}

const packFolder = async () => (await navigator.storage.getDirectory()).getDirectoryHandle("office-packs", { create: true });
const text = (container: HTMLElement) => container.textContent ?? "";

describe("Office viewer pack in the browser", () => {
  it("does not download the viewer for a file that is not a document", async () => {
    const container = open(URL.createObjectURL(new Blob(["just text, renamed"])));
    await expect.poll(() => text(container), { timeout: 15_000 }).toContain("No preview for this file");
    const names: string[] = [];
    for await (const name of (await packFolder() as unknown as { keys(): AsyncIterable<string> }).keys()) names.push(name);
    expect(names).toEqual([]);
  }, 30_000);

  it("keeps the pack, refuses a changed engine file, and repairs it on retry", async () => {
    const src = await wordFile("Pack check \uD55C\uAE00");
    let container = open(src);
    await expect.poll(() => text(container), { timeout: 60_000 }).toContain("Pack check");
    const folder = await packFolder();
    for (const file of officePackFiles("office")) {
      expect((await (await folder.getFileHandle(file.sha256)).getFile()).size, file.name).toBe(file.bytes);
    }

    // Same size, one byte different: only the hash can tell. If an engine loaded from anywhere else, the document would open.
    const engine = await folder.getFileHandle(officePackFile("docx_edit_bg.wasm").sha256);
    const writable = await engine.createWritable({ keepExistingData: true });
    await writable.write({ type: "write", position: 5_000_000, data: new Uint8Array([1, 2, 3, 4]) });
    await writable.close();
    container = open(src);
    await expect.poll(() => text(container), { timeout: 30_000 }).toContain("Could not get the document viewer");
    expect(container.querySelector("canvas")).toBeNull();

    const retry = [...container.querySelectorAll("button")].find((button) => button.textContent === "Try again");
    act(() => retry?.click());
    await expect.poll(() => text(container), { timeout: 60_000 }).toContain("Pack check");
  }, 150_000);

  it("reports a changed font instead of drawing the text without it, and repairs it on retry", async () => {
    const src = await wordFile("Font check \uD55C\uAE00");
    let container = open(src);
    await expect.poll(() => text(container), { timeout: 60_000 }).toContain("Font check");
    const folder = await packFolder();
    const fonts = officePackFiles("office").filter((file) => !file.name.endsWith(".wasm"));
    expect(fonts.length).toBeGreaterThan(0);
    for (const font of fonts) {
      const handle = await folder.getFileHandle(font.sha256);
      const writable = await handle.createWritable({ keepExistingData: true });
      await writable.write({ type: "write", position: 1_000_000, data: new Uint8Array([1, 2, 3, 4]) });
      await writable.close();
    }
    container = open(src);
    await expect.poll(() => text(container), { timeout: 30_000 }).toContain("Could not get the document viewer");
    const retry = [...container.querySelectorAll("button")].find((button) => button.textContent === "Try again");
    act(() => retry?.click());
    await expect.poll(() => text(container), { timeout: 60_000 }).toContain("Font check");
  }, 150_000);

  it("shows progress and Cancel while another window downloads", async () => {
    const src = await wordFile("Second window");
    let release = () => {};
    const held = new Promise<void>((resolve) => {
      release = resolve;
    });
    await new Promise<void>((started) => {
      void navigator.locks.request("goat-office-packs", () => {
        started();
        return held;
      });
    });
    const [file] = officePackFiles("office");
    await (await packFolder()).removeEntry(file!.sha256);
    // Makes this page look at the folder again, as a new window does.
    officePackSession("office").reportDamaged();
    const container = open(src);
    await expect.poll(() => text(container), { timeout: 15_000 }).toContain("Could not get the document viewer");
    const press = (label: string) =>
      act(() => [...container.querySelectorAll("button")].find((button) => button.textContent === label)?.click());
    press("Try again");
    await expect.poll(() => text(container), { timeout: 10_000 }).toContain("Downloading the document viewer");
    press("Cancel");
    await expect.poll(() => text(container)).toContain("Download stopped");
    release();
    press("Download");
    await expect.poll(() => text(container), { timeout: 60_000 }).toContain("Second window");
  }, 120_000);

  it("ends a worker that is blocked while it writes, and frees its lock and its file for the others", async () => {
    const files = officePackFiles("office");
    const [file] = files;
    const folder = await packFolder();
    await folder.removeEntry(file!.sha256).catch(() => undefined);
    // The real worker, in a write that leaves wrong bytes and never returns: it holds the lock and an open part file, and no timer of
    // its own can run any more.
    const blocked = faultyWorker(`
      const { write } = FileSystemSyncAccessHandle.prototype;
      FileSystemSyncAccessHandle.prototype.write = function (bytes, options) {
        if (bytes.length === 0) return write.call(this, bytes, options);
        write.call(this, new Uint8Array(1000).fill(7), { at: 0 });
        for (;;);
      };`);
    let starts = 0;
    const first = createOfficePackSession("office", () => (starts++ === 0 ? blocked() : realWorker()), { working: 3_000, waiting: 5_000 });
    first.subscribe(() => undefined);
    await expect.poll(() => first.snapshot().status, { timeout: 5_000 }).toBe("downloading");
    const second = createOfficePackSession("office", realWorker);
    second.subscribe(() => undefined);
    await expect.poll(() => first.snapshot(), { timeout: 10_000 }).toEqual({ status: "error", code: "office-pack-interrupted" });

    // The waiting window takes over, and the wrong part is found by its hash.
    await expect.poll(() => second.snapshot(), { timeout: 30_000 }).toEqual({ status: "error", code: "office-pack-damaged" });
    second.retry();
    first.retry();
    for (const session of [first, second]) {
      await expect.poll(() => session.snapshot().status, { timeout: 60_000 }).toBe("ready");
      const snapshot = session.snapshot();
      if (snapshot.status !== "ready") throw new Error("not ready");
      expect(await verifiedPackBytes(file!, snapshot.files[file!.name]!)).toBeDefined();
      // The window that froze does without the folder although the lock is free again.
      expect(snapshot.saved).toBe(session === second);
    }
  }, 120_000);

  it("opens from memory when the lock of an ended worker is still held", async () => {
    let release = () => {};
    await new Promise<void>((started) => {
      void navigator.locks.request("goat-office-packs", () => {
        started();
        return new Promise<void>((resolve) => {
          release = resolve;
        });
      });
    });
    const others = new BroadcastChannel("goat-office-packs");
    try {
      let starts = 0;
      const silent = URL.createObjectURL(new Blob([""], { type: "text/javascript" }));
      const session = createOfficePackSession("office", () => (starts++ === 0 ? new Worker(silent) : realWorker()), { working: 2_000, waiting: 3_000 });
      session.subscribe(() => undefined);
      await expect.poll(() => session.snapshot().status, { timeout: 10_000 }).toBe("error");
      const told = vi.fn();
      others.addEventListener("message", told);
      session.retry();
      await expect.poll(() => session.snapshot(), { timeout: 60_000 }).toMatchObject({ status: "ready", saved: false });
      // It does not have the lock, so it must not keep the windows waiting that wait for the one who has it.
      expect(told).not.toHaveBeenCalled();
    } finally {
      others.close();
      release();
    }
  }, 90_000);

  it("does not cut off a window that waits for a slow download", async () => {
    let release = () => {};
    await new Promise<void>((started) => {
      void navigator.locks.request("goat-office-packs", () => {
        started();
        return new Promise<void>((resolve) => {
          release = resolve;
        });
      });
    });
    const moves = new BroadcastChannel("goat-office-packs");
    const moving = setInterval(() => moves.postMessage(null), 2_500);
    const session = createOfficePackSession("office", realWorker, { working: 1_500, waiting: 4_000 });
    const seen: string[] = [];
    const start = performance.now();
    session.subscribe(() => seen.push(session.snapshot().status));
    try {
      await expect.poll(() => performance.now() - start, { timeout: 10_000 }).toBeGreaterThan(6_000);
      expect(seen).not.toContain("error");
    } finally {
      clearInterval(moving);
      moves.close();
      release();
    }
    await expect.poll(() => session.snapshot().status, { timeout: 60_000 }).toBe("ready");
  }, 90_000);
});
