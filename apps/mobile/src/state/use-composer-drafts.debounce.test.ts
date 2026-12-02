import { expect, it } from "@effect/vitest";
import { onTestFinished, vi } from "vite-plus/test";

const draftFileMocks = vi.hoisted(() => {
  let document = JSON.stringify({ schemaVersion: 1, drafts: {} });
  const writes: string[] = [];

  return {
    getDocument: () => document,
    getWrites: (): ReadonlyArray<string> => writes,
    reset() {
      document = JSON.stringify({ schemaVersion: 1, drafts: {} });
      writes.length = 0;
    },
    Directory: class {
      create() {}

      list() {
        return [];
      }
    },
    File: class {
      exists = true;
      parentDirectory = null;

      create() {}

      moveSync() {}

      async text() {
        return document;
      }

      write(value: string) {
        document = value;
        writes.push(value);
      }
    },
  };
});

vi.mock("expo-file-system", () => ({
  Directory: draftFileMocks.Directory,
  File: draftFileMocks.File,
  Paths: { document: { uri: "file:///documents" } },
}));
vi.mock("../lib/uuid", () => ({ uuidv4: () => "uuid", randomHex: () => "0000" }));
vi.mock("./assets", () => ({ assetEnvironment: {} }));
vi.mock("./attachments", () => ({ attachmentEnvironment: {} }));
vi.mock("./session", () => ({ environmentSession: {} }));
vi.mock("@goat/client-runtime/state/runtime", () => ({
  createEnvironmentRpcCommand: () => Symbol("rpc-command"),
  executeAtomQuery: () => {
    throw new Error("Unexpected network query");
  },
  runAtomCommand: () => {
    throw new Error("Unexpected network command");
  },
  squashAtomCommandFailure: (result: { readonly error: unknown }) => result.error,
}));

import { appAtomRegistry } from "./atom-registry";
import {
  composerDraftsAtom,
  flushComposerDrafts,
  resetComposerDraftsLoadState,
  setComposerDraftText,
} from "./use-composer-drafts";

it("coalesces rapid typing edits within 500ms into a single disk write", async () => {
  vi.useFakeTimers();
  draftFileMocks.reset();
  onTestFinished(() => {
    vi.useRealTimers();
    resetComposerDraftsLoadState();
    appAtomRegistry.set(composerDraftsAtom, {});
    draftFileMocks.reset();
  });

  const draftKey = "environment-1:thread-1";
  setComposerDraftText(draftKey, "h");
  await vi.advanceTimersByTimeAsync(250);
  setComposerDraftText(draftKey, "he");
  await vi.advanceTimersByTimeAsync(250);
  setComposerDraftText(draftKey, "hel");
  await vi.advanceTimersByTimeAsync(499);

  expect(draftFileMocks.getWrites()).toHaveLength(0);

  await vi.advanceTimersByTimeAsync(1);
  expect(draftFileMocks.getWrites()).toHaveLength(1);
  expect(JSON.parse(draftFileMocks.getDocument())).toMatchObject({
    drafts: { [draftKey]: { text: "hel" } },
  });

  // Flush still lands pending edits immediately without waiting for the 500ms debounce.
  setComposerDraftText(draftKey, "hello");
  await flushComposerDrafts();
  expect(draftFileMocks.getWrites()).toHaveLength(2);
  expect(JSON.parse(draftFileMocks.getDocument())).toMatchObject({
    drafts: { [draftKey]: { text: "hello" } },
  });
});
