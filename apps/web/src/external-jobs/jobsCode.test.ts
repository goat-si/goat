import { expect, test, vi } from "vitest";
import type { ClientFrame, ExternalJob, HostFrame, ThreadCard } from "@goat2/contracts-rs";
import { createElement } from "react";
import { act } from "react";
import { createRoot } from "react-dom/client";
import { JSDOM } from "jsdom";
import { wireJob } from "../host/fakeExternalJobs.ts";
import { createJobPlacer, jobsCode, loadJobsCode } from "./jobsCode.ts";
import { useJobs } from "./jobsStore.ts";
import type { JobsState } from "./model.ts";

function host() {
  const sent: ClientFrame[] = [];
  let feed: { onOpen(): void; onFrame(frame: HostFrame): boolean } | null = null;
  let status: ((status: object | null) => void) | null = null;
  const client = {
    joinFeed: (make: (send: (f: ClientFrame) => void, next: (p: string) => string) => NonNullable<typeof feed>) => { feed = make((f) => sent.push(f), (p) => p + sent.length); feed.onOpen(); return feed; },
    watchHostStatus: (cb: NonNullable<typeof status>) => { status = cb; cb(null); return () => {}; },
    lookupProjectCards: async () => true,
    getSnapshot: () => ({ state: { cardsCaughtUp: true } }),
    subscribe: () => () => {},
  };
  const jobs = (active: ExternalJob[]) =>
    feed!.onFrame({ type: "external_jobs", subId: (sent.at(-1) as { subId: string }).subId, active, activeTotal: active.length, pastTotal: 0, archivedTotal: 0, changedJobIds: [] });
  return { client: client as never, status: (value: object | null) => status!(value), jobs };
}

// The only test of this file: the chunk loads once per page. The first load compiles it, so it gets more time.
test("no job is known before the code that shows it, then the newest list is, and a host that stops serving jobs leaves none", async () => {
  const dom = new JSDOM("<div id=root></div>");
  vi.stubGlobal("window", dom.window); vi.stubGlobal("document", dom.window.document); vi.stubGlobal("IS_REACT_ACT_ENVIRONMENT", true);
  const [stays, leaves] = [host(), host()];
  const seen: JobsState[][] = [[], []];
  function View() { seen[0]!.push(useJobs(stays.client)); seen[1]!.push(useJobs(leaves.client)); return null; }
  const root = createRoot(dom.window.document.getElementById("root")!);
  act(() => root.render(createElement(View)));
  const place = createJobPlacer();
  const cards = { t1: { id: "t1" } as ThreadCard };
  act(() => {
    for (const at of [stays, leaves]) { at.status({ externalJobs: true }); at.jobs([wireJob("j1")]); }
    stays.jobs([wireJob("j2")]);
    leaves.status({ externalJobs: false });
  });
  expect(jobsCode()).toBeNull();
  expect(seen.map((states) => states.at(-1)!.active)).toEqual([[], []]);
  const view = { openThreadId: null, searching: false, sections: [] };
  expect(place(cards, seen[0]!.at(-1)!, view)).toBe(cards);

  await act(async () => { await loadJobsCode(); });
  expect(jobsCode()).not.toBeNull();
  // The first list was replaced while the code loaded, so it is never shown.
  expect(seen[0]!.map((state) => state.active.map((job) => job.id)).filter((ids) => ids.length > 0)).toEqual([["j2"]]);
  expect(seen[1]!.at(-1)!.active).toEqual([]);
  expect(Object.keys(place(cards, seen[0]!.at(-1)!, view))).toHaveLength(2);
  act(() => root.unmount());
}, 30_000);
