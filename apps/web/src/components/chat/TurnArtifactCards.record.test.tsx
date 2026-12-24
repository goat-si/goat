// @vitest-environment jsdom
// The views of one artifact (a turn's chip, the right panel's tab) read it alone (artifact_get) and follow it live; they
// never list the machine.
import { act, createElement, type ReactNode } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, expect, it } from "vitest";
import type { ArtifactRecord } from "@goat2/contracts-rs";
import { HostClient } from "../../host/client.ts";
import { HostProvider } from "../../host/HostProvider.tsx";
import { memoryStorage } from "../../host/outbox.ts";
import type { Transport } from "../../host/transport.ts";
import type { ClientFrame, HostFrame } from "../../host/wire.ts";
import { ArtifactPanelSurface } from "../../rightPanel/ArtifactPanelSurface.tsx";
import { V1I18n, V1TooltipProvider } from "../../surfaces.ts";
import { TurnArtifactCardsRow } from "./TurnArtifactCards.tsx";
import { TimelineRowCtx, type TimelineRowSharedState } from "./timelineRowContext";

(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;
window.matchMedia ??= ((query: string) => ({ matches: false, media: query, addEventListener() {}, removeEventListener() {}, addListener() {}, removeListener() {} })) as never;
globalThis.ResizeObserver ??= class { observe() {} unobserve() {} disconnect() {} } as never;

const ID = "art_0123456789abcdef0123456789abcdef";
const stored: ArtifactRecord = {
  artifactId: ID, title: "Release plan", kind: "html", status: "active", latestVersion: 1, latestVersionId: "v1",
  capabilities: { ai: false, storage: false, offlineSnapshot: false, share: false }, origin: "local", createdAtMs: 1, updatedAtMs: 1,
};

let cleanup: (() => void) | null = null;
afterEach(() => { cleanup?.(); cleanup = null; });

const flush = async () => { for (let i = 0; i < 6; i += 1) await act(async () => { await Promise.resolve(); }); };

/** Draws the view on a host that has these artifacts. */
async function mount(view: ReactNode, artifacts: readonly ArtifactRecord[]) {
  const sent: ClientFrame[] = [];
  const listeners = new Set<(frame: HostFrame) => void>();
  const emit = (frame: unknown) => { for (const cb of listeners) cb(frame as HostFrame); };
  const transport: Transport = {
    state: "open",
    send: (frame) => {
      sent.push(frame);
      const { type, subId, reqId, artifactId } = frame as { type: string; subId?: string; reqId?: string; artifactId?: string };
      if (type === "subscribe_host_status") queueMicrotask(() => emit({ type: "host_status", subId, artifacts: true }));
      if (type !== "artifact_get") return;
      const artifact = artifacts.find((a) => a.artifactId === artifactId);
      queueMicrotask(() => emit({ type: "command_result", reqId, ...(artifact
        ? { ok: true, value: { artifactDetail: { artifact, versions: [] } } }
        : { ok: false, error: { code: "not_found", reason: "not_found", message: "No such artifact", retryable: false } }) }));
    },
    close() {},
    onState: () => () => {},
    onFrame: (cb) => { listeners.add(cb); return () => listeners.delete(cb); },
  };
  const client = new HostClient(transport, { outbox: memoryStorage(), cache: { load: () => ({ cards: {}, bots: {} }), save: () => {} }, demo: null });
  const host = document.createElement("div");
  document.body.appendChild(host);
  const root = createRoot(host);
  cleanup = () => { act(() => root.unmount()); client.close(); host.remove(); };
  await act(async () => {
    root.render(createElement(HostProvider, { value: { client, now: () => new Date(), desktop: false, build: null } } as never,
      createElement(V1I18n, null, createElement(V1TooltipProvider, null, view))));
  });
  await flush();
  const update = async (artifact: ArtifactRecord, deleted = false) => {
    const { subId } = sent.find((f) => f.type === "subscribe_artifacts") as { subId: string };
    act(() => emit({ type: "artifact_updated", subId, artifact, ...(deleted ? { deleted: true } : {}) }));
    await flush();
  };
  return { host, sent, update };
}

it("titles a turn's chip from artifact_get, sends no list request, and follows the live record", async () => {
  const target = (key: string, artifactId: string | null) => ({ key, artifactId, version: 1, title: "Draft title", kind: "html", change: "created" });
  const row = { kind: "artifact-cards", id: "artifact-cards:m1", createdAt: "2026-12-25T00:00:00.000Z", runId: null, targets: [target("t1", ID), target("t2", null)] } as unknown as Parameters<typeof TurnArtifactCardsRow>[0]["row"];
  const { host, sent, update } = await mount(createElement(TimelineRowCtx, { value: { threadRef: null } as unknown as TimelineRowSharedState }, createElement(TurnArtifactCardsRow, { row })), [stored]);
  const titles = () => [...host.querySelectorAll("[data-artifact-chip-title]")].map((el) => el.textContent);
  // The chip whose artifact is not known yet keeps the turn's words and asks nothing.
  expect(titles()).toEqual(["Release plan", "Draft title"]);
  expect(sent.filter((f) => f.type === "artifact_get")).toMatchObject([{ artifactId: ID }]);
  await update({ ...stored, title: "Final plan", updatedAtMs: 2 });
  expect(titles()).toEqual(["Final plan", "Draft title"]);
  expect(sent.filter((f) => f.type === "artifact_list")).toEqual([]);
});

it("shows the panel's artifact, then its deleted state, without a list request", async () => {
  const { host, sent, update } = await mount(createElement(ArtifactPanelSurface, { artifactId: ID, machine: null }), [stored]);
  expect(host.textContent).toContain("Release plan");
  await update(stored, true);
  expect(host.textContent).not.toContain("Release plan");
  expect(host.querySelector(".artifact-viewer-empty[role=status]")).not.toBeNull();
  expect(sent.filter((f) => f.type === "artifact_list")).toEqual([]);
});
