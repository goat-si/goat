import assert from "node:assert/strict";
import { test } from "node:test";
import { IPC_CHANNELS } from "../ipcChannels.ts";
import { announceSavedDownloads } from "./savedDownloads.ts";

function download(state: string, path: string, destroyed = false) {
  const sent: unknown[] = [];
  let will: ((event: unknown, item: never, contents: never) => void) | undefined;
  announceSavedDownloads({ on: (_name, listener) => { will = listener as typeof will; } });
  const item = {
    getURL: () => "blob:goat/1",
    getSavePath: () => path,
    once: (_name: "done", done: (event: unknown, state: string) => void) => done({}, state),
  };
  const contents = { isDestroyed: () => destroyed, send: (...args: unknown[]) => { sent.push(args); } };
  will?.({}, item as never, contents as never);
  return sent;
}

test("only a file that was written is announced, to a window that is still there", () => {
  assert.deepEqual(download("completed", "/Users/me/Desktop/서약서.hwp"), [
    [IPC_CHANNELS.DOWNLOAD_SAVED, { url: "blob:goat/1", path: "/Users/me/Desktop/서약서.hwp" }],
  ]);
  assert.deepEqual(download("cancelled", ""), []);
  assert.deepEqual(download("interrupted", "/Users/me/x"), []);
  assert.deepEqual(download("completed", "/Users/me/x", true), []);
});
