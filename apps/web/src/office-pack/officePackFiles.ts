// The engine worker's side of a pack. An engine asks for its WebAssembly or a font by name (vite-plugin-office-packs.ts sends the
// request here) and gets a blob: URL of bytes that were checked against the signed lock just before. A name that was not
// prepared throws: there is no bundled copy and no request to fall back to.
import { PreviewError } from "../office/previewFailure.ts";
import { officePackFile } from "./officePacks.ts";
import { verifiedPackBytes } from "./officePackStore.ts";

export type OfficePackBlobs = Readonly<Record<string, Blob>>;

const urls = new Map<string, string>();
const pending = new Map<string, Promise<void>>();
let blobs: OfficePackBlobs = {};
let damaged: PreviewError | undefined;

(globalThis as { __goatOfficePackUrl?: (name: string) => URL }).__goatOfficePackUrl = (name) => {
  const url = urls.get(name);
  if (url === undefined) throw new Error(`Office viewer file ${name} was not prepared`);
  return new URL(url);
};

/** Hands the worker the pack's files. Nothing is read until an engine or a document needs it. */
export function useOfficePack(files: OfficePackBlobs): void {
  blobs = files;
}

function damage(): PreviewError {
  damaged = new PreviewError({ code: "office-pack-damaged" });
  return damaged;
}

/**
 * Throws when a pack file turned out wrong. The engines treat a font that fails to load as a font they do not have and draw
 * without it, so each worker asks here after every call instead of relying on the error to reach the page.
 */
export function assertOfficePackIntact(): void {
  if (damaged) throw damaged;
}

/** One file's bytes, checked against the lock. */
export async function officePackBytes(name: string): Promise<Uint8Array<ArrayBuffer>> {
  const blob = blobs[name];
  if (!blob) throw damage();
  // Hash the very bytes the engine gets: the stored file could change between a check and a second read.
  const bytes = await verifiedPackBytes(officePackFile(name), blob).catch(() => undefined);
  if (!bytes) throw damage();
  return bytes;
}

async function prepare(name: string): Promise<void> {
  const bytes = await officePackBytes(name);
  const type = name.endsWith(".wasm") ? "application/wasm" : "application/octet-stream";
  urls.set(name, URL.createObjectURL(new Blob([bytes], { type })));
}

export async function prepareOfficePackFiles(names: readonly string[]): Promise<void> {
  await Promise.all(
    names.map((name) => {
      const running = pending.get(name) ?? prepare(name);
      pending.set(name, running);
      return running;
    }),
  );
}

/** Prepares a font when the pack has it. Faces outside the pack (the small Latin set) ship with the app. */
export async function prepareOfficePackFont(file: string): Promise<void> {
  if (file in blobs) await prepareOfficePackFiles([file]);
}
