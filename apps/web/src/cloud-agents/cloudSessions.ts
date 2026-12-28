// The cloud sessions this machine started, and those started on other machines from this window. The list reads the machine's own
// book. Only a session that works is asked about at its provider, a few at a time and only while the window is in front. A session
// that sleeps, waits or has finished is never asked about from here.
import type { CloudAgentSessionState, MachineRef } from "@goat2/contracts-rs";
import { clientStore } from "./clientStore.ts";
import { listCloudSessions, readCloudSession, type CloudClient } from "./cloudAgentClient.ts";
import { asksProvider } from "./cloudLifecycle.ts";

export interface CloudSessionRow { readonly machine: MachineRef | null; readonly session: CloudAgentSessionState }

export const SESSION_POLL_MS = 30_000;
const MAX_ASKED = 5;
const MAX_HOLDERS = 8;
const HOLDERS = "goat2:cloud:holders:v1";
const NONE: ReadonlyArray<CloudSessionRow> = [];
const store = clientStore<ReadonlyArray<CloudSessionRow>>(NONE);
const running = new WeakMap<object, Promise<void>>();

const sameMachine = (a: MachineRef | null, b: MachineRef | null) => (a?.nodeId ?? null) === (b?.nodeId ?? null);
const same = (a: CloudAgentSessionState, b: CloudAgentSessionState) => JSON.stringify(a) === JSON.stringify(b);
const isMachine = (value: unknown): value is MachineRef =>
  typeof value === "object" && value !== null && typeof (value as MachineRef).nodeId === "string" && typeof (value as MachineRef).name === "string";

function holders(): ReadonlyArray<MachineRef> {
  try {
    const stored: unknown = JSON.parse(window.localStorage.getItem(HOLDERS) ?? "[]");
    return Array.isArray(stored) ? stored.filter(isMachine).slice(-MAX_HOLDERS) : [];
  } catch {
    return [];
  }
}

/** Another machine holds a session started from here, so its list is read too. */
export function rememberHolder(machine: MachineRef | null): void {
  if (!machine) return;
  try {
    window.localStorage.setItem(HOLDERS, JSON.stringify([...holders().filter((known) => known.nodeId !== machine.nodeId), machine].slice(-MAX_HOLDERS)));
  } catch {
    // Storage can be unavailable (private windows). The session still shows until the next reload.
  }
}

/** When each session was last kept, by window connection, on a clock that only counts. */
const keptAt = new WeakMap<object, Map<string, number>>();
let clock = 0;
const rowKey = (machine: MachineRef | null, id: string) => (machine?.nodeId ?? "") + "\u0000" + id;

export function keepCloudSession(client: object, machine: MachineRef | null, session: CloudAgentSessionState): void {
  const kept = keptAt.get(client) ?? new Map<string, number>();
  keptAt.set(client, kept);
  kept.set(rowKey(machine, session.id), (clock += 1));
  const rows = store.read(client);
  const known = rows.find((row) => row.session.id === session.id && sameMachine(row.machine, machine));
  if (known && same(known.session, session)) return;
  const at = rows.findIndex((row) => row.session.id === session.id && sameMachine(row.machine, machine));
  store.write(client, at < 0 ? [{ machine, session }, ...rows] : rows.with(at, { machine, session }));
}

async function readAll(client: CloudClient): Promise<void> {
  const machines = [null, ...holders()];
  const began = (clock += 1);
  const answers = await Promise.all(machines.map(async (machine) => ({ machine, answer: await listCloudSessions(client, machine) })));
  const known = store.read(client);
  const rows = answers.flatMap(({ machine, answer }) =>
    // A machine that does not answer keeps the rows it had.
    // A session that did not change keeps its row, so the list does not draw again.
    answer.ok ? answer.value.map((session) => known.find((row) => row.session.id === session.id && sameMachine(row.machine, machine) && same(row.session, session)) ?? { machine, session }) : known.filter((row) => sameMachine(row.machine, machine)));
  // A session that was started or changed since then is newer than the list.
  const newer = known.filter((row) => (keptAt.get(client)?.get(rowKey(row.machine, row.session.id)) ?? 0) > began);
  const merged = [...newer, ...rows.filter((row) => !newer.some((entry) => entry.session.id === row.session.id && sameMachine(entry.machine, row.machine)))];
  merged.sort((a, b) => b.session.createdAt.localeCompare(a.session.createdAt));
  if (merged.length !== known.length || merged.some((row, index) => row !== known[index])) store.write(client, merged);
  await Promise.all(merged.filter((row) => asksProvider(row.session.lifecycle)).slice(0, MAX_ASKED).map(async ({ machine, session }) => {
    const answer = await readCloudSession(client, session.id, machine, true);
    if (answer.ok) keepCloudSession(client, machine, answer.value);
  }));
}

export function refreshCloudSessions(client: CloudClient): Promise<void> {
  const current = running.get(client);
  if (current) return current;
  const next = readAll(client).finally(() => { running.delete(client); });
  running.set(client, next);
  return next;
}

const watchers = new WeakMap<object, { count: number; stop: () => void }>();
function watchSessions(client: CloudClient): () => void {
  const known = watchers.get(client);
  if (known) known.count += 1;
  else {
    const tick = () => { if (document.visibilityState === "visible") void refreshCloudSessions(client); };
    const timer = setInterval(tick, SESSION_POLL_MS);
    document.addEventListener("visibilitychange", tick);
    watchers.set(client, { count: 1, stop: () => { clearInterval(timer); document.removeEventListener("visibilitychange", tick); } });
    void refreshCloudSessions(client);
  }
  return () => {
    const watcher = watchers.get(client);
    if (!watcher) return;
    watcher.count -= 1;
    if (watcher.count > 0) return;
    watcher.stop();
    watchers.delete(client);
  };
}

export const readCloudSessions = (client: object | null) => store.read(client);
/** The rows without keeping them fresh. */
export const useKnownCloudSessions = (client: object | null) => store.use(client);
export function subscribeCloudSessions(client: CloudClient, listener: () => void): () => void {
  const stop = store.subscribe(client, listener);
  const release = watchSessions(client);
  return () => { stop(); release(); };
}
