// @vitest-environment jsdom
// The Library's Artifacts tab reads its own thread's artifacts, page after page, and never the machine's whole list.
import { act, createElement } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, describe, expect, it } from "vitest";
import type { ArtifactRecord } from "@goat2/contracts-rs";
import { HostClient } from "../../host/client.ts";
import { HostProvider } from "../../host/HostProvider.tsx";
import { memoryStorage } from "../../host/outbox.ts";
import type { Transport } from "../../host/transport.ts";
import type { ClientFrame, HostFrame } from "../../host/wire.ts";
import { setWebLocaleForTest } from "../../i18n/index.ts";
import { V1I18n, V1TooltipProvider } from "../../surfaces.ts";
import { BotLibrary } from "./BotLibrary.tsx";

(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;
window.matchMedia ??= ((query: string) => ({ matches: false, media: query, addEventListener() {}, removeEventListener() {}, addListener() {}, removeListener() {} })) as never;
globalThis.ResizeObserver ??= class { observe() {} unobserve() {} disconnect() {} } as never;

type ListFrame = Extract<ClientFrame, { type: "artifact_list" }>;

const record = (id: string, createdAtMs: number, threadId = "t-1"): ArtifactRecord => ({
  artifactId: id, title: "Plan " + id, kind: "html", status: "active", latestVersion: 1, latestVersionId: "v-" + id, threadId,
  capabilities: { ai: false, storage: false, offlineSnapshot: false, share: false }, origin: "local", createdAtMs, updatedAtMs: createdAtMs,
});

let cleanup: (() => void) | null = null;
afterEach(() => { cleanup?.(); cleanup = null; setWebLocaleForTest(null); });

async function mount() {
  setWebLocaleForTest("en");
  const sent: ClientFrame[] = [];
  const listeners = new Set<(frame: HostFrame) => void>();
  const emit = (frame: unknown) => { for (const cb of listeners) cb(frame as HostFrame); };
  const transport: Transport = {
    state: "open",
    send: (frame) => {
      sent.push(frame);
      const { type, subId } = frame as { type: string; subId?: string };
      if (type === "subscribe_host_status") queueMicrotask(() => emit({ type: "host_status", subId, artifacts: true }));
    },
    close() {},
    onState: () => () => {},
    onFrame: (cb) => { listeners.add(cb); return () => listeners.delete(cb); },
  };
  const client = new HostClient(transport, { outbox: memoryStorage(), cache: { load: () => ({ cards: {}, bots: {} }), save: () => {} }, demo: null });
  const host = document.createElement("div");
  document.body.appendChild(host);
  const root = createRoot(host);
  let mounted = true;
  const unmount = () => { if (mounted) act(() => root.unmount()); mounted = false; };
  cleanup = () => { unmount(); client.close(); host.remove(); };
  const flush = async () => { for (let i = 0; i < 6; i += 1) await act(async () => { await Promise.resolve(); }); };
  const show = async (threadId: string) => {
    act(() => root.render(createElement(HostProvider, { value: { client, now: () => new Date("2026-12-25T00:00:00Z"), desktop: false, build: null } } as never,
      createElement(V1I18n, null, createElement(V1TooltipProvider, null, createElement(BotLibrary, { threadId, botName: "Reviewer", onOpenMemory: () => {} }))))));
    await flush();
  };
  await show("t-1");
  act(() => host.querySelector<HTMLButtonElement>('[data-library-filter="artifacts"]')!.click());
  const lists = () => sent.filter((f): f is ListFrame => f.type === "artifact_list");
  const answer = async (nth: number, body: Record<string, unknown>) => {
    act(() => emit({ type: "command_result", reqId: lists()[nth]!.reqId, ...body }));
    await flush();
  };
  const page = (nth: number, artifacts: ArtifactRecord[], nextCursor?: string) =>
    answer(nth, { ok: true, value: { artifactList: { artifacts, ...(nextCursor ? { nextCursor } : {}) } } });
  const fail = (nth: number) => answer(nth, { ok: false, error: { code: "unavailable", reason: "timeout", message: "No answer", retryable: true } });
  const resync = async () => {
    const { subId } = sent.filter((f) => f.type === "subscribe_artifacts").at(-1) as { subId: string };
    act(() => emit({ type: "error", subId, code: "artifacts_resync", message: "" }));
    await flush();
  };
  const rows = () => [...host.querySelectorAll<HTMLElement>("[data-library-artifact]")].map((el) => el.dataset.libraryArtifact);
  const search = (text: string) => act(() => {
    const input = host.querySelector<HTMLInputElement>("[data-library-search]")!;
    Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, "value")?.set?.call(input, text);
    input.dispatchEvent(new Event("input", { bubbles: true }));
  });
  const error = () => host.querySelector<HTMLElement>("[data-library-artifacts-error]")?.querySelector("span")?.textContent ?? null;
  const retry = async () => { act(() => host.querySelector<HTMLButtonElement>("[data-library-artifacts-retry]")!.click()); await flush(); };
  const state = () => host.querySelector<HTMLElement>("[data-library-state]")?.dataset.libraryState ?? null;
  return { show, unmount, lists, page, fail, resync, rows, search, state, error, retry };
}

describe("BotLibrary artifacts", () => {
  it("reads its thread's three pages in order, one at a time, and lists and searches all of them", async () => {
    const h = await mount();
    expect(h.state()).toBe("loading");
    expect(h.lists()).toHaveLength(1);
    await h.page(0, [record("e", 50), record("d", 40)], "c1");
    // Rows show as each page arrives, with the next page already asked for.
    expect(h.rows()).toEqual(["e", "d"]);
    expect(h.state()).toBeNull();
    expect(h.lists()).toHaveLength(2);
    await h.page(1, [record("c", 30)], "c2");
    expect(h.rows()).toEqual(["e", "d", "c"]);
    expect(h.lists()).toHaveLength(3);
    await h.page(2, [record("a", 10)]);
    expect(h.rows()).toEqual(["e", "d", "c", "a"]);
    expect(h.lists().map((f) => [f.threadId, f.cursor])).toEqual([["t-1", undefined], ["t-1", "c1"], ["t-1", "c2"]]);
    h.search("plan a");
    expect(h.rows()).toEqual(["a"]);
  });

  it("stops at a failed page with its rows kept, and goes on from the first page after a resync", async () => {
    const h = await mount();
    await h.page(0, [record("e", 50)], "c1");
    await h.fail(1);
    expect(h.rows()).toEqual(["e"]);
    expect(h.lists()).toHaveLength(2);
    await h.resync();
    expect(h.rows()).toEqual(["e"]);
    expect(h.lists().map((f) => f.cursor)).toEqual([undefined, "c1", undefined]);
    await h.page(2, [record("e", 50)], "n1");
    expect(h.lists()[3]).toMatchObject({ threadId: "t-1", cursor: "n1" });
    // A resync while a page is on its way starts over too, also when the first page reads the same.
    await h.resync();
    await h.page(4, [record("e", 50)], "m1");
    expect(h.lists()[5]).toMatchObject({ threadId: "t-1", cursor: "m1" });
    await h.page(5, [record("a", 10)]);
    expect(h.rows()).toEqual(["e", "a"]);
    expect(h.lists()).toHaveLength(6);
  });

  it("does not call a search empty while pages are still coming", async () => {
    const h = await mount();
    await h.page(0, [record("e", 50)], "c1");
    h.search("plan a");
    expect(h.state()).toBe("loading");
    await h.page(1, [record("c", 30)]);
    expect(h.state()).toBe("empty");
  });

  it("says that a later page failed, below the rows it has, and reads that page again on request", async () => {
    const h = await mount();
    await h.page(0, [record("e", 50)], "c1");
    await h.fail(1);
    expect(h.rows()).toEqual(["e"]);
    expect(h.error()).toBe("No answer");
    // A search over part of the list does not claim that nothing matches.
    h.search("plan a");
    expect(h.state()).toBeNull();
    expect(h.error()).toBe("No answer");
    await h.retry();
    expect(h.lists().map((f) => f.cursor)).toEqual([undefined, "c1", "c1"]);
    expect(h.error()).toBeNull();
    await h.page(2, [record("a", 10)]);
    expect(h.rows()).toEqual(["a"]);
    expect(h.error()).toBeNull();
  });

  it("says that the first page failed instead of loading on, and reads it again on request", async () => {
    const h = await mount();
    await h.fail(0);
    expect(h.state()).toBeNull();
    expect(h.error()).toBe("No answer");
    await h.retry();
    expect(h.state()).toBe("loading");
    await h.page(1, [record("e", 50)]);
    expect(h.rows()).toEqual(["e"]);
    expect(h.error()).toBeNull();
  });

  it("asks nothing more for a thread the view left", async () => {
    const h = await mount();
    await h.page(0, [record("e", 50)], "c1");
    await h.show("t-2");
    expect(h.lists().map((f) => f.threadId)).toEqual(["t-1", "t-1", "t-2"]);
    await h.page(1, [record("d", 40)], "c2");
    expect(h.rows()).toEqual([]);
    await h.page(2, [record("z", 5, "t-2")], "k1");
    expect(h.rows()).toEqual(["z"]);
    expect(h.lists().map((f) => f.threadId)).toEqual(["t-1", "t-1", "t-2", "t-2"]);
    h.unmount();
    await h.page(3, [record("y", 4, "t-2")], "k2");
    expect(h.lists()).toHaveLength(4);
  });
});
