// @vitest-environment jsdom
// What a signed-in person typed or sent stays through a host restart (a new token and port each time) and a draft
// also through an app quit, and none of it ever crosses to another account, a signed-out host or a refused device.
import { act, type ReactNode } from "react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { openWindow, renderer, RestartableHost, type AccountAnswer, type Renderer } from "./hostRestart.test-utils.tsx";

// Each fresh renderer loads its modules again.
vi.setConfig({ testTimeout: 30_000 });

const THREAD = "t-copy";
let host: RestartableHost;
const open: Array<{ close(): void }> = [];

beforeEach(() => {
  vi.useFakeTimers();
  localStorage.clear();
  host = new RestartableHost();
});
afterEach(() => {
  for (const window_ of open.splice(0)) window_.close();
  delete window.goat2Host;
  localStorage.clear();
  vi.unstubAllGlobals();
  vi.useRealTimers();
});

/** One window with an editor on the thread's draft; the text field is what a person could type into. */
async function editor(m: Renderer, { path = "/", watch = true, children = null }: { path?: string; watch?: boolean; children?: ReactNode } = {}) {
  let key = "";
  function Editor() {
    const client = m.provider.useClient();
    m.provider.useThread(watch ? THREAD : null);
    key = m.drafts.composerDraftKeyForThread(THREAD);
    const draft = m.drafts.useComposerDraft(key);
    const waiting = m.provider.useHostSelector((s) => s.outbox);
    return <>
      <textarea value={draft.text} onChange={() => {}} data-scope={client.storageScope} />
      <ul>{waiting.map((entry) => <li key={entry.clientRequestId} data-status={entry.status}>{entry.text}</li>)}</ul>
    </>;
  }
  const view = openWindow(m, host, <><Editor />{children}</>, path);
  open.push(view);
  await view.pass();
  return {
    ...view,
    key: () => key,
    field: () => view.container.querySelector("textarea"),
    type: (text: string) => act(() => { m.drafts.setComposerDraftText(key, text); }),
    async send(text: string) {
      act(() => { view.client().sendMessage({ threadId: THREAD }, text, "followup"); });
      await view.pass(50);
    },
    waiting: () => [...view.container.querySelectorAll("li")].map((row) => [row.textContent, row.getAttribute("data-status")]),
    close() { open.splice(open.indexOf(view), 1); view.close(); },
  };
}

describe("drafts of a signed-in desktop owner", () => {
  it("keeps text, long pastes, context chips and the addressed bot through a host restart", async () => {
    host.start();
    const m = await renderer();
    const app = await editor(m);
    const { createLargePasteChip } = await import("../composer/largePaste.ts");
    const paste = createLargePasteChip("line\n".repeat(400), { existingNames: [] });
    const chips = { pullRequestChips: [], skillChips: [{ source: "$review", name: "review", label: "Review" }] };
    act(() => {
      m.drafts.setComposerDraft(app.key(), { text: "half a thought $review", largePastes: [paste], botTarget: { botId: "scout", name: "Scout" } });
      m.drafts.setComposerDraftChips(app.key(), chips);
    });
    const typed = m.drafts.getComposerDraft(app.key());
    host.stop();
    await app.pass();
    expect(app.field()?.value).toBe("half a thought $review");
    host.start();
    await app.pass();
    expect(app.field()?.value).toBe("half a thought $review");
    expect(m.drafts.getComposerDraft(app.key())).toEqual(typed);
    expect(typed.draftChips).toEqual(chips);
  });

  it("keeps the draft through an app quit and update, whose host has a new token", async () => {
    host.start();
    const first = await editor(await renderer());
    first.type("written before the update");
    first.close();
    host.stop();
    host.start();
    const next = await editor(await renderer());
    expect(next.field()?.value).toBe("written before the update");
  });

  it.each<[string, AccountAnswer]>([["another account", "someone-else"], ["a signed-out host", null], ["a refused device", "refused"], ["a forbidden device", "forbidden"]])(
    "shows nothing of it to %s after a host restart", async (_name, answer) => {
      host.start();
      const app = await editor(await renderer());
      app.type("only for the owner");
      await app.send("sent by the owner");
      host.stop();
      host.account = answer;
      host.start();
      await app.pass(40_000);
      expect(app.container.textContent).not.toContain("the owner");
      expect(app.field()?.value).toBe("");
      // The owner signs in again: a sign-out, a refusal or another account in between ended what was kept.
      host.account = "owner";
      host.stop();
      host.start();
      await app.pass(40_000);
      expect(app.field()?.value).toBe("");
      expect(app.waiting()).toEqual([]);
    });

  it.each<[string, AccountAnswer]>([["another account", "someone-else"], ["a sign-out while the app was closed", null]])(
    "shows nothing of it after %s", async (_name, answer) => {
      host.start();
      const first = await editor(await renderer());
      first.type("only for the owner");
      first.close();
      host.account = answer;
      host.start();
      const next = await editor(await renderer());
      expect(next.field()?.value).toBe("");
      if (answer !== null) return;
      next.close();
      host.account = "owner";
      host.start();
      expect((await editor(await renderer())).field()?.value).toBe("");
    });

  it("leaves a draft kept under a host token where it is, unread", async () => {
    const old = JSON.stringify({ version: 1, byKey: { ["0".repeat(64) + ":" + THREAD]: { text: "from an earlier version", largePastes: [], updatedAt: 1 } } });
    localStorage.setItem("goat2:composer-drafts:v1", old);
    host.start();
    const app = await editor(await renderer());
    expect(app.field()?.value).toBe("");
    app.type("new text");
    app.close();
    expect(localStorage.getItem("goat2:composer-drafts:v1")).toContain("from an earlier version");
  });

  it("keeps a ?host= page's drafts bound to its host and credential", async () => {
    host.start();
    delete window.goat2Host;
    const page = async (port: number, token: string) => editor(await renderer(), { path: `/?host=ws://127.0.0.1:${port}/ws&token=${token}` });
    const m = await page(5100, "page-a");
    m.type("typed on page A");
    m.close();
    for (const [port, token] of [[5100, "page-b"], [5200, "page-a"]] as const) {
      const other = await page(port, token);
      expect(other.field()?.getAttribute("data-scope")).not.toMatch(/^volatile:/);
      expect(other.field()?.value).toBe("");
      other.close();
    }
    expect((await page(5100, "page-a")).field()?.value).toBe("typed on page A");
  });
});
describe("messages waiting to be sent while the host restarts", () => {
  /** A window whose host stopped, with two messages sent meanwhile. */
  async function waitingApp() {
    const token = host.start();
    const m = await renderer();
    const app = await editor(m);
    host.stop();
    await app.pass();
    await app.send("first waiting");
    await app.send("second waiting");
    expect(app.waiting()).toEqual([["first waiting", "queued"], ["second waiting", "queued"]]);
    return { app, m, token, sent: host.accepted(THREAD) };
  }

  it("sends them once, in order, when the same account is confirmed on the new endpoint", async () => {
    const { app, sent } = await waitingApp();
    const token = host.start();
    await app.pass(2_000);
    expect(host.accepted(THREAD)).toEqual([...sent, "first waiting", "second waiting"]);
    expect(host.inputs.map((input) => [input.token, input.text])).toEqual([[token, "first waiting"], [token, "second waiting"]]);
    host.stop();
    host.start();
    await app.pass(2_000);
    expect(host.accepted(THREAD)).toEqual([...sent, "first waiting", "second waiting"]);
    expect(app.waiting()).toEqual([]);
  });

  it.each<[string, AccountAnswer]>([["503 while Pen starts", "starting"], ["a network error", "network-error"], ["no answer at all", "never"]])(
    "keeps them through %s and a second restart, and sends nothing before the account is confirmed", async (_name, answer) => {
      const { app, sent } = await waitingApp();
      app.type("half a thought");
      host.account = answer;
      host.start();
      await app.pass(120_000);
      host.stop();
      await app.pass(5_000);
      host.start();
      await app.pass(120_000);
      expect(host.inputs).toEqual([]);
      // Nothing to type into while nobody knows whose text it would be, and the window says why.
      expect(app.field()).toBeNull();
      expect(app.container.textContent).toContain("your account");
      expect(app.container.textContent).not.toContain("first waiting");
      host.account = "owner";
      if (answer === "never") { host.stop(); host.start(); }
      await app.pass(20_000);
      expect(host.accepted(THREAD)).toEqual([...sent, "first waiting", "second waiting"]);
      expect(app.field()?.value).toBe("half a thought");
    });

  it("tries again in place: a reload would lose what waits in this window", async () => {
    const { app, sent } = await waitingApp();
    host.account = "starting";
    host.start();
    await app.pass(60_000);
    host.account = "owner";
    act(() => { app.container.querySelector<HTMLButtonElement>("[data-boot-retry]")!.click(); });
    await app.pass(2_000);
    expect(host.accepted(THREAD)).toEqual([...sent, "first waiting", "second waiting"]);
  });

  it.each<[string, AccountAnswer]>([["another account", "someone-else"], ["a signed-out host", null], ["a refused device", "refused"], ["a forbidden device", "forbidden"]])(
    "drops them for %s, also after a wait and when the owner comes back", async (_name, answer) => {
      const { app } = await waitingApp();
      host.account = "starting";
      host.start();
      await app.pass(40_000);
      host.account = answer;
      await app.pass(40_000);
      expect(app.field()).not.toBeNull();
      expect(app.waiting()).toEqual([]);
      host.account = "owner";
      host.stop();
      host.start();
      await app.pass(40_000);
      expect(app.waiting()).toEqual([]);
      expect(host.inputs).toEqual([]);
    });

  it("drops them when another window signs out meanwhile", async () => {
    const { app, m } = await waitingApp();
    host.account = "starting";
    host.start();
    await app.pass();
    const generation = Object.keys(localStorage).find((key) => key.startsWith("goat2.session-generation")) ?? "goat2.session-generation.v1";
    localStorage.setItem(generation, "another-window");
    act(() => { window.dispatchEvent(new StorageEvent("storage", { key: generation, newValue: "another-window" })); });
    host.account = "owner";
    await act(async () => { await m.account.refreshCloudAccountStatus(); });
    await app.pass(2_000);
    expect(host.inputs).toEqual([]);
    expect(app.waiting()).toEqual([]);
  });

  it("shows a message the old host accepted before it died as not confirmed until the new host's log names it", async () => {
    host.start();
    const app = await editor(await renderer());
    host.dieAfterAccept = true;
    await app.send("accepted, never answered");
    expect(app.waiting()).toEqual([["accepted, never answered", "unconfirmed"]]);
    host.start();
    await app.pass(10_000);
    expect(app.waiting()).toEqual([]);
    expect(host.inputs).toHaveLength(1);
    expect(host.accepted(THREAD).filter((text) => text === "accepted, never answered")).toHaveLength(1);
  });

  it("sends such a message again only when asked, under its own request id, and the host drops the repeat", async () => {
    host.start();
    // Another thread is open: this window never reads the log that names the message.
    const app = await editor(await renderer(), { watch: false });
    host.dieAfterAccept = true;
    await app.send("accepted, never answered");
    host.start();
    await app.pass(10_000);
    expect(host.inputs).toHaveLength(1);
    const [entry] = app.client().getSnapshot().outbox;
    expect(entry?.status).toBe("unconfirmed");
    act(() => { app.client().resend(entry!.clientRequestId); });
    await app.pass(2_000);
    expect(host.inputs.map((input) => input.clientRequestId)).toEqual([entry!.clientRequestId, entry!.clientRequestId]);
    expect(host.accepted(THREAD).filter((text) => text === "accepted, never answered")).toHaveLength(1);
    expect(app.waiting()).toEqual([["accepted, never answered", "confirmed"]]);
  });

  it("does not send again by itself what may have arrived, and shows it as not confirmed", async () => {
    host.start();
    const app = await editor(await renderer());
    // The process dies before it writes the message to its log.
    const thread = host.world.threads[THREAD]!;
    const lines = [...thread.lines];
    host.dieAfterAccept = true;
    await app.send("lost on the way");
    thread.lines = lines;
    await app.pass();
    host.start();
    await app.pass(10_000);
    expect(host.inputs).toHaveLength(1);
    expect(app.waiting()).toEqual([["lost on the way", "unconfirmed"]]);
    act(() => { app.client().resend(app.client().getSnapshot().outbox[0]!.clientRequestId); });
    await app.pass(2_000);
    expect(host.accepted(THREAD).filter((text) => text === "lost on the way")).toHaveLength(1);
  });

  it("writes neither the messages nor a key for them in plain text, and removes the old host's sealed list", async () => {
    const { app, token } = await waitingApp();
    const outboxes = () => Object.keys(localStorage).filter((key) => key.startsWith("goat2.outbox."));
    const old = outboxes();
    expect(old).toHaveLength(1);
    host.account = "starting";
    host.start();
    await app.pass(1_000);
    const names = Object.keys(localStorage).sort();
    expect(JSON.stringify(localStorage)).not.toMatch(/waiting/);
    host.account = "owner";
    await app.pass(10_000);
    const disk = JSON.stringify(localStorage);
    expect(disk).not.toMatch(/waiting/);
    expect(disk).not.toContain(token);
    expect(names.filter((name) => /key|secret/i.test(name))).toEqual([]);
    expect(outboxes()).toHaveLength(1);
    expect(outboxes()).not.toEqual(old);
  });
});
describe("an open question's answer and the message set aside for it", () => {
  const ask = () => {
    const thread = host.world.threads[THREAD]!;
    const at = "2026-11-28T06:41:00.000Z";
    const seq = thread.lines.length;
    const add = (line: object) => { thread.lines.push({ v: 1, seq: thread.lines.length + 1, at, ...line } as never); };
    add({ type: "item.completed", runId: "r-ask", engineLocator: null, item: {
      id: "ask", threadId: THREAD, runId: "r-ask", ordinal: seq, status: "waiting", startedAt: at, completedAt: null, updatedAt: at,
      type: "user_input_request", requestId: "req-1", questions: [{ id: "cache", header: "Cache", question: "Which cache?", options: [], allowCustomAnswer: true }],
    } });
    add({ type: "request.opened", requestId: "req-1", runId: "r-ask", itemId: "ask", kind: "question", summary: "Which cache?" });
    thread.card = { ...thread.card, appliedSeq: thread.lines.length };
    return () => { add({ type: "request.resolved", requestId: "req-1", outcome: "answered" }); thread.card = { ...thread.card, appliedSeq: thread.lines.length }; };
  };
  /** The composer's text field over the needs-you dock, as a thread's composer wires them. */
  async function asked(m: Renderer) {
    let input: (text: string) => void = () => {};
    let asking = false;
    function Composer() {
      const thread = m.provider.useThread(THREAD);
      const draft = m.drafts.useComposerDraft(m.drafts.composerDraftKeyForThread(THREAD));
      const dock = m.dock.useComposerDock({ threadId: THREAD, openRequests: thread.openRequests, requestItems: thread.requestItems, hasOlder: false, draft: draft.text, setDraft: draft.setText });
      input = dock.onInput;
      asking = dock.active === "question";
      return null;
    }
    const app = await editor(m, { children: <Composer /> });
    await app.pass(2_000);
    return { ...app, asking: () => asking, input: async (text: string) => { act(() => input(text)); await app.pass(50); } };
  }

  it("come back together after a host restart and after an app quit, and the answer never turns into a message", async () => {
    host.start();
    const app = await asked(await renderer());
    await app.input("the message I was writing");
    const answered = ask();
    host.stop();
    host.start();
    await app.pass(2_000);
    expect(app.asking()).toBe(true);
    expect(app.field()?.value).toBe("");
    await app.input("the staging cache");
    host.stop();
    await app.pass();
    // No question can be answered without a host: the person's own message is back in the field meanwhile.
    expect(app.field()?.value).toBe("the message I was writing");
    host.start();
    await app.pass(2_000);
    expect(app.asking()).toBe(true);
    expect(app.field()?.value).toBe("the staging cache");
    app.close();

    host.stop();
    host.start();
    const next = await asked(await renderer());
    expect(next.asking()).toBe(true);
    expect(next.field()?.value).toBe("the staging cache");
    next.close();
    expect(localStorage.getItem("goat2:composer-drafts:v1")).toContain("the staging cache");

    // Answered elsewhere meanwhile: the message is back, and nothing of the answer stays on disk.
    answered();
    host.start();
    const last = await asked(await renderer());
    expect(last.asking()).toBe(false);
    expect(last.field()?.value).toBe("the message I was writing");
    last.close();
    expect(localStorage.getItem("goat2:composer-drafts:v1")).not.toContain("the staging cache");
  });

  it("are not shown to another account", async () => {
    host.start();
    ask();
    const app = await asked(await renderer());
    await app.input("the staging cache");
    host.stop();
    host.account = "someone-else";
    host.start();
    await app.pass(2_000);
    expect(app.asking()).toBe(true);
    expect(app.field()?.value).toBe("");
  });
});
