// @vitest-environment jsdom
import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, expect, it } from "vitest";
import { HostClient } from "../../host/client.ts";
import { HostProvider } from "../../host/HostProvider.tsx";
import type { MemoryFileDocument } from "../../host/memory.ts";
import { memoryStorage } from "../../host/outbox.ts";
import { OfflineTransport } from "../../host/transport.ts";
import { useMemoryFileEdit } from "./useMemoryFileEdit.ts";

(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;
const FILE = { path: "USER.md", content: "Saved", revision: "rev-1" } as MemoryFileDocument;
let root: Root, client: HostClient;
let edit!: ReturnType<typeof useMemoryFileEdit>;
function Page({ node, path }: { node: string | null; path: string }) { edit = useMemoryFileEdit(node, path); return null; }
const open = (node: string | null, path = "USER.md") => act(() => root.render(
  <HostProvider value={{ client, now: () => new Date(), desktop: false, build: null }}><Page key={path + node} node={node} path={path} /></HostProvider>));
const begin = async (node: string | null) => {
  await open(node);
  await act(async () => edit.start("rev-1", "Saved"));
  await act(async () => edit.write("Mine", FILE));
};
beforeEach(() => {
  client = new HostClient(new OfflineTransport(), { outbox: memoryStorage(), cache: null, demo: null });
  root = createRoot(document.createElement("div"));
});
afterEach(() => { act(() => root.unmount()); client.close(); });

it("names a file that was not saved only on the page of its machine", async () => {
  await begin("studio");
  await act(async () => edit.failed({ error: "Full" }, true));
  expect(edit.notSaved).toEqual(["USER.md"]);
  await open(null);
  expect(edit.notSaved).toEqual([]);
  await open("studio", "MEMORY.md");
  expect(edit.notSaved).toEqual(["USER.md"]);
});

it("names no file whose edit was thrown away before its save failed", async () => {
  await begin(null);
  const sent = edit;
  await act(async () => edit.drop());
  await act(async () => sent.failed({ error: "Full" }, true));
  expect(edit.notSaved).toEqual([]);
});

it("lets newer text go on from the save without the problem of an earlier one", async () => {
  await begin(null);
  await act(async () => edit.failed({ error: "Full" }, true));
  const sent = edit;
  await act(async () => edit.write("Mine, and more", FILE));
  expect(edit.problem.error).toBe("Full");
  let stays = false;
  await act(async () => { stays = sent.saved("Mine", "rev-2"); });
  expect(stays).toBe(true);
  expect(edit).toMatchObject({ editing: true, baseRevision: "rev-2", baseContent: "Mine", problem: { error: null }, notSaved: [] });
  expect(edit.edit?.text).toBe("Mine, and more");
  // Back at what is saved now is no edit any more, and the editor stays open.
  await act(async () => edit.drop());
  expect(edit).toMatchObject({ editing: true, baseRevision: "rev-2", baseContent: "Mine" });
});
