// The cloud accounts of this machine and of the machines a person looked at. An overview reads only what the machine knows: it asks
// no provider.
import type { CloudAgentProviderOverview, MachineRef } from "@goat2/contracts-rs";
import { clientStore } from "./clientStore.ts";
import { readCloudOverview, type CloudClient } from "./cloudAgentClient.ts";
import type { MachineOverview } from "./cloudTargets.ts";

export interface MachineAccounts extends MachineOverview {
  readonly status: "loading" | "ready" | "failed";
  readonly message: string | null;
}

const NONE: ReadonlyArray<MachineAccounts> = [];
const NO_PROVIDERS: ReadonlyArray<CloudAgentProviderOverview> = [];
const store = clientStore<ReadonlyArray<MachineAccounts>>(NONE);
const latest = new WeakMap<object, Map<string, number>>();

const nodeOf = (machine: MachineRef | null) => machine?.nodeId ?? "";

function put(client: object, next: MachineAccounts) {
  const others = store.read(client).filter((entry) => nodeOf(entry.machine) !== nodeOf(next.machine));
  // This machine first, the others in the order they were asked.
  store.write(client, next.machine === null ? [next, ...others] : [...others, next]);
}

export async function loadCloudAccounts(client: CloudClient, machine: MachineRef | null): Promise<void> {
  const asked = latest.get(client) ?? new Map<string, number>();
  latest.set(client, asked);
  const turn = (asked.get(nodeOf(machine)) ?? 0) + 1;
  asked.set(nodeOf(machine), turn);
  const known = store.read(client).find((entry) => nodeOf(entry.machine) === nodeOf(machine));
  if (known?.status !== "ready") put(client, { machine, providers: known?.providers ?? NO_PROVIDERS, status: "loading", message: null });
  const answer = await readCloudOverview(client, machine);
  if (asked.get(nodeOf(machine)) !== turn) return;
  put(client, answer.ok ? { machine, providers: answer.value, status: "ready", message: null } : { machine, providers: known?.providers ?? NO_PROVIDERS, status: "failed", message: answer.message });
}

export const readCloudAccounts = (client: object | null) => store.read(client);
export const useCloudAccounts = (client: object | null) => store.use(client);
