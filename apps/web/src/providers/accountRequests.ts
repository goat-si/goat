// Adding an account: the host needs an instance before a sign-in can start, and the request that makes it can be left
// behind (the dialog closed, the answer lost). This keeps such an id from being handed out again until its clean-up is
// over, and says which account in the list is really the one that was asked for.
import type { HostProviderPort } from "./hostProviderPort.ts";
import type { ServerProviderEntry } from "./wire.ts";

/** "machine/instance id" of every add request that is not settled yet. It outlives the dialog and the page. */
const open = new Set<string>();
const keyOf = (machine: string | null, id: string) => (machine ?? "") + "/" + id.toLowerCase();

export const isAccountIdHeld = (machine: string | null, id: string): boolean => open.has(keyOf(machine, id));

/** Holds an id until the returned function runs. */
export function holdAccountId(machine: string | null, id: string): () => void {
  const key = keyOf(machine, id);
  open.add(key);
  return () => { open.delete(key); };
}

export interface AskedAccount { readonly id: string; readonly name: string }

/** The listed account a request without an answer made: its id and name, and nobody has signed in to it. */
export const madeByRequest = (entries: ReadonlyArray<ServerProviderEntry>, asked: AskedAccount): ServerProviderEntry | undefined =>
  entries.find((e) => e.instanceId === asked.id && e.displayName === asked.name && e.probe.auth.status !== "authenticated" && e.authFlow?.phase !== "succeeded");

/** The provider list as the port holds it now, also after the screen that asked is gone. */
export function currentEntries(port: HostProviderPort | null): ReadonlyArray<ServerProviderEntry> {
  let now: ReadonlyArray<ServerProviderEntry> = [];
  port?.subscribe((list) => { now = list as ReadonlyArray<ServerProviderEntry>; })();
  return now;
}
