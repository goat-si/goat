// @vitest-environment jsdom
// Which bot a bot chat's draft goes to follows the text through everything that keeps, moves or replays a draft.
import { act, createElement } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { useThreadPendingTimeline } from "../threads/thread-mode/useThreadPendingTimeline.ts";
import { chatAddressesBots, isSessionCommand, otherBotTarget } from "./botTargetRecord.ts";
import { __resetComposerDraftStoreForTests, getComposerDraft, setComposerDraft, setComposerDraftBotTarget, setComposerDraftText } from "./composerDraftStore.ts";
import { __resetPromptHistoryForTests } from "./composerPromptHistory.ts";
import { __resetPromptStashForTests } from "./promptStashStore.ts";
import { useThreadComposerState, type ThreadComposerState } from "./useThreadComposerState.ts";

(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;
const OPS = { botId: "ops", name: "Ops" };
let root: Root;
beforeEach(() => {
  window.localStorage.clear();
  __resetComposerDraftStoreForTests({ clearStorage: true });
  __resetPromptHistoryForTests();
  __resetPromptStashForTests({ clearStorage: true });
  root = createRoot(document.createElement("div"));
});
afterEach(() => act(() => root.unmount()));

function mount(botTargets: boolean, key = "bot:main"): { readonly current: ThreadComposerState } {
  const latest = {} as { current: ThreadComposerState };
  function Harness() {
    latest.current = useThreadComposerState({ threadId: "t-main", draftKey: key, botTargets, editorRef: { current: null } });
    return null;
  }
  act(() => root.render(createElement(Harness, { key: key + botTargets })));
  return latest;
}

describe("a draft's bot target", () => {
  it("survives empty text, typing and a page reload, and goes with a clear", () => {
    setComposerDraftBotTarget("bot:main", OPS);
    __resetComposerDraftStoreForTests();
    expect(getComposerDraft("bot:main").botTarget).toEqual(OPS);
    setComposerDraftText("bot:main", "Roll back");
    setComposerDraftText("bot:main", "");
    setComposerDraftText("bot:main", "Roll back to 2.4.0");
    __resetComposerDraftStoreForTests();
    expect(getComposerDraft("bot:main")).toMatchObject({ text: "Roll back to 2.4.0", botTarget: OPS });
    const state = mount(true);
    act(() => state.current.clearAfterSend("Roll back to 2.4.0"));
    expect(getComposerDraft("bot:main").botTarget).toBeUndefined();
  });
  it("stays with the text when storage has no room for the draft's pastes", () => {
    const paste = { id: "p1", text: "x".repeat(4000), byteLength: 4000, lineCount: 1, createdAt: "2026-12-23T00:00:00Z", label: "p", fileName: "p.txt", preview: "x", estimatedTokens: 1, contentHash: "h", canInlineUnwrap: true };
    const write = Storage.prototype.setItem;
    const full = vi.spyOn(Storage.prototype, "setItem").mockImplementation(function (this: Storage, key: string, value: string) {
      if (value.length > 2000) throw new DOMException("full", "QuotaExceededError");
      write.call(this, key, value);
    });
    setComposerDraft("bot:main", { text: "Roll back", largePastes: [paste as never], botTarget: OPS });
    __resetComposerDraftStoreForTests();
    full.mockRestore();
    expect(getComposerDraft("bot:main")).toMatchObject({ text: "Roll back", botTarget: OPS });
  });
  it("is stashed and restored with its text, and is dropped where no bot can be addressed", () => {
    const state = mount(true);
    act(() => { state.current.setDraft("Roll back"); state.current.setBotTarget(OPS); });
    act(() => { state.current.stashCurrentDraft(); });
    expect(state.current.botTarget).toBeNull();
    act(() => state.current.setDraft("For GOAT"));
    act(() => state.current.restoreStashEntry(state.current.stashEntries[0]!));
    expect(state.current).toMatchObject({ draft: "Roll back", botTarget: OPS });
    act(() => state.current.restoreStashEntry(state.current.stashEntries[0]!));
    expect(state.current).toMatchObject({ draft: "For GOAT", botTarget: null });
    const other = mount(false, "t-code");
    act(() => other.current.restoreStashEntry(other.current.stashEntries[0]!));
    expect(other.current).toMatchObject({ draft: "Roll back", botTarget: null });
    expect(other.current.snapshotForSend().botTarget).toBeNull();
  });
  it("is not offered again by ArrowUp once a message went to another bot", () => {
    const state = mount(true);
    act(() => state.current.recordSent("Roll back", undefined, false));
    act(() => { expect(state.current.navigateHistory("backward")).toBe(false); });
    act(() => state.current.recordSent("Hello"));
    act(() => { expect(state.current.navigateHistory("backward")).toBe(true); });
    expect(state.current.draft).toBe("Hello");
  });
  it("is another bot's only, from a chat whose host can route it", () => {
    expect(otherBotTarget(OPS, "main")).toBe(OPS);
    expect(otherBotTarget(OPS, "ops")).toBeNull();
    expect(["/clear", " /Compact "].every(isSessionCommand)).toBe(true);
    expect(["/clear the queue", "clear"].some(isSessionCommand)).toBe(false);
    const row = { card: {} } as never as Parameters<typeof chatAddressesBots>[0];
    expect(chatAddressesBots(row)).toBe(true);
    expect(chatAddressesBots({ ...row, card: { machine: { nodeId: "pc", name: "PC" } } } as never)).toBe(false);
    expect(chatAddressesBots({ ...row, expectedPoolOwner: {} } as never)).toBe(false);
  });
});

it("a bot's chat opened as a thread lets a routed message go once sent, and never offers a failed one to its own composer", () => {
  const entry = (id: string, status: string, routed: boolean) => ({ clientRequestId: id, text: id, status, error: null, createdAt: "2026-12-23T00:00:00Z", mode: "followup", target: { threadId: "t-main" },
    ...(routed ? { contextRecords: [{ kind: "bot", mentionId: "bot_1", ...OPS }] } : {}) });
  let output!: ReturnType<typeof useThreadPendingTimeline>;
  const render = (...outbox: unknown[]) => {
    function Probe() {
      output = useThreadPendingTimeline({ card: { id: "t-main" }, viewId: "t-main", thread: { queued: [], steering: [], starting: [], acceptedClientRequestIds: new Set() }, caughtUp: true,
        hostOutbox: outbox, running: false, fenced: false, connection: "open", client: { resend: vi.fn(), discard: vi.fn() }, copyOutboxToComposer: vi.fn() } as never);
      return null;
    }
    act(() => root.render(createElement(Probe)));
  };
  render(entry("sent", "confirmed", true), entry("going", "sending", true));
  expect(output.outbox.map((o) => o.clientRequestId)).toEqual(["going"]);
  expect(output.hasActiveOutbox).toBe(false);
  render(entry("lost", "failed", true), entry("own", "failed", false));
  expect(output.pending.map((p) => [p.id, p.outbox?.onCopyToComposer !== undefined, p.outbox?.onRetry !== undefined])).toEqual([["lost", false, true], ["own", true, true]]);
});

