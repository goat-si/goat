// The real thread and bot screens in Chromium over a host that restarts: a message that may have arrived stays in its
// chat as not confirmed, with its buttons, and a draft's files come back from IndexedDB.
import "../app.css";
import "../index.css";
import "../lift-entry.css";
import { StrictMode, type ReactNode } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import { page } from "vitest/browser";
import { App } from "../App.tsx";
import { preloadWorkspaceRoute } from "../app/workspaceRoutes.tsx";
import { __resetCloudAccountStoreForTests, refreshCloudAccountStatus } from "../auth/cloudAccountClient.ts";
import { flushDraftPersistence } from "../composerDraftIdb.ts";
import { __releaseComposerAttachmentDraftsForTests } from "../composerAttachmentDrafts.ts";
import { UiStore, type UiState } from "../ui-state/uiState.ts";
import { useComposerAttachmentUploads, type ComposerUploads } from "../useComposerAttachmentUploads.ts";
import { RestartableHost } from "./hostRestart.test-utils.tsx";
import { createHostFromLocation, HostProvider, useClient } from "./HostProvider.tsx";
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
  function Composer() {
    uploads = useComposerAttachmentUploads({ threadId: "t-copy" });
    owner = useClient().storageScope ?? "";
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

  host.account = "someone-else";
  host.stop();
  host.start();
  await expect.poll(() => uploads!.available, { timeout: 10_000 }).toBe(true);
  await new Promise((resolve) => setTimeout(resolve, 300));
  expect(uploads!.items).toEqual([]);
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
