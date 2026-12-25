import { beforeAll, expect, test, vi } from "vitest";
import type { ClientFrame, ExternalJob, HostFrame, ThreadCard } from "@goat2/contracts-rs";
import { activeJob, loadMoreThreads, useJobThreads } from "./jobsStore.ts";
import { readsAnswered, type SentFrame } from "./testing/jobReads.ts";
import * as store from "./jobsStore.ts";
import * as lists from "./jobLists.ts";
import { loadJobsCode } from "./jobsCode.ts";
import { wireJob } from "../host/fakeExternalJobs.ts";
import { createElement } from "react";
import { act } from "react";
import { createRoot } from "react-dom/client";
import { JSDOM } from "jsdom";

const wire = (jobId: string, doneThreads = 60) => wireJob(jobId, { totalThreads: doneThreads + 1, runningThreads: 1, doneThreads });
const cards = (from: number, count: number) => Array.from({ length: count }, (_, i) => ({ id: "t" + (from + i) }) as ThreadCard);

beforeAll(async () => { await loadJobsCode(); });

function host() {
  const sent: ClientFrame[] = [];
  let feed: { onOpen(): void; onClosed(): void; onFrame(frame: HostFrame): boolean } | null = null;
  let status: ((status: object | null) => void) | null = null;
  const commands: Array<{ type: string; jobId?: string; completedCursor?: string; state?: string; cursor?: string }> = [];
  const lookupProjectCards = vi.fn(async (_keys: readonly string[]) => true);
  const cards$ = { settled: true, tell: () => {} };
  /** The threads the host has as active, and a gate that holds its next answers. */
  const world = { active: 1, from: 0, gate: Promise.resolve() as Promise<void>, archived: 0 };
  const client = {
    joinFeed: (make: (send: (f: ClientFrame) => void, next: (p: string) => string) => NonNullable<typeof feed>) => { feed = make((f) => sent.push(f), (p) => p + sent.length); feed.onOpen(); return feed; },
    watchHostStatus: (cb: NonNullable<typeof status>) => { status = cb; cb(null); return () => {}; },
    lookupProjectCards,
    getSnapshot: () => ({ state: { cardsCaughtUp: cards$.settled } }),
    subscribe: (tell: () => void) => { cards$.tell = tell; return () => {}; },
    ...readsAnswered(async ({ reqId: _reqId, ...frame }: SentFrame) => {
      commands.push(frame);
      if (frame.type === "external_job_list") return { ok: true, value: { externalJobList: { total: 3, jobs: [wireJob(frame.state + (frame.cursor ?? "1"))], ...(frame.cursor === "3" ? {} : { nextCursor: String(Number(frame.cursor ?? "1") + 1) }) } } };
      const active = world.active;
      await world.gate;
      const page = frame.completedCursor ? { completedThreads: cards(25, 25), completedNextCursor: undefined } : { completedThreads: cards(world.from, 25), completedNextCursor: "c1" };
      return { ok: true, value: { externalJobDetail: { job: wire("j1"), activeThreads: frame.completedCursor ? [] : cards(100, active), pullRequests: [], artifacts: [], ...page } } };
    }),
  };
  const jobs = (active: ExternalJob[], changedJobIds: string[] = []) =>
    feed!.onFrame({ type: "external_jobs", subId: (sent.at(-1) as { subId: string }).subId, active, activeTotal: active.length, pastTotal: 2, archivedTotal: world.archived, changedJobIds });
  return { client: client as never, sent, commands, lookupProjectCards, jobs, world, settle: (now: boolean) => { cards$.settled = now; cards$.tell(); }, status: (value: object | null) => status!(value), reopen: () => { feed!.onClosed(); feed!.onOpen(); } };
}

async function mount(h: ReturnType<typeof host>, jobId: string | null) {
  const dom = new JSDOM("<div id=root></div>");
  vi.stubGlobal("window", dom.window); vi.stubGlobal("document", dom.window.document); vi.stubGlobal("IS_REACT_ACT_ENVIRONMENT", true);
  let shown: ReturnType<typeof useJobThreads> | null = null;
  let jobs: ReturnType<typeof store.useJobs> | null = null;
  function View() { jobs = store.useJobs(h.client); shown = useJobThreads(h.client, jobId); return null; }
  const root = createRoot(dom.window.document.getElementById("root")!);
  await act(async () => { root.render(createElement(View)); });
  return { shown: () => shown!, jobs: () => jobs!, act: (run: () => unknown) => act(async () => { await run(); }), end: () => act(async () => root.unmount()) };
}

test("an older host is asked nothing and has no jobs", async () => {
  const h = host();
  const view = await mount(h, "j1");
  await view.act(() => h.status({ launchPages: true }));
  expect(h.sent).toEqual([]);
  expect(h.commands).toEqual([]);
  expect(view.jobs()).toMatchObject({ complete: false, active: [] });
  await view.end();
});

test("a job on screen loads one page of 25, then the next, and puts the cards where the app reads them", async () => {
  const h = host();
  const view = await mount(h, "j1");
  await view.act(() => { h.status({ externalJobs: true }); h.jobs([wire("j1")]); });
  expect(activeJob(h.client, "j1")?.title).toBe("j1");
  expect(h.commands).toEqual([{ type: "external_job_detail", jobId: "j1" }]);
  expect(view.shown()).toMatchObject({ next: "c1", loading: false });
  expect(h.lookupProjectCards.mock.calls[0]?.[0]).toHaveLength(26);
  await view.act(() => loadMoreThreads(h.client, "j1"));
  expect(h.commands.at(-1)).toMatchObject({ completedCursor: "c1" });
  expect(view.shown().completed).toHaveLength(50);
  expect(view.shown().next).toBeNull();
  // A change reads the first page again and keeps the page the person opened.
  await view.act(() => h.jobs([wire("j1")], ["j1"]));
  expect(view.shown().completed).toHaveLength(50);
  await view.end();
});

test("jobs that are not on screen load no thread, and a reconnect reads the open one again", async () => {
  const h = host();
  const closed = await mount(h, null);
  await closed.act(() => { h.status({ externalJobs: true }); h.jobs([wire("j1")]); h.jobs([wire("j1")], ["j1"]); });
  expect(h.commands).toEqual([]);
  await closed.end();
  const view = await mount(h, "j1");
  expect(h.commands).toHaveLength(1);
  await view.act(() => { h.status(null); h.reopen(); });
  expect(view.jobs().active).toHaveLength(1);
  await view.act(() => { h.status({ externalJobs: true }); h.jobs([wire("j1")]); });
  expect(h.commands).toHaveLength(2);
  await view.end();
});

test("a job that changed while it was off screen is read again when it is opened, with the old threads shown meanwhile", async () => {
  const h = host();
  const first = await mount(h, "j1");
  await first.act(() => { h.status({ externalJobs: true }); h.jobs([wire("j1")]); });
  await first.end();
  const elsewhere = await mount(h, null);
  h.world.active = 2;
  await elsewhere.act(() => h.jobs([wire("j1")], ["j1"]));
  expect(h.commands).toHaveLength(1);
  await elsewhere.end();
  let open = () => {};
  h.world.gate = new Promise((done) => { open = done; });
  const back = await mount(h, "j1");
  expect(back.shown().detail?.active).toHaveLength(1);
  await back.act(() => open());
  expect(back.shown().detail?.active).toHaveLength(2);
  await back.end();
});

test("a change during a read, or during the next page, starts one more read", async () => {
  const h = host();
  const view = await mount(h, "j1");
  for (const start of [() => { h.status({ externalJobs: true }); h.jobs([wire("j1")]); }, () => void loadMoreThreads(h.client, "j1")]) {
    let open = () => {};
    h.world.gate = new Promise((done) => { open = done; });
    await view.act(start);
    h.world.active += 1;
    await view.act(() => { h.jobs([wire("j1")], ["j1"]); h.jobs([wire("j1")], ["j1"]); });
    await view.act(() => open());
    expect(view.shown()).toMatchObject({ loading: false });
    expect(view.shown().detail?.active).toHaveLength(h.world.active);
  }
  expect(h.commands).toHaveLength(4);
  expect(view.shown().completed).toHaveLength(50);
  await view.end();
});

test("the cards are asked for once the client's own card read has ended, and a lookup that failed is tried again first", async () => {
  const h = host();
  const view = await mount(h, "j1");
  h.settle(false);
  await view.act(() => { h.status({ externalJobs: true }); h.jobs([wire("j1")]); });
  expect(h.lookupProjectCards).not.toHaveBeenCalled();
  h.lookupProjectCards.mockResolvedValueOnce(false);
  await view.act(() => h.settle(true));
  expect(h.lookupProjectCards.mock.calls[0]?.[0]).toHaveLength(26);
  expect(view.shown()).toMatchObject({ again: true, next: "c1" });
  expect(view.shown().error).not.toBeNull();
  // The next card read of the client brings them, and the message goes.
  await view.act(() => { h.settle(false); h.settle(true); });
  expect(view.shown()).toMatchObject({ again: false, error: null });
  h.lookupProjectCards.mockResolvedValueOnce(false);
  await view.act(() => { h.settle(false); h.settle(true); });
  await view.act(() => loadMoreThreads(h.client, "j1"));
  expect(h.commands.at(-1)).toEqual({ type: "external_job_detail", jobId: "j1" });
  expect(view.shown()).toMatchObject({ again: false, error: null });
  await view.end();
});

test("when more threads finished than one page holds, the pages opened before start over", async () => {
  const h = host();
  const view = await mount(h, "j1");
  await view.act(() => { h.status({ externalJobs: true }); h.jobs([wire("j1")]); });
  await view.act(() => loadMoreThreads(h.client, "j1"));
  expect(view.shown()).toMatchObject({ next: null });
  h.world.from = 200;
  await view.act(() => h.jobs([wire("j1")], ["j1"]));
  expect(view.shown().completed).toHaveLength(25);
  expect(view.shown().next).toBe("c1");
  await view.end();
});

test("a job that keeps changing is not read on after its view closed", async () => {
  const h = host();
  const view = await mount(h, "j1");
  await view.act(() => { h.status({ externalJobs: true }); h.jobs([wire("j1")]); });
  let open = () => {};
  h.world.gate = new Promise((done) => { open = done; });
  await view.act(() => h.jobs([wire("j1")], ["j1"]));
  await view.act(() => h.jobs([wire("j1")], ["j1"]));
  await view.end();
  open();
  await vi.waitFor(() => expect(store.readJobThreads(h.client, "j1").loading).toBe(false));
  expect(h.commands).toHaveLength(2);
  const again = await mount(h, "j1");
  expect(h.commands).toHaveLength(3);
  await again.end();
});

test("between two connections nothing is read, and a new host that serves no jobs is asked nothing", async () => {
  const h = host();
  const closed = await mount(h, null);
  await closed.act(() => { h.status({ externalJobs: true }); h.jobs([wire("j1")]); });
  await closed.end();
  h.status(null);
  h.reopen();
  const view = await mount(h, "j1");
  await view.act(async () => { await store.loadJob(h.client, "j1"); await lists.loadJobList(h.client, "past", false); });
  expect(h.commands).toEqual([]);
  expect(view.shown()).toMatchObject({ loading: false, error: "Not connected to the host." });
  await view.act(() => h.status({ launchPages: true }));
  expect(h.commands).toEqual([]);
  await view.end();
});

test("an open list of finished jobs is read again as far as it was open, and only the list that changed", async () => {
  const h = host();
  const dom = new JSDOM("<div id=root></div>");
  vi.stubGlobal("window", dom.window); vi.stubGlobal("document", dom.window.document); vi.stubGlobal("IS_REACT_ACT_ENVIRONMENT", true);
  let shown: { past: lists.JobList; archived: lists.JobList } | null = null;
  function View({ archived }: { readonly archived: boolean }) { store.useJobs(h.client); shown = { past: lists.useJobList(h.client, "past", true), archived: lists.useJobList(h.client, "archived", archived) }; return null; }
  const root = createRoot(dom.window.document.getElementById("root")!);
  await act(async () => root.render(createElement(View, { archived: false })));
  await act(async () => { h.status({ externalJobs: true }); h.jobs([]); });
  await act(async () => lists.loadJobList(h.client, "past", true));
  expect(shown!.past.jobs.map((job) => job.id)).toEqual(["past1", "past2"]);
  expect(h.commands.some((frame) => frame.state === "archived")).toBe(false);
  await act(async () => root.render(createElement(View, { archived: true })));
  expect(shown!.archived.jobs.map((job) => job.id)).toEqual(["archived1"]);
  h.commands.length = 0;
  await act(async () => { h.world.archived = 1; h.jobs([]); });
  expect(h.commands.map((frame) => frame.state)).toEqual(["archived"]);
  h.commands.length = 0;
  // A job that works is in no list of finished ones.
  await act(async () => { h.jobs([wire("j1")], ["j1"]); });
  expect(h.commands).toEqual([]);
  await act(async () => { h.jobs([], ["past2"]); });
  expect(h.commands.filter((frame) => frame.state === "past").map((frame) => frame.cursor)).toEqual([undefined, "2"]);
  expect(shown!.past.jobs).toHaveLength(2);
  await act(async () => root.unmount());
});
