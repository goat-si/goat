// What is saved for offline reading, for whom, and when it goes, on a real IndexedDB.
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import type { ArtifactRecord, MachineRef } from "@goat2/contracts-rs";
import type { HostClient } from "../../host/client.ts";
import { __resetHostedAuthStoreForTests, signOutHostedAuth, type HostedAuthSnapshot } from "../../hosted/hostedAuth.ts";
import { setHostedHttpSource } from "../../hosted/hostedHttp.ts";
import { checkCopies, copyNode, copyOwner, followCopies, keepCopy, savedCopies, savedCopy } from "./offlineCopies.ts";
import { OFFLINE_DATABASE } from "./offlineStore.ts";

const ATLAS: MachineRef = { nodeId: "atlas", name: "Atlas" };
const sha = async (text: string) => Array.from(new Uint8Array(await crypto.subtle.digest("SHA-256", new TextEncoder().encode(text))), (b) => b.toString(16).padStart(2, "0")).join("");

/** One machine's artifacts behind a client: id -> version and text. */
function machine(artifacts: Record<string, { version: number; text: string }>) {
  const listeners = new Set<(event: unknown) => void>();
  const asked: string[] = [];
  let hold: Promise<void> | null = null;
  let reachable = true;
  const record = (id: string) => ({ artifactId: id, title: "Title " + id, kind: "markdown", latestVersion: artifacts[id]!.version }) as unknown as ArtifactRecord;
  const client = {
    command: async (body: { type: string; artifactId: string }) => {
      asked.push(body.type + ":" + body.artifactId);
      if (hold) await hold;
      if (!reachable) return { ok: false, error: { code: "unavailable", reason: "remote_unreachable", message: "" } };
      const held = artifacts[body.artifactId];
      if (!held) return { ok: false, error: { code: "not_found", reason: "not_found", message: "" } };
      return body.type === "artifact_get"
        ? { ok: true, value: { artifactDetail: { artifact: record(body.artifactId), versions: [] } } }
        : { ok: true, value: { artifactText: { artifact: record(body.artifactId), version: { version: held.version, contentSha256: await sha(held.text) }, text: held.text } } };
    },
    watchArtifactUpdates: (_machine: MachineRef | null, listener: (event: unknown) => void) => { listeners.add(listener); return () => listeners.delete(listener); },
  } as unknown as HostClient;
  return { client, asked, record, tell: (event: unknown) => { for (const listener of listeners) listener(event); }, listeners, wait: (until: Promise<void>) => { hold = until; }, reach: (yes: boolean) => { reachable = yes; } };
}

const signedIn = (mode?: string, account = "acc"): HostedAuthSnapshot => ({
  status: "authenticated", activeNodeId: "home", error: null, nowMs: 0,
  session: { account: { accountId: account }, hosts: [], ...(mode ? { mode } : {}), localSign: { privateKey: new Uint8Array(1) }, localNoise: { privateKey: new Uint8Array(1) } },
}) as unknown as HostedAuthSnapshot;

beforeEach(async () => {
  localStorage.removeItem(OFFLINE_DATABASE);
  await new Promise<void>((resolve) => { indexedDB.deleteDatabase(OFFLINE_DATABASE).onsuccess = () => resolve(); });
});
afterEach(() => { setHostedHttpSource(null); __resetHostedAuthStoreForTests(); });

it("saves an artifact of another machine once per version and reads it back without the machine", async () => {
  const host = machine({ a: { version: 2, text: "# 안녕" } });
  const ref = { artifactId: "a", machine: ATLAS };
  expect(await keepCopy(host.client, ref, host.record("a"))).toBe(true);
  expect(await keepCopy(host.client, ref, host.record("a"))).toBe(true);
  expect(host.asked.filter((one) => one.startsWith("artifact_read_text"))).toHaveLength(1);
  host.reach(false);
  expect(await savedCopy(ATLAS, "a")).toMatchObject({ text: "# 안녕", entry: { version: 2, title: "Title a", machineName: "Atlas" } });
  // This device's own artifacts need no copy.
  expect(await keepCopy(host.client, { artifactId: "a", machine: null }, host.record("a"))).toBe(false);
});

it("drops a copy when its artifact is deleted or gets a newer version, with no view of it", async () => {
  const host = machine({ a: { version: 1, text: "a" }, b: { version: 1, text: "b" } });
  for (const id of ["a", "b"]) await keepCopy(host.client, { artifactId: id, machine: ATLAS }, host.record(id));
  await vi.waitFor(() => expect(host.listeners.size).toBe(1));
  host.tell({ artifact: { artifactId: "a", latestVersion: 1 }, deleted: true });
  host.tell({ artifact: { artifactId: "b", latestVersion: 1 }, deleted: false });
  await vi.waitFor(async () => expect((await savedCopies()).map((entry) => entry.artifactId)).toEqual(["b"]));
  host.tell({ artifact: { artifactId: "b", latestVersion: 2 }, deleted: false });
  await vi.waitFor(async () => expect(await savedCopies()).toEqual([]));
});

it("asks about every copy when a feed starts, in pages, and stops at a machine out of reach", async () => {
  const artifacts = Object.fromEntries(Array.from({ length: 60 }, (_, i) => ["a" + String(i).padStart(2, "0"), { version: 1, text: String(i) }]));
  const host = machine(artifacts);
  for (const id of Object.keys(artifacts)) await keepCopy(host.client, { artifactId: id, machine: ATLAS }, host.record(id));
  await vi.waitFor(() => expect(host.listeners.size).toBe(1));
  delete artifacts.a03; delete artifacts.a59; artifacts.a30 = { version: 2, text: "new" };
  host.reach(false);
  host.asked.length = 0;
  await checkCopies(host.client, ATLAS, "atlas");
  expect(host.asked).toHaveLength(25);
  expect(await savedCopies()).toHaveLength(60);
  host.reach(true);
  host.tell("started");
  await vi.waitFor(async () => expect(await savedCopies()).toHaveLength(57), { timeout: 10_000 });
});

it("refuses text that does not match its hash and drops a damaged copy", async () => {
  const host = machine({ a: { version: 1, text: "good" } });
  await keepCopy(host.client, { artifactId: "a", machine: ATLAS }, host.record("a"));
  const db = await new Promise<IDBDatabase>((resolve) => { const r = indexedDB.open(OFFLINE_DATABASE); r.onsuccess = () => resolve(r.result); });
  await new Promise<void>((resolve) => {
    const tx = db.transaction("texts", "readwrite");
    tx.objectStore("texts").openCursor().onsuccess = (event) => { (event.target as IDBRequest<IDBCursorWithValue>).result?.update(new TextEncoder().encode("evil")); };
    tx.oncomplete = () => resolve();
  });
  db.close();
  expect(await savedCopy(ATLAS, "a")).toBeNull();
  expect(await savedCopies()).toEqual([]);
});

it("belongs to the signed-in account, and a temporary session keeps nothing", async () => {
  setHostedHttpSource(() => null);
  __resetHostedAuthStoreForTests({ snapshot: signedIn("temporary_web_session") });
  const host = machine({ a: { version: 1, text: "a" } });
  expect(copyOwner()).toBeNull();
  expect(await keepCopy(host.client, { artifactId: "a", machine: null }, host.record("a"))).toBe(false);
  __resetHostedAuthStoreForTests({ snapshot: signedIn() });
  expect(copyNode(null)).toMatchObject({ nodeId: "home" });
  expect(await keepCopy(host.client, { artifactId: "a", machine: null }, host.record("a"))).toBe(true);
  expect(await savedCopies()).toHaveLength(1);
  __resetHostedAuthStoreForTests({ snapshot: signedIn(undefined, "other") });
  expect(await savedCopies()).toEqual([]);
  expect(await savedCopy(null, "a")).toBeNull();
});

it("leaves nothing behind when the person signs out while a copy is being saved", async () => {
  setHostedHttpSource(() => null);
  __resetHostedAuthStoreForTests({ snapshot: signedIn() });
  const host = machine({ a: { version: 1, text: "a" }, b: { version: 1, text: "b" } });
  await keepCopy(host.client, { artifactId: "a", machine: null }, host.record("a"));
  let answer = () => {};
  host.wait(new Promise((resolve) => { answer = resolve; }));
  const saving = keepCopy(host.client, { artifactId: "b", machine: null }, host.record("b"));
  await vi.waitFor(() => expect(host.asked.at(-1)).toBe("artifact_read_text:b"));
  signOutHostedAuth();
  // The same person signs in again before the answer comes.
  __resetHostedAuthStoreForTests({ snapshot: signedIn() });
  answer();
  expect(await saving).toBe(false);
  // The browser deletes the database once every window has let go of it.
  await vi.waitFor(async () => expect(await savedCopies()).toEqual([]));
});

it("follows a machine once however often it is asked to", async () => {
  const host = machine({ a: { version: 1, text: "a" } });
  await keepCopy(host.client, { artifactId: "a", machine: ATLAS }, host.record("a"));
  followCopies(host.client);
  followCopies(host.client);
  await vi.waitFor(() => expect(host.listeners.size).toBe(1));
});

it("saves nothing more in this window once another one signed out", async () => {
  setHostedHttpSource(() => null);
  __resetHostedAuthStoreForTests({ snapshot: signedIn() });
  const host = machine({ a: { version: 1, text: "a" }, b: { version: 1, text: "b" } });
  let answer = () => {};
  host.wait(new Promise((resolve) => { answer = resolve; }));
  const saving = keepCopy(host.client, { artifactId: "a", machine: null }, host.record("a"));
  await vi.waitFor(() => expect(host.asked.at(-1)).toBe("artifact_read_text:a"));
  // What signOutHostedAuth does in the other window: this one's person still looks signed in.
  localStorage.setItem(OFFLINE_DATABASE, String(Date.now() + 1));
  indexedDB.deleteDatabase(OFFLINE_DATABASE);
  answer();
  expect(await saving).toBe(false);
  expect(await keepCopy(host.client, { artifactId: "b", machine: null }, host.record("b"))).toBe(false);
  expect(await savedCopies()).toEqual([]);
});

it("keeps the account's copies when a temporary session ends", async () => {
  setHostedHttpSource(() => null);
  __resetHostedAuthStoreForTests({ snapshot: signedIn() });
  const host = machine({ a: { version: 1, text: "a" } });
  expect(await keepCopy(host.client, { artifactId: "a", machine: null }, host.record("a"))).toBe(true);
  __resetHostedAuthStoreForTests({ snapshot: signedIn("temporary_web_session") });
  signOutHostedAuth();
  __resetHostedAuthStoreForTests({ snapshot: signedIn() });
  expect(await savedCopies()).toHaveLength(1);
});

it("does not keep a copy of an artifact that was deleted while its text was on its way", async () => {
  const artifacts: Record<string, { version: number; text: string }> = { a: { version: 1, text: "a" } };
  const host = machine(artifacts);
  const record = host.record("a");
  const command = host.client.command.bind(host.client);
  vi.spyOn(host.client, "command").mockImplementation(async (...args) => {
    const answer = await command(...args);
    if ((args[0] as { type: string }).type === "artifact_read_text") delete artifacts.a;
    return answer;
  });
  await keepCopy(host.client, { artifactId: "a", machine: ATLAS }, record);
  expect(await savedCopies()).toEqual([]);
});
