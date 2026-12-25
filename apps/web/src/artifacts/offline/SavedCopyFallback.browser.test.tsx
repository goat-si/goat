// The viewer of an artifact whose machine is out of reach, with and without a saved copy.
import "../../app.css";
import "../../index.css";
import { act } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, expect, it, vi } from "vitest";
import type { ArtifactRecord, MachineRef } from "@goat2/contracts-rs";
import type { HostClient } from "../../host/client.ts";
import { __resetHostedAuthStoreForTests, type HostedAuthSnapshot } from "../../hosted/hostedAuth.ts";
import { setHostedHttpSource } from "../../hosted/hostedHttp.ts";
import { EMPTY_ARTIFACTS_FEED } from "../../host/artifacts.ts";
import { ArtifactViewer } from "../ArtifactViewer.tsx";
import { OFFLINE_DATABASE } from "./offlineStore.ts";
import { savedCopies } from "./offlineCopies.ts";

(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;

const cleanup: Array<() => void> = [];
afterEach(async () => {
  for (const fn of cleanup.splice(0)) await act(async () => fn());
  setHostedHttpSource(null);
  __resetHostedAuthStoreForTests();
  await new Promise<void>((resolve) => { indexedDB.deleteDatabase(OFFLINE_DATABASE).onsuccess = () => resolve(); });
});

const TEXT = "Saved words";
const record = { artifactId: "a", title: "Report", kind: "markdown", latestVersion: 1, capabilities: { storage: false, ai: false } } as unknown as ArtifactRecord;

async function mount(reach: { yes: boolean }, machine: MachineRef | null = { nodeId: "atlas", name: "Atlas" }) {
  const contentSha256 = Array.from(new Uint8Array(await crypto.subtle.digest("SHA-256", new TextEncoder().encode(TEXT))), (b) => b.toString(16).padStart(2, "0")).join("");
  const version = { version: 1, contentSha256, pinned: false };
  const client = {
    command: async (body: { type: string }) => {
      if (!reach.yes) return { ok: false, error: { code: "unavailable", reason: "remote_unreachable", message: "unreachable" } };
      return { ok: true, value: body.type === "artifact_read_text" ? { artifactText: { artifact: record, version, text: TEXT } } : { artifactDetail: { artifact: record, versions: [version] } } };
    },
    watchArtifacts: (cb: (feed: unknown) => void) => { cb(EMPTY_ARTIFACTS_FEED); return () => {}; },
    watchArtifactUpdates: () => () => {},
  } as unknown as HostClient;
  const element = document.body.appendChild(document.createElement("div"));
  const root = createRoot(element);
  const unmount = () => { root.unmount(); element.remove(); };
  cleanup.push(unmount);
  await act(async () => root.render(
    <ArtifactViewer client={client} artifact={{ artifactId: "a", machine }} record={null} machineLabel={machine?.name ?? null} placement="well" renderMarkdown={(text) => <article>{text}</article>} confirmDelete={async () => false} />,
  ));
  return { element, unmount };
}
const settle = (check: () => void | Promise<void>) => vi.waitFor(async () => { await act(async () => {}); await check(); }, { timeout: 10_000 });

it("shows what it saved while the machine was there, and only that the machine is offline when it saved nothing", async () => {
  const none = await mount({ yes: false });
  await settle(() => expect(none.element.querySelector("[data-artifact-offline]")).not.toBeNull());
  expect(none.element.querySelector("[data-offline-copy]")).toBeNull();
  await act(async () => none.unmount());

  const online = await mount({ yes: true });
  await settle(() => expect(online.element.textContent).toContain(TEXT));
  await settle(async () => expect(await savedCopies()).toHaveLength(1));
  await act(async () => online.unmount());

  const reach = { yes: false };
  const offline = await mount(reach);
  await settle(() => expect(offline.element.querySelector('[data-offline-copy="a"] article')?.textContent).toBe(TEXT));
  expect(offline.element.querySelector("[data-artifact-offline]")).toBeNull();
  // Try again reads the machine once it is back.
  reach.yes = true;
  await act(async () => { offline.element.querySelector<HTMLButtonElement>("[data-artifact-offline-retry]")!.click(); });
  await settle(() => expect(offline.element.querySelector("[data-offline-copy]")).toBeNull());
  expect(offline.element.textContent).toContain(TEXT);
});

it("counts the machine the hosted web is connected to as out of reach, too", async () => {
  setHostedHttpSource(() => null);
  const session = { account: { accountId: "acc" }, hosts: [], localSign: { privateKey: new Uint8Array(1) }, localNoise: { privateKey: new Uint8Array(1) } };
  __resetHostedAuthStoreForTests({ snapshot: { status: "authenticated", activeNodeId: "home", error: null, nowMs: 0, session } as unknown as HostedAuthSnapshot });
  const online = await mount({ yes: true }, null);
  await settle(async () => expect((await savedCopies()).map((entry) => entry.nodeId)).toContain("home"));
  await act(async () => online.unmount());
  const offline = await mount({ yes: false }, null);
  await settle(() => expect(offline.element.querySelector('[data-offline-copy="a"] article')?.textContent).toBe(TEXT));
});
