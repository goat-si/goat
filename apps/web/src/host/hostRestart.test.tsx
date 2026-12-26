// @vitest-environment jsdom
// What a signed-in person typed or sent stays through a host restart (a new token and port each time) and a draft
// also through an app quit, and none of it ever crosses to another account, a signed-out host or a refused device.
import type { QuotedMessage } from "@goat2/contracts-rs";
import { act, useEffect, type ReactNode } from "react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { openEditor, renderer, RestartableHost, type AccountAnswer, type Renderer } from "../test/restartableHost.tsx";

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

const editor = (m: Renderer, options?: Parameters<typeof openEditor>[3]) => openEditor(m, host, open, options);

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
    "keeps them through %s and a second restart, and sends none of them before the account is confirmed", async (_name, answer) => {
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
      expect(app.field()?.value ?? "").toBe("");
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
    await app.pass(16_000);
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
    host.dropNext = true;
    await app.send("lost on the way");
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
      const dock = m.dock.useComposerDock({ threadId: THREAD, openRequests: thread.openRequests, requestItems: thread.requestItems, hasOlder: false, draft: draft.text, messageDraftKey: m.drafts.composerDraftKeyForThread(THREAD), setDraft: draft.setText });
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

  it("join an answer typed while the account was not confirmed, and no window shows the earlier one before that", async () => {
    host.start();
    const app = await asked(await renderer());
    await app.input("the message I was writing");
    const answered = ask();
    host.stop();
    host.start();
    await app.pass(2_000);
    await app.input("the staging cache");
    // The new endpoint is there at once: no moment without a host puts the message back first.
    host.account = "network-error";
    host.start();
    await app.pass(2_000);
    expect(app.asking()).toBe(true);
    expect(app.field()?.value).toBe("");
    await app.input("or the shared one");
    host.account = "owner";
    await app.pass(15_000);
    expect(app.asking()).toBe(true);
    expect(app.field()?.value).toBe("the staging cache\n\nor the shared one");
    answered();
    host.stop();
    host.start();
    await app.pass(2_000);
    expect(app.asking()).toBe(false);
    expect(app.field()?.value).toBe("the message I was writing");
  });

  it("keep the message set aside before a quit when the account is confirmed late, with what was typed meanwhile", async () => {
    host.start();
    const app = await asked(await renderer());
    await app.input("the message I was writing");
    const answered = ask();
    host.stop();
    host.start();
    await app.pass(2_000);
    await app.input("the staging cache");
    expect(app.field()?.value).toBe("the staging cache");
    app.close();

    host.account = "network-error";
    host.start();
    const next = await asked(await renderer());
    expect(next.asking()).toBe(true);
    expect(next.field()?.value).toBe("");
    await next.input("or the shared one");
    host.account = "owner";
    await next.pass(15_000);
    expect(next.asking()).toBe(true);
    expect(next.field()?.value).toBe("the staging cache\n\nor the shared one");
    answered();
    host.stop();
    host.start();
    await next.pass(2_000);
    expect(next.asking()).toBe(false);
    expect(next.field()?.value).toBe("the message I was writing");
  });

  it("keep a message typed before the late confirmation beside the one set aside, out of the answer", async () => {
    host.start();
    const app = await asked(await renderer());
    await app.input("the message I was writing");
    const answered = ask();
    host.stop();
    host.start();
    await app.pass(2_000);
    await app.input("the staging cache");
    app.close();

    answered();
    host.account = "network-error";
    host.start();
    const next = await asked(await renderer());
    expect(next.asking()).toBe(false);
    await next.input("typed meanwhile");
    host.account = "owner";
    await next.pass(15_000);
    expect(next.field()?.value).toBe("the message I was writing\n\ntyped meanwhile");
  });

  it("keep both quotes when the message set aside and the one typed before the late confirmation each have one", async () => {
    host.start();
    const m = await renderer();
    const app = await asked(m);
    await app.input("the message I was writing");
    act(() => { m.drafts.setComposerDraftQuote(app.key(), { excerpt: "The first answer", messageId: "m-1" }); });
    const answered = ask();
    host.stop();
    host.start();
    await app.pass(2_000);
    app.close();

    answered();
    host.account = "network-error";
    host.start();
    const later = await renderer();
    const next = await asked(later);
    await next.input("typed meanwhile");
    act(() => { later.drafts.setComposerDraftQuote(next.key(), { excerpt: "The second answer", messageId: "m-2" }); });
    host.account = "owner";
    await next.pass(15_000);
    expect(later.drafts.getComposerDraft(next.key())).toMatchObject({
      text: "the message I was writing\n\n> The second answer\n\ntyped meanwhile", quotedMessage: { messageId: "m-1" },
    });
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
describe("while nobody has said whose account it is", () => {
  const notice = (app: { container: HTMLElement }) => app.container.querySelector("[data-owner-pending]");
  /** A window whose host restarted with a draft and a message kept, and whose account cannot be read. */
  async function unanswered(answer: AccountAnswer = "starting", quote?: QuotedMessage) {
    host.start();
    const m = await renderer();
    const app = await editor(m, { children: <m.pending.OwnerPendingNotice /> });
    app.type("the earlier draft");
    if (quote) act(() => { m.drafts.setComposerDraftQuote(app.key(), quote); });
    host.stop();
    await app.pass();
    await app.send("kept message");
    host.account = answer;
    host.start();
    await app.pass(1_000);
    return { app, m, sent: host.accepted(THREAD) };
  }

  it("shows the boot screen only as long as a window waits today, then opens for work, although Pen never answers", async () => {
    const { app, sent } = await unanswered();
    expect(app.field()).toBeNull();
    expect(app.container.textContent).toContain("Checking your account");
    await app.pass(26_000);
    expect(app.field()).toBeNull();
    await app.pass(2_000);
    expect(app.field()?.value).toBe("");
    expect(app.waiting()).toEqual([]);
    expect(notice(app)?.textContent).toContain("not confirmed yet");
    expect(app.container.textContent).not.toMatch(/earlier draft\b(?!s)|kept message/);
    app.type("new work");
    await app.send("new message");
    await app.pass(4 * 60 * 60_000);
    expect(app.field()?.value).toBe("new work");
    expect(host.accepted(THREAD)).toEqual([...sent, "new message"]);
    expect(notice(app)).not.toBeNull();
  });

  it("counts the boot screen's time from this wait, not from the page load, through further restarts in it", async () => {
    host.start();
    const m = await renderer();
    const app = await editor(m);
    await app.pass(60_000);
    const restart = async (after: number) => { host.stop(); host.account = "starting"; host.start(); await app.pass(after); };
    /** How long the screen says it has been waiting, in ms. The late text comes at 15000. */
    const waited = () => -Number.parseInt(app.container.querySelector<HTMLElement>("[data-boot-shell]")!.style.getPropertyValue("--goat-boot-t"), 10);
    await restart(1_500);
    expect(waited()).toBeLessThan(1_500);
    await app.pass(8_500);
    await restart(1_000);
    expect(waited()).toBeGreaterThanOrEqual(9_000);
    expect(waited()).toBeLessThan(12_000);
    host.account = "owner";
    await app.pass(15_000);
    expect(app.container.querySelector("[data-boot-shell]")).toBeNull();
    await app.pass(60_000);
    await restart(1_500);
    expect(waited()).toBeLessThan(1_500);
  });

  it("opens at the same time however often the person tries again on the boot screen", async () => {
    const { app } = await unanswered();
    const click = () => act(async () => { app.container.querySelector<HTMLButtonElement>("[data-boot-retry]")!.click(); });
    await app.pass(14_000);
    await click();
    await click();
    await app.pass(5_000);
    await click();
    await app.pass(7_000);
    expect(app.field()).toBeNull();
    await app.pass(2_000);
    expect(app.field()?.value).toBe("");
  });

  it("puts the earlier draft and what was typed since together, and sends the kept message, once the same account answers", async () => {
    const { app, m, sent } = await unanswered();
    await app.pass(60_000);
    app.type("typed since");
    // The next restart in between takes nothing away, and a message without a host waits for it.
    host.stop();
    await app.pass(1_000);
    await app.send("sent since");
    host.start();
    await app.pass(60_000);
    expect(app.field()?.value).toBe("typed since");
    expect(host.accepted(THREAD)).toEqual([...sent, "sent since"]);
    host.account = "owner";
    await app.pass(15_000);
    expect(app.field()?.value).toBe("the earlier draft\n\ntyped since");
    expect(notice(app)).toBeNull();
    expect(host.accepted(THREAD)).toEqual([...sent, "sent since", "kept message"]);
    app.close();
    expect(Object.keys((JSON.parse(localStorage.getItem("goat2:composer-drafts:v1")!) as { byKey: object }).byKey)).toHaveLength(1);
    expect(m.identity.hostAccountAnswered()).toBe(true);
  });

  const early = { excerpt: "The first answer", messageId: "m-1" };
  const late = { excerpt: "The second answer", messageId: "m-2" };
  it.each([
    ["the draft takes it", undefined, late, "the earlier draft\n\ntyped since"],
    ["the earlier one stays and the later one is written above its words", early, early, "the earlier draft\n\n> The second answer\n\ntyped since"],
  ])("keeps a quote chosen while the account was not confirmed: %s", async (_name, before, kept, text) => {
    const { app, m } = await unanswered("starting", before);
    await app.pass(60_000);
    app.type("typed since");
    act(() => { m.drafts.setComposerDraftQuote(app.key(), late); });
    host.account = "owner";
    await app.pass(15_000);
    expect(m.drafts.getComposerDraft(app.key())).toMatchObject({ text, quotedMessage: kept });
  });

  it("opens at once for a network error, as today, and still brings everything back", async () => {
    const { app, sent } = await unanswered("network-error");
    expect(app.field()?.value).toBe("");
    app.type("typed since");
    host.account = "owner";
    await app.pass(15_000);
    expect(app.field()?.value).toBe("the earlier draft\n\ntyped since");
    expect(host.accepted(THREAD)).toEqual([...sent, "kept message"]);
  });

  it.each<[string, AccountAnswer]>([["another account", "someone-else"], ["a signed-out host", null], ["a refused device", "refused"]])(
    "drops what was typed since for %s", async (_name, answer) => {
      const { app, sent } = await unanswered();
      await app.pass(60_000);
      app.type("typed since");
      host.account = answer;
      // A refusal stands only once no new token came for a while.
      await app.pass(40_000);
      expect(app.field()?.value).toBe("");
      expect(app.waiting()).toEqual([]);
      expect(notice(app)).toBeNull();
      host.account = "owner";
      host.stop();
      host.start();
      await app.pass(40_000);
      expect(app.field()?.value).toBe("");
      expect(host.accepted(THREAD)).toEqual(sent);
    });

  /** An app that starts while Pen does not answer. Its last run left a draft. */
  async function coldStart(localUse = false) {
    host.start();
    const first = await editor(await renderer());
    first.type("from the last run");
    first.close();
    host.stop();
    if (localUse) localStorage.setItem("goat2.authGate.skippedLocal", "1");
    host.account = "starting";
    host.start();
    const m = await renderer();
    const app = await editor(m, { children: <m.pending.OwnerPendingNotice /> });
    await app.pass(40_000);
    expect(app.field()?.value).toBe("");
    // The window cannot know that anyone was signed in: someone signed out sees what they see today.
    expect(notice(app)).toBeNull();
    app.type("typed before the answer");
    return { app, m };
  }

  it("gives what was typed on a cold start to the first account the host confirms, beside the draft of the last run", async () => {
    const { app } = await coldStart();
    host.stop();
    host.start();
    await app.pass(40_000);
    expect(app.field()?.value).toBe("typed before the answer");
    host.account = "owner";
    await app.pass(15_000);
    expect(app.field()?.value).toBe("from the last run\n\ntyped before the answer");
  });

  it.each(["before this start", "in this window"])(
    "gives it to the first confirmed account for someone who chose local use %s", async (when) => {
      const { app, m } = await coldStart(when === "before this start");
      if (when === "in this window") act(() => { m.account.skipCloudAuthGateLocally(); });
      expect(localStorage.getItem("goat2.authGate.skippedLocal")).toBe("1");
      expect(m.identity.hostAccountAnswered()).toBe(false);
      app.type("typed in local use");
      const session = app.client().rendererSession;
      host.account = "owner";
      await app.pass(15_000);
      // The workspace opened again, under the account.
      expect(app.client().rendererSession).not.toBe(session);
      expect(app.field()?.value).toBe("from the last run\n\ntyped in local use");
    });

  it("drops it when that account comes from a sign-in in this window, or after a signed-out answer", async () => {
    const signIn = await coldStart();
    const login = { deviceCode: "d", userCode: "U", verificationUri: "https://example.test", provider: "google", intervalSec: 5, expiresAtMs: Date.now() + 600_000 };
    const plain = host.accountFetch;
    signIn.m.account.__resetCloudAccountStoreForTests({ fetchImpl: async (url, init) => init?.method === "POST" ? Response.json(login) : plain(url, init) });
    await act(async () => { await signIn.m.account.beginCloudSignIn("google"); });
    expect(signIn.m.identity.hostAccountAnswered()).toBe(true);
    host.account = "someone-else";
    await signIn.app.pass(15_000);
    expect(signIn.app.field()?.getAttribute("data-scope")).not.toMatch(/^volatile:/);
    expect(signIn.app.field()?.value).toBe("");
    signIn.app.close();

    const signedOut = await coldStart();
    host.account = null;
    await signedOut.app.pass(15_000);
    host.account = "owner";
    await act(async () => { await signedOut.m.account.refreshCloudAccountStatus(); });
    await signedOut.app.pass(1_000);
    expect(signedOut.app.field()?.getAttribute("data-scope")).not.toMatch(/^volatile:/);
    expect(signedOut.app.field()?.value).not.toContain("typed before the answer");
  });

  it("leaves a signed-out person's window as it is: nothing moves at a restart and nothing keeps asking", async () => {
    host.account = null;
    host.start();
    const app = await editor(await renderer());
    app.type("typed signed out");
    const asked = vi.spyOn(host, "accountAsked");
    await app.pass(120_000);
    expect(asked).not.toHaveBeenCalled();
    host.stop();
    host.start();
    await app.pass(2_000);
    expect(app.field()?.value).toBe("");
  });
});
describe("a host service that starts again on its own port, before the app knows its new token", () => {
  /** An owner with a draft and a waiting message; the new process refuses the old token, at the socket and the account. */
  async function refusedOldToken() {
    host.start();
    const m = await renderer();
    const app = await editor(m, { children: <m.pending.OwnerPendingNotice /> });
    app.type("the earlier draft");
    const noticed = host.restartService();
    await app.send("waited for the host");
    const sent = host.accepted(THREAD);
    await app.pass(1_000);
    const ask = async () => { await act(async () => { await m.account.refreshCloudAccountStatus({ silent: true, immediate: true }); }); await app.pass(500); };
    await ask();
    return { app, m, noticed, ask, sent };
  }
  const refusedAt = () => new Set(host.refusals.map((refusal) => refusal.at));

  it("keeps draft and message through the refused old token, shows neither meanwhile, and sends once under the new one", async () => {
    const { app, noticed, sent } = await refusedOldToken();
    expect(refusedAt()).toEqual(new Set(["account", "socket"]));
    expect(app.field()?.value).toBe("");
    expect(app.waiting()).toEqual([]);
    expect(app.container.textContent).toContain("not confirmed yet");
    expect(app.client().getSnapshot().accessRefused ?? null).toBeNull();
    app.type("typed meanwhile");
    await app.pass(12_000);
    expect(host.accepted(THREAD)).toEqual(sent);
    noticed();
    await app.pass(3_000);
    expect(app.field()?.value).toBe("the earlier draft\n\ntyped meanwhile");
    expect(app.container.textContent).not.toContain("not confirmed yet");
    expect(host.accepted(THREAD)).toEqual([...sent, "waited for the host"]);
    await app.pass(60_000);
    expect(host.accepted(THREAD)).toEqual([...sent, "waited for the host"]);
  });

  it("keeps them when the old token is refused again and again before the new one comes", async () => {
    const { app, noticed, ask, sent } = await refusedOldToken();
    for (let i = 0; i < 3; i += 1) { await ask(); await app.pass(4_000); }
    expect(host.refusals.filter((refusal) => refusal.at === "account").length).toBeGreaterThan(2);
    expect(host.refusals.filter((refusal) => refusal.at === "socket").length).toBeGreaterThan(1);
    noticed();
    await app.pass(3_000);
    expect(app.field()?.value).toBe("the earlier draft");
    expect(host.accepted(THREAD)).toEqual([...sent, "waited for the host"]);
  });

  it("keeps them when only the socket was refused", async () => {
    host.start();
    const app = await editor(await renderer());
    app.type("the earlier draft");
    const noticed = host.restartService();
    await app.send("waited for the host");
    await app.pass(1_000);
    expect(refusedAt()).toEqual(new Set(["socket"]));
    expect(app.field()?.value).toBe("");
    noticed();
    await app.pass(3_000);
    expect(app.field()?.value).toBe("the earlier draft");
    expect(host.accepted(THREAD).filter((text) => text === "waited for the host")).toHaveLength(1);
  });

  it("drops them when another account answers under the new token", async () => {
    const { app, noticed, sent } = await refusedOldToken();
    app.type("typed meanwhile");
    host.account = "someone-else";
    noticed();
    await app.pass(3_000);
    expect(app.field()?.getAttribute("data-scope")).not.toMatch(/^volatile:/);
    expect(app.field()?.value).toBe("");
    expect(app.waiting()).toEqual([]);
    expect(host.accepted(THREAD)).toEqual(sent);
  });

  it("drops them when the token the app has stays refused, also if the owner signs in again later", async () => {
    host.start();
    const m = await renderer();
    const app = await editor(m);
    app.type("the earlier draft");
    host.refuseToken();
    await app.send("waited for the host");
    const sent = host.accepted(THREAD);
    await app.pass(15_000);
    expect(app.client().getSnapshot().accessRefused ?? null).toBeNull();
    await app.pass(30_000);
    expect(app.client().getSnapshot().accessRefused).toBe("authentication");
    expect(m.identity.hostAccountAnswered()).toBe(true);
    host.restartService()();
    await app.pass(3_000);
    expect(app.field()?.getAttribute("data-scope")).not.toMatch(/^volatile:/);
    expect(app.field()?.value).toBe("");
    expect(app.waiting()).toEqual([]);
    expect(host.accepted(THREAD)).toEqual(sent);
  });

  it("drops them also when the app keeps losing the endpoint and finds the same refused token again", async () => {
    host.start();
    const m = await renderer();
    const app = await editor(m);
    app.type("the earlier draft");
    host.refuseToken();
    await app.send("waited for the host");
    for (let i = 0; i < 4; i += 1) {
      await app.pass(8_000);
      const found = host.blink();
      // No time counts while the app has no endpoint: the new token may still come.
      await app.pass(i === 0 ? 60_000 : 1_000);
      if (i === 0) expect(m.identity.hostAccountSuspected()).toBe(true);
      found();
    }
    await app.pass(9_000);
    expect(m.identity.hostAccountSuspected()).toBe(false);
    expect(app.client().getSnapshot().accessRefused).toBe("authentication");
    host.acceptAgain();
    await app.pass(15_000);
    expect(app.field()?.value).toBe("");
    expect(host.accepted(THREAD)).not.toContain("waited for the host");
  });

  it("comes back under the same token when that is accepted after all", async () => {
    host.start();
    const app = await editor(await renderer());
    app.type("the earlier draft");
    host.refuseToken();
    await app.send("waited for the host");
    await app.pass(1_000);
    expect(app.field()?.value).toBe("");
    host.acceptAgain();
    await app.pass(15_000);
    expect(app.field()?.value).toBe("the earlier draft");
    expect(host.accepted(THREAD).filter((text) => text === "waited for the host")).toHaveLength(1);
  });

  it("gives text typed on a cold start under an old token to the first account the new one confirms", async () => {
    host.start();
    const noticed = host.restartService();
    const app = await editor(await renderer());
    await app.pass(3_000);
    app.type("typed before the answer");
    noticed();
    await app.pass(3_000);
    expect(app.field()?.value).toBe("typed before the answer");
  });

  it("takes a ?host= page's refusal at once, as before", async () => {
    host.start();
    delete window.goat2Host;
    const app = await editor(await renderer(), { path: "/?host=ws://127.0.0.1:5100/ws&token=page-a" });
    expect(app.field()?.getAttribute("data-scope")).not.toMatch(/^volatile:/);
    host.refuseToken();
    await app.pass(2_000);
    expect(app.client().getSnapshot().accessRefused).toBe("authentication");
  });
});

describe("thread popouts and a second window", () => {
  const REF = { threadId: THREAD, machineId: null };
  /** The main window with a popout of the thread beside it, each its own renderer on one disk. */
  async function twoWindows() {
    host.start();
    let closed: ((ref: typeof REF) => void) | undefined;
    const open_: Array<typeof REF> = [REF];
    const bridge = { open: vi.fn(), close: vi.fn(), dock: vi.fn(), list: async () => [...open_], onClosed: (listener: typeof closed) => { closed = listener; return () => { closed = undefined; }; } };
    const mainModules = await renderer();
    function Adoption() {
      const client = mainModules.provider.useClient();
      useEffect(() => mainModules.popouts.startThreadPopoutOutboxAdoption(client, bridge as never), [client]);
      return null;
    }
    const main = await editor(mainModules, { children: <Adoption /> });
    const popoutModules = await renderer();
    const popout = await editor(popoutModules, { path: "/popout/thread/" + THREAD });
    return { main, popout, closePopout: () => { popout.close(); open_.length = 0; act(() => closed?.(REF)); } };
  }

  it("lets the popout send its own message once after a restart, not the main window", async () => {
    const { main, popout } = await twoWindows();
    host.stop();
    await main.pass();
    await popout.send("from the popout");
    await main.send("from the main window");
    host.start();
    await main.pass(3_000);
    expect(host.inputs.map((input) => input.text).sort()).toEqual(["from the main window", "from the popout"]);
    expect(main.waiting()).toEqual([]);
    expect(popout.waiting()).toEqual([]);
  });

  it("sends the messages of both once when a host service refused the old token first", async () => {
    const { main, popout } = await twoWindows();
    const noticed = host.restartService();
    await popout.send("from the popout");
    await main.send("from the main window");
    await main.pass(8_000);
    expect(host.refusals.length).toBeGreaterThan(1);
    expect(host.inputs).toEqual([]);
    noticed();
    await main.pass(3_000);
    expect(host.inputs.map((input) => input.text).sort()).toEqual(["from the main window", "from the popout"]);
    expect([main.waiting(), popout.waiting()]).toEqual([[], []]);
  });

  it("hands the main window what a popout still had when it closed before its account was confirmed again", async () => {
    const { main, popout, closePopout } = await twoWindows();
    host.stop();
    await main.pass();
    await popout.send("from the popout");
    host.account = "starting";
    host.start();
    await main.pass(1_000);
    closePopout();
    expect(host.inputs).toEqual([]);
    host.account = "owner";
    await main.pass(20_000);
    expect(host.inputs.map((input) => input.text)).toEqual(["from the popout"]);
    expect(JSON.stringify(localStorage)).not.toContain("from the popout");
  });

  it("keeps the newer text of one window and the other window's drafts through a restart", async () => {
    const { main, popout } = await twoWindows();
    const KEY = "goat2:composer-drafts:v1";
    const written = () => act(() => { window.dispatchEvent(new Event("pagehide")); window.dispatchEvent(new StorageEvent("storage", { key: KEY, newValue: localStorage.getItem(KEY), storageArea: localStorage })); });
    popout.type("typed in the popout");
    written();
    expect(main.field()?.value).toBe("typed in the popout");
    host.stop();
    host.start();
    await main.pass(2_000);
    expect(main.key()).toBe(popout.key());
    main.type("newer, typed in the main window");
    expect(main.field()?.value).toBe("newer, typed in the main window");
    written();
    expect(popout.field()?.value).toBe("newer, typed in the main window");
    expect(localStorage.getItem(KEY)).toContain("newer, typed in the main window");
  });
});

describe("a store that keeps typed text per client (presentOwner, onSameOwner)", () => {
  /** A form's text, kept and moved as another store would. */
  async function form(m: Renderer) {
    const { joinTyped, onSameOwner, presentOwner } = await import("./ownerHandover.ts");
    const texts = new Map<object, string>();
    const app = await editor(m);
    onSameOwner((from, to) => {
      texts.set(to, joinTyped(texts.get(to) ?? "", texts.get(from) ?? ""));
      texts.delete(from);
    });
    return { app, texts, owner: () => presentOwner(app.client()), text: () => texts.get(app.client()) ?? "", type: (text: string) => { texts.set(app.client(), text); } };
  }
  const restart = (account: AccountAnswer) => { host.stop(); host.account = account; host.start(); };

  it("moves the text to the same owner's next client, also after a wait and further restarts, the earlier text first", async () => {
    host.start();
    const m = await form(await renderer());
    const owner = m.owner();
    expect(owner).not.toBeNull();
    m.type("earlier");
    restart("owner");
    await m.app.pass(2_000);
    expect([m.owner(), m.text()]).toEqual([owner, "earlier"]);
    restart("network-error");
    await m.app.pass(2_000);
    expect([m.owner(), m.text()]).toEqual([null, ""]);
    m.type("meanwhile");
    restart("network-error");
    await m.app.pass(2_000);
    expect(m.text()).toBe("meanwhile");
    host.account = "owner";
    await m.app.pass(15_000);
    expect([m.owner(), m.text(), m.texts.size]).toEqual([owner, "earlier\n\nmeanwhile", 1]);
  });

  it.each<[string, AccountAnswer]>([["another account", "someone-else"], ["a signed-out host", null], ["a refused device", "refused"]])(
    "moves nothing to %s, nor to the owner after it", async (_name, answer) => {
      host.start();
      const m = await form(await renderer());
      const owner = m.owner();
      m.type("earlier");
      restart("network-error");
      await m.app.pass(2_000);
      m.type("meanwhile");
      host.account = answer;
      await m.app.pass(40_000);
      expect(m.text()).toBe("");
      restart("owner");
      await m.app.pass(40_000);
      expect(m.text()).toBe("");
      if (answer !== "refused") expect(m.owner()).not.toBe(owner);
    });
});
