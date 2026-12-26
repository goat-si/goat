// @vitest-environment jsdom
// The Artifacts page on a host with the library, one without it, and with machines that do not answer.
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
import { chartPreviewBars, previewText } from "./cardPreview.ts";
import { clearLibraryFilters, setLibraryState } from "./libraryState.ts";
import { LibraryNotices } from "./LibraryStates.tsx";
import type { ArtifactLibrary } from "./useArtifactLibrary.ts";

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
  it("shows one page of a large library with its counts, opens nothing and lists nothing", async () => {
    const h = await open((store) => seedMany(store, 300));
    expect(h.count()).toBe("300");
    expect(h.rows().slice(0, 2)).toEqual(["Report 000", "Report 001"]);
    expect(h.container.querySelectorAll("[data-library-item]").length).toBeLessThanOrEqual(60);
    expect(h.choices()).toMatchObject({ "view:all": "300", "view:archived": "0", "purpose:report": "200", "purpose:plan": "100", "kind:html": "150", "project:Web": "150", "project:Host": "150" });
    expect(h.asked.filter((f) => f.type === "artifact_query")).toHaveLength(1);
    expect(h.asked.filter((f) => ["artifact_list", "artifact_mark_opened", "artifact_get"].includes(String(f.type)))).toEqual([]);
    expect(h.find("[data-right-panel=artifact]")).toBeNull();
  });

  it("narrows by purpose and project, keeps the other values countable, and clears", async () => {
    const h = await open((store) => seedMany(store, 60));
    await h.click('[data-library-choice="purpose:plan"]');
    await h.click('[data-library-choice="project:Web"]');
    expect(h.asked.findLast((f) => f.type === "artifact_query")).toMatchObject({ purpose: "plan", projectId: "p0" });
    expect(h.count()).toBe("10");
    expect(h.choices()).toMatchObject({ "purpose:report": "20", "project:Host": "10" });
    await h.click("[data-library-clear]");
    expect(h.count()).toBe("60");
  });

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

  it("gives the keyboard to the next item when the current one is archived", async () => {
    const h = await open((store) => seedMany(store, 4));
    act(() => h.find("[data-library-current] button")!.focus());
    await h.key("e");
    expect(document.activeElement?.closest("[data-artifact-row]")?.textContent).toContain("Report 001");
    await h.key("e");
    expect(document.activeElement?.closest("[data-artifact-row]")?.textContent).toContain("Report 002");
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

  it("says that a failed library did not answer instead of calling it empty, and reads it again", async () => {
    const h = await open((store) => seedMany(store, 3), { refuse: "artifact_query" });
    expect(h.find("[data-library-trouble]")?.textContent).toContain("The store did not answer.");
    expect(h.find("[data-library-empty]")).toBeNull();
    const before = h.asked.filter((f) => f.type === "artifact_query").length;
    await h.click("[data-library-trouble] button");
    expect(h.asked.filter((f) => f.type === "artifact_query").length).toBe(before + 1);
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

describe("the mark for an incomplete list", () => {
  const machine = (name: string): MachineRef => ({ nodeId: "node-" + name, name });
  const complete: ArtifactLibrary = { rows: [], counts: null, loading: false, reading: false, hasMore: false, trouble: [], limited: [], unsearched: [], indexing: [], loadMore() {}, retry() {}, searchAgain() {} };

  function show(first: ArtifactLibrary) {
    setWebLocaleForTest("en");
    const container = document.createElement("div");
    document.body.appendChild(container);
    const root = createRoot(container);
    const render = (library: ArtifactLibrary) => act(() => root.render(<LibraryNotices library={library} />));
    render(first);
    cleanup = () => { act(() => root.unmount()); container.remove(); };
    return { render, mark: () => container.querySelector<HTMLElement>("[data-library-notices]"), said: () => container.querySelector("[role=status]")?.textContent, popup: () => document.querySelector<HTMLElement>("[data-library-notices-popup]") };
  }

  it("shows nothing while every machine has answered in full", () => {
    const h = show(complete);
    expect(h.mark()).toBeNull();
    expect(h.said()).toBe("");
  });

  it("names every machine once, and keeps the popover while the missing ones are asked again", async () => {
    // As the library does: asking again empties its trouble in the same step.
    let again: ArtifactLibrary = complete;
    const retry = vi.fn(() => h.render(again));
    const missing = [machine("Elm"), machine("Fjord"), machine("Grove")];
    const partial: ArtifactLibrary = { ...complete, retry, trouble: missing.map((one) => ({ machine: one, message: "offline" })), limited: [machine("Atlas"), missing[0]!] };
    again = { ...complete, retry, reading: true };
    const h = show(partial);
    expect(h.mark()?.getAttribute("aria-label")).toBe("Some artifacts may be missing");
    expect(h.said()).toBe("Some artifacts may be missing (Elm, Fjord, Grove, Atlas)");
    expect(h.popup()).toBeNull();
    await act(async () => h.mark()!.click());
    expect(h.popup()?.querySelector("[data-library-trouble]")?.textContent).toContain("Elm, Fjord, Grove");
    expect(h.popup()?.querySelector("[data-library-limited]")?.textContent).toContain("on Atlas.");
    const button = h.popup()!.querySelector<HTMLButtonElement>("[data-library-trouble] button")!;
    await act(async () => button.click());
    expect(retry).toHaveBeenCalledTimes(1);
    // One has answered that it is still away: the others are not dropped from the list meanwhile.
    h.render({ ...partial, reading: true, trouble: partial.trouble.slice(0, 1) });
    expect(h.popup()?.querySelector("[data-library-trouble]")?.textContent).toContain("Elm, Fjord, Grove");
    expect(button.isConnected).toBe(true);
    expect(button.getAttribute("aria-disabled")).toBe("true");
    await act(async () => button.click());
    expect(retry).toHaveBeenCalledTimes(1);
    h.render(partial);
    expect(button.getAttribute("aria-disabled")).toBe("false");
    // Failed again: a later read does not hold what was asked then.
    h.render({ ...partial, reading: true, trouble: partial.trouble.slice(0, 1) });
    expect(h.popup()?.querySelector("[data-library-trouble]")?.textContent).not.toContain("Fjord");
    h.render(partial);
    button.focus();
    await act(async () => button.click());
    h.render({ ...complete, retry });
    expect(h.mark()).toBeNull();
    // The keyboard stays where the mark stood, from the popover and from the mark.
    await act(async () => {});
    expect(document.activeElement?.getAttribute("role")).toBe("status");
    h.render(partial);
    h.mark()!.focus();
    h.render({ ...complete, retry });
    expect(document.activeElement?.getAttribute("role")).toBe("status");
    // A later page on its way does not bring the answered ones back.
    h.render({ ...complete, retry, reading: true });
    expect(h.mark()).toBeNull();
  });
});

describe("a card's preview", () => {
  it("leaves out the title the text starts with", () => {
    expect(previewText("# Release plan Ship on Friday.", "Release plan")).toBe("Ship on Friday.");
    expect(previewText("RELEASE PLAN Ship", "Release plan")).toBe("Ship");
    expect(previewText("Release plan", "Release plan")).toBe("Release plan");
    expect(previewText("Ship on Friday.", "Release plan")).toBe("Ship on Friday.");
  });

  it("draws a chart from its values or its first series, and nothing from a cut or empty one", () => {
    expect(chartPreviewBars('{"type":"bar","values":[5,-10,0]}')).toEqual([0.5, 1, 0]);
    expect(chartPreviewBars('{"series":[{"name":"a","data":[{"x":"Mon","y":2},{"x":"Tue","y":4}]}]}')).toEqual([0.5, 1]);
    expect(chartPreviewBars('{"values":[5,1')).toBeNull();
    expect(chartPreviewBars('{"values":[0,0]}')).toBeNull();
  });
});
