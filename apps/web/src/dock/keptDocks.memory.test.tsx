// @vitest-environment jsdom
// What the kept docks (keptDocks.ts) hold of a chat that is gone. The map lives as long as the page and gets an entry for every
// thread a person opens, so a function of the chat in it keeps that chat's component, its page elements and its transcript.
import { setFlagsFromString } from "node:v8";
import { runInNewContext } from "node:vm";
import { act, useState } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, beforeAll, describe, expect, it } from "vitest";
import { getComposerDraft, setComposerDraftText } from "../composer/composerDraftStore.ts";
import { item } from "../host/fakeHost.ts";
import type { HostClient } from "../host/client.ts";
import { createOwnerHandover } from "../host/ownerHandover.ts";
import type { TurnItem } from "../host/wire.ts";
import { DOCK_PANELS } from "./deferredDockPanels.tsx";
import { dockKeys, keptDocks, resetKeptRequestDocksForTests } from "./keptDocks.ts";
import type { Goat2OpenRequest } from "./requests.ts";
import { useV1RequestDock } from "./useRequestDock.tsx";

(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;

setFlagsFromString("--expose-gc");
const collect = runInNewContext("gc") as () => void;

const T = "2026-12-05T09:00:00.000Z";
const VISITS = 8;
const OPEN: ReadonlyArray<Goat2OpenRequest> = [{ requestId: "req-q", runId: "r1", itemId: "it-q", kind: "question", summary: "Which cache?", at: T }];
const question = (threadId: string): TurnItem =>
  item(threadId, "r1", "it-q", T, {
    type: "user_input_request",
    requestId: "req-q",
    questions: [{ id: "notes", header: "Notes", question: "Which cache?", options: [], allowCustomAnswer: true }],
  });

beforeAll(async () => { await Promise.all(DOCK_PANELS.map((panel) => panel.preload())); }, 60_000);
afterEach(() => resetKeptRequestDocksForTests());

interface ChatInput {
  readonly thread: string;
  readonly draftScope?: string;
  readonly draftKey?: string;
  readonly text?: string;
  readonly open?: ReadonlyArray<Goat2OpenRequest>;
}

/** Shows one chat and leaves it again; answers a weak reference to something only that chat's setDraft holds. */
function visit({ thread, draftScope, draftKey, text = "", open = [] }: ChatInput): WeakRef<object> {
  const own = { transcript: new Array<number>(1_000).fill(0) };
  function Chat() {
    const [draft, setDraftText] = useState(text);
    const setDraft = (next: string) => {
      if (own.transcript.length > 0) setDraftText(next);
      if (draftKey) setComposerDraftText(draftKey, next);
    };
    const dock = useV1RequestDock({
      threadId: thread,
      ...(draftScope ? { draftScope } : {}),
      ...(draftKey ? { messageDraftKey: draftKey } : {}),
      openRequests: open,
      requestItems: { "req-q": question(thread) },
      draft,
      setDraft,
      resolve: async () => null,
    });
    return <div>{dock.drawer}</div>;
  }
  const container = document.createElement("div");
  const root = createRoot(container);
  act(() => root.render(<Chat />));
  act(() => root.unmount());
  return new WeakRef(own);
}

async function alive(chats: ReadonlyArray<WeakRef<object>>): Promise<number> {
  for (let i = 0; i < 4; i++) {
    // V8 lets go of what a WeakRef was asked for only after the running job: one turn of the event loop, no waiting time.
    await new Promise<void>((resolve) => setImmediate(resolve));
    collect();
  }
  return chats.filter((chat) => chat.deref() !== undefined).length;
}

describe("a chat that is gone", () => {
  it("is not held for each thread that was opened", async () => {
    const chats = Array.from({ length: VISITS }, (_, n) => visit({ thread: "t-" + n }));
    expect(keptDocks.size).toBe(VISITS);
    // React may keep the last tree it drew.
    expect(await alive(chats)).toBeLessThanOrEqual(1);
  });

  it("is not held by the next visit to the same thread", async () => {
    const chats = Array.from({ length: VISITS }, () => visit({ thread: "t-same" }));
    expect(await alive(chats)).toBeLessThanOrEqual(1);
  });

  it("is not held while its message waits for an open question, when the message has a draft of its own", async () => {
    const chats = Array.from({ length: VISITS }, (_, n) => visit({ thread: "t-" + n, draftKey: "thread:t-" + n, text: "Write the notes", open: OPEN }));
    expect([...keptDocks.values()].map((dock) => dock.message)).toEqual(Array(VISITS).fill("Write the notes"));
    expect(await alive(chats)).toBeLessThanOrEqual(1);
  });
});

describe("the message set aside for a question", () => {
  const client = { rendererSession: "session-1", outbox: { list: () => [] } } as unknown as HostClient;

  it("goes back into its draft when the host goes away after the chat was left", () => {
    const { key } = dockKeys(client, [undefined, "t-1"]);
    visit({ thread: "t-1", draftScope: key, draftKey: "thread:t-1", text: "Write the notes", open: OPEN });
    // The question had the box: its draft is an answer, still empty.
    expect(getComposerDraft("thread:t-1").text).toBe("");
    createOwnerHandover(() => "outbox").leave(client, true);
    expect(getComposerDraft("thread:t-1").text).toBe("Write the notes");
    expect(keptDocks.get(key)?.message).toBeNull();
  });

  it("goes back through the composer itself when that has no draft key", () => {
    const { key } = dockKeys(client, [undefined, "t-2"]);
    visit({ thread: "t-2", draftScope: key, text: "Write the notes", open: OPEN });
    const put: string[] = [];
    const kept = keptDocks.get(key)!;
    expect(kept.restore).toBeTypeOf("function");
    keptDocks.set(key, { ...kept, restore: (message) => { put.push(message); } });
    createOwnerHandover(() => "outbox").leave(client, true);
    expect(put).toEqual(["Write the notes"]);
  });
});
