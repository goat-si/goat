// Red-first proof for the v2 user-message actions (owner spec 2026-12-16): the hover bar offers Edit, Fork and Copy;
// Edit opens an inline editor whose file restore is opt-in (default off), previews the plan when turned on, resends
// through rewind_branch with the previewed plan, restores files alone with one Undo strip, and Fork forks before the
// message with its prompt as the new thread's draft.
import { act, createElement, Fragment, useLayoutEffect } from "react";
import { createRoot, type Root } from "react-dom/client";
import "../index.css";
import "../lift-entry.css";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { CheckpointRestorePlan, ThreadCard, TurnCheckpoint } from "@goat2/contracts-rs";
import { HostClient } from "../host/client.ts";
import { demoWorld } from "../host/demoWorld.ts";
import { FakeHost, item as makeItem, line as makeLine } from "../host/fakeHost.ts";
import { HostProvider } from "../host/HostProvider.tsx";
import { memoryStorage } from "../host/outbox.ts";
import type { LogLine } from "../host/wire.ts";
import { V1I18n } from "../i18n.tsx";
import { useCheckpointRollbackStore } from "../state/checkpointRollback.ts";
import { __resetComposerDraftStoreForTests, composerDraftKeyForThread, getComposerDraft } from "../composer/composerDraftStore.ts";
import { V1ThreadTimeline } from "./V1ThreadTimeline.tsx";

vi.mock("@legendapp/list/react", () => ({
  LegendList: (props: {
    data: ReadonlyArray<unknown>;
    renderItem: (info: { item: unknown; index: number }) => React.ReactNode;
    keyExtractor: (item: unknown, index: number) => string;
    ListFooterComponent?: unknown;
    ref?: ((value: unknown) => void) | { current: unknown };
  }) => {
    useLayoutEffect(() => {
      const handle = {
        scrollToEnd: () => {}, scrollToIndex: () => {}, scrollToOffset: () => {},
        getScrollableNode: () => null,
        getState: () => ({ listen: () => () => {}, scroll: 0, scrollLength: 0, contentLength: 0, isAtEnd: true }),
      };
      if (typeof props.ref === "function") props.ref(handle);
      else if (props.ref) props.ref.current = handle;
    }, [props.ref]);
    const Footer = props.ListFooterComponent;
    return createElement("div", null,
      props.data.map((item, index) => createElement(Fragment, { key: props.keyExtractor(item, index) }, props.renderItem({ item, index }))),
      typeof Footer === "function" ? createElement(Footer as React.ComponentType) : (Footer as React.ReactNode) ?? null);
  },
}));

(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;

const THREAD = "t-edit-v2";
const at = (s: number) => "2026-12-01T00:00:" + String(s).padStart(2, "0") + ".000Z";
type LinePayload = Parameters<typeof makeLine>[2];

function turn(seq: number, n: number, text: string, edits: boolean): LogLine[] {
  const runId = "r-" + n;
  const out: LogLine[] = [
    makeLine(seq, at(n * 5), { type: "input.accepted", inputId: "u-" + n, text, from: { kind: "user" }, mode: "followup", clientRequestId: "" } as unknown as LinePayload),
    makeLine(seq + 1, at(n * 5), { type: "run.started", runId, inputIds: ["u-" + n], generation: 1, engineRef: null }),
  ];
  if (edits) {
    out.push(makeLine(seq + 2, at(n * 5 + 1), { type: "item.completed", runId, engineLocator: null, item: makeItem(THREAD, runId, "fc-" + n, at(n * 5 + 1), { type: "file_change", fileName: "/repo/src/app.ts", additions: 3, deletions: 1 }) }));
  }
  out.push(
    makeLine(seq + 3, at(n * 5 + 2), { type: "item.completed", runId, engineLocator: null, item: makeItem(THREAD, runId, "a-" + n, at(n * 5 + 2), { type: "assistant_message", messageId: "a-" + n, text: "Done " + n, streaming: false }) }),
    makeLine(seq + 4, at(n * 5 + 3), { type: "run.finished", runId, outcome: "completed" }),
  );
  return out;
}

const LINES: LogLine[] = [...turn(1, 1, "First prompt", false), ...turn(10, 2, "Refactor app.ts", true), ...turn(20, 3, "Add helper", false)];

const PLAN: CheckpointRestorePlan = {
  checkpointId: "turn:1",
  planHash: "sha256:plan-1",
  created: [],
  modified: [{ path: "src/app.ts", isBinary: false }],
  deleted: [],
  dirtyConflicts: [{ path: "src/app.ts" }],
  unifiedDiff: "",
  unifiedDiffTruncated: false,
  restoreBlocked: null,
} as unknown as CheckpointRestorePlan;

function checkpoints(): TurnCheckpoint[] {
  return [0, 1, 2, 3].map((n) => ({ turn: n, runId: n === 0 ? null : "r-" + n, status: "ready", files: { count: n === 2 ? 1 : 0, additions: n === 2 ? 3 : 0, deletions: n === 2 ? 1 : 0 } }) as unknown as TurnCheckpoint);
}

let host: HTMLDivElement;
let root: Root;

async function mount(options: { readonly lines?: LogLine[]; readonly checkpoints?: Promise<TurnCheckpoint[]> } = {}) {
  const lines = options.lines ?? LINES;
  const world = demoWorld();
  const base = Object.values(world.threads)[0]!.card;
  const card = { ...base, id: THREAD, kind: "user", projectId: "proj-1", sideChatOf: undefined } as unknown as ThreadCard;
  world.threads[THREAD] = { card, lines };
  const client = new HostClient(new FakeHost(world, { connect: "open" }), { outbox: memoryStorage(), cache: null, demo: null });
  const turns = options.checkpoints ?? Promise.resolve(checkpoints());
  vi.spyOn(client, "vcsDiff").mockImplementation(async () => ({ scope: "turn", state: "ready", files: [], totals: { count: 0, additions: 0, deletions: 0 }, turns: await turns }) as never);
  vi.spyOn(client, "conversationBranching").mockReturnValue(true);
  vi.spyOn(client, "checkpointRestorePlan").mockReturnValue(true);
  const restore = vi.spyOn(client, "checkpointRestore").mockImplementation(async (input: { dryRun?: boolean }) =>
    (input.dryRun ? { status: "planned", plan: PLAN } : { status: "restored", redoId: "redo-1" }) as never);
  const rewind = vi.spyOn(client, "rewindBranch").mockResolvedValue({ ok: true, value: {} } as never);
  const command = vi.spyOn(client, "command");
  await act(async () => {
    root.render(createElement(HostProvider, {
      value: { client, now: () => new Date(), desktop: false, build: null },
      children: createElement(V1I18n, { children: createElement(V1ThreadTimeline, { threadId: THREAD, lines, streaming: {}, cwd: "/repo", onOpenThread: () => {} }) }),
    } as Parameters<typeof HostProvider>[0]));
  });
  // Edit appears once the host answers conversationBranching; the file box once the checkpoint list is ready.
  await vi.waitFor(() => expect(all("[data-user-message-edit]").length).toBeGreaterThan(0));
  return { client, restore, rewind, command };
}

const q = <T extends Element = HTMLElement>(selector: string) => host.querySelector<T & HTMLElement>(selector);
const all = (selector: string) => [...host.querySelectorAll<HTMLButtonElement>(selector)];
const click = async (el: HTMLElement | null) => { expect(el).not.toBeNull(); await act(async () => { el!.click(); }); };
const editor = () => q<HTMLTextAreaElement>("[data-user-message-editor] textarea");
async function openEditor(index: number) {
  await click(all("[data-user-message-edit]")[index]!);
  await vi.waitFor(() => expect(editor()).not.toBeNull());
}
async function key(target: HTMLElement, init: KeyboardEventInit) {
  await act(async () => { target.dispatchEvent(new KeyboardEvent("keydown", { bubbles: true, cancelable: true, ...init })); });
}

beforeEach(() => {
  useCheckpointRollbackStore.getState().resetForTests();
  __resetComposerDraftStoreForTests({ clearStorage: true });
  host = document.createElement("div");
  document.body.append(host);
  root = createRoot(host);
});
afterEach(() => {
  act(() => root.unmount());
  host.remove();
  vi.restoreAllMocks();
});

describe("user message actions v2", () => {
  it("shows Edit, Fork and Copy on the hover bar with no Edit-from-here popover or copy-to-composer duplicate", async () => {
    await mount();
    await vi.waitFor(() => expect(all("[data-user-message-edit]")).toHaveLength(3));
    expect(all("[data-user-message-fork]")).toHaveLength(3);
    expect(all("[data-user-message-edit]")[0]!.getAttribute("aria-label")).toBe("Edit");
    expect(host.querySelectorAll('button[aria-label="Edit from here"]')).toHaveLength(0);
    expect(host.querySelectorAll("[data-copy-to-composer]")).toHaveLength(0);
    expect(host.querySelectorAll("[data-rewind-branch-trigger]")).toHaveLength(0);
    const meta = all("[data-user-message-edit]")[1]!.closest("[data-user-message-meta]")!;
    const order = [...meta.querySelectorAll("[data-user-message-edit], [data-user-message-fork], [data-message-copy]")].map((el) =>
      el.hasAttribute("data-user-message-edit") ? "edit" : el.hasAttribute("data-user-message-fork") ? "fork" : "copy");
    expect(order).toEqual(["edit", "fork", "copy"]);
    // The first message has nothing before it to fork from.
    expect(all("[data-user-message-fork]")[0]!.getAttribute("aria-disabled")).toBe("true");
    expect(all("[data-user-message-fork]")[1]!.getAttribute("aria-disabled")).toBeNull();
    expect(document.querySelector("[data-edit-from-here-menu]")).toBeNull();
  });

  it("opens an inline editor with file restore off, guards IME on Cmd/Ctrl+Enter, cancels on Escape and resends without files", async () => {
    const { rewind, restore } = await mount();
    await openEditor(1);
    await vi.waitFor(() => expect(q("[data-restore-files-toggle]")).not.toBeNull());
    const textarea = editor()!;
    expect(document.activeElement).toBe(textarea);
    expect(textarea.value).toBe("Refactor app.ts");
    const toggle = q("[data-restore-files-toggle]")!;
    expect(toggle.getAttribute("aria-checked")).toBe("false");
    expect(q("[data-user-message-resend]")!.textContent).toBe("Resend");
    expect(q("[data-restore-files-only]")).not.toBeNull();
    expect(restore).not.toHaveBeenCalled();

    await key(textarea, { key: "Escape" });
    await vi.waitFor(() => expect(editor()).toBeNull());
    expect(document.activeElement).toBe(all("[data-user-message-edit]")[1]);

    await openEditor(1);
    await act(async () => {
      const setter = Object.getOwnPropertyDescriptor(HTMLTextAreaElement.prototype, "value")!.set!;
      setter.call(editor()!, "Refactor app.ts with tests");
      editor()!.dispatchEvent(new Event("input", { bubbles: true }));
    });
    await key(editor()!, { key: "Enter", metaKey: true, isComposing: true });
    expect(rewind).not.toHaveBeenCalled();
    await key(editor()!, { key: "Enter", ctrlKey: true });
    await vi.waitFor(() => expect(rewind).toHaveBeenCalledWith({ threadId: THREAD, targetRunId: "r-2", newText: "Refactor app.ts with tests", editedInputId: "u-2" }, expect.any(String)));
    await vi.waitFor(() => expect(editor()).toBeNull());
  });

  it("previews the restore plan with its external-edit warning when turned on and resends with the previewed plan", async () => {
    const { rewind, restore } = await mount();
    await openEditor(1);
    await vi.waitFor(() => expect(q("[data-restore-files-toggle]")).not.toBeNull());
    await click(q("[data-restore-files-toggle]"));
    await vi.waitFor(() => expect(q("[data-checkpoint-restore-preview]")).not.toBeNull());
    expect(restore).toHaveBeenCalledWith(expect.objectContaining({ threadId: THREAD, checkpointId: "turn:1", dryRun: true }));
    expect(q("[data-checkpoint-restore-conflicts]")).not.toBeNull();
    expect(q("[data-user-message-resend]")!.textContent).toBe("Restore files & resend");
    await click(q("[data-user-message-resend]"));
    await vi.waitFor(() => expect(rewind).toHaveBeenCalledWith({ threadId: THREAD, targetRunId: "r-2", newText: "Refactor app.ts", editedInputId: "u-2", restoreCheckpointTurn: 1, expectedPlanHash: "sha256:plan-1" }, expect.any(String)));
  });

  it("restores files only from the editor, keeps the conversation and shows one Undo strip", async () => {
    const { rewind, restore } = await mount();
    await openEditor(1);
    await vi.waitFor(() => expect(q("[data-restore-files-toggle]")).not.toBeNull());
    await click(q("[data-restore-files-toggle]"));
    await vi.waitFor(() => expect(q("[data-checkpoint-restore-preview]")).not.toBeNull());
    await click(q("[data-restore-files-only]"));
    await vi.waitFor(() => expect(restore).toHaveBeenCalledWith(expect.objectContaining({ checkpointId: "turn:1", dryRun: false, expectedPlanHash: "sha256:plan-1" })));
    await vi.waitFor(() => expect(host.querySelectorAll("[data-checkpoint-undo-banner]")).toHaveLength(1));
    expect(rewind).not.toHaveBeenCalled();
    await vi.waitFor(() => expect(editor()).toBeNull());
    expect(all("[data-user-message-edit]")).toHaveLength(3);
  });

  it("asks for confirmation in the rollback dialog when Restore files only runs without a preview", async () => {
    const { rewind } = await mount();
    await openEditor(1);
    await vi.waitFor(() => expect(q("[data-restore-files-only]")).not.toBeNull());
    await click(q("[data-restore-files-only]"));
    await vi.waitFor(() => expect(document.querySelector("[data-checkpoint-rollback-dialog]")).not.toBeNull());
    expect(rewind).not.toHaveBeenCalled();
  });

  it("forks before the message with its prompt as the new thread's draft", async () => {
    const { command } = await mount();
    command.mockImplementation(async (cmd: { type: string }) => (cmd.type === "fork_thread" ? { ok: true, value: { threadId: "t-forked" } } : { ok: true, value: {} }) as never);
    await click(all("[data-user-message-fork]")[0]!);
    expect(command).not.toHaveBeenCalledWith(expect.objectContaining({ type: "fork_thread" }));
    await click(all("[data-user-message-fork]")[1]!);
    // This git repo can fork into a new worktree, so the destination menu asks first.
    await vi.waitFor(() => expect(document.querySelector('[data-turn-fork-option="same"]')).not.toBeNull());
    await click(document.querySelector<HTMLButtonElement>('[data-turn-fork-option="same"]'));
    await vi.waitFor(() => expect(command).toHaveBeenCalledWith(expect.objectContaining({ type: "fork_thread", threadId: THREAD, runId: "r-1" })));
    await vi.waitFor(() => expect(getComposerDraft(composerDraftKeyForThread("t-forked")).text).toContain("Refactor app.ts"));
  });

  it("edits the right message when one run carries two queued messages", async () => {
    const queued: LogLine[] = [
      makeLine(1, at(1), { type: "input.accepted", inputId: "u-a", text: "alpha", from: { kind: "user" }, mode: "followup", clientRequestId: "" } as unknown as LinePayload),
      makeLine(2, at(1), { type: "input.accepted", inputId: "u-b", text: "beta", from: { kind: "user" }, mode: "followup", clientRequestId: "" } as unknown as LinePayload),
      makeLine(3, at(2), { type: "run.started", runId: "r-1", inputIds: ["u-a", "u-b"], generation: 1, engineRef: null }),
      makeLine(4, at(3), { type: "item.completed", runId: "r-1", engineLocator: null, item: makeItem(THREAD, "r-1", "a-1", at(3), { type: "assistant_message", messageId: "a-1", text: "Both done", streaming: false }) }),
      makeLine(5, at(4), { type: "run.finished", runId: "r-1", outcome: "completed" }),
    ];
    const { rewind } = await mount({ lines: queued });
    await vi.waitFor(() => expect(all("[data-user-message-edit]")).toHaveLength(2));
    await openEditor(1);
    expect(host.querySelectorAll("[data-user-message-editor]")).toHaveLength(1);
    expect(editor()!.value).toBe("beta");
    await key(editor()!, { key: "Enter", metaKey: true });
    await vi.waitFor(() => expect(rewind).toHaveBeenCalledWith({ threadId: THREAD, targetRunId: "r-1", newText: "beta", editedInputId: "u-b" }, expect.any(String)));
  });

  it("offers the file restore once checkpoints finish loading while the editor is open", async () => {
    let ready!: (turns: TurnCheckpoint[]) => void;
    await mount({ checkpoints: new Promise<TurnCheckpoint[]>((resolve) => { ready = resolve; }) });
    await openEditor(1);
    expect(q("[data-restore-files-toggle]")).toBeNull();
    await act(async () => ready(checkpoints()));
    await vi.waitFor(() => expect(q("[data-restore-files-toggle]")).not.toBeNull());
    expect(editor()).not.toBeNull();
  });
});
