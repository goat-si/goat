// @vitest-environment jsdom
import { act } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, describe, expect, it, vi } from "vitest";
import type { MachineRef } from "@goat2/contracts-rs";
import { HostClient } from "../../host/client.ts";
import { demoWorld } from "../../host/demoWorld.ts";
import { FakeHost } from "../../host/fakeHost.ts";
import type { FakeArtifacts } from "../../host/fakeArtifacts.ts";
import { HostProvider } from "../../host/HostProvider.tsx";
import { memoryStorage } from "../../host/outbox.ts";
import type { ClientFrame, HostFrame } from "../../host/wire.ts";
import { setWebLocaleForTest } from "../../i18n/index.ts";
import * as surfaces from "../../surfaces.ts";
import { ArtifactsMode } from "../ArtifactsMode.tsx";
import { clearLibraryFilters, setLibraryState } from "./libraryState.ts";

(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;
window.matchMedia ??= ((query: string) => ({ matches: false, media: query, addEventListener() {}, removeEventListener() {}, addListener() {}, removeListener() {} })) as never;
globalThis.ResizeObserver ??= class { observe() {} unobserve() {} disconnect() {} } as never;

const NOW = Date.parse("2026-12-25T00:00:00Z");
let cleanup: (() => void) | null = null;
afterEach(() => { cleanup?.(); cleanup = null; clearLibraryFilters(); setLibraryState({ view: "all" }); setWebLocaleForTest(null); window.localStorage.clear(); vi.useRealTimers(); });

function seedMany(store: FakeArtifacts, count: number, machine: MachineRef | null = null) {
  for (let n = 0; n < count; n += 1) store.seed({ machine, title: "Report " + String(n).padStart(3, "0"), kind: n % 2 ? "markdown" : "html", purpose: n % 3 ? "report" : "plan", projectId: "p" + String(n % 2), texts: ["Body " + String(n)], createdAtMs: NOW - (n + 1) * 60_000 });
}

async function open(seed: (store: FakeArtifacts) => void, { library = true, refuse, indexing = false }: { readonly library?: boolean; readonly refuse?: string; readonly indexing?: boolean } = {}) {
  setWebLocaleForTest("en");
  const host = new FakeHost(demoWorld(), { now: () => new Date(NOW).toISOString() });
  const store = host.enableArtifacts();
  seed(store);
  const asked: Array<Record<string, unknown>> = [];
  const real = store.command.bind(store);
  store.command = (frame, origin) => {
    if (frame.type.startsWith("artifact_")) asked.push(frame);
    if (refuse && frame.type === refuse) return { ok: false, code: "unavailable", reason: "timeout", message: "The store did not answer." };
    const answer = real(frame, origin);
    if (!indexing || frame.type !== "artifact_facets" || frame.in !== "content" || !answer || !("ok" in answer) || !answer.ok) return answer;
    return { ok: true, value: { artifactFacets: { ...(answer.value as { artifactFacets: object }).artifactFacets, indexing: true } } };
  };
  if (!library) {
    const onFrame = host.onFrame.bind(host);
    host.onFrame = (cb) => onFrame((frame: HostFrame) => cb(frame.type === "host_status" ? { ...frame, artifactLibrary: false, remoteArtifactLibrary: false } as HostFrame : frame));
  }
  const sent: ClientFrame[] = [];
  const client = new HostClient(host, { outbox: memoryStorage(), cache: null, demo: "artifacts" });
  const container = document.createElement("div");
  document.body.appendChild(container);
  const root = createRoot(container);
  await act(async () => {
    root.render(
      <HostProvider value={{ client, now: () => new Date(NOW), desktop: false, build: null }}>
        <ArtifactsMode top={null} rail={null} projectTitle={(_, id) => ({ p0: "Web", p1: "Host" })[id] ?? null} now={() => new Date(NOW)} />
      </HostProvider>,
    );
  });
  cleanup = () => { act(() => root.unmount()); container.remove(); client.close(); };
  // discipline-allow: test-fixed-sleep zero-delay yield so the fake host's queued frames reach React, no fake child
  const flush = async () => { for (let i = 0; i < 15; i += 1) await act(async () => { await Promise.resolve(); await new Promise((resolve) => setTimeout(resolve, 0)); }); };
  await flush();
  const find = <T extends HTMLElement>(selector: string) => container.querySelector<T>(selector);
  return {
    container, store, asked, sent, flush, find,
    rows: () => [...container.querySelectorAll("[data-artifact-row] .library-entry-name")].map((el) => el.textContent),
    choices: () => Object.fromEntries([...container.querySelectorAll<HTMLElement>("[data-library-choice]")].map((el) => [el.dataset.libraryChoice, el.querySelector(".library-choice-count")?.textContent])),
    count: () => find("[data-artifacts-count]")?.textContent,
    click: async (selector: string) => { act(() => { const el = find(selector); if (!el) throw new Error("nothing at " + selector); el.click(); }); await flush(); },
    key: async (key: string) => { act(() => { document.activeElement?.dispatchEvent(new KeyboardEvent("keydown", { key, bubbles: true, cancelable: true })); }); await flush(); },
  };
}

describe("the Artifacts page", () => {
  it("archives with the keyboard, offers the way back, and finds it in the archive", async () => {
    const h = await open((store) => seedMany(store, 5));
    act(() => h.find("[data-library-current] button")!.focus());
    await h.key("ArrowRight");
    expect((document.activeElement as HTMLElement).textContent).toContain("Report 001");
    await h.key("e");
    expect(h.rows()).not.toContain("Report 001");
    expect(h.find("[data-library-archived]")?.textContent).toBe("Archived: 1");
    await h.click("[data-library-undo]");
    expect(h.rows()).toContain("Report 001");
    await h.click('[data-library-choice="view:archived"]');
    expect(h.find("[data-library-empty]")?.textContent).toContain("The archive is empty.");
  });

  it("keeps a selection through a search and drops it with the view, so no action reaches what another view showed", async () => {
    const h = await open((store) => seedMany(store, 5));
    act(() => h.find("[data-library-current] button")!.focus());
    await h.key("x");
    expect(h.find("[data-library-selected]")?.textContent).toBe("Selected: 1");
    act(() => setLibraryState({ query: "004" }));
    await h.flush();
    expect(h.find("[data-library-selected]")?.textContent).toBe("Selected: 1");
    await h.click('[data-library-choice="view:starred"]');
    expect(h.find("[data-library-selected]")?.textContent ?? "Selected: 0").toBe("Selected: 0");
  });

  it("still marks the chosen project once everything in it is archived", async () => {
    const h = await open((store) => {
      seedMany(store, 4);
      const { items } = (store.command({ type: "artifact_query", projectId: "p0" }, "") as unknown as { value: { artifactQuery: { items: { artifactId: string }[] } } }).value.artifactQuery;
      for (const { artifactId } of items) store.command({ type: "artifact_set_archived", artifactId, archived: true }, "");
    });
    // As it was chosen while it still had other artifacts.
    act(() => setLibraryState({ view: "archived", project: { key: "Web", title: "Web", ids: { local: "p0" } } }));
    await h.flush();
    expect(h.rows()).toHaveLength(2);
    const web = [...h.container.querySelectorAll('[data-library-choice^="project:"]')].filter((el) => el.textContent?.startsWith("Web"));
    expect(web.map((el) => [el.querySelector(".library-choice-count")?.textContent, el.getAttribute("aria-pressed")])).toEqual([["2", "true"]]);
  });

  it("deletes a selected artifact in the version it has by then", async () => {
    const h = await open((store) => seedMany(store, 2));
    act(() => h.find("[data-library-current] button")!.focus());
    await h.key("x");
    expect(h.find("[data-library-current] button")?.getAttribute("aria-pressed")).toBe("true");
    const id = h.find("[data-library-current] button")!.dataset.artifactRow!;
    h.store.command({ type: "artifact_update", clientRequestId: "u", artifactId: id, expectedVersion: 1, text: "newer" }, "");
    await h.flush();
    vi.spyOn(surfaces, "confirmDialog").mockResolvedValue(true);
    await h.click("[data-artifacts-bulk-delete]");
    expect(h.asked.findLast((f) => f.type === "artifact_delete")).toMatchObject({ artifactId: id, expectedVersion: 2 });
    vi.restoreAllMocks();
  });

  it("changes a purpose from the item's menu, and back to automatic", async () => {
    const h = await open((store) => seedMany(store, 1));
    const choose = async (value: string) => {
      const select = h.find<HTMLSelectElement>("[data-artifact-purpose]")!;
      act(() => { Object.getOwnPropertyDescriptor(HTMLSelectElement.prototype, "value")?.set?.call(select, value); select.dispatchEvent(new Event("change", { bubbles: true })); });
      await h.flush();
    };
    await choose("design");
    expect(h.asked.findLast((f) => f.type === "artifact_set_purpose")).toMatchObject({ purpose: "design" });
    expect(h.find(".library-entry-meta")?.textContent).toContain("Design");
    await choose("");
    expect(h.asked.findLast((f) => f.type === "artifact_set_purpose")).toMatchObject({ purpose: null });
  });

  const searchContents = async (h: Awaited<ReturnType<typeof open>>, query: string) => {
    act(() => { const select = h.find<HTMLSelectElement>("[data-library-search-in]")!; Object.getOwnPropertyDescriptor(HTMLSelectElement.prototype, "value")?.set?.call(select, "content"); select.dispatchEvent(new Event("change", { bubbles: true })); });
    act(() => setLibraryState({ query, typed: query }));
    await h.flush();
  };

  it("searches contents on request, and says when nothing contains the words or older ones are not indexed yet", async () => {
    const h = await open((store) => seedMany(store, 5), { indexing: true });
    act(() => setLibraryState({ query: "body 3", typed: "body 3" }));
    await h.flush();
    expect(h.find("[data-library-empty]")?.textContent).toContain("No artifact title matches");
    await searchContents(h, "body 3");
    expect(h.rows()).toEqual(["Report 003"]);
    expect(h.count()).toBe("1");
    // The list is there, so the reason waits behind the mark.
    expect(document.querySelector("[data-library-indexing]")).toBeNull();
    await h.click("[data-library-notices]");
    const indexing = document.querySelector<HTMLElement>("[data-library-notices-popup] [data-library-indexing]");
    expect(indexing?.textContent).toContain("still being indexed");
    const before = h.asked.filter((f) => f.type === "artifact_query").length;
    act(() => indexing!.querySelector("button")!.click());
    await h.flush();
    expect(h.asked.filter((f) => f.type === "artifact_query").length).toBe(before + 1);
    await searchContents(h, "nowhere");
    expect(h.find("[data-library-empty]")?.textContent).toContain("No artifact contains “nowhere”.");
  });

  it("does not pass off title matches as contents on a host without the library", async () => {
    const h = await open((store) => seedMany(store, 5), { library: false });
    await searchContents(h, "report");
    expect(h.rows()).toEqual([]);
    expect(h.find("[data-library-unsearched]")?.textContent).toContain("Contents can't be searched");
    expect(h.find("[data-library-limited]")).toBeNull();
  });

  it("browses a host without the library from its list, and says how far that goes", async () => {
    const h = await open((store) => seedMany(store, 30), { library: false });
    expect(h.count()).toBe("30");
    expect(document.querySelector("[data-library-limited]")).toBeNull();
    await h.click("[data-library-notices]");
    expect(document.querySelector("[data-library-notices-popup] [data-library-limited]")?.textContent).toContain("newest 2,000");
    await h.click('[data-library-choice="kind:html"]');
    expect(h.count()).toBe("15");
    expect(h.asked.filter((f) => ["artifact_query", "artifact_facets", "artifact_previews"].includes(String(f.type)))).toEqual([]);
  });
});
