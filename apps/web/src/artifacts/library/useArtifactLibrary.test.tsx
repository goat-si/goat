// @vitest-environment jsdom
// The library over several machines as the page's hook reads it: which machines a chosen project is read on, and what
// stays loaded when a machine joins.
import { act } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, expect, it } from "vitest";
import type { MachineRef } from "@goat2/contracts-rs";
import { HostClient } from "../../host/client.ts";
import { demoWorld } from "../../host/demoWorld.ts";
import { FakeHost } from "../../host/fakeHost.ts";
import type { FakeArtifacts } from "../../host/fakeArtifacts.ts";
import { memoryStorage } from "../../host/outbox.ts";
import { setArtifactArchived, useArtifactsFeed } from "../api.ts";
import type { LibraryChoice } from "./libraryModel.ts";
import { useArtifactLibrary, type ArtifactLibrary } from "./useArtifactLibrary.ts";

(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;

const NOW = Date.parse("2026-12-25T00:00:00Z");
const STUDIO: MachineRef = { nodeId: "studio-node", name: "Mac Studio" };
const EVERYTHING: LibraryChoice = { view: "all", query: "", in: "title", kind: "", purpose: "", project: null, machine: "", sort: "updated" };
const titleOf = (_: MachineRef | null, id: string) => ({ here: "Web", there: "Web" })[id] ?? null;
let cleanup: (() => void) | null = null;
afterEach(() => { cleanup?.(); cleanup = null; });

function seed(store: FakeArtifacts, machine: MachineRef | null, count: number, projectId: string) {
  for (let n = 0; n < count; n += 1) store.seed({ machine, title: "Item " + String(n), kind: "markdown", projectId, texts: ["x"], createdAtMs: NOW - (n + 1) * 60_000 });
}

async function probe(seedAll: (store: FakeArtifacts) => void) {
  const host = new FakeHost(demoWorld(), { now: () => new Date(NOW).toISOString() });
  const store = host.enableArtifacts();
  seedAll(store);
  const client = new HostClient(host, { outbox: memoryStorage(), cache: null, demo: "artifacts" });
  const seen: ArtifactLibrary[] = [];
  function Probe({ machines, choice }: { readonly machines: readonly (MachineRef | null)[]; readonly choice: LibraryChoice }) {
    const library = useArtifactLibrary(client, useArtifactsFeed(client), machines, choice, titleOf);
    seen.push(library);
    return null;
  }
  const root = createRoot(document.createElement("div"));
  const flush = async () => {
    // discipline-allow: test-fixed-sleep zero-delay yield so the fake host's queued frames reach React, no fake child
    for (let i = 0; i < 15; i += 1) await act(async () => { await new Promise((resolve) => setTimeout(resolve, 0)); });
  };
  cleanup = () => { act(() => root.unmount()); client.close(); };
  return {
    seen, flush, store, client,
    last: () => seen.at(-1)!,
    show: async (machines: readonly (MachineRef | null)[], choice: LibraryChoice = EVERYTHING) => { act(() => root.render(<Probe machines={machines} choice={choice} />)); await flush(); },
  };
}

it("reads a chosen project on every machine that has it, whichever machine it was chosen on", async () => {
  const h = await probe((store) => { seed(store, null, 2, "here"); seed(store, STUDIO, 4, "there"); });
  await h.show([null, STUDIO], { ...EVERYTHING, machine: "studio-node" });
  const web = h.last().counts!.projects.find((one) => one.title === "Web")!;
  expect([web.count, web.ids]).toEqual([4, { local: "here", "studio-node": "there" }]);
  // Chosen before the other machine had counted: the choice names one id only.
  await h.show([null, STUDIO], { ...EVERYTHING, project: { key: web.key, title: web.title, ids: { "studio-node": "there" } } });
  expect(h.last().rows).toHaveLength(6);
  expect(h.last().counts?.total).toBe(6);
});

it("offers a project in the archive when everything in it is archived", async () => {
  const h = await probe((store) => { seed(store, null, 1, "here"); });
  const [artifact] = (h.store.command({ type: "artifact_query" }, "") as unknown as { value: { artifactQuery: { items: { artifactId: string }[] } } }).value.artifactQuery.items;
  h.store.command({ type: "artifact_set_archived", artifactId: artifact!.artifactId, archived: true }, "");
  await h.show([null], { ...EVERYTHING, view: "archived" });
  expect(h.last().counts?.projects.map((one) => [one.title, one.count, one.ids])).toEqual([["Web", 1, { local: "here" }]]);
});

it("keeps one project over two machines when everything in it is archived on one of them", async () => {
  const h = await probe((store) => { seed(store, null, 2, "here"); seed(store, STUDIO, 1, "there"); });
  const read = (machine?: MachineRef) => (h.store.command({ type: "artifact_query", ...(machine ? { machine } : {}) }, "") as unknown as { value: { artifactQuery: { items: { artifactId: string }[] } } }).value.artifactQuery.items;
  h.store.command({ type: "artifact_set_archived", artifactId: read()[0]!.artifactId, archived: true }, "");
  // The demo host answers for another machine after a delay of its own, so this one is archived through the client.
  await h.show([null, STUDIO]);
  await act(async () => { await setArtifactArchived(h.client, { machine: STUDIO, artifactId: h.last().rows.find((row) => row.machine !== null)!.artifact.artifactId }, true); });
  // Without the machine its counts are let go, so they are read anew after the archive.
  await h.show([null]);
  await h.show([null, STUDIO], { ...EVERYTHING, view: "archived" });
  expect(h.last().counts?.projects.map((one) => [one.title, one.count, one.ids])).toEqual([["Web", 2, { local: "here", "studio-node": "there" }]]);
});

it("keeps the pages it has read when a machine joins", async () => {
  const h = await probe((store) => { seed(store, null, 130, "here"); seed(store, STUDIO, 1, "there"); });
  await h.show([null]);
  act(() => h.last().loadMore());
  await h.flush();
  expect(h.last().rows).toHaveLength(80);
  h.seen.length = 0;
  await h.show([null, STUDIO]);
  expect(Math.min(...h.seen.map((library) => library.rows.length))).toBe(80);
  expect(h.last().rows).toHaveLength(81);
});
