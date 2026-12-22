// Edit on the user message hover bar follows the real host_status frame. No test here mocks client.conversationBranching:
// the older tests mock it before mount, so none covered a status that arrives later. The demo host sends no launchPages, so
// nothing but the status itself can bring Edit back (a real host's launchPages also makes the client re-read its cards).
import { act, createElement, Fragment } from "react";
import { createRoot, type Root } from "react-dom/client";
import "../index.css";
import "../lift-entry.css";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { ThreadCard } from "@goat2/contracts-rs";
import { HostClient } from "../host/client.ts";
import { demoWorld } from "../host/demoWorld.ts";
import { FakeHost, item as makeItem, line as makeLine } from "../host/fakeHost.ts";
import { HostProvider } from "../host/HostProvider.tsx";
import { memoryStorage } from "../host/outbox.ts";
import type { LogLine } from "../host/wire.ts";
import { V1I18n } from "../i18n.tsx";
import { useCheckpointRollbackStore } from "../state/checkpointRollback.ts";
import { V1ThreadTimeline } from "./V1ThreadTimeline.tsx";

vi.mock("@legendapp/list/react", () => ({
  LegendList: (props: {
    data: ReadonlyArray<unknown>;
    renderItem: (info: { item: unknown; index: number }) => React.ReactNode;
    keyExtractor: (item: unknown, index: number) => string;
  }) => createElement("div", null,
    props.data.map((item, index) => createElement(Fragment, { key: props.keyExtractor(item, index) }, props.renderItem({ item, index })))),
}));

(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;

const THREAD = "t-edit-status";
const at = (s: number) => "2026-12-22T00:00:" + String(s).padStart(2, "0") + ".000Z";
type LinePayload = Parameters<typeof makeLine>[2];
const payload = (value: Record<string, unknown>) => value as unknown as LinePayload;

/** A message sent to an idle thread as the host logs it: accepted as a steer that starts its own run. */
function turn(seq: number, n: number, text: string): LogLine[] {
  const runId = "r-" + n;
  return [
    makeLine(seq, at(n * 5), payload({ type: "input.accepted", inputId: "u-" + n, text, from: { kind: "user" }, mode: "steer", startsRun: true, clientRequestId: "c-" + n })),
    makeLine(seq + 1, at(n * 5), { type: "run.started", runId, inputIds: ["u-" + n], generation: 1, engineRef: null }),
    makeLine(seq + 2, at(n * 5), payload({ type: "run.accepted", runId, engineTurnRef: null })),
    makeLine(seq + 3, at(n * 5), { type: "input.delivered", inputId: "u-" + n, runId, as: "turn", outcome: "accepted" }),
    makeLine(seq + 4, at(n * 5 + 2), { type: "item.completed", runId, engineLocator: null, item: makeItem(THREAD, runId, "a-" + n, at(n * 5 + 2), { type: "assistant_message", messageId: "a-" + n, text: "Done " + n, streaming: false }) }),
    makeLine(seq + 5, at(n * 5 + 3), { type: "run.finished", runId, outcome: "completed" }),
  ];
}

let host: HTMLDivElement;
let root: Root;

/** Waits until the connection's start-up frames are in and the client has told its listeners: it wakes them in an animation
 * frame, so one asked for afterwards runs behind that wake-up. No unrelated update can then stand in for the status. */
async function settled(client: HostClient) {
  await vi.waitFor(() => {
    const { connection, state } = client.getSnapshot();
    expect([connection, state.cardsCaughtUp]).toEqual(["open", true]);
  });
  await act(async () => { await new Promise((resolve) => requestAnimationFrame(() => requestAnimationFrame(resolve))); });
}

async function mount(options: { readonly hold: boolean; readonly lines?: LogLine[]; readonly checkpoints?: boolean }) {
  const lines = options.lines ?? [...turn(1, 1, "First prompt"), ...turn(10, 2, "Second prompt")];
  const world = demoWorld();
  const base = Object.values(world.threads)[0]!.card;
  world.threads[THREAD] = { card: { ...base, id: THREAD, kind: "user", projectId: "proj-1", sideChatOf: undefined } as unknown as ThreadCard, lines };
  const fake = new FakeHost(world, { connect: "open" });
  if (options.hold) fake.holdHostStatus();
  const client = new HostClient(fake, { outbox: memoryStorage(), cache: null, demo: null });
  if (options.checkpoints) {
    const turns = [0, 1, 2].map((n) => ({ turn: n, runId: n === 0 ? null : "r-" + n, status: "ready", files: { count: 0, additions: 0, deletions: 0 } }));
    vi.spyOn(client, "vcsDiff").mockResolvedValue({ scope: "turn", state: "ready", files: [], totals: { count: 0, additions: 0, deletions: 0 }, turns } as never);
  }
  await act(async () => {
    root.render(createElement(HostProvider, {
      value: { client, now: () => new Date(), desktop: false, build: null },
      children: createElement(V1I18n, { children: createElement(V1ThreadTimeline, { threadId: THREAD, lines, streaming: {}, cwd: "/repo", onOpenThread: () => {} }) }),
    } as Parameters<typeof HostProvider>[0]));
  });
  await vi.waitFor(() => expect(all("[data-user-message-fork]").length).toBeGreaterThan(0));
  await settled(client);
  return { client, fake };
}

const all = (selector: string) => [...host.querySelectorAll<HTMLButtonElement>(selector)];
const edits = () => all("[data-user-message-edit]");
const actionsOf = (row: Element) => [...row.querySelectorAll("[data-user-message-edit], [data-user-message-fork], [data-message-copy]")].map((el) =>
  el.hasAttribute("data-user-message-edit") ? "edit" : el.hasAttribute("data-user-message-fork") ? "fork" : "copy");
const rows = () => all("[data-user-message-meta]").filter((row) => row.querySelector("[data-user-message-fork]"));

beforeEach(() => {
  useCheckpointRollbackStore.getState().resetForTests();
  host = document.createElement("div");
  document.body.append(host);
  root = createRoot(host);
});
afterEach(() => {
  act(() => root.unmount());
  host.remove();
  vi.restoreAllMocks();
});

describe("Edit follows the host's own host_status", () => {
  it("adds Edit beside Fork and Copy when the status arrives after the timeline mounted, and opens the editor", async () => {
    const { client, fake } = await mount({ hold: true });
    expect(client.conversationBranching()).toBeNull();
    expect(rows().map(actionsOf)).toEqual([["fork", "copy"], ["fork", "copy"]]);

    await act(async () => fake.releaseHostStatus());
    expect(client.conversationBranching()).toBe(true);
    await vi.waitFor(() => expect(rows().map(actionsOf)).toEqual([["edit", "fork", "copy"], ["edit", "fork", "copy"]]));

    await act(async () => edits()[1]!.click());
    await vi.waitFor(() => expect(host.querySelector<HTMLTextAreaElement>("[data-user-message-editor] textarea")?.value).toBe("Second prompt"));
  });

  it("shows Edit at once when the status was already there", async () => {
    await mount({ hold: false });
    expect(rows().map(actionsOf)).toEqual([["edit", "fork", "copy"], ["edit", "fork", "copy"]]);
  });

  it("brings Edit back after a reconnect whose status comes late", async () => {
    const { client, fake } = await mount({ hold: false });
    expect(edits()).toHaveLength(2);
    fake.holdHostStatus();
    await act(async () => fake.drop());
    await act(async () => fake.reconnect());
    await settled(client);
    await vi.waitFor(() => expect(edits()).toHaveLength(0));
    await act(async () => fake.releaseHostStatus());
    await vi.waitFor(() => expect(edits()).toHaveLength(2));
  });

  it("keeps an open editor and its typed text through a reconnect, and closes it when the new host does not branch", async () => {
    const { client, fake } = await mount({ hold: false });
    const textarea = () => host.querySelector<HTMLTextAreaElement>("[data-user-message-editor] textarea");
    await act(async () => edits()[1]!.click());
    await vi.waitFor(() => expect(textarea()).not.toBeNull());
    await act(async () => {
      Object.getOwnPropertyDescriptor(HTMLTextAreaElement.prototype, "value")!.set!.call(textarea()!, "Second prompt, longer");
      textarea()!.dispatchEvent(new Event("input", { bubbles: true }));
    });
    const reconnect = async () => {
      fake.holdHostStatus();
      await act(async () => fake.drop());
      await act(async () => fake.reconnect());
      await settled(client);
    };
    await reconnect();
    expect(textarea()?.value).toBe("Second prompt, longer");
    expect(edits().every((button) => button.disabled || button.getAttribute("aria-disabled") === "true")).toBe(true);
    await act(async () => fake.releaseHostStatus());
    expect(textarea()?.value).toBe("Second prompt, longer");

    await reconnect();
    const serves = vi.spyOn(client, "conversationBranching").mockReturnValue(false); // an older host answers this time
    await act(async () => fake.releaseHostStatus());
    await vi.waitFor(() => expect(textarea()).toBeNull());
    serves.mockRestore();
    await reconnect();
    expect(textarea()).toBeNull(); // a closed edit never comes back with the next drop
  });

  it("asks for no unpreviewed file restore while a reconnect waits for its status", async () => {
    const { client, fake } = await mount({ hold: false, checkpoints: true });
    vi.spyOn(client, "checkpointRestorePlan").mockImplementation(() => client.conversationBranching());
    await act(async () => fake.releaseHostStatus());
    await act(async () => edits()[1]!.click());
    const filesOnly = () => host.querySelector<HTMLButtonElement>("[data-restore-files-only]");
    await vi.waitFor(() => expect(filesOnly()).not.toBeNull());
    fake.holdHostStatus();
    await act(async () => fake.drop());
    await act(async () => fake.reconnect());
    await settled(client);
    await act(async () => filesOnly()?.click());
    expect(document.querySelector("[data-checkpoint-rollback-dialog]")).toBeNull();
    expect(host.querySelector("[data-user-message-editor]")).not.toBeNull();
    await act(async () => fake.releaseHostStatus());
    await vi.waitFor(() => expect(filesOnly()).not.toBeNull());
    await act(async () => filesOnly()!.click());
    await vi.waitFor(() => expect(document.querySelector("[data-checkpoint-rollback-dialog]")).not.toBeNull());
  });

  it("offers Edit on a steer that started its own run, and not on one that joined a running turn", async () => {
    const first = turn(1, 1, "Starts the run");
    const finished = first.pop()!;
    const lines = [
      ...first,
      makeLine(7, at(8), payload({ type: "input.accepted", inputId: "u-s", text: "Joins the run", from: { kind: "user" }, mode: "steer", clientRequestId: "c-s" })),
      makeLine(8, at(8), { type: "input.delivered", inputId: "u-s", runId: "r-1", as: "steer", outcome: "accepted" }),
      { ...finished, seq: 9, at: at(9) },
    ];
    const { fake } = await mount({ hold: true, lines });
    await act(async () => fake.releaseHostStatus());
    await vi.waitFor(() => expect(edits()).toHaveLength(1));
    await act(async () => edits()[0]!.click());
    await vi.waitFor(() => expect(host.querySelector<HTMLTextAreaElement>("[data-user-message-editor] textarea")?.value).toBe("Starts the run"));
  });
});
