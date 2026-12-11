// @vitest-environment jsdom
// ArtifactViewer polish (owner 2026-12-12): kind badge, version stepper, Code view with language and line count, the
// zoomable canvas for SVG and Mermaid, the HTML width toggle and the side-by-side compare.
import { act, createElement } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, describe, expect, it } from "vitest";
import type { ArtifactRecord, ArtifactVersionRecord } from "@goat2/contracts-rs";
import { HostClient } from "../host/client.ts";
import { memoryStorage } from "../host/outbox.ts";
import type { ConnectionState, Transport } from "../host/transport.ts";
import type { ClientFrame, HostFrame } from "../host/wire.ts";
import { ArtifactViewer } from "./ArtifactViewer.tsx";

(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;

const version = (n: number) => ({ version: n, pinned: false }) as unknown as ArtifactVersionRecord;

class Host implements Transport {
  state: ConnectionState = "open";
  readonly versions = [version(2), version(1)];
  readonly record: ArtifactRecord;
  readonly texts: Record<number, string>;
  constructor(record: ArtifactRecord, texts: Record<number, string>) {
    this.record = record;
    this.texts = texts;
  }
  private readonly frames = new Set<(frame: HostFrame) => void>();
  send(frame: ClientFrame): void {
    const reply = (value: Record<string, unknown>) => queueMicrotask(() => { for (const cb of this.frames) cb({ type: "command_result", reqId: (frame as { reqId: string }).reqId, ok: true, value } as HostFrame); });
    if (frame.type === "artifact_get") reply({ artifactDetail: { artifact: this.record, versions: this.versions } });
    else if (frame.type === "artifact_read_text") {
      const n = frame.version ?? this.record.latestVersion;
      reply({ artifactText: { artifact: this.record, version: version(n), text: this.texts[n] ?? "" } });
    }
  }
  onFrame(cb: (frame: HostFrame) => void) { this.frames.add(cb); return () => { this.frames.delete(cb); }; }
  onState() { return () => {}; }
  close() { this.state = "closed"; }
}

let cleanup: (() => void) | null = null;
afterEach(() => { cleanup?.(); cleanup = null; document.body.innerHTML = ""; });

async function flush() {
  for (let i = 0; i < 6; i += 1) await act(async () => { await Promise.resolve(); await Promise.resolve(); });
}

async function render(kind: string, title: string, texts: Record<number, string>) {
  const record = { artifactId: "art_1", title, kind, latestVersion: 2, capabilities: { storage: false } } as unknown as ArtifactRecord;
  const client = new HostClient(new Host(record, texts), { outbox: memoryStorage(), cache: null, demo: null });
  const container = document.createElement("div");
  document.body.appendChild(container);
  const root = createRoot(container);
  act(() => {
    root.render(createElement(ArtifactViewer, {
      client, artifact: { artifactId: "art_1", machine: null }, record, machineLabel: null, placement: "well", confirmDelete: async () => false,
      renderMarkdown: (text: string) => createElement("div", { "data-rendered": "" }, text),
    }));
  });
  cleanup = () => { act(() => root.unmount()); container.remove(); client.close(); };
  await flush();
  return container;
}

const click = async (el: Element | null | undefined) => { act(() => { (el as HTMLElement | null)?.click(); }); await flush(); };

describe("ArtifactViewer polish", () => {
  it("names the kind and steps between versions from the header", async () => {
    const c = await render("markdown", "Plan", { 1: "# One", 2: "# Two" });
    expect(c.querySelector("[data-artifact-kind-badge]")?.textContent).toBe("Markdown");
    const picker = () => c.querySelector<HTMLSelectElement>("[data-artifact-version-picker]");
    expect(picker()?.value).toBe("2");
    expect([...picker()!.options].map((o) => o.textContent)[0]).toBe("v2 (latest)");
    expect(c.querySelector<HTMLButtonElement>("[data-artifact-version-step='newer']")?.disabled).toBe(true);
    await click(c.querySelector("[data-artifact-version-step='older']"));
    expect(picker()?.value).toBe("1");
    expect(c.querySelector<HTMLButtonElement>("[data-artifact-version-step='older']")?.disabled).toBe(true);
    await click(c.querySelector("[data-artifact-version-step='newer']"));
    expect(picker()?.value).toBe("2");
  });

  it("shows code with its language, a line count and a numbered gutter", async () => {
    const c = await render("code", "rateLimiter.ts", { 1: "a\n", 2: "const a = 1;\nconst b = 2;\nconst c = 3;\n" });
    await click(c.querySelector("[data-artifact-tab='code']"));
    const code = c.querySelector("[data-artifact-code]");
    expect(code?.getAttribute("data-language")).toBe("ts");
    expect(c.querySelector("[data-artifact-code-language]")?.textContent).toBe("ts");
    expect(c.querySelector("[data-artifact-line-count]")?.textContent).toBe("3 lines");
    expect(code?.querySelector("[data-rendered]")?.textContent).toContain("```ts");
    expect(c.querySelector("[data-artifact-edit]")).not.toBeNull();
  });

  it("draws SVG on a canvas that zooms, resets and toggles its grid", async () => {
    const c = await render("svg", "Path", { 1: "<svg/>", 2: "<svg xmlns='http://www.w3.org/2000/svg'/>" });
    const canvas = () => c.querySelector<HTMLElement>("[data-artifact-canvas]");
    expect(canvas()?.querySelector("img")).not.toBeNull();
    expect(canvas()?.getAttribute("data-zoom")).toBe("1");
    await click(c.querySelector("[data-artifact-zoom='in']"));
    expect(canvas()?.getAttribute("data-zoom")).toBe("1.25");
    expect(c.querySelector("[data-artifact-zoom-level]")?.textContent).toBe("125%");
    await click(c.querySelector("[data-artifact-zoom='reset']"));
    expect(canvas()?.getAttribute("data-zoom")).toBe("1");
    expect(canvas()?.getAttribute("data-grid")).toBe("true");
    await click(c.querySelector("[data-artifact-canvas-grid]"));
    expect(canvas()?.getAttribute("data-grid")).toBe("false");
  });

  it("draws Mermaid on the same canvas", async () => {
    const c = await render("mermaid", "Flow", { 1: "flowchart LR\n A-->B", 2: "flowchart LR\n A-->C" });
    expect(c.querySelector("[data-artifact-canvas] [data-rendered]")?.textContent).toContain("```mermaid");
    // Code shows the diagram's source, never a second rendering of it.
    await click(c.querySelector("[data-artifact-tab='code']"));
    expect(c.querySelector("[data-artifact-code] [data-rendered]")?.textContent).toContain("```mermaid-source");
    expect(c.querySelector("[data-artifact-code-language]")?.textContent).toBe("mermaid");
  });

  it("lets an HTML preview switch between desktop and phone widths", async () => {
    const c = await render("html", "Report", { 1: "<p>1</p>", 2: "<p>2</p>" });
    const viewport = () => c.querySelector("[data-artifact-viewport]")?.getAttribute("data-viewport");
    expect(viewport()).toBe("desktop");
    await click(c.querySelector("[data-artifact-viewport-option='mobile']"));
    expect(viewport()).toBe("mobile");
  });

  it("compares two versions side by side for kinds with a preview, and line by line otherwise", async () => {
    const c = await render("markdown", "Plan", { 1: "# One", 2: "# Two" });
    await click(c.querySelector("[data-artifact-tab='diff']"));
    expect(c.querySelector("[data-artifact-diff]")).not.toBeNull();
    await click(c.querySelector("[data-artifact-compare-mode='visual']"));
    const old = c.querySelector("[data-artifact-compare-pane='old']");
    const next = c.querySelector("[data-artifact-compare-pane='new']");
    expect(old?.textContent).toContain("v1");
    expect(old?.querySelector("[data-rendered]")?.textContent).toBe("# One");
    expect(next?.textContent).toContain("v2");
    expect(next?.querySelector("[data-rendered]")?.textContent).toBe("# Two");
    cleanup?.(); cleanup = null;
    const code = await render("code", "a.ts", { 1: "a", 2: "b" });
    await click(code.querySelector("[data-artifact-tab='diff']"));
    expect(code.querySelector("[data-artifact-compare-mode]")).toBeNull();
  });
});

