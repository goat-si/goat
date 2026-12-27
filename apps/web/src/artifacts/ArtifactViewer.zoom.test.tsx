// @vitest-environment jsdom
// The zoom of an artifact tab: its header control, the More menu's row, every kind's body, and the level a tab keeps
// while its viewer unmounts. Real layout: ArtifactZoom.browser.test.tsx.
import { act, createElement } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, describe, expect, it } from "vitest";
import type { ArtifactRecord, ArtifactVersionRecord } from "@goat2/contracts-rs";
import { HostClient } from "../host/client.ts";
import { memoryStorage } from "../host/outbox.ts";
import type { ConnectionState, Transport } from "../host/transport.ts";
import type { ClientFrame, HostFrame } from "../host/wire.ts";
import { ArtifactViewer } from "./ArtifactViewer.tsx";
import { artifactZoomKey, artifactZooms } from "./artifactZoom.ts";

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
const unmount = () => { cleanup?.(); cleanup = null; };
afterEach(() => { unmount(); document.body.innerHTML = ""; artifactZooms.step(KEY, "reset", false); });

async function flush() {
  for (let i = 0; i < 6; i += 1) await act(async () => { await Promise.resolve(); await Promise.resolve(); });
}

async function render(kind: string, title: string, texts: Record<number, string>, panelId = "thread-1") {
  const record = { artifactId: "art_1", title, kind, latestVersion: 2, capabilities: { storage: false } } as unknown as ArtifactRecord;
  const client = new HostClient(new Host(record, texts), { outbox: memoryStorage(), cache: null, demo: null });
  const container = document.createElement("div");
  document.body.appendChild(container);
  const root = createRoot(container);
  act(() => {
    root.render(createElement(ArtifactViewer, {
      client, artifact: { artifactId: "art_1", machine: null }, record, machineLabel: null, placement: "panel", panelId, confirmDelete: async () => false,
      renderMarkdown: (text: string) => createElement("div", { "data-rendered": "" }, text),
    }));
  });
  cleanup = () => { act(() => root.unmount()); container.remove(); client.close(); };
  await flush();
  return container;
}

const click = async (el: Element | null | undefined) => { act(() => { (el as HTMLElement | null)?.click(); }); await flush(); };

const KEY = artifactZoomKey("thread-1", "", "art_1");
const root = (c: Element) => c.querySelector<HTMLElement>("[data-artifact-viewer]");
const control = (c: Element) => c.querySelector("[data-panel-zoom]");
const shownZoom = (c: Element) => root(c)?.style.getPropertyValue("--artifact-zoom");

describe("ArtifactViewer zoom", () => {
  it("shows nothing at 100%, then the level with minus, plus and a click back to 100%", async () => {
    const c = await render("markdown", "Plan", { 1: "# One", 2: "# Two" });
    expect(control(c)).toBeNull();
    expect(root(c)?.hasAttribute("data-zoomed")).toBe(false);
    act(() => artifactZooms.step(KEY, "in", false));
    expect(control(c)?.querySelector("[data-panel-zoom-level]")?.textContent).toBe("110%");
    expect(shownZoom(c)).toBe("1.1");
    await click(control(c)?.querySelector("[data-panel-zoom-step='in']"));
    expect(shownZoom(c)).toBe("1.25");
    await click(control(c)?.querySelector("[data-panel-zoom-step='out']"));
    expect(shownZoom(c)).toBe("1.1");
    await click(control(c)?.querySelector("[data-panel-zoom-level]"));
    expect(artifactZooms.read(KEY).level).toBe(1);
    expect(control(c)).toBeNull();
  });

  it("starts from the More menu, which stays open while the level changes", async () => {
    const c = await render("html", "Report", { 1: "<p>1</p>", 2: "<p>2</p>" });
    const menu = c.querySelector<HTMLDetailsElement>("details.artifact-actions-menu");
    if (menu) menu.open = true;
    await click(c.querySelector("[data-artifact-menu-zoom-step='in']"));
    expect(menu?.open).toBe(true);
    expect(shownZoom(c)).toBe("1.1");
    expect(c.querySelector("[data-artifact-menu-zoom]")?.textContent).toContain("110%");
  });

  it("zooms every kind in Preview, Code and Diff", async () => {
    for (const [kind, title] of [["html", "Report"], ["markdown", "Plan"], ["chart_json", "Chart"], ["code", "a.ts"], ["svg", "Path"], ["mermaid", "Flow"]] as const) {
      const c = await render(kind, title, { 1: "a", 2: "b" });
      act(() => artifactZooms.step(KEY, "in", kind === "svg" || kind === "mermaid"));
      const drawing = kind === "svg" || kind === "mermaid";
      const viewer = c.querySelector("[data-artifact-viewer]");
      expect(viewer?.getAttribute("data-artifact-zoom-key")).toBe(KEY);
      expect(viewer?.hasAttribute("data-artifact-zoom-canvas")).toBe(drawing);
      // A drawing's own pill shows its level, so the header stays quiet.
      if (drawing) {
        expect(c.querySelector("[data-artifact-canvas]")?.getAttribute("data-zoom")).toBe("1.25");
        expect(control(c)).toBeNull();
      } else expect(shownZoom(c)).toBe("1.1");
      for (const tab of ["code", "diff"]) {
        await click(c.querySelector("[data-artifact-tab='" + tab + "']"));
        expect(shownZoom(c)).toBe(drawing ? "1.25" : "1.1");
        expect(viewer?.hasAttribute("data-artifact-zoom-canvas")).toBe(false);
      }
      unmount(); artifactZooms.step(KEY, "reset", false);
    }
  });

  it("keeps the level when the tab is shown again, and gives the same artifact in another thread its own", async () => {
    await render("markdown", "Plan", { 1: "a", 2: "b" });
    act(() => artifactZooms.step(KEY, "out", false));
    unmount();
    const again = await render("markdown", "Plan", { 1: "a", 2: "b" });
    expect(shownZoom(again)).toBe("0.9");
    unmount();
    expect(control(await render("markdown", "Plan", { 1: "a", 2: "b" }, "thread-2"))).toBeNull();
  });

  it("belongs to its tab while the artifact is still loading", () => {
    const client = new HostClient(new Host({ artifactId: "art_1" } as unknown as ArtifactRecord, {}), { outbox: memoryStorage(), cache: null, demo: null });
    const container = document.createElement("div");
    document.body.appendChild(container);
    const root = createRoot(container);
    act(() => root.render(createElement(ArtifactViewer, {
      client, artifact: { artifactId: "art_1", machine: null }, record: null, machineLabel: null, placement: "panel", panelId: "thread-1", confirmDelete: async () => false, renderMarkdown: () => null,
    })));
    cleanup = () => { act(() => root.unmount()); container.remove(); client.close(); };
    expect(container.querySelector("[data-artifact-title]")).toBeNull();
    expect(container.querySelector("[data-artifact-viewer]")?.getAttribute("data-artifact-zoom-key")).toBe(KEY);
  });

  it("puts a moved drawing back when it is reset from the keyboard route", async () => {
    const c = await render("svg", "Path", { 1: "<svg/>", 2: "<svg/>" });
    const canvas = c.querySelector<HTMLElement>("[data-artifact-canvas]");
    const pointer = (type: string, x: number) => act(() => { canvas?.dispatchEvent(new MouseEvent(type, { bubbles: true, button: 0, clientX: x, clientY: 0 })); });
    pointer("pointerdown", 0);
    pointer("pointermove", 40);
    expect(canvas?.getAttribute("data-panned")).toBe("true");
    act(() => artifactZooms.step(KEY, "reset", true));
    expect(canvas?.getAttribute("data-panned")).toBe("false");
  });
});
