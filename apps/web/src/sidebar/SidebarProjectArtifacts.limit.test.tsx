// @vitest-environment jsdom
// A project's "Artifacts (N)" row: its count comes from one artifact_facets per machine and its rows from one small page
// per project once open. It never lists a machine that has the library.
import { act, createElement } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, describe, expect, it } from "vitest";
import type { ArtifactRecord, MachineRef } from "@goat2/contracts-rs";
import { HostClient } from "../host/client.ts";
import { HostProvider } from "../host/HostProvider.tsx";
import { memoryStorage } from "../host/outbox.ts";
import type { Transport } from "../host/transport.ts";
import type { ClientFrame, HostFrame } from "../host/wire.ts";
import { fakeLibraryRead } from "../host/fakeArtifactLibrary.ts";
import { setWebLocaleForTest } from "../i18n/index.ts";
import { V1I18n } from "../surfaces.ts";
import { SidebarProjectArtifacts, type SidebarArtifactTarget } from "./SidebarProjectArtifacts.tsx";

(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;
window.matchMedia ??= ((query: string) => ({ matches: false, media: query, addEventListener() {}, removeEventListener() {}, addListener() {}, removeListener() {} })) as never;

const STUDIO: MachineRef = { nodeId: "studio-1", name: "Studio" };
const record = (id: string, projectId: string, updatedAtMs: number, over: Partial<ArtifactRecord> = {}): ArtifactRecord => ({
  artifactId: id, title: "Item " + id, kind: "html", status: "active", latestVersion: 1, latestVersionId: "v-" + id, projectId,
  capabilities: { ai: false, storage: false, offlineSnapshot: false, share: false }, origin: "local", createdAtMs: 1, updatedAtMs, ...over,
});

const cleanups: Array<() => void> = [];
afterEach(() => { while (cleanups.length > 0) cleanups.pop()!(); setWebLocaleForTest(null); window.localStorage.clear(); });

interface Machines { readonly here?: readonly ArtifactRecord[]; readonly studio?: readonly ArtifactRecord[]; readonly library?: boolean; readonly studioOutdated?: boolean }

async function mount(targets: readonly (readonly SidebarArtifactTarget[])[], { here = [], studio = [], library = true, studioOutdated = false }: Machines) {
  setWebLocaleForTest("en");
  const sent: ClientFrame[] = [];
  const listeners = new Set<(frame: HostFrame) => void>();
  const emit = (frame: unknown) => { for (const cb of listeners) cb(frame as HostFrame); };
  const transport: Transport = {
    state: "open",
    send: (frame) => {
      sent.push(frame);
      const raw = frame as unknown as { type: string; subId?: string; reqId?: string; machine?: MachineRef };
      if (raw.type === "subscribe_host_status") queueMicrotask(() => emit({ type: "host_status", subId: raw.subId, artifacts: true, remoteArtifacts: true, ...(library ? { artifactLibrary: true, remoteArtifactLibrary: true } : {}) }));
      if (!raw.type.startsWith("artifact_")) return;
      const records = raw.machine ? studio : here;
      const answer = raw.type === "artifact_list" ? { ok: true, value: { artifactList: { artifacts: records } } }
        : raw.machine && studioOutdated ? { ok: false, error: { code: "unavailable", reason: "remote_outdated", message: "Update Studio", retryable: false } }
        : fakeLibraryRead(raw, records, 1, () => null);
      queueMicrotask(() => emit({ type: "command_result", reqId: raw.reqId, ...answer }));
    },
    close() {},
    onState: () => () => {},
    onFrame: (cb) => { listeners.add(cb); return () => listeners.delete(cb); },
  };
  const client = new HostClient(transport, { outbox: memoryStorage(), cache: { load: () => ({ cards: {}, bots: {} }), save: () => {} }, demo: null });
  const host = document.createElement("div");
  document.body.appendChild(host);
  const root = createRoot(host);
  cleanups.push(() => { act(() => root.unmount()); client.close(); host.remove(); });
  const flush = async () => { for (let i = 0; i < 12; i += 1) await act(async () => { await Promise.resolve(); }); };
  await act(async () => {
    root.render(createElement(HostProvider, { value: { client, now: () => new Date(), desktop: false, build: null } } as never, createElement(V1I18n, null,
      ...targets.map((group, i) => createElement(SidebarProjectArtifacts, { key: i, groupKey: "p" + String(i), targets: group, activeThreadId: null })))));
  });
  await flush();
  return {
    host,
    asked: (type: string) => sent.filter((f) => f.type === type) as unknown as ReadonlyArray<{ readonly machine?: MachineRef; readonly projectId?: string; readonly limit?: number }>,
    labels: () => [...host.querySelectorAll("[data-project-artifacts-toggle]")].map((el) => el.textContent),
    rows: () => [...host.querySelectorAll<HTMLElement>("[data-sidebar-artifact]")].map((el) => el.dataset.sidebarArtifact),
    open: async () => { act(() => host.querySelector<HTMLButtonElement>("[data-project-artifacts-toggle]")!.click()); await flush(); },
  };
}

const seven = Array.from({ length: 7 }, (_, i) => record(String(i), "api", i, i === 6 ? { starred: true } : {}));

describe("project artifact shelf", () => {
  it("counts every group with one request, and reads rows only for the one that is open", async () => {
    const h = await mount([[{ machine: null, projectIds: ["api"] }], [{ machine: null, projectIds: ["web"] }], [{ machine: null, projectIds: ["none"] }]], { here: [...seven, record("w", "web", 1), record("old", "web", 2, { archivedAtMs: 3 })] });
    expect(h.labels()).toEqual(["Artifacts (7)", "Artifacts (1)"]);
    expect([h.asked("artifact_facets").length, h.asked("artifact_query").length, h.asked("artifact_list").length]).toEqual([1, 0, 0]);
    await h.open();
    expect(h.asked("artifact_query")).toMatchObject([{ projectId: "api", limit: 5 }]);
    expect(h.rows()).toEqual(["6", "5", "4", "3", "2"]);
    expect(h.host.querySelector("[data-sidebar-artifacts-all]")?.textContent).toBe("View all (7)");
    expect(h.host.querySelectorAll("[data-artifact-star-indicator]")).toHaveLength(1);
    expect(h.asked("artifact_list")).toEqual([]);
  });

  it("adds the projects of the group's threads on another machine, newest first across both", async () => {
    const h = await mount([[{ machine: null, projectIds: ["api"] }, { machine: STUDIO, projectIds: ["api-there"] }]], { here: [record("a", "api", 1), record("c", "api", 3)], studio: [record("b", "api-there", 2), record("x", "other", 9)] });
    expect(h.labels()).toEqual(["Artifacts (3)"]);
    await h.open();
    expect(h.rows()).toEqual(["c", "b", "a"]);
  });

  it("counts a project by itself when the host's fifty largest leave it out", async () => {
    const large = Array.from({ length: 50 }, (_, i) => ["x", "y"].map((n) => record(n + String(i), "p" + String(i), 1))).flat();
    const h = await mount([[{ machine: null, projectIds: ["small"] }]], { here: [...large, record("s", "small", 1)] });
    expect(h.labels()).toEqual(["Artifacts (1)"]);
    expect(h.asked("artifact_facets").map((f) => f.projectId)).toEqual([undefined, "small"]);
  });

  it("lists a machine without the library, and only that one", async () => {
    const targets = [[{ machine: null, projectIds: ["api"] }, { machine: STUDIO, projectIds: ["there"] }]];
    const outdated = await mount(targets, { here: [record("a", "api", 1)], studio: [record("b", "there", 2), record("c", "there", 3, { archivedAtMs: 4 })], studioOutdated: true });
    expect(outdated.labels()).toEqual(["Artifacts (2)"]);
    expect(outdated.asked("artifact_list").map((f) => f.machine?.nodeId)).toEqual(["studio-1"]);
    const old = await mount(targets, { here: [record("a", "api", 1)], library: false });
    expect(old.labels()).toEqual(["Artifacts (1)"]);
    expect(old.asked("artifact_facets")).toEqual([]);
  });
});
