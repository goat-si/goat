// The real thread and bot screens in Chromium over a host that restarts: a message that may have arrived stays in its
// chat as not confirmed, with its buttons, and a draft's files come back from IndexedDB.
import "../app.css";
import "../index.css";
import "../lift-entry.css";
import { StrictMode, useState, type ReactNode } from "react";
import { flushSync } from "react-dom";
import { createRoot } from "react-dom/client";
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import { page } from "vitest/browser";
import { App } from "../App.tsx";
import { preloadWorkspaceRoute } from "../app/workspaceRoutes.tsx";
import { __resetCloudAccountStoreForTests, refreshCloudAccountStatus, skipCloudAuthGateLocally } from "../auth/cloudAccountClient.ts";
import { flushDraftPersistence } from "../composerDraftIdb.ts";
import { __releaseComposerAttachmentDraftsForTests } from "../composerAttachmentDrafts.ts";
import { __resetComposerDraftStoreForTests, composerDraftKeyForThread, composerDraftLoading, flushComposerDraftPersistence, getComposerDraft, setComposerDraft, setComposerDraftText, useComposerDraft } from "../composer/composerDraftStore.ts";
import { dockKeys, keepDock, keptDock, resetKeptRequestDocksForTests } from "../dock/keptDocks.ts";
import { useComposerDock } from "../requests/useDock.tsx";
import { UiStore, type UiState } from "../ui-state/uiState.ts";
import { useComposerAttachmentUploads, type ComposerUploads } from "../useComposerAttachmentUploads.ts";
import { RestartableHost } from "../test/restartableHost.tsx";
import { createHostFromLocation, HostProvider, useClient, useThread } from "./HostProvider.tsx";
import { threadKey } from "./threadIdentity.ts";

const REMOTE = { nodeId: "node-studio", name: "Studio" };
let host: RestartableHost;
let close: () => Promise<void> = async () => {};

beforeEach(() => {
  (globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = false;
  history.replaceState({}, "", "/");
  host = new RestartableHost();
  __resetCloudAccountStoreForTests({ fetchImpl: host.accountFetch });
});
afterEach(async () => {
  // First, so a failed test never leaves the disk broken for its own cleanup or the next test.
  vi.restoreAllMocks();
  await close();
  delete window.goat2Host;
  vi.unstubAllGlobals();
  localStorage.clear();
});

function mount(node: ReactNode) {
  const value = createHostFromLocation()!;
  const div = document.createElement("div");
  div.style.cssText = "position:fixed;inset:0;display:flex;flex-direction:column";
  document.body.style.margin = "0";
  document.body.append(div);
  const root = createRoot(div);
  root.render(<StrictMode><HostProvider value={value}>{node}</HostProvider></StrictMode>);
  close = async () => { root.unmount(); div.remove(); value.localSession!.getSnapshot().client.close(); close = async () => {}; };
  return { div, client: () => value.localSession!.getSnapshot().client };
}

it.each<[string, Partial<UiState>, string, typeof REMOTE | null]>([
  ["a thread", { mode: "threads", threadId: "t-copy" }, "t-copy", null],
  ["a thread on another machine", { mode: "threads", threadId: threadKey("t-copy", REMOTE) }, "t-copy", REMOTE],
  ["a bot chat", { mode: "bots", botId: "scout" }, "t-scout", null],
])("keeps what may have arrived visible in %s after a restart, with Retry and Delete, and sends what waited", async (_name, ui, threadId, machine) => {
  await page.viewport(1280, 800);
  if (machine) host.world.threads[threadId]!.card = { ...host.world.threads[threadId]!.card, machine };
  host.start();
  await preloadWorkspaceRoute(ui as UiState);
  const store = new UiStore(ui, null);
  const app = mount(<App ui={store} scene={null} />);
  const target = { ...(ui.botId ? { botId: ui.botId } : {}), threadId, ...(machine ? { machine } : {}) };
  await expect.poll(() => app.client().getSnapshot().state.cardsCaughtUp, { timeout: 15_000 }).toBe(true);
  // The person is in the chat: a window that never drew it would show the start screen while the host is away.
  await expect.poll(() => app.div.querySelector('[contenteditable="true"], textarea'), { timeout: 30_000 }).not.toBeNull();
  // The process dies with the message read and not yet in its log.
  const thread = host.world.threads[threadId]!;
  host.dropNext = true;
  app.client().sendMessage(target, "may have arrived", "followup");
  await expect.poll(() => host.inputs.length, { timeout: 10_000 }).toBe(1);
  await expect.poll(() => app.client().getSnapshot().connection).toBe("connecting");
  app.client().sendMessage(target, "waited for the host", "followup");
  const row = (status: string) => app.div.querySelector('[data-outbox="' + status + '"]');
  await expect.poll(() => row("queued")?.textContent, { timeout: 10_000 }).toContain("Waiting for the host");

  host.start();
  await expect.poll(() => host.accepted(threadId).filter((text) => text === "waited for the host").length, { timeout: 15_000 }).toBe(1);
  await expect.poll(() => row("unconfirmed")?.textContent, { timeout: 15_000 }).toContain("Not confirmed");
  expect(app.div.textContent).toContain("may have arrived");
  expect([...row("unconfirmed")!.querySelectorAll("button")].map((button) => button.textContent)).toEqual(expect.arrayContaining(["Retry", "Delete"]));
  expect(row("queued")).toBeNull();

  const button = (label: string) => [...row("unconfirmed")!.querySelectorAll("button")].find((b) => b.textContent === label)!;
  button("Retry").click();
  await expect.poll(() => thread.lines.filter((line) => line.type === "input.accepted" && line.text === "may have arrived").length, { timeout: 10_000 }).toBe(1);
  await expect.poll(() => row("unconfirmed")).toBeNull();
  const ids = host.inputs.filter((input) => input.text === "may have arrived").map((input) => input.clientRequestId);
  expect(ids).toHaveLength(2);
  expect(new Set(ids).size).toBe(1);
});

it("brings a draft's files back after a host restart and uploads them to the new host, for the same account only", async () => {
  host.uploads = true;
  let uploads: ComposerUploads | undefined;
  let owner = "";
  /** Every file name any render showed, by the client it was for. */
  const shown = new Map<string, Set<string>>();
  function Composer() {
    uploads = useComposerAttachmentUploads({ threadId: "t-copy" });
    owner = useClient().storageScope ?? "";
    shown.set(owner, new Set([...(shown.get(owner) ?? []), ...uploads.items.map((item) => item.name)]));
    return null;
  }
  host.start();
  mount(<Composer />);
  await expect.poll(() => uploads?.available, { timeout: 10_000 }).toBe(true);
  uploads!.add([new File(["first"], "first.txt", { type: "text/plain" })]);
  await expect.poll(() => uploads!.items.map((item) => [item.name, item.status])).toEqual([["first.txt", "ready"]]);
  // Written a moment before the host goes: the next client must not read the draft before this write is there.
  uploads!.add([new File([new Uint8Array(4_000_000)], "second.bin")]);
  const before = owner;
  host.stop();
  host.start();
  await expect.poll(() => owner !== before && !owner.startsWith("volatile:"), { timeout: 10_000 }).toBe(true);
  await expect.poll(() => uploads!.items.map((item) => [item.name, item.status]), { timeout: 15_000 }).toEqual([["first.txt", "ready"], ["second.bin", "ready"]]);
  await flushDraftPersistence();

  // Staged while nobody was confirmed: beside the earlier files once the same account answers, never with them before.
  host.account = "network-error";
  host.stop();
  host.start();
  await expect.poll(() => owner.startsWith("volatile:") && uploads!.available, { timeout: 10_000 }).toBe(true);
  expect(uploads!.items).toEqual([]);
  uploads!.add([new File(["third"], "third.txt", { type: "text/plain" })]);
  await expect.poll(() => uploads!.items.map((item) => [item.name, item.status])).toEqual([["third.txt", "ready"]]);
  host.account = "owner";
  await refreshCloudAccountStatus();
  await expect.poll(() => uploads!.items.map((item) => [item.name, item.status]), { timeout: 15_000 })
    .toEqual([["first.txt", "ready"], ["second.bin", "ready"], ["third.txt", "ready"]]);
  await flushDraftPersistence();

  const last = owner;
  const earlier = new Set(shown.keys());
  host.account = "someone-else";
  host.stop();
  host.start();
  await expect.poll(() => owner !== last && !owner.startsWith("volatile:") && uploads!.available, { timeout: 10_000 }).toBe(true);
  // Their own file went through the same store and an upload: nothing of the owner's came in meanwhile.
  uploads!.add([new File(["theirs"], "theirs.txt", { type: "text/plain" })]);
  await expect.poll(() => uploads!.items.map((item) => [item.name, item.status])).toEqual([["theirs.txt", "ready"]]);
  await flushDraftPersistence();
  // No render for any client since the switch, confirmed or not, showed one of the owner's files.
  expect([...shown].filter(([scope]) => !earlier.has(scope)).flatMap(([, names]) => [...names])).toEqual(["theirs.txt"]);
  await __releaseComposerAttachmentDraftsForTests();
});
it("keeps the files of someone who uses the app without signing in, apart from an account's", async () => {
  host.uploads = true;
  host.account = null;
  let uploads: ComposerUploads | undefined;
  let owner = "";
  function Composer() {
    uploads = useComposerAttachmentUploads({ threadId: "t-copy" });
    owner = useClient().storageScope ?? "";
    return null;
  }
  const names = () => uploads!.items.map((item) => [item.name, item.status]);
  const settled = (before: string) => expect.poll(() => owner !== before && !owner.startsWith("volatile:") && uploads!.available, { timeout: 10_000 }).toBe(true);
  host.start();
  mount(<Composer />);
  await expect.poll(() => uploads?.available, { timeout: 10_000 }).toBe(true);
  skipCloudAuthGateLocally();
  await settled("");
  uploads!.add([new File(["signed out"], "signed-out.txt", { type: "text/plain" })]);
  await expect.poll(names).toEqual([["signed-out.txt", "ready"]]);
  let before = owner;
  host.stop();
  host.start();
  await settled(before);
  await expect.poll(names, { timeout: 15_000 }).toEqual([["signed-out.txt", "ready"]]);
  before = owner;
  host.account = "someone";
  await refreshCloudAccountStatus();
  await settled(before);
  uploads!.add([new File(["theirs"], "account.txt", { type: "text/plain" })]);
  await expect.poll(names).toEqual([["account.txt", "ready"]]);
  await flushDraftPersistence();
  before = owner;
  host.account = null;
  await refreshCloudAccountStatus();
  skipCloudAuthGateLocally();
  await settled(before);
  await expect.poll(names, { timeout: 15_000 }).toEqual([["signed-out.txt", "ready"]]);
  await __releaseComposerAttachmentDraftsForTests();
});
it("hands the next client a file whose write is not on disk yet", async () => {
  const { HostClient } = await import("./client.ts");
  const { memoryStorage } = await import("./outbox.ts");
  const { OfflineTransport } = await import("./transport.ts");
  const { hostOwnerScopes } = await import("./hostIdentity.ts");
  const drafts = await import("../composerAttachmentDrafts.ts");
  const client = (run: string) => {
    const next = new HostClient(new OfflineTransport(), { outbox: memoryStorage(), cache: null, demo: null, storageScope: run });
    hostOwnerScopes.set(next, "owner-unwritten");
    return next;
  };
  const [before, after] = [client("run-1"), client("run-2")];
  const key = drafts.composerAttachmentDraftKey(null, "t-copy", null, "owner-unwritten");
  const file = new File(["just added"], "just-added.txt", { type: "text/plain" });
  drafts.writeComposerAttachmentDraft(before, key, [{ attachment: { type: "file", id: "just-added", name: file.name, mimeType: file.type, sizeBytes: file.size, file } }]);
  before.retire();
  drafts.readComposerAttachmentDraft(after, key);
  await expect.poll(() => drafts.readComposerAttachmentDraft(after, key).map((entry) => entry.attachment.name)).toEqual(["just-added.txt"]);
  after.close();
  await __releaseComposerAttachmentDraftsForTests();
});

/** Text whose draft is over the size that moves it to IndexedDB. */
const long = (label: string) => (label + " ").repeat(2_000).trim();
const STORED = "goat2:composer-drafts:v1";
const spilled = () => (localStorage.getItem(STORED) ?? "").split('"spill"').length - 1;

/** A verified owner's client, the window's unconfirmed one after a restart, and the same owner's next one. */
async function restartedClients(owner: string, removeItem?: () => void) {
  const { HostClient } = await import("./client.ts");
  const { memoryStorage } = await import("./outbox.ts");
  const { OfflineTransport } = await import("./transport.ts");
  const { hostOwnerScopes } = await import("./hostIdentity.ts");
  const { ownerStores } = await import("./secureSnapshot.ts");
  const { createOwnerHandover } = await import("./ownerHandover.ts");
  const client = (storageScope: string, verified: boolean) => {
    const store = { getItem: () => null, setItem() {}, removeItem: removeItem ?? (() => {}) };
    const next = new HostClient(new OfflineTransport(), { outbox: memoryStorage(), cache: null, demo: null, storageScope });
    if (verified) { hostOwnerScopes.set(next, owner); ownerStores.set(next, store); }
    return next;
  };
  const [first, unconfirmed, again] = [client(owner + "-1", true), client("volatile:" + owner, false), client(owner + "-2", true)];
  const handover = createOwnerHandover((scope) => "outbox." + scope);
  handover.leave(first, true);
  handover.settle(unconfirmed, true);
  return { first, unconfirmed, again, confirm() { handover.leave(unconfirmed, false); handover.settle(again, false); }, close() { for (const each of [first, unconfirmed, again]) each.close(); } };
}

it("puts back a long message set aside for a question answered elsewhere, never the answer, while its record still loads", async () => {
  __resetComposerDraftStoreForTests({ clearStorage: true });
  resetKeptRequestDocksForTests();
  const thread = host.world.threads["t-copy"]!;
  const at = "2026-11-28T06:41:00.000Z";
  const add = (line: object) => { thread.lines.push({ v: 1, seq: thread.lines.length + 1, at, ...line } as never); thread.card = { ...thread.card, appliedSeq: thread.lines.length }; };
  const restart = () => { host.stop(); host.start(); };
  let shown = { open: 0, text: "", asking: false, disabled: false, key: "" };
  let input: (text: string) => void = () => {};
  let show: (next: boolean) => void = () => {};
  let send: () => Promise<boolean> = async () => false;
  function Composer() {
    const open = useThread("t-copy");
    const key = composerDraftKeyForThread("t-copy");
    const draft = useComposerDraft(key);
    const dock = useComposerDock({ threadId: "t-copy", openRequests: open.openRequests, requestItems: open.requestItems, hasOlder: false, draft: draft.text, setDraft: draft.setText });
    input = dock.onInput;
    send = dock.beforeSend;
    shown = { ...shown, text: draft.text, asking: dock.active === "question", disabled: dock.inputDisabled, key };
    return null;
  }
  function Chat() {
    const [composer, setComposer] = useState(true);
    show = setComposer;
    useClient();
    shown = { ...shown, open: useThread("t-copy").openRequests.length };
    return composer ? <Composer /> : null;
  }
  host.start();
  const app = mount(<Chat />);
  await expect.poll(() => shown.key.startsWith("volatile:") || shown.key === "", { timeout: 10_000 }).toBe(false);
  const message = long("the message I was writing");
  input(message);
  await expect.poll(() => shown.text).toBe(message);
  add({ type: "item.completed", runId: "r-ask", engineLocator: null, item: {
    id: "ask", threadId: "t-copy", runId: "r-ask", ordinal: thread.lines.length, status: "waiting", startedAt: at, completedAt: null, updatedAt: at,
    type: "user_input_request", requestId: "req-1", questions: [{ id: "cache", header: "Cache", question: "Which cache?", options: [], allowCustomAnswer: true }],
  } });
  add({ type: "request.opened", requestId: "req-1", runId: "r-ask", itemId: "ask", kind: "question", summary: "Which cache?" });
  restart();
  await expect.poll(() => shown.asking && shown.text === "", { timeout: 15_000 }).toBe(true);
  input("the staging cache");
  await expect.poll(() => shown.text).toBe("the staging cache");
  await expect.poll(spilled, { timeout: 10_000 }).toBe(1);

  // The app quits here: a new page starts from what is on disk now, and nothing this page does later counts.
  const disk = localStorage.getItem(STORED)!;
  expect(disk).toContain("the staging cache");
  const reopen = () => {
    flushSync(() => show(false));
    __resetComposerDraftStoreForTests({ clearStorage: true });
    localStorage.setItem(STORED, disk);
    __resetComposerDraftStoreForTests();
    resetKeptRequestDocksForTests();
    flushSync(() => show(true));
  };
  // While the question is open: it opens again with its answer, and the message still waits.
  reopen();
  expect(shown.disabled).toBe(true);
  await expect.poll(() => shown.disabled).toBe(false);
  expect(shown).toMatchObject({ asking: true, text: "the staging cache" });

  // Answered elsewhere while the app was closed.
  flushSync(() => show(false));
  add({ type: "request.resolved", requestId: "req-1", outcome: "answered" });
  restart();
  await expect.poll(() => shown.open, { timeout: 15_000 }).toBe(0);
  await expect.poll(() => app.client().storageScope?.startsWith("volatile:"), { timeout: 10_000 }).toBe(false);
  // The disk does not answer: the chat opens for work, and the record nobody could read is not written over.
  const get = vi.spyOn(IDBObjectStore.prototype, "get").mockImplementation(() => { throw new DOMException("failed", "UnknownError"); });
  reopen();
  await expect.poll(() => get.mock.calls.length).toBeGreaterThan(0);
  await expect.poll(() => shown.disabled).toBe(false);
  expect(await send()).toBe(true);
  input("written while the disk failed");
  // What the page writes when it goes, now: the write by itself waits for a quiet moment.
  flushComposerDraftPersistence();
  expect(localStorage.getItem(STORED)).toContain("written while the disk failed");
  expect(spilled()).toBe(1);
  get.mockRestore();
  reopen();
  // Send does nothing while the field may still hold an answer.
  expect(shown.text).toBe("the staging cache");
  expect(await send()).toBe(false);
  await expect.poll(() => shown.text, { timeout: 5_000 }).toBe(message);
  expect(shown).toMatchObject({ asking: false, disabled: false });
});

it.each<[string, Partial<UiState>, string, string, string, { botId: string; name: string } | null]>([
  ["a thread", { mode: "threads", threadId: "t-copy" }, "t-copy", "t-copy", "the staging cache", null],
  ["a thread, as a command", { mode: "threads", threadId: "t-copy" }, "t-copy", "t-copy", "/clear", null],
  ["a bot chat", { mode: "bots", botId: "scout" }, "bot:scout", "t-scout", "the staging cache", null],
  ["a bot chat, addressed to another bot", { mode: "bots", botId: "scout" }, "bot:scout", "t-scout", "the staging cache", { botId: "reviewer", name: "Reviewer" }],
])("sends nothing from %s while the record of its question loads", async (_name, ui, draft, threadId, text, botTarget) => {
  await page.viewport(1280, 800);
  __resetComposerDraftStoreForTests({ clearStorage: true });
  resetKeptRequestDocksForTests();
  host.start();
  await preloadWorkspaceRoute(ui as UiState);
  let app = mount(<App ui={new UiStore(ui, null)} scene={null} />);
  await expect.poll(() => app.client().getSnapshot().state.cardsCaughtUp, { timeout: 15_000 }).toBe(true);
  // The app quit while a question held the composer: the draft is its answer, the message waits in the long record.
  const { key, draftKey } = dockKeys(app.client(), [undefined, threadId]);
  const composer = composerDraftKeyForThread(draft);
  await close();
  resetKeptRequestDocksForTests();
  setComposerDraft(composer, { text, botTarget });
  keepDock(key, { drafts: {}, indexes: {}, message: long("set aside"), shownMode: "q" }, draftKey, null);
  await expect.poll(spilled, { timeout: 10_000 }).toBe(1);
  await expect.poll(() => localStorage.getItem(STORED)).toContain(text);
  const read = vi.spyOn(IDBObjectStore.prototype, "get").mockImplementation(() => ({}) as IDBRequest);
  __resetComposerDraftStoreForTests();
  resetKeptRequestDocksForTests();
  app = mount(<App ui={new UiStore(ui, null)} scene={null} />);
  await expect.poll(() => app.client().getSnapshot().state.cardsCaughtUp, { timeout: 15_000 }).toBe(true);
  const send = () => [...app.div.querySelectorAll("button")].find((button) => /^send/i.test(button.getAttribute("aria-label") ?? "") && !button.disabled);
  await expect.poll(() => send() !== undefined, { timeout: 10_000 }).toBe(true);
  const asked = vi.spyOn(app.client(), "sendMessage");
  send()!.click();
  await expect.poll(() => read.mock.calls.length).toBeGreaterThan(0);
  await new Promise((resolve) => requestAnimationFrame(() => requestAnimationFrame(resolve)));
  expect(asked).not.toHaveBeenCalled();
  expect(getComposerDraft(composer).text).toBe(text);
  read.mockRestore();
});

it("leaves a set-aside message the disk did not give back for a later start, also when this one sets another aside", async () => {
  const page_ = () => { __resetComposerDraftStoreForTests(); resetKeptRequestDocksForTests(); };
  __resetComposerDraftStoreForTests({ clearStorage: true });
  resetKeptRequestDocksForTests();
  const [key, draftKey, message] = ["dock-unread", "owner-unread:dock:t-copy", long("set aside")];
  keepDock(key, { drafts: {}, indexes: {}, message, shownMode: "q" }, draftKey, null);
  await expect.poll(spilled, { timeout: 10_000 }).toBe(1);
  const get = vi.spyOn(IDBObjectStore.prototype, "get").mockImplementation(() => { throw new DOMException("failed", "UnknownError"); });
  page_();
  await expect.poll(() => composerDraftLoading(draftKey)).toBe(false);
  expect(keptDock(key, draftKey)?.message ?? null).toBeNull();
  keepDock(key, { drafts: {}, indexes: {}, message: "another", shownMode: "q" }, draftKey, null);
  expect(keptDock(key, draftKey)?.message).toBe("another");
  get.mockRestore();
  page_();
  await expect.poll(() => composerDraftLoading(draftKey)).toBe(false);
  expect(keptDock(key, draftKey)?.message).toBe(message);
});

it("joins what was typed meanwhile to a long earlier draft that is still being read back", async () => {
  __resetComposerDraftStoreForTests({ clearStorage: true });
  const clients = await restartedClients("owner-long");
  const earlier = long("the earlier draft");
  setComposerDraftText("owner-long:t-copy", earlier);
  await expect.poll(spilled, { timeout: 10_000 }).toBe(1);
  __resetComposerDraftStoreForTests();
  setComposerDraftText(clients.unconfirmed.storageScope + ":t-copy", "typed meanwhile");
  clients.confirm();
  await expect.poll(() => getComposerDraft("owner-long:t-copy").text, { timeout: 5_000 }).toBe(earlier + "\n\ntyped meanwhile");
  expect(getComposerDraft(clients.unconfirmed.storageScope + ":t-copy").text).toBe("");
  clients.close();
});

it("keeps a file the disk refused for the same owner's next client", async () => {
  const clients = await restartedClients("owner-refused-write");
  const drafts = await import("../composerAttachmentDrafts.ts");
  const key = drafts.composerAttachmentDraftKey(null, "t-copy", null, "owner-refused-write");
  const file = new File(["full disk"], "full-disk.txt", { type: "text/plain" });
  const put = vi.spyOn(IDBObjectStore.prototype, "put").mockImplementation(() => { throw new DOMException("full", "QuotaExceededError"); });
  drafts.writeComposerAttachmentDraft(clients.first, key, [{ attachment: { type: "file", id: "full-disk", name: file.name, mimeType: file.type, sizeBytes: file.size, file } }]);
  await flushDraftPersistence();
  expect(put).toHaveBeenCalled();
  put.mockRestore();
  clients.confirm();
  drafts.readComposerAttachmentDraft(clients.again, key);
  await expect.poll(() => drafts.readComposerAttachmentDraft(clients.again, key).map((entry) => entry.attachment.name)).toEqual(["full-disk.txt"]);
  clients.close();
  await __releaseComposerAttachmentDraftsForTests();
});

it("finishes the handover when the old host's sealed list cannot be removed", async () => {
  __resetComposerDraftStoreForTests({ clearStorage: true });
  const clients = await restartedClients("owner-locked", () => { throw new DOMException("denied", "SecurityError"); });
  setComposerDraftText(clients.unconfirmed.storageScope + ":t-copy", "typed meanwhile");
  expect(() => clients.confirm()).not.toThrow();
  expect(getComposerDraft("owner-locked:t-copy").text).toBe("typed meanwhile");
  clients.close();
});
