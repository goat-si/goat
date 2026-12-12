// P15-2: what a pasted-text .txt chip puts into the message the host receives. Chromium, the real ThreadColumn and
// composer, a fake host that mints, takes and admits uploads (fake-host/feeds.ts): an uploaded chip goes as an attachment
// with 0 bytes of its body in the message text; a chip restored from a saved draft uploads before it is sent; a failed
// upload falls back to sending the body inline and says "Sent inline" on the chip; a body too large to send inline stops
// the send with a reason.
import "../app.css";
import "../index.css";
import "../lift-entry.css";
import { createRoot } from "react-dom/client";
import { afterEach, expect, it, vi } from "vitest";
import { userEvent } from "vitest/browser";
import { HostClient } from "../host/client.ts";
import { HostProvider } from "../host/HostProvider.tsx";
import { demoWorld } from "../host/demoWorld.ts";
import { FakeHost } from "../host/fakeHost.ts";
import { memoryStorage } from "../host/outbox.ts";
import type { ThreadCard } from "../host/wire.ts";
import { ProvidersProvider } from "../providers/context.tsx";
import { ThreadColumn } from "../threads/ThreadMode.tsx";
import { __releaseComposerAttachmentDraftsForTests } from "../composerAttachmentDrafts.ts";
import { __resetComposerDraftStoreForTests, setComposerDraft } from "./composerDraftStore.ts";
import { createLargePasteChip } from "./largePaste.ts";

vi.setConfig({ testTimeout: 60_000 });
const WAIT = { timeout: 15_000 };

const THREAD = "t-copy";

/** A fake host whose upload endpoint refuses every body, as a dropped or rejected transfer does. */
class RefusingUploadHost extends FakeHost {
  protected override uploadBytes(): { status: number } {
    return { status: 400 };
  }
}

const cleanups: Array<() => void> = [];
afterEach(async () => {
  for (const cleanup of cleanups.splice(0).reverse()) cleanup();
  await __releaseComposerAttachmentDraftsForTests();
  __resetComposerDraftStoreForTests({ clearStorage: true });
  history.replaceState({}, "", location.pathname);
});

function logLines(count: number, tag: string): string {
  return Array.from({ length: count }, (_, i) => tag + " line " + String(i).padStart(4, "0") + " at worker.ts:" + (i + 1)).join("\n");
}

function mount(host: FakeHost) {
  history.replaceState({}, "", "?fake=composer-attachments");
  host.enableComposerAttachments();
  const client = new HostClient(host, { outbox: memoryStorage(), cache: null, demo: "composer-attachments" });
  const card = host.world.threads[THREAD]!.card as ThreadCard;
  const node = document.createElement("div");
  node.style.cssText = "height:760px;width:900px;display:flex;flex-direction:column;";
  document.body.append(node);
  const root = createRoot(node);
  cleanups.push(() => { root.unmount(); client.close(); node.remove(); });
  root.render(
    <HostProvider value={{ client, desktop: false, build: null, now: () => new Date() }}>
      <ProvidersProvider port={null}><ThreadColumn card={card} onStarted={() => {}} /></ProvidersProvider>
    </HostProvider>,
  );
  const accepted = () =>
    host.world.threads[THREAD]!.lines.filter(
      (line): line is Extract<typeof line, { type: "input.accepted" }> => line.type === "input.accepted",
    );
  const before = accepted().length;
  return { node, newInputs: () => accepted().slice(before) };
}

async function textbox(node: HTMLElement): Promise<HTMLElement> {
  return vi.waitFor(() => {
    const box = node.querySelector<HTMLElement>('[data-composer-editor-container] [role="textbox"]');
    expect(box).not.toBeNull();
    return box!;
  }, WAIT);
}

function paste(target: HTMLElement, text: string) {
  const data = new DataTransfer();
  data.setData("text/plain", text);
  target.dispatchEvent(new ClipboardEvent("paste", { clipboardData: data, bubbles: true, cancelable: true }));
}

async function typeAndSend(box: HTMLElement, prompt: string) {
  box.focus();
  await userEvent.keyboard(prompt);
  await userEvent.keyboard("{Enter}");
}

const chipStatus = (node: HTMLElement) => node.querySelector<HTMLElement>("[data-large-paste-chip]")?.dataset.pasteUploadStatus;

it("sends an uploaded .txt chip as an attachment with 0 bytes of its body in the message text", async () => {
  const body = logLines(40, "uploaded");
  const { node, newInputs } = mount(new FakeHost(demoWorld()));
  const box = await textbox(node);
  paste(box, body);
  await vi.waitFor(() => expect(chipStatus(node)).toBe("ready"), WAIT);
  await typeAndSend(box, "Summarize this log");
  const sent = await vi.waitFor(() => { const inputs = newInputs(); expect(inputs).toHaveLength(1); return inputs[0]!; }, WAIT);
  expect(sent.text).toBe("Summarize this log");
  expect(sent.text).not.toContain("uploaded line");
  expect(sent.attachments).toEqual([expect.objectContaining({ type: "file", name: "pasted-text.txt", sizeBytes: new TextEncoder().encode(body).length })]);
  await vi.waitFor(() => expect(node.querySelector("[data-large-paste-chip]")).toBeNull(), WAIT);
});

it("uploads a chip restored from a saved draft before sending it, so 0 bytes of its body go inline", async () => {
  const body = logLines(60, "restored");
  // A draft saved before a reload or restart: the chip is back, its upload (kept in memory only) is not.
  setComposerDraft(THREAD, { text: "", largePastes: [createLargePasteChip(body, { id: "paste-restored" })] });
  const { node, newInputs } = mount(new FakeHost(demoWorld()));
  const box = await textbox(node);
  await vi.waitFor(() => expect(chipStatus(node)).toBe("ready"), WAIT);
  await typeAndSend(box, "What failed here?");
  const sent = await vi.waitFor(() => { const inputs = newInputs(); expect(inputs).toHaveLength(1); return inputs[0]!; }, WAIT);
  expect(sent.text).toBe("What failed here?");
  expect(sent.text).not.toContain("restored line");
  expect(sent.attachments).toEqual([expect.objectContaining({ name: "pasted-text.txt", sizeBytes: new TextEncoder().encode(body).length })]);
});

it("falls back to sending the body inline when the upload fails, and says Sent inline on the chip", async () => {
  const body = logLines(40, "fallback");
  const { node, newInputs } = mount(new RefusingUploadHost(demoWorld()));
  const box = await textbox(node);
  paste(box, body);
  await vi.waitFor(() => expect(chipStatus(node)).toBe("failed"), WAIT);
  const badge = await vi.waitFor(() => {
    const found = node.querySelector<HTMLElement>("[data-large-paste-sent-inline]");
    expect(found).not.toBeNull();
    return found!;
  }, WAIT);
  expect(badge.textContent).toBe("Sent inline");
  await typeAndSend(box, "Explain");
  const sent = await vi.waitFor(() => { const inputs = newInputs(); expect(inputs).toHaveLength(1); return inputs[0]!; }, WAIT);
  expect(sent.text).toBe("Explain\n\n" + body);
  expect(sent.attachments ?? []).toEqual([]);
  // The chip and its failed upload are both gone: nothing is left to block the next send.
  await vi.waitFor(() => expect(node.querySelector("[data-large-paste-chip]")).toBeNull(), WAIT);
  paste(box, logLines(30, "second"));
  await vi.waitFor(() => expect(chipStatus(node)).toBe("failed"), WAIT);
  expect(node.querySelectorAll("[data-large-paste-chip]")).toHaveLength(1);
});

it("stops the send with a reason when a failed upload's body is too large to send inline", async () => {
  const body = logLines(3_400, "oversized");
  expect(body.length).toBeGreaterThan(120_000);
  const { node, newInputs } = mount(new RefusingUploadHost(demoWorld()));
  const box = await textbox(node);
  paste(box, body);
  await vi.waitFor(() => expect(chipStatus(node)).toBe("failed"), WAIT);
  expect(node.querySelector("[data-large-paste-sent-inline]")).toBeNull();
  expect(node.querySelector("[data-large-paste-inline-too-large]")).not.toBeNull();
  await typeAndSend(box, "Explain");
  await vi.waitFor(() => expect(node.textContent).toContain("Pasted text sent inline would pass the 120,000 character limit."), WAIT);
  expect(newInputs()).toEqual([]);
  expect(node.querySelectorAll("[data-large-paste-chip]")).toHaveLength(1);
});

