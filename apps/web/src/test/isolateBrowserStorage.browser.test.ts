// What one browser test file keeps in localStorage or the private file storage must not reach the next one. The setup file is
// loaded again here, as the next file does.
import { expect, it, vi } from "vitest";

const HOLD_FILE = `
  self.onmessage = async () => {
    const folder = await (await navigator.storage.getDirectory()).getDirectoryHandle("left-over", { create: true });
    const handle = await (await folder.getFileHandle("file", { create: true })).createSyncAccessHandle();
    handle.write(new Uint8Array([1, 2, 3]), { at: 0 });
    self.postMessage("held");
  };`;

async function storedNames(): Promise<string[]> {
  const root = await navigator.storage.getDirectory();
  const names: string[] = [];
  for await (const name of (root as unknown as { keys(): AsyncIterable<string> }).keys()) names.push(name);
  return names;
}

it("gives the next test file empty localStorage and private file storage, also when a worker still holds a stored file", async () => {
  localStorage.setItem("left-over", "1");
  const source = URL.createObjectURL(new Blob([HOLD_FILE], { type: "text/javascript" }));
  const worker = new Worker(source);
  const remove = vi.spyOn(FileSystemDirectoryHandle.prototype, "removeEntry");
  try {
    const held = new Promise((resolve) => worker.addEventListener("message", resolve, { once: true }));
    worker.postMessage(null);
    await held;
    expect(await storedNames()).toEqual(["left-over"]);

    let loaded = false;
    const next = import(/* @vite-ignore */ new URL("./isolateBrowserStorage.ts?next-file", import.meta.url).href).then(() => {
      loaded = true;
    });
    // The second try shows that the first one was refused.
    await expect.poll(() => remove.mock.calls.length, { timeout: 10_000 }).toBeGreaterThan(1);
    expect(loaded).toBe(false);
    worker.terminate();
    await next;

    expect(await storedNames()).toEqual([]);
    expect(localStorage.length).toBe(0);
  } finally {
    remove.mockRestore();
    worker.terminate();
    URL.revokeObjectURL(source);
  }
}, 30_000);
