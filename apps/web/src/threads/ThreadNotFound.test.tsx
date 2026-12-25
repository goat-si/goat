// @vitest-environment jsdom
// #5910: a valid-format link to a thread that exists nowhere opened the new-thread composer ("What do you need done?")
// as if the person had started a thread, so they could type into a context they never chose. A linked id with no card
// now shows a not-found view with explicit ways out once the host says the thread is nowhere; a new thread the person
// starts themselves keeps the composer.
import { act, createElement } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, describe, expect, it, vi } from "vitest";
import { demoWorld } from "../host/demoWorld.ts";
import { FakeHost } from "../host/fakeHost.ts";
import { HostClient } from "../host/client.ts";
import { HostProvider } from "../host/HostProvider.tsx";
import { hostDraftScope, hostOwnerScopes } from "../host/hostIdentity.ts";
import { memoryStorage } from "../host/outbox.ts";
import { DEFAULT_UI } from "../ui-state/uiState.ts";
import { clearComposerDraft, composerDraftKeyForThread, getComposerDraft, setComposerDraftText } from "../composer/composerDraftStore.ts";
import { composerAttachmentDraftKey, writeComposerAttachmentDraft, type ComposerAttachmentDraftEntry } from "../composerAttachmentDrafts.ts";
import { deletingHere, forgetDeletedHere } from "./threadsDeletedHere.ts";
import { forgetLinkedThreadKey, markLinkedThreadKey } from "./linkedThreadKeys.ts";
import { ThreadMode } from "./ThreadMode.tsx";

(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;
if (typeof globalThis.ResizeObserver === "undefined") {
  globalThis.ResizeObserver = class { observe() {} unobserve() {} disconnect() {} } as unknown as typeof ResizeObserver;
}
if (typeof window.matchMedia !== "function") {
  window.matchMedia = () => ({ matches: false, media: "", onchange: null, addListener() {}, removeListener() {}, addEventListener() {}, removeEventListener() {}, dispatchEvent: () => false }) as MediaQueryList;
}

const UNKNOWN = "thr_00000000000000000000000000000000";
const cleanups: Array<() => void> = [];
afterEach(() => {
  for (const c of cleanups.splice(0)) c();
  forgetLinkedThreadKey(UNKNOWN);
  document.body.innerHTML = "";
});

async function openThread(threadId: string, ready: (container: HTMLElement, client: HostClient) => boolean) {
  const host = new FakeHost(demoWorld());
  const client = new HostClient(host, { outbox: memoryStorage(), cache: null, demo: null });
  const setUi = vi.fn();
  const container = document.createElement("div");
  document.body.appendChild(container);
  const root = createRoot(container);
  await act(async () => {
    root.render(createElement(HostProvider, {
      value: { client, now: () => new Date("2026-12-13T00:00:00Z"), desktop: true, build: null },
      children: createElement(ThreadMode, { ui: { ...DEFAULT_UI, mode: "threads", threadId, sidebarOpen: false }, setUi, rail: null, lights: null, stamp: null, toggleSidebar: () => {} }),
    }));
  });
  cleanups.push(() => { act(() => root.unmount()); client.close(); host.close(); container.remove(); });
  await vi.waitFor(() => { if (!ready(container, client)) throw new Error("not ready"); });
  await act(async () => {});
  return { container, setUi, host, client };
}

describe("a link to a thread that does not exist (#5910)", () => {
  it("shows not-found with explicit ways out, never the new-thread composer", async () => {
    markLinkedThreadKey(UNKNOWN);
    const { container, setUi } = await openThread(UNKNOWN, (c) => c.querySelector("[data-thread-not-found]") !== null);
    const notFound = container.querySelector("[data-thread-not-found]");
    expect(notFound?.textContent).toContain("Thread not found");
    expect(container.textContent).not.toContain("What do you need done");
    expect(container.querySelector("[contenteditable=true]")).toBeNull();
    const start = [...notFound!.querySelectorAll("button")].find((b) => b.textContent === "Start a new thread");
    await act(async () => start!.click());
    expect(setUi).toHaveBeenCalledWith({ threadId: null, nativeAgent: null });
  });

  it("keeps the new-thread canvas for an id the person did not open through a link", async () => {
    const { container } = await openThread(UNKNOWN, (_c, client) => client.getSnapshot().state.cardsCaughtUp);
    expect(container.querySelector("[data-thread-not-found]")).toBeNull();
    expect(container.querySelector("[data-thread-not-found-pending]")).toBeNull();
  });
});

describe("the open thread is deleted while the person writes in it", () => {
  const write = (threadId: string | null, text: string) => act(async () => setComposerDraftText(composerDraftKeyForThread(threadId), text));
  const press = (container: HTMLElement, label: string) => act(async () => [...container.querySelectorAll("button")].find((b) => b.textContent === label)!.click());
  // The host's own removal, as another device's delete_thread causes it.
  const removeElsewhere = (host: FakeHost, threadId: string) => act(async () => { (host as unknown as { removeThread(id: string): void }).removeThread(threadId); });
  const loaded = (_c: HTMLElement, client: HostClient) => client.getSnapshot().state.cards["t-billing"] !== undefined;
  afterEach(() => { for (const id of ["t-billing", null]) clearComposerDraft(composerDraftKeyForThread(id)); });

  it("says that it was deleted and takes the unsent message into a new thread, after what waits there", async () => {
    const { container, setUi, host } = await openThread("t-billing", loaded);
    await write(null, "Waiting already");
    await write("t-billing", "Half a message");
    expect(container.querySelector("[data-thread-unsent-text]")).toBeNull();
    await removeElsewhere(host, "t-billing");
    await vi.waitFor(() => expect(container.querySelector("[data-thread-not-found]")?.textContent).toContain("This thread was deleted"));
    expect(container.querySelector("[data-thread-unsent-text]")?.textContent).toBe("Half a message");
    expect(container.textContent).not.toContain("What do you need done");
    const writeText = vi.fn(async () => {});
    Object.defineProperty(navigator, "clipboard", { configurable: true, value: { writeText } });
    await press(container, "Copy text");
    expect(writeText).toHaveBeenCalledWith("Half a message");
    await press(container, "Continue in a new thread");
    expect(setUi).toHaveBeenCalledWith({ threadId: null, nativeAgent: null });
    expect(getComposerDraft(composerDraftKeyForThread(null)).text).toBe("Waiting already\n\nHalf a message");
    expect(getComposerDraft(composerDraftKeyForThread("t-billing")).text).toBe("");
  });

  it("says so without a message too, and offers a new thread", async () => {
    const { container, host } = await openThread("t-billing", loaded);
    await removeElsewhere(host, "t-billing");
    await vi.waitFor(() => expect(container.querySelector("[data-thread-not-found]")?.textContent).toContain("Start a new thread"));
    expect(container.querySelector("[data-thread-unsent-text]")).toBeNull();
    expect(container.textContent).not.toContain("Copy text");
  });

  it("moves the focus from the composer that went away to the heading, and leaves it alone anywhere else", async () => {
    const first = await openThread("t-billing", loaded);
    await act(async () => { first.container.querySelector<HTMLElement>("[data-chat-column] [role=textbox]")!.focus(); });
    expect(document.activeElement?.getAttribute("role")).toBe("textbox");
    await removeElsewhere(first.host, "t-billing");
    await vi.waitFor(() => expect(document.activeElement?.textContent).toBe("This thread was deleted"));
    expect(document.activeElement?.tagName).toBe("H2");
    for (const c of cleanups.splice(0)) c();

    const second = await openThread("t-billing", loaded);
    const elsewhere = document.createElement("button");
    document.body.appendChild(elsewhere);
    elsewhere.focus();
    await removeElsewhere(second.host, "t-billing");
    await vi.waitFor(() => expect(second.container.querySelector("[data-thread-not-found]")).not.toBeNull());
    expect(document.activeElement).toBe(elsewhere);
  });

  it("says before the click how many attachments stay behind, and leaves pasted text out of the count", async () => {
    const { container, host, client } = await openThread("t-billing", loaded);
    // A signed-in desktop window keeps files under the account, which outlives the host's credential.
    hostOwnerScopes.set(client, "owner-a");
    const key = composerAttachmentDraftKey(null, "t-billing", null, hostDraftScope(client));
    const file = (id: string, more: Partial<ComposerAttachmentDraftEntry> = {}) =>
      ({ attachment: { type: "file", id, name: id + ".pdf", mimeType: "application/pdf", sizeBytes: 3, file: new File(["abc"], id + ".pdf") }, ...more }) as unknown as ComposerAttachmentDraftEntry;
    const stage = (entries: ReadonlyArray<ComposerAttachmentDraftEntry>) => act(async () => writeComposerAttachmentDraft(client, key, entries));
    await write("t-billing", "Half a message");
    await stage([file("a"), file("b"), file("paste", { pasteChipId: "chip" })]);
    await removeElsewhere(host, "t-billing");
    const notice = () => container.querySelector("[data-thread-files-stay]")?.textContent;
    await vi.waitFor(() => expect(notice()).toBe("2 attachments stay behind. Attach them again in the new thread."));
    await stage([file("a")]);
    expect(notice()).toBe("1 attachment stays behind. Attach it again in the new thread.");
    await stage([]);
    expect(notice()).toBeUndefined();
  });

  it("goes on as before when the person deleted it here", async () => {
    const { container, client } = await openThread("t-billing", loaded);
    await write("t-billing", "Half a message");
    await act(async () => { await deletingHere("t-billing", () => client.deleteThread("t-billing")); });
    await vi.waitFor(() => expect(client.getSnapshot().state.cards["t-billing"]).toBeUndefined());
    await act(async () => {});
    expect(container.querySelector("[data-thread-not-found], [data-thread-not-found-pending]")).toBeNull();
    forgetDeletedHere("t-billing");
  });
});
