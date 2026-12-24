// @vitest-environment jsdom
// Owner report 2026-12-24: an artifact made in one thread and named in another thread or a bot chat could not be opened
// there. A goat-artifact link opens it in the panel around the message, and where this window has no such panel (a
// popped-out thread, the thread beside a bot chat) in that thread elsewhere: a click never does nothing.
import { act, createElement, type ReactNode } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { ThreadId } from "@goat2/contracts";
import type { MachineRef, ThreadCard } from "@goat2/contracts-rs";
import { scopeThreadRef } from "@goat2/client/scoped-refs";
import { onOpenInArtifacts } from "./navigation.ts";
import { GOAT2_ENVIRONMENT_ID } from "../environment.ts";
import { HostClient } from "../host/client.ts";
import { HostProvider } from "../host/HostProvider.tsx";
import { memoryStorage } from "../host/outbox.ts";
import type { Transport } from "../host/transport.ts";
import type { ClientFrame, HostFrame } from "../host/wire.ts";
import { installRightPanelHost } from "../rightPanel/panelHost.ts";
import { PanelThreadContext } from "../rightPanel/panelThreadContext.ts";
import { selectThreadRightPanelState, useRightPanelStore } from "../rightPanelStore.ts";
import { V1I18n, V1TooltipProvider } from "../surfaces.ts";
import ChatMarkdown from "../components/ChatMarkdown.tsx";

(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;
window.matchMedia ??= ((query: string) => ({ matches: false, media: query, addEventListener() {}, removeEventListener() {}, addListener() {}, removeListener() {} })) as never;
globalThis.ResizeObserver ??= class { observe() {} unobserve() {} disconnect() {} } as never;

const ID = "art_0123456789abcdef0123456789abcdef";
const HREF = "goat-artifact://v1/" + ID;
const ref = (id: string) => scopeThreadRef(GOAT2_ENVIRONMENT_ID, ThreadId.make(id));
const panel = (id: string) => selectThreadRightPanelState(useRightPanelStore.getState().byThreadKey, ref(id));

const cleanups: Array<() => void> = [];
/** This window shows the panel of this thread, or none. */
function windowShows(threadId: string | null) {
  const reveal = vi.fn();
  const openThread = vi.fn();
  cleanups.push(installRightPanelHost({ panelRef: () => (threadId === null ? null : ref(threadId)), reveal, view: () => ({ key: "", panel: true }), openThread }));
  return { reveal, openThread };
}
let opened: ReturnType<typeof vi.fn>;
beforeEach(() => {
  opened = vi.fn(() => ({ focus() {} }));
  vi.stubGlobal("open", opened);
});
afterEach(() => {
  while (cleanups.length > 0) cleanups.pop()?.();
  vi.unstubAllGlobals();
  delete (window as { goat2Desktop?: unknown }).goat2Desktop;
});

function render(text: string, options: { readonly threadId?: string; readonly panelThreadId?: string; readonly artifacts?: ReadonlyArray<Record<string, unknown>>; readonly runsOn?: MachineRef; readonly onMachine?: ReadonlyArray<Record<string, unknown>> } = {}) {
  const sent: ClientFrame[] = [];
  const cards = options.threadId && options.runsOn ? { [options.threadId]: { id: options.threadId, title: "T", status: "idle", machine: options.runsOn } as unknown as ThreadCard } : {};
  const listeners = new Set<(frame: HostFrame) => void>();
  const transport: Transport = {
    state: "open",
    send: (frame) => {
      sent.push(frame);
      const { type, subId } = frame as { type: string; subId?: string };
      if (type === "subscribe_host_status") queueMicrotask(() => { for (const cb of listeners) cb({ type: "host_status", subId, artifacts: true, remoteArtifacts: true } as never); });
      if (type !== "artifact_get") return;
      const { reqId, artifactId, machine } = frame as { reqId: string; artifactId: string; machine?: MachineRef };
      const artifact = ((machine ? options.onMachine : options.artifacts) ?? []).find((a) => a.artifactId === artifactId);
      const answer = artifact
        ? { ok: true, value: { artifactDetail: { artifact, versions: [] } } }
        : { ok: false, error: { code: "not_found", reason: "not_found", message: "No such artifact", retryable: false } };
      queueMicrotask(() => { for (const cb of listeners) cb({ type: "command_result", reqId, ...answer } as never); });
    },
    close() {},
    onState: () => () => {},
    onFrame: (cb) => { listeners.add(cb); return () => listeners.delete(cb); },
  };
  const client = new HostClient(transport, { outbox: memoryStorage(), cache: { load: () => ({ cards, bots: {} }), save: () => {} }, demo: null });
  const host = document.createElement("div");
  document.body.appendChild(host);
  const root = createRoot(host);
  cleanups.push(() => { act(() => root.unmount()); client.close(); host.remove(); });
  let content: ReactNode = createElement(ChatMarkdown, { text, cwd: undefined, environmentId: GOAT2_ENVIRONMENT_ID, ...(options.threadId ? { threadRef: ref(options.threadId) } : {}) });
  if (options.panelThreadId) content = createElement(PanelThreadContext, { value: options.panelThreadId }, content);
  act(() => root.render(createElement(HostProvider, { value: { client, now: () => new Date(), desktop: false, build: null } } as never, createElement(V1I18n, null, createElement(V1TooltipProvider, null, content)))));
  return { host, sent, chip: () => host.querySelector<HTMLButtonElement>("[data-markdown-artifact-link]") };
}

const stored = (title: string) => ({ artifactId: ID, title, kind: "html", latestVersion: 2, latestVersionId: "v2", threadId: "t-other", createdAtMs: 1, updatedAtMs: 2, capabilities: {}, status: "active", origin: "local" });
const STUDIO: MachineRef = { nodeId: "studio-1", name: "Studio" };
const reads = (sent: readonly ClientFrame[]) => sent.filter((f) => f.type === "artifact_get" || f.type === "artifact_list").map((f) => [f.type, (f as { machine?: MachineRef }).machine?.nodeId ?? null]);

const click = (el: HTMLElement | null) => act(async () => { el!.click(); await Promise.resolve(); });

describe("goat-artifact links", () => {
  it("draws the link's words until the host names the artifact, then its own title and kind, and never lists the machine", async () => {
    const { chip, sent } = render("See [an old title](" + HREF + ").", { threadId: "t-a", artifacts: [stored("Release plan")] });
    expect(chip()?.textContent).toBe("an old title");
    await vi.waitFor(() => expect(chip()?.textContent).toBe("Release planHTML page"));
    expect(chip()?.dataset.markdownCopy).toBe("[Release plan](" + HREF + ")");
    expect(reads(sent)).toEqual([["artifact_get", null]]);
  });

  it("prefers the artifact of the machine the thread runs on, and takes this machine's where that one has none", async () => {
    const both = render("[Plan](" + HREF + ")", { threadId: "t-a", runsOn: STUDIO, artifacts: [stored("Here")], onMachine: [stored("On Studio")] });
    await vi.waitFor(() => expect(both.chip()?.textContent).toBe("On StudioHTML page"));
    expect(both.chip()?.dataset.markdownArtifactHost).toBe("studio-1");
    const here = render("[Plan](" + HREF + ")", { threadId: "t-a", runsOn: STUDIO, artifacts: [stored("Here")] });
    await vi.waitFor(() => expect(here.chip()?.textContent).toBe("HereHTML page"));
    expect(here.chip()?.dataset.markdownArtifactHost).toBeUndefined();
    expect(reads(here.sent).toSorted()).toEqual([["artifact_get", null], ["artifact_get", "studio-1"]].toSorted());
  });

  it("opens in the right panel of the thread that names it, at the version it names", async () => {
    windowShows("t-reader");
    const { chip } = render("[Plan](" + HREF + "?version=3)", { threadId: "t-reader" });
    await click(chip());
    expect(panel("t-reader")).toMatchObject({ isOpen: true, surfaces: [{ kind: "artifact", artifactId: ID, machine: null, version: 3 }] });
    expect(opened).not.toHaveBeenCalled();
  });

  it("swaps a bot chat's inspector for the panel that shows it", async () => {
    const { reveal } = windowShows("t-irene");
    const { chip } = render("[Plan](" + HREF + ")", { threadId: "t-irene" });
    await click(chip());
    expect(reveal).toHaveBeenCalledOnce();
    expect(panel("t-irene").surfaces).toMatchObject([{ kind: "artifact", artifactId: ID }]);
  });

  it("opens beside a side chat, in the main thread's panel", async () => {
    windowShows("t-main");
    const { chip } = render("[Plan](" + HREF + ")", { threadId: "t-side", panelThreadId: "t-main" });
    await click(chip());
    expect(panel("t-main").surfaces).toMatchObject([{ kind: "artifact", artifactId: ID }]);
    expect(panel("t-side").surfaces).toEqual([]);
  });

  it("opens its thread with the artifact in a new browser tab where this window has no panel", async () => {
    windowShows(null);
    const { chip } = render("[Plan](" + HREF + "?version=3&host=peer-b)", { threadId: "t-popout" });
    await click(chip());
    expect(opened).toHaveBeenCalledOnce();
    const page = new URL(String(opened.mock.calls[0]![0]));
    expect([page.origin, page.pathname, page.searchParams.get("panel")]).toEqual([window.location.origin, "/threads/t-popout", "1"]);
    // The new tab reads the saved panel, which has the artifact on the machine and at the version the link names.
    expect(panel("t-popout").surfaces).toMatchObject([{ kind: "artifact", artifactId: ID, machine: { nodeId: "peer-b" }, version: 3 }]);
  });

  it("opens its thread with the artifact in the main window of the desktop app", async () => {
    (window as { goat2Desktop?: unknown }).goat2Desktop = { threadPopouts: { open: vi.fn() } };
    const { openThread } = windowShows(null);
    const { chip } = render("[Plan](" + HREF + ")", { threadId: "t-popout-desktop" });
    await click(chip());
    expect(openThread).toHaveBeenCalledWith(ref("t-popout-desktop"));
    expect(panel("t-popout-desktop").surfaces).toMatchObject([{ kind: "artifact", artifactId: ID }]);
    expect(opened).not.toHaveBeenCalled();
  });

  it("shows the Artifacts page on hosted web where this window has no panel: a new tab would not be signed in", async () => {
    const seen = vi.fn();
    vi.stubEnv("VITE_GOAT2_HOSTED", "1");
    windowShows(null);
    cleanups.push(onOpenInArtifacts(seen), () => vi.unstubAllEnvs());
    const { chip } = render("[Plan](" + HREF + ")", { threadId: "t-hosted" });
    await click(chip());
    expect(seen).toHaveBeenCalledWith({ artifactId: ID, machine: null, title: "Plan", version: null });
    expect(opened).not.toHaveBeenCalled();
  });

  it("shows the Artifacts page for text no thread holds, such as a pull request", async () => {
    const seen = vi.fn();
    cleanups.push(onOpenInArtifacts(seen));
    const { chip } = render("[Plan](" + HREF + ")");
    await click(chip());
    expect(seen).toHaveBeenCalledWith({ artifactId: ID, machine: null, title: "Plan", version: null });
  });

  it("asks a machine a message names nothing until the person clicks", () => {
    const { sent, chip } = render("[Plan](" + HREF + "?host=stranger-1)", { threadId: "t-a" });
    expect(chip()?.dataset.markdownArtifactHost).toBe("stranger-1");
    expect(sent.filter((frame) => JSON.stringify(frame).includes("stranger-1"))).toEqual([]);
  });

  it.each([HREF + "?token=x", HREF + "/x", "goat-artifact://v1/thr_1", HREF + "?host=a%2Fb"])("leaves %s as words", (href) => {
    const { host, chip } = render("[Plan](" + href + ")", { threadId: "t-a" });
    expect(chip()).toBeNull();
    expect(host.textContent).toContain("Plan");
    expect(host.innerHTML).not.toContain("goat-artifact:");
  });
});
