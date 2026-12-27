// @vitest-environment jsdom
// P1-15: a bot chat's dock lists every request it waits on, and a new one never takes the answer being typed away.
import { act, useState } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, describe, expect, it } from "vitest";
import { item } from "../host/fakeHost.ts";
import type { TurnItem } from "../host/wire.ts";
import { setWebLocaleForTest } from "../i18n/index.ts";
import { resetKeptRequestDocksForTests } from "./keptDocks.ts";
import { nextArrivals, NO_ARRIVALS } from "./pendingArrivals.ts";
import type { Goat2OpenRequest } from "./requests.ts";
import { useV1RequestDock, type Goat2ResolveRequest, type V1RequestDock } from "./useRequestDock.tsx";

(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;

const T = "2026-12-24T12:00:00.000Z";
const question = (id: string, text: string): readonly [Goat2OpenRequest, TurnItem] => [
  { requestId: id, runId: "r1", itemId: "it-" + id, kind: "question", summary: text, at: T },
  item("t-1", "r1", "it-" + id, T, {
    type: "user_input_request",
    requestId: id,
    questions: [{ id: "answer", header: "Question", question: text, options: [], allowCustomAnswer: true }],
  }),
];
const approval = (id: string, prompt: string): readonly [Goat2OpenRequest, TurnItem] => [
  { requestId: id, runId: "r1", itemId: "it-" + id, kind: "approval", summary: prompt, at: T },
  item("t-1", "r1", "it-" + id, T, {
    type: "approval_request",
    requestId: id,
    requestKind: "command",
    prompt,
    options: [{ decision: "accept", label: "Approve" }, { decision: "decline", label: "Decline" }],
  }),
];
const region = question("q-region", "Which region first?");
const version = question("q-version", "Which version number?");
const tests = approval("a-tests", "pnpm test:browser");

let root: Root | null = null;
let container: HTMLDivElement | null = null;
afterEach(() => {
  if (root) act(() => root?.unmount());
  root = null;
  container?.remove();
  container = null;
  resetKeptRequestDocksForTests();
  setWebLocaleForTest(null);
});

type Entry = readonly [Goat2OpenRequest, TurnItem];

function mount(initial: readonly Entry[], options: { readonly pendingList?: boolean; readonly disabled?: boolean } = {}) {
  const resolved: Goat2ResolveRequest[] = [];
  const state: { dock: V1RequestDock | null; draft: string } = { dock: null, draft: "" };
  function Chat({ entries, disabled, thread }: { readonly entries: readonly Entry[]; readonly disabled: boolean; readonly thread: string }) {
    const [draft, setDraft] = useState("");
    state.draft = draft;
    const dock = useV1RequestDock({
      threadId: thread,
      openRequests: entries.map(([request]) => request),
      requestItems: Object.fromEntries(entries.map(([request, waiting]) => [request.requestId, waiting])),
      draft,
      setDraft,
      disabled,
      pendingList: options.pendingList ?? true,
      resolve: async (body) => { resolved.push(body); return null; },
    });
    state.dock = dock;
    return <div>{dock.arrival}{dock.drawer}{dock.primary}</div>;
  }
  container = document.createElement("div");
  document.body.appendChild(container);
  root = createRoot(container);
  const show = (entries: readonly Entry[], extra: { readonly disabled?: boolean; readonly thread?: string } = {}) =>
    act(() => root?.render(<Chat entries={entries} disabled={extra.disabled ?? false} thread={extra.thread ?? "t-1"} />));
  show(initial, { disabled: options.disabled ?? false });
  return { state, resolved, show, host: container };
}

const rows = (host: HTMLElement) => [...host.querySelectorAll<HTMLButtonElement>("[data-dock-pending-row]")];
const row = (host: HTMLElement, id: string) => host.querySelector<HTMLButtonElement>('[data-dock-pending-row="' + id + '"]')!;
const current = (host: HTMLElement) => rows(host).filter((el) => el.getAttribute("aria-current") === "true").map((el) => el.dataset.dockPendingRow);
const marked = (host: HTMLElement) => [...host.querySelectorAll("[data-dock-pending-new]")].map((el) => el.closest<HTMLElement>("[data-dock-pending-row]")?.dataset.dockPendingRow);
const live = (host: HTMLElement) => host.querySelector<HTMLElement>('[data-dock-arrival][aria-live="polite"]');
const press = (el: HTMLElement, key: string) => act(() => { el.dispatchEvent(new KeyboardEvent("keydown", { key, bubbles: true, cancelable: true })); });

describe("the pending request list", () => {
  it("shows every open request at once and opens the one picked, by pointer or by keys", () => {
    const { host, state } = mount([region, version, tests]);
    expect(rows(host).map((el) => el.dataset.dockPendingRow)).toEqual(["a-tests", "q-region", "q-version"]);
    expect(host.textContent).toContain("Which region first?");
    expect(host.textContent).toContain("Which version number?");
    expect(host.querySelector("[data-dock-pager], [data-dock-expand-toggle]")).toBeNull();
    expect(current(host)).toEqual(["a-tests"]);
    expect(marked(host)).toEqual([]);

    act(() => row(host, "q-version").click());
    expect(current(host)).toEqual(["q-version"]);
    expect(state.dock?.activeRequestId).toBe("q-version");

    press(row(host, "q-version"), "ArrowUp");
    expect(current(host)).toEqual(["q-region"]);
    expect(document.activeElement).toBe(row(host, "q-region"));
    press(row(host, "q-region"), "End");
    expect(current(host)).toEqual(["q-version"]);
    press(row(host, "q-version"), "ArrowDown");
    expect(current(host)).toEqual(["q-version"]);
    press(row(host, "q-version"), "Home");
    expect(current(host)).toEqual(["a-tests"]);
  });

  it("keeps the question and the typed words when an approval arrives, marks it New and says so once", () => {
    const { host, state, show } = mount([region]);
    expect(rows(host)).toHaveLength(0);
    // The region is there before there is news, or a screen reader would miss the first one.
    expect(live(host)?.textContent).toBe("");
    act(() => state.dock?.onInput("Frankfurt"));

    show([region, tests]);
    expect(state.dock?.active).toBe("question");
    expect(current(host)).toEqual(["q-region"]);
    expect(state.draft).toBe("Frankfurt");
    expect(marked(host)).toEqual(["a-tests"]);
    expect(live(host)?.textContent).toContain("pnpm test:browser");

    // Opening it takes the mark away for good, and the typed answer waits.
    act(() => row(host, "a-tests").click());
    expect(marked(host)).toEqual([]);
    expect(live(host)?.textContent).toBe("");
    act(() => row(host, "q-region").click());
    expect(marked(host)).toEqual([]);
    expect(state.draft).toBe("Frankfurt");
  });

  it("names the newest of several arrivals, and an answered one leaves without a trace", () => {
    const { host, show } = mount([region]);
    show([region, version]);
    show([region, version, tests]);
    expect(marked(host)).toEqual(["a-tests", "q-version"]);
    expect(live(host)?.textContent).toContain("pnpm test:browser");
    // The approval is answered elsewhere. The question was announced when it came, so it is not read out again.
    show([region, version]);
    expect(marked(host)).toEqual(["q-version"]);
    expect(live(host)?.textContent).toBe("");
  });

  it("does not repeat an arrival when an older request closes or a newer one is opened", () => {
    const { host, show } = mount([region]);
    show([region, version]);
    const said = live(host)!.firstElementChild;
    expect(said?.textContent).toContain("Which version number?");
    show([version, region, tests]);
    expect(live(host)!.firstElementChild).not.toBe(said);
    act(() => row(host, "a-tests").click());
    expect(live(host)?.textContent).toBe("");

    const other = question("q-other", "Which branch?");
    show([region, version, tests, other]);
    const second = live(host)!.firstElementChild;
    show([region, tests, other]);
    expect(live(host)!.firstElementChild).toBe(second);
    expect(second?.textContent).toBe("New: Question · Which branch?");
  });

  it("sends the message, and declines nothing, when an unopened approval is what is left behind the fold", async () => {
    const { host, state, resolved, show } = mount([region]);
    act(() => host.querySelector<HTMLButtonElement>("[data-dock-defer]")?.click());
    act(() => state.dock?.onInput("Also check the changelog"));
    show([region, tests]);
    // The question is answered on another device.
    show([tests]);
    expect(host.querySelector("[data-dock-deferred-cap] [data-dock-pending-new]")).not.toBeNull();
    let goesOut: boolean | undefined;
    await act(async () => { goesOut = await state.dock?.submit(state.draft); });
    expect(goesOut).toBe(true);
    expect(resolved).toEqual([]);

    // Opened, the approval works as everywhere: a message declines it and goes to the agent.
    act(() => host.querySelector<HTMLButtonElement>("[data-dock-defer-expand]")?.click());
    await act(async () => { goesOut = await state.dock?.submit(state.draft); });
    expect(goesOut).toBe(true);
    expect(resolved).toEqual([{ requestId: "a-tests", outcome: "decline" }]);
  });

  it("declines only the approval that was open when the dock was folded", async () => {
    const lint = approval("a-lint", "pnpm lint");
    const { host, state, resolved, show } = mount([tests, lint]);
    act(() => host.querySelector<HTMLButtonElement>("[data-dock-defer]")?.click());
    act(() => state.dock?.onInput("Also check the changelog"));
    // The one that was open is answered elsewhere; the other was in the list from the start.
    show([lint]);
    await act(async () => { await state.dock?.submit(state.draft); });
    expect(resolved).toEqual([]);

    // Typing over an open approval folds it too, and sending still declines that one.
    act(() => host.querySelector<HTMLButtonElement>("[data-dock-defer-expand]")?.click());
    act(() => state.dock?.onInput("Run the tests first"));
    expect(host.querySelector("[data-dock-deferred-cap]")).not.toBeNull();
    await act(async () => { await state.dock?.submit(state.draft); });
    expect(resolved).toEqual([{ requestId: "a-lint", outcome: "decline" }]);
  });

  it("says that a message declines only of the approval that was open when the dock was folded", () => {
    const note = "Send a message to decline and redirect the agent";
    const cap = (host: ParentNode) => host.querySelector("[data-dock-deferred-cap]")?.textContent;
    // Their items are not loaded, so neither is whole.
    const first = approval("a-first", "pnpm test"), second = approval("a-second", "pnpm lint");
    const cut = ([request]: Entry): Entry => [request, undefined as unknown as TurnItem];
    const { host, state, show } = mount([cut(first), cut(second)]);
    act(() => state.dock?.onInput("Run the tests first"));
    expect(cap(host)).toContain(note);
    show([cut(second)]);
    expect(cap(host)).toContain("Approval");
    expect(cap(host)).not.toContain(note);
  });

  it("marks a request that takes the place of the one set aside", () => {
    const { host, show } = mount([region]);
    act(() => host.querySelector<HTMLButtonElement>("[data-dock-defer]")?.click());
    show([version]);
    expect(host.querySelector("[data-dock-deferred-cap] [data-dock-pending-new]")).not.toBeNull();
    expect(live(host)?.textContent).toContain("Which version number?");
  });

  it("keeps the dock folded and the message in place through a reconnect", () => {
    const { host, state, show } = mount([region]);
    act(() => host.querySelector<HTMLButtonElement>("[data-dock-defer]")?.click());
    act(() => state.dock?.onInput("Also check the changelog"));
    show([], { disabled: true });
    show([region]);
    expect(host.querySelector("[data-dock-deferred-cap]")).not.toBeNull();
    expect(state.draft).toBe("Also check the changelog");
  });

  it("moves the focus to the open request when the focused row closes", async () => {
    const { host, show } = mount([region, version, tests]);
    act(() => row(host, "q-region").click());
    act(() => row(host, "q-region").focus());
    await act(async () => { show([version, tests]); });
    expect(document.activeElement).toBe(host.querySelector('[data-dock-pending-row][aria-current="true"]'));
  });

  it("keeps its memory when the same thread is also open in a composer with the pager", () => {
    const list = mount([region]);
    list.show([region, tests]);
    const listRoot = root;
    // The split pane's composer on the same thread.
    const pager = mount([region, tests], { pendingList: false });
    act(() => { root?.unmount(); });
    pager.host.remove();
    act(() => listRoot?.unmount());
    list.host.remove();
    root = null;
    const back = mount([region, tests]);
    expect(current(back.host)).toEqual(["q-region"]);
    expect(marked(back.host)).toEqual(["a-tests"]);
  });

  it("keeps the open request when its neighbour above is answered, and an arrival after an answer changes nothing open", () => {
    const { host, state, show } = mount([region, version]);
    act(() => state.dock?.onInput("Frankfurt"));
    // q-region is answered: q-version takes its place, and stays when an approval sorts above it.
    show([version]);
    expect(state.dock?.activeRequestId).toBe("q-version");
    act(() => state.dock?.onInput("2.4"));
    show([version, tests]);
    expect(current(host)).toEqual(["q-version"]);
    expect(state.draft).toBe("2.4");
    show([version, region]);
    expect(current(host)).toEqual(["q-version"]);
  });

  it("stays folded after Not now, says New on the cap and never takes the message being typed", async () => {
    const { host, state, resolved, show } = mount([region]);
    act(() => host.querySelector<HTMLButtonElement>("[data-dock-defer]")?.click());
    act(() => state.dock?.onInput("Also check the changelog"));
    show([region, tests]);
    const cap = host.querySelector<HTMLElement>("[data-dock-deferred-cap]");
    expect(cap?.textContent).toContain("2 requests waiting");
    expect(cap?.querySelector("[data-dock-pending-new]")).not.toBeNull();
    expect(live(host)?.textContent).toContain("pnpm test:browser");
    expect(state.dock?.active).not.toBe("question");
    expect(state.draft).toBe("Also check the changelog");
    expect(await state.dock?.submit(state.draft)).toBe(true);
    expect(resolved).toEqual([]);

    act(() => host.querySelector<HTMLButtonElement>("[data-dock-defer-expand]")?.click());
    expect(current(host)).toEqual(["q-region"]);
    expect(marked(host)).toEqual(["a-tests"]);
  });

  it("says New next to the count once the list is long enough to scroll", () => {
    const many = Array.from({ length: 5 }, (_, i) => question("q-" + i, "Question number " + i + "?"));
    const { host, show } = mount(many);
    const inHeader = () => [...host.querySelectorAll("[data-dock-pending-new]")].filter((el) => !el.closest("[data-dock-pending-row]")).length;
    show([...many, version]);
    expect(inHeader()).toBe(1);
    act(() => row(host, "q-version").click());
    expect(inHeader()).toBe(0);
  });

  it("finds the same question open with its words after the chat was left, and marks what arrived meanwhile", () => {
    const first = mount([region]);
    act(() => first.state.dock?.onInput("Frankfurt"));
    act(() => root?.unmount());
    root = null;
    first.host.remove();
    // Back in the chat: nothing until the thread has caught up, then the question and an approval.
    const back = mount([], { disabled: true });
    back.show([region, tests]);
    expect(current(back.host)).toEqual(["q-region"]);
    expect(back.state.draft).toBe("Frankfurt");
    expect(marked(back.host)).toEqual(["a-tests"]);
  });

  it("after a reconnect marks only what opened meanwhile and stays on the same request", () => {
    const { host, show } = mount([region, version]);
    act(() => row(host, "q-region").click());
    show([], { disabled: true });
    show([region, version, tests]);
    expect(marked(host)).toEqual(["a-tests"]);
    expect(current(host)).toEqual(["q-region"]);
  });

  it("starts clean on another thread", () => {
    const { host, show } = mount([region]);
    show([version, tests], { thread: "t-2" });
    expect(marked(host)).toEqual([]);
    expect(current(host)).toEqual(["a-tests"]);
  });

  it("leaves the pager to every composer that does not ask for the list", () => {
    const { host, show } = mount([region], { pendingList: false });
    show([region, tests]);
    expect(host.querySelector("[data-dock-pager]")).not.toBeNull();
    expect(host.querySelector("[data-dock-pending-row], [data-dock-arrival]")).toBeNull();
  });
});

describe("nextArrivals", () => {
  const at = { scope: "t", paused: false, deferred: false };
  it("returns the same state when nothing moved, so a render never loops", () => {
    const first = nextArrivals(NO_ARRIVALS, { ...at, ids: ["a"] });
    expect(nextArrivals(first, { ...at, ids: ["a"] })).toBe(first);
    const second = nextArrivals(first, { ...at, ids: ["a", "b"] });
    expect(second.fresh).toEqual(["b"]);
    expect(nextArrivals(second, { ...at, ids: ["a", "b"] })).toBe(second);
    expect(nextArrivals(second, { ...at, ids: [], paused: true })).toBe(second);
  });
  it("does not call a request that replaced the last one an arrival", () => {
    const first = nextArrivals(NO_ARRIVALS, { ...at, ids: ["a"] });
    expect(nextArrivals(first, { ...at, ids: ["b"] }).fresh).toEqual([]);
    // The one next to it did arrive.
    expect(nextArrivals(first, { ...at, ids: ["b", "c"] })).toMatchObject({ activeId: "b", fresh: ["c"], latest: "c" });
    // The new one that opens by itself does not hide the one to announce.
    const two = nextArrivals({ ...NO_ARRIVALS, scope: "t", known: ["x", "a"], activeId: "a" }, { ...at, ids: ["c", "b"] });
    expect(two).toMatchObject({ activeId: "b", fresh: ["c"], latest: "c" });
  });
});
