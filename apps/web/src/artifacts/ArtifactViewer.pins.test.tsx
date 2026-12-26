// @vitest-environment jsdom
// ArtifactViewer: retention pins on a version (artifact_set_pinned), the same rule as the phone (@goat2/client artifactPins).
import { act, createElement } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, describe, expect, it, vi } from "vitest";
import type { ArtifactRecord, ArtifactVersionRecord } from "@goat2/contracts-rs";
import { HostProvider } from "../host/HostProvider.tsx";
import { HostClient } from "../host/client.ts";
import { memoryStorage } from "../host/outbox.ts";
import type { ConnectionState, Transport } from "../host/transport.ts";
import type { ClientFrame, HostFrame } from "../host/wire.ts";
import { ArtifactViewer } from "./ArtifactViewer.tsx";
import { onOpenArtifactSourceThread, onRequestArtifactRevision } from "./navigation.ts";

(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;

const record = { artifactId: "art_1", title: "Plan", kind: "markdown", latestVersion: 2 } as unknown as ArtifactRecord;
const version = (n: number, pinned: boolean) => ({ version: n, pinned }) as unknown as ArtifactVersionRecord;

class ArtifactHost implements Transport {
  state: ConnectionState = "open";
  readonly sent: ClientFrame[] = [];
  versions = [version(2, false), version(1, true)];
  refusePin: string | null = null;
  /** host_status.artifactLibrary; null: the host has not answered. */
  library: boolean | null = null;
  private readonly frames = new Set<(frame: HostFrame) => void>();
  send(frame: ClientFrame): void {
    this.sent.push(frame);
    const reply = (value: Record<string, unknown>) => this.emit({ type: "command_result", reqId: (frame as { reqId: string }).reqId, ok: true, value } as HostFrame);
    if (frame.type === "subscribe_host_status" && this.library !== null) this.emit({ type: "host_status", subId: frame.subId, artifacts: true, ...(this.library ? { artifactLibrary: true } : {}) } as unknown as HostFrame);
    else if (frame.type === "artifact_mark_opened") reply({ artifactDetail: { artifact: { ...record, lastOpenedAtMs: 1 }, versions: this.versions } });
    else if (frame.type === "artifact_get") reply({ artifactDetail: { artifact: record, versions: this.versions } });
    else if (frame.type === "artifact_read_text") reply({ artifactText: { artifact: record, version: this.versions[0], text: "# Plan" } });
    else if (frame.type === "artifact_delete") reply({ artifactDeleted: { artifact: record, replayed: false } });
    else if (frame.type === "artifact_set_starred") reply({ artifactDetail: { artifact: { ...record, starred: frame.starred }, versions: this.versions } });
    else if (frame.type === "artifact_update") this.emit({ type: "command_result", reqId: frame.reqId, ok: false, error: { code: "conflict", reason: "version_conflict", message: "conflict", retryable: false } } as HostFrame);
    else if (frame.type === "artifact_set_pinned") {
      if (this.refusePin) {
        this.emit({ type: "command_result", reqId: frame.reqId, ok: false, error: { code: this.refusePin, reason: this.refusePin, message: "refused", retryable: false } } as HostFrame);
        return;
      }
      this.versions = this.versions.map((v) => (v.version === frame.version ? version(v.version, frame.pinned) : v));
      reply({ artifactDetail: { artifact: record, versions: this.versions } });
    }
  }
  private emit(frame: HostFrame) { queueMicrotask(() => { for (const cb of this.frames) cb(frame); }); }
  onFrame(cb: (frame: HostFrame) => void) { this.frames.add(cb); return () => { this.frames.delete(cb); }; }
  onState() { return () => {}; }
  close() { this.state = "closed"; }
}

let cleanup: (() => void) | null = null;
afterEach(() => { cleanup?.(); cleanup = null; document.body.innerHTML = ""; });

async function flush() {
  for (let i = 0; i < 6; i += 1) await act(async () => { await Promise.resolve(); await Promise.resolve(); });
}

async function render(host: ArtifactHost, deleted = false, viewerRecord = record, confirmDelete: (message: string, options: { variant: "destructive"; initialFocus: "cancel" }) => Promise<boolean> = async () => false) {
  const client = new HostClient(host, { outbox: memoryStorage(), cache: null, demo: null });
  const container = document.createElement("div");
  document.body.appendChild(container);
  const root = createRoot(container);
  act(() => {
    root.render(createElement(ArtifactViewer, {
      client, artifact: { artifactId: "art_1", machine: null }, record: viewerRecord, machineLabel: null, placement: "well", deleted, confirmDelete,
      renderMarkdown: (text: string) => createElement("pre", null, text),
    }));
  });
  cleanup = () => { act(() => root.unmount()); container.remove(); client.close(); };
  await flush();
  return container;
}

const pinButton = (container: HTMLElement) => container.querySelector<HTMLButtonElement>("[data-artifact-pin]");

describe("ArtifactViewer retention pins", () => {
  it("keeps the view selector and five named actions together in the header", async () => {
    const container = await render(new ArtifactHost());
    const header = container.querySelector(".artifact-viewer-title-row");
    for (const selector of ["[data-artifact-pin]", "[data-artifact-star]", "[data-artifact-copy]", "[data-artifact-download]", ".artifact-actions-menu summary", "[data-artifact-tab=preview]"]) {
      expect(header?.querySelector(selector), selector).not.toBeNull();
    }
  });
  it("offers copy and download for the displayed version", async () => {
    const container = await render(new ArtifactHost());
    expect(container.querySelector("[data-artifact-copy]")).not.toBeNull();
    expect(container.querySelector("[data-artifact-download]")).not.toBeNull();
  });
  it("only offers PNG export for supported visual kinds", async () => {
    const container = await render(new ArtifactHost());
    expect(container.querySelector("[data-artifact-export-png]")).toBeNull();
    cleanup?.(); cleanup = null;
    const svg = await render(new ArtifactHost(), false, { ...record, kind: "svg" });
    expect(svg.querySelector("[data-artifact-export-png]")).not.toBeNull();
  });
  it("explains why saving to a workspace is unavailable without a thread", async () => {
    const container = await render(new ArtifactHost());
    const save = container.querySelector<HTMLButtonElement>("[data-artifact-save-workspace]");
    expect(save?.disabled).toBe(true);
    expect(document.getElementById(save?.getAttribute("aria-describedby") ?? "")?.textContent).toContain("source thread");
  });
  it("offers to open a source thread when one exists", async () => {
    const container = await render(new ArtifactHost(), false, { ...record, threadId: "t" });
    const opened: string[] = [];
    const stop = onOpenArtifactSourceThread((id) => { if (id) opened.push(id); });
    const button = container.querySelector<HTMLButtonElement>("[data-artifact-source-thread]");
    expect(button).not.toBeNull();
    act(() => { button?.click(); });
    expect(opened).toEqual(["t"]);
    stop();
  });
  it("opens a source thread when asking for a revision", async () => {
    const container = await render(new ArtifactHost(), false, { ...record, threadId: "t" });
    const opened: string[] = [];
    const stop = onRequestArtifactRevision((id, _machine, prompt) => { if (id) opened.push(id + ":" + prompt); });
    const button = container.querySelector<HTMLButtonElement>("[data-artifact-revise]");
    expect(button).not.toBeNull();
    act(() => { button?.click(); });
    expect(opened[0]).toContain('t:');
    expect(opened[0]).toContain('"artifactId":"art_1"');
    stop();
  });
  it("steps between retained versions with brackets outside text fields", async () => {
    const container = await render(new ArtifactHost());
    act(() => { window.dispatchEvent(new KeyboardEvent("keydown", { key: "[", bubbles: true })); });
    expect(container.querySelector<HTMLSelectElement>("[data-artifact-version-picker]")?.value).toBe("1");
    expect(container.querySelector("[data-artifact-version-banner]")?.textContent).toContain("v1");
    act(() => { window.dispatchEvent(new KeyboardEvent("keydown", { key: "]", bubbles: true })); });
    expect(container.querySelector<HTMLSelectElement>("[data-artifact-version-picker]")?.value).toBe("2");
    const input = document.createElement("input"); container.appendChild(input);
    act(() => { input.dispatchEvent(new KeyboardEvent("keydown", { key: "[", bubbles: true })); });
    expect(container.querySelector<HTMLSelectElement>("[data-artifact-version-picker]")?.value).toBe("2");
  });
  it("stars the artifact through the host", async () => {
    const host = new ArtifactHost();
    const container = await render(host);
    const button = container.querySelector<HTMLButtonElement>("[data-artifact-star]");
    expect(button).not.toBeNull();
    act(() => { button?.click(); });
    await flush();
    expect(host.sent.filter((f) => f.type === "artifact_set_starred")).toMatchObject([{ artifactId: "art_1", starred: true }]);
  });
  it("keeps a draft visible when saving a stale version conflicts", async () => {
    const host = new ArtifactHost();
    const container = await render(host);
    const code = container.querySelector<HTMLButtonElement>('[data-artifact-tab="code"]');
    act(() => { code?.click(); });
    await flush();
    const edit = container.querySelector<HTMLButtonElement>("[data-artifact-edit]");
    expect(edit).not.toBeNull();
    act(() => { edit?.click(); });
    const draft = container.querySelector<HTMLTextAreaElement>("[data-artifact-draft]");
    expect(draft?.value).toBe("# Plan");
    act(() => { if (draft) { Object.getOwnPropertyDescriptor(HTMLTextAreaElement.prototype, "value")?.set?.call(draft, "my unsaved draft"); draft.dispatchEvent(new Event("input", { bubbles: true })); } });
    act(() => { container.querySelector<HTMLButtonElement>("[data-artifact-save]")?.click(); });
    await flush();
    expect(container.querySelector("[data-artifact-conflict]")).not.toBeNull();
    expect(container.querySelector<HTMLTextAreaElement>("[data-artifact-draft]")?.value).toBe("my unsaved draft");
    act(() => { container.querySelector<HTMLButtonElement>("[data-artifact-conflict] button")?.click(); });
    await flush();
    expect(container.querySelector("pre")?.textContent).toBe("# Plan");
    expect(container.querySelector<HTMLTextAreaElement>("[data-artifact-draft]")?.value).toBe("my unsaved draft");
    // Seeing the latest never re-bases the draft: saving stays blocked until the person chooses.
    expect(container.querySelector<HTMLButtonElement>("[data-artifact-save]")?.disabled).toBe(true);
    expect(container.querySelector("[data-artifact-use-latest]")).not.toBeNull();
    expect(container.querySelector("[data-artifact-keep-draft]")).not.toBeNull();
  });
  it("keeps an edit for its artifact while another one or nothing is shown", async () => {
    const client = new HostClient(new ArtifactHost(), { outbox: memoryStorage(), cache: null, demo: null });
    const container = document.createElement("div");
    document.body.appendChild(container);
    const root = createRoot(container);
    cleanup = () => { act(() => root.unmount()); container.remove(); client.close(); };
    const show = async (artifactId: string | null) => {
      act(() => root.render(createElement(HostProvider, { value: { client, now: () => new Date(), desktop: false, build: null }, children: artifactId === null ? null : createElement(ArtifactViewer, {
        client, artifact: { artifactId, machine: null }, record: { ...record, artifactId }, machineLabel: null, placement: "well", deleted: false, confirmDelete: async () => true,
        renderMarkdown: (text: string) => createElement("pre", null, text),
      }) })));
      await flush();
    };
    const draft = () => container.querySelector<HTMLTextAreaElement>("[data-artifact-draft]");
    await show("art_1");
    act(() => { container.querySelector<HTMLButtonElement>('[data-artifact-tab="code"]')?.click(); });
    await flush();
    act(() => { container.querySelector<HTMLButtonElement>("[data-artifact-edit]")?.click(); });
    act(() => { Object.getOwnPropertyDescriptor(HTMLTextAreaElement.prototype, "value")?.set?.call(draft(), "half an edit"); draft()?.dispatchEvent(new Event("input", { bubbles: true })); });
    await show("art_2");
    expect(draft()).toBeNull();
    await show(null);
    await show("art_1");
    expect(draft()?.value).toBe("half an edit");
    act(() => { [...container.querySelectorAll("button")].find((b) => b.textContent === "Cancel")?.click(); });
    await show(null);
    await show("art_1");
    expect(draft()).toBeNull();
  });
  it("re-bases a conflicting draft only on an explicit choice", async () => {
    const host = new ArtifactHost();
    const container = await render(host);
    act(() => { container.querySelector<HTMLButtonElement>('[data-artifact-tab="code"]')?.click(); });
    await flush();
    act(() => { container.querySelector<HTMLButtonElement>("[data-artifact-edit]")?.click(); });
    const type = (value: string) => act(() => { const draft = container.querySelector<HTMLTextAreaElement>("[data-artifact-draft]"); if (draft) { Object.getOwnPropertyDescriptor(HTMLTextAreaElement.prototype, "value")?.set?.call(draft, value); draft.dispatchEvent(new Event("input", { bubbles: true })); } });
    type("mine");
    act(() => { container.querySelector<HTMLButtonElement>("[data-artifact-save]")?.click(); });
    await flush();
    act(() => { container.querySelector<HTMLButtonElement>("[data-artifact-conflict] button")?.click(); });
    await flush();
    const updates = () => host.sent.filter((f) => f.type === "artifact_update");
    expect(updates()).toHaveLength(1);
    // Use latest: the draft becomes the latest text and saving is allowed again.
    act(() => { container.querySelector<HTMLButtonElement>("[data-artifact-use-latest]")?.click(); });
    expect(container.querySelector<HTMLTextAreaElement>("[data-artifact-draft]")?.value).toBe("# Plan");
    expect(container.querySelector<HTMLButtonElement>("[data-artifact-save]")?.disabled).toBe(false);
    // Conflict again, then keep my draft: the save names the latest version as its base, knowingly.
    type("mine again");
    act(() => { container.querySelector<HTMLButtonElement>("[data-artifact-save]")?.click(); });
    await flush();
    act(() => { container.querySelector<HTMLButtonElement>("[data-artifact-conflict] button")?.click(); });
    await flush();
    act(() => { container.querySelector<HTMLButtonElement>("[data-artifact-keep-draft]")?.click(); });
    expect(container.querySelector<HTMLTextAreaElement>("[data-artifact-draft]")?.value).toBe("mine again");
    act(() => { container.querySelector<HTMLButtonElement>("[data-artifact-save]")?.click(); });
    await flush();
    expect(updates().at(-1)).toMatchObject({ text: "mine again", expectedVersion: record.latestVersion });
  });
  it("opens inline rename on double click and rejects an empty title", async () => {
    const container = await render(new ArtifactHost());
    act(() => { container.querySelector("[data-artifact-title]")?.dispatchEvent(new MouseEvent("dblclick", { bubbles: true })); });
    const input = container.querySelector<HTMLInputElement>("[data-artifact-rename-input]");
    expect(input).not.toBeNull();
    act(() => { if (input) { const setter = Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, "value")?.set; setter?.call(input, " "); input.dispatchEvent(new Event("input", { bubbles: true })); } });
    act(() => { input?.form?.dispatchEvent(new Event("submit", { bubbles: true, cancelable: true })); });
    expect(container.querySelector("[data-artifact-rename-error]")).not.toBeNull();
  });
  it("asks for confirmation before deleting the named artifact", async () => {
    const host = new ArtifactHost();
    const confirm = vi.fn().mockResolvedValueOnce(false).mockResolvedValueOnce(true);
    const container = await render(host, false, record, confirm);
    const button = container.querySelector<HTMLButtonElement>("[data-artifact-delete]");
    expect(button).not.toBeNull();
    act(() => { button?.click(); });
    expect(confirm).toHaveBeenCalledWith(expect.stringContaining("Plan"), { variant: "destructive", initialFocus: "cancel" });
    expect(host.sent.some((f) => f.type === "artifact_delete")).toBe(false);
    await flush();
    expect(host.sent.some((f) => f.type === "artifact_delete")).toBe(false);
    act(() => { button?.click(); });
    await flush();
    expect(host.sent.filter((f) => f.type === "artifact_delete")).toMatchObject([{ artifactId: "art_1", expectedVersion: 2 }]);
    expect(container.textContent).toContain("This artifact was deleted");
  });
  it("replaces a deleted artifact with a calm status even if the cached record remains", async () => {
    const container = await render(new ArtifactHost(), true);
    expect(container.textContent).toContain("This artifact was deleted");
    expect(container.querySelector("[data-artifact-version-picker]")).toBeNull();
  });
  it("pins the shown version and then offers to unpin it", async () => {
    const host = new ArtifactHost();
    const container = await render(host);
    const button = pinButton(container);
    expect(button?.getAttribute("aria-pressed")).toBe("false");
    expect(button?.textContent).toContain("Pin");
    act(() => { button?.click(); });
    await flush();
    expect(host.sent.filter((f) => f.type === "artifact_set_pinned")).toMatchObject([{ artifactId: "art_1", version: 2, pinned: true }]);
    expect(pinButton(container)?.getAttribute("aria-pressed")).toBe("true");
    expect(pinButton(container)?.textContent).toContain("Unpin");
  });

  it("shows pinned versions in the version picker", async () => {
    const container = await render(new ArtifactHost());
    const options = [...container.querySelectorAll("[data-artifact-version-picker] option")].map((o) => o.textContent);
    expect(options[1]).toContain("pinned");
    expect(options[0]).not.toContain("pinned");
  });

  it("explains the host's pin cap instead of a raw refusal", async () => {
    const host = new ArtifactHost();
    host.refusePin = "pinned_version_limit_exceeded";
    const container = await render(host);
    act(() => { pinButton(container)?.click(); });
    await flush();
    expect(container.querySelector("[data-artifact-notice]")?.textContent).toContain("25");
    expect(pinButton(container)?.getAttribute("aria-pressed")).toBe("false");
  });
});

describe("ArtifactViewer opened artifacts", () => {
  const opened = (host: ArtifactHost) => host.sent.filter((f) => f.type === "artifact_mark_opened");

  it("reports the artifact it shows as opened once, however often it reads it again", async () => {
    const host = new ArtifactHost();
    host.library = true;
    const container = await render(host);
    expect(opened(host)).toMatchObject([{ artifactId: "art_1" }]);
    const reads = host.sent.filter((f) => f.type === "artifact_get").length;
    act(() => pinButton(container)!.click());
    await flush();
    expect(host.sent.filter((f) => f.type === "artifact_get").length).toBeGreaterThanOrEqual(reads);
    expect(opened(host)).toHaveLength(1);
  });

  it("reports nothing to a host without the library", async () => {
    const host = new ArtifactHost();
    host.library = false;
    await render(host);
    expect(opened(host)).toEqual([]);
  });
});
